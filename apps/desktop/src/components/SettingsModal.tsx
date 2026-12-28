import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  Bell,
  Check,
  Code2,
  Copy,
  Database,
  ExternalLink,
  KeyRound,
  Keyboard,
  Mic,
  Plug,
  Settings,
  SlidersHorizontal,
  Smartphone,
  X,
} from "lucide-react";
import {
  api,
  type LspServerHealthDto,
  type MachineStatusDto,
  type NotificationStatus,
  type RemoteStatusDto,
  type StorageStats,
} from "../api/tauri";
import type {
  ProviderAuthStatusDto,
  VoiceInstallProgressDto,
  VoiceStatusDto,
} from "../types/bob";
import {
  readNotificationPreferences,
  writeNotificationPreferences,
  type NotificationPreferences,
} from "../utils/storage";
import { formatBytes } from "../utils/format";
import { workbenchShortcuts } from "../utils/workbenchShortcuts";
import { LspModal } from "./LspModal";
import { McpModal } from "./McpModal";
import { ProvidersPanel } from "./ProvidersPanel";
import { RemoteModal } from "./RemoteModal";
import { VoiceModal } from "./VoiceModal";
import { ThemePicker } from "@bob/ui/components/ThemePicker";
import type { ThemeId } from "@bob/ui/utils/themes";

export type SettingsTab = "general" | "providers" | "mcp" | "lsp" | "voice" | "remote";

