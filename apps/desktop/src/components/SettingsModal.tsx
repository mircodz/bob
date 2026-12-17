import React, { useEffect, useState } from "react";
import {
  Activity,
  Check,
  Copy,
  Database,
  KeyRound,
  Keyboard,
  Mic,
  Moon,
  Plug,
  Settings,
  SlidersHorizontal,
  Smartphone,
  Sun,
  X,
} from "lucide-react";
import { type RemoteStatusDto } from "../api/tauri";
import type {
  ProviderAuthStatusDto,
  VoiceInstallProgressDto,
  VoiceStatusDto,
} from "../types/bob";
import { McpModal } from "./McpModal";
import { ProvidersPanel } from "./ProvidersPanel";
import { RemoteModal } from "./RemoteModal";
import { SessionDiagnosticsView } from "./SessionDiagnosticsView";
import { VoiceModal } from "./VoiceModal";

export type SettingsTab = "general" | "providers" | "mcp" | "voice" | "remote" | "diagnostics";

interface SettingsModalProps {
  initialTab?: SettingsTab;
  theme: "light" | "dark";
  onSetTheme: (theme: "light" | "dark") => void;
  databasePath?: string | null;
  workspace?: string | null;
  sessionId?: string | null;
  sessionTitle?: string | null;
  threadId?: string | null;
  isLive: boolean;
  onOpenFullDiagnostics?: () => void;
  voiceStatus: VoiceStatusDto | null;
  voiceInstallProgress: VoiceInstallProgressDto | null;
  voiceListening: boolean;
  voiceSupported: boolean;
  onVoiceStatusChange: (status: VoiceStatusDto) => void;
  remoteRunning: boolean;
  onRemoteStatusChange: (status: RemoteStatusDto) => void;
  authStatus: ProviderAuthStatusDto | null;
  onAuthStatusChange: (status: ProviderAuthStatusDto) => void;
  onClose: () => void;
}

function formatHomePath(path?: string | null): string {
  if (!path) return "~/.bob/sessions.sqlite";
  return path.replace(/^(?:\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)/, "~");
}

