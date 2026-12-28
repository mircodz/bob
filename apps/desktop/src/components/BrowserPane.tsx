import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { IconButton } from "@bob/ui/components/IconButton";
import { RotateCw } from "lucide-react";
import { api, onBrowserNavigation } from "../api/tauri";
import "./BrowserPane.css";

interface BrowserPaneProps {
  visible: boolean;
  initialUrl?: string | null;
  initialUrlToken?: number;
}

// Sessions share one native child. Finish a hide or close before showing another owner.
let pending = Promise.resolve();
function enqueue(command: () => Promise<void>, onError: (error: unknown) => void) {
  pending = pending.then(command).catch(onError);
}

function viewportBounds(element: HTMLElement) {
  const rect = element.getBoundingClientRect();
  const x = Math.max(0, Math.round(rect.left));
  const y = Math.max(0, Math.round(rect.top));
  const width = Math.min(window.innerWidth, Math.round(rect.right)) - x;
  const height = Math.min(window.innerHeight, Math.round(rect.bottom)) - y;
  return width > 0 && height > 0 ? { x, y, width, height } : null;
}

function parseAddress(value: string): string | null {
  const text = value.trim();
  const local = /^(localhost|127\.\d+\.\d+\.\d+|\[::1\])(:\d+)?([/?#]|$)/i.test(text);
  try {
    const url = new URL(local ? `http://${text}` : text);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) return null;
    return url.href;
  } catch {
    return null;
  }
}

export function BrowserPane({ visible, initialUrl, initialUrlToken }: BrowserPaneProps) {
  const [owner] = useState(() => crypto.randomUUID?.() ?? crypto.getRandomValues(new Uint32Array(4)).join("-"));
  const viewport = useRef<HTMLDivElement>(null);
  const [url, setUrl] = useState("");
  const [draft, setDraft] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [{ revision, localOnly }, setRequest] = useState({ revision: 0, localOnly: false });
  const [listening, setListening] = useState(false);
  const currentUrl = useRef("");
  const currentRevision = useRef(0);

  const navigate = useCallback((address: string, localOnly: boolean) => {
    const revision = ++currentRevision.current;
    currentUrl.current = address;
    setUrl(address);
    setDraft(null);
    setError("");
    setLoading(true);
    setRequest({ revision, localOnly });
  }, []);

  useLayoutEffect(() => {
    if (initialUrl) navigate(initialUrl, true);
  }, [initialUrl, initialUrlToken, navigate]);

  // WebKit may never report a finished load when a local server isn't running.
  useEffect(() => {
    if (!visible || !listening || !loading || error) return;
    const timer = window.setTimeout(() => {
      setError("Page hasn’t finished loading. Check the server and reload.");
    }, 8000);
    return () => window.clearTimeout(timer);
  }, [visible, listening, loading, error, revision]);

  useLayoutEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const listen = () => onBrowserNavigation((event) => {
      if (disposed || event.owner !== owner || event.revision !== currentRevision.current) return;
      setLoading(event.status === "loading");
      if (event.status === "blocked") {
        setError("Navigation blocked. Enter an allowed HTTP or HTTPS address.");
        return;
      }
      currentUrl.current = event.url;
      setUrl(event.url);
      setError("");
    });
    void Promise.resolve().then(listen).then((stop) => {
      if (disposed) stop();
      else {
        unlisten = stop;
        setListening(true);
      }
    }).catch(() => {
      if (!disposed) setError("Browser preview is unavailable.");
    });
    const close = () => enqueue(() => api.browserClose(owner), console.warn);
    window.addEventListener("pagehide", close);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener("pagehide", close);
      close();
    };
  }, [owner]);

  useLayoutEffect(() => {
    const element = viewport.current;
    if (!element || !visible || !listening || !revision) return;
    let disposed = false;
    let lastBounds = "";
    const sync = () => {
      const bounds = viewportBounds(element);
      const key = JSON.stringify(bounds);
      if (lastBounds === key) return;
      lastBounds = key;
      enqueue(async () => {
        if (disposed || key !== lastBounds) return;
        await api.browserSync(owner, currentUrl.current, revision, bounds, localOnly);
      }, (reason) => {
        if (!disposed && key === lastBounds) setError(String(reason));
      });
    };
    const address = currentUrl.current;
    const observer = new ResizeObserver(sync);
    observer.observe(element);
    window.addEventListener("resize", sync);
    sync();
    return () => {
      disposed = true;
      observer.disconnect();
      window.removeEventListener("resize", sync);
      enqueue(() => api.browserSync(owner, address, revision, null, localOnly), console.warn);
    };
  }, [visible, listening, owner, revision, localOnly]);

  return (
    <>
      <form
        className="browser-toolbar"
        onSubmit={(event) => {
          event.preventDefault();
          const address = parseAddress(draft ?? url);
          if (address) navigate(address, false);
          else setError("Enter an HTTP or HTTPS URL without credentials.");
        }}
      >
        <input
          className="text-input"
          aria-label="Browser URL"
          placeholder="Enter a URL"
          inputMode="url"
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          value={draft ?? url}
          onChange={(event) => setDraft(event.target.value)}
          onFocus={(event) => event.currentTarget.select()}
          onBlur={() => setDraft(null)}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.stopPropagation();
              setDraft(null);
              setError("");
            }
          }}
        />
        <IconButton
          type="button"
          label="Reload"
          disabled={!url || !visible || !listening}
          onClick={() => {
            if (error || loading) {
              navigate(url, localOnly);
              return;
            }
            setLoading(true);
            enqueue(() => api.browserReload(owner), (reason) => {
              if (currentRevision.current === revision) setError(String(reason));
            });
          }}
        >
          <RotateCw size={13} />
        </IconButton>
      </form>
      {error && <div className="browser-error" role="alert">{error}</div>}
      <div className="browser-viewport" ref={viewport} />
    </>
  );
}
