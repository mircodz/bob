import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowLeft,
  AtSign,
  BarChart3,
  Bot,
  Brain,
  Check,
  CheckCheck,
  ChevronDown,
  ChevronRight,
  Compass,
  CornerDownLeft,
  Eye,
  FileText,
  Folder,
  FolderOpen,
  GitBranch,
  ImagePlus,
  Layers,
  Loader2,
  Mic,
  MicOff,
  Minimize2,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Search,
  Send,
  Shield,
  Square,
  Terminal,
  X,
  Zap,
} from "lucide-react";
import { api } from "./api/tauri";
import { ActivityBar } from "./components/ActivityBar";
import {
  RightWorkbench,
  type WorkbenchKind,
  type WorkbenchTab,
} from "./components/RightWorkbench";
import type {
  TerminalPaneHandle,
  TerminalSnapshot,
} from "./components/TerminalPane";
import {
  CommandPalette,
  type PaletteAction,
} from "./components/CommandPalette";
import {
  FilePopover,
  SlashArgPopover,
  SlashPopover,
  type MentionSpecialItem,
  type SlashArgOption,
  type SlashSuggestion,
} from "./components/ComposerPopover";
import { JobsModal } from "./components/JobsModal";
import { MemoryView } from "./components/MemoryView";
import { InspectorModal, NewSessionModal } from "./components/Modals";
import { PromptDeck, TodoShelf } from "./components/PromptDeck";
import { ProviderOnboarding } from "./components/ProviderOnboarding";
import { SelectMenu } from "./components/SelectMenu";
import { SessionDiagnosticsView } from "./components/SessionDiagnosticsView";
import { SettingsModal, type SettingsTab } from "./components/SettingsModal";
import { StatsView } from "./components/StatsView";
import { TabBar, type OpenTab } from "./components/TabBar";
import { TranscriptView } from "./components/TranscriptView";
import type {
  BootstrapDto,
  ClipboardImageDto,
  Entry,
  GitStatusDto,
  ImageAttachmentInput,
  JobSummary,
  LiveSnapshotDto,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionMode,
  ProviderAuthStatusDto,
  ReasoningEffort,
  SessionSummary,
  SessionTabStatus,
  ThreadTurn,
  View,
  VoiceInstallProgressDto,
  VoiceStatusDto,
  WorkspaceGroupDto,
} from "./types/bob";
import {
  extractTodosFromEntries,
  formatBytes,
  formatRelativeTime,
  formatTokens,
  modelProvider,
  shortModelName,
  workspaceName,
} from "./utils/format";

const REASONING_LEVELS: ReasoningEffort[] = ["off", "low", "medium", "high", "max"];
const REASONING_SHORT: Record<ReasoningEffort, string> = {
  off: "Off",
  low: "Low",
  medium: "Med",
  high: "High",
  max: "Max",
};
const REASONING_DESC: Record<ReasoningEffort, string> = {
  off: "No extended thinking",
  low: "Fast, light reasoning",
  medium: "Balanced depth & speed",
  high: "Deep multi-step reasoning",
  max: "Maximum reasoning budget",
};
const PAGE_SIZE = 80;
const OLDER_PAGE_SIZE = 100;
const NEWER_PAGE_SIZE = 80;

function hasEarlierHistory(entries: Entry[], pageSize: number): boolean {
  return entries.length >= pageSize && (entries[0]?.sequence ?? 0) > 1;
}

function mergeDisplacedEntries(
  older: Entry[],
  prevEntries: Entry[] | undefined,
  nextEntries: Entry[]
): Entry[] {
  if (!prevEntries || prevEntries.length === 0 || nextEntries.length === 0) return older;
  const nextFirstSeq = nextEntries[0].sequence;
  const displaced = prevEntries.filter((e) => e.sequence < nextFirstSeq);
  if (displaced.length === 0) return older;
  const seen = new Set(older.map((e) => e.sequence));
  const extra = displaced.filter((e) => !seen.has(e.sequence));
  if (extra.length === 0) return older;
  return [...older, ...extra];
}
const MAX_PENDING_IMAGES = 8;
const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
const ALLOWED_IMAGE_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/jpg",
  "image/webp",
  "image/gif",
]);
const IMAGE_PATH_EXT_RE = /\.(png|jpe?g|webp|gif|tiff?|bmp)['"]?$/i;
const IS_MAC =
  typeof navigator !== "undefined" &&
  navigator.platform.toLowerCase().includes("mac");

function compactModelLabel(modelId: string, showProvider = false): string {
  const short = shortModelName(modelId).replace(/^claude-/i, "");
  if (!showProvider) return short;
  const provider = modelProvider(modelId);
  return provider ? `${provider}:${short}` : short;
}

function clipboardDtoToPendingImage(img: ClipboardImageDto): PendingImage {
  const mime = img.media_type === "image/jpg" ? "image/jpeg" : img.media_type;
  return {
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    filename: img.filename || "clipboard.png",
    mediaType: mime,
    dataBase64: img.data_base64,
    dataUrl: `data:${mime};base64,${img.data_base64}`,
    bytes: img.bytes,
  };
}

type ThemeMode = "light" | "dark";

interface PendingImage {
  id: string;
  filename: string;
  mediaType: string;
  dataBase64: string;
  dataUrl: string;
  bytes: number;
}

interface InspectorState {
  title: string;
  text?: string;
  markdown?: boolean;
  imageUrl?: string;
  imageMeta?: string;
}

function readInitialTheme(): ThemeMode {
  const attr = document.documentElement.dataset.theme;
  if (attr === "light" || attr === "dark") return attr;
  return "dark";
}

function readInitialSidebarOpen(): boolean {
  try {
    const saved = localStorage.getItem("bob-sidebar-open");
    if (saved === "false") return false;
  } catch {
    // ignore
  }
  return true;
}

const SIDEBAR_MIN_WIDTH = 200;
const SIDEBAR_MAX_WIDTH = 440;
const SIDEBAR_DEFAULT_WIDTH = 276;

function clampSidebarWidth(w: number): number {
  if (!Number.isFinite(w)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, Math.round(w)));
}

function readInitialSidebarWidth(): number {
  try {
    const raw = localStorage.getItem("bob-sidebar-width");
    if (raw) {
      return clampSidebarWidth(Number(raw));
    }
  } catch {
    // ignore
  }
  return SIDEBAR_DEFAULT_WIDTH;
}

function readInitialCollapsedWorkspaces(): Set<string> {
  try {
    const raw = localStorage.getItem("bob-collapsed-workspaces-v1");
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) {
        return new Set(parsed.filter((x): x is string => typeof x === "string"));
      }
    }
  } catch {
    // ignore
  }
  return new Set();
}

function readFileAsImage(file: File): Promise<PendingImage> {
  return new Promise((resolve, reject) => {
    const rawMime = (file.type || "").toLowerCase();
    const mime = rawMime === "image/jpg" ? "image/jpeg" : rawMime;
    if (!ALLOWED_IMAGE_TYPES.has(mime)) {
      reject(new Error(`Unsupported image type "${mime || file.name}". Use PNG, JPEG, WebP, or GIF.`));
      return;
    }
    if (file.size === 0 || file.size > MAX_IMAGE_BYTES) {
      reject(
        new Error(
          `Image "${file.name || "pasted image"}" must be under ${formatBytes(MAX_IMAGE_BYTES)}.`
        )
      );
      return;
    }
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(`Failed to read ${file.name || "image"}`));
    reader.onload = () => {
      const dataUrl = typeof reader.result === "string" ? reader.result : "";
      const comma = dataUrl.indexOf(",");
      if (comma < 0) {
        reject(new Error("Invalid image data URL"));
        return;
      }
      const dataBase64 = dataUrl.slice(comma + 1);
      const ext = mime.split("/")[1]?.replace("jpeg", "jpg") || "png";
      const filename =
        file.name && file.name.trim()
          ? file.name.trim()
          : `pasted-image-${Date.now().toString(36)}.${ext}`;
      resolve({
        id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
        filename,
        mediaType: mime,
        dataBase64,
        dataUrl,
        bytes: file.size,
      });
    };
    reader.readAsDataURL(file);
  });
}

function mentionFileName(rawPath: string): string {
  const isDir = rawPath.endsWith("/");
  const clean = isDir ? rawPath.slice(0, -1) : rawPath;
  const slash = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
  const base = slash >= 0 ? clean.slice(slash + 1) : clean;
  return isDir ? `${base}/` : base;
}

interface TabState {
  opened: OpenedSessionDto;
  selectedThreadId: string;
  view: View;
  olderEntries: Entry[];
  newerEntries: Entry[];
  hasMoreBefore: boolean;
  hasMoreAfter: boolean;
  metadata: MetadataSnapshot | null;
  models: ModelInfo[];
  live: LiveSnapshotDto | null;
  draft: string;
  pendingImages: PendingImage[];
  pendingTerminals: Array<TerminalSnapshot & { id: string }>;
  pendingFiles: string[];
}

