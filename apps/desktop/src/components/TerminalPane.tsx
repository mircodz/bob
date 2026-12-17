import React, { useCallback, useEffect, useRef, useState } from "react";
import { RotateCcw } from "lucide-react";
import { Terminal as XTerm, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api } from "../api/tauri";

interface TerminalPaneProps {
  workspace: string;
  theme: "dark" | "light";
  visible: boolean;
  onTitleChange?: (shellName: string) => void;
}

const DARK_THEME: ITheme = {
  background: "#13161c",
  foreground: "#e2e8f0",
  cursor: "#60a5fa",
  cursorAccent: "#13161c",
  selectionBackground: "rgba(59, 130, 246, 0.28)",
  black: "#1e2430",
  red: "#f87171",
  green: "#4ade80",
  yellow: "#fbbf24",
  blue: "#60a5fa",
  magenta: "#c084fc",
  cyan: "#22d3ee",
  white: "#e2e8f0",
  brightBlack: "#64748b",
  brightRed: "#fca5a5",
  brightGreen: "#86efac",
  brightYellow: "#fde047",
  brightBlue: "#93c5fd",
  brightMagenta: "#d8b4fe",
  brightCyan: "#67e8f9",
  brightWhite: "#f8fafc",
};

const LIGHT_THEME: ITheme = {
  background: "#f7f8fa",
  foreground: "#1e293b",
  cursor: "#2563eb",
  cursorAccent: "#f7f8fa",
  selectionBackground: "rgba(37, 99, 235, 0.18)",
  black: "#1e293b",
  red: "#dc2626",
  green: "#16a34a",
  yellow: "#b45309",
  blue: "#2563eb",
  magenta: "#9333ea",
  cyan: "#0891b2",
  white: "#64748b",
  brightBlack: "#475569",
  brightRed: "#ef4444",
  brightGreen: "#22c55e",
  brightYellow: "#d97706",
  brightBlue: "#3b82f6",
  brightMagenta: "#a855f7",
  brightCyan: "#06b6d4",
  brightWhite: "#0f172a",
};

const IS_MAC =
  typeof navigator !== "undefined" &&
  navigator.platform.toLowerCase().includes("mac");

function decodeBase64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    bytes[i] = bin.charCodeAt(i);
  }
  return bytes;
}

