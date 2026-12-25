import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AtSign,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  FileCode2,
  FileDiff,
  FileText,
  Folder,
  FolderOpen,
  FolderTree,
  GitBranch,
  List,
  Loader2,
  RefreshCw,
  Search,
  X,
} from "lucide-react";
import { highlightCodeLines, languageForPath } from "@bob/ui";
import { formatBytes } from "@bob/ui/utils/format";
import { api } from "../api/tauri";
import type {
  GitFileDto,
  GitStatusDto,
  WorkspaceDirEntryDto,
  WorkspaceFileDto,
} from "../types/bob";

export type WorkspaceDrawerTab = "changes" | "files";

const GIT_FILES_DEFAULT_WIDTH = 250;
const GIT_FILES_MIN_WIDTH = 170;
const GIT_FILES_MAX_WIDTH = 480;

function readStoredNumber(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = localStorage.getItem(key);
    if (raw) {
      const n = Number(raw);
      if (Number.isFinite(n)) return Math.max(min, Math.min(max, Math.round(n)));
    }
  } catch {
    // ignore
  }
  return fallback;
}

function readInitialTreeMode(): boolean {
  try {
    const raw = localStorage.getItem("bob-git-tree-view");
    if (raw === "false") return false;
  } catch {
    // ignore
  }
  return true;
}

interface DirNode {
  name: string;
  path: string;
  dirs: Map<string, DirNode>;
  files: GitFileDto[];
}

interface CompactDirNode {
  label: string;
  path: string;
  dirs: CompactDirNode[];
  files: GitFileDto[];
  fileCount: number;
}

function buildCompactTree(files: GitFileDto[]): {
  dirs: CompactDirNode[];
  rootFiles: GitFileDto[];
} {
  const root: DirNode = { name: "", path: "", dirs: new Map(), files: [] };
  for (const file of files) {
    const parts = file.path.split("/").filter(Boolean);
    if (parts.length <= 1) {
      root.files.push(file);
      continue;
    }
    let cur = root;
    let acc = "";
    for (let i = 0; i < parts.length - 1; i++) {
      const seg = parts[i];
      acc = acc ? `${acc}/${seg}` : seg;
      let child = cur.dirs.get(seg);
      if (!child) {
        child = { name: seg, path: acc, dirs: new Map(), files: [] };
        cur.dirs.set(seg, child);
      }
      cur = child;
    }
    cur.files.push(file);
  }

  const compact = (node: DirNode): CompactDirNode => {
    let label = node.name;
    let cur = node;
    while (cur.files.length === 0 && cur.dirs.size === 1) {
      const only = Array.from(cur.dirs.values())[0];
      label = `${label}/${only.name}`;
      cur = only;
    }
    const dirs = Array.from(cur.dirs.values())
      .map(compact)
      .sort((a, b) => a.label.localeCompare(b.label));
    const sortedFiles = [...cur.files].sort((a, b) => a.path.localeCompare(b.path));
    const fileCount =
      sortedFiles.length + dirs.reduce((sum, d) => sum + d.fileCount, 0);
    return {
      label,
      path: cur.path,
      dirs,
      files: sortedFiles,
      fileCount,
    };
  };

  const dirs = Array.from(root.dirs.values())
    .map(compact)
    .sort((a, b) => a.label.localeCompare(b.label));
  const rootFiles = [...root.files].sort((a, b) => a.path.localeCompare(b.path));
  return { dirs, rootFiles };
}

interface GitChangesDrawerProps {
  visible: boolean;
  mode: WorkspaceDrawerTab;
  workspace: string;
  hostId?: string;
  status: GitStatusDto | null;
  initialPath?: string | null;
  initialPathToken?: number;
  onOpenSiblingTab?: (tab: WorkspaceDrawerTab, path: string) => void;
  onRefreshStatus: () => Promise<void> | void;
  onInsertMention?: (path: string) => void;
}

function statusLetter(file: GitFileDto): { code: string; cls: string } {
  switch (file.status) {
    case "added":
      return { code: "A", cls: "add" };
    case "deleted":
      return { code: "D", cls: "del" };
    case "renamed":
      return { code: "R", cls: "mod" };
    case "untracked":
      return { code: "?", cls: "new" };
    case "conflict":
      return { code: "!", cls: "del" };
    default:
      return { code: "M", cls: "mod" };
  }
}