export const App: React.FC = () => {
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);
  const [sidebarOpen, setSidebarOpen] = useState<boolean>(readInitialSidebarOpen);
  const [sidebarWidth, setSidebarWidth] = useState<number>(readInitialSidebarWidth);
  const [resizingSidebar, setResizingSidebar] = useState(false);
  const [collapsedWorkspaces, setCollapsedWorkspaces] = useState<Set<string>>(
    readInitialCollapsedWorkspaces
  );
  const [workspaceGroups, setWorkspaceGroups] = useState<Record<string, WorkspaceGroupDto>>({});
  const [nav, setNav] = useState<"sessions" | "stats" | "memories" | "diagnostics">("sessions");
  const [bootstrap, setBootstrap] = useState<BootstrapDto | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [activeIds, setActiveIds] = useState<Set<string>>(new Set());
  const [nextBefore, setNextBefore] = useState<number | null>(null);
  const [search, setSearch] = useState("");
  const [loadingSessions, setLoadingSessions] = useState(true);

  const [openTabs, setOpenTabs] = useState<OpenTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);

  const [opened, setOpened] = useState<OpenedSessionDto | null>(null);
  const [selectedThreadId, setSelectedThreadId] = useState<string>("");
  const [view, setView] = useState<View | null>(null);
  const [olderEntries, setOlderEntries] = useState<Entry[]>([]);
  const [newerEntries, setNewerEntries] = useState<Entry[]>([]);
  const [hasMoreBefore, setHasMoreBefore] = useState(false);
  const [hasMoreAfter, setHasMoreAfter] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [loadingNewer, setLoadingNewer] = useState(false);
  const [highlightSequence, setHighlightSequence] = useState<number | null>(null);
  const [highlightToken, setHighlightToken] = useState(0);
  const [highlightAlign, setHighlightAlign] = useState<"center" | "start">("center");
  const [threadTurns, setThreadTurns] = useState<ThreadTurn[] | null>(null);
  const turnsCacheRef = useRef<Map<string, ThreadTurn[]>>(new Map());
  const [findOpen, setFindOpen] = useState(false);
  const [findFocusToken, setFindFocusToken] = useState(0);
  const [policyMenuOpen, setPolicyMenuOpen] = useState(false);
  const [metadata, setMetadata] = useState<MetadataSnapshot | null>(null);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [live, setLive] = useState<LiveSnapshotDto | null>(null);

  const [draft, setDraft] = useState("");
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  const [pendingTerminals, setPendingTerminals] = useState<
    Array<TerminalSnapshot & { id: string }>
  >([]);
  const [pendingFiles, setPendingFiles] = useState<string[]>([]);
  const terminalHandlesRef = useRef<Map<string, TerminalPaneHandle>>(new Map());
  const [dragActive, setDragActive] = useState(false);
  const [cursorPos, setCursorPos] = useState(0);
  const [sending, setSending] = useState(false);
  const [bannerError, setBannerError] = useState<string | null>(null);
  const [agentsOpen, setAgentsOpen] = useState(false);
  const [workbenchTabs, setWorkbenchTabs] = useState<WorkbenchTab[]>([]);
  const [activeWorkbenchTabId, setActiveWorkbenchTabId] = useState<string | null>(null);
  const workbenchTabsRef = useRef<WorkbenchTab[]>(workbenchTabs);
  workbenchTabsRef.current = workbenchTabs;
  const nextTerminalNumberRef = useRef(1);
  const nextPathTokenRef = useRef(1);
  const [newSessionOpen, setNewSessionOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [gitStatus, setGitStatus] = useState<GitStatusDto | null>(null);
  const [jobsModalOpen, setJobsModalOpen] = useState(false);

  const openWorkbenchKind = useCallback(
    (kind: WorkbenchKind, initialPath?: string | null) => {
      setNav("sessions");
      setAgentsOpen(true);
      const current = workbenchTabsRef.current;
      if (kind !== "terminal") {
        const existing = current.find((t) => t.kind === kind);
        if (existing) {
          setActiveWorkbenchTabId(existing.id);
          if (initialPath !== undefined) {
            const token = nextPathTokenRef.current++;
            setWorkbenchTabs((prev) =>
              prev.map((t) =>
                t.id === existing.id ? { ...t, initialPath, initialPathToken: token } : t
              )
            );
          }
          return;
        }
        const title =
          kind === "agents" ? "Agents" : kind === "files" ? "Files" : "Diffs";
        const id = `${kind}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
        const nextTab: WorkbenchTab = {
          id,
          kind,
          title,
          initialPath,
          initialPathToken: initialPath !== undefined ? nextPathTokenRef.current++ : undefined,
        };
        setWorkbenchTabs((prev) =>
          prev.some((t) => t.kind === kind) ? prev : [...prev, nextTab]
        );
        setActiveWorkbenchTabId(id);
        return;
      }
      const num = nextTerminalNumberRef.current++;
      const id = `terminal-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      const title = num > 1 ? `Terminal ${num}` : "Terminal";
      const nextTab: WorkbenchTab = {
        id,
        kind: "terminal",
        title,
        workspace: openedRef.current?.session.workspace ?? bootstrap?.default_workspace ?? "",
        terminalNumber: num,
      };
      setWorkbenchTabs((prev) => [...prev, nextTab]);
      setActiveWorkbenchTabId(id);
    },
    [bootstrap?.default_workspace]
  );

  const closeWorkbenchTab = useCallback((id: string) => {
    const current = workbenchTabsRef.current;
    const idx = current.findIndex((t) => t.id === id);
    if (idx < 0) return;
    const next = current.filter((t) => t.id !== id);
    if (!next.some((t) => t.kind === "terminal")) {
      nextTerminalNumberRef.current = 1;
    }
    setWorkbenchTabs(next);
    setActiveWorkbenchTabId((cur) => {
      if (cur !== id) return cur;
      if (next.length === 0) return null;
      return next[Math.min(idx, next.length - 1)].id;
    });
  }, []);

  const renameWorkbenchTab = useCallback((id: string, title: string) => {
    setWorkbenchTabs((prev) =>
      prev.map((t) => (t.id === id && t.title !== title ? { ...t, title } : t))
    );
  }, []);

  const activeSessionWorkspace = opened?.session.workspace ?? "";
  useEffect(() => {
    setWorkbenchTabs((prev) =>
      prev.some((t) => t.initialPath !== undefined)
        ? prev.map((t) => (t.initialPath !== undefined ? { ...t, initialPath: undefined } : t))
        : prev
    );
  }, [activeSessionWorkspace]);
  const [jobsModalInitialId, setJobsModalInitialId] = useState<string | null>(null);
  const [inspector, setInspector] = useState<InspectorState | null>(null);

  // Local Whisper voice dictation
  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusDto | null>(null);
  const [voiceState, setVoiceState] = useState<"idle" | "loading" | "listening" | "transcribing">(
    "idle"
  );
  const [voiceLevel, setVoiceLevel] = useState(0);
  const [voiceInstallProgress, setVoiceInstallProgress] =
    useState<VoiceInstallProgressDto | null>(null);
  const [remoteRunning, setRemoteRunning] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab | null>(null);
  const [authStatus, setAuthStatus] = useState<ProviderAuthStatusDto | null>(null);
  const openTabsStorageKeyRef = useRef<string>("bob-open-tabs-v1");

  useEffect(() => {
    api
      .remoteStatus()
      .then((s) => setRemoteRunning(s.running))
      .catch(() => {});
  }, []);

  // Composer inline popovers (/ commands, /cmd <args>, & @file completion)
  const [popoverDismissedFor, setPopoverDismissedFor] = useState<string | null>(null);
  const [popoverIndex, setPopoverIndex] = useState(0);
  const [tabCycle, setTabCycle] = useState<{
    cmd: string;
    baseQuery: string;
    lastFilled: string;
  } | null>(null);
  const [fileResults, setFileResults] = useState<string[]>([]);
  const [fileLoading, setFileLoading] = useState(false);

  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const policyMenuRef = useRef<HTMLDivElement>(null);
  const fileSearchGenRef = useRef(0);
  const gitTimerRef = useRef<number | null>(null);
  const lastGitWorkspaceRef = useRef<string | null>(null);
  const initialSearchSyncedRef = useRef(false);
  const loadingNewerRef = useRef(false);
  const sidebarResizeCleanupRef = useRef<(() => void) | null>(null);
  const selectedThreadRef = useRef(selectedThreadId);
  selectedThreadRef.current = selectedThreadId;
  const openedRef = useRef(opened);
  openedRef.current = opened;
  const activeTabIdRef = useRef(activeTabId);
  activeTabIdRef.current = activeTabId;
  const viewRef = useRef(view);
  viewRef.current = view;
  const olderEntriesRef = useRef(olderEntries);
  olderEntriesRef.current = olderEntries;
  const newerEntriesRef = useRef(newerEntries);
  newerEntriesRef.current = newerEntries;
  const hasMoreBeforeRef = useRef(hasMoreBefore);
  hasMoreBeforeRef.current = hasMoreBefore;
  const hasMoreAfterRef = useRef(hasMoreAfter);
  hasMoreAfterRef.current = hasMoreAfter;
  const metadataRef = useRef(metadata);
  metadataRef.current = metadata;
  const modelsRef = useRef(models);
  modelsRef.current = models;
  const liveRef = useRef(live);
  liveRef.current = live;
  const draftRef = useRef(draft);
  draftRef.current = draft;
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [draft, activeTabId, view]);
  const pendingImagesRef = useRef(pendingImages);
  pendingImagesRef.current = pendingImages;
  const pendingTerminalsRef = useRef(pendingTerminals);
  pendingTerminalsRef.current = pendingTerminals;
  const pendingFilesRef = useRef(pendingFiles);
  pendingFilesRef.current = pendingFiles;
  const openTabsRef = useRef(openTabs);
  openTabsRef.current = openTabs;
  const lastSeqRef = useRef<number>(-1);
  const refreshTimerRef = useRef<number | null>(null);
  const tabStateRef = useRef<Map<string, TabState>>(new Map());
  const tabStatusRef = useRef<Map<string, SessionTabStatus>>(new Map());

  const toggleSidebar = useCallback(() => {
    setSidebarOpen((prev) => {
      const next = !prev;
      try {
        localStorage.setItem("bob-sidebar-open", String(next));
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const setThemeExplicit = useCallback((next: ThemeMode) => {
    setTheme(next);
    document.documentElement.dataset.theme = next;
    try {
      localStorage.setItem("bob-theme", next);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    void api.syncWindowTheme(theme).catch(() => {});
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => {
      const next: ThemeMode = prev === "dark" ? "light" : "dark";
      document.documentElement.dataset.theme = next;
      try {
        localStorage.setItem("bob-theme", next);
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const saveActiveTabState = useCallback(() => {
    const curOpened = openedRef.current;
    const curView = viewRef.current;
    if (!curOpened || !curView) return;
    tabStateRef.current.set(curOpened.session.id, {
      opened: curOpened,
      selectedThreadId: selectedThreadRef.current || curOpened.session.thread,
      view: curView,
      olderEntries: olderEntriesRef.current,
      newerEntries: newerEntriesRef.current,
      hasMoreBefore: hasMoreBeforeRef.current,
      hasMoreAfter: hasMoreAfterRef.current,
      metadata: metadataRef.current,
      models: modelsRef.current,
      live: liveRef.current,
      draft: draftRef.current,
      pendingImages: pendingImagesRef.current,
      pendingTerminals: pendingTerminalsRef.current,
      pendingFiles: pendingFilesRef.current,
    });
  }, []);

  const upsertTabMeta = useCallback(
    (
      session: OpenedSessionDto["session"],
      mode: OpenedSessionDto["mode"],
      markRead = false
    ) => {
      setOpenTabs((prev) => {
        const idx = prev.findIndex((t) => t.sessionId === session.id);
        if (idx >= 0) {
          const next = [...prev];
          next[idx] = {
            ...next[idx],
            title: session.title || next[idx].title,
            workspace: session.workspace || next[idx].workspace,
            mode,
            unread: markRead ? false : next[idx].unread,
          };
          return next;
        }
        return [
          ...prev,
          {
            sessionId: session.id,
            title: session.title || "Untitled session",
            workspace: session.workspace,
            mode,
            status: "idle",
            waitingCount: 0,
            unread: false,
          },
        ];
      });
    },
    []
  );

  const restoreTabState = useCallback((state: TabState) => {
    setActiveTabId(state.opened.session.id);
    setOpened(state.opened);
    setSelectedThreadId(state.selectedThreadId);
    setView(state.view);
    setOlderEntries(state.olderEntries);
    setNewerEntries(state.newerEntries);
    setHasMoreBefore(state.hasMoreBefore);
    setHasMoreAfter(state.hasMoreAfter);
    setHighlightSequence(null);
    setMetadata(state.metadata);
    if (state.models.length > 0) setModels(state.models);
    setLive(state.live);
    setDraft(state.draft);
    setPendingImages(state.pendingImages);
    setPendingTerminals(state.pendingTerminals);
    setPendingFiles(state.pendingFiles);
    setCursorPos(state.draft.length);
    setBannerError(null);
    lastSeqRef.current = state.view.sequence;
    setNav("sessions");
    setOpenTabs((prev) =>
      prev.map((t) =>
        t.sessionId === state.opened.session.id ? { ...t, unread: false } : t
      )
    );
  }, []);

  const applyOpenedForTab = useCallback(
    (res: OpenedSessionDto, focusIfActiveOnly = false) => {
      const sid = res.session.id;
      const existing = tabStateRef.current.get(sid);
      const isFocused = !focusIfActiveOnly || activeTabIdRef.current === sid;
      const isFocusedActive = isFocused && activeTabIdRef.current === sid;
      const curSelectedThread = isFocusedActive
        ? selectedThreadRef.current || existing?.selectedThreadId || res.session.thread
        : existing?.selectedThreadId || res.session.thread;
      const curView = isFocusedActive ? (viewRef.current ?? existing?.view) : existing?.view;
      const curOlder = isFocusedActive ? olderEntriesRef.current : (existing?.olderEntries ?? []);
      const curNewer = isFocusedActive ? newerEntriesRef.current : (existing?.newerEntries ?? []);
      const curHasMoreAfter = isFocusedActive
        ? hasMoreAfterRef.current
        : (existing?.hasMoreAfter ?? false);
      const curHasMoreBefore = isFocusedActive
        ? hasMoreBeforeRef.current
        : (existing?.hasMoreBefore ?? false);
      const keepHistoricalWindow = Boolean(curHasMoreAfter);
      const keepExistingThreadEntries =
        curSelectedThread !== res.session.thread && Boolean(curView);
      const nextView =
        (keepHistoricalWindow || keepExistingThreadEntries) && curView
          ? { ...res.view, entries: curView.entries }
          : res.view;
      const nextOlder =
        keepHistoricalWindow || keepExistingThreadEntries
          ? curOlder
          : mergeDisplacedEntries(curOlder, curView?.entries, nextView.entries);
      const nextHasMoreBefore =
        curOlder.length > 0 || curHasMoreAfter || keepExistingThreadEntries
          ? curHasMoreBefore
          : hasEarlierHistory(nextView.entries, PAGE_SIZE);
      const nextState: TabState = {
        opened: res,
        selectedThreadId: curSelectedThread,
        view: nextView,
        olderEntries: nextOlder,
        newerEntries: curNewer,
        hasMoreBefore: nextHasMoreBefore,
        hasMoreAfter: curHasMoreAfter,
        metadata: res.metadata ?? existing?.metadata ?? null,
        models: res.models.length > 0 ? res.models : (existing?.models ?? modelsRef.current),
        live: existing?.live ?? null,
        draft: isFocusedActive ? draftRef.current : (existing?.draft ?? ""),
        pendingImages: isFocusedActive
          ? pendingImagesRef.current
          : (existing?.pendingImages ?? []),
        pendingTerminals: isFocusedActive
          ? pendingTerminalsRef.current
          : (existing?.pendingTerminals ?? []),
        pendingFiles: isFocusedActive
          ? pendingFilesRef.current
          : (existing?.pendingFiles ?? []),
      };
      tabStateRef.current.set(sid, nextState);
      upsertTabMeta(res.session, res.mode, isFocused);

      if (isFocused) {
        setActiveTabId(sid);
        setOpened(res);
        setSelectedThreadId(nextState.selectedThreadId);
        setView(nextState.view);
        setOlderEntries(nextState.olderEntries);
        setNewerEntries(nextState.newerEntries);
        setHasMoreBefore(nextState.hasMoreBefore);
        setHasMoreAfter(nextState.hasMoreAfter);
        setHighlightSequence(null);
        setMetadata(nextState.metadata);
        if (nextState.models.length > 0) setModels(nextState.models);
        setLive(nextState.live);
        setDraft(nextState.draft);
        setPendingImages(nextState.pendingImages);
        setPendingTerminals(nextState.pendingTerminals);
        setPendingFiles(nextState.pendingFiles);
        setBannerError(null);
        lastSeqRef.current = nextState.view.sequence;
        setNav("sessions");
      }
    },
    [upsertTabMeta]
  );

  const refreshSessionsList = useCallback(
    async (opts?: { search?: string; appendBefore?: number }) => {
      const q = opts?.search ?? search;
      setLoadingSessions(true);
      try {
        const res = await api.listSessions({
          search: q,
          before: opts?.appendBefore,
          limit: 50,
        });
        if (res.workspace_groups) {
          setWorkspaceGroups((prev) => ({ ...prev, ...res.workspace_groups }));
        }
        setNextBefore(res.page.next_before);
        if (opts?.appendBefore) {
          setActiveIds((prev) => {
            const next = new Set(prev);
            for (const id of res.active_session_ids) next.add(id);
            return next;
          });
          setSessions((prev) => {
            const seen = new Set(prev.map((s) => s.id));
            const extra = res.page.sessions.filter((s) => !seen.has(s.id));
            return extra.length > 0 ? [...prev, ...extra] : prev;
          });
        } else {
          setActiveIds(new Set(res.active_session_ids));
          setSessions(res.page.sessions);
        }
      } catch (e) {
        setBannerError(String(e));
      } finally {
        setLoadingSessions(false);
      }
    },
    [search]
  );

  // Instant multi-tab switch/open:
  // 1) Saves current tab's draft/attachments/view without shutting down its runtime.
  // 2) If already open in a tab, restores cached state in 0ms and silently refreshes.
  // 3) Otherwise previews in ~2ms, adds a tab, and attaches its runtime concurrently.
  const openSession = useCallback(
    async (sessionId: string) => {
      if (activeTabIdRef.current === sessionId && openedRef.current?.session.id === sessionId) {
        setBannerError(null);
        setNav("sessions");
        upsertTabMeta(openedRef.current.session, openedRef.current.mode, true);
        if (openedRef.current.mode === "live") {
          return;
        }
      } else {
        if (activeTabIdRef.current && activeTabIdRef.current !== sessionId) {
          saveActiveTabState();
        }
        setBannerError(null);
        setNav("sessions");

        const cached = tabStateRef.current.get(sessionId);
        if (cached) {
          activeTabIdRef.current = sessionId;
          restoreTabState(cached);
          upsertTabMeta(cached.opened.session, cached.opened.mode, true);
        } else {
          activeTabIdRef.current = sessionId;
          setActiveTabId(sessionId);
          try {
            const preview = await api.previewSession(sessionId);
            const previewDto: OpenedSessionDto = {
              mode: preview.in_use ? "read_only" : "connecting",
              session: preview.session,
              view: preview.view,
              metadata: null,
              models: modelsRef.current,
              warning: preview.in_use
                ? "Owned by another bob process (Live Inspect — read-only)"
                : null,
            };
            const previewState: TabState = {
              opened: previewDto,
              selectedThreadId: preview.session.thread,
              view: preview.view,
              olderEntries: [],
              newerEntries: [],
              hasMoreBefore: hasEarlierHistory(preview.view.entries, PAGE_SIZE),
              hasMoreAfter: false,
              metadata: null,
              models: modelsRef.current,
              live: null,
              draft: "",
              pendingImages: [],
              pendingTerminals: [],
              pendingFiles: [],
            };
            tabStateRef.current.set(sessionId, previewState);
            upsertTabMeta(preview.session, previewDto.mode, activeTabIdRef.current === sessionId);
            if (activeTabIdRef.current === sessionId) {
              restoreTabState(previewState);
            }
          } catch (e) {
            const msg = String(e);
            if (msg.includes("Query returned no rows") || msg.includes("not found")) {
              setOpenTabs((prev) => prev.filter((t) => t.sessionId !== sessionId));
              tabStateRef.current.delete(sessionId);
              tabStatusRef.current.delete(sessionId);
              if (activeTabIdRef.current === sessionId) {
                activeTabIdRef.current = null;
                setActiveTabId(null);
              }
            } else if (activeTabIdRef.current === sessionId) {
              setBannerError(msg);
            }
            return;
          }
        }
      }

      // Phase 2: attach or refresh live runtime concurrently for this tab
      try {
        const res = await api.openSession(sessionId);
        if (!res) return;
        // Guard against race if the tab was closed while opening
        const stillOpen = openTabsRef.current.some((t) => t.sessionId === sessionId);
        if (!stillOpen && activeTabIdRef.current !== sessionId) {
          void api.closeSession(sessionId);
          return;
        }
        applyOpenedForTab(res, true);
      } catch (e) {
        if (activeTabIdRef.current === sessionId) {
          setBannerError(String(e));
        }
      }
    },
    [applyOpenedForTab, restoreTabState, saveActiveTabState, upsertTabMeta]
  );

  const closeTab = useCallback(
    async (sessionId: string) => {
      const prevTabs = openTabsRef.current;
      const idx = prevTabs.findIndex((t) => t.sessionId === sessionId);
      if (idx < 0) return;

      const remaining = prevTabs.filter((t) => t.sessionId !== sessionId);
      openTabsRef.current = remaining;
      setOpenTabs(remaining);
      tabStateRef.current.delete(sessionId);
      tabStatusRef.current.delete(sessionId);

      if (activeTabIdRef.current === sessionId) {
        activeTabIdRef.current = null;
        const nextTab = remaining[Math.min(idx, remaining.length - 1)] ?? null;
        if (nextTab) {
          void openSession(nextTab.sessionId);
        } else {
          setActiveTabId(null);
          setOpened(null);
          setSelectedThreadId("");
          setView(null);
          setOlderEntries([]);
          setNewerEntries([]);
          setHasMoreBefore(false);
          setHasMoreAfter(false);
          setHighlightSequence(null);
          setFindOpen(false);
          setJobsModalOpen(false);
          setMetadata(null);
          setLive(null);
          setDraft("");
          setPendingImages([]);
          setPendingTerminals([]);
          setPendingFiles([]);
          setWorkbenchTabs([]);
          setActiveWorkbenchTabId(null);
          nextTerminalNumberRef.current = 1;
          setGitStatus(null);
          lastGitWorkspaceRef.current = null;
          lastSeqRef.current = -1;
        }
      }

      try {
        await api.closeSession(sessionId);
      } catch (e) {
        setBannerError(String(e));
      }
    },
    [openSession]
  );

  const refreshActiveThread = useCallback(async (threadOverride?: string) => {
    const cur = openedRef.current;
    const tid = threadOverride || selectedThreadRef.current;
    if (!cur || !tid) return;
    const sid = cur.session.id;
    try {
      const [v, m] = await Promise.all([
        api.getView(tid, null, PAGE_SIZE, sid),
        cur.mode === "live" ? api.getMetadata(tid, sid) : Promise.resolve(null),
      ]);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid) return;
      const prevView = viewRef.current;
      const nextView =
        hasMoreAfterRef.current && prevView
          ? { ...v, entries: prevView.entries }
          : v;
      let nextOlder = olderEntriesRef.current;
      if (!hasMoreAfterRef.current && prevView) {
        const preserved = mergeDisplacedEntries(
          olderEntriesRef.current,
          prevView.entries,
          nextView.entries
        );
        if (preserved !== olderEntriesRef.current) {
          nextOlder = preserved;
          setOlderEntries(preserved);
        }
      }
      setView(nextView);
      lastSeqRef.current = v.sequence;
      if (m) {
        setMetadata(m);
        setOpened((prev) => (prev ? { ...prev, session: m.session } : prev));
        setOpenTabs((prev) =>
          prev.map((t) =>
            t.sessionId === sid && m.session.title
              ? { ...t, title: m.session.title }
              : t
          )
        );
      }
      const existing = tabStateRef.current.get(sid);
      if (existing) {
        tabStateRef.current.set(sid, {
          ...existing,
          view: nextView,
          olderEntries: nextOlder,
          metadata: m ?? existing.metadata,
          opened: m ? { ...existing.opened, session: m.session } : existing.opened,
        });
      }
    } catch (e) {
      setBannerError(String(e));
    }
  }, []);

  const scheduleRefresh = useCallback(() => {
    if (refreshTimerRef.current !== null) return;
    refreshTimerRef.current = window.setTimeout(() => {
      refreshTimerRef.current = null;
      refreshActiveThread();
    }, 90);
  }, [refreshActiveThread]);

  const tabsHydratedRef = useRef(false);

  // Persist open tabs and active tab across Desktop restarts (excluding empty 0-message sessions)
  useEffect(() => {
    if (!tabsHydratedRef.current) return;
    try {
      const nonEmptySessionIds = new Set(
        sessions.filter((s) => s.message_count > 0).map((s) => s.id)
      );
      const persistable = openTabs.filter((t) => {
        if (nonEmptySessionIds.has(t.sessionId)) return true;
        if (opened?.session.id === t.sessionId) {
          return (
            olderEntries.length > 0 ||
            (view?.entries ?? []).some(
              (e) => e.kind === "submission" || e.kind === "assistant"
            )
          );
        }
        const st = tabStateRef.current.get(t.sessionId);
        if (!st) return true; // restored from disk and not yet inspected
        return (
          st.olderEntries.length > 0 ||
          (st.view?.entries ?? []).some(
            (e) => e.kind === "submission" || e.kind === "assistant"
          )
        );
      });
      const persistedActive =
        activeTabId && persistable.some((t) => t.sessionId === activeTabId)
          ? activeTabId
          : persistable[0]?.sessionId ?? null;
      const payload = {
        tabs: persistable.slice(0, 20).map((t) => ({
          sessionId: t.sessionId,
          title: t.title,
          workspace: t.workspace,
        })),
        activeTabId: persistedActive,
      };
      localStorage.setItem(openTabsStorageKeyRef.current, JSON.stringify(payload));
    } catch {
      // ignore storage quota errors
    }
  }, [activeTabId, olderEntries.length, openTabs, opened?.session.id, sessions, view?.entries]);

  // Initial bootstrap
  useEffect(() => {
    let alive = true;
    api
      .getBootstrap()
      .then((boot) => {
        if (!alive) return;
        setBootstrap(boot);
        setAuthStatus(boot.auth ?? null);
        openTabsStorageKeyRef.current = boot.auth?.isolated_home
          ? `bob-open-tabs-v1:${boot.database}`
          : "bob-open-tabs-v1";
        setSessions(boot.sessions.sessions);
        if (boot.workspace_groups) {
          setWorkspaceGroups(boot.workspace_groups);
        }
        setActiveIds(new Set(boot.active_session_ids));
        setNextBefore(boot.sessions.next_before);
        setLoadingSessions(false);

        if (boot.auth && !boot.auth.has_any_auth) {
          tabsHydratedRef.current = true;
          return;
        }

        const knownById = new Map(boot.sessions.sessions.map((s) => [s.id, s]));
        let restoredTabs: OpenTab[] = [];
        let restoredActive: string | null = null;
        try {
          const raw = localStorage.getItem(openTabsStorageKeyRef.current);
          if (raw) {
            const parsed = JSON.parse(raw) as {
              tabs?: Array<{ sessionId?: string; title?: string; workspace?: string }>;
              activeTabId?: string | null;
            };
            const seen = new Set<string>();
            for (const item of parsed.tabs ?? []) {
              const sid = typeof item?.sessionId === "string" ? item.sessionId : "";
              if (!sid || seen.has(sid)) continue;
              seen.add(sid);
              const meta = knownById.get(sid);
              restoredTabs.push({
                sessionId: sid,
                title: meta?.title || item.title || "Untitled session",
                workspace: meta?.workspace || item.workspace || "",
                mode: "connecting",
                status: "idle",
                waitingCount: 0,
                unread: false,
              });
            }
            if (
              typeof parsed.activeTabId === "string" &&
              restoredTabs.some((t) => t.sessionId === parsed.activeTabId)
            ) {
              restoredActive = parsed.activeTabId;
            }
          }
        } catch {
          restoredTabs = [];
          restoredActive = null;
        }

        tabsHydratedRef.current = true;
        if (restoredTabs.length > 0) {
          setOpenTabs(restoredTabs);
          const targetId = restoredActive ?? restoredTabs[0].sessionId;
          openSession(targetId);
        } else if (boot.sessions.sessions.length > 0) {
          openSession(boot.sessions.sessions[0].id);
        }
      })
      .catch((e) => {
        if (!alive) return;
        setBannerError(String(e));
        setLoadingSessions(false);
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Debounced session search filter
  useEffect(() => {
    if (!bootstrap) return;
    if (!initialSearchSyncedRef.current) {
      initialSearchSyncedRef.current = true;
      if (search === "") return;
    }
    const timer = window.setTimeout(() => {
      void refreshSessionsList({ search });
    }, 180);
    return () => window.clearTimeout(timer);
  }, [search, bootstrap, refreshSessionsList]);

  // Live streaming, per-session status/notifications, read-only tick, and voice listeners
  useEffect(() => {
    let disposed = false;
    let unlistenLive: (() => void) | null = null;
    let unlistenTick: (() => void) | null = null;
    let unlistenStatus: (() => void) | null = null;
    let unlistenVoice: (() => void) | null = null;
    let unlistenVoiceInstall: (() => void) | null = null;

    api
      .onLiveSnapshot((snap) => {
        if (disposed) return;
        const cached = tabStateRef.current.get(snap.session_id);
        if (cached) {
          cached.live = snap;
        }
        if (activeTabIdRef.current === snap.session_id) {
          setLive(snap);
          if (snap.sequence !== lastSeqRef.current) {
            scheduleRefresh();
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenLive = fn;
      });

    api
      .onReadonlyTick((tick) => {
        if (disposed) return;
        if (activeTabIdRef.current === tick.session_id) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenTick = fn;
      });

    api
      .onSessionStatus((ev) => {
        if (disposed) return;
        const prevStatus = tabStatusRef.current.get(ev.session_id);
        tabStatusRef.current.set(ev.session_id, ev.status);

        const isActiveTab = activeTabIdRef.current === ev.session_id;
        const shouldMarkUnread =
          !isActiveTab &&
          (ev.status === "waiting" ||
            ev.status === "failed" ||
            (prevStatus === "working" && ev.status === "idle"));

        setOpenTabs((prev) =>
          prev.map((t) =>
            t.sessionId === ev.session_id
              ? {
                  ...t,
                  status: ev.status,
                  waitingCount: ev.waiting_count,
                  unread: shouldMarkUnread ? true : t.unread,
                }
              : t
          )
        );

        const tabTitle =
          openTabsRef.current.find((t) => t.sessionId === ev.session_id)?.title ||
          "Session";
        const isBackground = !isActiveTab || !document.hasFocus();
        if (isBackground && prevStatus !== undefined) {
          if (ev.status === "waiting" && prevStatus !== "waiting") {
            void api.sendNotification(
              "bob · Input needed",
              `${tabTitle} is waiting for approval or input`,
              true
            );
          } else if (ev.status === "failed" && prevStatus !== "failed") {
            void api.sendNotification(
              "bob · Session failed",
              `${tabTitle}: ${ev.error || "Turn failed"}`,
              true
            );
          } else if (prevStatus === "working" && ev.status === "idle") {
            void api.sendNotification(
              "bob · Done",
              `${tabTitle} finished responding`,
              false
            );
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenStatus = fn;
      });

    api
      .onVoiceEvent((ev) => {
        if (disposed) return;
        switch (ev.kind) {
          case "loading":
            setVoiceState("loading");
            setVoiceLevel(0);
            break;
          case "listening":
            setVoiceState("listening");
            break;
          case "level":
            setVoiceLevel(ev.rms);
            break;
          case "transcribing":
            setVoiceState("transcribing");
            setVoiceLevel(0);
            break;
          case "idle":
            setVoiceState("idle");
            setVoiceLevel(0);
            break;
          case "text": {
            const spoken = ev.text.trim();
            if (spoken) {
              const prev = draftRef.current;
              const ta = textareaRef.current;
              const pos = ta ? (ta.selectionStart ?? prev.length) : prev.length;
              const before = prev.slice(0, pos);
              const after = prev.slice(pos);
              const lead = before.length > 0 && !/\s$/.test(before) ? " " : "";
              const trail = after.length > 0 && !/^\s/.test(after) ? " " : "";
              const next = `${before}${lead}${spoken}${trail}${after}`;
              const nextPos = before.length + lead.length + spoken.length;
              setDraft(next);
              setCursorPos(nextPos);
              window.requestAnimationFrame(() => {
                const el = textareaRef.current;
                if (el) {
                  el.focus();
                  el.setSelectionRange(nextPos, nextPos);
                }
              });
            }
            break;
          }
          case "error":
            setVoiceState("idle");
            setVoiceLevel(0);
            setBannerError(ev.message);
            break;
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenVoice = fn;
      });

    api
      .onVoiceInstallProgress((progress) => {
        if (disposed) return;
        setVoiceInstallProgress(progress);
        if (progress.phase === "done") {
          void api
            .voiceStatus(openedRef.current?.session.workspace)
            .then(setVoiceStatus)
            .catch(() => {});
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenVoiceInstall = fn;
      });

    return () => {
      disposed = true;
      unlistenLive?.();
      unlistenTick?.();
      unlistenStatus?.();
      unlistenVoice?.();
      unlistenVoiceInstall?.();
      if (refreshTimerRef.current !== null) {
        clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
    };
  }, [scheduleRefresh]);

  // Refresh local Whisper voice status when workspace changes
  useEffect(() => {
    let alive = true;
    api
      .voiceStatus(opened?.session.workspace ?? bootstrap?.default_workspace)
      .then((st) => {
        if (alive) setVoiceStatus(st);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [opened?.session.workspace, bootstrap?.default_workspace]);

  const refreshGitStatus = useCallback(async (workspaceOverride?: string) => {
    const ws = workspaceOverride ?? openedRef.current?.session.workspace;
    if (!ws) {
      setGitStatus(null);
      return;
    }
    try {
      const status = await api.getGitStatus(ws);
      if (openedRef.current?.session.workspace === ws) {
        setGitStatus(status);
      }
    } catch {
      if (openedRef.current?.session.workspace === ws) {
        setGitStatus(null);
      }
    }
  }, []);

  // Refresh git status when active workspace changes or view sequence settles.
  useEffect(() => {
    const ws = opened?.session.workspace ?? null;
    if (!ws) {
      lastGitWorkspaceRef.current = null;
      setGitStatus(null);
      return;
    }
    if (lastGitWorkspaceRef.current !== ws) {
      lastGitWorkspaceRef.current = ws;
      setGitStatus(null);
    }
    if (gitTimerRef.current !== null) {
      window.clearTimeout(gitTimerRef.current);
    }
    gitTimerRef.current = window.setTimeout(() => {
      gitTimerRef.current = null;
      void refreshGitStatus(ws);
    }, 320);
    return () => {
      if (gitTimerRef.current !== null) {
        window.clearTimeout(gitTimerRef.current);
        gitTimerRef.current = null;
      }
    };
  }, [opened?.session.workspace, view?.sequence, refreshGitStatus]);

  const handleSelectThread = useCallback(async (threadId: string) => {
    const sid = openedRef.current?.session.id ?? null;
    selectedThreadRef.current = threadId;
    setSelectedThreadId(threadId);
    setOlderEntries([]);
    setNewerEntries([]);
    setHasMoreBefore(false);
    setHasMoreAfter(false);
    setHighlightSequence(null);
    try {
      const [v, m] = await Promise.all([
        api.getView(threadId, null, PAGE_SIZE, sid),
        openedRef.current?.mode === "live"
          ? api.getMetadata(threadId, sid)
          : Promise.resolve(null),
      ]);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== threadId) return;
      const nextHasMoreBefore = hasEarlierHistory(v.entries, PAGE_SIZE);
      setView(v);
      setHasMoreBefore(nextHasMoreBefore);
      setHasMoreAfter(false);
      if (m) setMetadata(m);
      lastSeqRef.current = v.sequence;
      if (sid) {
        const existing = tabStateRef.current.get(sid);
        if (existing) {
          tabStateRef.current.set(sid, {
            ...existing,
            selectedThreadId: threadId,
            view: v,
            olderEntries: [],
            newerEntries: [],
            hasMoreBefore: nextHasMoreBefore,
            hasMoreAfter: false,
            metadata: m ?? existing.metadata,
          });
        }
      }
    } catch (e) {
      setBannerError(String(e));
    }
  }, []);

  const loadingMoreRef = useRef(false);
  const loadMoreCooldownUntilRef = useRef(0);
  const handleInspect = useCallback(
    (title: string, text: string, markdown?: boolean) => {
      setInspector({ title, text, markdown });
    },
    []
  );
  const otherWaitingChildren = useMemo(() => {
    const list = view?.threads ?? [];
    return list.filter(
      (t) =>
        t.id !== selectedThreadId &&
        t.id !== opened?.session.thread &&
        (t.needs_approval || t.state === "held" || t.state === "interrupted")
    );
  }, [opened?.session.thread, selectedThreadId, view?.threads]);

  const handleResumeAllInterrupted = useCallback(async () => {
    if (!opened || opened.mode !== "live") return;
    const targets = otherWaitingChildren.filter(
      (t) => t.state === "held" || t.state === "interrupted"
    );
    if (targets.length === 0) return;
    try {
      await Promise.all(
        targets.map((t) => api.resumeThread(t.id, opened.session.id))
      );
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  }, [opened, otherWaitingChildren, refreshActiveThread]);

  const handleInspectImage = useCallback(
    (title: string, imageUrl: string, imageMeta?: string) => {
      setInspector({ title, imageUrl, imageMeta });
    },
    []
  );
  const handleCloseFind = useCallback(() => setFindOpen(false), []);

  const handleLoadMore = useCallback(async () => {
    const curView = viewRef.current;
    const tid = selectedThreadRef.current;
    if (!curView || loadingMoreRef.current || !tid) return;
    if (performance.now() < loadMoreCooldownUntilRef.current) return;
    const sid = openedRef.current?.session.id ?? null;
    const curOlder = olderEntriesRef.current;
    const curNewer = newerEntriesRef.current;
    const earliest =
      curOlder[0]?.sequence ?? curView.entries[0]?.sequence ?? curNewer[0]?.sequence;
    if (earliest === undefined || earliest <= 1) {
      setHasMoreBefore(false);
      return;
    }
    loadingMoreRef.current = true;
    setLoadingMore(true);
    try {
      const older = await api.getView(tid, earliest, OLDER_PAGE_SIZE, sid);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid) return;
      if (older.entries.length === 0) {
        setHasMoreBefore(false);
        if (sid) {
          const existing = tabStateRef.current.get(sid);
          if (existing && existing.selectedThreadId === tid) {
            existing.hasMoreBefore = false;
          }
        }
      } else {
        const nextHasMore = hasEarlierHistory(older.entries, OLDER_PAGE_SIZE);
        setOlderEntries((prev) => {
          const merged = [...older.entries, ...prev];
          if (sid) {
            const existing = tabStateRef.current.get(sid);
            if (existing && existing.selectedThreadId === tid) {
              existing.olderEntries = merged;
              existing.hasMoreBefore = nextHasMore;
            }
          }
          return merged;
        });
        setHasMoreBefore(nextHasMore);
      }
    } catch (e) {
      loadMoreCooldownUntilRef.current = performance.now() + 2000;
      setBannerError(String(e));
    } finally {
      loadingMoreRef.current = false;
      setLoadingMore(false);
    }
  }, []);

  const handleLoadNewer = useCallback(async () => {
    const curView = viewRef.current;
    const tid = selectedThreadRef.current;
    if (!curView || loadingNewerRef.current || !tid || !hasMoreAfterRef.current) return;
    const sid = openedRef.current?.session.id ?? null;
    const curNewer = newerEntriesRef.current;
    const curOlder = olderEntriesRef.current;
    const latest =
      curNewer[curNewer.length - 1]?.sequence ??
      curView.entries[curView.entries.length - 1]?.sequence ??
      curOlder[curOlder.length - 1]?.sequence;
    if (latest === undefined) return;
    loadingNewerRef.current = true;
    setLoadingNewer(true);
    try {
      const newer = await api.getView(tid, null, NEWER_PAGE_SIZE, sid, { after: latest });
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid) return;
      if (newer.entries.length === 0) {
        setHasMoreAfter(false);
        if (sid) {
          const existing = tabStateRef.current.get(sid);
          if (existing) tabStateRef.current.set(sid, { ...existing, hasMoreAfter: false });
        }
      } else {
        const nextNewer = [...newerEntriesRef.current, ...newer.entries];
        const nextHasMoreAfter = newer.entries.length >= NEWER_PAGE_SIZE;
        setNewerEntries(nextNewer);
        setHasMoreAfter(nextHasMoreAfter);
        if (sid) {
          const existing = tabStateRef.current.get(sid);
          if (existing) {
            tabStateRef.current.set(sid, {
              ...existing,
              newerEntries: nextNewer,
              hasMoreAfter: nextHasMoreAfter,
            });
          }
        }
      }
    } catch (e) {
      setBannerError(String(e));
    } finally {
      loadingNewerRef.current = false;
      setLoadingNewer(false);
    }
  }, []);

  const handleJumpToLatest = useCallback(async () => {
    const sid = openedRef.current?.session.id ?? null;
    const tid = selectedThreadRef.current;
    if (!sid || !tid) return;
    setOlderEntries([]);
    setNewerEntries([]);
    setHasMoreAfter(false);
    setHighlightSequence(null);
    try {
      const v = await api.getView(tid, null, PAGE_SIZE, sid);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid) return;
      const nextHasMoreBefore = hasEarlierHistory(v.entries, PAGE_SIZE);
      setView(v);
      setHasMoreBefore(nextHasMoreBefore);
      setHasMoreAfter(false);
      lastSeqRef.current = v.sequence;
      const existing = tabStateRef.current.get(sid);
      if (existing) {
        tabStateRef.current.set(sid, {
          ...existing,
          view: v,
          olderEntries: [],
          newerEntries: [],
          hasMoreBefore: nextHasMoreBefore,
          hasMoreAfter: false,
        });
      }
    } catch (e) {
      setBannerError(String(e));
    }
  }, []);

  const handleJumpToSequenceInThread = useCallback(
    async (
      sessionId: string,
      threadId: string,
      sequence: number | null,
      align: "center" | "start" = "center"
    ) => {
      if (activeTabIdRef.current !== sessionId) {
        await openSession(sessionId);
      }
      if (activeTabIdRef.current !== sessionId) return;
      const sameThread = selectedThreadRef.current === threadId;
      selectedThreadRef.current = threadId;
      setSelectedThreadId(threadId);

      if (sequence === null) {
        await handleSelectThread(threadId);
        return;
      }

      // Check if sequence is already loaded in the current window for this thread.
      const curEntries =
        sameThread && viewRef.current
          ? [...olderEntriesRef.current, ...viewRef.current.entries, ...newerEntriesRef.current]
          : [];
      if (curEntries.some((e) => e.sequence === sequence)) {
        setHighlightAlign(align);
        setHighlightSequence(sequence);
        setHighlightToken((t) => t + 1);
        return;
      }

      try {
        const [v, m] = await Promise.all([
          api.getView(threadId, null, 80, sessionId, { around: sequence }),
          openedRef.current?.mode === "live"
            ? api.getMetadata(threadId, sessionId)
            : Promise.resolve(null),
        ]);
        if (activeTabIdRef.current !== sessionId || selectedThreadRef.current !== threadId) return;
        const firstSeq = v.entries[0]?.sequence ?? 0;
        const lastSeq = v.entries[v.entries.length - 1]?.sequence ?? 0;
        setView(v);
        setOlderEntries([]);
        setNewerEntries([]);
        setHasMoreBefore(firstSeq > 1 && v.entries.length >= 20);
        setHasMoreAfter(lastSeq < v.entry_sequence);
        if (m) setMetadata(m);
        setHighlightAlign(align);
        setHighlightSequence(sequence);
        setHighlightToken((t) => t + 1);

        const existing = tabStateRef.current.get(sessionId);
        if (existing) {
          tabStateRef.current.set(sessionId, {
            ...existing,
            selectedThreadId: threadId,
            view: v,
            olderEntries: [],
            newerEntries: [],
            hasMoreBefore: firstSeq > 1 && v.entries.length >= 20,
            hasMoreAfter: lastSeq < v.entry_sequence,
            metadata: m ?? existing.metadata,
          });
        }
      } catch (e) {
        setBannerError(String(e));
      }
    },
    [handleSelectThread, openSession]
  );

  const activeSessionIdForJump = opened?.session.id ?? null;
  const handleJumpToActiveSequence = useCallback(
    (seq: number, align?: "center" | "start") => {
      if (!activeSessionIdForJump || !selectedThreadId) return;
      void handleJumpToSequenceInThread(
        activeSessionIdForJump,
        selectedThreadId,
        seq,
        align
      );
    },
    [activeSessionIdForJump, handleJumpToSequenceInThread, selectedThreadId]
  );

  const entrySequence = view?.entry_sequence ?? 0;
  useEffect(() => {
    if (!selectedThreadId) {
      setThreadTurns(null);
      return;
    }
    const cached = turnsCacheRef.current.get(selectedThreadId);
    setThreadTurns(cached ?? null);
    let alive = true;
    api
      .getThreadTurns(selectedThreadId)
      .then((list) => {
        if (!alive) return;
        const prev = turnsCacheRef.current.get(selectedThreadId);
        const unchanged =
          prev !== undefined &&
          prev.length === list.length &&
          (list.length === 0 ||
            (prev[0].sequence === list[0].sequence &&
              prev[prev.length - 1].sequence === list[list.length - 1].sequence));
        if (unchanged) {
          setThreadTurns((cur) => (cur === prev ? cur : prev));
          return;
        }
        turnsCacheRef.current.set(selectedThreadId, list);
        if (turnsCacheRef.current.size > 64) {
          const oldest = turnsCacheRef.current.keys().next().value;
          if (oldest) turnsCacheRef.current.delete(oldest);
        }
        setThreadTurns(list);
      })
      .catch(() => {
        if (alive) {
          setThreadTurns((cur) => cur ?? []);
        }
      });
    return () => {
      alive = false;
    };
  }, [entrySequence, selectedThreadId]);

  const combinedEntries = useMemo(() => {
    if (!view) return [];
    if (olderEntries.length === 0 && newerEntries.length === 0) return view.entries;
    const seen = new Set<number>();
    const merged: Entry[] = [];
    for (const e of [...olderEntries, ...view.entries, ...newerEntries]) {
      if (!seen.has(e.sequence)) {
        seen.add(e.sequence);
        merged.push(e);
      }
    }
    return merged;
  }, [newerEntries, olderEntries, view]);

  const committedOperations = useMemo(() => {
    const ops = new Set<string>();
    for (const e of combinedEntries) {
      if ((e.kind === "assistant" || e.kind === "recovery") && e.operation) {
        ops.add(e.operation);
      }
    }
    return ops;
  }, [combinedEntries]);

  const fallbackTodos = useMemo(
    () => extractTodosFromEntries(combinedEntries),
    [combinedEntries]
  );

  const threads = view?.threads ?? [];
  const activeThreadSummary = useMemo(
    () => threads.find((t) => t.id === selectedThreadId) ?? null,
    [selectedThreadId, threads]
  );

  const liveAttempt = useMemo(() => {
    if (!live || !selectedThreadId) return null;
    if (opened && live.session_id !== opened.session.id) return null;
    const viewSeq = view?.sequence ?? 0;
    for (let i = live.attempts.length - 1; i >= 0; i--) {
      const a = live.attempts[i];
      if (
        a.thread === selectedThreadId &&
        a.settled_sequence === null &&
        !committedOperations.has(a.operation)
      ) {
        return a;
      }
    }
    for (let i = live.attempts.length - 1; i >= 0; i--) {
      const a = live.attempts[i];
      if (
        a.thread === selectedThreadId &&
        a.settled_sequence !== null &&
        viewSeq < a.settled_sequence &&
        !committedOperations.has(a.operation)
      ) {
        return a;
      }
    }
    return null;
  }, [committedOperations, live, opened, selectedThreadId, view?.sequence]);

  const isThreadBusy =
    Boolean(liveAttempt && liveAttempt.settled_sequence === null) ||
    activeThreadSummary?.state === "active" ||
    activeThreadSummary?.state === "stopping";
  const isThreadStopping =
    Boolean(liveAttempt?.stopping) || activeThreadSummary?.state === "stopping";
  const isThreadHeldOrInterrupted =
    activeThreadSummary?.state === "interrupted" ||
    activeThreadSummary?.state === "held";

  const [steeringIds, setSteeringIds] = useState<Record<string, boolean>>({});
  const [recallingIds, setRecallingIds] = useState<Record<string, boolean>>({});

  const queuedMessages = useMemo(() => {
    const latestById = new Map<
      string,
      { state: string; sequence: number; text: string; attachments: number }
    >();
    for (const e of combinedEntries) {
      if (!e.submission || e.thread !== selectedThreadId) continue;
      const prev = latestById.get(e.submission.id);
      if (!prev || e.submission.sequence >= prev.sequence) {
        latestById.set(e.submission.id, {
          state: e.submission.state,
          sequence: e.submission.sequence,
          text: e.text,
          attachments: e.attachments?.length ?? 0,
        });
      }
    }
    const ordered: Array<{ id: string; text: string; attachments: number }> = [];
    const seen = new Set<string>();
    const metaQueue = metadata?.queue;
    if (metaQueue) {
      for (const item of metaQueue.pending) {
        if (item.thread !== selectedThreadId) continue;
        const known = latestById.get(item.id);
        if (known && known.sequence >= metaQueue.sequence && known.state !== "pending") {
          continue;
        }
        seen.add(item.id);
        ordered.push({
          id: item.id,
          text: item.text,
          attachments: known?.attachments ?? 0,
        });
      }
    }
    for (const e of combinedEntries) {
      if (!e.submission || e.thread !== selectedThreadId) continue;
      const id = e.submission.id;
      if (seen.has(id)) continue;
      const known = latestById.get(id);
      if (!known || known.state !== "pending") continue;
      if (metaQueue && metaQueue.sequence > known.sequence) {
        const metaSub = metaQueue.submissions.find((s) => s.id === id);
        if (metaSub && metaSub.state !== "pending") continue;
      }
      seen.add(id);
      ordered.push({
        id,
        text: known.text,
        attachments: known.attachments,
      });
    }
    return ordered;
  }, [combinedEntries, metadata?.queue, selectedThreadId]);

  const rootThreadId = opened?.session.thread ?? "";
  const waitingAgentsCount = useMemo(
    () =>
      threads.filter(
        (t) =>
          t.id !== rootThreadId &&
          (t.needs_approval || t.state === "held" || t.state === "interrupted")
      ).length,
    [rootThreadId, threads]
  );

  const activeAgentsCount = useMemo(
    () =>
      threads.filter(
        (t) => t.id !== rootThreadId && (t.state === "active" || t.state === "stopping")
      ).length,
    [rootThreadId, threads]
  );

  const currentProfile = metadata?.context.profile ?? opened?.session.profile ?? null;
  const currentMode: PermissionMode = opened?.session.permissions.mode ?? "normal";
  const currentYolo = Boolean(opened?.session.policy.yolo);
  const budget = metadata?.context.budget ?? null;
  const usedTokens = budget
    ? (budget.measured_input_tokens ?? budget.estimated_input_tokens)
    : 0;
  const budgetPct =
    budget && budget.context_window > 0
      ? Math.min(100, Math.round((usedTokens / budget.context_window) * 100))
      : 0;
  const isRootThread = Boolean(opened && selectedThreadId === opened.session.thread);
  const isLive = opened?.mode === "live";

  const handleModeChange = useCallback(
    async (mode: PermissionMode) => {
      if (!opened || opened.mode !== "live") return;
      try {
        await api.setPermissionMode(mode, opened.session.id);
        await refreshActiveThread();
      } catch (e) {
        setBannerError(String(e));
      }
    },
    [opened, refreshActiveThread]
  );

  const handleToggleYolo = useCallback(async () => {
    if (!opened || opened.mode !== "live") return;
    const next = !currentYolo;
    try {
      await api.setYolo(next, opened.session.id);
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  }, [currentYolo, opened, refreshActiveThread]);

  const handleModelChange = useCallback(
    async (model: string, reasoning?: ReasoningEffort) => {
      if (!opened || opened.mode !== "live" || !selectedThreadId) return;
      try {
        const updated = await api.setModel(
          selectedThreadId,
          model,
          reasoning,
          opened.session.id
        );
        setOpened((prev) => (prev ? { ...prev, session: updated } : prev));
        await refreshActiveThread();
      } catch (e) {
        setBannerError(String(e));
      }
    },
    [opened, refreshActiveThread, selectedThreadId]
  );

  const handleCreateSession = useCallback(
    async (workspace: string, reasoning?: ReasoningEffort) => {
      saveActiveTabState();
      const res = await api.createSession({ workspace, reasoning });
      applyOpenedForTab(res, false);
      refreshSessionsList();
    },
    [applyOpenedForTab, refreshSessionsList, saveActiveTabState]
  );

  const handleOnboardingComplete = useCallback(
    (status: ProviderAuthStatusDto) => {
      setAuthStatus(status);
      if (bootstrap?.default_workspace && !opened) {
        void handleCreateSession(bootstrap.default_workspace).catch((e) => {
          setBannerError(String(e));
        });
      }
    },
    [bootstrap?.default_workspace, handleCreateSession, opened]
  );

  const handleClearThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      await api.clearThread(selectedThreadId, opened.session.id);
      setOlderEntries([]);
      setNewerEntries([]);
      setHasMoreBefore(false);
      setHasMoreAfter(false);
      setHighlightSequence(null);
      setFindOpen(false);
      setJobsModalOpen(false);
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  }, [isLive, opened, refreshActiveThread, selectedThreadId]);

  const handleUnwindThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      const receipt = await api.unwindThread(selectedThreadId, opened.session.id);
      if (receipt.detail && receipt.detail.trim()) {
        setDraft(receipt.detail);
        window.requestAnimationFrame(() => textareaRef.current?.focus());
      }
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  }, [isLive, opened, refreshActiveThread, selectedThreadId]);

  const handleCompactThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      await api.compactThread(selectedThreadId, opened.session.id);
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  }, [isLive, opened, refreshActiveThread, selectedThreadId]);

  const handleOpenDiagnose = useCallback(() => {
    setNav((prev) => (prev === "diagnostics" ? "sessions" : "diagnostics"));
  }, []);

  const handleToggleVoice = useCallback(async () => {
    if (voiceState === "listening") {
      try {
        await api.voiceStop();
      } catch (e) {
        setBannerError(String(e));
      }
      return;
    }
    if (voiceState === "loading" || voiceState === "transcribing") {
      return;
    }
    const ws = openedRef.current?.session.workspace ?? bootstrap?.default_workspace;
    let st = voiceStatus;
    if (!st) {
      try {
        st = await api.voiceStatus(ws);
        setVoiceStatus(st);
      } catch (e) {
        setBannerError(String(e));
        return;
      }
    }
    if (!st.supported || !st.active_model) {
      setSettingsTab("voice");
      return;
    }
    try {
      setBannerError(null);
      await api.voiceStart(ws);
    } catch (e) {
      const msg = String(e);
      if (msg.toLowerCase().includes("no voice model")) {
        setSettingsTab("voice");
      } else {
        setBannerError(msg);
      }
    }
  }, [bootstrap?.default_workspace, voiceState, voiceStatus]);

  const handleCancelVoice = useCallback(async () => {
    try {
      await api.voiceCancel();
    } catch {
      // ignore
    }
    setVoiceState("idle");
    setVoiceLevel(0);
  }, []);

  const handleAddClipboardImages = useCallback((incoming: ClipboardImageDto[]) => {
    if (incoming.length === 0) return;
    const room = MAX_PENDING_IMAGES - pendingImagesRef.current.length;
    if (room <= 0) {
      setBannerError(`Up to ${MAX_PENDING_IMAGES} images can be attached per message.`);
      return;
    }
    const added = incoming.slice(0, room).map(clipboardDtoToPendingImage);
    setPendingImages((prev) => [...prev, ...added].slice(0, MAX_PENDING_IMAGES));
    if (incoming.length > room) {
      setBannerError(
        `Attached ${added.length} image(s); limit is ${MAX_PENDING_IMAGES} per message.`
      );
    }
  }, []);

  const insertTextAtComposerCaret = useCallback((inserted: string) => {
    if (!inserted) return;
    const ta = textareaRef.current;
    const cur = draftRef.current;
    const start = ta ? (ta.selectionStart ?? cur.length) : cur.length;
    const end = ta ? (ta.selectionEnd ?? start) : cur.length;
    const next = cur.slice(0, start) + inserted + cur.slice(end);
    const nextPos = start + inserted.length;
    setDraft(next);
    setCursorPos(nextPos);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextPos, nextPos);
      }
    });
  }, []);

  const handleInsertAtContext = useCallback(() => {
    const ta = textareaRef.current;
    const cur = draftRef.current;
    const start = ta ? (ta.selectionStart ?? cur.length) : cur.length;
    const end = ta ? (ta.selectionEnd ?? start) : cur.length;
    const before = cur.slice(0, start);
    const prefix = before.length > 0 && !/\s$/.test(before) ? " @" : "@";
    const next = before + prefix + cur.slice(end);
    const nextPos = start + prefix.length;
    setDraft(next);
    setCursorPos(nextPos);
    setPopoverDismissedFor(null);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextPos, nextPos);
      }
    });
  }, []);

  const handleNativeClipboardPaste = useCallback(
    async (opts?: { insertTextFallback?: boolean; fallbackText?: string }) => {
      const curOpened = openedRef.current;
      try {
        const res = await api.readClipboard();
        if (res.kind === "images" && res.images.length > 0) {
          if (curOpened?.mode === "live") {
            handleAddClipboardImages(res.images);
            textareaRef.current?.focus();
          }
          return true;
        }
        if (res.kind === "text" && res.text.length > 0) {
          // If clipboard holds a single local image file path or file:// URL, attach it.
          const trimmed = res.text.trim();
          if (
            curOpened?.mode === "live" &&
            !trimmed.includes("\n") &&
            trimmed.length <= 4096 &&
            IMAGE_PATH_EXT_RE.test(trimmed)
          ) {
            try {
              const imgs = await api.readImageFiles([trimmed]);
              if (imgs.length > 0) {
                handleAddClipboardImages(imgs);
                textareaRef.current?.focus();
                return true;
              }
            } catch {
              // Fall through to inserting plain text
            }
          }
          if (opts?.insertTextFallback) {
            insertTextAtComposerCaret(res.text);
            return true;
          }
        }
      } catch (err) {
        setBannerError(err instanceof Error ? err.message : String(err));
        return true;
      }
      if (opts?.insertTextFallback && opts.fallbackText) {
        insertTextAtComposerCaret(opts.fallbackText);
        return true;
      }
      return false;
    },
    [handleAddClipboardImages, insertTextAtComposerCaret]
  );

  // Tauri v2 native OS drag-and-drop (Finder / Explorer / Linux file managers)
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    api
      .onDragDrop((ev) => {
        if (disposed) return;
        if (ev.type === "enter" || ev.type === "over") {
          if (openedRef.current?.mode === "live") {
            setDragActive(true);
          }
        } else if (ev.type === "leave") {
          setDragActive(false);
        } else if (ev.type === "drop") {
          setDragActive(false);
          if (openedRef.current?.mode !== "live" || ev.paths.length === 0) return;
          const imgPaths = ev.paths.filter((p) => IMAGE_PATH_EXT_RE.test(p));
          if (imgPaths.length === 0) return;
          api
            .readImageFiles(imgPaths)
            .then((imgs) => {
              if (!disposed && imgs.length > 0) handleAddClipboardImages(imgs);
            })
            .catch((err) => {
              if (!disposed) setBannerError(String(err));
            });
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        // Running outside Tauri webview (e.g. plain browser dev)
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [handleAddClipboardImages]);

  // Close unified policy dropdown when clicking outside.
  useEffect(() => {
    if (!policyMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (policyMenuRef.current && !policyMenuRef.current.contains(e.target as Node)) {
        setPolicyMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    return () => window.removeEventListener("mousedown", onPointerDown);
  }, [policyMenuOpen]);

  const handleSelectPolicyOption = useCallback(
    async (choice: "normal" | "auto_accept" | "plan" | "yolo") => {
      setPolicyMenuOpen(false);
      if (!opened || opened.mode !== "live") return;
      try {
        if (choice === "yolo") {
          if (currentMode === "plan") {
            await api.setPermissionMode("normal", opened.session.id);
          }
          if (!currentYolo) {
            await api.setYolo(true, opened.session.id);
          }
        } else if (choice === "plan") {
          await api.setPermissionMode("plan", opened.session.id);
        } else {
          if (currentYolo) {
            await api.setYolo(false, opened.session.id);
          }
          if (currentMode !== choice) {
            await api.setPermissionMode(choice, opened.session.id);
          }
        }
        await refreshActiveThread();
      } catch (e) {
        setBannerError(String(e));
      }
    },
    [currentMode, currentYolo, opened, refreshActiveThread]
  );

  const handleAddImageFiles = useCallback(async (files: FileList | File[]) => {
    const incoming = Array.from(files);
    if (incoming.length === 0) return;
    const room = MAX_PENDING_IMAGES - pendingImagesRef.current.length;
    if (room <= 0) {
      setBannerError(`Up to ${MAX_PENDING_IMAGES} images can be attached per message.`);
      return;
    }
    const slice = incoming.slice(0, room);
    const added: PendingImage[] = [];
    const errors: string[] = [];
    for (const f of slice) {
      try {
        added.push(await readFileAsImage(f));
      } catch (err) {
        errors.push(err instanceof Error ? err.message : String(err));
      }
    }
    if (added.length > 0) {
      setPendingImages((prev) => [...prev, ...added].slice(0, MAX_PENDING_IMAGES));
    }
    if (errors.length > 0) {
      setBannerError(errors[0]);
    } else if (incoming.length > room) {
      setBannerError(`Attached ${added.length} image(s); limit is ${MAX_PENDING_IMAGES} per message.`);
    }
  }, []);

  const handleOpenJobs = useCallback((job?: JobSummary) => {
    setJobsModalInitialId(job?.id ?? null);
    setJobsModalOpen(true);
  }, []);

  const modelOptions = useMemo(() => {
    const list = models.map((m) => m.id);
    if (currentProfile?.model && !list.includes(currentProfile.model)) {
      list.unshift(currentProfile.model);
    }
    return list;
  }, [currentProfile?.model, models]);

  const hasMultipleModelProviders = useMemo(() => {
    const providers = new Set<string>();
    for (const m of modelOptions) {
      providers.add(modelProvider(m) ?? "");
      if (providers.size > 1) return true;
    }
    return false;
  }, [modelOptions]);

  // Unified action registry backing both Cmd/Ctrl+K palette and inline / slash commands.
  const paletteActions = useMemo<PaletteAction[]>(() => {
    const modKey = navigator.platform.toLowerCase().includes("mac") ? "⌘" : "Ctrl+";
    const items: PaletteAction[] = [
      {
        id: "new",
        slash: "/new",
        label: "New Session",
        description: "Start a new session in a workspace",
        category: "Session",
        shortcut: `${modKey}N`,
        keywords: ["create", "workspace"],
        run: () => setNewSessionOpen(true),
      },
      {
        id: "clear",
        slash: "/clear",
        label: "Clear Context",
        description: "Reset working context while preserving transcript history",
        category: "Session",
        disabled: !isLive,
        keywords: ["reset", "context"],
        run: handleClearThread,
      },
      {
        id: "unwind",
        slash: "/unwind",
        label: "Unwind Last Turn",
        description: "Undo the last human message and restore it into the prompt",
        category: "Session",
        disabled: !isLive || !isRootThread,
        keywords: ["undo", "revert", "back"],
        run: handleUnwindThread,
      },
      {
        id: "compact",
        slash: "/compact",
        label: "Compact Context",
        description: "Summarize older turns to free context window budget",
        category: "Session",
        disabled: !isLive,
        keywords: ["summarize", "compress"],
        run: handleCompactThread,
      },
      {
        id: "find",
        label: "Find in Conversation",
        description: "Search messages, tools, and errors in the current thread",
        category: "View",
        shortcut: `${modKey}F`,
        disabled: !opened,
        keywords: ["search", "grep", "ctrl+f", "filter"],
        run: () => {
          setFindOpen(true);
          setFindFocusToken((t) => t + 1);
        },
      },
      {
        id: "diff",
        slash: "/diff",
        argHint: "[file]",
        label: "Workspace Changes",
        description: "Inspect uncommitted git status and diffs for this workspace",
        category: "View",
        disabled: !opened?.session.workspace,
        keywords: ["git", "status", "changes"],
        run: (arg?: string) => {
          void refreshGitStatus();
          const q = (arg ?? "").trim();
          if (q && q.toLowerCase() !== "all") {
            const match =
              gitStatus?.files.find((f) => f.path === q)?.path ??
              gitStatus?.files.find((f) => f.path.toLowerCase().includes(q.toLowerCase()))?.path ??
              q;
            openWorkbenchKind("diffs", match);
          } else {
            openWorkbenchKind("diffs", q.toLowerCase() === "all" ? null : undefined);
          }
        },
      },
      {
        id: "files",
        label: "Browse Workspace Files",
        description: "Open the workspace file explorer and code viewer",
        category: "View",
        disabled: !opened?.session.workspace,
        keywords: ["files", "explorer", "tree", "browse", "code"],
        run: () => {
          void refreshGitStatus();
          openWorkbenchKind("files");
        },
      },
      {
        id: "terminal",
        label: "Open Terminal",
        description: "Open an interactive shell in the session workspace",
        category: "View",
        disabled: !opened?.session.workspace,
        keywords: ["terminal", "shell", "pty", "bash", "zsh"],
        run: () => {
          openWorkbenchKind("terminal");
        },
      },
      {
        id: "jobs",
        slash: "/jobs",
        argHint: "[job]",
        label: "Session Jobs",
        description: "Inspect background shell commands and job output",
        category: "View",
        disabled: !opened,
        keywords: ["background", "shell", "output", "ps"],
        run: (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          const allJobs = metadata?.jobs ?? [];
          if (q && q !== "all") {
            const match =
              allJobs.find((j) => j.id.toLowerCase() === q) ??
              allJobs.find((j) => j.id.toLowerCase().startsWith(q)) ??
              allJobs.find((j) => j.title.toLowerCase().includes(q));
            handleOpenJobs(match);
            return;
          }
          handleOpenJobs();
        },
      },
      {
        id: "stats",
        slash: "/stats",
        label: "Usage & Telemetry",
        description: "View token usage, models, tools, and activity heatmap",
        category: "View",
        keywords: ["usage", "tokens", "analytics"],
        run: () => setNav((prev) => (prev === "stats" ? "sessions" : "stats")),
      },
      {
        id: "memories",
        slash: "/memory",
        label: "Memories",
        description: "Browse, add, edit, pin, pause, or delete learned memories",
        category: "View",
        keywords: ["memory", "memories", "facts", "preferences"],
        run: () => setNav((prev) => (prev === "memories" ? "sessions" : "memories")),
      },
      {
        id: "diagnose",
        slash: "/diagnose",
        label: "Session Diagnostics",
        description: "Inspect threads, latency, retries, and database health",
        category: "View",
        keywords: ["health", "debug", "latency"],
        run: handleOpenDiagnose,
      },
      {
        id: "plan",
        slash: "/plan",
        argHint: "[normal|auto|plan]",
        label: currentMode === "plan" ? "Leave Plan Mode" : "Switch to Plan Mode",
        description:
          currentMode === "plan"
            ? "Return from read-only Plan mode to Normal mode"
            : "Enter read-only Plan mode or choose a permission mode",
        category: "Mode",
        disabled: !isLive,
        keywords: ["readonly", "permission", "mode"],
        run: (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) {
            return handleModeChange(currentMode === "plan" ? "normal" : "plan");
          }
          if (q === "normal" || q === "off") return handleModeChange("normal");
          if (q === "auto" || q === "auto_accept" || q === "auto-accept") {
            return handleModeChange("auto_accept");
          }
          if (q === "plan" || q === "on") return handleModeChange("plan");
          setBannerError(`Unknown mode "${q}". Choose normal, auto_accept, or plan.`);
        },
      },
      {
        id: "yolo",
        slash: "/yolo",
        argHint: "[on|off]",
        label: currentYolo ? "Disable YOLO Mode" : "Enable YOLO Mode",
        description: currentYolo
          ? "Require normal tool approvals again"
          : "Auto-approve tool calls without prompting",
        category: "Mode",
        disabled: !isLive,
        keywords: ["auto", "approve", "bypass"],
        run: async (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) {
            await handleToggleYolo();
            return;
          }
          if (q === "on" || q === "true" || q === "enable") {
            if (!currentYolo) await handleToggleYolo();
            return;
          }
          if (q === "off" || q === "false" || q === "disable") {
            if (currentYolo) await handleToggleYolo();
            return;
          }
          setBannerError(`Unknown value "${q}". Use /yolo on or /yolo off.`);
        },
      },
      {
        id: "model",
        slash: "/model",
        argHint: "<name>",
        label: "Switch Model",
        description: currentProfile
          ? `Current: ${shortModelName(currentProfile.model)}`
          : "Change the active model",
        category: "Model",
        disabled: !isLive || !currentProfile,
        keywords: ["llm", "claude", "gpt", "gemini"],
        run: async (arg?: string) => {
          if (!currentProfile) return;
          const q = (arg ?? "").trim();
          if (!q) {
            setDraft("/model ");
            setCursorPos("/model ".length);
            window.requestAnimationFrame(() => textareaRef.current?.focus());
            return;
          }
          const lower = q.toLowerCase();
          const match =
            modelOptions.find((m) => m.toLowerCase() === lower) ??
            modelOptions.find((m) => shortModelName(m).toLowerCase() === lower) ??
            modelOptions.find((m) => m.toLowerCase().includes(lower));
          await handleModelChange(match ?? q, currentProfile.reasoning);
        },
      },
      {
        id: "reasoning",
        slash: "/reasoning",
        argHint: "<level>",
        label: "Set Reasoning Effort",
        description: currentProfile
          ? `Current: ${currentProfile.reasoning}`
          : "Adjust model thinking depth",
        category: "Model",
        disabled: !isLive || !currentProfile,
        keywords: ["think", "thinking", "effort"],
        run: async (arg?: string) => {
          if (!currentProfile) return;
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) {
            setDraft("/reasoning ");
            setCursorPos("/reasoning ".length);
            window.requestAnimationFrame(() => textareaRef.current?.focus());
            return;
          }
          if (!REASONING_LEVELS.includes(q as ReasoningEffort)) {
            setBannerError(
              `Unknown reasoning level "${q}". Choose one of: ${REASONING_LEVELS.join(", ")}.`
            );
            return;
          }
          await handleModelChange(currentProfile.model, q as ReasoningEffort);
        },
      },
      {
        id: "theme",
        slash: "/theme",
        argHint: "[dark|light]",
        label: `Switch to ${theme === "dark" ? "Light" : "Dark"} Theme`,
        description: "Toggle light and dark interface themes",
        category: "View",
        keywords: ["dark", "light", "appearance", "color"],
        run: (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          if (q === "dark" || q === "light") {
            setThemeExplicit(q);
            return;
          }
          if (!q) {
            toggleTheme();
            return;
          }
          setBannerError(`Unknown theme "${q}". Choose dark or light.`);
        },
      },
      {
        id: "sidebar",
        label: sidebarOpen ? "Hide Sessions Sidebar" : "Show Sessions Sidebar",
        description: "Collapse or expand the left sessions sidebar",
        category: "View",
        shortcut: `${modKey}B`,
        keywords: ["rail", "left", "collapse", "sidebar"],
        run: toggleSidebar,
      },
      {
        id: "settings",
        slash: "/settings",
        label: "Settings",
        description: "Appearance, providers, MCP servers, voice, and remote control",
        category: "View",
        shortcut: `${modKey},`,
        keywords: ["preferences", "config", "theme", "providers", "mcp", "voice", "remote"],
        run: () => setSettingsTab("general"),
      },
      {
        id: "providers",
        slash: "/providers",
        label: "Providers & Login",
        description: "Sign in to GitHub Copilot, Claude, OpenAI, or configure API keys",
        category: "Model",
        keywords: ["login", "auth", "oauth", "copilot", "anthropic", "claude", "openai", "deepseek", "api key"],
        run: () => setSettingsTab("providers"),
      },
      {
        id: "voice",
        slash: "/voice",
        label: "Voice Dictation Setup",
        description: voiceStatus?.active_model
          ? `Local Whisper · active: ${voiceStatus.active_model}`
          : "Download and configure local Whisper speech-to-text",
        category: "Model",
        shortcut: "Ctrl+R",
        keywords: ["mic", "whisper", "dictation", "speech", "audio"],
        run: () => setSettingsTab("voice"),
      },
      {
        id: "mcp",
        slash: "/mcp",
        label: "MCP Servers & Config",
        description: "Add, edit, hot-reload MCP servers and edit external config files",
        category: "View",
        keywords: ["mcp", "tools", "servers", "config", "reload", "integrations"],
        run: () => setSettingsTab("mcp"),
      },
      {
        id: "remote",
        slash: "/pair",
        label: "Remote Control & Phone Pairing",
        description: remoteRunning
          ? "Remote P2P host is online · pair a phone or manage devices"
          : "Pair your iPhone / Android over P2P and manage remote access",
        category: "View",
        keywords: ["phone", "iphone", "mobile", "remote", "qr", "pair", "daemon"],
        run: () => setSettingsTab("remote"),
      },
      {
        id: "close-tab",
        label: "Close Current Tab",
        description: "Close the active session tab and release its lease",
        category: "Session",
        shortcut: `${modKey}W`,
        disabled: !activeTabId,
        keywords: ["tab", "close"],
        run: () => {
          if (activeTabId) void closeTab(activeTabId);
        },
      },
      {
        id: "agents",
        label: agentsOpen ? "Hide Side Panel" : "Show Side Panel",
        description: "Toggle the right-hand workspace panel (Agents, Files, Diffs, Terminal)",
        category: "View",
        shortcut: "Ctrl+T",
        keywords: ["sidebar", "panel", "agents", "files", "diffs", "terminal", "threads"],
        run: () => setAgentsOpen((v) => !v),
      },
    ];

    if (isLive && currentProfile) {
      for (const m of modelOptions) {
        if (m === currentProfile.model) continue;
        const short = shortModelName(m);
        const provider = modelProvider(m);
        items.push({
          id: `model:${m}`,
          label: `Model: ${hasMultipleModelProviders && provider ? `${provider}:${short}` : short}`,
          description: hasMultipleModelProviders ? m : "Switch active model",
          category: "Model",
          keywords: ["switch", "model", short, m],
          run: () => handleModelChange(m, currentProfile.reasoning),
        });
      }
      for (const lvl of REASONING_LEVELS) {
        if (lvl === currentProfile.reasoning) continue;
        items.push({
          id: `reasoning:${lvl}`,
          label: `Reasoning: ${lvl}`,
          description: `Set thinking effort to ${lvl}`,
          category: "Model",
          keywords: ["think", "reasoning", lvl],
          run: () => handleModelChange(currentProfile.model, lvl),
        });
      }
    }

    return items;
  }, [
    activeTabId,
    agentsOpen,
    closeTab,
    currentMode,
    currentProfile,
    currentYolo,
    gitStatus,
    handleClearThread,
    handleCompactThread,
    handleModeChange,
    handleModelChange,
    handleOpenDiagnose,
    handleOpenJobs,
    handleToggleYolo,
    handleUnwindThread,
    isLive,
    isRootThread,
    hasMultipleModelProviders,
    metadata?.jobs,
    modelOptions,
    opened,
    openWorkbenchKind,
    refreshGitStatus,
    remoteRunning,
    setThemeExplicit,
    sidebarOpen,
    theme,
    toggleSidebar,
    toggleTheme,
    voiceStatus?.active_model,
  ]);

  // Two-stage slash parsing:
  // Stage 1 ("command"): `/...` with no space yet -> command list with option previews
  // Stage 2 ("arg"):     `/cmd <filter>` -> live argument picker with Tab cycling
  const slashInput = useMemo<
    | { stage: "command"; query: string }
    | { stage: "arg"; cmd: string; rawArg: string }
    | null
  >(() => {
    if (!isLive || !draft.startsWith("/") || draft.includes("\n")) return null;
    const spaceIdx = draft.indexOf(" ");
    if (spaceIdx === -1) {
      if (draft.slice(1).includes("/")) return null;
      return { stage: "command", query: draft.slice(1).toLowerCase() };
    }
    const cmd = draft.slice(0, spaceIdx).toLowerCase();
    if (cmd.slice(1).includes("/")) return null;
    return { stage: "arg", cmd, rawArg: draft.slice(spaceIdx + 1) };
  }, [draft, isLive]);

  const ARG_COMMANDS = useMemo(
    () => new Set(["/model", "/reasoning", "/jobs", "/diff", "/plan", "/yolo", "/theme"]),
    []
  );

  const slashSuggestions = useMemo<SlashSuggestion[]>(() => {
    if (!slashInput || slashInput.stage !== "command") return [];
    const jobs = metadata?.jobs ?? [];
    const activeJobCount = jobs.filter(
      (j) => j.state === "running" || j.state === "stopping" || j.state === "queued"
    ).length;

    const previewFor = (id: string): string | undefined => {
      switch (id) {
        case "reasoning":
          return REASONING_LEVELS.map((l) =>
            l === currentProfile?.reasoning ? `[${l}]` : l
          ).join(" · ");
        case "model":
          return currentProfile
            ? `${shortModelName(currentProfile.model)} · ${modelOptions.length} models`
            : `${modelOptions.length} models`;
        case "jobs":
          return activeJobCount > 0
            ? `${activeJobCount} running · ${jobs.length} total`
            : jobs.length > 0
              ? `${jobs.length} recorded`
              : "none";
        case "diff":
          return gitStatus?.is_repo
            ? gitStatus.dirty > 0
              ? `${gitStatus.branch} · ${gitStatus.dirty} changed`
              : `${gitStatus.branch} · clean`
            : undefined;
        case "plan":
          return (["normal", "auto_accept", "plan"] as PermissionMode[])
            .map((m) => {
              const lbl = m === "auto_accept" ? "auto" : m;
              return m === currentMode ? `[${lbl}]` : lbl;
            })
            .join(" · ");
        case "yolo":
          return currentYolo ? "[on] · off" : "on · [off]";
        case "theme":
          return theme === "dark" ? "[dark] · light" : "dark · [light]";
        default:
          return undefined;
      }
    };

    const base = paletteActions
      .filter((a) => Boolean(a.slash))
      .map<SlashSuggestion>((a) => ({
        id: a.id,
        slash: a.slash!,
        argHint: a.argHint,
        label: a.label,
        description: a.description,
        preview: previewFor(a.id),
        hasArgs: ARG_COMMANDS.has(a.slash!.toLowerCase()),
        disabled: a.disabled,
        needsArg: a.id === "model" || a.id === "reasoning",
      }));

    if (!slashInput.query) return base;
    return base.filter(
      (s) =>
        s.slash.slice(1).toLowerCase().includes(slashInput.query) ||
        s.label.toLowerCase().includes(slashInput.query)
    );
  }, [
    ARG_COMMANDS,
    currentMode,
    currentProfile,
    currentYolo,
    gitStatus,
    metadata?.jobs,
    modelOptions.length,
    paletteActions,
    slashInput,
    theme,
  ]);

  const slashArgContext = useMemo<{
    cmd: string;
    title: string;
    subtitle?: string;
    emptyText: string;
    options: SlashArgOption[];
  } | null>(() => {
    if (!slashInput || slashInput.stage !== "arg") return null;
    const { cmd, rawArg } = slashInput;
    if (!ARG_COMMANDS.has(cmd)) return null;

    // Keep full candidate list visible while cycling via Tab / Shift+Tab.
    const isTabCycling =
      tabCycle !== null &&
      tabCycle.cmd === cmd &&
      rawArg.toLowerCase() === tabCycle.lastFilled.toLowerCase();
    const filterQ = (isTabCycling ? tabCycle.baseQuery : rawArg).trim().toLowerCase();

    const finish = () => {
      setDraft("");
      setCursorPos(0);
      setTabCycle(null);
      setBannerError(null);
    };

    if (cmd === "/reasoning" && currentProfile) {
      const descriptions: Record<ReasoningEffort, string> = {
        off: "No extended thinking — fastest responses",
        low: "Light reasoning for quick edits",
        medium: "Balanced reasoning depth",
        high: "Deep reasoning for complex work",
        max: "Maximum reasoning token budget",
      };
      const all: SlashArgOption[] = REASONING_LEVELS.map((lvl) => {
        const isCurrent = currentProfile.reasoning === lvl;
        return {
          id: `reasoning:${lvl}`,
          value: lvl,
          label: lvl,
          detail: descriptions[lvl],
          badge: isCurrent ? "Current" : undefined,
          badgeTone: isCurrent ? "accent" : "neutral",
          active: isCurrent,
          run: async () => {
            finish();
            await handleModelChange(currentProfile.model, lvl);
          },
        };
      });
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Reasoning effort",
        subtitle: `current: ${currentProfile.reasoning}`,
        emptyText: `No reasoning level matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/model" && currentProfile) {
      const windowById = new Map(models.map((m) => [m.id, m.context_window]));
      const shortCounts = new Map<string, number>();
      for (const m of modelOptions) {
        const short = shortModelName(m);
        shortCounts.set(short, (shortCounts.get(short) ?? 0) + 1);
      }
      const all: SlashArgOption[] = modelOptions.map((m) => {
        const short = shortModelName(m);
        const provider = modelProvider(m);
        const isCurrent = m === currentProfile.model;
        const ctx = windowById.get(m);
        const hasCollision = (shortCounts.get(short) ?? 0) > 1;
        const uniqueVal = hasCollision ? m : short;
        return {
          id: `model:${m}`,
          value: uniqueVal,
          label: short,
          detail: hasMultipleModelProviders || hasCollision ? (provider ?? m) : undefined,
          badge: isCurrent ? "Current" : ctx ? `${formatTokens(ctx)} ctx` : undefined,
          badgeTone: isCurrent ? "accent" : "neutral",
          active: isCurrent,
          run: async () => {
            finish();
            await handleModelChange(m, currentProfile.reasoning);
          },
        };
      });
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Switch model",
        subtitle: `${modelOptions.length} available`,
        emptyText: `No model matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/jobs") {
      const sorted = [...(metadata?.jobs ?? [])].sort((a, b) => {
        const aAct = a.state === "running" || a.state === "stopping" || a.state === "queued" ? 0 : 1;
        const bAct = b.state === "running" || b.state === "stopping" || b.state === "queued" ? 0 : 1;
        if (aAct !== bAct) return aAct - bAct;
        return b.started_at - a.started_at;
      });
      const activeCount = sorted.filter(
        (j) => j.state === "running" || j.state === "stopping" || j.state === "queued"
      ).length;
      const all: SlashArgOption[] = [
        {
          id: "jobs:all",
          value: "all",
          label: "All jobs",
          detail:
            sorted.length > 0
              ? `${activeCount} running · ${sorted.length} total in session`
              : "Open jobs inspector",
          dotTone: activeCount > 0 ? "live" : "muted",
          run: () => {
            finish();
            handleOpenJobs();
          },
        },
        ...sorted.slice(0, 12).map<SlashArgOption>((job) => {
          const tone: SlashArgOption["badgeTone"] =
            job.state === "running"
              ? "live"
              : job.state === "stopping"
                ? "warn"
                : job.state === "failed"
                  ? "danger"
                  : "neutral";
          const dotTone: SlashArgOption["dotTone"] =
            job.state === "running"
              ? "live"
              : job.state === "stopping"
                ? "warn"
                : job.state === "failed"
                  ? "danger"
                  : "muted";
          const stateLabel =
            job.state === "running"
              ? "Running"
              : job.state === "stopping"
                ? "Stopping…"
                : job.state === "completed"
                  ? "Done"
                  : job.state === "failed"
                    ? "Failed"
                    : job.state === "cancelled"
                      ? "Stopped"
                      : job.state;
          return {
            id: `job:${job.id}`,
            value: job.id.slice(0, 8),
            label: job.title,
            detail: `${job.background ? "bg · " : ""}${formatRelativeTime(job.started_at)}`,
            badge: stateLabel,
            badgeTone: tone,
            dotTone,
            run: () => {
              finish();
              handleOpenJobs(job);
            },
          };
        }),
      ];
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              o.value.toLowerCase().includes(filterQ) ||
              (o.badge?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Session jobs",
        subtitle: activeCount > 0 ? `${activeCount} active` : `${sorted.length} recorded`,
        emptyText: `No job matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/diff") {
      const files = gitStatus?.files ?? [];
      const codeFor = (status: string): { code: string; cls: string } => {
        switch (status) {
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
      };
      const all: SlashArgOption[] = [
        {
          id: "diff:all",
          value: "all",
          label: "All changes",
          detail: gitStatus?.dirty
            ? `${gitStatus.dirty} uncommitted files on ${gitStatus.branch || "HEAD"}`
            : "Working tree is clean",
          dotTone: gitStatus?.dirty ? "warn" : "live",
          run: () => {
            finish();
            void refreshGitStatus();
            openWorkbenchKind("diffs", null);
          },
        },
        ...files.slice(0, 20).map<SlashArgOption>((f) => {
          const slash = f.path.lastIndexOf("/");
          const base = slash >= 0 ? f.path.slice(slash + 1) : f.path;
          const dir = slash >= 0 ? f.path.slice(0, slash) : "";
          return {
            id: `diff:${f.path}`,
            value: f.path,
            label: base,
            detail: dir || f.status,
            codeBadge: codeFor(f.status),
            run: () => {
              finish();
              void refreshGitStatus();
              openWorkbenchKind("diffs", f.path);
            },
          };
        }),
      ];
      const options = filterQ
        ? all.filter(
            (o) =>
              o.value.toLowerCase().includes(filterQ) ||
              o.label.toLowerCase().includes(filterQ)
          )
        : all;
      return {
        cmd,
        title: "Workspace changes",
        subtitle: gitStatus?.is_repo ? gitStatus.branch || "HEAD" : "not a git repo",
        emptyText: `No changed file matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/plan") {
      const modes: Array<{ mode: PermissionMode; value: string; label: string; detail: string }> = [
        {
          mode: "normal",
          value: "normal",
          label: "normal",
          detail: "Ask before writes and shell commands",
        },
        {
          mode: "auto_accept",
          value: "auto_accept",
          label: "auto_accept",
          detail: "Auto-approve edits while asking on shell commands",
        },
        {
          mode: "plan",
          value: "plan",
          label: "plan",
          detail: "Read-only planning mode until plan is approved",
        },
      ];
      const all: SlashArgOption[] = modes.map((m) => ({
        id: `mode:${m.mode}`,
        value: m.value,
        label: m.label,
        detail: m.detail,
        badge: currentMode === m.mode ? "Current" : undefined,
        badgeTone: currentMode === m.mode ? "accent" : "neutral",
        active: currentMode === m.mode,
        run: async () => {
          finish();
          await handleModeChange(m.mode);
        },
      }));
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Permission mode",
        subtitle: `current: ${currentMode}`,
        emptyText: `No mode matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/yolo") {
      const all: SlashArgOption[] = [
        {
          id: "yolo:on",
          value: "on",
          label: "on",
          detail: "Auto-approve tool calls without prompting",
          badge: currentYolo ? "Current" : undefined,
          badgeTone: currentYolo ? "danger" : "neutral",
          active: currentYolo,
          run: async () => {
            finish();
            if (!currentYolo) await handleToggleYolo();
          },
        },
        {
          id: "yolo:off",
          value: "off",
          label: "off",
          detail: "Require normal tool approval prompts",
          badge: !currentYolo ? "Current" : undefined,
          badgeTone: !currentYolo ? "accent" : "neutral",
          active: !currentYolo,
          run: async () => {
            finish();
            if (currentYolo) await handleToggleYolo();
          },
        },
      ];
      const options = filterQ
        ? all.filter((o) => o.label.includes(filterQ) || (o.detail?.toLowerCase().includes(filterQ) ?? false))
        : all;
      return {
        cmd,
        title: "YOLO mode",
        subtitle: currentYolo ? "currently ON" : "currently OFF",
        emptyText: `Use on or off`,
        options,
      };
    }

    if (cmd === "/theme") {
      const all: SlashArgOption[] = [
        {
          id: "theme:dark",
          value: "dark",
          label: "dark",
          detail: "Dark interface theme",
          badge: theme === "dark" ? "Current" : undefined,
          badgeTone: theme === "dark" ? "accent" : "neutral",
          active: theme === "dark",
          run: () => {
            finish();
            setThemeExplicit("dark");
          },
        },
        {
          id: "theme:light",
          value: "light",
          label: "light",
          detail: "Light interface theme",
          badge: theme === "light" ? "Current" : undefined,
          badgeTone: theme === "light" ? "accent" : "neutral",
          active: theme === "light",
          run: () => {
            finish();
            setThemeExplicit("light");
          },
        },
      ];
      const options = filterQ ? all.filter((o) => o.label.includes(filterQ)) : all;
      return {
        cmd,
        title: "Interface theme",
        subtitle: `current: ${theme}`,
        emptyText: "Use dark or light",
        options,
      };
    }

    return null;
  }, [
    ARG_COMMANDS,
    currentMode,
    currentProfile,
    currentYolo,
    gitStatus,
    handleModeChange,
    handleModelChange,
    handleOpenJobs,
    handleToggleYolo,
    hasMultipleModelProviders,
    metadata?.jobs,
    modelOptions,
    models,
    refreshGitStatus,
    setThemeExplicit,
    slashInput,
    tabCycle,
    theme,
  ]);

  const mentionMatch = useMemo<{ start: number; end: number; query: string } | null>(() => {
    if (!isLive || !opened?.session.workspace) return null;
    const pos = Math.min(cursorPos, draft.length);
    const before = draft.slice(0, pos);
    const m = /(?:^|\s)@([^\s@]*)$/.exec(before);
    if (!m) return null;
    const atIndex = before.lastIndexOf("@");
    if (atIndex < 0) return null;
    return { start: atIndex, end: pos, query: m[1] ?? "" };
  }, [cursorPos, draft, isLive, opened?.session.workspace]);

  const popoverKey =
    slashInput?.stage === "command"
      ? `slash:${slashInput.query}`
      : slashInput?.stage === "arg" && slashArgContext
        ? `slash-arg:${slashInput.cmd}:${
            tabCycle &&
            tabCycle.cmd === slashInput.cmd &&
            slashInput.rawArg.toLowerCase() === tabCycle.lastFilled.toLowerCase()
              ? tabCycle.baseQuery
              : slashInput.rawArg
          }`
        : mentionMatch !== null
          ? `mention:${mentionMatch.start}:${mentionMatch.query}`
          : null;
  const slashPopoverOpen =
    slashInput?.stage === "command" &&
    slashSuggestions.length > 0 &&
    popoverDismissedFor !== popoverKey;
  const slashArgPopoverOpen =
    slashInput?.stage === "arg" &&
    slashArgContext !== null &&
    popoverDismissedFor !== popoverKey;
  const filePopoverOpen =
    !slashPopoverOpen &&
    !slashArgPopoverOpen &&
    mentionMatch !== null &&
    popoverDismissedFor !== popoverKey;

  useEffect(() => {
    setPopoverIndex(0);
    if (popoverKey === null) {
      setPopoverDismissedFor(null);
      setTabCycle(null);
    }
  }, [popoverKey]);

  // Clear cached @mention results whenever the active workspace changes
  useEffect(() => {
    setFileResults([]);
  }, [opened?.session.workspace]);

  // Debounced workspace file search for @mention
  useEffect(() => {
    if (!filePopoverOpen || !mentionMatch || !opened?.session.workspace) {
      fileSearchGenRef.current += 1;
      setFileLoading(false);
      return;
    }
    const ws = opened.session.workspace;
    const q = mentionMatch.query;
    const gen = ++fileSearchGenRef.current;
    setFileLoading(true);
    const timer = window.setTimeout(() => {
      api
        .listWorkspaceFiles(ws, q)
        .then((files) => {
          if (fileSearchGenRef.current === gen) {
            setFileResults(files.slice(0, 12));
          }
        })
        .catch(() => {
          if (fileSearchGenRef.current === gen) {
            setFileResults([]);
          }
        })
        .finally(() => {
          if (fileSearchGenRef.current === gen) {
            setFileLoading(false);
          }
        });
    }, 70);
    return () => {
      window.clearTimeout(timer);
      fileSearchGenRef.current += 1;
      setFileLoading(false);
    };
  }, [filePopoverOpen, mentionMatch, opened?.session.workspace]);

  const registerTerminalHandle = useCallback(
    (tabId: string, handle: TerminalPaneHandle | null) => {
      if (handle) {
        terminalHandlesRef.current.set(tabId, handle);
      } else {
        terminalHandlesRef.current.delete(tabId);
      }
    },
    []
  );

  const attachTerminalSnapshot = useCallback((snapshot: TerminalSnapshot) => {
    const id = `term-${snapshot.tabId}-${Date.now()}`;
    setPendingTerminals((prev) => [
      ...prev.filter((item) => item.tabId !== snapshot.tabId),
      { ...snapshot, id },
    ]);
    setBannerError(null);
    window.requestAnimationFrame(() => {
      textareaRef.current?.focus();
    });
  }, []);

  const readTerminalSnapshotById = useCallback(
    (tabId?: string): TerminalSnapshot | null => {
      if (tabId) {
        return terminalHandlesRef.current.get(tabId)?.readSnapshot() ?? null;
      }
      const tabs = workbenchTabsRef.current.filter((t) => t.kind === "terminal");
      if (tabs.length === 0) return null;
      const active =
        tabs.find((t) => t.id === activeWorkbenchTabId) ?? tabs[tabs.length - 1];
      return terminalHandlesRef.current.get(active.id)?.readSnapshot() ?? null;
    },
    [activeWorkbenchTabId]
  );

  const terminalMentionItems = useMemo<MentionSpecialItem[]>(() => {
    if (!mentionMatch) return [];
    const termTabs = workbenchTabs.filter((t) => t.kind === "terminal");
    if (termTabs.length === 0) return [];
    const rawQ = mentionMatch.query.toLowerCase();
    const activeTerm =
      termTabs.find((t) => t.id === activeWorkbenchTabId) ?? termTabs[termTabs.length - 1];
    const items: MentionSpecialItem[] = [];
    if (
      rawQ === "" ||
      "terminal".startsWith(rawQ) ||
      activeTerm.title.toLowerCase().includes(rawQ)
    ) {
      items.push({
        id: `special-term-active`,
        kind: "terminal",
        label: "@terminal",
        detail: `${activeTerm.title} · attach selection or recent output`,
        tabId: activeTerm.id,
      });
    }
    if (termTabs.length > 1) {
      for (const tab of termTabs) {
        if (tab.id === activeTerm.id) continue;
        const slug = `terminal:${tab.title.toLowerCase().replace(/\s+/g, "-")}`;
        if (rawQ === "" || slug.includes(rawQ) || tab.title.toLowerCase().includes(rawQ)) {
          items.push({
            id: `special-term-${tab.id}`,
            kind: "terminal",
            label: `@${slug}`,
            detail: `${tab.title} · attach selection or recent output`,
            tabId: tab.id,
          });
        }
      }
    }
    return items;
  }, [activeWorkbenchTabId, mentionMatch, workbenchTabs]);

  const pickSpecialMention = useCallback(
    (item: MentionSpecialItem) => {
      const snap = readTerminalSnapshotById(item.tabId);
      if (mentionMatch) {
        const before = draft.slice(0, mentionMatch.start);
        const after = draft.slice(mentionMatch.end);
        const next = `${before}${after}`;
        const nextPos = before.length;
        setDraft(next);
        setCursorPos(nextPos);
        setPopoverDismissedFor(null);
        window.requestAnimationFrame(() => {
          const ta = textareaRef.current;
          if (ta) {
            ta.focus();
            ta.setSelectionRange(nextPos, nextPos);
          }
        });
      }
      if (!snap) {
        setBannerError("Terminal has no output yet — run a command or select text first.");
        return;
      }
      attachTerminalSnapshot(snap);
    },
    [attachTerminalSnapshot, draft, mentionMatch, readTerminalSnapshotById]
  );

  const insertMentionAtCaret = useCallback(
    (filePath: string) => {
      const normalized = filePath.trim();
      if (!normalized) return;
      if (mentionMatch) {
        const before = draft.slice(0, mentionMatch.start);
        const after = draft.slice(mentionMatch.end);
        const next = `${before}${after}`;
        const nextPos = before.length;
        setDraft(next);
        setCursorPos(nextPos);
        setPopoverDismissedFor(null);
        window.requestAnimationFrame(() => {
          const ta = textareaRef.current;
          if (ta) {
            ta.focus();
            ta.setSelectionRange(nextPos, nextPos);
          }
        });
      } else {
        window.requestAnimationFrame(() => {
          textareaRef.current?.focus();
        });
      }
      setPendingFiles((prev) => (prev.includes(normalized) ? prev : [...prev, normalized]));
    },
    [draft, mentionMatch]
  );

  const executeSlashCommand = useCallback(
    async (raw: string): Promise<boolean> => {
      const trimmed = raw.trim();
      if (!trimmed.startsWith("/")) return false;
      const spaceIdx = trimmed.indexOf(" ");
      const cmdToken = (spaceIdx === -1 ? trimmed : trimmed.slice(0, spaceIdx)).toLowerCase();
      const arg = spaceIdx === -1 ? "" : trimmed.slice(spaceIdx + 1).trim();
      // Do not hijack filesystem paths like /Users/foo/bar
      if (cmdToken.slice(1).includes("/")) return false;
      const action = paletteActions.find((a) => a.slash?.toLowerCase() === cmdToken);
      if (!action) {
        // Intercept simple single-word /unknown commands cleanly with a helpful hint.
        if (/^\/[a-z][a-z0-9_-]*$/.test(cmdToken)) {
          setBannerError(
            `Unknown command ${cmdToken}. Press Cmd/Ctrl+K or type / to see available commands.`
          );
          return true;
        }
        return false;
      }
      if (action.disabled) {
        setBannerError(`${action.slash} is unavailable in the current session state.`);
        return true;
      }
      setDraft("");
      setCursorPos(0);
      setBannerError(null);
      await action.run(arg || undefined);
      return true;
    },
    [paletteActions]
  );

  const handleSubmit = async (forceSteer = false) => {
    let text = draft.trim();
    const images = pendingImages;
    const terminals = [...pendingTerminals];
    const files = [...pendingFiles];

    if (
      (!text && images.length === 0 && terminals.length === 0 && files.length === 0) ||
      !opened ||
      sending
    ) {
      return;
    }
    if (
      text.startsWith("/") &&
      images.length === 0 &&
      terminals.length === 0 &&
      files.length === 0
    ) {
      const handled = await executeSlashCommand(text);
      if (handled) return;
    }
    if (opened.mode !== "live" || !selectedThreadId) return;

    // Expand inline @terminal and @terminal:<slug> tokens directly from live terminal buffers
    // without matching workspace paths like @terminal.ts or @terminal/mod.rs.
    const terminalTokenRe = /(^|\s)@terminal(?::([a-z0-9_-]+))?(?=$|\s|[.,!?;:)](?:\s|$))/gi;
    const tokenMatches = Array.from(text.matchAll(terminalTokenRe));
    if (tokenMatches.length > 0) {
      const termTabs = workbenchTabsRef.current.filter((t) => t.kind === "terminal");
      for (const m of tokenMatches) {
        const slug = m[2]?.toLowerCase();
        let targetTabId: string | undefined;
        if (slug) {
          const found = termTabs.find(
            (t) => t.title.toLowerCase().replace(/\s+/g, "-") === slug
          );
          if (!found) {
            setBannerError(`No open terminal tab matching @terminal:${slug}.`);
            return;
          }
          targetTabId = found.id;
        }
        const snap = readTerminalSnapshotById(targetTabId);
        if (!snap) {
          setBannerError(
            "No terminal output available for @terminal — open a Terminal tab and run a command first."
          );
          return;
        }
        if (!terminals.some((t) => t.tabId === snap.tabId)) {
          terminals.push({ ...snap, id: `inline-${snap.tabId}` });
        }
      }
      text = text
        .replace(terminalTokenRe, "$1")
        .replace(/[ \t]{2,}/g, " ")
        .replace(/^[ \t]+|[ \t]+$/gm, "")
        .trim();
    }

    let finalText = text;
    if (files.length > 0) {
      const mentions = files.map((p) => `@${p}`).join(" ");
      finalText = finalText ? `${mentions}\n${finalText}` : mentions;
    }
    if (terminals.length > 0) {
      const blocks = terminals.map((t) => {
        const source = t.isSelection ? "selection" : "recent";
        return `<terminal-output shell="${t.title}" source="${source}" lines="${t.lineCount}">\n\`\`\`text\n${t.text}\n\`\`\`\n</terminal-output>`;
      });
      const promptBody = finalText || "Inspect this terminal output.";
      finalText = `${blocks.join("\n\n")}\n\n${promptBody}`;
    }

    setSending(true);
    setBannerError(null);
    try {
      const payload: ImageAttachmentInput[] = images.map((img) => ({
        media_type: img.mediaType,
        filename: img.filename,
        data_base64: img.dataBase64,
      }));
      await api.submitMessage(
        selectedThreadId,
        finalText,
        forceSteer,
        opened.session.id,
        payload
      );
      setDraft("");
      setPendingImages([]);
      setPendingTerminals([]);
      setPendingFiles([]);
      setCursorPos(0);
      if (hasMoreAfterRef.current) {
        await handleJumpToLatest();
      } else {
        await refreshActiveThread();
      }
      if (!sessions.some((s) => s.id === opened.session.id)) {
        void refreshSessionsList();
      }
    } catch (e) {
      setBannerError(String(e));
    } finally {
      setSending(false);
    }
  };

  const handleSteerQueued = useCallback(
    async (submissionId: string) => {
      if (!opened || opened.mode !== "live") return;
      setSteeringIds((prev) => ({ ...prev, [submissionId]: true }));
      setBannerError(null);
      try {
        await api.steerSubmission(submissionId, opened.session.id);
        await refreshActiveThread();
      } catch (e) {
        setBannerError(String(e));
      } finally {
        setSteeringIds((prev) => {
          const next = { ...prev };
          delete next[submissionId];
          return next;
        });
      }
    },
    [opened, refreshActiveThread]
  );

  const handleRecallQueued = useCallback(
    async (submissionId: string, editText?: string) => {
      if (!opened || opened.mode !== "live") return;
      setRecallingIds((prev) => ({ ...prev, [submissionId]: true }));
      setBannerError(null);
      try {
        await api.recallSubmission(submissionId, opened.session.id);
        if (editText !== undefined) {
          setDraft((prev) => {
            const trimmed = prev.trim();
            return trimmed ? `${editText}\n${prev}` : editText;
          });
          window.requestAnimationFrame(() => {
            const el = textareaRef.current;
            if (el) {
              el.focus();
              const end = el.value.length;
              el.setSelectionRange(end, end);
              setCursorPos(end);
            }
          });
        }
        await refreshActiveThread();
      } catch (e) {
        setBannerError(String(e));
      } finally {
        setRecallingIds((prev) => {
          const next = { ...prev };
          delete next[submissionId];
          return next;
        });
      }
    },
    [opened, refreshActiveThread]
  );

  const onboardingActive = Boolean(bootstrap && authStatus && !authStatus.has_any_auth);

  // Global keyboard shortcuts:
  // Cmd/Ctrl+F (Find in thread), Cmd/Ctrl+K (Palette), Cmd/Ctrl+N (New Session),
  // Cmd/Ctrl+B (Toggle Left Sidebar), Cmd/Ctrl+W (Close Tab), Cmd/Ctrl+1..9 (Switch Tab),
  // Ctrl+T (Side panel — no Ctrl+G), Ctrl+R (Voice dictation), Cmd/Ctrl+V (native clipboard paste),
  // Esc (cancel voice -> close overlay/find/popover -> stop active turn).
  useEffect(() => {
    if (onboardingActive) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const key = e.key.toLowerCase();
      const targetEl = e.target as HTMLElement | null;
      const inTerminal = Boolean(targetEl?.closest?.(".wb-terminal-host, .xterm"));
      const primaryMod = IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      const allowPrimaryShortcuts = primaryMod && !e.altKey && (!inTerminal || IS_MAC);

      if (allowPrimaryShortcuts && key === "f") {
        if (openedRef.current && nav === "sessions") {
          e.preventDefault();
          setFindOpen(true);
          setFindFocusToken((t) => t + 1);
          return;
        }
      }
      if (allowPrimaryShortcuts && key === ",") {
        e.preventDefault();
        setSettingsTab((prev) => (prev ? null : "general"));
        return;
      }
      if (allowPrimaryShortcuts && key === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if (allowPrimaryShortcuts && key === "b") {
        e.preventDefault();
        toggleSidebar();
        return;
      }
      if (allowPrimaryShortcuts && key === "n") {
        e.preventDefault();
        setPaletteOpen(false);
        setNewSessionOpen(true);
        return;
      }
      if (allowPrimaryShortcuts && key === "w") {
        if (activeTabIdRef.current) {
          e.preventDefault();
          void closeTab(activeTabIdRef.current);
          return;
        }
      }
      if (allowPrimaryShortcuts && /^[1-9]$/.test(e.key)) {
        const tabs = openTabsRef.current;
        if (tabs.length > 0) {
          e.preventDefault();
          const num = Number.parseInt(e.key, 10);
          const target = num === 9 ? tabs[tabs.length - 1] : tabs[num - 1];
          if (target) {
            void openSession(target.sessionId);
          }
          return;
        }
      }
      if (!inTerminal && (e.metaKey || e.ctrlKey) && !e.altKey && key === "v") {
        const active = document.activeElement;
        const inComposer = active === textareaRef.current;
        const inOtherInput =
          active instanceof HTMLInputElement ||
          (active instanceof HTMLTextAreaElement && !inComposer);
        if (!inOtherInput && openedRef.current?.mode === "live") {
          // Inside the composer, let the OS native paste shortcut (Cmd+V on macOS,
          // Ctrl+V on Windows/Linux) flow to <textarea onPaste> so plain-text undo works.
          // Intercept Ctrl+V on macOS (WebKit doesn't fire paste) AND any Cmd/Ctrl+V
          // pressed while focus is outside an input (e.g. transcript viewport).
          const isMacCtrlV = IS_MAC && e.ctrlKey && !e.metaKey;
          if (!inComposer || isMacCtrlV) {
            e.preventDefault();
            void handleNativeClipboardPaste({ insertTextFallback: true });
            return;
          }
        }
      }
      if (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && key === "t") {
        e.preventDefault();
        setAgentsOpen((v) => !v);
        return;
      }
      if (!inTerminal && e.ctrlKey && !e.metaKey && !e.altKey && key === "r") {
        if (isLive || voiceState !== "idle") {
          e.preventDefault();
          void handleToggleVoice();
          return;
        }
      }
      if (!inTerminal && e.key === "Escape") {
        if (voiceState === "listening" || voiceState === "loading") {
          e.preventDefault();
          void handleCancelVoice();
        } else if (policyMenuOpen) {
          e.preventDefault();
          setPolicyMenuOpen(false);
        } else if (paletteOpen) {
          e.preventDefault();
          setPaletteOpen(false);
        } else if (findOpen) {
          e.preventDefault();
          setFindOpen(false);
        } else if (settingsTab) {
          e.preventDefault();
          setSettingsTab(null);
        } else if (inspector) {
          e.preventDefault();
          setInspector(null);
        } else if (jobsModalOpen) {
          e.preventDefault();
          setJobsModalOpen(false);
        } else if (newSessionOpen) {
          e.preventDefault();
          setNewSessionOpen(false);
        } else if (slashPopoverOpen || slashArgPopoverOpen || filePopoverOpen) {
          e.preventDefault();
          if (popoverKey) setPopoverDismissedFor(popoverKey);
        } else if (isLive && isThreadBusy && selectedThreadId && openedRef.current) {
          e.preventDefault();
          api
            .stopThread(selectedThreadId, openedRef.current.session.id)
            .then(() => refreshActiveThread())
            .catch((err) => setBannerError(String(err)));
        }
      }
    };
    const onWindowPaste = (e: ClipboardEvent) => {
      const targetEl = e.target as HTMLElement | null;
      const active = document.activeElement;
      if (
        targetEl?.closest?.(".wb-terminal-host, .xterm") ||
        (active instanceof HTMLElement && active.closest(".wb-terminal-host, .xterm"))
      ) {
        return;
      }
      if (active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement) {
        return;
      }
      if (openedRef.current?.mode !== "live") return;
      const items = Array.from(e.clipboardData?.items ?? []);
      const webImages = items
        .filter((item) => item.kind === "file" && ALLOWED_IMAGE_TYPES.has(item.type.toLowerCase()))
        .map((item) => item.getAsFile())
        .filter((f): f is File => f !== null);
      if (webImages.length > 0) {
        e.preventDefault();
        void handleAddImageFiles(webImages);
        textareaRef.current?.focus();
        return;
      }
      e.preventDefault();
      void handleNativeClipboardPaste({ insertTextFallback: false });
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("paste", onWindowPaste);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("paste", onWindowPaste);
    };
  }, [
    closeTab,
    filePopoverOpen,
    findOpen,
    handleAddImageFiles,
    handleCancelVoice,
    handleNativeClipboardPaste,
    handleToggleVoice,
    inspector,
    isLive,
    isThreadBusy,
    jobsModalOpen,
    nav,
    newSessionOpen,
    onboardingActive,
    openSession,
    paletteOpen,
    policyMenuOpen,
    popoverKey,
    refreshActiveThread,
    selectedThreadId,
    settingsTab,
    slashArgPopoverOpen,
    slashPopoverOpen,
    toggleSidebar,
    voiceState,
  ]);

  const threadDecisions = useMemo(
    () => (view?.decisions ?? []).filter((d) => d.thread === selectedThreadId),
    [selectedThreadId, view?.decisions]
  );

  const openTabStatuses = useMemo<Record<string, SessionTabStatus>>(() => {
    const out: Record<string, SessionTabStatus> = {};
    for (const t of openTabs) {
      out[t.sessionId] = t.status;
    }
    return out;
  }, [openTabs]);

  const hasWaitingTabs = useMemo(
    () =>
      openTabs.some(
        (t) =>
          t.sessionId !== activeTabId &&
          (t.status === "waiting" || t.status === "failed" || t.unread)
      ),
    [activeTabId, openTabs]
  );

  const runningJobsCount = useMemo(
    () =>
      (metadata?.jobs ?? []).filter(
        (j) =>
          j.kind === "shell" &&
          j.background &&
          (j.state === "running" || j.state === "stopping")
      ).length,
    [metadata?.jobs]
  );

  const toggleWorkspaceGroup = useCallback((groupKey: string) => {
    setCollapsedWorkspaces((prev) => {
      const next = new Set(prev);
      if (next.has(groupKey)) next.delete(groupKey);
      else next.add(groupKey);
      try {
        localStorage.setItem("bob-collapsed-workspaces-v1", JSON.stringify([...next]));
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const startSidebarResize = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      sidebarResizeCleanupRef.current?.();
      const startX = e.clientX;
      const startWidth = sidebarWidth;
      let latest = startWidth;
      setResizingSidebar(true);
      const onMove = (ev: MouseEvent) => {
        latest = clampSidebarWidth(startWidth + (ev.clientX - startX));
        setSidebarWidth(latest);
      };
      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        sidebarResizeCleanupRef.current = null;
      };
      const onUp = () => {
        cleanup();
        setResizingSidebar(false);
        try {
          localStorage.setItem("bob-sidebar-width", String(latest));
        } catch {
          // ignore
        }
      };
      sidebarResizeCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [sidebarWidth]
  );

  useEffect(() => {
    return () => {
      sidebarResizeCleanupRef.current?.();
    };
  }, []);

  const resetSidebarWidth = useCallback(() => {
    setSidebarWidth(SIDEBAR_DEFAULT_WIDTH);
    try {
      localStorage.setItem("bob-sidebar-width", String(SIDEBAR_DEFAULT_WIDTH));
    } catch {
      // ignore
    }
  }, []);

  const groupedSessions = useMemo(() => {
    const groups: Array<{
      key: string;
      name: string;
      sessions: SessionSummary[];
      statusDot: "waiting" | "failed" | "working" | "unread" | "live" | "open" | null;
    }> = [];
    const byKey = new Map<string, (typeof groups)[number]>();
    const tabById = new Map(openTabs.map((t) => [t.sessionId, t]));
    const rank: Record<string, number> = {
      waiting: 5,
      failed: 4,
      working: 3,
      unread: 2,
      live: 1,
      open: 0,
    };

    for (const s of sessions) {
      const tab = tabById.get(s.id);
      if (s.message_count === 0 && !tab && opened?.session.id !== s.id) {
        continue;
      }
      const meta = workspaceGroups[s.workspace];
      const key = meta?.group_key || s.workspace || "__unknown__";
      const name = meta?.group_name || workspaceName(s.workspace) || "Other";
      let group = byKey.get(key);
      if (!group) {
        group = { key, name, sessions: [], statusDot: null };
        byKey.set(key, group);
        groups.push(group);
      }
      group.sessions.push(s);

      let candidate: (typeof group)["statusDot"] = null;
      if (tab) {
        candidate =
          tab.status === "waiting"
            ? "waiting"
            : tab.status === "failed"
              ? "failed"
              : tab.status === "working"
                ? "working"
                : tab.unread
                  ? "unread"
                  : "open";
      } else if (activeIds.has(s.id)) {
        candidate = "live";
      }
      if (
        candidate &&
        (!group.statusDot || (rank[candidate] ?? -1) > (rank[group.statusDot] ?? -1))
      ) {
        group.statusDot = candidate;
      }
    }
    return groups;
  }, [activeIds, openTabs, opened?.session.id, sessions, workspaceGroups]);

  if (onboardingActive) {
    return <ProviderOnboarding onAuthenticated={handleOnboardingComplete} />;
  }

  return (
    <div className="app-frame">
      <TabBar
        tabs={openTabs}
        activeTabId={nav === "sessions" ? activeTabId : null}
        agentsOpen={agentsOpen}
        showAgentsToggle={nav === "sessions" && Boolean(opened)}
        activeAgentsCount={activeAgentsCount}
        waitingAgentsCount={waitingAgentsCount}
        onToggleAgents={() => setAgentsOpen((v) => !v)}
        onOpenPalette={() => setPaletteOpen(true)}
        onSelectTab={(sid) => void openSession(sid)}
        onCloseTab={(sid) => void closeTab(sid)}
        onNewTab={() => setNewSessionOpen(true)}
      />

      <div
        className={`app-shell ${!sidebarOpen ? "rail-collapsed" : ""} ${
          resizingSidebar ? "rail-resizing" : ""
        }`}
        style={{ "--left-rail-width": `${sidebarWidth}px` } as React.CSSProperties}
      >
        <ActivityBar
          nav={nav}
          sidebarOpen={sidebarOpen}
          hasWaitingTabs={hasWaitingTabs}
          gitDirtyCount={gitStatus?.dirty ?? 0}
          hasWorkspace={Boolean(opened?.session.workspace)}
          runningJobsCount={runningJobsCount}
          hasSession={Boolean(opened)}
          voiceListening={voiceState === "listening"}
          remoteRunning={remoteRunning}
          settingsOpen={settingsTab !== null}
          onClickSessions={() => {
            if (nav !== "sessions") {
              setNav("sessions");
              if (!sidebarOpen) toggleSidebar();
            } else {
              toggleSidebar();
            }
          }}
          onNewSession={() => setNewSessionOpen(true)}
          onOpenGit={() => {
            void refreshGitStatus();
            openWorkbenchKind((gitStatus?.dirty ?? 0) > 0 ? "diffs" : "files");
          }}
          onOpenJobs={() => handleOpenJobs()}
          onClickDiagnostics={() =>
            setNav((prev) => (prev === "diagnostics" ? "sessions" : "diagnostics"))
          }
          onClickStats={() => setNav((prev) => (prev === "stats" ? "sessions" : "stats"))}
          onClickMemories={() =>
            setNav((prev) => (prev === "memories" ? "sessions" : "memories"))
          }
          onOpenSettings={() => setSettingsTab((prev) => (prev ? null : "general"))}
        />

        {/* Collapsible Sessions Drawer */}
        {sidebarOpen && (
          <aside className="left-rail">
            <div className="rail-head">
              <span className="rail-head-title">Sessions</span>
              <div style={{ display: "flex", alignItems: "center", gap: 2 }}>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 26, width: 26, padding: 0 }}
                  title="New session"
                  onClick={() => setNewSessionOpen(true)}
                >
                  <Plus size={14} />
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 26, width: 26, padding: 0 }}
                  title="Refresh sessions"
                  onClick={() => refreshSessionsList()}
                >
                  <RefreshCw size={12} className={loadingSessions ? "spin" : ""} />
                </button>
              </div>
            </div>

        <div className="rail-search-wrap">
          <div className="search-box">
            <Search size={14} />
            <input
              type="text"
              className="search-input"
              placeholder="Search sessions…"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            {search && (
              <button
                type="button"
                className="search-clear-btn"
                onClick={() => setSearch("")}
                title="Clear search"
              >
                <X size={12} />
              </button>
            )}
          </div>
        </div>

        <div
          className="session-list"
          onScroll={(e) => {
            const el = e.currentTarget;
            if (el.scrollHeight - el.scrollTop - el.clientHeight >= 140) return;
            if (nextBefore !== null && !loadingSessions) {
              refreshSessionsList({ appendBefore: nextBefore });
            }
          }}
        >
          <>
              {groupedSessions.map((group) => {
                const isSearching = search.trim().length > 0;
                const collapsed = !isSearching && collapsedWorkspaces.has(group.key);
                return (
                  <div key={group.key} className="session-group">
                    <button
                      type="button"
                      className="session-group-head"
                      onClick={() => toggleWorkspaceGroup(group.key)}
                      title={group.key}
                    >
                      <span className="session-group-left">
                        <span className="session-group-icon-slot" aria-hidden="true">
                          {collapsed ? (
                            <>
                              <Folder size={14} className="session-group-folder" />
                              <ChevronRight size={14} className="session-group-chevron" />
                            </>
                          ) : (
                            <>
                              <FolderOpen size={14} className="session-group-folder" />
                              <ChevronDown size={14} className="session-group-chevron" />
                            </>
                          )}
                        </span>
                        <span className="session-group-name">{group.name}</span>
                      </span>
                      <span className="session-group-right">
                        {collapsed &&
                          group.statusDot &&
                          (group.statusDot === "live" ? (
                            <span className="live-dot" title="Active in another bob process" />
                          ) : (
                            <span
                              className={`tab-status-dot ${group.statusDot}`}
                              title={`Session ${group.statusDot}`}
                            />
                          ))}
                        <span className="session-group-count mono">
                          {group.sessions.length}
                        </span>
                      </span>
                    </button>

                    {!collapsed && (
                      <div className="session-group-items">
                        {group.sessions.map((s) => {
                          const selected = opened?.session.id === s.id;
                          const tab = openTabs.find((t) => t.sessionId === s.id);
                          const isActiveElsewhere = activeIds.has(s.id) && !tab;
                          const meta = workspaceGroups[s.workspace];
                          const subLabel = meta?.is_worktree
                            ? meta.branch || meta.workspace_label
                            : meta?.workspace_label || null;
                          return (
                            <button
                              key={s.id}
                              type="button"
                              className={`session-item ${selected ? "selected" : ""}`}
                              onClick={() => openSession(s.id)}
                              title={s.workspace}
                            >
                              <div className="session-item-top">
                                <span className="session-title">
                                  {s.title || s.preview || "Untitled session"}
                                </span>
                                <span className="session-item-trail">
                                  {tab ? (
                                    <span
                                      className={`tab-status-dot ${
                                        tab.status === "working"
                                          ? "working"
                                          : tab.status === "waiting"
                                            ? "waiting"
                                            : tab.status === "failed"
                                              ? "failed"
                                              : tab.unread
                                                ? "unread"
                                                : "open"
                                      }`}
                                      title={`Open in tab (${tab.status})`}
                                    />
                                  ) : (
                                    isActiveElsewhere && (
                                      <span
                                        className="live-dot"
                                        title="Active in another bob process (opens in Live Inspect)"
                                      />
                                    )
                                  )}
                                  <span className="session-time mono">
                                    {formatRelativeTime(s.updated_at)}
                                  </span>
                                </span>
                              </div>
                              {subLabel && (
                                <div className="session-sub-row">
                                  <span
                                    className="session-sub-badge"
                                    title={meta?.workspace_label || subLabel}
                                  >
                                    {meta?.is_worktree && <GitBranch size={9} />}
                                    {subLabel}
                                  </span>
                                </div>
                              )}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })}

              {!loadingSessions && groupedSessions.length === 0 && (
                <div className="rail-empty-note">No matching sessions</div>
              )}

              {nextBefore !== null && !loadingSessions && (
                <button
                  type="button"
                  className="rail-load-more"
                  onClick={() => refreshSessionsList({ appendBefore: nextBefore })}
                >
                  Load more sessions
                </button>
              )}

              {nextBefore !== null && loadingSessions && (
                <div className="infinite-loader">
                  <Loader2 size={12} className="spin" />
                  <span>Loading…</span>
                </div>
              )}
          </>
        </div>

        <div
          className={`rail-resize-handle ${resizingSidebar ? "dragging" : ""}`}
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize sessions sidebar"
          title="Drag to resize · double-click to reset"
          onMouseDown={startSidebarResize}
          onDoubleClick={resetSidebarWidth}
        />
        </aside>
      )}

      {/* Main Content */}
      <main className="main-column">
        {nav === "stats" ? (
          <>
            <header className="topbar">
              <div className="topbar-left">
                <BarChart3 size={15} color="var(--text-2)" />
                <span className="topbar-title">Usage & Telemetry</span>
              </div>
              <div className="topbar-right">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setNav("sessions")}
                >
                  Back to Session
                </button>
              </div>
            </header>
            <StatsView />
          </>
        ) : nav === "memories" ? (
          <>
            <header className="topbar">
              <div className="topbar-left">
                <Brain size={15} color="var(--text-2)" />
                <span className="topbar-title">Memories</span>
              </div>
              <div className="topbar-right">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setNav("sessions")}
                >
                  Back to Session
                </button>
              </div>
            </header>
            <MemoryView
              workspace={opened?.session.workspace ?? bootstrap?.default_workspace ?? null}
            />
          </>
        ) : nav === "diagnostics" ? (
          <>
            <header className="topbar">
              <div className="topbar-left">
                <Activity size={15} color="var(--accent)" />
                <span className="topbar-title">Session Diagnostics</span>
              </div>
              <div className="topbar-right">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setNav("sessions")}
                >
                  Back to Session
                </button>
              </div>
            </header>
            <SessionDiagnosticsView
              sessionId={opened?.session.id ?? null}
              sessionTitle={opened?.session.title ?? null}
              initialThreadId={selectedThreadId}
            />
          </>
        ) : (
          <>
            {opened && (
              <header className="topbar" data-tauri-drag-region>
              <div className="topbar-left">
                <span className="topbar-title" title={opened.session.title}>
                  {opened.session.title || "Untitled session"}
                </span>
                <button
                  type="button"
                  className="badge badge-neutral badge-btn"
                  onClick={() => {
                    void refreshGitStatus();
                    openWorkbenchKind("files");
                  }}
                  title={`${opened.session.workspace} — click to browse workspace files`}
                >
                  <Folder size={11} />
                  {workspaceName(opened.session.workspace)}
                </button>
                {gitStatus?.is_repo && (
                  <button
                    type="button"
                    className={`git-chip ${gitStatus.dirty > 0 ? "dirty" : ""}`}
                    onClick={() => {
                      void refreshGitStatus();
                      openWorkbenchKind("diffs");
                    }}
                    title={`Git branch ${gitStatus.branch}${
                      gitStatus.dirty > 0 ? ` · ${gitStatus.dirty} uncommitted changes` : " · clean"
                    } — click to inspect changes`}
                  >
                    <GitBranch size={11} />
                    <span className="mono">{gitStatus.branch || "HEAD"}</span>
                    {gitStatus.ahead > 0 && (
                      <span className="git-chip-sync mono">↑{gitStatus.ahead}</span>
                    )}
                    {gitStatus.behind > 0 && (
                      <span className="git-chip-sync mono">↓{gitStatus.behind}</span>
                    )}
                    {gitStatus.dirty > 0 && (
                      <span className="git-chip-dirty mono">{gitStatus.dirty}</span>
                    )}
                  </button>
                )}
                {opened.mode === "live" ? (
                  <span className="badge badge-live">
                    <Zap size={10} />
                    Live
                  </span>
                ) : opened.mode === "connecting" ? (
                  <span className="badge badge-neutral">
                    <Loader2 size={10} className="spin" />
                    Connecting
                  </span>
                ) : (
                  <span className="badge badge-readonly">
                    <Eye size={10} />
                    Read-only
                  </span>
                )}
              </div>

              <div className="topbar-right">
                {budget && budget.context_window > 0 && (
                  <div
                    className="budget-pill"
                    title={`Context: ${usedTokens.toLocaleString()} / ${budget.context_window.toLocaleString()} tokens (${budgetPct}%)`}
                  >
                    <Layers size={11} color="var(--text-3)" />
                    <span>
                      {formatTokens(usedTokens)} / {formatTokens(budget.context_window)}
                    </span>
                    <div className="budget-bar">
                      <div
                        className={`budget-bar-fill ${
                          budgetPct >= 85 ? "danger" : budgetPct >= 65 ? "warn" : ""
                        }`}
                        style={{ width: `${budgetPct}%` }}
                      />
                    </div>
                  </div>
                )}

                {opened?.mode === "live" && (
                  <button
                    type="button"
                    className="btn-ghost"
                    title="Compact context"
                    onClick={() => {
                      api
                        .compactThread(selectedThreadId, opened.session.id)
                        .then(() => refreshActiveThread())
                        .catch((e) => setBannerError(String(e)));
                    }}
                  >
                    <Minimize2 size={13} />
                    Compact
                  </button>
                )}

                <button
                  type="button"
                  className={`btn-ghost ${findOpen ? "active" : ""}`}
                  style={{ width: 26, height: 26, padding: 0 }}
                  title="Find in conversation (⌘F / Ctrl+F)"
                  onClick={() => {
                    setFindOpen((open) => {
                      if (!open) {
                        setFindFocusToken((t) => t + 1);
                        return true;
                      }
                      return false;
                    });
                  }}
                >
                  <Search size={13} />
                </button>
              </div>
            </header>
            )}

            {opened?.warning && (
              <div className="banner-strip">
                <span>{opened.warning}</span>
                <button
                  type="button"
                  className="btn-secondary"
                  style={{ height: 25, fontSize: 11.5 }}
                  onClick={() => setNewSessionOpen(true)}
                >
                  New interactive session
                </button>
              </div>
            )}

            {bannerError && (
              <div className="banner-strip error">
                <span>{bannerError}</span>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 24, fontSize: 11.5, color: "var(--red-text)" }}
                  onClick={() => setBannerError(null)}
                >
                  Dismiss
                </button>
              </div>
            )}

            {opened && !isRootThread && activeThreadSummary && (
              <div className="thread-banner">
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <Bot size={14} />
                  <span>
                    Inspecting agent <strong>{activeThreadSummary.name || "Subagent"}</strong>{" "}
                    <span className="mono" style={{ color: "var(--text-3)", fontSize: 11.5 }}>
                      ({shortModelName(activeThreadSummary.model)})
                    </span>
                  </span>
                </div>
                <button
                  type="button"
                  className="btn-secondary"
                  style={{ height: 25, fontSize: 11.5 }}
                  onClick={() => handleSelectThread(opened.session.thread)}
                >
                  <ArrowLeft size={12} />
                  Back to Main
                </button>
              </div>
            )}

            {opened && view ? (
              <>
                <TranscriptView
                  sessionId={opened.session.id}
                  entries={combinedEntries}
                  isRootThread={isRootThread}
                  threadId={selectedThreadId}
                  threads={view.threads}
                  onSelectThread={handleSelectThread}
                  liveAttempt={liveAttempt}
                  isBusy={isThreadBusy}
                  isStopping={isThreadStopping}
                  hasMoreBefore={hasMoreBefore}
                  loadingMore={loadingMore}
                  onLoadMore={handleLoadMore}
                  hasMoreAfter={hasMoreAfter}
                  loadingNewer={loadingNewer}
                  onLoadNewer={handleLoadNewer}
                  onJumpToLatest={handleJumpToLatest}
                  highlightSequence={highlightSequence}
                  highlightToken={highlightToken}
                  highlightAlign={highlightAlign}
                  turns={threadTurns}
                  findOpen={findOpen}
                  findFocusToken={findFocusToken}
                  onCloseFind={handleCloseFind}
                  onJumpToSequence={handleJumpToActiveSequence}
                  onInspect={handleInspect}
                  onInspectImage={handleInspectImage}
                  hidePendingSubmissions
                />

                <div className="composer-deck">
                  <div className="composer-deck-inner">
                    {otherWaitingChildren.length > 0 && (
                      <div className="child-attention-bar" role="status">
                        <div className="child-attention-items">
                          {otherWaitingChildren.slice(0, 3).map((child) => {
                            const needsInput = child.needs_approval;
                            const interrupted =
                              child.state === "held" || child.state === "interrupted";
                            return (
                              <div key={child.id} className="child-attention-row">
                                <span className="agent-dot waiting" />
                                <span className="child-attention-label">
                                  <strong>{child.name || "Agent"}</strong>
                                  <span>
                                    {needsInput
                                      ? " needs input or approval"
                                      : " was interrupted"}
                                  </span>
                                </span>
                                <div className="child-attention-actions">
                                  <button
                                    type="button"
                                    className="btn-secondary child-att-btn"
                                    onClick={() => void handleSelectThread(child.id)}
                                  >
                                    {needsInput ? "Respond" : "Inspect"}
                                  </button>
                                  {opened.mode === "live" && interrupted && (
                                    <button
                                      type="button"
                                      className="btn-secondary child-att-btn"
                                      onClick={() => {
                                        api
                                          .resumeThread(child.id, opened.session.id)
                                          .then(() => refreshActiveThread())
                                          .catch((e) => setBannerError(String(e)));
                                      }}
                                    >
                                      <Play size={10} color="var(--green)" />
                                      Resume
                                    </button>
                                  )}
                                </div>
                              </div>
                            );
                          })}
                          {otherWaitingChildren.length > 3 && (
                            <div className="child-attention-more">
                              <span>
                                +{otherWaitingChildren.length - 3} more agents need attention
                              </span>
                              <div className="child-attention-actions">
                                <button
                                  type="button"
                                  className="btn-ghost child-att-btn"
                                  onClick={() => openWorkbenchKind("agents")}
                                >
                                  Open Agents
                                </button>
                                {opened.mode === "live" &&
                                  otherWaitingChildren.some(
                                    (t) => t.state === "held" || t.state === "interrupted"
                                  ) && (
                                    <button
                                      type="button"
                                      className="btn-secondary child-att-btn"
                                      onClick={() => void handleResumeAllInterrupted()}
                                    >
                                      Resume all
                                    </button>
                                  )}
                              </div>
                            </div>
                          )}
                        </div>
                      </div>
                    )}

                    <PromptDeck
                      sessionId={opened.session.id}
                      mode={opened.mode}
                      decisions={threadDecisions}
                      controls={metadata?.controls ?? null}
                      jobs={metadata?.jobs ?? []}
                      onRefresh={() => refreshActiveThread()}
                      onError={(msg) => setBannerError(msg)}
                      onInspectJob={handleOpenJobs}
                    />

                    <div className="composer-wrap">
                      {slashPopoverOpen && (
                        <SlashPopover
                          items={slashSuggestions}
                          activeIndex={Math.min(popoverIndex, slashSuggestions.length - 1)}
                          onHover={setPopoverIndex}
                          onPick={(item) => {
                            setTabCycle(null);
                            if (item.needsArg) {
                              const next = `${item.slash} `;
                              setDraft(next);
                              setCursorPos(next.length);
                              window.requestAnimationFrame(() => textareaRef.current?.focus());
                            } else {
                              void executeSlashCommand(item.slash);
                            }
                          }}
                        />
                      )}
                      {slashArgPopoverOpen && slashArgContext && (
                        <SlashArgPopover
                          title={slashArgContext.title}
                          subtitle={slashArgContext.subtitle}
                          options={slashArgContext.options}
                          emptyText={slashArgContext.emptyText}
                          activeIndex={Math.min(
                            popoverIndex,
                            Math.max(0, slashArgContext.options.length - 1)
                          )}
                          onHover={setPopoverIndex}
                          onPick={(opt) => {
                            void opt.run();
                          }}
                        />
                      )}
                      {filePopoverOpen && mentionMatch && (
                        <FilePopover
                          query={mentionMatch.query}
                          files={fileResults}
                          specialItems={terminalMentionItems}
                          loading={fileLoading}
                          activeIndex={Math.min(
                            popoverIndex,
                            Math.max(0, terminalMentionItems.length + fileResults.length - 1)
                          )}
                          onHover={setPopoverIndex}
                          onPick={insertMentionAtCaret}
                          onPickSpecial={pickSpecialMention}
                        />
                      )}

                      <div
                        className={`composer-shell ${
                          (metadata?.controls?.todos && metadata.controls.todos.length > 0
                            ? metadata.controls.todos
                            : fallbackTodos
                          ).length > 0
                            ? "has-todos has-shelf"
                            : queuedMessages.length > 0
                              ? "has-shelf"
                              : ""
                        } ${dragActive ? "drag-active" : ""}`}
                        onDragOver={(e) => {
                          if (opened.mode !== "live") return;
                          if (e.dataTransfer.types.includes("Files")) {
                            e.preventDefault();
                            setDragActive(true);
                          }
                        }}
                        onDragLeave={(e) => {
                          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
                            setDragActive(false);
                          }
                        }}
                        onDrop={(e) => {
                          setDragActive(false);
                          if (opened.mode !== "live") return;
                          const files = Array.from(e.dataTransfer.files).filter((f) =>
                            f.type.startsWith("image/")
                          );
                          if (files.length > 0) {
                            e.preventDefault();
                            void handleAddImageFiles(files);
                          }
                        }}
                      >
                        <TodoShelf
                          key={opened.session.id}
                          todos={
                            metadata?.controls?.todos && metadata.controls.todos.length > 0
                              ? metadata.controls.todos
                              : fallbackTodos
                          }
                          embedded
                        />
                        {queuedMessages.length > 0 && (
                          <div
                            className={`queue-shelf ${
                              (metadata?.controls?.todos && metadata.controls.todos.length > 0
                                ? metadata.controls.todos
                                : fallbackTodos
                              ).length > 0
                                ? "stacked"
                                : "top"
                            }`}
                          >
                            <div className="queue-shelf-head">
                              <span>
                                Queued ({queuedMessages.length})
                              </span>
                            </div>
                            <div className="queue-shelf-list">
                              {queuedMessages.map((item) => {
                                const isSteering = Boolean(steeringIds[item.id]);
                                const isRecalling = Boolean(recallingIds[item.id]);
                                const oneLine = item.text.replace(/\s+/g, " ").trim();
                                return (
                                  <div key={item.id} className="queue-shelf-row">
                                    <span
                                      className="queue-shelf-text"
                                      title={item.text || "Queued image attachment"}
                                    >
                                      {item.attachments > 0 && (
                                        <span className="queue-shelf-att">
                                          [{item.attachments} img]
                                        </span>
                                      )}
                                      {oneLine || "Image attachment"}
                                    </span>
                                    {opened.mode === "live" && (
                                      <div className="queue-shelf-actions">
                                        <button
                                          type="button"
                                          className="queue-steer-btn"
                                          disabled={isSteering || isRecalling}
                                          title="Interrupt current step and steer model with this message immediately"
                                          onClick={() => void handleSteerQueued(item.id)}
                                        >
                                          {isSteering ? (
                                            <>
                                              <Loader2 size={10} className="spin" />
                                              Steering…
                                            </>
                                          ) : (
                                            <>
                                              <CornerDownLeft size={10} />
                                              Steer
                                            </>
                                          )}
                                        </button>
                                        <button
                                          type="button"
                                          className="queue-icon-btn"
                                          disabled={isSteering || isRecalling}
                                          title="Recall into composer to edit"
                                          onClick={() => void handleRecallQueued(item.id, item.text)}
                                        >
                                          <Pencil size={11} />
                                        </button>
                                        <button
                                          type="button"
                                          className="queue-icon-btn"
                                          disabled={isSteering || isRecalling}
                                          title="Remove queued message"
                                          onClick={() => void handleRecallQueued(item.id)}
                                        >
                                          <X size={12} />
                                        </button>
                                      </div>
                                    )}
                                  </div>
                                );
                              })}
                            </div>
                          </div>
                        )}
                        <div className="composer-box">
                        <input
                          ref={fileInputRef}
                          type="file"
                          accept="image/png,image/jpeg,image/webp,image/gif"
                          multiple
                          style={{ display: "none" }}
                          onChange={(e) => {
                            if (e.target.files && e.target.files.length > 0) {
                              void handleAddImageFiles(e.target.files);
                              e.target.value = "";
                            }
                          }}
                        />

                        {(pendingFiles.length > 0 ||
                          pendingImages.length > 0 ||
                          pendingTerminals.length > 0) && (
                          <div className="pending-images-strip">
                            {pendingFiles.map((filePath) => {
                              const isDir = filePath.endsWith("/");
                              const label = mentionFileName(filePath);
                              return (
                                <div key={filePath} className="pending-file-chip">
                                  <button
                                    type="button"
                                    className="pending-file-btn"
                                    title={
                                      isDir
                                        ? filePath
                                        : `${filePath} — click to open in Files`
                                    }
                                    onClick={() => {
                                      if (!isDir) openWorkbenchKind("files", filePath);
                                    }}
                                  >
                                    {isDir ? <Folder size={11} /> : <FileText size={11} />}
                                    <span className="pending-file-name mono">{label}</span>
                                  </button>
                                  <button
                                    type="button"
                                    className="pending-image-remove"
                                    title={`Remove ${label}`}
                                    onClick={() =>
                                      setPendingFiles((prev) =>
                                        prev.filter((item) => item !== filePath)
                                      )
                                    }
                                  >
                                    <X size={11} />
                                  </button>
                                </div>
                              );
                            })}
                            {pendingTerminals.map((term) => (
                              <div key={term.id} className="pending-terminal-chip">
                                <button
                                  type="button"
                                  className="pending-image-preview-btn"
                                  title={`${term.title} (${term.isSelection ? "selection" : "recent output"}, ${term.lineCount} lines) — click to preview`}
                                  onClick={() =>
                                    setInspector({
                                      title: `Terminal · ${term.title} (${term.isSelection ? "selection" : `${term.lineCount} lines`})`,
                                      text: term.text,
                                    })
                                  }
                                >
                                  <Terminal size={12} color="var(--accent)" />
                                  <span className="pending-image-name mono">
                                    {term.title}
                                    {term.isSelection ? " sel" : ""} · {term.lineCount}L
                                  </span>
                                </button>
                                <button
                                  type="button"
                                  className="pending-image-remove"
                                  title="Remove terminal output"
                                  onClick={() =>
                                    setPendingTerminals((prev) =>
                                      prev.filter((item) => item.id !== term.id)
                                    )
                                  }
                                >
                                  <X size={11} />
                                </button>
                              </div>
                            ))}
                            {pendingImages.map((img) => (
                              <div key={img.id} className="pending-image-chip">
                                <button
                                  type="button"
                                  className="pending-image-preview-btn"
                                  title={`${img.filename} (${formatBytes(img.bytes)}) — click to preview`}
                                  onClick={() =>
                                    setInspector({
                                      title: img.filename,
                                      imageUrl: img.dataUrl,
                                      imageMeta: `${img.mediaType.replace(/^image\//, "").toUpperCase()} · ${formatBytes(img.bytes)}`,
                                    })
                                  }
                                >
                                  <img
                                    src={img.dataUrl}
                                    alt={img.filename}
                                    className="pending-image-thumb"
                                  />
                                  <span className="pending-image-name">{img.filename}</span>
                                </button>
                                <button
                                  type="button"
                                  className="pending-image-remove"
                                  title="Remove image"
                                  onClick={() =>
                                    setPendingImages((prev) =>
                                      prev.filter((item) => item.id !== img.id)
                                    )
                                  }
                                >
                                  <X size={11} />
                                </button>
                              </div>
                            ))}
                          </div>
                        )}

                        {voiceState !== "idle" && (
                          <div className="voice-live-pill">
                            {voiceState === "listening" ? (
                              <>
                                <span className="voice-rec-dot" />
                                <span className="voice-live-label">Listening</span>
                                <div className="voice-bars" aria-hidden="true">
                                  {[0.35, 0.7, 1.0, 0.75, 0.45].map((weight, i) => {
                                    const h = Math.max(
                                      3,
                                      Math.min(14, Math.round(3 + voiceLevel * 12 * weight))
                                    );
                                    return (
                                      <span
                                        key={i}
                                        className="voice-bar"
                                        style={{ height: `${h}px` }}
                                      />
                                    );
                                  })}
                                </div>
                                <button
                                  type="button"
                                  className="btn-primary"
                                  style={{ height: 22, padding: "0 8px", fontSize: 11 }}
                                  onClick={() => void handleToggleVoice()}
                                  title="Finish and transcribe (Ctrl+R)"
                                >
                                  Done
                                </button>
                                <button
                                  type="button"
                                  className="btn-ghost"
                                  style={{ height: 22, width: 22, padding: 0 }}
                                  onClick={() => void handleCancelVoice()}
                                  title="Cancel recording (Esc)"
                                >
                                  <X size={12} />
                                </button>
                              </>
                            ) : (
                              <>
                                <Loader2 size={12} className="spin" color="var(--accent)" />
                                <span className="voice-live-label">
                                  {voiceState === "loading"
                                    ? "Loading Whisper model…"
                                    : "Transcribing…"}
                                </span>
                                {voiceState === "loading" && (
                                  <button
                                    type="button"
                                    className="btn-ghost"
                                    style={{ height: 22, width: 22, padding: 0 }}
                                    onClick={() => void handleCancelVoice()}
                                    title="Cancel (Esc)"
                                  >
                                    <X size={12} />
                                  </button>
                                )}
                              </>
                            )}
                          </div>
                        )}

                        <textarea
                          ref={textareaRef}
                          className="composer-textarea"
                          rows={1}
                          disabled={opened.mode !== "live"}
                          placeholder={
                            opened.mode === "read_only"
                              ? "Read-only Live Inspect — watching updates from the active CLI session…"
                              : opened.mode === "connecting"
                                ? "Attaching live session…"
                                : isThreadBusy
                                  ? "Queue follow-up… (Enter to queue · ⌘↵ / ⌥↵ to steer now · Esc to stop)"
                                  : isRootThread
                                    ? "Ask bob anything… (/ commands, @ files, paste images, Ctrl+R voice)"
                                    : `Message ${activeThreadSummary?.name || "agent"}…`
                          }
                          value={draft}
                          onPaste={(e) => {
                            if (opened.mode !== "live") return;
                            const items = Array.from(e.clipboardData?.items ?? []);
                            const directImageFiles = items
                              .filter(
                                (item) =>
                                  item.kind === "file" &&
                                  ALLOWED_IMAGE_TYPES.has(item.type.toLowerCase())
                              )
                              .map((item) => item.getAsFile())
                              .filter((f): f is File => f !== null);
                            if (directImageFiles.length > 0) {
                              e.preventDefault();
                              void handleAddImageFiles(directImageFiles);
                              return;
                            }
                            const fallbackWebImages = Array.from(
                              e.clipboardData?.files ?? []
                            ).filter((f) => ALLOWED_IMAGE_TYPES.has(f.type.toLowerCase()));
                            if (fallbackWebImages.length > 0) {
                              e.preventDefault();
                              void handleAddImageFiles(fallbackWebImages);
                              return;
                            }
                            // Detect non-web image formats (e.g. macOS TIFF/Preview/Finder copy),
                            // empty-file clipboardData, or pasted local image file paths -> read
                            // natively via OS pasteboard with safe text fallback.
                            const types = Array.from(e.clipboardData?.types ?? []);
                            const plainText = e.clipboardData?.getData("text/plain") ?? "";
                            const trimmedText = plainText.trim();
                            const hasNativeImageSignal =
                              types.some(
                                (t) => t === "Files" || t.toLowerCase().startsWith("image/")
                              ) ||
                              items.some((i) => i.kind === "file") ||
                              trimmedText.length === 0 ||
                              (!trimmedText.includes("\n") &&
                                trimmedText.length <= 4096 &&
                                IMAGE_PATH_EXT_RE.test(trimmedText));
                            if (hasNativeImageSignal) {
                              e.preventDefault();
                              void handleNativeClipboardPaste({
                                insertTextFallback: true,
                                fallbackText: plainText,
                              });
                            }
                          }}
                          onChange={(e) => {
                            setTabCycle(null);
                            setDraft(e.target.value);
                            setCursorPos(e.target.selectionStart ?? e.target.value.length);
                          }}
                          onSelect={(e) => {
                            setCursorPos(e.currentTarget.selectionStart ?? 0);
                          }}
                          onKeyDown={(e) => {
                            if (slashPopoverOpen) {
                              if (e.key === "ArrowDown") {
                                e.preventDefault();
                                setPopoverIndex((i) => (i + 1) % slashSuggestions.length);
                                return;
                              }
                              if (e.key === "ArrowUp") {
                                e.preventDefault();
                                setPopoverIndex(
                                  (i) => (i - 1 + slashSuggestions.length) % slashSuggestions.length
                                );
                                return;
                              }
                              if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
                                const picked =
                                  slashSuggestions[
                                    Math.min(popoverIndex, slashSuggestions.length - 1)
                                  ];
                                if (picked && !picked.disabled) {
                                  e.preventDefault();
                                  setTabCycle(null);
                                  if (e.key === "Tab") {
                                    const next = picked.hasArgs ? `${picked.slash} ` : picked.slash;
                                    setDraft(next);
                                    setCursorPos(next.length);
                                  } else if (picked.needsArg) {
                                    const next = `${picked.slash} `;
                                    setDraft(next);
                                    setCursorPos(next.length);
                                  } else {
                                    void executeSlashCommand(picked.slash);
                                  }
                                  return;
                                }
                              }
                            } else if (slashArgPopoverOpen && slashArgContext) {
                              const opts = slashArgContext.options;
                              if (opts.length > 0) {
                                if (e.key === "ArrowDown") {
                                  e.preventDefault();
                                  setPopoverIndex((i) => (i + 1) % opts.length);
                                  return;
                                }
                                if (e.key === "ArrowUp") {
                                  e.preventDefault();
                                  setPopoverIndex((i) => (i - 1 + opts.length) % opts.length);
                                  return;
                                }
                                if (e.key === "Tab") {
                                  e.preventDefault();
                                  const curIdx = Math.min(popoverIndex, opts.length - 1);
                                  const curOpt = opts[curIdx];
                                  const rawArg =
                                    slashInput?.stage === "arg" ? slashInput.rawArg : "";
                                  const alreadyFilled =
                                    rawArg.trim().toLowerCase() === curOpt.value.toLowerCase();
                                  const nextIdx = alreadyFilled
                                    ? (curIdx + (e.shiftKey ? -1 : 1) + opts.length) % opts.length
                                    : curIdx;
                                  const chosen = opts[nextIdx];
                                  const baseQuery =
                                    tabCycle && tabCycle.cmd === slashArgContext.cmd
                                      ? tabCycle.baseQuery
                                      : rawArg;
                                  const nextDraft = `${slashArgContext.cmd} ${chosen.value}`;
                                  setTabCycle({
                                    cmd: slashArgContext.cmd,
                                    baseQuery,
                                    lastFilled: chosen.value,
                                  });
                                  setPopoverIndex(nextIdx);
                                  setDraft(nextDraft);
                                  setCursorPos(nextDraft.length);
                                  return;
                                }
                                if (e.key === "Enter" && !e.shiftKey) {
                                  const picked = opts[Math.min(popoverIndex, opts.length - 1)];
                                  if (picked) {
                                    e.preventDefault();
                                    void picked.run();
                                    return;
                                  }
                                }
                              }
                            } else if (
                              filePopoverOpen &&
                              terminalMentionItems.length + fileResults.length > 0
                            ) {
                              const totalCount =
                                terminalMentionItems.length + fileResults.length;
                              if (e.key === "ArrowDown") {
                                e.preventDefault();
                                setPopoverIndex((i) => (i + 1) % totalCount);
                                return;
                              }
                              if (e.key === "ArrowUp") {
                                e.preventDefault();
                                setPopoverIndex((i) => (i - 1 + totalCount) % totalCount);
                                return;
                              }
                              if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
                                const clampedIdx = Math.min(popoverIndex, totalCount - 1);
                                if (clampedIdx < terminalMentionItems.length) {
                                  const special = terminalMentionItems[clampedIdx];
                                  if (special) {
                                    e.preventDefault();
                                    pickSpecialMention(special);
                                    return;
                                  }
                                } else {
                                  const picked =
                                    fileResults[clampedIdx - terminalMentionItems.length];
                                  if (picked) {
                                    e.preventDefault();
                                    insertMentionAtCaret(picked);
                                    return;
                                  }
                                }
                              }
                            }
                            if (e.key === "Enter" && !e.shiftKey) {
                              e.preventDefault();
                              void handleSubmit(
                                isThreadBusy && (e.metaKey || e.ctrlKey || e.altKey)
                              );
                            }
                          }}
                        />

                      <div className="composer-footer">
                        <div className="composer-controls">
                          <div className="policy-dropdown" ref={policyMenuRef}>
                            <button
                              type="button"
                              disabled={opened.mode !== "live"}
                              className={`composer-chip ${
                                currentMode === "plan"
                                  ? "plan"
                                  : currentYolo
                                    ? "yolo"
                                    : currentMode === "auto_accept"
                                      ? "auto"
                                      : ""
                              }`}
                              onClick={() => setPolicyMenuOpen((v) => !v)}
                              title={
                                currentMode === "plan"
                                  ? currentYolo
                                    ? "Plan mode (read-only) · YOLO armed"
                                    : "Plan mode — read-only planning"
                                  : currentYolo
                                    ? "YOLO mode — auto-approves all tool calls"
                                    : currentMode === "auto_accept"
                                      ? "Auto-Accept — auto-approves file edits"
                                      : "Ask — confirms edits and commands"
                              }
                            >
                              {currentMode === "plan" ? (
                                <Compass size={11} />
                              ) : currentYolo ? (
                                <Zap size={11} />
                              ) : currentMode === "auto_accept" ? (
                                <CheckCheck size={11} />
                              ) : (
                                <Shield size={11} />
                              )}
                              <span>
                                {currentMode === "plan"
                                  ? currentYolo
                                    ? "Plan · YOLO"
                                    : "Plan"
                                  : currentYolo
                                    ? "YOLO"
                                    : currentMode === "auto_accept"
                                      ? "Auto"
                                      : "Ask"}
                              </span>
                              <ChevronDown
                                size={10}
                                className={`chip-caret ${policyMenuOpen ? "open" : ""}`}
                              />
                            </button>

                            {policyMenuOpen && (
                              <div className="policy-menu" role="menu">
                                {(
                                  [
                                    {
                                      id: "normal" as const,
                                      label: "Ask",
                                      desc: "Confirm edits & commands",
                                      icon: <Shield size={12} />,
                                      active: !currentYolo && currentMode === "normal",
                                    },
                                    {
                                      id: "auto_accept" as const,
                                      label: "Auto-Accept",
                                      desc: "Auto-approve file edits",
                                      icon: <CheckCheck size={12} />,
                                      active: !currentYolo && currentMode === "auto_accept",
                                    },
                                    {
                                      id: "plan" as const,
                                      label: "Plan",
                                      desc: "Read-only planning mode",
                                      icon: <Compass size={12} />,
                                      active: currentMode === "plan",
                                    },
                                    {
                                      id: "yolo" as const,
                                      label: "YOLO",
                                      desc: "Bypass all approval prompts",
                                      icon: <Zap size={12} />,
                                      active: currentYolo && currentMode !== "plan",
                                      tone: "yolo",
                                    },
                                  ]
                                ).map((opt) => (
                                  <button
                                    key={opt.id}
                                    type="button"
                                    role="menuitemradio"
                                    aria-checked={opt.active}
                                    className={`policy-menu-item ${opt.active ? "active" : ""} ${
                                      opt.tone ?? ""
                                    }`}
                                    onClick={() => void handleSelectPolicyOption(opt.id)}
                                  >
                                    <span className="policy-menu-icon">{opt.icon}</span>
                                    <span className="policy-menu-copy">
                                      <span className="policy-menu-label">{opt.label}</span>
                                      <span className="policy-menu-desc">{opt.desc}</span>
                                    </span>
                                    {opt.active && <Check size={12} className="policy-menu-check" />}
                                  </button>
                                ))}
                              </div>
                            )}
                          </div>

                          {currentProfile && (
                            <>
                              <SelectMenu
                                variant="pill"
                                placement="top"
                                disabled={opened.mode !== "live"}
                                ariaLabel="Model"
                                title={`Model: ${currentProfile.model}`}
                                value={currentProfile.model}
                                triggerLabel={compactModelLabel(
                                  currentProfile.model,
                                  hasMultipleModelProviders
                                )}
                                valueClassName="model"
                                menuWidth={272}
                                maxHeight={300}
                                searchable={modelOptions.length > 8}
                                searchPlaceholder="Filter models…"
                                options={modelOptions.map((m) => {
                                  const prov = modelProvider(m);
                                  return {
                                    value: m,
                                    label: shortModelName(m),
                                    badge: hasMultipleModelProviders && prov ? prov : undefined,
                                    mono: true,
                                    keywords: m,
                                  };
                                })}
                                onChange={(nextModel) =>
                                  handleModelChange(nextModel, currentProfile.reasoning)
                                }
                              />

                              <SelectMenu<ReasoningEffort>
                                variant="pill"
                                placement="top"
                                disabled={opened.mode !== "live"}
                                ariaLabel="Thinking effort"
                                title={`Thinking effort: ${currentProfile.reasoning}`}
                                value={currentProfile.reasoning}
                                triggerLabel={REASONING_SHORT[currentProfile.reasoning]}
                                menuWidth={220}
                                leadingIcon={
                                  <svg
                                    width="10"
                                    height="10"
                                    viewBox="0 0 10 10"
                                    fill="currentColor"
                                    className="chip-leading-icon"
                                    aria-hidden="true"
                                  >
                                    <path d="M5 0.5 6.2 3.8 9.5 5 6.2 6.2 5 9.5 3.8 6.2 0.5 5 3.8 3.8Z" />
                                  </svg>
                                }
                                options={REASONING_LEVELS.map((lvl) => ({
                                  value: lvl,
                                  label:
                                    lvl === "medium" ? "Medium" : REASONING_SHORT[lvl],
                                  description: REASONING_DESC[lvl],
                                }))}
                                onChange={(nextReasoning) =>
                                  handleModelChange(currentProfile.model, nextReasoning)
                                }
                              />
                            </>
                          )}
                        </div>

                        <div className="composer-actions">
                          {opened.mode === "live" && (
                            <>
                              <button
                                type="button"
                                className="btn-ghost composer-icon-btn"
                                title="Add file context (@)"
                                onClick={handleInsertAtContext}
                              >
                                <AtSign size={13} />
                              </button>

                              <button
                                type="button"
                                className="btn-ghost composer-icon-btn"
                                title="Attach image (PNG, JPEG, WebP, GIF — or Cmd/Ctrl+V / drop)"
                                onClick={() => fileInputRef.current?.click()}
                              >
                                <ImagePlus size={13} />
                              </button>

                              {voiceStatus?.supported !== false && (
                                <button
                                  type="button"
                                  className={`btn-ghost composer-icon-btn ${
                                    voiceState === "listening" ? "voice-mic-active" : ""
                                  }`}
                                  disabled={voiceState === "transcribing"}
                                  onClick={() => void handleToggleVoice()}
                                  title={
                                    voiceState === "listening"
                                      ? "Stop and transcribe (Ctrl+R)"
                                      : voiceStatus?.active_model
                                        ? `Dictate with Whisper ${voiceStatus.active_model} (Ctrl+R)`
                                        : "Voice dictation (Ctrl+R)"
                                  }
                                >
                                  {voiceState === "listening" ? (
                                    <MicOff size={13} />
                                  ) : voiceState === "loading" || voiceState === "transcribing" ? (
                                    <Loader2 size={13} className="spin" />
                                  ) : (
                                    <Mic size={13} />
                                  )}
                                </button>
                              )}
                            </>
                          )}

                          {opened.mode === "live" && isThreadHeldOrInterrupted && (
                            <button
                              type="button"
                              className="btn-secondary composer-act-btn"
                              onClick={() => {
                                api
                                  .resumeThread(selectedThreadId, opened.session.id)
                                  .then(() => refreshActiveThread())
                                  .catch((e) => setBannerError(String(e)));
                              }}
                            >
                              <Play size={11} color="var(--green)" />
                              Resume
                            </button>
                          )}

                          {opened.mode === "live" && isThreadBusy && (
                            <button
                              type="button"
                              className="btn-danger composer-act-btn"
                              disabled={isThreadStopping}
                              onClick={() => {
                                api
                                  .stopThread(selectedThreadId, opened.session.id)
                                  .then(() => refreshActiveThread())
                                  .catch((e) => setBannerError(String(e)));
                              }}
                            >
                              {isThreadStopping ? (
                                <Loader2 size={11} className="spin" />
                              ) : (
                                <Square size={11} />
                              )}
                              {isThreadStopping ? "Stopping…" : "Stop"}
                            </button>
                          )}

                          <button
                            type="button"
                            className="btn-primary composer-send-btn"
                            disabled={
                              opened.mode !== "live" ||
                              (!draft.trim() &&
                                pendingFiles.length === 0 &&
                                pendingImages.length === 0 &&
                                pendingTerminals.length === 0) ||
                              sending
                            }
                            title={
                              isThreadBusy
                                ? "Queue for after this turn (Enter) · Cmd/Alt+Enter to steer immediately"
                                : "Send message (Enter)"
                            }
                            onClick={() => handleSubmit(false)}
                          >
                            {isThreadBusy ? (
                              <>
                                <CornerDownLeft size={12} />
                                Queue
                              </>
                            ) : (
                              <>
                                <Send size={12} />
                                Send
                              </>
                            )}
                          </button>
                        </div>
                      </div>
                      </div>
                      </div>
                    </div>
                  </div>
                </div>
              </>
            ) : (
              <div className="empty-state">
                <div className="empty-icon">
                  <Terminal size={20} />
                </div>
                <div style={{ fontSize: 15, fontWeight: 600, color: "var(--text)" }}>
                  Welcome to bob
                </div>
                <div style={{ maxWidth: 400, fontSize: 13 }}>
                  Select any session on the left or start a new one.
                </div>
                <button
                  type="button"
                  className="btn-primary"
                  onClick={() => setNewSessionOpen(true)}
                >
                  <Plus size={14} />
                  New Session
                </button>
              </div>
            )}
          </>
        )}
      </main>

      {/* Right Multi-Purpose Tabbed Workbench */}
      {opened && (
        <RightWorkbench
          visible={nav === "sessions" && agentsOpen}
          workspace={opened.session.workspace}
          theme={theme}
          tabs={workbenchTabs}
          activeTabId={activeWorkbenchTabId}
          onSelectTab={setActiveWorkbenchTabId}
          onOpenKind={openWorkbenchKind}
          onCloseTab={closeWorkbenchTab}
          onRenameTab={renameWorkbenchTab}
          onCollapse={() => setAgentsOpen(false)}
          threads={threads}
          threadDetails={metadata?.threads ?? []}
          rootThreadId={opened.session.thread}
          selectedThreadId={selectedThreadId}
          mode={opened.mode}
          onSelectThread={handleSelectThread}
          onStopThread={(tid) => {
            api
              .stopThread(tid, opened.session.id)
              .then(() => refreshActiveThread())
              .catch((e) => setBannerError(String(e)));
          }}
          onResumeThread={(tid) => {
            api
              .resumeThread(tid, opened.session.id)
              .then(() => refreshActiveThread())
              .catch((e) => setBannerError(String(e)));
          }}
          gitStatus={gitStatus}
          onRefreshGitStatus={() => refreshGitStatus(opened.session.workspace)}
          onInsertMention={isLive ? insertMentionAtCaret : undefined}
          onRegisterTerminalHandle={registerTerminalHandle}
          onAttachTerminal={isLive ? attachTerminalSnapshot : undefined}
        />
      )}

      {newSessionOpen && (
        <NewSessionModal
          defaultWorkspace={bootstrap?.default_workspace || ""}
          recentWorkspaces={bootstrap?.workspaces || []}
          onClose={() => setNewSessionOpen(false)}
          onCreate={handleCreateSession}
        />
      )}

      {inspector && (
        <InspectorModal
          title={inspector.title}
          text={inspector.text}
          markdown={inspector.markdown}
          imageUrl={inspector.imageUrl}
          imageMeta={inspector.imageMeta}
          onClose={() => setInspector(null)}
        />
      )}

      {settingsTab && (
        <SettingsModal
          initialTab={settingsTab}
          theme={theme}
          onSetTheme={setThemeExplicit}
          databasePath={bootstrap?.database}
          workspace={opened?.session.workspace ?? bootstrap?.default_workspace}
          sessionId={opened?.session.id ?? null}
          voiceStatus={voiceStatus}
          voiceInstallProgress={voiceInstallProgress}
          voiceListening={voiceState === "listening"}
          voiceSupported={voiceStatus?.supported !== false}
          onVoiceStatusChange={setVoiceStatus}
          remoteRunning={remoteRunning}
          onRemoteStatusChange={(s) => setRemoteRunning(s.running)}
          authStatus={authStatus}
          onAuthStatusChange={setAuthStatus}
          onClose={() => setSettingsTab(null)}
        />
      )}

      {paletteOpen && (
        <CommandPalette
          actions={paletteActions}
          sessions={sessions}
          currentSessionId={opened?.session.id ?? null}
          openTabStatuses={openTabStatuses}
          onSelectSession={(sid) => void openSession(sid)}
          onSelectMessageMatch={(sid, tid, seq) =>
            void handleJumpToSequenceInThread(sid, tid, seq)
          }
          onClose={() => setPaletteOpen(false)}
        />
      )}

      {jobsModalOpen && opened && (
        <JobsModal
          sessionId={opened.session.id}
          jobs={metadata?.jobs ?? []}
          mode={opened.mode}
          initialJobId={jobsModalInitialId}
          onRefresh={() => refreshActiveThread()}
          onError={(msg) => setBannerError(msg)}
          onClose={() => {
            setJobsModalOpen(false);
            setJobsModalInitialId(null);
          }}
        />
      )}
      </div>
    </div>
  );
};
