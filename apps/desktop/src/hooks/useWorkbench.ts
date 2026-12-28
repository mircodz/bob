import { useCallback, useEffect, useMemo, useRef, useState, type SetStateAction } from "react";
import { api } from "../api/tauri";
import type { WorkbenchKind, WorkbenchTab } from "../components/RightWorkbench";
import type { OpenTab } from "../components/TabBar";
import type { TerminalPaneHandle, TerminalSnapshot } from "../components/TerminalPane";
import type { GitStatusDto } from "../types/bob";

interface UseWorkbenchParams {
  openTabs: OpenTab[];
  activeSessionId: string | null;
  activeHostId: string;
  activeWorkspace: string | null;
  viewSequence: number | undefined;
  onEnterSessionsNav: () => void;
}

interface SessionWorkbench {
  open: boolean;
  tabs: WorkbenchTab[];
  activeId: string | null;
  nextTerminal: number;
}

const emptyWorkbench: SessionWorkbench = {
  open: false,
  tabs: [],
  activeId: null,
  nextTerminal: 1,
};

function ownerKey(hostId: string, sessionId: string) {
  return JSON.stringify([hostId, sessionId]);
}

export function useWorkbench({
  openTabs,
  activeSessionId,
  activeHostId,
  activeWorkspace,
  viewSequence,
  onEnterSessionsNav,
}: UseWorkbenchParams) {
  const [workbenches, setWorkbenches] = useState(() => new Map<string, SessionWorkbench>());
  const owners = useMemo(
    () => new Set(openTabs.map((t) => ownerKey(t.hostId || "local", t.sessionId))),
    [openTabs]
  );
  const activeKey = activeSessionId && ownerKey(activeHostId, activeSessionId);
  const current = activeKey && owners.has(activeKey) ? workbenches.get(activeKey) : null;
  const { open: agentsOpen, tabs: workbenchTabs, activeId: activeWorkbenchTabId } =
    current ?? emptyWorkbench;
  const workbenchTabsRef = useRef(workbenchTabs);
  workbenchTabsRef.current = workbenchTabs;
  const nextId = useRef(1);
  const terminalHandlesRef = useRef(new Map<string, TerminalPaneHandle>());

  // Only the pane bodies survive session switches. Closing a session drops its
  // panes (and therefore its PTYs), including when there is no active session.
  const mountedTabs = useMemo(
    () => Array.from(owners).flatMap((key) => workbenches.get(key)?.tabs ?? []),
    [owners, workbenches]
  );
  useEffect(() => {
    setWorkbenches((prev) => {
      const closed = Array.from(prev.keys()).filter((key) => !owners.has(key));
      if (!closed.length) return prev;
      const next = new Map(prev);
      for (const key of closed) next.delete(key);
      return next;
    });
  }, [owners]);

  const updateActive = useCallback((update: (state: SessionWorkbench) => SessionWorkbench) => {
    if (!activeKey || !owners.has(activeKey)) return;
    setWorkbenches((prev) => {
      const state = prev.get(activeKey) ?? emptyWorkbench;
      const next = update(state);
      return state === next ? prev : new Map(prev).set(activeKey, next);
    });
  }, [activeKey, owners]);

  const setAgentsOpen = useCallback((value: SetStateAction<boolean>) => {
    updateActive((state) => ({
      ...state,
      open: typeof value === "function" ? value(state.open) : value,
    }));
  }, [updateActive]);

  const setActiveWorkbenchTabId = useCallback((activeId: string | null) => {
    updateActive((state) => ({ ...state, activeId }));
  }, [updateActive]);

  const openWorkbenchKind = useCallback(
    (kind: WorkbenchKind, initialPath?: string | null) => {
      if (!activeSessionId || (kind === "terminal" && !activeWorkspace)) return;
      onEnterSessionsNav();
      const token = nextId.current++;
      updateActive((state) => {
        const existing = kind !== "terminal" && state.tabs.find((t) => t.kind === kind);
        if (existing) {
          const tabs = initialPath === undefined ? state.tabs : state.tabs.map((tab) =>
            tab === existing ? { ...tab, initialPath, initialPathToken: token } : tab
          );
          return { ...state, open: true, tabs, activeId: existing.id };
        }
        const num = state.nextTerminal;
        const tab: WorkbenchTab = {
          id: `${kind}-${token}`,
          kind,
          title: kind === "terminal" && num > 1 ? `Terminal ${num}` : kind[0].toUpperCase() + kind.slice(1),
          initialPath,
          initialPathToken: initialPath === undefined ? undefined : token,
          workspace: activeWorkspace ?? "",
          hostId: activeHostId,
          sessionId: activeSessionId,
          terminalNumber: kind === "terminal" ? num : undefined,
        };
        return {
          open: true,
          tabs: [...state.tabs, tab],
          activeId: tab.id,
          nextTerminal: kind === "terminal" ? num + 1 : num,
        };
      });
    },
    [activeHostId, activeSessionId, activeWorkspace, onEnterSessionsNav, updateActive]
  );

  const closeWorkbenchTab = useCallback((id: string) => {
    updateActive((state) => {
      const idx = state.tabs.findIndex((t) => t.id === id);
      if (idx < 0) return state;
      const tabs = state.tabs.filter((t) => t.id !== id);
      return {
        ...state,
        tabs,
        activeId: state.activeId === id ? (tabs[idx] ?? tabs[idx - 1])?.id ?? null : state.activeId,
        nextTerminal: tabs.some((t) => t.kind === "terminal") ? state.nextTerminal : 1,
      };
    });
  }, [updateActive]);

  // Spawn may finish after the user has switched to another session.
  const renameWorkbenchTab = useCallback((tab: WorkbenchTab, title: string) => {
    const key = ownerKey(tab.hostId, tab.sessionId);
    setWorkbenches((prev) => {
      const state = prev.get(key);
      if (!state || !state.tabs.some((t) => t.id === tab.id && t.title !== title)) return prev;
      const tabs = state.tabs.map((t) => t.id === tab.id ? { ...t, title } : t);
      return new Map(prev).set(key, { ...state, tabs });
    });
  }, []);

  const registerTerminalHandle = useCallback(
    (tabId: string, handle: TerminalPaneHandle | null) => {
      if (handle) {
        terminalHandlesRef.current.set(tabId, handle);
      } else {
        terminalHandlesRef.current.delete(tabId);
      }
    },
    []
  );

  const readTerminalSnapshotById = useCallback(
    (tabId?: string): TerminalSnapshot | null => {
      const tabs = workbenchTabsRef.current.filter((t) => t.kind === "terminal");
      const target = tabId !== undefined
        ? tabs.find((t) => t.id === tabId)
        : tabs.find((t) => t.id === activeWorkbenchTabId) ?? tabs[tabs.length - 1];
      return target ? terminalHandlesRef.current.get(target.id)?.readSnapshot() ?? null : null;
    },
    [activeWorkbenchTabId]
  );

  const [git, setGit] = useState<{ key: string; status: GitStatusDto | null } | null>(null);
  const gitKey = JSON.stringify([activeKey, activeWorkspace]);
  const currentGitKey = useRef(gitKey);
  const statusRequest = useRef(0);
  currentGitKey.current = gitKey;
  const refreshGitStatus = useCallback(async () => {
    if (!activeWorkspace || currentGitKey.current !== gitKey) return;
    const request = ++statusRequest.current;
    const status = await api.getGitStatus(activeWorkspace, activeHostId).catch(() => null);
    if (currentGitKey.current === gitKey && request === statusRequest.current) {
      setGit({ key: gitKey, status });
    }
  }, [activeHostId, activeWorkspace, gitKey]);

  useEffect(() => {
    if (!activeWorkspace) return;
    // A manual refresh during the debounce already covers this view update.
    const request = statusRequest.current;
    const timer = window.setTimeout(() => {
      if (request === statusRequest.current) void refreshGitStatus();
    }, 320);
    return () => window.clearTimeout(timer);
  }, [activeWorkspace, viewSequence, refreshGitStatus]);

  return {
    agentsOpen,
    setAgentsOpen,
    workbenchTabs,
    mountedTabs,
    workbenchTabsRef,
    activeWorkbenchTabId,
    setActiveWorkbenchTabId,
    openWorkbenchKind,
    closeWorkbenchTab,
    renameWorkbenchTab,
    registerTerminalHandle,
    readTerminalSnapshotById,
    gitStatus: git?.key === gitKey ? git.status : null,
    refreshGitStatus,
  };
}
