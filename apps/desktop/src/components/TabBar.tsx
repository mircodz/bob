import React, { useEffect, useState } from "react";
import { Command, Eye, PanelRight, Plus, X } from "lucide-react";
import { api } from "../api/tauri";
import type { SessionTabStatus } from "../types/bob";
import { workspaceName } from "../utils/format";

export interface OpenTab {
  sessionId: string;
  hostId?: string;
  hostName?: string;
  title: string;
  workspace: string;
  mode: "live" | "read_only" | "connecting";
  status: SessionTabStatus;
  waitingCount: number;
  unread: boolean;
}

interface TabBarProps {
  tabs: OpenTab[];
  activeTabId: string | null;
  agentsOpen: boolean;
  showAgentsToggle: boolean;
  activeAgentsCount: number;
  waitingAgentsCount: number;
  onToggleAgents: () => void;
  onOpenPalette: () => void;
  onSelectTab: (sessionId: string) => void;
  onCloseTab: (sessionId: string) => void;
  onNewTab: () => void;
}

export const TabBar: React.FC<TabBarProps> = ({
  tabs,
  activeTabId,
  agentsOpen,
  showAgentsToggle,
  activeAgentsCount,
  waitingAgentsCount,
  onToggleAgents,
  onOpenPalette,
  onSelectTab,
  onCloseTab,
  onNewTab,
}) => {
  const isMac = navigator.platform.toLowerCase().includes("mac");
  const isWindows =
    !isMac &&
    (navigator.userAgent.toLowerCase().includes("windows") ||
      navigator.platform.toLowerCase().startsWith("win"));
  const modKey = isMac ? "⌘" : "Ctrl+";
  const [isMaximized, setIsMaximized] = useState(false);

  useEffect(() => {
    if (!isWindows) return;
    let alive = true;
    const sync = () => {
      void api
        .windowIsMaximized()
        .then((val) => {
          if (alive) setIsMaximized(val);
        })
        .catch(() => {});
    };
    sync();
    window.addEventListener("resize", sync);
    return () => {
      alive = false;
      window.removeEventListener("resize", sync);
    };
  }, [isWindows]);

  return (
    <header
      className={`window-titlebar ${isMac ? "mac-inset" : ""} ${isWindows ? "win-chrome" : ""}`}
      data-tauri-drag-region="deep"
    >
      <div className="tab-strip" role="tablist" aria-label="Open sessions">
        {tabs.map((tab, index) => {
          const active = tab.sessionId === activeTabId;
          const label = tab.title || "Untitled session";
          const ws = workspaceName(tab.workspace);
          const isRemote = Boolean(tab.hostId && tab.hostId !== "local");
          const hostPrefix = isRemote ? `[${tab.hostName || "remote"}] ` : "";
          const shortcutHint = index < 9 ? ` (${modKey}${index + 1})` : "";
          const statusTitle =
            tab.status === "working"
              ? "Working"
              : tab.status === "waiting"
                ? `Waiting for input (${tab.waitingCount})`
                : tab.status === "failed"
                  ? "Failed"
                  : tab.mode === "read_only"
                    ? "Read-only Live Inspect"
                    : "Idle";

          return (
            <div
              key={tab.sessionId}
              role="tab"
              tabIndex={0}
              aria-selected={active}
              className={`session-tab ${active ? "active" : ""} ${tab.unread && !active ? "unread" : ""}`}
              title={`${hostPrefix}${label} · ${ws} · ${statusTitle}${shortcutHint}`}
              onClick={() => onSelectTab(tab.sessionId)}
              onKeyDown={(e) => {
                if (e.target !== e.currentTarget) return;
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onSelectTab(tab.sessionId);
                }
              }}
              onMouseDown={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  onCloseTab(tab.sessionId);
                }
              }}
            >
              {tab.mode === "read_only" ? (
                <Eye size={11} color="var(--amber)" style={{ flexShrink: 0 }} />
              ) : (
                <span
                  className={`tab-status-dot ${
                    tab.status === "working"
                      ? "working"
                      : tab.status === "waiting"
                        ? "waiting"
                        : tab.status === "failed"
                          ? "failed"
                          : tab.unread && !active
                            ? "unread"
                            : "idle"
                  }`}
                />
              )}

              {isRemote && (
                <span className="tab-host-badge mono" title={`Remote machine: ${tab.hostName || tab.hostId}`}>
                  {tab.hostName || "remote"}
                </span>
              )}

              <span className="tab-title">{label}</span>

              {tab.waitingCount > 0 && !active && (
                <span className="tab-waiting-badge mono">{tab.waitingCount}</span>
              )}

              <button
                type="button"
                className="tab-close-btn"
                title={`Close tab (${modKey}W)`}
                aria-label={`Close ${label}`}
                onClick={(e) => {
                  e.stopPropagation();
                  onCloseTab(tab.sessionId);
                }}
              >
                <X size={11} />
              </button>
            </div>
          );
        })}

        <button
          type="button"
          className="tab-new-btn"
          onClick={onNewTab}
          title={`New session tab (${modKey}N)`}
          aria-label="New session tab"
        >
          <Plus size={13} />
        </button>
      </div>

      <div className="tab-bar-drag-spacer" data-tauri-drag-region />

      <div className="titlebar-right">
        <button
          type="button"
          className="btn-ghost titlebar-kbd-btn"
          onClick={onOpenPalette}
          title={`Command Palette (${modKey}K)`}
        >
          <Command size={12} />
          <span className="mono">{isMac ? "⌘K" : "Ctrl+K"}</span>
        </button>

        {showAgentsToggle && (
          <button
            type="button"
            className={`btn-ghost titlebar-agents-btn ${agentsOpen ? "active" : ""}`}
            onClick={onToggleAgents}
            title="Toggle side panel (Ctrl+T)"
          >
            <PanelRight size={14} />
            {(activeAgentsCount > 0 || waitingAgentsCount > 0) && (
              <span
                className={`badge ${
                  waitingAgentsCount > 0 ? "badge-readonly" : "badge-accent"
                }`}
                style={{ height: 16, padding: "0 5px", fontSize: 10 }}
              >
                {waitingAgentsCount > 0
                  ? `${waitingAgentsCount} waiting`
                  : activeAgentsCount}
              </span>
            )}
          </button>
        )}

        {isWindows && (
          <div className="win-window-controls" data-tauri-drag-region="false">
            <button
              type="button"
              className="win-caption-btn"
              title="Minimize"
              aria-label="Minimize window"
              onClick={() => void api.windowMinimize().catch(() => {})}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                <path d="M1 5.5h8" stroke="currentColor" strokeWidth="1" />
              </svg>
            </button>
            <button
              type="button"
              className="win-caption-btn"
              title={isMaximized ? "Restore" : "Maximize"}
              aria-label={isMaximized ? "Restore window" : "Maximize window"}
              onClick={() =>
                void api
                  .windowToggleMaximize()
                  .then((val) => setIsMaximized(val))
                  .catch(() => {})
              }
            >
              {isMaximized ? (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <path
                    d="M3 1.5h5.5V7M1.5 3.5H7v5H1.5z"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1"
                  />
                </svg>
              ) : (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <rect
                    x="1.5"
                    y="1.5"
                    width="7"
                    height="7"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1"
                  />
                </svg>
              )}
            </button>
            <button
              type="button"
              className="win-caption-btn close"
              title="Close"
              aria-label="Close window"
              onClick={() => void api.windowClose().catch(() => {})}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                <path
                  d="M1.5 1.5l7 7M8.5 1.5l-7 7"
                  stroke="currentColor"
                  strokeWidth="1.05"
                />
              </svg>
            </button>
          </div>
        )}
      </div>
    </header>
  );
};
