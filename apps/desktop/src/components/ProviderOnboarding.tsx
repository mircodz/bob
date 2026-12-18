import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  ChevronRight,
  Copy,
  ExternalLink,
  KeyRound,
  Loader2,
  RefreshCw,
} from "lucide-react";
import { api } from "../api/tauri";
import type {
  ProviderAuthEventDto,
  ProviderAuthStatusDto,
  ProviderLoginStartDto,
} from "../types/bob";

interface ProviderOnboardingProps {
  onAuthenticated: (status: ProviderAuthStatusDto) => void;
}

type OAuthProviderId = "copilot" | "anthropic" | "openai";
type ApiKeyProviderId = "anthropic" | "openai" | "deepseek";

interface ProviderCardSpec {
  id: OAuthProviderId;
  title: string;
  subtitle: string;
}

const PRIMARY_PROVIDERS: ProviderCardSpec[] = [
  {
    id: "copilot",
    title: "GitHub Copilot",
    subtitle: "Sign in with your GitHub account",
  },
  {
    id: "anthropic",
    title: "Claude",
    subtitle: "Sign in with your Anthropic account",
  },
  {
    id: "openai",
    title: "OpenAI",
    subtitle: "Sign in with your ChatGPT account",
  },
];

export const ProviderMark: React.FC<{ id: string; size?: number }> = ({
  id,
  size = 20,
}) => {
  if (id === "copilot") {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0 1 12 6.844a9.59 9.59 0 0 1 2.504.337c1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.02 10.02 0 0 0 22 12.017C22 6.484 17.522 2 12 2Z" />
      </svg>
    );
  }
  if (id === "anthropic") {
    return (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M13.83 4h-2.98L5 20h3.04l1.19-3.44h5.52L15.95 20H19L13.83 4Zm-3.68 9.93 1.84-5.32 1.84 5.32h-3.68Z" />
      </svg>
    );
  }
  if (id === "openai") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <circle cx="12" cy="12" r="9" />
        <path d="M8.5 14.5 12 8l3.5 6.5" />
        <path d="M9.6 12.5h4.8" />
      </svg>
    );
  }
  return <KeyRound size={size - 2} />;
};

function providerDisplayName(id: string): string {
  switch (id) {
    case "copilot":
      return "GitHub Copilot";
    case "anthropic":
      return "Claude";
    case "openai":
      return "OpenAI";
    case "deepseek":
      return "DeepSeek";
    default:
      return id;
  }
}

