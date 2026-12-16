import React from "react";
import {
  Activity,
  BarChart3,
  Brain,
  GitBranch,
  MessageSquare,
  Mic,
  Moon,
  Plug,
  Plus,
  Smartphone,
  Sun,
  Terminal,
} from "lucide-react";

interface ActivityBarProps {
  nav: "sessions" | "stats" | "memories";
  sidebarOpen: boolean;
  hasWaitingTabs: boolean;
  gitDirtyCount: number;
  hasWorkspace: boolean;
  runningJobsCount: number;
  hasSession: boolean;
  isLive: boolean;
  voiceListening: boolean;
  voiceSupported: boolean;
  remoteRunning: boolean;
  theme: "light" | "dark";
  onClickSessions: () => void;
  onNewSession: () => void;
  onOpenGit: () => void;
  onOpenJobs: () => void;
  onClickStats: () => void;
  onClickMemories: () => void;
  onOpenVoice: () => void;
  onOpenMcp: () => void;
  onOpenRemote: () => void;
  onOpenDiagnose: () => void;
  onToggleTheme: () => void;
}

export const ActivityBar: React.FC<ActivityBarProps> = ({
  nav,
  sidebarOpen,
  hasWaitingTabs,
  gitDirtyCount,
  hasWorkspace,
  runningJobsCount,
  hasSession,
  isLive,
  voiceListening,
  voiceSupported,
  remoteRunning,
  theme,
  onClickSessions,
  onNewSession,
  onOpenGit,
  onOpenJobs,
  onClickStats,
  onClickMemories,
  onOpenVoice,
  onOpenMcp,
  onOpenRemote,
  onOpenDiagnose,
  onToggleTheme,
}) => {
  const isMac = navigator.platform.toLowerCase().includes("mac");
  const modKey = isMac ? "⌘" : "Ctrl+";
  const sessionsActive = nav === "sessions" && sidebarOpen;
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
              ? `Workspace Changes (${gitDirtyCount} changed) · /diff`
              : "Workspace Changes · /diff"
          }
          aria-label="Workspace Changes"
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
        {voiceSupported && (
          <button
            type="button"
            className={`activity-btn ${voiceListening ? "listening" : ""}`}
            onClick={onOpenVoice}
            title="Local Whisper Voice Setup · /voice (Ctrl+R to dictate)"
            aria-label="Voice Dictation Setup"
          >
            <Mic size={17} strokeWidth={1.75} />
            {voiceListening && <span className="activity-dot danger" />}
          </button>
        )}

        <button
          type="button"
          className="activity-btn"
          onClick={onOpenMcp}
          title="MCP Servers & Config · /mcp"
          aria-label="MCP Servers and Configuration"
        >
          <Plug size={17} strokeWidth={1.75} />
        </button>

        <button
          type="button"
          className="activity-btn"
          onClick={onOpenRemote}
          title={
            remoteRunning
              ? "Remote Control & Phone Pairing (Online) · /pair"
              : "Remote Control & Phone Pairing · /pair"
          }
          aria-label="Remote Control and Phone Pairing"
        >
          <Smartphone size={17} strokeWidth={1.75} />
          {remoteRunning && <span className="activity-dot live" />}
        </button>

        <button
          type="button"
          className="activity-btn"
          disabled={!isLive}
          onClick={onOpenDiagnose}
          title="Session Diagnostics · /diagnose"
          aria-label="Session Diagnostics"
        >
          <Activity size={17} strokeWidth={1.75} />
        </button>

        <button
          type="button"
          className="activity-btn"
          onClick={onToggleTheme}
          title={`Switch to ${theme === "dark" ? "light" : "dark"} mode`}
          aria-label="Toggle theme"
        >
          {theme === "dark" ? (
            <Sun size={17} strokeWidth={1.75} />
          ) : (
            <Moon size={17} strokeWidth={1.75} />
          )}
        </button>
      </div>
    </nav>
  );
};
