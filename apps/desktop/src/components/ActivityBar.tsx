import React from "react";
import {
  Activity,
  BarChart3,
  Brain,
  FolderTree,
  GitBranch,
  Layers,
  MessageSquare,
  Plus,
  Settings,
  Terminal,
  Users,
} from "lucide-react";
import { workbenchShortcuts } from "../utils/workbenchShortcuts";
import type { WorkbenchKind } from "./RightWorkbench";

interface ActivityBarProps {
  nav: "sessions" | "stats" | "memories" | "diagnostics";
  sidebarOpen: boolean;
  activeWorkbenchKind: WorkbenchKind | null;
  hasWaitingTabs: boolean;
  activeAgentsCount: number;
  waitingAgentsCount: number;
  gitDirtyCount: number;
  hasWorkspace: boolean;
  runningJobsCount: number;
  hasSession: boolean;
  voiceListening: boolean;
  remoteRunning: boolean;
  settingsOpen: boolean;
  onClickSessions: () => void;
  onNewSession: () => void;
  onToggleWorkbench: (kind: WorkbenchKind) => void;
  onClickDiagnostics: () => void;
  onClickStats: () => void;
  onClickMemories: () => void;
  onOpenSettings: () => void;
}

export const ActivityBar: React.FC<ActivityBarProps> = ({
  nav,
  sidebarOpen,
  activeWorkbenchKind,
  hasWaitingTabs,
  activeAgentsCount,
  waitingAgentsCount,
  gitDirtyCount,
  hasWorkspace,
  runningJobsCount,
  hasSession,
  voiceListening,
  remoteRunning,
  settingsOpen,
  onClickSessions,
  onNewSession,
  onToggleWorkbench,
  onClickDiagnostics,
  onClickStats,
  onClickMemories,
  onOpenSettings,
}) => {
  const isMac = navigator.platform.toLowerCase().includes("mac");
  const modKey = isMac ? "⌘" : "Ctrl+";
  const sessionsActive = nav === "sessions" && sidebarOpen;
  const diagnosticsActive = nav === "diagnostics";
  const statsActive = nav === "stats";
  const memoriesActive = nav === "memories";

  return (
    <nav className="activity-bar" aria-label="Primary navigation">
      <div className="activity-group">
        <button
          type="button"
          className={`activity-btn ${sessionsActive ? "active" : ""}`}
          onClick={onClickSessions}
          title={`${sessionsActive ? "Hide" : "Show"} Sessions (${modKey}B)`}
          aria-label="Sessions"
        >
          <MessageSquare size={18} strokeWidth={1.75} />
          {hasWaitingTabs && <span className="activity-dot warn" />}
        </button>

        <button
          type="button"
          className="activity-btn"
          onClick={onNewSession}
          title={`New Session (${modKey}N)`}
          aria-label="New Session"
        >
          <Plus size={18} strokeWidth={1.8} />
        </button>

        <button
          type="button"
          className={`activity-btn ${activeWorkbenchKind === "agents" ? "active" : ""}`}
          disabled={!hasSession}
          onClick={() => onToggleWorkbench("agents")}
          title={
            waitingAgentsCount > 0
              ? `Agents (${waitingAgentsCount} waiting) · Ctrl+T`
              : activeAgentsCount > 0
                ? `Agents (${activeAgentsCount} active) · Ctrl+T`
                : "Agents · Ctrl+T"
          }
          aria-label="Agents"
        >
          <Users size={18} strokeWidth={1.75} />
          {waitingAgentsCount > 0 ? (
            <span className="activity-dot warn" />
          ) : activeAgentsCount > 0 ? (
            <span className="activity-dot live" />
          ) : null}
        </button>

        <button
          type="button"
          className={`activity-btn ${activeWorkbenchKind === "files" ? "active" : ""}`}
          disabled={!hasWorkspace}
          onClick={() => onToggleWorkbench("files")}
          title={`Workspace Files · ${workbenchShortcuts.files}`}
          aria-label="Workspace Files"
        >
          <FolderTree size={18} strokeWidth={1.75} />
        </button>

        <button
          type="button"
          className={`activity-btn ${activeWorkbenchKind === "diffs" ? "active" : ""}`}
          disabled={!hasWorkspace}
          onClick={() => onToggleWorkbench("diffs")}
          title={
            gitDirtyCount > 0
              ? `Git Changes (${gitDirtyCount} changed) · ${workbenchShortcuts.diffs} · /diff`
              : `Git Changes · ${workbenchShortcuts.diffs} · /diff`
          }
          aria-label="Git Changes"
        >
          <GitBranch size={18} strokeWidth={1.75} />
          {gitDirtyCount > 0 && (
            <span className="activity-badge mono">
              {gitDirtyCount > 99 ? "99+" : gitDirtyCount}
            </span>
          )}
        </button>

        <button
          type="button"
          className={`activity-btn ${activeWorkbenchKind === "terminal" ? "active" : ""}`}
          disabled={!hasWorkspace}
          onClick={() => onToggleWorkbench("terminal")}
          title={`Terminal · ${workbenchShortcuts.terminal}`}
          aria-label="Terminal"
        >
          <Terminal size={18} strokeWidth={1.75} />
        </button>

        <button
          type="button"
          className={`activity-btn ${activeWorkbenchKind === "jobs" ? "active" : ""}`}
          disabled={!hasSession}
          onClick={() => onToggleWorkbench("jobs")}
          title={
            runningJobsCount > 0
              ? `Session Jobs (${runningJobsCount} running) · /jobs`
              : "Session Jobs · /jobs"
          }
          aria-label="Session Jobs"
        >
          <Layers size={18} strokeWidth={1.75} />
          {runningJobsCount > 0 && <span className="activity-dot live" />}
        </button>

        <button
          type="button"
          className={`activity-btn ${diagnosticsActive ? "active" : ""}`}
          disabled={!hasSession}
          onClick={onClickDiagnostics}
          title="Session Diagnostics · /diagnose"
          aria-label="Session Diagnostics"
        >
          <Activity size={18} strokeWidth={1.75} />
        </button>

        <button
          type="button"
          className={`activity-btn ${statsActive ? "active" : ""}`}
          onClick={onClickStats}
          title="Usage & Telemetry · /stats"
          aria-label="Usage & Telemetry"
        >
          <BarChart3 size={18} strokeWidth={1.75} />
        </button>

        <button
          type="button"
          className={`activity-btn ${memoriesActive ? "active" : ""}`}
          onClick={onClickMemories}
          title="Memories · /memory"
          aria-label="Memories"
        >
          <Brain size={18} strokeWidth={1.75} />
        </button>
      </div>

      <div className="activity-group">
        <button
          type="button"
          className={`activity-btn ${settingsOpen ? "active" : ""} ${
            voiceListening ? "listening" : ""
          }`}
          onClick={onOpenSettings}
          title={`Settings (${modKey},)`}
          aria-label="Settings"
        >
          <Settings size={17} strokeWidth={1.75} />
          {voiceListening ? (
            <span className="activity-dot danger" />
          ) : remoteRunning ? (
            <span className="activity-dot live" />
          ) : null}
        </button>
      </div>
    </nav>
  );
};
