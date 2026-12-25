import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronLeft, RotateCcw, X } from "lucide-react";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { remoteApi } from "../api/remote";
import "./MobileTerminal.css";

interface MobileTerminalProps {
  sessionId: string;
  workspace: string;
  hostId?: string | null;
  visible: boolean;
  onHide: () => void;
  onClose: () => void;
}

const keys = [
  ["Esc", "\x1b"], ["Tab", "\t"], ["Ctrl+C", "\x03"],
  ["←", "\x1b[D"], ["↑", "\x1b[A"], ["↓", "\x1b[B"], ["→", "\x1b[C"],
] as const;

function terminalTheme(): ITheme {
  const style = getComputedStyle(document.documentElement);
  const token = (name: string) => style.getPropertyValue(name).trim();
  return {
    background: token("--bg-canvas"),
    foreground: token("--text"),
    cursor: token("--terminal-cursor") || token("--accent-text"),
    cursorAccent: token("--bg-canvas"),
    selectionBackground: token("--terminal-selection") || token("--focus-ring"),
    red: token("--red-text"),
    green: token("--green-text"),
    yellow: token("--amber-text"),
    blue: token("--accent-text"),
  };
}

export function MobileTerminal({
  sessionId, workspace, hostId, visible, onHide, onClose,
}: MobileTerminalProps) {
  const panel = useRef<HTMLElement>(null);
  const host = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal>(null);
  const [attempt, setAttempt] = useState(0);
  const [ready, setReady] = useState(false);
  const [stopped, setStopped] = useState("");

  // A software keyboard can shrink and pan the visual viewport without resizing 100dvh.
  useLayoutEffect(() => {
    if (!visible) {
      terminal.current?.blur();
      return;
    }
    const viewport = window.visualViewport;
    const element = panel.current;
    if (!viewport || !element) return;
    const layout = () => {
      element.style.top = `${viewport.offsetTop}px`;
      element.style.height = `${viewport.height}px`;
    };
    layout();
    viewport.addEventListener("resize", layout);
    viewport.addEventListener("scroll", layout);
    return () => {
      viewport.removeEventListener("resize", layout);
      viewport.removeEventListener("scroll", layout);
    };
  }, [visible]);

  useEffect(() => {
    const element = host.current!;
    const id = crypto.randomUUID?.() ?? crypto.getRandomValues(new Uint32Array(4)).join("-");
    const term = new Terminal({
      fontFamily: getComputedStyle(element).getPropertyValue("--font-mono"),
      fontSize: 13, lineHeight: 1.25, scrollback: 3000,
      minimumContrastRatio: 4.5, theme: terminalTheme(), disableStdin: true,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    terminal.current = term;
    setStopped("");
    setReady(false);

    let disposed = false;
    let ended = false;
    let listening = false;
    let spawned = false;
    let connected = false;
    let unlistenOutput: (() => void) | undefined;
    let unlistenExit: (() => void) | undefined;
    const kill = () => void remoteApi.ptyKill(id).catch(() => {});
    const stop = (reason: string) => {
      if (disposed || ended) return;
      ended = true;
      connected = false;
      term.options.disableStdin = true;
      term.blur();
      setReady(false);
      setStopped(reason);
    };
    const fail = (error: unknown) => {
      if (!disposed && !ended && spawned) kill();
      stop(String(error) || "Shell disconnected");
    };

    // Keep input ordered and coalesce intermediate keyboard sizes over slow connections.
    let cols = 0;
    let rows = 0;
    let pending = "";
    let sending = false;
    const flush = async () => {
      if (sending) return;
      sending = true;
      try {
        while (connected) {
          if (cols !== term.cols || rows !== term.rows) {
            ({ cols, rows } = term);
            await remoteApi.ptyResize(id, cols, rows);
          } else if (pending) {
            const chunk = pending;
            pending = "";
            await remoteApi.ptyWrite(id, chunk);
          } else break;
        }
      } catch (error) {
        fail(error);
      } finally {
        sending = false;
      }
    };
    term.onData((data) => {
      if (!connected) return;
      pending += data;
      void flush();
    });
    term.onResize(flush);

    const start = async () => {
      spawned = true;
      ({ cols, rows } = term);
      await remoteApi.ptySpawn(id, workspace, cols, rows, hostId);
      if (disposed) return kill();
      if (ended) return;
      connected = true;
      term.options.disableStdin = false;
      setReady(true);
      void flush();
    };
    const layout = () => {
      if (disposed || !element.clientWidth || !element.clientHeight) return;
      if (!term.element) term.open(element);
      fit.fit();
      if (listening && !spawned && !ended) void start().catch(fail);
    };
    const resize = new ResizeObserver(layout);
    resize.observe(element);
    const theme = new MutationObserver(() => { term.options.theme = terminalTheme(); });
    theme.observe(document.documentElement, { attributeFilter: ["data-theme"] });

    // The prompt or even an exit can arrive before the spawn call resolves.
    const listen = async () => {
      unlistenOutput = await remoteApi.onPtyOutput((event) => {
        if (event.id !== id || disposed) return;
        term.write(Uint8Array.from(atob(event.data_base64), (c) => c.charCodeAt(0)));
      });
      if (disposed) return unlistenOutput();
      unlistenExit = await remoteApi.onPtyExit((event) => {
        if (event.id === id) stop(event.code == null ? "Shell disconnected" : `Shell exited (${event.code})`);
      });
      if (disposed) return unlistenExit();
      listening = true;
      layout();
    };
    void listen().catch(fail);
    return () => {
      disposed = true;
      connected = false;
      resize.disconnect();
      theme.disconnect();
      unlistenOutput?.();
      unlistenExit?.();
      if (spawned && !ended) kill();
      term.dispose();
      terminal.current = null;
    };
  }, [sessionId, workspace, hostId, attempt]);

  return (
    <section className="mobile-root mobile-terminal" aria-label="Remote terminal" hidden={!visible} ref={panel}>
      <div className="mobile-topbar">
        <button className="btn-ghost mobile-icon-btn" aria-label="Hide terminal" onClick={onHide}>
          <ChevronLeft size={20} />
        </button>
        <div className="mobile-topbar-title">
          <span className="mobile-topbar-heading">Terminal</span>
          <span className="mobile-topbar-sub">{workspace}</span>
        </div>
        <button className="btn-ghost mobile-icon-btn" aria-label="Close terminal" onClick={onClose}>
          <X size={19} />
        </button>
      </div>
      <div className="mobile-terminal-host" ref={host} onClick={() => ready && terminal.current?.focus()} />
      <div className="mobile-terminal-controls">
        {ready ? keys.map(([label, data]) => (
          <button type="button" className="btn-secondary" key={label}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              const term = terminal.current;
              term?.input(term.modes.applicationCursorKeysMode ? data.replace("[", "O") : data);
              term?.focus();
            }}>
            {label}
          </button>
        )) : (
          <>
            <span role="status">{stopped || "Starting remote shell…"}</span>
            {stopped && (
              <button type="button" className="btn-ghost" onClick={() => setAttempt((n) => n + 1)}>
                <RotateCcw size={15} /> Restart
              </button>
            )}
          </>
        )}
      </div>
    </section>
  );
}
