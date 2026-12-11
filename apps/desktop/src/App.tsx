import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowLeft,
  BarChart3,
  Bot,
  CornerDownLeft,
  Eye,
  FolderGit2,
  Layers,
  Loader2,
  MessageSquare,
  Minimize2,
  Moon,
  PanelRight,
  Play,
  Plus,
  RefreshCw,
  Search,
  Send,
  Square,
  Sun,
  Terminal,
  Zap,
} from "lucide-react";
import { api } from "./api/tauri";
import { AgentsSidebar } from "./components/AgentsSidebar";
import { DiagnoseModal, InspectorModal, NewSessionModal } from "./components/Modals";
import { PromptDeck } from "./components/PromptDeck";
import { StatsView } from "./components/StatsView";
import { TranscriptView } from "./components/TranscriptView";
import type {
  BootstrapDto,
  Diagnosis,
  Entry,
  LiveSnapshotDto,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionMode,
  ReasoningEffort,
  SessionSummary,
  View,
} from "./types/bob";
import {
  extractTodosFromEntries,
  formatRelativeTime,
  formatTokens,
  shortModelName,
  workspaceName,
} from "./utils/format";

const REASONING_LEVELS: ReasoningEffort[] = ["off", "low", "medium", "high", "max"];
const PAGE_SIZE = 40;

type ThemeMode = "light" | "dark";

function readInitialTheme(): ThemeMode {
  const attr = document.documentElement.dataset.theme;
  if (attr === "light" || attr === "dark") return attr;
  return "dark";
}

interface CachedSession {
  session: OpenedSessionDto["session"];
  view: View;
  metadata: MetadataSnapshot | null;
  models: ModelInfo[];
}

