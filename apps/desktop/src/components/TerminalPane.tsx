import React, { useCallback, useEffect, useRef, useState } from "react";
import { AtSign, Eraser, RotateCcw, Terminal as TerminalIcon } from "lucide-react";
import { Terminal as XTerm, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api } from "../api/tauri";
import { themeMode, type Palette } from "@bob/ui/utils/themes";

export interface TerminalSnapshot {
  tabId: string;
  title: string;
  text: string;
  lineCount: number;
  isSelection: boolean;
}

export interface TerminalPaneHandle {
  readSnapshot: (maxLines?: number) => TerminalSnapshot | null;
}

interface TerminalPaneProps {
  tabId: string;
  title: string;
  workspace: string;
  hostId?: string;
  theme: Palette;
  visible: boolean;
  onTitleChange?: (shellName: string) => void;
  onRegisterHandle?: (tabId: string, handle: TerminalPaneHandle | null) => void;
  onAttachToChat?: (snapshot: TerminalSnapshot) => void;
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

function terminalTheme(palette: Palette): ITheme {
  if (palette === "dark") return DARK_THEME;
  if (palette === "light") return LIGHT_THEME;
  const style = getComputedStyle(document.documentElement);
  const token = (name: string) => style.getPropertyValue(name).trim();
  return {
    ...(themeMode(palette) === "light" ? LIGHT_THEME : DARK_THEME),
    background: token("--bg-canvas"),
    foreground: token("--text"),
    cursor: token("--terminal-cursor") || token("--accent-text"),
    cursorAccent: token("--bg-canvas"),
    selectionBackground: token("--terminal-selection") || token("--focus-ring"),
  };
}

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

function extractTerminalText(
  term: XTerm,
  maxLines = 150,
  maxChars = 16_000
): { text: string; lineCount: number; isSelection: boolean } | null {
  const selection = term.getSelection();
  if (selection && selection.trim().length > 0) {
    const trimmed =
      selection.length > maxChars
        ? selection.slice(selection.length - maxChars)
        : selection;
    const clean = trimmed.trimEnd();
    const lineCount = clean.split(/\r?\n/).length;
    return { text: clean, lineCount, isSelection: true };
  }

  const buffer = term.buffer.active;
  const logicalLines: string[] = [];
  for (let i = 0; i < buffer.length; i++) {
    const line = buffer.getLine(i);
    if (!line) continue;
    const piece = line.translateToString(true);
    if (line.isWrapped && logicalLines.length > 0) {
      logicalLines[logicalLines.length - 1] += piece;
    } else {
      logicalLines.push(piece);
    }
  }
  while (logicalLines.length > 0 && logicalLines[logicalLines.length - 1].trim() === "") {
    logicalLines.pop();
  }
  if (logicalLines.length === 0) return null;

  const sliced = logicalLines.slice(-maxLines);
  let text = sliced.join("\n");
  if (text.length > maxChars) {
    text = text.slice(text.length - maxChars);
  }
  return {
    text,
    lineCount: text.split("\n").length,
    isSelection: false,
  };
}

export const TerminalPane: React.FC<TerminalPaneProps> = ({
  tabId,
  title,
  workspace,
  hostId,
  theme,
  visible,
  onTitleChange,
  onRegisterHandle,
  onAttachToChat,
}) => {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<XTerm | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const ptyIdRef = useRef<string | null>(null);
  const lastSizeRef = useRef<{ cols: number; rows: number } | null>(null);
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const titleRef = useRef(title);
  titleRef.current = title;
  const onTitleRef = useRef(onTitleChange);
  onTitleRef.current = onTitleChange;

  const [exited, setExited] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hasSelection, setHasSelection] = useState(false);
  const [attachFeedback, setAttachFeedback] = useState<string | null>(null);
  const [spawnNonce, setSpawnNonce] = useState(0);
  const feedbackTimerRef = useRef<number | null>(null);

  const readSnapshot = useCallback(
    (maxLines = 150): TerminalSnapshot | null => {
      const term = termRef.current;
      if (!term) return null;
      const captured = extractTerminalText(term, maxLines);
      if (!captured) return null;
      return {
        tabId,
        title: titleRef.current || "terminal",
        text: captured.text,
        lineCount: captured.lineCount,
        isSelection: captured.isSelection,
      };
    },
    [tabId]
  );

  useEffect(() => {
    if (!onRegisterHandle) return;
    onRegisterHandle(tabId, { readSnapshot });
    return () => {
      onRegisterHandle(tabId, null);
    };
  }, [onRegisterHandle, readSnapshot, tabId]);