export const TerminalPane: React.FC<TerminalPaneProps> = ({
  workspace,
  theme,
  visible,
  onTitleChange,
}) => {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<XTerm | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const ptyIdRef = useRef<string | null>(null);
  const lastSizeRef = useRef<{ cols: number; rows: number } | null>(null);
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const onTitleRef = useRef(onTitleChange);
  onTitleRef.current = onTitleChange;

  const [exited, setExited] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [spawnNonce, setSpawnNonce] = useState(0);

  const syncSize = useCallback(() => {
    const term = termRef.current;
    const fit = fitRef.current;
    const host = hostRef.current;
    if (!term || !fit || !host) return;
    if (host.clientWidth < 40 || host.clientHeight < 40) return;
    try {
      fit.fit();
      const id = ptyIdRef.current;
      if (id) {
        const prev = lastSizeRef.current;
        if (!prev || prev.cols !== term.cols || prev.rows !== term.rows) {
          lastSizeRef.current = { cols: term.cols, rows: term.rows };
          void api.ptyResize(id, term.cols, term.rows).catch(() => {});
        }
      }
    } catch {
      // ignore transient layout measurements
    }
  }, []);

  // Create xterm instance + spawn PTY
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    let disposed = false;
    let hasExited = false;
    lastSizeRef.current = null;
    setExited(false);
    setError(null);

    const term = new XTerm({
      fontFamily: '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace',
      fontSize: 12.5,
      lineHeight: 1.38,
      cursorBlink: true,
      scrollback: 5000,
      theme: theme === "dark" ? DARK_THEME : LIGHT_THEME,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    termRef.current = term;
    fitRef.current = fit;

    term.attachCustomKeyEventHandler((ev) => {
      const key = ev.key.toLowerCase();
      // Let Ctrl+T bubble up to App.tsx to toggle the side panel without sending ^T
      if (ev.ctrlKey && !ev.metaKey && !ev.altKey && !ev.shiftKey && key === "t") {
        return false;
      }
      if (IS_MAC) {
        if (
          ev.metaKey &&
          !ev.ctrlKey &&
          !ev.altKey &&
          (key === "k" ||
            key === "n" ||
            key === "w" ||
            key === "b" ||
            key === "," ||
            /^[1-9]$/.test(ev.key))
        ) {
          return false;
        }
        if (
          ev.metaKey &&
          !ev.ctrlKey &&
          !ev.altKey &&
          !ev.shiftKey &&
          key === "c" &&
          term.hasSelection()
        ) {
          if (ev.type === "keydown") {
            ev.preventDefault();
            const sel = term.getSelection();
            if (sel) {
              void navigator.clipboard.writeText(sel).catch(() => {});
            }
          }
          return false;
        }
        return true;
      }
      // Non-macOS copy/paste shortcuts
      if (ev.ctrlKey && ev.shiftKey && !ev.metaKey && !ev.altKey && key === "c") {
        if (ev.type === "keydown") {
          ev.preventDefault();
          const sel = term.getSelection();
          if (sel) {
            void navigator.clipboard.writeText(sel).catch(() => {});
          }
        }
        return false;
      }
      if (ev.ctrlKey && ev.shiftKey && !ev.metaKey && !ev.altKey && key === "v") {
        if (ev.type === "keydown") {
          ev.preventDefault();
          void navigator.clipboard
            .readText()
            .then((text) => {
              if (text && !disposed) {
                term.paste(text);
              }
            })
            .catch(() => {});
        }
        return false;
      }
      return true;
    });

    try {
      fit.fit();
    } catch {
      // ignore before visible
    }

    const dataSub = term.onData((data) => {
      const id = ptyIdRef.current;
      if (id) {
        void api.ptyWrite(id, data).catch(() => {});
      }
    });

    let unlistenOut: (() => void) | null = null;
    let unlistenExit: (() => void) | null = null;
    let pendingSpawnId: string | null = null;

    const start = async () => {
      try {
        const ptyId =
          typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
            ? crypto.randomUUID()
            : `pty-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;

        const [uOut, uExit] = await Promise.all([
          api.onPtyOutput((ev) => {
            if (ev.id !== ptyId || disposed) return;
            term.write(decodeBase64ToBytes(ev.data_base64));
          }),
          api.onPtyExit((ev) => {
            if (ev.id !== ptyId || disposed) return;
            hasExited = true;
            setExited(true);
            ptyIdRef.current = null;
          }),
        ]);
        if (disposed) {
          uOut();
          uExit();
          return;
        }
        unlistenOut = uOut;
        unlistenExit = uExit;

        const cols = Math.max(20, term.cols || 80);
        const rows = Math.max(6, term.rows || 24);
        lastSizeRef.current = { cols, rows };
        pendingSpawnId = ptyId;

        const spawned = await api.ptySpawn(ptyId, workspace, cols, rows);
        pendingSpawnId = null;
        if (disposed) {
          void api.ptyKill(spawned.id).catch(() => {});
          return;
        }
        if (!hasExited) {
          ptyIdRef.current = spawned.id;
        }
        onTitleRef.current?.(spawned.shell);
        window.requestAnimationFrame(() => {
          if (disposed) return;
          syncSize();
          if (visibleRef.current) term.focus();
        });
      } catch (e) {
        pendingSpawnId = null;
        unlistenOut?.();
        unlistenOut = null;
        unlistenExit?.();
        unlistenExit = null;
        if (!disposed) setError(String(e));
      }
    };

    void start();

    const observer = new ResizeObserver(() => {
      window.requestAnimationFrame(syncSize);
    });
    observer.observe(host);

    return () => {
      disposed = true;
      observer.disconnect();
      dataSub.dispose();
      unlistenOut?.();
      unlistenExit?.();
      const id = ptyIdRef.current ?? pendingSpawnId;
      ptyIdRef.current = null;
      lastSizeRef.current = null;
      if (id) {
        void api.ptyKill(id).catch(() => {});
      }
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspace, spawnNonce]);

  // React to light/dark theme flips without restarting shell
  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.theme = theme === "dark" ? DARK_THEME : LIGHT_THEME;
    }
  }, [theme]);

  // Refit & focus when tab becomes visible
  useEffect(() => {
    if (!visible) return;
    const raf = window.requestAnimationFrame(() => {
      syncSize();
      termRef.current?.focus();
    });
    return () => window.cancelAnimationFrame(raf);
  }, [visible, syncSize]);

  return (
    <div className="wb-terminal-wrap">
      {error && (
        <div className="wb-terminal-banner error">
          <span>{error}</span>
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 24, padding: "0 8px", fontSize: 11.5 }}
            onClick={() => setSpawnNonce((n) => n + 1)}
          >
            <RotateCcw size={11} />
            Retry
          </button>
        </div>
      )}
      <div
        ref={hostRef}
        className="wb-terminal-host"
        onClick={() => termRef.current?.focus()}
      />
      {exited && (
        <div className="wb-terminal-banner">
          <span>Shell exited</span>
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 24, padding: "0 8px", fontSize: 11.5 }}
            onClick={() => setSpawnNonce((n) => n + 1)}
          >
            <RotateCcw size={11} />
            Restart
          </button>
        </div>
      )}
    </div>
  );
};