export const App: React.FC = () => {
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);
  const [nav, setNav] = useState<"sessions" | "stats">("sessions");
  const [bootstrap, setBootstrap] = useState<BootstrapDto | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [activeIds, setActiveIds] = useState<Set<string>>(new Set());
  const [nextBefore, setNextBefore] = useState<number | null>(null);
  const [search, setSearch] = useState("");
  const [scope, setScope] = useState<"all" | "local">("all");
  const [loadingSessions, setLoadingSessions] = useState(true);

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
  const [sending, setSending] = useState(false);
  const [bannerError, setBannerError] = useState<string | null>(null);
  const [agentsOpen, setAgentsOpen] = useState(true);
  const [newSessionOpen, setNewSessionOpen] = useState(false);
  const [diagnosis, setDiagnosis] = useState<Diagnosis | null>(null);
  const [inspector, setInspector] = useState<{ title: string; text: string } | null>(null);

  const selectedThreadRef = useRef(selectedThreadId);
  selectedThreadRef.current = selectedThreadId;
  const openedRef = useRef(opened);
  openedRef.current = opened;
  const lastSeqRef = useRef<number>(-1);
  const refreshTimerRef = useRef<number | null>(null);
  const switchSeqRef = useRef<number>(0);
  const cacheRef = useRef<Map<string, CachedSession>>(new Map());

  const toggleTheme = () => {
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
  };

  const cacheSession = useCallback((entry: CachedSession) => {
    const map = cacheRef.current;
    map.delete(entry.session.id);
    map.set(entry.session.id, entry);
    if (map.size > 30) {
      const oldest = map.keys().next().value;
      if (oldest) map.delete(oldest);
    }
  }, []);

  const applyOpened = useCallback(
    (res: OpenedSessionDto, keepEntries = false) => {
      setOpened(res);
      setSelectedThreadId(res.session.thread);
      setView(res.view);
      if (!keepEntries) {
        setOlderEntries([]);
      }
      setHasMoreBefore(res.view.entries.length >= PAGE_SIZE);
      setMetadata(res.metadata);
      if (res.models.length > 0) setModels(res.models);
      setLive(null);
      setBannerError(null);
      lastSeqRef.current = res.view.sequence;
      setNav("sessions");
      cacheSession({
        session: res.session,
        view: res.view,
        metadata: res.metadata,
        models: res.models,
      });
    },
    [cacheSession]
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

  // Two-phase instant switch:
  // 1) Render cached session in 0ms OR warm SQLite preview in ~2ms.
  // 2) Attach live runtime in the background with generation guard so rapid switching never stalls.
  const openSession = useCallback(
    async (sessionId: string) => {
      const mySwitch = ++switchSeqRef.current;
      setBannerError(null);
      setNav("sessions");

      const cached = cacheRef.current.get(sessionId);
      if (cached) {
        setOpened({
          mode: "connecting",
          session: cached.session,
          view: cached.view,
          metadata: cached.metadata,
          models: cached.models,
          warning: null,
        });
        setSelectedThreadId(cached.session.thread);
        setView(cached.view);
        setOlderEntries([]);
        setHasMoreBefore(cached.view.entries.length >= PAGE_SIZE);
        setMetadata(cached.metadata);
        if (cached.models.length > 0) setModels(cached.models);
        setLive(null);
        lastSeqRef.current = cached.view.sequence;
      } else {
        try {
          const preview = await api.previewSession(sessionId);
          if (switchSeqRef.current !== mySwitch) return;
          const previewDto: OpenedSessionDto = {
            mode: preview.in_use ? "read_only" : "connecting",
            session: preview.session,
            view: preview.view,
            metadata: null,
            models,
            warning: preview.in_use
              ? "Owned by another bob process (Live Inspect — read-only)"
              : null,
          };
          setOpened(previewDto);
          setSelectedThreadId(preview.session.thread);
          setView(preview.view);
          setOlderEntries([]);
          setHasMoreBefore(preview.view.entries.length >= PAGE_SIZE);
          setMetadata(null);
          setLive(null);
          lastSeqRef.current = preview.view.sequence;
          cacheSession({
            session: preview.session,
            view: preview.view,
            metadata: null,
            models: [],
          });
        } catch (e) {
          if (switchSeqRef.current === mySwitch) setBannerError(String(e));
          return;
        }
      }

      // Phase 2: attach full runtime (or read-only watcher) in the background
      try {
        const res = await api.openSession(sessionId);
        if (!res || switchSeqRef.current !== mySwitch) return;
        applyOpened(res, true);
      } catch (e) {
        if (switchSeqRef.current === mySwitch) {
          setBannerError(String(e));
        }
      }
    },
    [applyOpened, cacheSession, models]
  );

  const refreshActiveThread = useCallback(async (threadOverride?: string) => {
    const cur = openedRef.current;
    const tid = threadOverride || selectedThreadRef.current;
    if (!cur || !tid) return;
    try {
      const [v, m] = await Promise.all([
        api.getView(tid, null, PAGE_SIZE),
        cur.mode === "live" ? api.getMetadata(tid) : Promise.resolve(null),
      ]);
      if (selectedThreadRef.current !== tid) return;
      setView(v);
      lastSeqRef.current = v.sequence;
      if (m) {
        setMetadata(m);
        setOpened((prev) => (prev ? { ...prev, session: m.session } : prev));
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

  // Live streaming & read-only tick listeners
  useEffect(() => {
    let unlistenLive: (() => void) | null = null;
    let unlistenTick: (() => void) | null = null;

    api
      .onLiveSnapshot((snap) => {
        setLive(snap);
        if (snap.sequence !== lastSeqRef.current) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        unlistenLive = fn;
      });

    api
      .onReadonlyTick((tick) => {
        if (openedRef.current?.session.id === tick.session_id) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        unlistenTick = fn;
      });

    return () => {
      unlistenLive?.();
      unlistenTick?.();
      if (refreshTimerRef.current !== null) {
        clearTimeout(refreshTimerRef.current);
      }
    };
  }, [scheduleRefresh]);

  // Ctrl+T toggles Agents sidebar (AGENTS.md: Ctrl+T only, no Ctrl+G)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.metaKey && !e.altKey && e.key.toLowerCase() === "t") {
        e.preventDefault();
        setAgentsOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const handleSelectThread = useCallback(async (threadId: string) => {
    setSelectedThreadId(threadId);
    setOlderEntries([]);
    setHasMoreBefore(false);
    try {
      const [v, m] = await Promise.all([
        api.getView(threadId, null, PAGE_SIZE),
        openedRef.current?.mode === "live"
          ? api.getMetadata(threadId)
          : Promise.resolve(null),
      ]);
      if (selectedThreadRef.current !== threadId) return;
      setView(v);
      setHasMoreBefore(v.entries.length >= PAGE_SIZE);
      if (m) setMetadata(m);
    } catch (e) {
      setBannerError(String(e));
    }
  }, []);

  const handleLoadMore = useCallback(async () => {
    if (!view || loadingMore || !selectedThreadId) return;
    const allCurrent = [...olderEntries, ...view.entries];
    const earliest = allCurrent[0]?.sequence;
    if (earliest === undefined) return;
    setLoadingMore(true);
    try {
      const older = await api.getView(selectedThreadId, earliest, 80);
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

  const fallbackTodos = useMemo(
    () => extractTodosFromEntries(combinedEntries),
    [combinedEntries]
  );

  const threads = view?.threads ?? [];
  const activeThreadSummary = useMemo(
    () => threads.find((t) => t.id === selectedThreadId) ?? null,
    [selectedThreadId, threads]
  );

  const liveAttempt = useMemo(
    () => live?.attempts.find((a) => a.thread === selectedThreadId) ?? null,
    [live, selectedThreadId]
  );

  const isThreadBusy =
    Boolean(liveAttempt) ||
    activeThreadSummary?.state === "active" ||
    activeThreadSummary?.state === "stopping";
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

  const handleSubmit = async (forceSteer = false) => {
    const text = draft.trim();
    if (!text || !opened || opened.mode !== "live" || !selectedThreadId || sending) return;
    setSending(true);
    setBannerError(null);
    try {
      await api.submitMessage(selectedThreadId, text, forceSteer || isThreadBusy);
      setDraft("");
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    } finally {
      setSending(false);
    }
  };

  const handleModeChange = async (mode: PermissionMode) => {
    if (!opened || opened.mode !== "live") return;
    try {
      await api.setPermissionMode(mode);
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  };

  const handleToggleYolo = async () => {
    if (!opened || opened.mode !== "live") return;
    const next = !currentYolo;
    try {
      await api.setYolo(next);
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  };

  const handleModelChange = async (model: string, reasoning?: ReasoningEffort) => {
    if (!opened || opened.mode !== "live" || !selectedThreadId) return;
    try {
      const updated = await api.setModel(selectedThreadId, model, reasoning);
      setOpened((prev) => (prev ? { ...prev, session: updated } : prev));
      await refreshActiveThread();
    } catch (e) {
      setBannerError(String(e));
    }
  };

  const handleCreateSession = async (workspace: string, reasoning?: ReasoningEffort) => {
    switchSeqRef.current += 1;
    const res = await api.createSession({ workspace, reasoning });
    applyOpened(res);
    refreshSessionsList();
  };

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

  const threadDecisions = useMemo(
    () => (view?.decisions ?? []).filter((d) => d.thread === selectedThreadId),
    [selectedThreadId, view?.decisions]
  );

  const modelOptions = useMemo(() => {
    const list = models.map((m) => m.id);
    if (currentProfile?.model && !list.includes(currentProfile.model)) {
      list.unshift(currentProfile.model);
    }
    return list;
  }, [currentProfile?.model, models]);

  return (
    <div className="app-shell">
      {/* Left Rail */}
      <aside className="left-rail">
        <div className="rail-titlebar" data-tauri-drag-region>
          <div style={{ flex: 1 }} data-tauri-drag-region />
          <button
            type="button"
            className="btn-ghost"
            style={{ width: 28, height: 28, padding: 0 }}
            onClick={toggleTheme}
            title={`Switch to ${theme === "dark" ? "light" : "dark"} mode`}
          >
            {theme === "dark" ? <Sun size={14} /> : <Moon size={14} />}
          </button>
        </div>

        <div className="rail-actions">
          <button
            type="button"
            className="btn-primary"
            onClick={() => setNewSessionOpen(true)}
          >
            <Plus size={14} />
            New Session
          </button>

          <div className="nav-tabs">
            <button
              type="button"
              className={`nav-tab ${nav === "sessions" ? "active" : ""}`}
              onClick={() => setNav("sessions")}
            >
              <MessageSquare size={12} />
              Sessions
            </button>
            <button
              type="button"
              className={`nav-tab ${nav === "stats" ? "active" : ""}`}
              onClick={() => setNav("stats")}
            >
              <BarChart3 size={12} />
              Usage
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
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 24, width: 24, padding: 0 }}
              title="Refresh sessions"
              onClick={() => refreshSessionsList()}
            >
              <RefreshCw size={12} className={loadingSessions ? "spin" : ""} />
            </button>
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
            const isActiveElsewhere = activeIds.has(s.id) && !selected;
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
                  {isActiveElsewhere && (
                    <span
                      className="live-dot"
                      title="Active in another bob process (opens in Live Inspect)"
                    />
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

      {/* Main Content */}
      <main className="main-column">
        {nav === "stats" ? (
          <>
            <header className="topbar" data-tauri-drag-region>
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
                          .compactThread(selectedThreadId)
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
                          .getDiagnose()
                          .then(setDiagnosis)
                          .catch((e) => setBannerError(String(e)));
                      }}
                    >
                      <Activity size={13} />
                      Diagnose
                    </button>
                  </>
                )}

                {opened && (
                  <button
                    type="button"
                    className={`btn-ghost ${agentsOpen ? "active" : ""}`}
                    onClick={() => setAgentsOpen((v) => !v)}
                    title="Toggle Agents sidebar (Ctrl+T)"
                  >
                    <PanelRight size={14} />
                    <span>Agents</span>
                    {(activeAgentsCount > 0 || waitingAgentsCount > 0) && (
                      <span
                        className={`badge ${
                          waitingAgentsCount > 0 ? "badge-readonly" : "badge-accent"
                        }`}
                        style={{ height: 17, padding: "0 5px", fontSize: 10.5 }}
                      >
                        {waitingAgentsCount > 0
                          ? `${waitingAgentsCount} waiting`
                          : activeAgentsCount}
                      </span>
                    )}
                  </button>
                )}
              </div>
            </header>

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
                  entries={combinedEntries}
                  isRootThread={isRootThread}
                  threadId={selectedThreadId}
                  liveAttempt={liveAttempt}
                  hasMoreBefore={hasMoreBefore}
                  loadingMore={loadingMore}
                  onLoadMore={handleLoadMore}
                  onInspect={(title, text) => setInspector({ title, text })}
                />

                <div className="composer-deck">
                  <div className="composer-deck-inner">
                    <PromptDeck
                      mode={opened.mode}
                      decisions={threadDecisions}
                      controls={metadata?.controls ?? null}
                      fallbackTodos={fallbackTodos}
                      jobs={metadata?.jobs ?? []}
                      onRefresh={() => refreshActiveThread()}
                      onError={(msg) => setBannerError(msg)}
                    />

                    <div className="composer-box">
                      <textarea
                        className="composer-textarea"
                        rows={2}
                        disabled={opened.mode !== "live"}
                        placeholder={
                          opened.mode === "read_only"
                            ? "Read-only Live Inspect — watching updates from the active CLI session…"
                            : opened.mode === "connecting"
                              ? "Attaching live session…"
                              : isThreadBusy
                                ? "Send steering message to guide this run…"
                                : isRootThread
                                  ? "Ask bob anything… (Enter to send, Shift+Enter for newline)"
                                  : `Message ${activeThreadSummary?.name || "agent"}…`
                        }
                        value={draft}
                        onChange={(e) => setDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && !e.shiftKey) {
                            e.preventDefault();
                            handleSubmit();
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
                          {opened.mode === "live" && isThreadHeldOrInterrupted && (
                            <button
                              type="button"
                              className="btn-secondary"
                              onClick={() => {
                                api
                                  .resumeThread(selectedThreadId)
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
                              onClick={() => {
                                api
                                  .stopThread(selectedThreadId)
                                  .then(() => refreshActiveThread())
                                  .catch((e) => setBannerError(String(e)));
                              }}
                            >
                              <Square size={12} />
                              Stop
                            </button>
                          )}

                          <button
                            type="button"
                            className="btn-primary"
                            style={{ height: 30, padding: "0 12px" }}
                            disabled={
                              opened.mode !== "live" || !draft.trim() || sending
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
              .stopThread(tid)
              .then(() => refreshActiveThread())
              .catch((e) => setBannerError(String(e)));
          }}
          onResume={(tid) => {
            api
              .resumeThread(tid)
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
          onClose={() => setInspector(null)}
        />
      )}
    </div>
  );
};
