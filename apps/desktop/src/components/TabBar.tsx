import React from "react";
import { Command, Eye, PanelRight, Plus, X } from "lucide-react";
import type { SessionTabStatus } from "../types/bob";
import { workspaceName } from "../utils/format";

export interface OpenTab {
  sessionId: string;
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
  const modKey = isMac ? "⌘" : "Ctrl+";

  return (
    <header
      className={`window-titlebar ${isMac ? "mac-inset" : ""}`}
      data-tauri-drag-region="deep"
    >
      <div className="tab-strip" role="tablist" aria-label="Open sessions">
        {tabs.map((tab, index) => {
          const active = tab.sessionId === activeTabId;
          const label = tab.title || "Untitled session";
          const ws = workspaceName(tab.workspace);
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
              aria-selected={active}
              className={`session-tab ${active ? "active" : ""} ${tab.unread && !active ? "unread" : ""}`}
              title={`${label} · ${ws} · ${statusTitle}${shortcutHint}`}
              onClick={() => onSelectTab(tab.sessionId)}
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
            title="Toggle Agents sidebar (Ctrl+T)"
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
      </div>
    </header>
  );
};
