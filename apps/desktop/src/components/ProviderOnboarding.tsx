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
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="currentColor"
        fillRule="evenodd"
        aria-hidden="true"
      >
        <path d="M13.827 3.52h3.603L24 20h-3.603l-6.57-16.48zm-7.258 0h3.767L16.906 20h-3.674l-1.343-3.461H5.017l-1.344 3.46H0L6.57 3.522zm4.132 9.959L8.453 7.687 6.205 13.48H10.7z" />
      </svg>
    );
  }
  if (id === "openai") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="currentColor"
        fillRule="evenodd"
        aria-hidden="true"
      >
        <path d="M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z" />
      </svg>
    );
  }
  if (id === "deepseek") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="currentColor"
        fillRule="evenodd"
        aria-hidden="true"
      >
        <path d="M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.156-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.093.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.217-.329.14a5.526 5.526 0 01-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 00-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.093-.432-.779-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 01-.465.137 9.597 9.597 0 00-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-1.004-1.682-.595-2.113-.926 1.096-1.296 2.746-2.642 3.392-7.003.05-.347.007-.565 0-.845-.004-.17.035-.237.23-.256a4.173 4.173 0 001.545-.475c1.396-.763 1.96-2.015 2.093-3.517.02-.23-.004-.467-.247-.588zM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.739.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.167-1.361-.802-2.5-1.86-3.301-3.307-.774-1.393-1.224-2.887-1.298-4.482-.02-.386.093-.522.477-.592a4.696 4.696 0 011.529-.039c2.132.312 3.946 1.265 5.468 2.774.868.86 1.525 1.887 2.202 2.891.72 1.066 1.494 2.082 2.48 2.914.348.292.625.514.891.677-.802.09-2.14.11-3.054-.614zm1-6.44a.306.306 0 01.415-.287.302.302 0 01.2.288.306.306 0 01-.31.307.303.303 0 01-.304-.308zm3.11 1.596c-.2.081-.399.151-.59.16a1.245 1.245 0 01-.798-.254c-.274-.23-.47-.358-.552-.758a1.73 1.73 0 01.016-.588c.07-.327-.008-.537-.239-.727-.187-.156-.426-.199-.688-.199a.559.559 0 01-.254-.078c-.11-.054-.2-.19-.114-.358.028-.054.16-.186.192-.21.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.391.451.462.576.685.914.176.265.336.537.445.848.067.195-.019.354-.25.452z" />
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
