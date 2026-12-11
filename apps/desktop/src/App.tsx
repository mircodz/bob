import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowLeft,
  BarChart3,
  Bot,
  CornerDownLeft,
  Eye,
  FolderGit2,
  GitBranch,
  ImagePlus,
  Layers,
  Loader2,
  Mic,
  MicOff,
  Minimize2,
  Play,
  Plus,
  RefreshCw,
  Search,
  Send,
  Settings2,
  Square,
  Terminal,
  X,
  Zap,
} from "lucide-react";
import { api } from "./api/tauri";
import { ActivityBar } from "./components/ActivityBar";
import { AgentsSidebar } from "./components/AgentsSidebar";
import { CommandPalette, type PaletteAction } from "./components/CommandPalette";
import {
  FilePopover,
  SlashArgPopover,
  SlashPopover,
  type SlashArgOption,
  type SlashSuggestion,
} from "./components/ComposerPopover";
import { GitChangesDrawer } from "./components/GitChangesDrawer";
import { JobsModal } from "./components/JobsModal";
import { DiagnoseModal, InspectorModal, NewSessionModal } from "./components/Modals";
import { PromptDeck } from "./components/PromptDeck";
import { StatsView } from "./components/StatsView";
import { TabBar, type OpenTab } from "./components/TabBar";
import { TranscriptView } from "./components/TranscriptView";
import { VoiceModal } from "./components/VoiceModal";
import type {
  BootstrapDto,
  Diagnosis,
  Entry,
  GitStatusDto,
  ImageAttachmentInput,
  JobSummary,
  LiveSnapshotDto,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionMode,
  ReasoningEffort,
  SessionSummary,
  SessionTabStatus,
  View,
  VoiceInstallProgressDto,
  VoiceStatusDto,
} from "./types/bob";
import {
  extractTodosFromEntries,
  formatBytes,
  formatRelativeTime,
  formatTokens,
  shortModelName,
  workspaceName,
} from "./utils/format";

const REASONING_LEVELS: ReasoningEffort[] = ["off", "low", "medium", "high", "max"];
const PAGE_SIZE = 40;
const MAX_PENDING_IMAGES = 8;
const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
const ALLOWED_IMAGE_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
]);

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