export const SettingsModal: React.FC<SettingsModalProps> = ({
  initialTab = "general",
  theme,
  onSetTheme,
  databasePath,
  workspace,
  sessionId,
  sessionTitle,
  threadId,
  onOpenFullDiagnostics,
  voiceStatus,
  voiceInstallProgress,
  voiceListening,
  voiceSupported,
  onVoiceStatusChange,
  remoteRunning,
  onRemoteStatusChange,
  authStatus,
  onAuthStatusChange,
  onClose,
}) => {
  const [tab, setTab] = useState<SettingsTab>(
    initialTab === "voice" && !voiceSupported ? "general" : initialTab
  );
  const [copiedDb, setCopiedDb] = useState(false);

  const isMac = navigator.platform.toLowerCase().includes("mac");
  const mod = isMac ? "⌘" : "Ctrl+";

  useEffect(() => {
    setTab(initialTab === "voice" && !voiceSupported ? "general" : initialTab);
  }, [initialTab, voiceSupported]);

  const handleCopyDb = () => {
    const raw = databasePath || "~/.bob/sessions.sqlite";
    navigator.clipboard
      ?.writeText(raw)
      .then(() => {
        setCopiedDb(true);
        window.setTimeout(() => setCopiedDb(false), 1400);
      })
      .catch(() => {});
  };

  const navItems: Array<{
    id: SettingsTab;
    label: string;
    icon: React.ReactNode;
    dot?: "live" | "danger";
  }> = [
    { id: "general", label: "General", icon: <SlidersHorizontal size={14} /> },
    {
      id: "providers",
      label: "Providers",
      icon: <KeyRound size={14} />,
      dot: authStatus && !authStatus.has_any_auth ? "danger" : undefined,
    },
    { id: "mcp", label: "MCP & Config", icon: <Plug size={14} /> },
    ...(voiceSupported
      ? [
          {
            id: "voice" as const,
            label: "Voice",
            icon: <Mic size={14} />,
            dot: voiceListening ? ("danger" as const) : undefined,
          },
        ]
      : []),
    {
      id: "remote",
      label: "Remote Control",
      icon: <Smartphone size={14} />,
      dot: remoteRunning ? "live" : undefined,
    },
    { id: "diagnostics", label: "Diagnostics", icon: <Activity size={14} /> },
  ];

  const shortcuts: Array<[string, string]> = [
    [`${mod},`, "Open Settings"],
    [`${mod}K`, "Command Palette"],
    [`${mod}N`, "New Session"],
    [`${mod}B`, "Toggle Sessions Sidebar"],
    [`${mod}F`, "Find in Thread"],
    ["Ctrl+T", "Toggle Agents Sidebar"],
    ["Ctrl+R", "Start / Stop Voice Dictation"],
    [isMac ? "⌘↵ / ⌥↵" : "Ctrl+↵ / Alt+↵", "Steer Model Immediately"],
    ["Esc", "Close Overlay / Stop Active Turn"],
  ];

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="settings-modal"
        role="dialog"
        aria-modal="true"
        aria-label="Settings"
        onClick={(e) => e.stopPropagation()}
      >
        <aside className="settings-nav" aria-label="Settings categories">
          <div className="settings-nav-head">
            <Settings size={14} color="var(--text-2)" />
            <span>Settings</span>
          </div>
          <div className="settings-nav-list">
            {navItems.map((item) => (
              <button
                key={item.id}
                type="button"
                className={`settings-nav-item ${tab === item.id ? "active" : ""}`}
                onClick={() => setTab(item.id)}
              >
                <span className="settings-nav-icon">{item.icon}</span>
                <span className="settings-nav-label">{item.label}</span>
                {item.dot && <span className={`settings-nav-dot ${item.dot}`} />}
              </button>
            ))}
          </div>
        </aside>

        <div className="settings-body">
          <button
            type="button"
            className="btn-ghost settings-close-btn"
            onClick={onClose}
            title="Close Settings (Esc)"
            aria-label="Close Settings"
          >
            <X size={15} />
          </button>

          <div className="settings-scroll">
            {tab === "general" && (
              <div className="settings-panel-stack">
                <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <SlidersHorizontal size={15} color="var(--accent)" />
                  General
                </h2>

                <div className="settings-section">
                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Appearance</div>
                      <div className="settings-row-desc">
                        Choose between Studio Slate (dark) and Studio Fog (light).
                      </div>
                    </div>
                    <div className="settings-seg" role="radiogroup" aria-label="Theme">
                      <button
                        type="button"
                        role="radio"
                        aria-checked={theme === "dark"}
                        className={`settings-seg-btn ${theme === "dark" ? "active" : ""}`}
                        onClick={() => onSetTheme("dark")}
                      >
                        <Moon size={12} />
                        Dark
                      </button>
                      <button
                        type="button"
                        role="radio"
                        aria-checked={theme === "light"}
                        className={`settings-seg-btn ${theme === "light" ? "active" : ""}`}
                        onClick={() => onSetTheme("light")}
                      >
                        <Sun size={12} />
                        Light
                      </button>
                    </div>
                  </div>
                </div>

                <div className="settings-section">
                  <div className="settings-section-title">
                    <Database size={13} />
                    <span>Storage</span>
                  </div>
                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Sessions Database</div>
                      <div
                        className="settings-row-desc mono"
                        style={{ wordBreak: "break-all" }}
                        title={databasePath ?? undefined}
                      >
                        {formatHomePath(databasePath)}
                      </div>
                    </div>
                    <button
                      type="button"
                      className="btn-secondary"
                      style={{ height: 27, fontSize: 11.5 }}
                      onClick={handleCopyDb}
                    >
                      {copiedDb ? <Check size={12} /> : <Copy size={12} />}
                      {copiedDb ? "Copied" : "Copy path"}
                    </button>
                  </div>
                </div>

                <div className="settings-section">
                  <div className="settings-section-title">
                    <Keyboard size={13} />
                    <span>Keyboard Shortcuts</span>
                  </div>
                  <div className="settings-shortcuts-list">
                    {shortcuts.map(([keys, desc]) => (
                      <div key={desc} className="settings-shortcut-row">
                        <span className="settings-shortcut-desc">{desc}</span>
                        <kbd className="kbd-chip mono">{keys}</kbd>
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            )}

            {tab === "providers" && (
              <ProvidersPanel
                status={authStatus}
                onStatusChange={onAuthStatusChange}
              />
            )}

            {tab === "mcp" && (
              <McpModal
                workspace={workspace}
                sessionId={sessionId}
                embedded
              />
            )}

            {tab === "voice" && (
              <VoiceModal
                status={voiceStatus}
                progress={voiceInstallProgress}
                workspace={workspace}
                onStatusChange={onVoiceStatusChange}
                embedded
              />
            )}

            {tab === "remote" && (
              <RemoteModal
                onStatusChange={onRemoteStatusChange}
                embedded
              />
            )}

            {tab === "diagnostics" && (
              <SessionDiagnosticsView
                sessionId={sessionId ?? null}
                sessionTitle={sessionTitle}
                initialThreadId={threadId}
                embedded
                onExpandFull={
                  sessionId && onOpenFullDiagnostics
                    ? () => {
                        onClose();
                        onOpenFullDiagnostics();
                      }
                    : undefined
                }
              />
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
