import React, { useCallback, useEffect, useRef, useState } from "react";
import type { OpenedSessionDto, SessionStatusEventDto } from "@bob/ui/types/bob";
import {
  remoteApi,
  type ConnectionStateEvent,
  type PairedMachine,
} from "./api/remote";
import { ChatScreen } from "./screens/ChatScreen";
import { MachinesScreen } from "./screens/MachinesScreen";
import { SessionsScreen } from "./screens/SessionsScreen";

type Route =
  | { kind: "machines" }
  | { kind: "sessions" }
  | { kind: "chat"; sessionId: string; initialOpened?: OpenedSessionDto | null };

const THEME_KEY = "bob-mobile-theme";
const LAST_MACHINE_KEY = "bob-mobile-last-machine";

function loadInitialTheme(): "dark" | "light" {
  try {
    const saved = localStorage.getItem(THEME_KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {}
  return window.matchMedia?.("(prefers-color-scheme: light)").matches
    ? "light"
    : "dark";
}

export const App: React.FC = () => {
  const [theme, setTheme] = useState<"dark" | "light">(loadInitialTheme);
  const [route, setRoute] = useState<Route>({ kind: "machines" });
  const [machines, setMachines] = useState<PairedMachine[]>([]);
  const [connection, setConnection] = useState<ConnectionStateEvent>({
    state: "disconnected",
    machine: null,
    machine_info: null,
    error: null,
  });
  const [sessionStatuses, setSessionStatuses] = useState<
    Record<string, SessionStatusEventDto>
  >({});
  const autoConnectTried = useRef(false);
  const connectReqIdRef = useRef(0);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    try {
      localStorage.setItem(THEME_KEY, theme);
    } catch {}
  }, [theme]);

  const refreshMachines = useCallback(async () => {
    try {
      const list = await remoteApi.listMachines();
      setMachines(list);
      return list;
    } catch {
      return [];
    }
  }, []);

  const connectToMachine = useCallback(
    async (endpointId: string) => {
      const reqId = ++connectReqIdRef.current;
      const status = await remoteApi.connectMachine(endpointId);
      if (connectReqIdRef.current !== reqId) return;
      setConnection(status);
      try {
        localStorage.setItem(LAST_MACHINE_KEY, endpointId);
      } catch {}
      await refreshMachines();
      if (connectReqIdRef.current !== reqId) return;
      setRoute((prev) => (prev.kind === "machines" ? { kind: "sessions" } : prev));
    },
    [refreshMachines]
  );

  // Initial load: fetch paired machines and auto-connect to the last used one
  useEffect(() => {
    let disposed = false;
    let unlistenConn: (() => void) | null = null;
    let unlistenStatus: (() => void) | null = null;

    remoteApi
      .onConnectionState((ev) => {
        if (!disposed) setConnection(ev);
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenConn = fn;
      })
      .catch(() => {});

    remoteApi
      .onSessionStatus((ev) => {
        if (!disposed) {
          setSessionStatuses((prev) => ({ ...prev, [ev.session_id]: ev }));
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenStatus = fn;
      })
      .catch(() => {});

    (async () => {
      const [list, status] = await Promise.all([
        refreshMachines(),
        remoteApi.connectionStatus().catch(() => null),
      ]);
      if (disposed) return;
      if (status && status.state === "connected") {
        setConnection(status);
        setRoute({ kind: "sessions" });
        return;
      }
      if (!autoConnectTried.current && list.length > 0) {
        autoConnectTried.current = true;
        let preferred: string | null = null;
        try {
          preferred = localStorage.getItem(LAST_MACHINE_KEY);
        } catch {}
        const target =
          list.find((m) => m.endpoint_id === preferred) ?? list[0];
        if (target && !disposed) {
          connectToMachine(target.endpoint_id).catch(() => {});
        }
      }
    })();

    return () => {
      disposed = true;
      unlistenConn?.();
      unlistenStatus?.();
    };
  }, [refreshMachines, connectToMachine]);

  const handleToggleTheme = () =>
    setTheme((prev) => (prev === "dark" ? "light" : "dark"));

  const handleReconnect = async () => {
    const endpointId = connection.machine?.endpoint_id;
    if (endpointId) {
      await connectToMachine(endpointId);
    } else {
      setRoute({ kind: "machines" });
    }
  };

  if (route.kind === "chat") {
    return (
      <ChatScreen
        key={route.sessionId}
        sessionId={route.sessionId}
        initialOpened={route.initialOpened}
        connection={connection}
        theme={theme}
        onToggleTheme={handleToggleTheme}
        onBack={() => setRoute({ kind: "sessions" })}
        onOpenForkedSession={(opened) =>
          setRoute({
            kind: "chat",
            sessionId: opened.session.id,
            initialOpened: opened,
          })
        }
        onReconnect={handleReconnect}
      />
    );
  }

  if (route.kind === "sessions") {
    return (
      <SessionsScreen
        connection={connection}
        theme={theme}
        sessionStatuses={sessionStatuses}
        onToggleTheme={handleToggleTheme}
        onOpenMachines={() => setRoute({ kind: "machines" })}
        onReconnect={handleReconnect}
        onOpenSession={(sessionId) => setRoute({ kind: "chat", sessionId })}
        onCreatedSession={(opened) =>
          setRoute({
            kind: "chat",
            sessionId: opened.session.id,
            initialOpened: opened,
          })
        }
      />
    );
  }

  return (
    <MachinesScreen
      machines={machines}
      connection={connection}
      theme={theme}
      onToggleTheme={handleToggleTheme}
      onPaired={async (status) => {
        setConnection(status);
        if (status.machine) {
          try {
            localStorage.setItem(LAST_MACHINE_KEY, status.machine.endpoint_id);
          } catch {}
        }
        await refreshMachines();
        setRoute({ kind: "sessions" });
      }}
      onConnect={connectToMachine}
      onRemove={async (endpointId) => {
        await remoteApi.removeMachine(endpointId);
        await refreshMachines();
      }}
    />
  );
};
