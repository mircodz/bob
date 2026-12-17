import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  Check,
  Copy,
  ExternalLink,
  KeyRound,
  Loader2,
  LogIn,
  LogOut,
  RefreshCw,
  Star,
  X,
} from "lucide-react";
import { api } from "../api/tauri";
import type {
  ProviderAuthEntryDto,
  ProviderAuthEventDto,
  ProviderAuthStatusDto,
  ProviderLoginStartDto,
} from "../types/bob";
import { ProviderMark } from "./ProviderOnboarding";

interface ProvidersPanelProps {
  status: ProviderAuthStatusDto | null;
  onStatusChange: (status: ProviderAuthStatusDto) => void;
}

function methodBadgeLabel(entry: ProviderAuthEntryDto): string {
  if (!entry.connected) return "Not connected";
  switch (entry.method) {
    case "oauth":
      return "OAuth";
    case "api_key":
      return "API key";
    case "env":
      return "Environment";
    default:
      return "Connected";
  }
}

export const ProvidersPanel: React.FC<ProvidersPanelProps> = ({
  status,
  onStatusChange,
}) => {
  const [loading, setLoading] = useState(!status);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [activeLogin, setActiveLogin] = useState<ProviderLoginStartDto | null>(null);
  const [copiedCode, setCopiedCode] = useState(false);
  const [editingKeyId, setEditingKeyId] = useState<string | null>(null);
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [baseUrlDraft, setBaseUrlDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  const onStatusChangeRef = useRef(onStatusChange);
  onStatusChangeRef.current = onStatusChange;
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const next = await api.providerAuthStatus();
      onStatusChangeRef.current(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    api
      .onProviderAuthEvent((event: ProviderAuthEventDto) => {
        if (!active) return;
        if (event.kind === "completed") {
          setActiveLogin(null);
          setBusyId(null);
          setError(null);
          onStatusChangeRef.current(event.status);
        } else if (event.kind === "error") {
          setActiveLogin(null);
          setBusyId(null);
          setError(event.message);
        }
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      })
      .catch(() => {});
    return () => {
      active = false;
      if (unlisten) unlisten();
      void api.providerCancelLogin().catch(() => {});
    };
  }, []);

  const handleStartOAuth = async (providerId: string) => {
    setBusyId(providerId);
    setError(null);
    setEditingKeyId(null);
    setCopiedCode(false);
    try {
      const started = await api.providerStartLogin(providerId);
      setActiveLogin(started);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleCancelOAuth = async () => {
    setActiveLogin(null);
    setError(null);
    try {
      await api.providerCancelLogin();
    } catch {
      // ignore
    }
  };

  const handleCopyCode = () => {
    if (!activeLogin?.user_code) return;
    navigator.clipboard
      ?.writeText(activeLogin.user_code)
      .then(() => {
        setCopiedCode(true);
        if (copyTimerRef.current !== null) {
          window.clearTimeout(copyTimerRef.current);
        }
        copyTimerRef.current = window.setTimeout(() => {
          copyTimerRef.current = null;
          setCopiedCode(false);
        }, 1500);
      })
      .catch(() => {});
  };

  const handleSaveApiKey = async (providerId: string) => {
    if (!apiKeyDraft.trim()) return;
    setBusyId(providerId);
    setError(null);
    try {
      const next = await api.providerSetApiKey(
        providerId,
        apiKeyDraft.trim(),
        providerId === "openai" ? baseUrlDraft.trim() || null : null
      );
      onStatusChange(next);
      setEditingKeyId(null);
      setApiKeyDraft("");
      setBaseUrlDraft("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleLogout = async (providerId: string) => {
    setBusyId(providerId);
    setError(null);
    try {
      const next = await api.providerLogout(providerId);
      onStatusChange(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleSetDefault = async (providerId: string) => {
    setBusyId(providerId);
    setError(null);
    try {
      const next = await api.providerSetDefault(providerId);
      onStatusChange(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="settings-panel-stack">
      <div className="settings-row" style={{ paddingRight: 32 }}>
        <div className="settings-row-copy">
          <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <KeyRound size={15} color="var(--accent)" />
            Providers
          </h2>
          <div className="settings-row-desc">
            Connect AI accounts via OAuth or API keys. New sessions use your default provider.
          </div>
        </div>
        <button
          type="button"
          className="btn-ghost"
          onClick={() => void refresh()}
          disabled={loading}
          title="Refresh provider status"
        >
          <RefreshCw size={13} className={loading ? "spin" : ""} />
          <span>Refresh</span>
        </button>
      </div>

      {error && <div className="onboarding-error-box">{error}</div>}

      {activeLogin && (
        <div className="provider-login-banner">
          <div className="provider-login-banner-top">
            <div className="provider-login-banner-title">
              <Loader2 size={14} className="spin" />
              <span>
                Waiting for{" "}
                {status?.providers.find((p) => p.id === activeLogin.provider)?.label ??
                  activeLogin.provider}{" "}
                sign-in…
              </span>
            </div>
            <button
              type="button"
              className="btn-ghost"
              onClick={() => void handleCancelOAuth()}
            >
              <X size={13} />
              <span>Cancel</span>
            </button>
          </div>
          {activeLogin.user_code && (
            <div className="onboarding-code-box compact">
              <button
                type="button"
                className="onboarding-code-value mono"
                onClick={handleCopyCode}
                title="Click to copy code"
              >
                {activeLogin.user_code}
              </button>
              <button type="button" className="btn-secondary" onClick={handleCopyCode}>
                {copiedCode ? <Check size={13} /> : <Copy size={13} />}
                <span>{copiedCode ? "Copied" : "Copy code"}</span>
              </button>
            </div>
          )}
          <div className="provider-login-banner-actions">
            <button
              type="button"
              className="btn-secondary"
              onClick={() => void api.openExternalUrl(activeLogin.verification_uri)}
            >
              <ExternalLink size={13} />
              <span>
                {activeLogin.browser_opened ? "Re-open browser" : "Open sign-in page"}
              </span>
            </button>
            <span className="settings-row-desc">
              {activeLogin.flow === "device_code"
                ? "Enter the code above in your browser to finish."
                : "Complete authorization in the browser window."}
            </span>
          </div>
        </div>
      )}

      <div className="provider-list">
        {(status?.providers ?? []).map((entry) => {
          const isDefault = status?.default_provider === entry.id;
          const isBusy = busyId === entry.id;
          const isEditingKey = editingKeyId === entry.id;
          const isEnvOnly = entry.connected && entry.method === "env";
          return (
            <div key={entry.id} className="provider-row-card">
              <div className="provider-row-main">
                <span className="provider-row-icon">
                  <ProviderMark id={entry.id} size={18} />
                </span>
                <div className="provider-row-copy">
                  <div className="provider-row-title-line">
                    <span className="provider-row-name">{entry.label}</span>
                    <span
                      className={`provider-status-pill ${
                        entry.connected ? "connected" : ""
                      }`}
                    >
                      <span
                        className={`provider-status-dot ${
                          entry.connected ? "connected" : ""
                        }`}
                      />
                      {methodBadgeLabel(entry)}
                    </span>
                    {isDefault && (
                      <span className="provider-default-pill">Default</span>
                    )}
                  </div>
                  {entry.base_url && (
                    <div className="settings-row-desc mono">{entry.base_url}</div>
                  )}
                </div>

                <div className="provider-row-actions">
                  {entry.connected && !isDefault && (
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={isBusy}
                      onClick={() => void handleSetDefault(entry.id)}
                      title="Use as default provider for new sessions"
                    >
                      <Star size={13} />
                      <span>Set default</span>
                    </button>
                  )}

                  {entry.supports_oauth && (
                    <button
                      type="button"
                      className={entry.connected ? "btn-ghost" : "btn-secondary"}
                      disabled={isBusy}
                      onClick={() => void handleStartOAuth(entry.id)}
                    >
                      {isBusy ? (
                        <Loader2 size={13} className="spin" />
                      ) : (
                        <LogIn size={13} />
                      )}
                      <span>{entry.connected ? "Re-auth" : "Sign in"}</span>
                    </button>
                  )}

                  {entry.supports_api_key && (
                    <button
                      type="button"
                      className={
                        !entry.supports_oauth && !entry.connected
                          ? "btn-secondary"
                          : "btn-ghost"
                      }
                      disabled={isBusy}
                      onClick={() => {
                        if (isEditingKey) {
                          setEditingKeyId(null);
                        } else {
                          setEditingKeyId(entry.id);
                          setApiKeyDraft("");
                          setBaseUrlDraft(entry.base_url ?? "");
                          setError(null);
                        }
                      }}
                    >
                      <KeyRound size={13} />
                      <span>API key</span>
                    </button>
                  )}

                  {entry.connected && !isEnvOnly && (
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={isBusy}
                      onClick={() => void handleLogout(entry.id)}
                      title="Remove stored credentials"
                    >
                      <LogOut size={13} />
                    </button>
                  )}
                </div>
              </div>

              {isEditingKey && (
                <div className="provider-key-editor">
                  <input
                    type="password"
                    className="onboarding-input mono"
                    placeholder={`Enter ${entry.label} API key`}
                    value={apiKeyDraft}
                    onChange={(e) => setApiKeyDraft(e.target.value)}
                    autoFocus
                  />
                  {entry.id === "openai" && (
                    <input
                      type="url"
                      className="onboarding-input mono"
                      placeholder="Optional custom base URL (e.g. https://api.openai.com/v1)"
                      value={baseUrlDraft}
                      onChange={(e) => setBaseUrlDraft(e.target.value)}
                    />
                  )}
                  <div className="provider-key-editor-actions">
                    <button
                      type="button"
                      className="btn-primary"
                      disabled={!apiKeyDraft.trim() || isBusy}
                      onClick={() => void handleSaveApiKey(entry.id)}
                    >
                      Save key
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => {
                        setEditingKeyId(null);
                        setApiKeyDraft("");
                        setBaseUrlDraft("");
                      }}
                    >
                      Cancel
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
};
