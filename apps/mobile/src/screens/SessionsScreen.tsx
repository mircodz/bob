import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  BarChart3,
  ChevronDown,
  ChevronRight,
  FolderOpen,
  Loader2,
  Moon,
  Plus,
  RefreshCw,
  Search,
  Sun,
  X,
} from "lucide-react";
import type {
  BootstrapDto,
  OpenedSessionDto,
  SessionStatusEventDto,
  SessionSummary,
  Stats,
} from "@bob/ui/types/bob";
import {
  formatDuration,
  formatRelativeTime,
  formatTokens,
  shortModelName,
  workspaceName,
} from "@bob/ui/utils/format";
import { remoteApi, type ConnectionStateEvent } from "../api/remote";

interface SessionsScreenProps {
  connection: ConnectionStateEvent;
  theme: "dark" | "light";
  sessionStatuses: Record<string, SessionStatusEventDto>;
  onToggleTheme: () => void;
  onOpenMachines: () => void;
  onReconnect: () => Promise<void>;
  onOpenSession: (sessionId: string) => void;
  onCreatedSession: (opened: OpenedSessionDto) => void;
}

export const SessionsScreen: React.FC<SessionsScreenProps> = ({
  connection,
  theme,
  sessionStatuses,
  onToggleTheme,
  onOpenMachines,
  onReconnect,
  onOpenSession,
  onCreatedSession,
}) => {
  const [bootstrap, setBootstrap] = useState<BootstrapDto | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [activeIds, setActiveIds] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [newOpen, setNewOpen] = useState(false);
  const [newWorkspace, setNewWorkspace] = useState("");
  const [creating, setCreating] = useState(false);
  const [statsOpen, setStatsOpen] = useState(false);
  const [statsDays, setStatsDays] = useState<number | null>(30);
  const [stats, setStats] = useState<Stats | null>(null);
  const [statsLoading, setStatsLoading] = useState(false);
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(new Set());

  const groupedSessions = useMemo(() => {
    if (search.trim()) return null;
    const groups = bootstrap?.workspace_groups;
    if (!groups || Object.keys(groups).length === 0) return null;
    const buckets = new Map<string, { id: string; label: string; items: SessionSummary[] }>();
    for (const s of sessions) {
      const g = groups[s.workspace];
      const id = g?.group_key ?? s.workspace;
      const label = g?.group_name ?? (workspaceName(s.workspace) || "Workspace");
      let b = buckets.get(id);
      if (!b) {
        b = { id, label, items: [] };
        buckets.set(id, b);
      }
      b.items.push(s);
    }
    return buckets.size > 1 ? Array.from(buckets.values()) : null;
  }, [bootstrap?.workspace_groups, search, sessions]);

  const statsReqIdRef = useRef(0);
  const sessionsReqIdRef = useRef(0);

  const loadStats = useCallback(async (days: number | null) => {
    const reqId = ++statsReqIdRef.current;
    setStatsLoading(true);
    try {
      const s = await remoteApi.getStats(days);
      if (statsReqIdRef.current === reqId) {
        setStats(s);
      }
    } catch {
      // ignore transient errors
    } finally {
      if (statsReqIdRef.current === reqId) {
        setStatsLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    if (statsOpen && connection.state === "connected") {
      void loadStats(statsDays);
    }
  }, [statsOpen, statsDays, connection.state, loadStats]);

  const loadSessions = useCallback(async (query?: string) => {
    const reqId = ++sessionsReqIdRef.current;
    setLoading(true);
    setError(null);
    try {
      if (!query?.trim()) {
        const boot = await remoteApi.getBootstrap();
        if (sessionsReqIdRef.current !== reqId) return;
        setBootstrap(boot);
        setSessions(boot.sessions.sessions);
        setActiveIds(new Set(boot.active_session_ids));
        setNewWorkspace((prev) => prev || boot.default_workspace || boot.workspaces[0] || "");
      } else {
        const list = await remoteApi.listSessions({ search: query.trim(), limit: 50 });
        if (sessionsReqIdRef.current !== reqId) return;
        setSessions(list.page.sessions);
        setActiveIds(new Set(list.active_session_ids));
      }
    } catch (err) {
      if (sessionsReqIdRef.current === reqId) {
        setError(String(err));
      }
    } finally {
      if (sessionsReqIdRef.current === reqId) {
        setLoading(false);
      }
    }
  }, []);

  const initialLoadDone = useRef(false);

  useEffect(() => {
    return () => {
      statsReqIdRef.current += 1;
      sessionsReqIdRef.current += 1;
    };
  }, []);

  useEffect(() => {
    if (connection.state !== "connected") return;
    if (!initialLoadDone.current) {
      initialLoadDone.current = true;
      void loadSessions(search);
      return;
    }
    const timer = window.setTimeout(() => {
      void loadSessions(search);
    }, 220);
    return () => window.clearTimeout(timer);
  }, [search, connection.state, connection.machine?.endpoint_id, loadSessions]);

  const handleCreateSession = async (e: React.FormEvent) => {
    e.preventDefault();
    const ws = newWorkspace.trim();
    if (!ws) return;
    setCreating(true);
    setError(null);
    try {
      const opened = await remoteApi.createSession({ workspace: ws });
      setNewOpen(false);
      onCreatedSession(opened);
    } catch (err) {
      setError(String(err));
    } finally {
      setCreating(false);
    }
  };

  const machineName =
    connection.machine_info?.machine_name || connection.machine?.name || "Machine";

  return (
    <div className="mobile-root">
      <header className="mobile-topbar">
        <button type="button" className="conn-pill" onClick={onOpenMachines}>
          <span className={`conn-dot ${connection.state}`} />
          <span className="conn-pill-name">{machineName}</span>
          <ChevronDown size={14} style={{ flexShrink: 0, opacity: 0.7 }} />
        </button>

        <div style={{ flex: 1 }} />

        <button
          type="button"
          className="mobile-icon-btn"
          onClick={() => setStatsOpen(true)}
          disabled={connection.state !== "connected"}
          title="Usage & stats"
        >
          <BarChart3 size={17} />
        </button>
        <button
          type="button"
          className="mobile-icon-btn"
          onClick={() => loadSessions(search)}
          disabled={loading || connection.state !== "connected"}
          title="Refresh sessions"
        >
          <RefreshCw size={17} className={loading ? "spin" : ""} />
        </button>
        <button
          type="button"
          className="mobile-icon-btn"
          onClick={onToggleTheme}
          title="Toggle theme"
        >
          {theme === "dark" ? <Sun size={17} /> : <Moon size={17} />}
        </button>
        <button
          type="button"
          className="mobile-icon-btn"
          onClick={() => setNewOpen(true)}
          disabled={connection.state !== "connected"}
          title="New session"
        >
          <Plus size={20} />
        </button>
      </header>

      <div className="mobile-scroll">
        {connection.state !== "connected" && (
          <div className="mobile-banner warn">
            <span style={{ flex: 1 }}>
              {connection.state === "connecting"
                ? `Connecting to ${machineName}…`
                : connection.error || `Disconnected from ${machineName}.`}
            </span>
            {connection.state === "disconnected" && (
              <button
                type="button"
                className="mobile-btn subtle"
                style={{ height: 30, padding: "0 10px", fontSize: 12 }}
                onClick={async () => {
                  setError(null);
                  try {
                    await onReconnect();
                  } catch (err) {
                    setError(String(err));
                  }
                }}
              >
                Reconnect
              </button>
            )}
          </div>
        )}

        {error && <div className="mobile-banner error">{error}</div>}

        <div className="mobile-search-bar">
          <Search size={16} color="var(--text-3)" />
          <input
            type="text"
            placeholder="Search sessions…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          {search && (
            <button
              type="button"
              className="mobile-icon-btn"
              style={{ width: 26, height: 26 }}
              onClick={() => setSearch("")}
            >
              <X size={14} />
            </button>
          )}
        </div>

        {loading && sessions.length === 0 ? (
          <div className="mobile-empty">
            <Loader2 size={22} className="spin" />
            <span>Loading sessions…</span>
          </div>
        ) : sessions.length === 0 ? (
          <div className="mobile-empty">
            <span>{search ? "No matching sessions." : "No sessions yet on this machine."}</span>
            {!search && (
              <button
                type="button"
                className="mobile-btn primary"
                onClick={() => setNewOpen(true)}
              >
                <Plus size={16} />
                Start a session
              </button>
            )}
          </div>
        ) : (
          (() => {
            const renderCard = (s: SessionSummary) => {
              const liveStatus = sessionStatuses[s.id];
              const isWaiting =
                liveStatus?.status === "waiting" || (liveStatus?.waiting_count ?? 0) > 0;
              const isWorking =
                liveStatus?.status === "working" || activeIds.has(s.id);
              const title =
                s.title?.trim() ||
                s.human_previews?.[0]?.trim() ||
                s.preview?.trim() ||
                workspaceName(s.workspace) ||
                "Untitled session";
              const preview =
                s.human_previews?.[0]?.trim() && s.title?.trim()
                  ? s.human_previews[0].trim()
                  : s.preview?.trim() !== title
                    ? s.preview?.trim()
                    : "";

              return (
                <button
                  key={s.id}
                  type="button"
                  className="session-card"
                  onClick={() => onOpenSession(s.id)}
                >
                  <div className="session-card-head">
                    <span className="session-card-title">{title}</span>
                    <span className="session-card-time">
                      {formatRelativeTime(s.updated_at)}
                    </span>
                  </div>
                  {preview && <div className="session-card-preview">{preview}</div>}
                  <div className="session-card-foot">
                    <span className="session-chip">
                      <FolderOpen size={11} />
                      {workspaceName(s.workspace)}
                    </span>
                    {s.model && (
                      <span className="session-chip">{shortModelName(s.model)}</span>
                    )}
                    {isWaiting ? (
                      <span className="session-chip waiting">
                        Waiting{liveStatus?.waiting_count ? ` (${liveStatus.waiting_count})` : ""}
                      </span>
                    ) : isWorking ? (
                      <span className="session-chip active">Active</span>
                    ) : null}
                  </div>
                </button>
              );
            };

            if (!groupedSessions) {
              return sessions.map(renderCard);
            }

            return groupedSessions.map((g) => {
              const collapsed = collapsedGroups.has(g.id);
              return (
                <div key={g.id} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                  <button
                    type="button"
                    className="mobile-group-head"
                    onClick={() =>
                      setCollapsedGroups((prev) => {
                        const next = new Set(prev);
                        if (next.has(g.id)) next.delete(g.id);
                        else next.add(g.id);
                        return next;
                      })
                    }
                  >
                    {collapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
                    <span className="mobile-group-label">{g.label}</span>
                    <span className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
                      {g.items.length}
                    </span>
                  </button>
                  {!collapsed && g.items.map(renderCard)}
                </div>
              );
            });
          })()
        )}
      </div>

      {newOpen && (
        <div
          className="mobile-sheet-backdrop"
          onClick={() => !creating && setNewOpen(false)}
        >
          <form
            className="mobile-sheet"
            onClick={(e) => e.stopPropagation()}
            onSubmit={handleCreateSession}
          >
            <div className="mobile-sheet-head">
              <span className="mobile-sheet-title">New Session</span>
              <button
                type="button"
                className="mobile-icon-btn"
                onClick={() => setNewOpen(false)}
              >
                <X size={18} />
              </button>
            </div>
            <div className="mobile-sheet-body">
              <div className="mobile-section-label">Workspace on {machineName}</div>
              <input
                type="text"
                className="mobile-input"
                placeholder="/path/to/repo"
                value={newWorkspace}
                onChange={(e) => setNewWorkspace(e.target.value)}
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
              />

              {bootstrap && bootstrap.workspaces.length > 0 && (
                <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                  {bootstrap.workspaces.slice(0, 10).map((ws) => (
                    <button
                      key={ws}
                      type="button"
                      className={`session-chip ${newWorkspace === ws ? "selected" : ""}`}
                      style={{
                        cursor: "pointer",
                        height: 28,
                        padding: "0 10px",
                      }}
                      onClick={() => setNewWorkspace(ws)}
                    >
                      {workspaceName(ws)}
                    </button>
                  ))}
                </div>
              )}

              <button
                type="submit"
                className="mobile-btn primary"
                disabled={creating || !newWorkspace.trim()}
                style={{ marginTop: 6 }}
              >
                {creating ? (
                  <>
                    <Loader2 size={16} className="spin" />
                    Creating…
                  </>
                ) : (
                  "Start Session"
                )}
              </button>
            </div>
          </form>
        </div>
      )}
      {statsOpen && (
        <div
          className="mobile-sheet-backdrop"
          onClick={() => setStatsOpen(false)}
        >
          <div className="mobile-sheet" onClick={(e) => e.stopPropagation()}>
            <div className="mobile-sheet-head">
              <BarChart3 size={16} color="var(--accent)" />
              <span className="mobile-sheet-title">Usage &amp; Activity</span>
              <button
                type="button"
                className="mobile-icon-btn"
                onClick={() => setStatsOpen(false)}
              >
                <X size={18} />
              </button>
            </div>
            <div className="mobile-sheet-body">
              <div className="mode-segmented" style={{ alignSelf: "flex-start" }}>
                {(
                  [
                    ["7d", 7],
                    ["30d", 30],
                    ["90d", 90],
                    ["All", null],
                  ] as const
                ).map(([label, d]) => (
                  <button
                    key={label}
                    type="button"
                    className={`mode-btn ${statsDays === d ? "active" : ""}`}
                    onClick={() => setStatsDays(d)}
                  >
                    {label}
                  </button>
                ))}
              </div>
              {statsLoading && !stats ? (
                <div className="mobile-empty">
                  <Loader2 size={20} className="spin" />
                </div>
              ) : stats ? (
                (() => {
                  const totalIn =
                    stats.usage.input_tokens +
                    stats.usage.cache_read_input_tokens +
                    stats.usage.cache_creation_input_tokens;
                  const totalTok = totalIn + stats.usage.output_tokens;
                  const cachePct =
                    totalIn > 0
                      ? `${((stats.usage.cache_read_input_tokens / totalIn) * 100).toFixed(1)}%`
                      : "0%";
                  return (
                    <div className="mobile-diag-stack">
                      <div className="mobile-stats-kpis">
                        <div className="mobile-diag-card">
                          <div className="mobile-section-label">Tokens</div>
                          <div className="mono" style={{ fontSize: 18, fontWeight: 700 }}>
                            {formatTokens(totalTok)}
                          </div>
                          <div style={{ fontSize: 11.5, color: "var(--green-text)" }}>
                            {cachePct} cached
                          </div>
                        </div>
                        <div className="mobile-diag-card">
                          <div className="mobile-section-label">Requests</div>
                          <div className="mono" style={{ fontSize: 18, fontWeight: 700 }}>
                            {stats.requests.toLocaleString()}
                          </div>
                          <div className="mono" style={{ fontSize: 11.5, color: "var(--text-3)" }}>
                            Avg{" "}
                            {stats.avg_request_ms != null
                              ? formatDuration(stats.avg_request_ms)
                              : "—"}
                          </div>
                        </div>
                      </div>

                      <div className="mobile-diag-card">
                        <div className="mobile-section-label">Models</div>
                        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                          {stats.models.slice(0, 6).map((m) => (
                            <div
                              key={m.model}
                              className="mono"
                              style={{
                                display: "flex",
                                justifyContent: "space-between",
                                gap: 8,
                                fontSize: 12,
                              }}
                            >
                              <span
                                style={{
                                  color: "var(--text)",
                                  overflow: "hidden",
                                  textOverflow: "ellipsis",
                                  whiteSpace: "nowrap",
                                }}
                              >
                                {shortModelName(m.model)}
                              </span>
                              <span style={{ color: "var(--text-3)", flexShrink: 0 }}>
                                {m.requests} req ·{" "}
                                {m.avg_duration_ms != null
                                  ? formatDuration(m.avg_duration_ms)
                                  : "—"}
                              </span>
                            </div>
                          ))}
                        </div>
                      </div>
                    </div>
                  );
                })()
              ) : null}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
