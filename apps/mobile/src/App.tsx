import React, { useCallback, useEffect, useRef, useState } from "react";
import { ThemePicker } from "@bob/ui/components/ThemePicker";
import { useTheme } from "@bob/ui/utils/themes";
import type { OpenedSessionDto, SessionStatusEventDto } from "@bob/ui/types/bob";
import {
  remoteApi,
  type ConnectionStateEvent,
  type PairedMachine,
} from "./api/remote";
import { MobileTerminal } from "./components/MobileTerminal";
import type { WorkspaceSelection } from "./components/WorkspaceViews";
import { ChatScreen } from "./screens/ChatScreen";
import { MachinesScreen } from "./screens/MachinesScreen";
import { SessionsScreen } from "./screens/SessionsScreen";

type Route =
  | { kind: "machines" }
  | { kind: "sessions" }
  | { kind: "chat"; key: string; hostId: string; sessionId: string;
      selection: React.RefObject<WorkspaceSelection>; initialOpened?: OpenedSessionDto };

type TerminalSlot = { key: string; hostId: string; sessionId: string; workspace: string };

const THEME_KEY = "bob-mobile-theme";
const LAST_MACHINE_KEY = "bob-mobile-last-machine";

export const App: React.FC = () => {
  const { theme, setTheme } = useTheme(THEME_KEY);
  const picker = useRef<HTMLDialogElement>(null);

  return (
    <>
      <Screens onOpenSettings={() => picker.current?.showModal()} />
      <dialog ref={picker} className="mobile-dialog" aria-label="Settings"
        onClick={event => { if (event.target === event.currentTarget) picker.current?.close(); }}>
        <div className="mobile-sheet">
          <div className="mobile-sheet-head"><span className="mobile-sheet-title">Settings</span></div>
          <div className="mobile-sheet-body">
            <ThemePicker theme={theme} onChange={setTheme} />
            <button type="button" className="btn-primary" onClick={() => picker.current?.close()}>Done</button>
          </div>
        </div>
      </dialog>
    </>
  );
};

const Screens: React.FC<{ onOpenSettings: () => void }> = ({ onOpenSettings }) => {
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
  const selections = useRef(new Map<string, Map<string, React.RefObject<WorkspaceSelection>>>());
  const [terminals, setTerminals] = useState<TerminalSlot[]>([]);
  const [visibleTerminal, setVisibleTerminal] = useState<string | null>(null);
  const autoConnectTried = useRef(false);
  const connectReqIdRef = useRef(0);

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

  const handleReconnect = async () => {
    const endpointId = connection.machine?.endpoint_id;
    if (endpointId) {
      await connectToMachine(endpointId);
    } else {
      setRoute({ kind: "machines" });
    }
  };

  const openChat = (sessionId: string, initialOpened?: OpenedSessionDto) => {
    const hostId = connection.machine?.endpoint_id;
    if (!hostId) return;
    const key = JSON.stringify([hostId, sessionId]);
    const bySession = selections.current.get(hostId) ?? new Map<string, React.RefObject<WorkspaceSelection>>();
    const selection = bySession.get(sessionId) ?? { current: {} };
    bySession.set(sessionId, selection);
    selections.current.set(hostId, bySession);
    setVisibleTerminal(null);
    setRoute({ kind: "chat", key, hostId, sessionId, selection, initialOpened });
  };
  const openCreated = (opened: OpenedSessionDto) => openChat(opened.session.id, opened);

  let screen: React.ReactNode;
  if (route.kind === "chat") {
    screen = (
      <ChatScreen
        key={route.key}
        selectionRef={route.selection}
        onOpenTerminal={(workspace) => {
          const { key, hostId, sessionId } = route;
          setTerminals(prev => prev.some(slot => slot.key === key) ? prev : [...prev, { key, hostId, sessionId, workspace }]);
          setVisibleTerminal(key);
        }}
        sessionId={route.sessionId}
        initialOpened={route.initialOpened}
        connection={connection}
        onBack={() => setRoute({ kind: "sessions" })}
        onOpenForkedSession={openCreated}
        onReconnect={handleReconnect}
      />
    );
  } else if (route.kind === "sessions") {
    screen = (
      <SessionsScreen
        connection={connection}
        sessionStatuses={sessionStatuses}
        onOpenSettings={onOpenSettings}
        onOpenMachines={() => setRoute({ kind: "machines" })}
        onReconnect={handleReconnect}
        onOpenSession={openChat}
        onCreatedSession={openCreated}
      />
    );
  } else {
    screen = (
      <MachinesScreen
        machines={machines}
        connection={connection}
        onOpenSettings={onOpenSettings}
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
        onConnect={async endpointId => {
          if (connection.state === "connected" && connection.machine?.endpoint_id === endpointId) {
            setRoute({ kind: "sessions" });
          } else {
            await connectToMachine(endpointId);
          }
        }}
        onRemove={async endpointId => {
          await remoteApi.removeMachine(endpointId);
          setTerminals(prev => prev.filter(slot => slot.hostId !== endpointId));
          selections.current.delete(endpointId);
          await refreshMachines();
        }}
      />
    );
  }

  const shown = route.kind === "chat" && route.key === visibleTerminal ? visibleTerminal : null;
  return (
    <>
      <div inert={shown !== null}>{screen}</div>
      {terminals.map(({ key, ...slot }) => (
        <MobileTerminal key={key} {...slot} visible={key === shown}
          onHide={() => setVisibleTerminal(null)}
          onClose={() => {
            setVisibleTerminal(null);
            setTerminals(prev => prev.filter(item => item.key !== key));
          }} />
      ))}
    </>
  );
};
