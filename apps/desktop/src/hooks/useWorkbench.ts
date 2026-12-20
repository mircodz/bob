import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/tauri";
import type { WorkbenchKind, WorkbenchTab } from "../components/RightWorkbench";
import type { TerminalPaneHandle, TerminalSnapshot } from "../components/TerminalPane";
import type { GitStatusDto } from "../types/bob";

interface UseWorkbenchParams {
  activeHostId: string;
  activeWorkspace: string | null;
  defaultWorkspace: string | undefined;
  viewSequence: number | undefined;
  onEnterSessionsNav: () => void;
}

export function useWorkbench({
  activeHostId,
  activeWorkspace,
  defaultWorkspace,
  viewSequence,
  onEnterSessionsNav,
}: UseWorkbenchParams) {
  const [agentsOpen, setAgentsOpen] = useState(false);
  const [workbenchTabs, setWorkbenchTabs] = useState<WorkbenchTab[]>([]);
  const [activeWorkbenchTabId, setActiveWorkbenchTabId] = useState<string | null>(null);
  const [gitStatus, setGitStatus] = useState<GitStatusDto | null>(null);

  const workbenchTabsRef = useRef<WorkbenchTab[]>(workbenchTabs);
  workbenchTabsRef.current = workbenchTabs;
  const activeWorkspaceRef = useRef<string | null>(activeWorkspace);
  activeWorkspaceRef.current = activeWorkspace;
  const activeHostIdRef = useRef<string>(activeHostId);
  activeHostIdRef.current = activeHostId;
  const onEnterSessionsNavRef = useRef(onEnterSessionsNav);
  onEnterSessionsNavRef.current = onEnterSessionsNav;

  const nextTerminalNumberRef = useRef(1);
  const nextPathTokenRef = useRef(1);
  const terminalHandlesRef = useRef<Map<string, TerminalPaneHandle>>(new Map());
  const gitTimerRef = useRef<number | null>(null);
  const lastGitWorkspaceRef = useRef<string | null>(null);

  const openWorkbenchKind = useCallback(
    (kind: WorkbenchKind, initialPath?: string | null) => {
      onEnterSessionsNavRef.current();
      setAgentsOpen(true);
      const current = workbenchTabsRef.current;
      if (kind !== "terminal") {
        const existing = current.find((t) => t.kind === kind);
        if (existing) {
          setActiveWorkbenchTabId(existing.id);
          if (initialPath !== undefined) {
            const token = nextPathTokenRef.current++;
            setWorkbenchTabs((prev) =>
              prev.map((t) =>
                t.id === existing.id ? { ...t, initialPath, initialPathToken: token } : t
              )
            );
          }
          return;
        }
        const title =
          kind === "agents"
            ? "Agents"
            : kind === "files"
              ? "Files"
              : kind === "jobs"
                ? "Jobs"
                : "Diffs";
        const id = `${kind}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
        const nextTab: WorkbenchTab = {
          id,
          kind,
          title,
          initialPath,
          initialPathToken:
            initialPath !== undefined ? nextPathTokenRef.current++ : undefined,
        };
        setWorkbenchTabs((prev) =>
          prev.some((t) => t.kind === kind) ? prev : [...prev, nextTab]
        );
        setActiveWorkbenchTabId(id);
        return;
      }
      const num = nextTerminalNumberRef.current++;
      const id = `terminal-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      const title = num > 1 ? `Terminal ${num}` : "Terminal";
      const nextTab: WorkbenchTab = {
        id,
        kind: "terminal",
        title,
        workspace: activeWorkspaceRef.current ?? defaultWorkspace ?? "",
        hostId: activeHostIdRef.current,
        terminalNumber: num,
      };
      setWorkbenchTabs((prev) => [...prev, nextTab]);
      setActiveWorkbenchTabId(id);
    },
    [defaultWorkspace]
  );

  const closeWorkbenchTab = useCallback((id: string) => {
    const current = workbenchTabsRef.current;
    const idx = current.findIndex((t) => t.id === id);
    if (idx < 0) return;
    const next = current.filter((t) => t.id !== id);
    if (!next.some((t) => t.kind === "terminal")) {
      nextTerminalNumberRef.current = 1;
    }
    setWorkbenchTabs(next);
    setActiveWorkbenchTabId((cur) => {
      if (cur !== id) return cur;
      if (next.length === 0) return null;
      return next[Math.min(idx, next.length - 1)].id;
    });
  }, []);

  const renameWorkbenchTab = useCallback((id: string, title: string) => {
    setWorkbenchTabs((prev) =>
      prev.map((t) => (t.id === id && t.title !== title ? { ...t, title } : t))
    );
  }, []);

  const resetWorkbench = useCallback(() => {
    setWorkbenchTabs([]);
    setActiveWorkbenchTabId(null);
    nextTerminalNumberRef.current = 1;
    setGitStatus(null);
    lastGitWorkspaceRef.current = null;
  }, []);

  const activeSessionWorkspace = activeWorkspace ?? "";
  useEffect(() => {
    setWorkbenchTabs((prev) =>
      prev.some((t) => t.initialPath !== undefined)
        ? prev.map((t) =>
            t.initialPath !== undefined ? { ...t, initialPath: undefined } : t
          )
        : prev
    );
  }, [activeSessionWorkspace]);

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
      if (tabId) {
        return terminalHandlesRef.current.get(tabId)?.readSnapshot() ?? null;
      }
      const tabs = workbenchTabsRef.current.filter((t) => t.kind === "terminal");
      if (tabs.length === 0) return null;
      const active =
        tabs.find((t) => t.id === activeWorkbenchTabId) ?? tabs[tabs.length - 1];
      return terminalHandlesRef.current.get(active.id)?.readSnapshot() ?? null;
    },
    [activeWorkbenchTabId]
  );

  const refreshGitStatus = useCallback(
    async (workspaceOverride?: string, hostOverride?: string) => {
      const ws = workspaceOverride ?? activeWorkspaceRef.current;
      const host = hostOverride ?? activeHostIdRef.current;
      if (!ws) {
        setGitStatus(null);
        return;
      }
      try {
        const status = await api.getGitStatus(ws, host);
        if (activeWorkspaceRef.current === ws && activeHostIdRef.current === host) {
          setGitStatus(status);
        }
      } catch {
        if (activeWorkspaceRef.current === ws && activeHostIdRef.current === host) {
          setGitStatus(null);
        }
      }
    },
    []
  );

  // Refresh git status when active workspace/host changes or view sequence settles.
  useEffect(() => {
    const ws = activeWorkspace ?? null;
    const key = ws ? `${activeHostId}:${ws}` : null;
    if (!ws || !key) {
      lastGitWorkspaceRef.current = null;
      setGitStatus(null);
      return;
    }
    if (lastGitWorkspaceRef.current !== key) {
      lastGitWorkspaceRef.current = key;
      setGitStatus(null);
    }
    if (gitTimerRef.current !== null) {
      window.clearTimeout(gitTimerRef.current);
    }
    gitTimerRef.current = window.setTimeout(() => {
      gitTimerRef.current = null;
      void refreshGitStatus(ws, activeHostId);
    }, 320);
    return () => {
      if (gitTimerRef.current !== null) {
        window.clearTimeout(gitTimerRef.current);
        gitTimerRef.current = null;
      }
    };
  }, [activeHostId, activeWorkspace, viewSequence, refreshGitStatus]);

  return {
    agentsOpen,
    setAgentsOpen,
    workbenchTabs,
    workbenchTabsRef,
    activeWorkbenchTabId,
    setActiveWorkbenchTabId,
    openWorkbenchKind,
    closeWorkbenchTab,
    renameWorkbenchTab,
    resetWorkbench,
    terminalHandlesRef,
    registerTerminalHandle,
    readTerminalSnapshotById,
    gitStatus,
    refreshGitStatus,
  };
}