function readFileAsImage(file: File): Promise<PendingImage> {
  return new Promise((resolve, reject) => {
    const mime = (file.type || "").toLowerCase();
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

interface TabState {
  opened: OpenedSessionDto;
  selectedThreadId: string;
  view: View;
  olderEntries: Entry[];
  hasMoreBefore: boolean;
  metadata: MetadataSnapshot | null;
  models: ModelInfo[];
  live: LiveSnapshotDto | null;
  draft: string;
  pendingImages: PendingImage[];
}

export const App: React.FC = () => {
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);
  const [sidebarOpen, setSidebarOpen] = useState<boolean>(readInitialSidebarOpen);
  const [nav, setNav] = useState<"sessions" | "stats">("sessions");
  const [bootstrap, setBootstrap] = useState<BootstrapDto | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [activeIds, setActiveIds] = useState<Set<string>>(new Set());
  const [nextBefore, setNextBefore] = useState<number | null>(null);
  const [search, setSearch] = useState("");
  const [scope, setScope] = useState<"all" | "local">("all");
  const [loadingSessions, setLoadingSessions] = useState(true);

  const [openTabs, setOpenTabs] = useState<OpenTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);

  const [opened, setOpened] = useState<OpenedSessionDto | null>(null);
  const [selectedThreadId, setSelectedThreadId] = useState<string>("");
  const [view, setView] = useState<View | null>(null);
  const [olderEntries, setOlderEntries] = useState<Entry[]>([]);
  const [hasMoreBefore, setHasMoreBefore] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [metadata, setMetadata] = useState<MetadataSnapshot | null>(null);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [live, setLive] = useState<LiveSnapshotDto | null>(null);

  const [draft, setDraft] = useState("");
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  const [dragActive, setDragActive] = useState(false);
  const [cursorPos, setCursorPos] = useState(0);
  const [sending, setSending] = useState(false);
  const [bannerError, setBannerError] = useState<string | null>(null);
  const [agentsOpen, setAgentsOpen] = useState(true);
  const [newSessionOpen, setNewSessionOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [gitDrawerOpen, setGitDrawerOpen] = useState(false);
  const [gitDrawerInitialPath, setGitDrawerInitialPath] = useState<string | null | undefined>(
    undefined
  );
  const [gitStatus, setGitStatus] = useState<GitStatusDto | null>(null);
  const [jobsModalOpen, setJobsModalOpen] = useState(false);
  const [jobsModalInitialId, setJobsModalInitialId] = useState<string | null>(null);
  const [diagnosis, setDiagnosis] = useState<Diagnosis | null>(null);
  const [inspector, setInspector] = useState<InspectorState | null>(null);

  // Local Whisper voice dictation
  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusDto | null>(null);
  const [voiceState, setVoiceState] = useState<"idle" | "loading" | "listening" | "transcribing">(
    "idle"
  );
  const [voiceLevel, setVoiceLevel] = useState(0);
  const [voiceModalOpen, setVoiceModalOpen] = useState(false);
  const [voiceInstallProgress, setVoiceInstallProgress] =
    useState<VoiceInstallProgressDto | null>(null);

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
  const fileSearchGenRef = useRef(0);
  const gitTimerRef = useRef<number | null>(null);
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
  const hasMoreBeforeRef = useRef(hasMoreBefore);
  hasMoreBeforeRef.current = hasMoreBefore;
  const metadataRef = useRef(metadata);
  metadataRef.current = metadata;
  const modelsRef = useRef(models);
  modelsRef.current = models;
  const liveRef = useRef(live);
  liveRef.current = live;
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const pendingImagesRef = useRef(pendingImages);
  pendingImagesRef.current = pendingImages;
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
      hasMoreBefore: hasMoreBeforeRef.current,
      metadata: metadataRef.current,
      models: modelsRef.current,
      live: liveRef.current,
      draft: draftRef.current,
      pendingImages: pendingImagesRef.current,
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
    setHasMoreBefore(state.hasMoreBefore);
    setMetadata(state.metadata);
    if (state.models.length > 0) setModels(state.models);
    setLive(state.live);
    setDraft(state.draft);
    setPendingImages(state.pendingImages);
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
      const nextState: TabState = {
        opened: res,
        selectedThreadId: existing?.selectedThreadId || res.session.thread,
        view: res.view,
        olderEntries: existing?.olderEntries ?? [],
        hasMoreBefore:
          existing && existing.olderEntries.length > 0
            ? existing.hasMoreBefore
            : res.view.entries.length >= PAGE_SIZE,
        metadata: res.metadata ?? existing?.metadata ?? null,
        models: res.models.length > 0 ? res.models : (existing?.models ?? modelsRef.current),
        live: existing?.live ?? null,
        draft: isFocused && activeTabIdRef.current === sid ? draftRef.current : (existing?.draft ?? ""),
        pendingImages:
          isFocused && activeTabIdRef.current === sid
            ? pendingImagesRef.current
            : (existing?.pendingImages ?? []),
      };
      tabStateRef.current.set(sid, nextState);
      upsertTabMeta(res.session, res.mode, isFocused);

      if (isFocused) {
        setActiveTabId(sid);
        setOpened(res);
        setSelectedThreadId(nextState.selectedThreadId);
        setView(nextState.view);
        setOlderEntries(nextState.olderEntries);
        setHasMoreBefore(nextState.hasMoreBefore);
        setMetadata(nextState.metadata);
        if (nextState.models.length > 0) setModels(nextState.models);
        setLive(nextState.live);
        setDraft(nextState.draft);
        setPendingImages(nextState.pendingImages);
        setBannerError(null);
        lastSeqRef.current = nextState.view.sequence;
        setNav("sessions");
      }
    },
    [upsertTabMeta]
  );

  const refreshSessionsList = useCallback(
    async (opts?: { search?: string; scope?: "all" | "local"; appendBefore?: number }) => {
      const q = opts?.search ?? search;
      const sc = opts?.scope ?? scope;
      const ws = sc === "local" ? bootstrap?.default_workspace : undefined;
      setLoadingSessions(true);
      try {
        const res = await api.listSessions({
          search: q,
          workspace: ws,
          before: opts?.appendBefore,
          limit: 50,
        });
        setActiveIds(new Set(res.active_session_ids));
        setNextBefore(res.page.next_before);
        if (opts?.appendBefore) {
          setSessions((prev) => [...prev, ...res.page.sessions]);
        } else {
          setSessions(res.page.sessions);
        }
      } catch (e) {
        setBannerError(String(e));
      } finally {
        setLoadingSessions(false);
      }
    },
    [bootstrap?.default_workspace, scope, search]
  );

  // Instant multi-tab switch/open:
  // 1) Saves current tab's draft/attachments/view without shutting down its runtime.
  // 2) If already open in a tab, restores cached state in 0ms and silently refreshes.
  // 3) Otherwise previews in ~2ms, adds a tab, and attaches its runtime concurrently.
  const openSession = useCallback(
    async (sessionId: string) => {
      if (activeTabIdRef.current && activeTabIdRef.current !== sessionId) {
        saveActiveTabState();
      }
      setBannerError(null);
      setNav("sessions");

      const cached = tabStateRef.current.get(sessionId);
      if (cached) {
        restoreTabState(cached);
        upsertTabMeta(cached.opened.session, cached.opened.mode, true);
      } else {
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
            hasMoreBefore: preview.view.entries.length >= PAGE_SIZE,
            metadata: null,
            models: modelsRef.current,
            live: null,
            draft: "",
            pendingImages: [],
          };
          tabStateRef.current.set(sessionId, previewState);
          upsertTabMeta(preview.session, previewDto.mode, activeTabIdRef.current === sessionId);
          if (activeTabIdRef.current === sessionId) {
            restoreTabState(previewState);
          }
        } catch (e) {
          if (activeTabIdRef.current === sessionId) setBannerError(String(e));
          return;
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
      setOpenTabs(remaining);
      tabStateRef.current.delete(sessionId);
      tabStatusRef.current.delete(sessionId);

      if (activeTabIdRef.current === sessionId) {
        const nextTab = remaining[Math.min(idx, remaining.length - 1)] ?? null;
        if (nextTab) {
          const nextState = tabStateRef.current.get(nextTab.sessionId);
          if (nextState) {
            restoreTabState(nextState);
          } else {
            void openSession(nextTab.sessionId);
          }
        } else {
          setActiveTabId(null);
          setOpened(null);
          setSelectedThreadId("");
          setView(null);
          setOlderEntries([]);
          setHasMoreBefore(false);
          setMetadata(null);
          setLive(null);
          setDraft("");
          setPendingImages([]);
          lastSeqRef.current = -1;
        }
      }

      try {
        await api.closeSession(sessionId);
      } catch (e) {
        setBannerError(String(e));
      }
    },
    [openSession, restoreTabState]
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
      setView(v);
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
          view: v,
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

  // Initial bootstrap
  useEffect(() => {
    let alive = true;
    api
      .getBootstrap()
      .then((boot) => {
        if (!alive) return;
        setBootstrap(boot);
        setSessions(boot.sessions.sessions);
        setActiveIds(new Set(boot.active_session_ids));
        setNextBefore(boot.sessions.next_before);
        setLoadingSessions(false);
        if (boot.sessions.sessions.length > 0) {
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

  // Debounced search/scope filter
  useEffect(() => {
    if (!bootstrap) return;
    const timer = window.setTimeout(() => {
      refreshSessionsList({ search, scope });
    }, 180);
    return () => window.clearTimeout(timer);
  }, [search, scope, bootstrap, refreshSessionsList]);

  // Live streaming, per-session status/notifications, read-only tick, and voice listeners
  useEffect(() => {
    let unlistenLive: (() => void) | null = null;
    let unlistenTick: (() => void) | null = null;
    let unlistenStatus: (() => void) | null = null;
    let unlistenVoice: (() => void) | null = null;
    let unlistenVoiceInstall: (() => void) | null = null;

    api
      .onLiveSnapshot((snap) => {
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
        unlistenLive = fn;
      });

    api
      .onReadonlyTick((tick) => {
        if (activeTabIdRef.current === tick.session_id) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        unlistenTick = fn;
      });

    api
      .onSessionStatus((ev) => {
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
        unlistenStatus = fn;
      });

    api
      .onVoiceEvent((ev) => {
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
              setDraft((prev) => {
                const ta = textareaRef.current;
                const pos = ta ? (ta.selectionStart ?? prev.length) : prev.length;
                const before = prev.slice(0, pos);
                const after = prev.slice(pos);
                const lead = before.length > 0 && !/\s$/.test(before) ? " " : "";
                const trail = after.length > 0 && !/^\s/.test(after) ? " " : "";
                const next = `${before}${lead}${spoken}${trail}${after}`;
                const nextPos = before.length + lead.length + spoken.length;
                setCursorPos(nextPos);
                window.requestAnimationFrame(() => {
                  const el = textareaRef.current;
                  if (el) {
                    el.focus();
                    el.setSelectionRange(nextPos, nextPos);
                  }
                });
                return next;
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
        unlistenVoice = fn;
      });

    api
      .onVoiceInstallProgress((progress) => {
        setVoiceInstallProgress(progress);
        if (progress.phase === "done") {
          void api
            .voiceStatus(openedRef.current?.session.workspace)
            .then(setVoiceStatus)
            .catch(() => {});
        }
      })
      .then((fn) => {
        unlistenVoiceInstall = fn;
      });

    return () => {
      unlistenLive?.();
      unlistenTick?.();
      unlistenStatus?.();
      unlistenVoice?.();
      unlistenVoiceInstall?.();
      if (refreshTimerRef.current !== null) {
        clearTimeout(refreshTimerRef.current);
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
      // ignore transient git errors
    }
  }, []);

  // Refresh git status when active workspace changes or view sequence settles.
  useEffect(() => {
    const ws = opened?.session.workspace;
    if (!ws) {
      setGitStatus(null);
      return;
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
    setSelectedThreadId(threadId);
    setOlderEntries([]);
    setHasMoreBefore(false);
    try {
      const [v, m] = await Promise.all([
        api.getView(threadId, null, PAGE_SIZE, sid),
        openedRef.current?.mode === "live"
          ? api.getMetadata(threadId, sid)
          : Promise.resolve(null),
      ]);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== threadId) return;
      setView(v);
      setHasMoreBefore(v.entries.length >= PAGE_SIZE);
      if (m) setMetadata(m);
    } catch (e) {
      setBannerError(String(e));
    }
  }, []);

  const handleLoadMore = useCallback(async () => {
    if (!view || loadingMore || !selectedThreadId) return;
    const sid = openedRef.current?.session.id ?? null;
    const allCurrent = [...olderEntries, ...view.entries];
    const earliest = allCurrent[0]?.sequence;
    if (earliest === undefined) return;
    setLoadingMore(true);
    try {
      const older = await api.getView(selectedThreadId, earliest, 80, sid);
      if (activeTabIdRef.current !== sid) return;
      if (older.entries.length === 0) {
        setHasMoreBefore(false);
      } else {
        setOlderEntries((prev) => [...older.entries, ...prev]);
        setHasMoreBefore(older.entries.length >= 80);
      }
    } catch (e) {
      setBannerError(String(e));
    } finally {
      setLoadingMore(false);
    }
  }, [loadingMore, olderEntries, selectedThreadId, view]);

  const combinedEntries = useMemo(() => {
    if (!view) return [];
    if (olderEntries.length === 0) return view.entries;
    const seen = new Set<number>();
    const merged: Entry[] = [];
    for (const e of [...olderEntries, ...view.entries]) {
      if (!seen.has(e.sequence)) {
        seen.add(e.sequence);
        merged.push(e);
      }
    }
    return merged;
  }, [olderEntries, view]);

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

  const waitingAgentsCount = useMemo(
    () =>
      threads.filter(
        (t) => t.needs_approval || t.state === "held" || t.state === "interrupted"
      ).length,
    [threads]
  );

  const activeAgentsCount = useMemo(
    () => threads.filter((t) => t.state === "active" || t.state === "stopping").length,
    [threads]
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

  const handleClearThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      await api.clearThread(selectedThreadId, opened.session.id);
      setOlderEntries([]);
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

  const handleOpenDiagnose = useCallback(async () => {
    if (!isLive || !opened) return;
    try {
      const diag = await api.getDiagnose(opened.session.id);
      setDiagnosis(diag);
    } catch (e) {
      setBannerError(String(e));
    }
  }, [isLive, opened]);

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
      setVoiceModalOpen(true);
      return;
    }
    try {
      setBannerError(null);
      await api.voiceStart(ws);
    } catch (e) {
      const msg = String(e);
      if (msg.toLowerCase().includes("no voice model")) {
        setVoiceModalOpen(true);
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
            setGitDrawerInitialPath(match);
          } else {
            setGitDrawerInitialPath(q.toLowerCase() === "all" ? null : undefined);
          }
          setGitDrawerOpen(true);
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
        id: "diagnose",
        slash: "/diagnose",
        label: "Session Diagnostics",
        description: "Inspect threads, latency, retries, and database health",
        category: "View",
        disabled: !isLive,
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
        id: "voice",
        slash: "/voice",
        label: "Voice Dictation Setup",
        description: voiceStatus?.active_model
          ? `Local Whisper · active: ${voiceStatus.active_model}`
          : "Download and configure local Whisper speech-to-text",
        category: "Model",
        shortcut: "Ctrl+R",
        keywords: ["mic", "whisper", "dictation", "speech", "audio"],
        run: () => setVoiceModalOpen(true),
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
        label: agentsOpen ? "Hide Agents Sidebar" : "Show Agents Sidebar",
        description: "Toggle the right-hand agents inspector sidebar",
        category: "View",
        shortcut: "Ctrl+T",
        keywords: ["sidebar", "subagents", "threads"],
        run: () => setAgentsOpen((v) => !v),
      },
    ];

    if (isLive && currentProfile) {
      for (const m of modelOptions) {
        if (m === currentProfile.model) continue;
        items.push({
          id: `model:${m}`,
          label: `Model: ${shortModelName(m)}`,
          description: m,
          category: "Model",
          keywords: ["switch", "model", m],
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
    metadata?.jobs,
    modelOptions,
    opened,
    refreshGitStatus,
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
        const isCurrent = m === currentProfile.model;
        const ctx = windowById.get(m);
        const uniqueVal = (shortCounts.get(short) ?? 0) > 1 ? m : short;
        return {
          id: `model:${m}`,
          value: uniqueVal,
          label: short,
          detail: short !== m ? m : undefined,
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
            setGitDrawerInitialPath(null);
            setGitDrawerOpen(true);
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
              setGitDrawerInitialPath(f.path);
              setGitDrawerOpen(true);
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

  // Debounced workspace file search for @mention
  useEffect(() => {
    if (!filePopoverOpen || !mentionMatch || !opened?.session.workspace) {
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
    return () => window.clearTimeout(timer);
  }, [filePopoverOpen, mentionMatch, opened?.session.workspace]);

  const insertMentionAtCaret = useCallback(
    (filePath: string) => {
      const insertText = `@${filePath} `;
      if (mentionMatch) {
        const next =
          draft.slice(0, mentionMatch.start) + insertText + draft.slice(mentionMatch.end);
        const nextPos = mentionMatch.start + insertText.length;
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
        return;
      }
      const sep = draft.length > 0 && !/\s$/.test(draft) ? " " : "";
      const next = `${draft}${sep}${insertText}`;
      setDraft(next);
      setCursorPos(next.length);
      window.requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (ta) {
          ta.focus();
          ta.setSelectionRange(next.length, next.length);
        }
      });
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
    const text = draft.trim();
    const images = pendingImages;
    if ((!text && images.length === 0) || !opened || sending) return;
    if (text.startsWith("/") && images.length === 0) {
      const handled = await executeSlashCommand(text);
      if (handled) return;
    }
    if (opened.mode !== "live" || !selectedThreadId) return;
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
        text,
        forceSteer || isThreadBusy,
        opened.session.id,
        payload
      );
      setDraft("");
      setPendingImages([]);
      setCursorPos(0);
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    } finally {
      setSending(false);
    }
  };

  // Global keyboard shortcuts:
  // Cmd/Ctrl+K (Palette), Cmd/Ctrl+N (New Session), Cmd/Ctrl+B (Toggle Left Sidebar),
  // Cmd/Ctrl+W (Close Tab), Cmd/Ctrl+1..9 (Switch Tab), Ctrl+T (Agents sidebar — no Ctrl+G),
  // Ctrl+R (Voice dictation), Esc (cancel voice -> close overlay/popover -> stop active turn).
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const key = e.key.toLowerCase();
      if ((e.metaKey || e.ctrlKey) && !e.altKey && key === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && !e.altKey && key === "b") {
        e.preventDefault();
        toggleSidebar();
        return;
      }
      if ((e.metaKey || e.ctrlKey) && !e.altKey && key === "n") {
        e.preventDefault();
        setPaletteOpen(false);
        setNewSessionOpen(true);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && !e.altKey && key === "w") {
        if (activeTabIdRef.current) {
          e.preventDefault();
          void closeTab(activeTabIdRef.current);
          return;
        }
      }
      if ((e.metaKey || e.ctrlKey) && !e.altKey && /^[1-9]$/.test(e.key)) {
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
      if (e.ctrlKey && !e.metaKey && !e.altKey && key === "t") {
        e.preventDefault();
        setAgentsOpen((v) => !v);
        return;
      }
      if (e.ctrlKey && !e.metaKey && !e.altKey && key === "r") {
        if (isLive || voiceState !== "idle") {
          e.preventDefault();
          void handleToggleVoice();
          return;
        }
      }
      if (e.key === "Escape") {
        if (voiceState === "listening" || voiceState === "loading") {
          e.preventDefault();
          void handleCancelVoice();
        } else if (paletteOpen) {
          e.preventDefault();
          setPaletteOpen(false);
        } else if (voiceModalOpen) {
          e.preventDefault();
          setVoiceModalOpen(false);
        } else if (inspector) {
          e.preventDefault();
          setInspector(null);
        } else if (diagnosis) {
          e.preventDefault();
          setDiagnosis(null);
        } else if (jobsModalOpen) {
          e.preventDefault();
          setJobsModalOpen(false);
        } else if (gitDrawerOpen) {
          e.preventDefault();
          setGitDrawerOpen(false);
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
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    closeTab,
    diagnosis,
    filePopoverOpen,
    gitDrawerOpen,
    handleCancelVoice,
    handleToggleVoice,
    inspector,
    isLive,
    isThreadBusy,
    jobsModalOpen,
    newSessionOpen,
    openSession,
    paletteOpen,
    popoverKey,
    refreshActiveThread,
    selectedThreadId,
    slashArgPopoverOpen,
    slashPopoverOpen,
    toggleSidebar,
    voiceModalOpen,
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

      <div className={`app-shell ${!sidebarOpen ? "rail-collapsed" : ""}`}>
        <ActivityBar
          nav={nav}
          sidebarOpen={sidebarOpen}
          hasWaitingTabs={hasWaitingTabs}
          gitDirtyCount={gitStatus?.dirty ?? 0}
          hasWorkspace={Boolean(opened?.session.workspace)}
          runningJobsCount={runningJobsCount}
          hasSession={Boolean(opened)}
          isLive={isLive}
          voiceListening={voiceState === "listening"}
          voiceSupported={voiceStatus?.supported !== false}
          theme={theme}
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
            setGitDrawerInitialPath(undefined);
            setGitDrawerOpen(true);
          }}
          onOpenJobs={() => handleOpenJobs()}
          onClickStats={() => setNav((prev) => (prev === "stats" ? "sessions" : "stats"))}
          onOpenVoice={() => setVoiceModalOpen(true)}
          onOpenDiagnose={() => void handleOpenDiagnose()}
          onToggleTheme={toggleTheme}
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
            <Search size={13} />
            <input
              type="text"
              className="search-input"
              placeholder="Search sessions…"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </div>
          <div className="scope-row">
            <div className="scope-pills">
              <button
                type="button"
                className={`pill-btn ${scope === "all" ? "active" : ""}`}
                onClick={() => setScope("all")}
              >
                All
              </button>
              <button
                type="button"
                className={`pill-btn ${scope === "local" ? "active" : ""}`}
                onClick={() => setScope("local")}
                title={bootstrap?.default_workspace || "Current repository"}
              >
                Local
              </button>
            </div>
          </div>
        </div>

        <div
          className="session-list"
          onScroll={(e) => {
            const el = e.currentTarget;
            if (
              nextBefore !== null &&
              !loadingSessions &&
              el.scrollHeight - el.scrollTop - el.clientHeight < 140
            ) {
              refreshSessionsList({ appendBefore: nextBefore });
            }
          }}
        >
          {sessions.map((s) => {
            const selected = opened?.session.id === s.id;
            const tab = openTabs.find((t) => t.sessionId === s.id);
            const isActiveElsewhere = activeIds.has(s.id) && !tab;
            return (
              <button
                key={s.id}
                type="button"
                className={`session-item ${selected ? "selected" : ""}`}
                onClick={() => openSession(s.id)}
              >
                <div className="session-item-top">
                  <span className="session-title">
                    {s.title || s.preview || "Untitled session"}
                  </span>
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
                </div>
                <div className="session-meta">
                  <span className="session-ws-chip" title={s.workspace}>
                    <FolderGit2 size={10} />
                    {workspaceName(s.workspace)}
                  </span>
                  <span className="mono">{formatRelativeTime(s.updated_at)}</span>
                </div>
              </button>
            );
          })}

          {!loadingSessions && sessions.length === 0 && (
            <div
              style={{
                padding: "24px 12px",
                textAlign: "center",
                fontSize: 12.5,
                color: "var(--text-3)",
              }}
            >
              No matching sessions
            </div>
          )}

          {nextBefore !== null && loadingSessions && (
            <div className="infinite-loader">
              <Loader2 size={12} className="spin" />
              <span>Loading…</span>
            </div>
          )}
        </div>

        <div className="rail-footer" title={bootstrap?.database}>
          {bootstrap?.database
            ? bootstrap.database.replace(/^(?:\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)/, "~")
            : "~/.bob/sessions.sqlite"}
        </div>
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
        ) : (
          <>
            {opened && (
              <header className="topbar" data-tauri-drag-region>
              <div className="topbar-left">
                {opened ? (
                  <>
                    <span className="topbar-title" title={opened.session.title}>
                      {opened.session.title || "Untitled session"}
                    </span>
                    <span
                      className="badge badge-neutral"
                      title={opened.session.workspace}
                    >
                      {workspaceName(opened.session.workspace)}
                    </span>
                    {gitStatus?.is_repo && (
                      <button
                        type="button"
                        className={`git-chip ${gitStatus.dirty > 0 ? "dirty" : ""}`}
                        onClick={() => {
                          void refreshGitStatus();
                          setGitDrawerInitialPath(undefined);
                          setGitDrawerOpen(true);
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
                  </>
                ) : null}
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
                  <>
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
                    <button
                      type="button"
                      className="btn-ghost"
                      title="Session diagnostics"
                      onClick={() => {
                        api
                          .getDiagnose(opened.session.id)
                          .then(setDiagnosis)
                          .catch((e) => setBannerError(String(e)));
                      }}
                    >
                      <Activity size={13} />
                      Diagnose
                    </button>
                  </>
                )}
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
                  liveAttempt={liveAttempt}
                  isBusy={isThreadBusy}
                  isStopping={isThreadStopping}
                  hasMoreBefore={hasMoreBefore}
                  loadingMore={loadingMore}
                  onLoadMore={handleLoadMore}
                  onInspect={(title, text) => setInspector({ title, text })}
                  onInspectImage={(title, imageUrl, imageMeta) =>
                    setInspector({ title, imageUrl, imageMeta })
                  }
                />

                <div className="composer-deck">
                  <div className="composer-deck-inner">
                    <PromptDeck
                      sessionId={opened.session.id}
                      mode={opened.mode}
                      decisions={threadDecisions}
                      controls={metadata?.controls ?? null}
                      fallbackTodos={fallbackTodos}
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
                          loading={fileLoading}
                          activeIndex={Math.min(popoverIndex, Math.max(0, fileResults.length - 1))}
                          onHover={setPopoverIndex}
                          onPick={insertMentionAtCaret}
                        />
                      )}

                      <div
                        className={`composer-box ${dragActive ? "drag-active" : ""}`}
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

                        {pendingImages.length > 0 && (
                          <div className="pending-images-strip">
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
                          rows={2}
                          disabled={opened.mode !== "live"}
                          placeholder={
                            opened.mode === "read_only"
                              ? "Read-only Live Inspect — watching updates from the active CLI session…"
                              : opened.mode === "connecting"
                                ? "Attaching live session…"
                                : isThreadBusy
                                  ? "Send steering message to guide this run… (Esc to stop)"
                                  : isRootThread
                                    ? "Ask bob anything… (/ commands, @ files, paste images, Ctrl+R voice)"
                                    : `Message ${activeThreadSummary?.name || "agent"}…`
                          }
                          value={draft}
                          onPaste={(e) => {
                            if (opened.mode !== "live") return;
                            const items = Array.from(e.clipboardData?.items ?? []);
                            let imageFiles = items
                              .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
                              .map((item) => item.getAsFile())
                              .filter((f): f is File => f !== null);
                            if (imageFiles.length === 0) {
                              imageFiles = Array.from(e.clipboardData?.files ?? []).filter((f) =>
                                f.type.startsWith("image/")
                              );
                            }
                            if (imageFiles.length > 0) {
                              e.preventDefault();
                              void handleAddImageFiles(imageFiles);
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
                            } else if (filePopoverOpen && fileResults.length > 0) {
                              if (e.key === "ArrowDown") {
                                e.preventDefault();
                                setPopoverIndex((i) => (i + 1) % fileResults.length);
                                return;
                              }
                              if (e.key === "ArrowUp") {
                                e.preventDefault();
                                setPopoverIndex(
                                  (i) => (i - 1 + fileResults.length) % fileResults.length
                                );
                                return;
                              }
                              if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
                                const picked =
                                  fileResults[Math.min(popoverIndex, fileResults.length - 1)];
                                if (picked) {
                                  e.preventDefault();
                                  insertMentionAtCaret(picked);
                                  return;
                                }
                              }
                            }
                            if (e.key === "Enter" && !e.shiftKey) {
                              e.preventDefault();
                              void handleSubmit();
                            }
                          }}
                        />

                      <div className="composer-footer">
                        <div className="composer-controls">
                          <div className="mode-segmented" title="Permission mode">
                            {(
                              [
                                ["normal", "Normal"],
                                ["auto_accept", "Auto-Accept"],
                                ["plan", "Plan"],
                              ] as Array<[PermissionMode, string]>
                            ).map(([m, label]) => (
                              <button
                                key={m}
                                type="button"
                                disabled={opened.mode !== "live"}
                                className={`mode-btn ${
                                  currentMode === m
                                    ? `active ${m === "plan" ? "plan" : m === "auto_accept" ? "auto" : ""}`
                                    : ""
                                }`}
                                onClick={() => handleModeChange(m)}
                              >
                                {label}
                              </button>
                            ))}
                          </div>

                          <button
                            type="button"
                            disabled={opened.mode !== "live"}
                            className={`yolo-btn ${currentYolo ? "active" : ""}`}
                            onClick={handleToggleYolo}
                            title={
                              currentYolo
                                ? "YOLO mode ON — auto-approves tool calls without prompting"
                                : "Toggle YOLO mode (bypass tool approval prompts)"
                            }
                          >
                            <Zap size={11} />
                            YOLO
                          </button>

                          {currentProfile && (
                            <>
                              <select
                                className="select-pill"
                                disabled={opened.mode !== "live"}
                                value={currentProfile.model}
                                title={`Model: ${currentProfile.model}`}
                                onChange={(e) =>
                                  handleModelChange(e.target.value, currentProfile.reasoning)
                                }
                              >
                                {modelOptions.map((m) => (
                                  <option key={m} value={m}>
                                    {shortModelName(m)}
                                  </option>
                                ))}
                              </select>

                              <select
                                className="select-pill"
                                style={{ maxWidth: 108 }}
                                disabled={opened.mode !== "live"}
                                value={currentProfile.reasoning}
                                title="Reasoning effort"
                                onChange={(e) =>
                                  handleModelChange(
                                    currentProfile.model,
                                    e.target.value as ReasoningEffort
                                  )
                                }
                              >
                                {REASONING_LEVELS.map((lvl) => (
                                  <option key={lvl} value={lvl}>
                                    {lvl === "off" ? "think: off" : `think: ${lvl}`}
                                  </option>
                                ))}
                              </select>
                            </>
                          )}
                        </div>

                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                          {opened.mode === "live" && (
                            <>
                              <button
                                type="button"
                                className="btn-ghost"
                                style={{ width: 28, height: 28, padding: 0 }}
                                title="Attach image (PNG, JPEG, WebP, GIF — or paste / drop)"
                                onClick={() => fileInputRef.current?.click()}
                              >
                                <ImagePlus size={14} />
                              </button>

                              {voiceStatus?.supported !== false && (
                                <div style={{ display: "inline-flex", alignItems: "center", gap: 2 }}>
                                  <button
                                    type="button"
                                    className={`btn-ghost ${
                                      voiceState === "listening" ? "voice-mic-active" : ""
                                    }`}
                                    style={{ width: 28, height: 28, padding: 0 }}
                                    disabled={voiceState === "transcribing"}
                                    onClick={() => void handleToggleVoice()}
                                    title={
                                      voiceState === "listening"
                                        ? "Stop and transcribe (Ctrl+R)"
                                        : voiceStatus?.active_model
                                          ? `Dictate with Whisper ${voiceStatus.active_model} (Ctrl+R)`
                                          : "Set up local Whisper voice dictation (Ctrl+R)"
                                    }
                                  >
                                    {voiceState === "listening" ? (
                                      <MicOff size={14} />
                                    ) : voiceState === "loading" || voiceState === "transcribing" ? (
                                      <Loader2 size={14} className="spin" />
                                    ) : (
                                      <Mic size={14} />
                                    )}
                                  </button>
                                  <button
                                    type="button"
                                    className="btn-ghost"
                                    style={{ width: 22, height: 28, padding: 0, color: "var(--text-3)" }}
                                    onClick={() => setVoiceModalOpen(true)}
                                    title="Configure Whisper voice models (/voice)"
                                  >
                                    <Settings2 size={11} />
                                  </button>
                                </div>
                              )}
                            </>
                          )}

                          {opened.mode === "live" && isThreadHeldOrInterrupted && (
                            <button
                              type="button"
                              className="btn-secondary"
                              onClick={() => {
                                api
                                  .resumeThread(selectedThreadId, opened.session.id)
                                  .then(() => refreshActiveThread())
                                  .catch((e) => setBannerError(String(e)));
                              }}
                            >
                              <Play size={12} color="var(--green)" />
                              Resume
                            </button>
                          )}

                          {opened.mode === "live" && isThreadBusy && (
                            <button
                              type="button"
                              className="btn-danger"
                              disabled={isThreadStopping}
                              onClick={() => {
                                api
                                  .stopThread(selectedThreadId, opened.session.id)
                                  .then(() => refreshActiveThread())
                                  .catch((e) => setBannerError(String(e)));
                              }}
                            >
                              {isThreadStopping ? (
                                <Loader2 size={12} className="spin" />
                              ) : (
                                <Square size={12} />
                              )}
                              {isThreadStopping ? "Stopping…" : "Stop"}
                            </button>
                          )}

                          <button
                            type="button"
                            className="btn-primary"
                            style={{ height: 30, padding: "0 12px" }}
                            disabled={
                              opened.mode !== "live" ||
                              (!draft.trim() && pendingImages.length === 0) ||
                              sending
                            }
                            onClick={() => handleSubmit()}
                          >
                            {isThreadBusy ? (
                              <>
                                <CornerDownLeft size={12} />
                                Steer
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

      {/* Right Agents Sidebar */}
      {nav === "sessions" && opened && agentsOpen && (
        <AgentsSidebar
          threads={threads}
          threadDetails={metadata?.threads ?? []}
          rootThreadId={opened.session.thread}
          selectedThreadId={selectedThreadId}
          mode={opened.mode}
          onSelect={handleSelectThread}
          onStop={(tid) => {
            api
              .stopThread(tid, opened.session.id)
              .then(() => refreshActiveThread())
              .catch((e) => setBannerError(String(e)));
          }}
          onResume={(tid) => {
            api
              .resumeThread(tid, opened.session.id)
              .then(() => refreshActiveThread())
              .catch((e) => setBannerError(String(e)));
          }}
          onClose={() => setAgentsOpen(false)}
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

      {diagnosis && (
        <DiagnoseModal diagnosis={diagnosis} onClose={() => setDiagnosis(null)} />
      )}

      {inspector && (
        <InspectorModal
          title={inspector.title}
          text={inspector.text}
          imageUrl={inspector.imageUrl}
          imageMeta={inspector.imageMeta}
          onClose={() => setInspector(null)}
        />
      )}

      {voiceModalOpen && (
        <VoiceModal
          status={voiceStatus}
          progress={voiceInstallProgress}
          workspace={opened?.session.workspace ?? bootstrap?.default_workspace}
          onStatusChange={setVoiceStatus}
          onClose={() => setVoiceModalOpen(false)}
        />
      )}

      {paletteOpen && (
        <CommandPalette
          actions={paletteActions}
          sessions={sessions}
          currentSessionId={opened?.session.id ?? null}
          openTabStatuses={openTabStatuses}
          onSelectSession={(sid) => void openSession(sid)}
          onClose={() => setPaletteOpen(false)}
        />
      )}

      {gitDrawerOpen && opened?.session.workspace && (
        <GitChangesDrawer
          workspace={opened.session.workspace}
          status={gitStatus}
          initialPath={gitDrawerInitialPath}
          onRefreshStatus={() => refreshGitStatus(opened.session.workspace)}
          onInsertMention={isLive ? insertMentionAtCaret : undefined}
          onClose={() => {
            setGitDrawerOpen(false);
            setGitDrawerInitialPath(undefined);
          }}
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