interface SettingsModalProps {
  initialTab?: SettingsTab;
  theme: ThemeId;
  onSetTheme: (theme: ThemeId) => void;
  databasePath?: string | null;
  databaseHostId?: string | null;
  workspace?: string | null;
  sessionId?: string | null;
  lspServers?: LspServerHealthDto[];
  voiceStatus: VoiceStatusDto | null;
  voiceInstallProgress: VoiceInstallProgressDto | null;
  voiceListening: boolean;
  voiceSupported: boolean;
  onVoiceStatusChange: (status: VoiceStatusDto) => void;
  remoteRunning: boolean;
  onRemoteStatusChange: (status: RemoteStatusDto) => void;
  machines: MachineStatusDto[];
  activeHostId: string;
  onSelectMachine: (hostId: string) => void;
  onRefreshMachines: () => Promise<void> | void;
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
  databaseHostId,
  workspace,
  sessionId,
  lspServers = [],
  voiceStatus,
  voiceInstallProgress,
  voiceListening,
  voiceSupported,
  onVoiceStatusChange,
  remoteRunning,
  onRemoteStatusChange,
  machines,
  activeHostId,
  onSelectMachine,
  onRefreshMachines,
  authStatus,
  onAuthStatusChange,
  onClose,
}) => {
  const [tab, setTab] = useState<SettingsTab>(
    initialTab === "voice" && !voiceSupported ? "general" : initialTab
  );
  const [copiedDb, setCopiedDb] = useState(false);
  const [storage, setStorage] = useState<StorageStats | "unavailable" | null>(null);
  const [notifPrefs, setNotifPrefs] = useState<NotificationPreferences>(() =>
    readNotificationPreferences()
  );
  const [notifStatus, setNotifStatus] = useState<NotificationStatus | null>(null);
  const [testingNotif, setTestingNotif] = useState(false);
  const [testNotifSent, setTestNotifSent] = useState(false);

  const isMac = navigator.platform.toLowerCase().includes("mac");
  const mod = isMac ? "⌘" : "Ctrl+";

  useEffect(() => {
    setTab(initialTab === "voice" && !voiceSupported ? "general" : initialTab);
  }, [initialTab, voiceSupported]);

  const loadNotifStatus = useCallback(() => {
    api
      .getNotificationStatus()
      .then((status) => setNotifStatus(status))
      .catch(() => setNotifStatus(null));
  }, []);

  useEffect(() => {
    if (tab !== "general") return;
    loadNotifStatus();
  }, [loadNotifStatus, tab]);

  useEffect(() => {
    if (tab !== "general") return;
    let cancelled = false;
    setStorage(null);
    api.getStorageStats(databaseHostId).then(
      stats => { if (!cancelled) setStorage(stats); },
      () => { if (!cancelled) setStorage("unavailable"); }
    );
    return () => { cancelled = true; };
  }, [tab, databaseHostId]);

  const updateNotifPref = useCallback(
    <K extends keyof NotificationPreferences>(
      key: K,
      value: NotificationPreferences[K]
    ) => {
      setNotifPrefs((prev) => {
        const next = { ...prev, [key]: value };
        writeNotificationPreferences(next);
        return next;
      });
    },
    []
  );

  const handleTestNotification = useCallback(() => {
    setTestingNotif(true);
    setTestNotifSent(false);
    api
      .sendNotification("bob · Test notification", "Desktop notifications are working.", {
        urgent: false,
        sound: notifPrefs.sound,
        onlyWhenUnfocused: false,
        force: true,
      })
      .then(() => {
        setTestNotifSent(true);
        window.setTimeout(() => setTestNotifSent(false), 2000);
        window.setTimeout(() => loadNotifStatus(), 600);
      })
      .catch(() => {})
      .finally(() => {
        setTestingNotif(false);
      });
  }, [loadNotifStatus, notifPrefs.sound]);

  const copyTimerRef = useRef<number | null>(null);
  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const handleCopyDb = () => {
    const raw = databasePath || "~/.bob/sessions.sqlite";
    navigator.clipboard
      ?.writeText(raw)
      .then(() => {
        setCopiedDb(true);
        if (copyTimerRef.current !== null) {
          window.clearTimeout(copyTimerRef.current);
        }
        copyTimerRef.current = window.setTimeout(() => {
          copyTimerRef.current = null;
          setCopiedDb(false);
        }, 1400);
      })
      .catch(() => {});
  };

  const lspNavDot: "live" | "warn" | "danger" | undefined =
    lspServers.length === 0
      ? undefined
      : lspServers.some((s) => s.state === "failed")
        ? "danger"
        : lspServers.some((s) => s.state === "indexing" || s.state === "starting")
          ? "warn"
          : "live";

  const navItems: Array<{
    id: SettingsTab;
    label: string;
    icon: React.ReactNode;
    dot?: "live" | "warn" | "danger";
  }> = [
    { id: "general", label: "General", icon: <SlidersHorizontal size={14} /> },
    {
      id: "providers",
      label: "Providers",
      icon: <KeyRound size={14} />,
      dot: authStatus && !authStatus.has_any_auth ? "danger" : undefined,
    },
    { id: "mcp", label: "MCP & Config", icon: <Plug size={14} /> },
    {
      id: "lsp",
      label: "LSP",
      icon: <Code2 size={14} />,
      dot: lspNavDot,
    },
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
  ];

  const shortcuts: Array<[string, string]> = [
    [`${mod},`, "Open Settings"],
    [`${mod}K`, "Command Palette"],
    [`${mod}N`, "New Session"],
    [`${mod}W`, "Close Active Tab"],
    [`${mod}1–9`, "Switch Session Tab"],
    [`${mod}B`, "Toggle Sessions Sidebar"],
    [`${mod}F`, "Find in Thread"],
    ["Ctrl+T", "Toggle Side Panel"],
    [workbenchShortcuts.terminal, "Toggle Terminal"],
    [workbenchShortcuts.files, "Toggle Workspace Files"],
    [workbenchShortcuts.diffs, "Toggle Git Changes"],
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

                <ThemePicker theme={theme} onChange={onSetTheme} />

                <div className="settings-section">
                  <div className="settings-section-head">
                    <div className="settings-section-title">
                      <Bell size={13} />
                      <span>Notifications</span>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      {notifStatus === "denied" && (
                        <button
                          type="button"
                          className="btn-secondary settings-mini-btn"
                          onClick={() => void api.openNotificationSettings()}
                          title="Open macOS Notification Settings"
                        >
                          <ExternalLink size={11} />
                          <span>System Settings</span>
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn-secondary settings-mini-btn"
                        disabled={testingNotif || !notifPrefs.enabled}
                        onClick={handleTestNotification}
                      >
                        {testNotifSent ? <Check size={11} /> : <Bell size={11} />}
                        <span>{testNotifSent ? "Sent" : "Send test"}</span>
                      </button>
                    </div>
                  </div>

                  {notifStatus === "denied" && (
                    <div className="settings-callout warn">
                      Notifications are blocked for bob in macOS System Settings. Enable
                      banners there so alerts can appear.
                    </div>
                  )}

                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Desktop Notifications</div>
                      <div className="settings-row-desc">
                        Alert when a session needs approval, finishes, or fails.
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={notifPrefs.enabled}
                      className={`settings-switch ${notifPrefs.enabled ? "on" : ""}`}
                      onClick={() => updateNotifPref("enabled", !notifPrefs.enabled)}
                    >
                      <span className="settings-switch-thumb" />
                    </button>
                  </div>

                  {notifPrefs.enabled && (
                    <>
                      <div className="settings-row">
                        <div className="settings-row-copy">
                          <div className="settings-row-title">Only when unfocused</div>
                          <div className="settings-row-desc">
                            Suppress OS alerts while the bob window is active (background tabs
                            still show unread dots).
                          </div>
                        </div>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={notifPrefs.onlyWhenUnfocused}
                          className={`settings-switch ${notifPrefs.onlyWhenUnfocused ? "on" : ""}`}
                          onClick={() =>
                            updateNotifPref("onlyWhenUnfocused", !notifPrefs.onlyWhenUnfocused)
                          }
                        >
                          <span className="settings-switch-thumb" />
                        </button>
                      </div>

                      <div className="settings-row">
                        <div className="settings-row-copy">
                          <div className="settings-row-title">Notification sound</div>
                          <div className="settings-row-desc">
                            Play the system notification sound with alerts.
                          </div>
                        </div>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={notifPrefs.sound}
                          className={`settings-switch ${notifPrefs.sound ? "on" : ""}`}
                          onClick={() => updateNotifPref("sound", !notifPrefs.sound)}
                        >
                          <span className="settings-switch-thumb" />
                        </button>
                      </div>

                      <div className="settings-row">
                        <div className="settings-row-copy">
                          <div className="settings-row-title">Notify on</div>
                        </div>
                        <div className="settings-chip-group">
                          <button
                            type="button"
                            className={`settings-chip ${notifPrefs.onWaiting ? "active" : ""}`}
                            onClick={() => updateNotifPref("onWaiting", !notifPrefs.onWaiting)}
                          >
                            Input needed
                          </button>
                          <button
                            type="button"
                            className={`settings-chip ${notifPrefs.onDone ? "active" : ""}`}
                            onClick={() => updateNotifPref("onDone", !notifPrefs.onDone)}
                          >
                            Completed
                          </button>
                          <button
                            type="button"
                            className={`settings-chip ${notifPrefs.onFailed ? "active" : ""}`}
                            onClick={() => updateNotifPref("onFailed", !notifPrefs.onFailed)}
                          >
                            Failed
                          </button>
                        </div>
                      </div>
                    </>
                  )}
                </div>

                <div className="settings-section">
                  <div className="settings-section-title">
                    <Database size={13} />
                    <span>Storage</span>
                  </div>
                  <div className="settings-row">
                    <div className="settings-row-copy">
                      <div className="settings-row-title">Sessions Database</div>
                      <div className="settings-row-desc" role="status">
                        {storage === null ? "Calculating storage…" : storage === "unavailable" ? "Storage totals unavailable" : (
                          <>
                            {formatBytes(storage.database_bytes)} on disk · {storage.sessions.toLocaleString()} {storage.sessions === 1 ? "session" : "sessions"} · {storage.messages.toLocaleString()} {storage.messages === 1 ? "message" : "messages"}
                          </>
                        )}
                      </div>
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
                      className="btn-secondary settings-mini-btn"
                      onClick={handleCopyDb}
                    >
                      {copiedDb ? <Check size={11} /> : <Copy size={11} />}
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
              />
            )}

            {tab === "lsp" && (
              <LspModal
                workspace={workspace}
                sessionId={sessionId}
              />
            )}

            {tab === "voice" && (
              <VoiceModal
                status={voiceStatus}
                progress={voiceInstallProgress}
                workspace={workspace}
                onStatusChange={onVoiceStatusChange}
              />
            )}

            {tab === "remote" && (
              <RemoteModal
                machines={machines}
                activeHostId={activeHostId}
                onSelectMachine={(hostId) => {
                  onSelectMachine(hostId);
                  onClose();
                }}
                onRefreshMachines={onRefreshMachines}
                onStatusChange={onRemoteStatusChange}
              />
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