export const GitChangesDrawer: React.FC<GitChangesDrawerProps> = ({
  visible,
  mode,
  workspace,
  hostId,
  status,
  initialPath,
  initialPathToken,
  onOpenSiblingTab,
  onRefreshStatus,
  onInsertMention,
}) => {
  const [selectedPath, setSelectedPath] = useState<string | null>(
    mode === "changes" ? (initialPath ?? null) : null
  );
  const [diffText, setDiffText] = useState<string>("");
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [copied, setCopied] = useState(false);
  const [treeView, setTreeView] = useState<boolean>(readInitialTreeMode);
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(() => new Set());

  // File explorer state
  const [dirCache, setDirCache] = useState<Record<string, WorkspaceDirEntryDto[]>>({});
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(() => new Set());
  const [loadingDirs, setLoadingDirs] = useState<Set<string>>(() => new Set());
  const [dirError, setDirError] = useState<string | null>(null);
  const [fileFilter, setFileFilter] = useState("");
  const [filterResults, setFilterResults] = useState<string[]>([]);
  const [loadingFilter, setLoadingFilter] = useState(false);
  const [selectedFilePath, setSelectedFilePath] = useState<string | null>(
    mode === "files" && initialPath ? initialPath : null
  );
  const [fileData, setFileData] = useState<WorkspaceFileDto | null>(null);
  const [loadingFile, setLoadingFile] = useState(false);
  const [fileError, setFileError] = useState<string | null>(null);

  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const workspaceGenRef = useRef(0);
  const fileReqIdRef = useRef(0);
  const diffReqIdRef = useRef(0);
  const dirReqIdsRef = useRef<Map<string, number>>(new Map());
  const userPickedAllRef = useRef(initialPath === null);
  const hasAutoSelectedRef = useRef(initialPath !== undefined);
  const copyTimerRef = useRef<number | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);

  const [filesWidth, setFilesWidth] = useState<number>(() =>
    readStoredNumber(
      "bob-git-files-width",
      GIT_FILES_DEFAULT_WIDTH,
      GIT_FILES_MIN_WIDTH,
      GIT_FILES_MAX_WIDTH
    )
  );
  const [resizing, setResizing] = useState(false);

  const clampFilesWidth = useCallback((desired: number) => {
    const containerW = bodyRef.current?.clientWidth ?? 0;
    const maxAllowed =
      containerW > 0
        ? Math.max(GIT_FILES_MIN_WIDTH, Math.min(GIT_FILES_MAX_WIDTH, containerW - 140))
        : GIT_FILES_MAX_WIDTH;
    return Math.max(GIT_FILES_MIN_WIDTH, Math.min(maxAllowed, Math.round(desired)));
  }, []);

  useEffect(() => {
    const el = bodyRef.current;
    if (!visible || !el) {
      resizeCleanupRef.current?.();
      setResizing(false);
      return;
    }
    const sync = () => {
      if (el.clientWidth > 0) {
        setFilesWidth((w) => clampFilesWidth(w));
      }
    };
    sync();
    const observer = new ResizeObserver(sync);
    observer.observe(el);
    return () => observer.disconnect();
  }, [clampFilesWidth, visible]);

  useEffect(() => {
    return () => {
      resizeCleanupRef.current?.();
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const files = useMemo(() => status?.files ?? [], [status?.files]);
  const tree = useMemo(() => buildCompactTree(files), [files]);

  const gitFileByPath = useMemo(() => {
    const map = new Map<string, GitFileDto>();
    for (const f of files) {
      map.set(f.path, f);
    }
    return map;
  }, [files]);

  const dirtyAncestorDirs = useMemo(() => {
    const set = new Set<string>();
    for (const f of files) {
      const parts = f.path.split("/").filter(Boolean);
      let acc = "";
      for (let i = 0; i < parts.length - 1; i++) {
        acc = acc ? `${acc}/${parts[i]}` : parts[i];
        set.add(acc);
      }
    }
    return set;
  }, [files]);

  // Reset changes & file explorer state when workspace changes
  useEffect(() => {
    workspaceGenRef.current += 1;
    fileReqIdRef.current += 1;
    diffReqIdRef.current += 1;
    dirReqIdsRef.current.clear();
    userPickedAllRef.current = false;
    hasAutoSelectedRef.current = false;

    setSelectedPath(null);
    setDiffText("");
    setLoadingDiff(false);
    setCollapsedDirs(new Set());

    setDirCache({});
    setExpandedDirs(new Set());
    setLoadingDirs(new Set());
    setDirError(null);
    setFileFilter("");
    setFilterResults([]);
    setSelectedFilePath(null);
    setFileData(null);
    setLoadingFile(false);
    setFileError(null);
  }, [hostId, workspace]);

  // Sync incoming initialPath when re-triggered
  useEffect(() => {
    if (mode === "files" && initialPath) {
      setSelectedFilePath(initialPath);
    } else if (mode === "changes" && initialPath !== undefined) {
      userPickedAllRef.current = initialPath === null;
      hasAutoSelectedRef.current = true;
      setSelectedPath(initialPath);
    }
  }, [initialPath, initialPathToken, mode]);

  const fetchDir = useCallback(
    async (relPath: string, autoExpandSingleChild = false, depth = 0) => {
      if (!workspace) return;
      const wsGen = workspaceGenRef.current;
      const reqId = (dirReqIdsRef.current.get(relPath) ?? 0) + 1;
      dirReqIdsRef.current.set(relPath, reqId);
      setLoadingDirs((prev) => {
        const next = new Set(prev);
        next.add(relPath);
        return next;
      });
      try {
        const entries = await api.listWorkspaceDir(workspace, relPath || null, hostId);
        if (
          workspaceGenRef.current !== wsGen ||
          dirReqIdsRef.current.get(relPath) !== reqId
        ) {
          return;
        }
        setDirCache((prev) => ({ ...prev, [relPath]: entries }));
        if (relPath === "") setDirError(null);
        // Auto-expand single-subdirectory chains (e.g. apps/desktop/src-tauri/src)
        if (
          visibleRef.current &&
          autoExpandSingleChild &&
          depth < 6 &&
          entries.length === 1 &&
          entries[0].is_dir &&
          !entries[0].ignored
        ) {
          const only = entries[0];
          setExpandedDirs((prev) => {
            const next = new Set(prev);
            next.add(only.path);
            return next;
          });
          void fetchDir(only.path, true, depth + 1);
        }
      } catch (e) {
        if (
          workspaceGenRef.current !== wsGen ||
          dirReqIdsRef.current.get(relPath) !== reqId
        ) {
          return;
        }
        if (relPath === "") setDirError(String(e));
      } finally {
        if (
          workspaceGenRef.current === wsGen &&
          dirReqIdsRef.current.get(relPath) === reqId
        ) {
          setLoadingDirs((prev) => {
            const next = new Set(prev);
            next.delete(relPath);
            return next;
          });
        }
      }
    },
    [hostId, workspace]
  );

  // Load workspace root directory whenever Files pane is active
  useEffect(() => {
    if (!visible || mode !== "files" || !workspace || dirError) return;
    if (dirCache[""] === undefined && !loadingDirs.has("")) {
      void fetchDir("", false);
    }
  }, [dirCache, dirError, fetchDir, loadingDirs, mode, visible, workspace]);

  // Debounced repo-wide fuzzy filter for Files pane
  useEffect(() => {
    if (!visible || mode !== "files" || !workspace) return;
    const q = fileFilter.trim();
    if (!q) {
      setFilterResults([]);
      setLoadingFilter(false);
      return;
    }
    let cancelled = false;
    setLoadingFilter(true);
    const timer = window.setTimeout(() => {
      api
        .listWorkspaceFiles(workspace, q, hostId)
        .then((res) => {
          if (!cancelled) setFilterResults(res);
        })
        .catch(() => {
          if (!cancelled) setFilterResults([]);
        })
        .finally(() => {
          if (!cancelled) setLoadingFilter(false);
        });
    }, 110);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [fileFilter, hostId, mode, visible, workspace]);

  // Load selected file content in Files pane
  const loadFile = useCallback(
    async (relPath: string) => {
      if (!workspace) return;
      const reqId = ++fileReqIdRef.current;
      const wsGen = workspaceGenRef.current;
      setLoadingFile(true);
      setFileError(null);
      try {
        const res = await api.readWorkspaceFile(workspace, relPath, hostId);
        if (fileReqIdRef.current === reqId && workspaceGenRef.current === wsGen) {
          setFileData(res);
        }
      } catch (e) {
        if (fileReqIdRef.current === reqId && workspaceGenRef.current === wsGen) {
          setFileData(null);
          setFileError(String(e));
        }
      } finally {
        if (fileReqIdRef.current === reqId && workspaceGenRef.current === wsGen) {
          setLoadingFile(false);
        }
      }
    },
    [hostId, workspace]
  );

  useEffect(() => {
    if (!visible || mode !== "files" || !selectedFilePath) return;
    void loadFile(selectedFilePath);
  }, [loadFile, mode, selectedFilePath, visible]);

  const toggleExplorerDir = (entryPath: string, targetPath: string) => {
    const isExpanded = expandedDirs.has(targetPath);
    if (isExpanded) {
      setExpandedDirs((prev) => {
        const next = new Set(prev);
        next.delete(entryPath);
        next.delete(targetPath);
        const prefix = `${entryPath}/`;
        for (const p of prev) {
          if (p.startsWith(prefix) && (targetPath === p || targetPath.startsWith(`${p}/`))) {
            next.delete(p);
          }
        }
        return next;
      });
    } else {
      setExpandedDirs((prev) => {
        const next = new Set(prev);
        next.add(targetPath);
        return next;
      });
      if (dirCache[targetPath] === undefined) {
        void fetchDir(targetPath, true);
      } else {
        // Re-expand any single-child chain already in cache
        let cur = targetPath;
        const toAdd: string[] = [];
        for (let depth = 0; depth < 6; depth++) {
          const children = dirCache[cur];
          if (children && children.length === 1 && children[0].is_dir && !children[0].ignored) {
            cur = children[0].path;
            toAdd.push(cur);
          } else {
            break;
          }
        }
        if (toAdd.length > 0) {
          setExpandedDirs((prev) => {
            const next = new Set(prev);
            for (const p of toAdd) next.add(p);
            return next;
          });
          if (dirCache[cur] === undefined) {
            void fetchDir(cur, true);
          }
        }
      }
    }
  };

  const toggleTreeView = () => {
    setTreeView((prev) => {
      const next = !prev;
      try {
        localStorage.setItem("bob-git-tree-view", String(next));
      } catch {
        // ignore
      }
      return next;
    });
  };

  const toggleDir = (dirPath: string) => {
    setCollapsedDirs((prev) => {
      const next = new Set(prev);
      if (next.has(dirPath)) next.delete(dirPath);
      else next.add(dirPath);
      return next;
    });
  };

  const startFilesResize = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    resizeCleanupRef.current?.();
    const startX = e.clientX;
    const startWidth = filesWidth;
    let latest = startWidth;
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    setResizing(true);

    const onMove = (ev: MouseEvent) => {
      latest = clampFilesWidth(startWidth + (ev.clientX - startX));
      setFilesWidth(latest);
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.userSelect = prevUserSelect;
      resizeCleanupRef.current = null;
    };
    const onUp = () => {
      cleanup();
      setResizing(false);
      try {
        localStorage.setItem("bob-git-files-width", String(latest));
      } catch {
        // ignore
      }
    };
    resizeCleanupRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  // Default to the first dirty file initially or if the selected file disappeared,
  // while never snapping back if the user explicitly chose "All changes".
  useEffect(() => {
    if (mode !== "changes" || !status) return;
    if (selectedPath !== null && !files.some((f) => f.path === selectedPath)) {
      setSelectedPath(files[0]?.path ?? null);
    } else if (
      !hasAutoSelectedRef.current &&
      !userPickedAllRef.current &&
      initialPath === undefined &&
      selectedPath === null &&
      files.length > 0
    ) {
      hasAutoSelectedRef.current = true;
      setSelectedPath(files[0].path);
    }
  }, [files, initialPath, mode, selectedPath, status]);

  const loadDiff = useCallback(
    async (path: string | null) => {
      if (!workspace) return;
      const reqId = ++diffReqIdRef.current;
      const wsGen = workspaceGenRef.current;
      setLoadingDiff(true);
      try {
        const text = await api.getGitDiff(workspace, path, hostId);
        if (diffReqIdRef.current === reqId && workspaceGenRef.current === wsGen) {
          setDiffText(text);
        }
      } catch (e) {
        if (diffReqIdRef.current === reqId && workspaceGenRef.current === wsGen) {
          setDiffText(`Unable to load diff: ${String(e)}`);
        }
      } finally {
        if (diffReqIdRef.current === reqId && workspaceGenRef.current === wsGen) {
          setLoadingDiff(false);
        }
      }
    },
    [hostId, workspace]
  );

  useEffect(() => {
    if (!visible || mode !== "changes") return;
    void loadDiff(selectedPath);
  }, [loadDiff, mode, selectedPath, status, visible]);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await onRefreshStatus();
      if (!visibleRef.current) return;
      if (mode === "changes") {
        await loadDiff(selectedPath);
      } else {
        const dirsToReload = ["", ...Array.from(expandedDirs)];
        await Promise.all(dirsToReload.map((d) => fetchDir(d, false)));
        if (selectedFilePath && visibleRef.current) {
          await loadFile(selectedFilePath);
        }
      }
    } finally {
      setRefreshing(false);
    }
  };

  const handleCopyPath = async (path: string) => {
    try {
      await navigator.clipboard.writeText(path);
      setCopied(true);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopied(false);
      }, 1200);
    } catch {
      // ignore clipboard failures
    }
  };

  const selectFileDiff = (path: string | null) => {
    userPickedAllRef.current = path === null;
    hasAutoSelectedRef.current = true;
    setSelectedPath(path);
  };

  const openFileFromChanges = (path: string) => {
    onOpenSiblingTab?.("files", path);
  };

  const openDiffFromFiles = (path: string) => {
    onOpenSiblingTab?.("changes", path);
  };

  // Syntax-highlight the open file once per content/path change
  const fileCodeView = useMemo(() => {
    if (!fileData || fileData.is_binary || !fileData.content) return null;
    const rawLines = fileData.content.split("\n");
    if (rawLines.length > 0 && rawLines[rawLines.length - 1] === "") {
      rawLines.pop();
    }
    const lang = languageForPath(fileData.path);
    const highlighted = highlightCodeLines(rawLines, lang);
    return { rawLines, highlighted };
  }, [fileData]);

  if (!visible) return null;
  const diffLines = diffText ? diffText.split("\n") : [];
  const selectedGitFile = selectedPath ? gitFileByPath.get(selectedPath) ?? null : null;
  const selectedExplorerGitFile = selectedFilePath
    ? gitFileByPath.get(selectedFilePath) ?? null
    : null;

  const renderTreeNode = (node: CompactDirNode, depth: number): React.ReactNode => {
    const collapsed = collapsedDirs.has(node.path);
    return (
      <div key={node.path} className="git-tree-dir">
        <button
          type="button"
          className="git-dir-row"
          style={{ paddingLeft: 6 + depth * 12 }}
          onClick={() => toggleDir(node.path)}
          title={node.path}
        >
          {collapsed ? (
            <ChevronRight size={11} className="git-dir-caret" />
          ) : (
            <ChevronDown size={11} className="git-dir-caret" />
          )}
          {collapsed ? (
            <Folder size={13} className="git-dir-icon" />
          ) : (
            <FolderOpen size={13} className="git-dir-icon" />
          )}
          <span className="git-dir-label mono">{node.label}</span>
          <span className="git-file-count mono">{node.fileCount}</span>
        </button>
        {!collapsed && (
          <div className="git-tree-children">
            {node.dirs.map((sub) => renderTreeNode(sub, depth + 1))}
            {node.files.map((file) => {
              const badge = statusLetter(file);
              const slash = file.path.lastIndexOf("/");
              const name = slash >= 0 ? file.path.slice(slash + 1) : file.path;
              return (
                <div key={file.path} className="git-row-wrap">
                  <button
                    type="button"
                    className={`git-file-row compact ${selectedPath === file.path ? "selected" : ""}`}
                    style={{ paddingLeft: 18 + (depth + 1) * 12 }}
                    onClick={() => selectFileDiff(file.path)}
                    title={file.path}
                  >
                    <span className={`git-status-badge ${badge.cls} mono`}>{badge.code}</span>
                    <span className="git-file-name mono">{name}</span>
                  </button>
                  {onInsertMention && (
                    <button
                      type="button"
                      className="git-row-mention"
                      onClick={() => onInsertMention(file.path)}
                      title={`Mention @${file.path} in chat`}
                      aria-label={`Mention ${file.path} in chat`}
                    >
                      <AtSign size={11} />
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  };

  const renderExplorerEntries = (
    entries: WorkspaceDirEntryDto[],
    depth: number
  ): React.ReactNode => {
    return entries.map((entry) => {
      if (entry.is_dir) {
        // Compact expanded single-subdirectory chains (JetBrains style)
        let label = entry.name;
        let targetEntry = entry;
        while (expandedDirs.has(targetEntry.path)) {
          const children = dirCache[targetEntry.path];
          if (children && children.length === 1 && children[0].is_dir && !children[0].ignored) {
            targetEntry = children[0];
            label = `${label}/${targetEntry.name}`;
          } else {
            break;
          }
        }
        const isExpanded = expandedDirs.has(targetEntry.path);
        const isLoading = loadingDirs.has(targetEntry.path);
        const children = dirCache[targetEntry.path];
        const hasDirty = dirtyAncestorDirs.has(targetEntry.path);

        return (
          <div key={entry.path} className="git-tree-dir">
            <div className="git-row-wrap">
              <button
                type="button"
                className={`git-dir-row ${entry.ignored ? "ignored" : ""}`}
                style={{ paddingLeft: 6 + depth * 12 }}
                onClick={() => toggleExplorerDir(entry.path, targetEntry.path)}
                title={targetEntry.path}
              >
                {isLoading ? (
                  <Loader2 size={11} className="git-dir-caret spin" />
                ) : isExpanded ? (
                  <ChevronDown size={11} className="git-dir-caret" />
                ) : (
                  <ChevronRight size={11} className="git-dir-caret" />
                )}
                {isExpanded ? (
                  <FolderOpen size={13} className="git-dir-icon" />
                ) : (
                  <Folder size={13} className="git-dir-icon" />
                )}
                <span className="git-dir-label mono">{label}</span>
                {hasDirty && <span className="fs-dirty-dot" title="Contains uncommitted changes" />}
              </button>
              {onInsertMention && (
                <button
                  type="button"
                  className="git-row-mention"
                  onClick={() => onInsertMention(`${targetEntry.path}/`)}
                  title={`Mention @${targetEntry.path}/ in chat`}
                  aria-label={`Mention ${targetEntry.path} in chat`}
                >
                  <AtSign size={11} />
                </button>
              )}
            </div>
            {isExpanded && children && (
              <div className="git-tree-children">
                {children.length === 0 ? (
                  <div
                    className="fs-empty-dir"
                    style={{ paddingLeft: 24 + (depth + 1) * 12 }}
                  >
                    (empty)
                  </div>
                ) : (
                  renderExplorerEntries(children, depth + 1)
                )}
              </div>
            )}
          </div>
        );
      }

      const gitFile = gitFileByPath.get(entry.path);
      const badge = gitFile ? statusLetter(gitFile) : null;
      const isCode = Boolean(languageForPath(entry.path));
      return (
        <div key={entry.path} className="git-row-wrap">
          <button
            type="button"
            className={`git-file-row compact ${selectedFilePath === entry.path ? "selected" : ""} ${
              entry.ignored ? "ignored" : ""
            }`}
            style={{ paddingLeft: 18 + depth * 12 }}
            onClick={() => setSelectedFilePath(entry.path)}
            title={entry.path}
          >
            {isCode ? (
              <FileCode2 size={13} className="fs-file-icon" />
            ) : (
              <FileText size={13} className="fs-file-icon" />
            )}
            <span className="git-file-name mono">{entry.name}</span>
            {badge && (
              <span className={`git-status-badge ${badge.cls} mono`} style={{ marginLeft: "auto" }}>
                {badge.code}
              </span>
            )}
          </button>
          {onInsertMention && (
            <button
              type="button"
              className="git-row-mention"
              onClick={() => onInsertMention(entry.path)}
              title={`Mention @${entry.path} in chat`}
              aria-label={`Mention ${entry.path} in chat`}
            >
              <AtSign size={11} />
            </button>
          )}
        </div>
      );
    });
  };

  return (
    <div className={`wb-git-embedded ${resizing ? "resizing" : ""}`}>
      <div className="git-drawer-head embedded">
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
          {status?.branch && (
            <span className="badge badge-neutral mono">
              <GitBranch size={10} />
              {status.branch}
            </span>
          )}
          {status && (status.ahead > 0 || status.behind > 0) && (
            <span className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
              {status.ahead > 0 ? `↑${status.ahead}` : ""}
              {status.ahead > 0 && status.behind > 0 ? " " : ""}
              {status.behind > 0 ? `↓${status.behind}` : ""}
            </span>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          {mode === "changes" && (
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
              onClick={toggleTreeView}
              title={treeView ? "Switch to flat file list" : "Group files by directory tree"}
            >
              {treeView ? <FolderTree size={12} /> : <List size={12} />}
              {treeView ? "Tree" : "Flat"}
            </button>
          )}
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
            onClick={handleRefresh}
            title={mode === "changes" ? "Refresh git status & diff" : "Refresh workspace files"}
          >
            <RefreshCw size={12} className={refreshing ? "spin" : ""} />
            Refresh
          </button>
        </div>
      </div>

      <div
        ref={bodyRef}
        className="git-drawer-body"
        style={{ gridTemplateColumns: `${filesWidth}px 6px minmax(0, 1fr)` }}
      >
        {mode === "changes" ? (
          <div className="git-file-list">
            <button
              type="button"
              className={`git-file-row ${selectedPath === null ? "selected" : ""}`}
              onClick={() => selectFileDiff(null)}
            >
              <FileDiff size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
              <span className="git-file-name">All changes</span>
              <span className="git-file-count mono">{status?.dirty ?? 0}</span>
            </button>

            {files.length === 0 ? (
              <div className="git-empty-list">Working tree is clean</div>
            ) : treeView ? (
              <>
                {tree.dirs.map((dir) => renderTreeNode(dir, 0))}
                {tree.rootFiles.map((file) => {
                  const badge = statusLetter(file);
                  return (
                    <div key={file.path} className="git-row-wrap">
                      <button
                        type="button"
                        className={`git-file-row compact ${selectedPath === file.path ? "selected" : ""}`}
                        onClick={() => selectFileDiff(file.path)}
                        title={file.path}
                      >
                        <span className={`git-status-badge ${badge.cls} mono`}>{badge.code}</span>
                        <span className="git-file-name mono">{file.path}</span>
                      </button>
                      {onInsertMention && (
                        <button
                          type="button"
                          className="git-row-mention"
                          onClick={() => onInsertMention(file.path)}
                          title={`Mention @${file.path} in chat`}
                          aria-label={`Mention ${file.path} in chat`}
                        >
                          <AtSign size={11} />
                        </button>
                      )}
                    </div>
                  );
                })}
              </>
            ) : (
              files.map((file) => {
                const badge = statusLetter(file);
                const slash = file.path.lastIndexOf("/");
                const name = slash >= 0 ? file.path.slice(slash + 1) : file.path;
                const dir = slash >= 0 ? file.path.slice(0, slash) : "";
                return (
                  <div key={file.path} className="git-row-wrap">
                    <button
                      type="button"
                      className={`git-file-row ${selectedPath === file.path ? "selected" : ""}`}
                      onClick={() => selectFileDiff(file.path)}
                      title={file.path}
                    >
                      <span className={`git-status-badge ${badge.cls} mono`}>{badge.code}</span>
                      <div className="git-file-meta">
                        <span className="git-file-name mono">{name}</span>
                        {dir && <span className="git-file-dir mono">{dir}</span>}
                      </div>
                    </button>
                    {onInsertMention && (
                      <button
                        type="button"
                        className="git-row-mention"
                        onClick={() => onInsertMention(file.path)}
                        title={`Mention @${file.path} in chat`}
                        aria-label={`Mention ${file.path} in chat`}
                      >
                        <AtSign size={11} />
                      </button>
                    )}
                  </div>
                );
              })
            )}
          </div>
        ) : (
          <div className="git-file-list">
            <div className="fs-filter-wrap">
              <Search size={12} className="fs-filter-icon" />
              <input
                type="text"
                className="fs-filter-input"
                placeholder="Filter files…"
                value={fileFilter}
                onChange={(e) => setFileFilter(e.target.value)}
              />
              {fileFilter && (
                <button
                  type="button"
                  className="fs-filter-clear"
                  onClick={() => setFileFilter("")}
                  title="Clear filter"
                >
                  <X size={11} />
                </button>
              )}
            </div>

            {fileFilter.trim() ? (
              loadingFilter ? (
                <div className="git-empty-list">
                  <Loader2 size={12} className="spin" /> Searching…
                </div>
              ) : filterResults.length === 0 ? (
                <div className="git-empty-list">No matching files</div>
              ) : (
                filterResults.map((path) => {
                  const slash = path.lastIndexOf("/");
                  const name = slash >= 0 ? path.slice(slash + 1) : path;
                  const dir = slash >= 0 ? path.slice(0, slash) : "";
                  const gitFile = gitFileByPath.get(path);
                  const badge = gitFile ? statusLetter(gitFile) : null;
                  return (
                    <div key={path} className="git-row-wrap">
                      <button
                        type="button"
                        className={`git-file-row ${selectedFilePath === path ? "selected" : ""}`}
                        onClick={() => setSelectedFilePath(path)}
                        title={path}
                      >
                        <FileCode2 size={13} className="fs-file-icon" />
                        <div className="git-file-meta">
                          <span className="git-file-name mono">{name}</span>
                          {dir && <span className="git-file-dir mono">{dir}</span>}
                        </div>
                        {badge && (
                          <span className={`git-status-badge ${badge.cls} mono`}>{badge.code}</span>
                        )}
                      </button>
                      {onInsertMention && (
                        <button
                          type="button"
                          className="git-row-mention"
                          onClick={() => onInsertMention(path)}
                          title={`Mention @${path} in chat`}
                          aria-label={`Mention ${path} in chat`}
                        >
                          <AtSign size={11} />
                        </button>
                      )}
                    </div>
                  );
                })
              )
            ) : dirError ? (
              <div className="git-empty-list">{dirError}</div>
            ) : loadingDirs.has("") && !dirCache[""] ? (
              <div className="git-empty-list">
                <Loader2 size={12} className="spin" /> Loading files…
              </div>
            ) : (dirCache[""]?.length ?? 0) === 0 ? (
              <div className="git-empty-list">Directory is empty</div>
            ) : (
              renderExplorerEntries(dirCache[""] ?? [], 0)
            )}
          </div>
        )}

        <div
          className={`git-files-resize-handle ${resizing ? "dragging" : ""}`}
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize file list"
          title="Drag to resize file list · double-click to reset"
          onMouseDown={startFilesResize}
          onDoubleClick={() => {
            const reset = clampFilesWidth(GIT_FILES_DEFAULT_WIDTH);
            setFilesWidth(reset);
            try {
              localStorage.setItem("bob-git-files-width", String(reset));
            } catch {
              // ignore
            }
          }}
        />

        {mode === "changes" ? (
          <div className="git-diff-pane">
            <div className="git-diff-toolbar">
              <span
                className="mono git-diff-target"
                title={selectedPath ?? "All uncommitted changes"}
              >
                {selectedPath ?? "All uncommitted changes (HEAD)"}
              </span>
              {selectedPath && (
                <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                  {selectedGitFile?.status !== "deleted" && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                      onClick={() => openFileFromChanges(selectedPath)}
                      title="Open full file in Files viewer"
                    >
                      <FileCode2 size={11} />
                      File
                    </button>
                  )}
                  {onInsertMention && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                      onClick={() => onInsertMention(selectedPath)}
                      title="Insert @path into prompt"
                    >
                      <AtSign size={11} />
                      Mention
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                    onClick={() => void handleCopyPath(selectedPath)}
                    title="Copy relative path"
                  >
                    {copied ? <Check size={11} color="var(--green)" /> : <Copy size={11} />}
                    {copied ? "Copied" : "Copy"}
                  </button>
                </div>
              )}
            </div>

            <div className="git-diff-scroll">
              {loadingDiff ? (
                <div className="git-diff-empty">
                  <Loader2 size={14} className="spin" />
                  <span>Loading diff…</span>
                </div>
              ) : !diffText.trim() ? (
                <div className="git-diff-empty">No uncommitted diff to display</div>
              ) : (
                <div className="diff-box">
                  {diffLines.map((line, i) => {
                    let cls = "ctx";
                    if (
                      line.startsWith("+++") ||
                      line.startsWith("---") ||
                      line.startsWith("diff --git") ||
                      line.startsWith("index ")
                    ) {
                      cls = "meta";
                    } else if (line.startsWith("@@")) {
                      cls = "hunk";
                    } else if (line.startsWith("+")) {
                      cls = "add";
                    } else if (line.startsWith("-")) {
                      cls = "del";
                    }
                    return (
                      <div key={i} className={`diff-line ${cls}`}>
                        {line || " "}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        ) : (
          <div className="git-diff-pane">
            <div className="git-diff-toolbar">
              <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                <span
                  className="mono git-diff-target"
                  title={selectedFilePath ?? "Select a file"}
                >
                  {selectedFilePath ?? "Select a file to inspect"}
                </span>
                {fileData && !loadingFile && (
                  <span className="fs-viewer-meta mono">
                    {!fileData.is_binary && `${fileData.line_count} lines · `}
                    {formatBytes(fileData.size)}
                    {fileData.truncated ? " · truncated" : ""}
                  </span>
                )}
              </div>
              {selectedFilePath && (
                <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                  {selectedExplorerGitFile && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                      onClick={() => openDiffFromFiles(selectedFilePath)}
                      title="View uncommitted diff for this file"
                    >
                      <FileDiff size={11} />
                      Diff
                    </button>
                  )}
                  {onInsertMention && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                      onClick={() => onInsertMention(selectedFilePath)}
                      title="Insert @path into prompt"
                    >
                      <AtSign size={11} />
                      Mention
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                    onClick={() => void handleCopyPath(selectedFilePath)}
                    title="Copy relative path"
                  >
                    {copied ? <Check size={11} color="var(--green)" /> : <Copy size={11} />}
                    {copied ? "Copied" : "Copy"}
                  </button>
                </div>
              )}
            </div>

            <div className="git-diff-scroll">
              {!selectedFilePath ? (
                <div className="git-diff-empty">
                  Choose a file from the tree or search to inspect it
                </div>
              ) : loadingFile ? (
                <div className="git-diff-empty">
                  <Loader2 size={14} className="spin" />
                  <span>Loading file…</span>
                </div>
              ) : fileError ? (
                <div className="git-diff-empty">{fileError}</div>
              ) : fileData?.is_binary ? (
                <div className="git-diff-empty">
                  Binary file ({formatBytes(fileData.size)}) — preview not available
                </div>
              ) : !fileCodeView || fileCodeView.rawLines.length === 0 ? (
                <div className="git-diff-empty">Empty file</div>
              ) : (
                <div className="read-code-box hljs fs-code-view">
                  {fileCodeView.rawLines.map((line, i) => (
                    <div key={i} className="read-code-row">
                      <span className="read-line-num">{i + 1}</span>
                      {fileCodeView.highlighted &&
                      fileCodeView.highlighted[i] !== undefined ? (
                        <span
                          className="read-line-text"
                          dangerouslySetInnerHTML={{
                            __html: fileCodeView.highlighted[i] || " ",
                          }}
                        />
                      ) : (
                        <span className="read-line-text">{line || " "}</span>
                      )}
                    </div>
                  ))}
                  {fileData?.truncated && (
                    <div className="read-code-trailer" style={{ paddingLeft: 54 }}>
                      … file preview truncated at 512 KiB ({formatBytes(fileData.size)} total)
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
