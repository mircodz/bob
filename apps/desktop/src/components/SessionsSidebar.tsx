import React, { useEffect, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  GitBranch,
  Laptop,
  Loader2,
  Plus,
  RefreshCw,
  Search,
  Server,
  X,
} from "lucide-react";
import type { MachineStatusDto } from "../api/tauri";
import type { WorkspaceGroupDto } from "../types/bob";
import { formatRelativeTime } from "../utils/format";
import type { GroupedWorkspaceSessions } from "../utils/storage";
import type { OpenTab } from "./TabBar";

interface SessionsSidebarProps {
  machines: MachineStatusDto[];
  activeHostId: string;
  switchingHost: boolean;
  onSelectHost: (hostId: string) => void;
  onManageMachines: () => void;
  groupedSessions: GroupedWorkspaceSessions[];
  workspaceGroups: Record<string, WorkspaceGroupDto>;
  openTabs: OpenTab[];
  activeIds: Set<string>;
  openedSessionId: string | undefined;
  collapsedWorkspaces: Set<string>;
  search: string;
  loadingSessions: boolean;
  nextBefore: number | null;
  resizingSidebar: boolean;
  onSearchChange: (value: string) => void;
  onNewSession: () => void;
  onRefresh: () => void;
  onLoadMore: (appendBefore: number) => void;
  onToggleWorkspaceGroup: (groupKey: string) => void;
  onOpenSession: (sessionId: string) => void;
  onStartResize: (e: React.MouseEvent) => void;
  onResetWidth: () => void;
}

export const SessionsSidebar: React.FC<SessionsSidebarProps> = ({
  machines,
  activeHostId,
  switchingHost,
  onSelectHost,
  onManageMachines,
  groupedSessions,
  workspaceGroups,
  openTabs,
  activeIds,
  openedSessionId,
  collapsedWorkspaces,
  search,
  loadingSessions,
  nextBefore,
  resizingSidebar,
  onSearchChange,
  onNewSession,
  onRefresh,
  onLoadMore,
  onToggleWorkspaceGroup,
  onOpenSession,
  onStartResize,
  onResetWidth,
}) => {
  const [menuOpen, setMenuOpen] = useState(false);
  const switcherRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!menuOpen) return;
    const onDocDown = (e: MouseEvent) => {
      if (switcherRef.current && !switcherRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocDown);
    return () => document.removeEventListener("mousedown", onDocDown);
  }, [menuOpen]);

  const activeMachine =
    activeHostId === "local"
      ? null
      : machines.find((m) => m.id === activeHostId) ?? null;
  const activeLabel = activeMachine ? activeMachine.name : "Local";
  const activeDotClass = activeMachine ? activeMachine.state : "local";

  return (
    <aside className="left-rail">
      <div className="rail-head">
        <span className="rail-head-title">Sessions</span>
        <div style={{ display: "flex", alignItems: "center", gap: 2 }}>
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 26, width: 26, padding: 0 }}
            title="New session"
            onClick={onNewSession}
          >
            <Plus size={14} />
          </button>
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 26, width: 26, padding: 0 }}
            title="Refresh sessions"
            onClick={onRefresh}
          >
            <RefreshCw size={12} className={loadingSessions ? "spin" : ""} />
          </button>
        </div>
      </div>

      <div className="machine-switcher-wrap" ref={switcherRef}>
        <button
          type="button"
          className="machine-switcher-btn"
          aria-expanded={menuOpen}
          title={
            activeMachine
              ? `Remote machine: ${activeMachine.name} (${activeMachine.state})`
              : "Local machine"
          }
          onClick={() => setMenuOpen((v) => !v)}
        >
          <span className="machine-switcher-btn-left">
            {switchingHost ? (
              <Loader2 size={12} className="spin" />
            ) : (
              <span className={`machine-dot ${activeDotClass}`} />
            )}
            {activeMachine ? (
              <Server size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
            ) : (
              <Laptop size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
            )}
            <span className="machine-switcher-name">{activeLabel}</span>
          </span>
          <ChevronDown size={13} color="var(--text-3)" />
        </button>

        {menuOpen && (
          <div className="machine-switcher-menu" role="menu" aria-label="Target machine">
            <button
              type="button"
              role="menuitemradio"
              aria-checked={activeHostId === "local"}
              className={`machine-switcher-item ${activeHostId === "local" ? "active" : ""}`}
              onClick={() => {
                setMenuOpen(false);
                onSelectHost("local");
              }}
            >
              <span className="machine-switcher-item-left">
                <span className="machine-dot local" />
                <Laptop size={13} color="var(--text-2)" />
                <span>Local</span>
              </span>
              {activeHostId === "local" ? (
                <Check size={12} color="var(--accent-text)" />
              ) : (
                <span className="machine-switcher-meta">this device</span>
              )}
            </button>

            {machines.map((m) => {
              const selected = activeHostId === m.id;
              return (
                <button
                  key={m.id}
                  type="button"
                  role="menuitemradio"
                  aria-checked={selected}
                  className={`machine-switcher-item ${selected ? "active" : ""}`}
                  title={m.error || `${m.name} (${m.state})`}
                  onClick={() => {
                    setMenuOpen(false);
                    onSelectHost(m.id);
                  }}
                >
                  <span className="machine-switcher-item-left">
                    <span className={`machine-dot ${m.state}`} />
                    <Server size={13} color="var(--text-2)" />
                    <span className="machine-switcher-name">{m.name}</span>
                  </span>
                  {selected ? (
                    <Check size={12} color="var(--accent-text)" />
                  ) : (
                    <span className="machine-switcher-meta mono">{m.state}</span>
                  )}
                </button>
              );
            })}

            <div className="machine-switcher-divider" />
            <button
              type="button"
              role="menuitem"
              className="machine-switcher-item"
              onClick={() => {
                setMenuOpen(false);
                onManageMachines();
              }}
            >
              <span className="machine-switcher-item-left">
                <Plus size={13} color="var(--accent-text)" />
                <span style={{ color: "var(--accent-text)", fontWeight: 560 }}>
                  Connect remote machine…
                </span>
              </span>
            </button>
          </div>
        )}
      </div>

      <div className="rail-search-wrap">
        <div className="search-box">
          <Search size={14} />
          <input
            type="text"
            className="search-input"
            placeholder={
              activeMachine
                ? `Search ${activeMachine.name} sessions…`
                : "Search sessions…"
            }
            value={search}
            onChange={(e) => onSearchChange(e.target.value)}
          />
          {search && (
            <button
              type="button"
              className="search-clear-btn"
              onClick={() => onSearchChange("")}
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
            onLoadMore(nextBefore);
          }
        }}
      >
        {groupedSessions.map((group) => {
          const isSearching = search.trim().length > 0;
          const collapsed = !isSearching && collapsedWorkspaces.has(group.key);
          return (
            <div key={group.key} className="session-group">
              <button
                type="button"
                className="session-group-head"
                onClick={() => onToggleWorkspaceGroup(group.key)}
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
                      <span
                        className="live-dot"
                        title="Active in another bob process"
                      />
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
                    const selected = openedSessionId === s.id;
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
                        onClick={() => onOpenSession(s.id)}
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
            onClick={() => onLoadMore(nextBefore)}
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
      </div>

      <div
        className={`rail-resize-handle ${resizingSidebar ? "dragging" : ""}`}
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize sessions sidebar"
        title="Drag to resize · double-click to reset"
        onMouseDown={onStartResize}
        onDoubleClick={onResetWidth}
      />
    </aside>
  );
};
