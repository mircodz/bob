import React from "react";
import {
  Activity,
  BarChart3,
  Brain,
  GitBranch,
  MessageSquare,
  Plus,
  Settings,
  Terminal,
} from "lucide-react";

interface ActivityBarProps {
  nav: "sessions" | "stats" | "memories" | "diagnostics";
  sidebarOpen: boolean;
  hasWaitingTabs: boolean;
  gitDirtyCount: number;
  hasWorkspace: boolean;
  runningJobsCount: number;
  hasSession: boolean;
  voiceListening: boolean;
  remoteRunning: boolean;
  settingsOpen: boolean;
  onClickSessions: () => void;
  onNewSession: () => void;
  onOpenGit: () => void;
  onOpenJobs: () => void;
  onClickDiagnostics: () => void;
  onClickStats: () => void;
  onClickMemories: () => void;
  onOpenSettings: () => void;
}

export const ActivityBar: React.FC<ActivityBarProps> = ({
  nav,
  sidebarOpen,
  hasWaitingTabs,
  gitDirtyCount,
  hasWorkspace,
  runningJobsCount,
  hasSession,
  voiceListening,
  remoteRunning,
  settingsOpen,
  onClickSessions,
  onNewSession,
  onOpenGit,
  onOpenJobs,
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
          className="activity-btn"
          disabled={!hasWorkspace}
          onClick={onOpenGit}
          title={
            gitDirtyCount > 0
              ? `Workspace Files & Changes (${gitDirtyCount} changed) · /diff`
              : "Workspace Files & Changes · /diff"
          }
          aria-label="Workspace Files & Changes"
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
          className="activity-btn"
          disabled={!hasSession}
          onClick={onOpenJobs}
          title={
            runningJobsCount > 0
              ? `Session Jobs (${runningJobsCount} running) · /jobs`
              : "Session Jobs · /jobs"
          }
          aria-label="Session Jobs"
        >
          <Terminal size={18} strokeWidth={1.75} />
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
