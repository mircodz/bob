import React, { useCallback, useEffect, useState } from "react";
import { AtSign, Check, Copy, FileDiff, GitBranch, Loader2, RefreshCw, X } from "lucide-react";
import { api } from "../api/tauri";
import type { GitFileDto, GitStatusDto } from "../types/bob";

interface GitChangesDrawerProps {
  workspace: string;
  status: GitStatusDto | null;
  initialPath?: string | null;
  onRefreshStatus: () => Promise<void> | void;
  onInsertMention?: (path: string) => void;
  onClose: () => void;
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
  workspace,
  status,
  initialPath,
  onRefreshStatus,
  onInsertMention,
  onClose,
}) => {
  const [selectedPath, setSelectedPath] = useState<string | null>(initialPath ?? null);
  const [diffText, setDiffText] = useState<string>("");
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [copied, setCopied] = useState(false);

  const files = status?.files ?? [];

  useEffect(() => {
    if (initialPath !== undefined) {
      setSelectedPath(initialPath);
    }
  }, [initialPath]);

  // Default to the first dirty file if current selection disappeared.
  useEffect(() => {
    if (selectedPath !== null && !files.some((f) => f.path === selectedPath)) {
      setSelectedPath(files[0]?.path ?? null);
    } else if (
      initialPath === undefined &&
      selectedPath === null &&
      files.length > 0 &&
      diffText === ""
    ) {
      setSelectedPath(files[0].path);
    }
  }, [diffText, files, initialPath, selectedPath]);

  const loadDiff = useCallback(
    async (path: string | null) => {
      if (!workspace) return;
      setLoadingDiff(true);
      try {
        const text = await api.getGitDiff(workspace, path);
        setDiffText(text);
      } catch (e) {
        setDiffText(`Unable to load diff: ${String(e)}`);
      } finally {
        setLoadingDiff(false);
      }
    },
    [workspace]
  );

  useEffect(() => {
    void loadDiff(selectedPath);
  }, [loadDiff, selectedPath, status?.dirty]);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await onRefreshStatus();
      await loadDiff(selectedPath);
    } finally {
      setRefreshing(false);
    }
  };

  const handleCopyPath = async (path: string) => {
    try {
      await navigator.clipboard.writeText(path);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    } catch {
      // ignore clipboard failures
    }
  };

  const diffLines = diffText ? diffText.split("\n") : [];

  return (
    <div className="drawer-backdrop" onClick={onClose}>
      <aside className="git-drawer" onClick={(e) => e.stopPropagation()}>
        <div className="git-drawer-head">
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <GitBranch size={15} color="var(--accent-text)" />
            <span className="git-drawer-title">Workspace Changes</span>
            {status?.branch && (
              <span className="badge badge-neutral mono">{status.branch}</span>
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
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 26, padding: "0 8px", fontSize: 11.5 }}
              onClick={handleRefresh}
              title="Refresh git status & diff"
            >
              <RefreshCw size={12} className={refreshing ? "spin" : ""} />
              Refresh
            </button>
            <button
              type="button"
              className="btn-ghost"
              style={{ width: 26, height: 26, padding: 0 }}
              onClick={onClose}
              title="Close (Esc)"
            >
              <X size={14} />
            </button>
          </div>
        </div>

        <div className="git-drawer-body">
          <div className="git-file-list">
            <button
              type="button"
              className={`git-file-row ${selectedPath === null ? "selected" : ""}`}
              onClick={() => setSelectedPath(null)}
            >
              <FileDiff size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
              <span className="git-file-name">All changes</span>
              <span className="git-file-count mono">{status?.dirty ?? 0}</span>
            </button>

            {files.length === 0 ? (
              <div className="git-empty-list">Working tree is clean</div>
            ) : (
              files.map((file) => {
                const badge = statusLetter(file);
                const slash = file.path.lastIndexOf("/");
                const name = slash >= 0 ? file.path.slice(slash + 1) : file.path;
                const dir = slash >= 0 ? file.path.slice(0, slash) : "";
                return (
                  <button
                    key={file.path}
                    type="button"
                    className={`git-file-row ${selectedPath === file.path ? "selected" : ""}`}
                    onClick={() => setSelectedPath(file.path)}
                    title={file.path}
                  >
                    <span className={`git-status-badge ${badge.cls} mono`}>{badge.code}</span>
                    <div className="git-file-meta">
                      <span className="git-file-name mono">{name}</span>
                      {dir && <span className="git-file-dir mono">{dir}</span>}
                    </div>
                  </button>
                );
              })
            )}
          </div>

          <div className="git-diff-pane">
            <div className="git-diff-toolbar">
              <span className="mono git-diff-target" title={selectedPath ?? "All uncommitted changes"}>
                {selectedPath ?? "All uncommitted changes (HEAD)"}
              </span>
              {selectedPath && (
                <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                  {onInsertMention && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 24, padding: "0 7px", fontSize: 11.5 }}
                      onClick={() => {
                        onInsertMention(selectedPath);
                        onClose();
                      }}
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
                    if (line.startsWith("+++") || line.startsWith("---") || line.startsWith("diff --git") || line.startsWith("index ")) {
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
        </div>
      </aside>
    </div>
  );
};