  useEffect(() => {
    return () => {
      if (feedbackTimerRef.current !== null) {
        window.clearTimeout(feedbackTimerRef.current);
      }
    };
  }, []);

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
      theme: terminalTheme(theme),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    termRef.current = term;
    fitRef.current = fit;

    term.attachCustomKeyEventHandler((ev) => {
      if (!visibleRef.current) return false;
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
              if (text && !disposed && visibleRef.current) {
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
    const selSub = term.onSelectionChange(() => {
      if (!disposed) {
        setHasSelection(term.hasSelection());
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

        const uOut = await api.onPtyOutput((ev) => {
          if (ev.id !== ptyId || disposed) return;
          term.write(decodeBase64ToBytes(ev.data_base64));
        });
        if (disposed) {
          uOut();
          return;
        }
        unlistenOut = uOut;

        const uExit = await api.onPtyExit((ev) => {
          if (ev.id !== ptyId || disposed) return;
          hasExited = true;
          setExited(true);
          ptyIdRef.current = null;
        });
        if (disposed) {
          uExit();
          unlistenOut();
          unlistenOut = null;
          return;
        }
        unlistenExit = uExit;

        const cols = Math.max(20, term.cols || 80);
        const rows = Math.max(6, term.rows || 24);
        lastSizeRef.current = { cols, rows };
        pendingSpawnId = ptyId;

        const spawned = await api.ptySpawn(ptyId, workspace, cols, rows, hostId);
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

    let resizeRafId: number | null = null;
    const observer = new ResizeObserver(() => {
      if (resizeRafId !== null) window.cancelAnimationFrame(resizeRafId);
      resizeRafId = window.requestAnimationFrame(() => {
        resizeRafId = null;
        syncSize();
      });
    });
    observer.observe(host);

    return () => {
      disposed = true;
      if (resizeRafId !== null) window.cancelAnimationFrame(resizeRafId);
      observer.disconnect();
      dataSub.dispose();
      selSub.dispose();
      setHasSelection(false);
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
  }, [workspace, hostId, spawnNonce]);

  // Update the palette without restarting the shell.
  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.theme = terminalTheme(theme);
    }
  }, [theme]);

  // Refit & focus when tab becomes visible
  useEffect(() => {
    if (!visible) {
      termRef.current?.blur();
      return;
    }
    const raf = window.requestAnimationFrame(() => {
      if (!visibleRef.current) return;
      syncSize();
      termRef.current?.focus();
    });
    return () => window.cancelAnimationFrame(raf);
  }, [visible, syncSize]);

  const handleAttachClick = () => {
    if (!onAttachToChat) return;
    const snap = readSnapshot();
    if (!snap) {
      setAttachFeedback("No output yet");
    } else {
      onAttachToChat(snap);
      setAttachFeedback(
        snap.isSelection ? `Added selection (${snap.lineCount}L)` : `Added ${snap.lineCount}L`
      );
    }
    if (feedbackTimerRef.current !== null) {
      window.clearTimeout(feedbackTimerRef.current);
    }
    feedbackTimerRef.current = window.setTimeout(() => {
      setAttachFeedback(null);
      feedbackTimerRef.current = null;
    }, 1500);
  };

  const wsLeaf = workspace.split(/[\\/]/).filter(Boolean).pop() || workspace;

  return (
    <div className="wb-terminal-container">
      <div className="wb-terminal-toolbar">
        <div className="wb-terminal-toolbar-left">
          <TerminalIcon size={11} color="var(--text-3)" />
          <span className="mono wb-terminal-cwd" title={workspace}>
            {wsLeaf}
          </span>
        </div>
        <div className="wb-terminal-toolbar-actions">
          {attachFeedback && (
            <span className="wb-terminal-feedback mono">{attachFeedback}</span>
          )}
          {onAttachToChat && (
            <button
              type="button"
              className={`btn-ghost wb-terminal-action-btn ${hasSelection ? "accent" : ""}`}
              onClick={handleAttachClick}
              title={
                hasSelection
                  ? "Attach selected terminal text to chat (or type @terminal)"
                  : "Attach recent terminal output to chat (or type @terminal)"
              }
            >
              <AtSign size={11} />
              <span>{hasSelection ? "Send selection" : "Send to chat"}</span>
            </button>
          )}
          <button
            type="button"
            className="btn-ghost wb-terminal-icon-btn"
            onClick={() => {
              termRef.current?.clear();
              termRef.current?.focus();
            }}
            title="Clear terminal buffer"
          >
            <Eraser size={11} />
          </button>
        </div>
      </div>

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
    </div>
  );
};