export const ProviderOnboarding: React.FC<ProviderOnboardingProps> = ({
  onAuthenticated,
}) => {
  const [mode, setMode] = useState<"choose" | "oauth" | "api_key">("choose");
  const [selectedProvider, setSelectedProvider] = useState<OAuthProviderId>("copilot");
  const [starting, setStarting] = useState(false);
  const [login, setLogin] = useState<ProviderLoginStartDto | null>(null);
  const [copiedCode, setCopiedCode] = useState(false);
  const [connectedProvider, setConnectedProvider] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // API key form state
  const [apiProvider, setApiProvider] = useState<ApiKeyProviderId>("anthropic");
  const [apiKey, setApiKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [savingKey, setSavingKey] = useState(false);

  const isMac = navigator.platform.toLowerCase().includes("mac");
  const onAuthenticatedRef = useRef(onAuthenticated);
  onAuthenticatedRef.current = onAuthenticated;
  const mountedRef = useRef(true);
  const authTimerRef = useRef<number | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (authTimerRef.current !== null) {
        window.clearTimeout(authTimerRef.current);
        authTimerRef.current = null;
      }
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    api
      .onProviderAuthEvent((event: ProviderAuthEventDto) => {
        if (!active) return;
        if (event.kind === "completed") {
          setError(null);
          setConnectedProvider(event.provider);
          if (authTimerRef.current !== null) {
            window.clearTimeout(authTimerRef.current);
          }
          authTimerRef.current = window.setTimeout(() => {
            authTimerRef.current = null;
            if (active && mountedRef.current) {
              onAuthenticatedRef.current(event.status);
            }
          }, 420);
        } else if (event.kind === "error") {
          setStarting(false);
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

  const oauthReqIdRef = useRef(0);

  const startOAuth = useCallback(async (provider: OAuthProviderId) => {
    const reqId = ++oauthReqIdRef.current;
    setSelectedProvider(provider);
    setMode("oauth");
    setStarting(true);
    setLogin(null);
    setError(null);
    setCopiedCode(false);
    setConnectedProvider(null);
    try {
      const started = await api.providerStartLogin(provider);
      if (!mountedRef.current || oauthReqIdRef.current !== reqId) {
        void api.providerCancelLogin().catch(() => {});
        return;
      }
      setLogin(started);
    } catch (e) {
      if (!mountedRef.current || oauthReqIdRef.current !== reqId) return;
      setError(String(e));
    } finally {
      if (mountedRef.current && oauthReqIdRef.current === reqId) {
        setStarting(false);
      }
    }
  }, []);

  const handleBack = useCallback(async () => {
    oauthReqIdRef.current += 1;
    setError(null);
    setLogin(null);
    setStarting(false);
    setConnectedProvider(null);
    setMode("choose");
    try {
      await api.providerCancelLogin();
    } catch {
      // ignore cancel errors
    }
  }, []);

  const handleCopyCode = useCallback(() => {
    if (!login?.user_code) return;
    navigator.clipboard
      ?.writeText(login.user_code)
      .then(() => {
        if (!mountedRef.current) return;
        setCopiedCode(true);
        if (copyTimerRef.current !== null) {
          window.clearTimeout(copyTimerRef.current);
        }
        copyTimerRef.current = window.setTimeout(() => {
          copyTimerRef.current = null;
          if (mountedRef.current) setCopiedCode(false);
        }, 1600);
      })
      .catch(() => {});
  }, [login?.user_code]);

  const handleReopenBrowser = useCallback(() => {
    if (!login?.verification_uri) return;
    void api.openExternalUrl(login.verification_uri).catch((e) => {
      setError(String(e));
    });
  }, [login?.verification_uri]);

  const handleSaveApiKey = useCallback(
    async (e: React.FormEvent) => {
      e.preventDefault();
      if (!apiKey.trim() || savingKey) return;
      setSavingKey(true);
      setError(null);
      try {
        const status = await api.providerSetApiKey(
          apiProvider,
          apiKey.trim(),
          apiProvider === "openai" ? baseUrl.trim() || null : null
        );
        if (!mountedRef.current) return;
        setConnectedProvider(apiProvider);
        if (authTimerRef.current !== null) {
          window.clearTimeout(authTimerRef.current);
        }
        authTimerRef.current = window.setTimeout(() => {
          authTimerRef.current = null;
          if (mountedRef.current) {
            onAuthenticatedRef.current(status);
          }
        }, 320);
      } catch (err) {
        if (mountedRef.current) setError(String(err));
      } finally {
        if (mountedRef.current) setSavingKey(false);
      }
    },
    [apiKey, apiProvider, baseUrl, savingKey]
  );

  return (
    <div className="onboarding-shell">
      <div
        className={`onboarding-titlebar ${isMac ? "mac" : ""}`}
        data-tauri-drag-region=""
      />

      <div className="onboarding-center">
        <div className="onboarding-card">
          {mode === "choose" && (
            <>
              <div className="onboarding-head">
                <div className="onboarding-brand">bob</div>
                <h1 className="onboarding-title">Choose a provider</h1>
                <p className="onboarding-subtitle">
                  Sign in with one account to start coding. You can add more providers later in
                  Settings.
                </p>
              </div>

              <div className="onboarding-providers">
                {PRIMARY_PROVIDERS.map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    className="onboarding-provider-btn"
                    onClick={() => void startOAuth(p.id)}
                  >
                    <span className="onboarding-provider-icon">
                      <ProviderMark id={p.id} size={20} />
                    </span>
                    <span className="onboarding-provider-copy">
                      <span className="onboarding-provider-name">{p.title}</span>
                      <span className="onboarding-provider-desc">{p.subtitle}</span>
                    </span>
                    <ChevronRight size={16} className="onboarding-provider-arrow" />
                  </button>
                ))}
              </div>

              <div className="onboarding-alt-row">
                <button
                  type="button"
                  className="onboarding-link-btn"
                  onClick={() => {
                    setError(null);
                    setMode("api_key");
                  }}
                >
                  <KeyRound size={13} />
                  <span>Or connect with an API key</span>
                </button>
              </div>
            </>
          )}

          {mode === "oauth" && (
            <>
              <div className="onboarding-step-nav">
                <button
                  type="button"
                  className="btn-ghost onboarding-back-btn"
                  onClick={() => void handleBack()}
                  disabled={Boolean(connectedProvider)}
                >
                  <ArrowLeft size={14} />
                  <span>Back</span>
                </button>
              </div>

              <div className="onboarding-head compact">
                <div className="onboarding-step-icon">
                  <ProviderMark id={selectedProvider} size={22} />
                </div>
                <h1 className="onboarding-title">
                  Sign in to {providerDisplayName(selectedProvider)}
                </h1>
                <p className="onboarding-subtitle">
                  {connectedProvider
                    ? "Connected! Opening your workspace…"
                    : login?.flow === "device_code"
                    ? "Enter this code in your browser to authorize bob."
                    : "Complete authorization in the browser window we opened."}
                </p>
              </div>

              {connectedProvider ? (
                <div className="onboarding-success-box">
                  <Check size={18} />
                  <span>Connected to {providerDisplayName(connectedProvider)}</span>
                </div>
              ) : starting ? (
                <div className="onboarding-status-box">
                  <Loader2 size={16} className="spin" />
                  <span>Starting sign-in…</span>
                </div>
              ) : login ? (
                <div className="onboarding-flow-stack">
                  {login.user_code && (
                    <div className="onboarding-code-box">
                      <button
                        type="button"
                        className="onboarding-code-value mono"
                        onClick={handleCopyCode}
                        title="Click to copy code"
                      >
                        {login.user_code}
                      </button>
                      <button
                        type="button"
                        className="btn-secondary"
                        onClick={handleCopyCode}
                      >
                        {copiedCode ? <Check size={13} /> : <Copy size={13} />}
                        <span>{copiedCode ? "Copied" : "Copy code"}</span>
                      </button>
                    </div>
                  )}

                  <div className="onboarding-actions-row">
                    <button
                      type="button"
                      className="btn-primary"
                      onClick={handleReopenBrowser}
                    >
                      <ExternalLink size={14} />
                      <span>
                        {login.browser_opened ? "Re-open browser" : "Open browser"}
                      </span>
                    </button>
                    {selectedProvider === "anthropic" && (
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={() => {
                          void api.providerCancelLogin().catch(() => {});
                          setApiProvider("anthropic");
                          setError(null);
                          setMode("api_key");
                        }}
                      >
                        <KeyRound size={13} />
                        <span>Use API key instead</span>
                      </button>
                    )}
                  </div>

                  {!error && (
                    <div className="onboarding-waiting">
                      <Loader2 size={14} className="spin" />
                      <span>
                        {login.flow === "device_code"
                          ? "Waiting for confirmation in your browser…"
                          : "Waiting for OAuth callback on localhost:54545…"}
                      </span>
                    </div>
                  )}
                </div>
              ) : null}

              {error && (
                <div className="onboarding-error-box">
                  <div className="onboarding-error-text">{error}</div>
                  <div className="onboarding-actions-row">
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => void startOAuth(selectedProvider)}
                    >
                      <RefreshCw size={13} />
                      <span>Try again</span>
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => void handleBack()}
                    >
                      <span>Choose another provider</span>
                    </button>
                  </div>
                </div>
              )}
            </>
          )}

          {mode === "api_key" && (
            <>
              <div className="onboarding-step-nav">
                <button
                  type="button"
                  className="btn-ghost onboarding-back-btn"
                  onClick={() => void handleBack()}
                  disabled={savingKey}
                >
                  <ArrowLeft size={14} />
                  <span>Back</span>
                </button>
              </div>

              <div className="onboarding-head compact">
                <h1 className="onboarding-title">Connect with an API key</h1>
                <p className="onboarding-subtitle">
                  Stored locally in your bob auth file with owner-only permissions.
                </p>
              </div>

              <form className="onboarding-key-form" onSubmit={(e) => void handleSaveApiKey(e)}>
                <div
                  className="settings-seg onboarding-key-seg"
                  role="radiogroup"
                  aria-label="API key provider"
                >
                  {(
                    [
                      ["anthropic", "Anthropic"],
                      ["openai", "OpenAI"],
                      ["deepseek", "DeepSeek"],
                    ] as const
                  ).map(([id, label]) => (
                    <button
                      key={id}
                      type="button"
                      role="radio"
                      aria-checked={apiProvider === id}
                      className={`settings-seg-btn ${apiProvider === id ? "active" : ""}`}
                      onClick={() => {
                        setApiProvider(id);
                        setError(null);
                      }}
                    >
                      {label}
                    </button>
                  ))}
                </div>

                <label className="onboarding-field">
                  <span className="onboarding-field-label">
                    {providerDisplayName(apiProvider)} API key
                  </span>
                  <input
                    type="password"
                    className="onboarding-input mono"
                    placeholder={
                      apiProvider === "anthropic"
                        ? "sk-ant-..."
                        : apiProvider === "openai"
                        ? "sk-..."
                        : "sk-..."
                    }
                    value={apiKey}
                    onChange={(e) => setApiKey(e.target.value)}
                    autoFocus
                  />
                </label>

                {apiProvider === "openai" && (
                  <label className="onboarding-field">
                    <span className="onboarding-field-label">
                      Custom Base URL <span className="onboarding-optional">(optional)</span>
                    </span>
                    <input
                      type="url"
                      className="onboarding-input mono"
                      placeholder="https://api.openai.com/v1"
                      value={baseUrl}
                      onChange={(e) => setBaseUrl(e.target.value)}
                    />
                  </label>
                )}

                {error && <div className="onboarding-error-box">{error}</div>}

                {connectedProvider ? (
                  <div className="onboarding-success-box">
                    <Check size={16} />
                    <span>Saved! Opening your workspace…</span>
                  </div>
                ) : (
                  <div className="onboarding-actions-row">
                    <button
                      type="submit"
                      className="btn-primary"
                      disabled={!apiKey.trim() || savingKey}
                    >
                      {savingKey ? (
                        <>
                          <Loader2 size={14} className="spin" />
                          <span>Saving…</span>
                        </>
                      ) : (
                        <span>Continue</span>
                      )}
                    </button>
                  </div>
                )}
              </form>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
