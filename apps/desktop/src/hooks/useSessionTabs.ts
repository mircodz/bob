import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  getSessionHost,
  registerSessionHost,
  setActiveSessionHost,
  setActiveSidebarHost,
  type LspServerHealthDto,
  type MachineStatusDto,
} from "../api/tauri";
import type { OpenTab } from "../components/TabBar";
import type {
  BootstrapDto,
  Entry,
  LiveSnapshotDto,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionMode,
  ProviderAuthStatusDto,
  ReasoningEffort,
  SessionSummary,
  SessionTabStatus,
  ThreadTurn,
  View,
  WorkspaceGroupDto,
} from "../types/bob";
import type {
  ComposerDraftSnapshot,
  PendingImage,
  PendingTerminal,
} from "../utils/composer";
import { extractTodosFromEntries } from "../utils/format";
import { createModelReader, modelUnavailable } from "../utils/modelCatalog";
import {
  groupSessionsByWorkspace,
  readNotificationPreferences,
} from "../utils/storage";
import {
  acceptsRefresh,
  acceptsSnapshot,
  collectCommittedOperations,
  combineTranscriptEntries,
  deriveQueuedMessages,
  hasEarlierHistory,
  mergeDisplacedEntries,
  NEWER_PAGE_SIZE,
  OLDER_PAGE_SIZE,
  PAGE_SIZE,
  selectLiveAttempt,
} from "../utils/transcript";

export interface TabState {
  hostId: string;
  hostName?: string;
  opened: OpenedSessionDto;
  selectedThreadId: string;
  view: View;
  olderEntries: Entry[];
  newerEntries: Entry[];
  hasMoreBefore: boolean;
  hasMoreAfter: boolean;
  metadata: MetadataSnapshot | null;
  models: ModelInfo[];
  live: LiveSnapshotDto | null;
  draft: string;
  pendingImages: PendingImage[];
  pendingTerminals: PendingTerminal[];
}

export interface DraftAdapter {
  readDraftSnapshot: () => ComposerDraftSnapshot;
  restoreDraftSnapshot: (snapshot: ComposerDraftSnapshot, syncCursor: boolean) => void;
  resetDraft: () => void;
}

interface UseSessionTabsParams {
  draftAdapter: DraftAdapter;
  onAllTabsClosed: () => void;
  onClearThreadOverlays: () => void;
  onUnwindDraft: (text: string) => void;
  onError: (msg: string | null) => void;
  onEnterSessionsNav: () => void;
}

export function useSessionTabs({
  draftAdapter,
  onAllTabsClosed,
  onClearThreadOverlays,
  onUnwindDraft,
  onError,
  onEnterSessionsNav,
}: UseSessionTabsParams) {
  const [machines, setMachines] = useState<MachineStatusDto[]>([]);
  const [sidebarHostId, setSidebarHostId] = useState<string>("local");
  const [switchingHost, setSwitchingHost] = useState(false);
  const [workspaceGroups, setWorkspaceGroups] = useState<
    Record<string, WorkspaceGroupDto>
  >({});
  const [bootstrap, setBootstrap] = useState<BootstrapDto | null>(null);
  const [authStatus, setAuthStatus] = useState<ProviderAuthStatusDto | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [activeIds, setActiveIds] = useState<Set<string>>(new Set());
  const [nextBefore, setNextBefore] = useState<number | null>(null);
  const [search, setSearch] = useState("");
  const [loadingSessions, setLoadingSessions] = useState(true);

  const [openTabs, setOpenTabs] = useState<OpenTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);

  const [opened, setOpened] = useState<OpenedSessionDto | null>(null);
  const [selectedThreadId, setSelectedThreadId] = useState<string>("");
  const [view, setView] = useState<View | null>(null);
  const [olderEntries, setOlderEntries] = useState<Entry[]>([]);
  const [newerEntries, setNewerEntries] = useState<Entry[]>([]);
  const [hasMoreBefore, setHasMoreBefore] = useState(false);
  const [hasMoreAfter, setHasMoreAfter] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [loadingNewer, setLoadingNewer] = useState(false);
  const [highlightSequence, setHighlightSequence] = useState<number | null>(null);
  const [highlightToken, setHighlightToken] = useState(0);
  const [highlightAlign, setHighlightAlign] = useState<"center" | "start">("center");
  const [threadTurns, setThreadTurns] = useState<ThreadTurn[] | null>(null);
  const turnsCacheRef = useRef<Map<string, ThreadTurn[]>>(new Map());
  const [metadata, setMetadata] = useState<MetadataSnapshot | null>(null);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const modelReader = useRef<ReturnType<typeof createModelReader> | null>(null);
  const [live, setLive] = useState<LiveSnapshotDto | null>(null);
  const [lspBySession, setLspBySession] = useState<
    Record<string, LspServerHealthDto[]>
  >({});

  const openTabsStorageKeyRef = useRef<string>("bob-open-tabs-v1");
  const initialSearchSyncedRef = useRef(false);
  const loadingNewerRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const windowGeneration = useRef(0);

  const callbacksRef = useRef({
    draftAdapter,
    onAllTabsClosed,
    onClearThreadOverlays,
    onUnwindDraft,
    onError,
    onEnterSessionsNav,
  });
  callbacksRef.current = {
    draftAdapter,
    onAllTabsClosed,
    onClearThreadOverlays,
    onUnwindDraft,
    onError,
    onEnterSessionsNav,
  };

  const selectedThreadRef = useRef(selectedThreadId);
  selectedThreadRef.current = selectedThreadId;
  const openedRef = useRef(opened);
  openedRef.current = opened;
  const activeTabIdRef = useRef(activeTabId);
  activeTabIdRef.current = activeTabId;
  const viewRef = useRef(view);
  viewRef.current = view;
  const olderEntriesRef = useRef(olderEntries);
  olderEntriesRef.current = olderEntries;
  const newerEntriesRef = useRef(newerEntries);
  newerEntriesRef.current = newerEntries;
  const hasMoreBeforeRef = useRef(hasMoreBefore);
  hasMoreBeforeRef.current = hasMoreBefore;
  const hasMoreAfterRef = useRef(hasMoreAfter);
  hasMoreAfterRef.current = hasMoreAfter;
  const metadataRef = useRef(metadata);
  metadataRef.current = metadata;
  const modelsRef = useRef(models);
  modelsRef.current = models;
  const liveRef = useRef(live);
  liveRef.current = live;
  const openTabsRef = useRef(openTabs);
  openTabsRef.current = openTabs;
  const sidebarHostIdRef = useRef(sidebarHostId);
  sidebarHostIdRef.current = sidebarHostId;
  const machinesRef = useRef(machines);
  machinesRef.current = machines;

  const hostNameFor = useCallback((hostId: string): string | undefined => {
    if (!hostId || hostId === "local") return undefined;
    return machinesRef.current.find((m) => m.id === hostId)?.name || hostId.slice(0, 8);
  }, []);

  const lastSeqRef = useRef<number>(-1);
  const refreshTimerRef = useRef<number | null>(null);
  const tabStateRef = useRef<Map<string, TabState>>(new Map());
  const tabStatusRef = useRef<Map<string, SessionTabStatus>>(new Map());
  const tabWaitingCountRef = useRef<Map<string, number>>(new Map());
  const tabsHydratedRef = useRef(false);

  const saveActiveTabState = useCallback(() => {
    const curOpened = openedRef.current;
    const curView = viewRef.current;
    if (!curOpened || !curView || curOpened.session.id !== activeTabIdRef.current) return;
    const draftSnap = callbacksRef.current.draftAdapter.readDraftSnapshot();
    const existingTab = openTabsRef.current.find(
      (t) => t.sessionId === curOpened.session.id
    );
    const prevState = tabStateRef.current.get(curOpened.session.id);
    const hostId = existingTab?.hostId ?? prevState?.hostId ?? getSessionHost(curOpened.session.id);
    const hostName = existingTab?.hostName ?? prevState?.hostName ?? hostNameFor(hostId);
    tabStateRef.current.set(curOpened.session.id, {
      hostId,
      hostName,
      opened: curOpened,
      selectedThreadId: selectedThreadRef.current || curOpened.session.thread,
      view: curView,
      olderEntries: olderEntriesRef.current,
      newerEntries: newerEntriesRef.current,
      hasMoreBefore: hasMoreBeforeRef.current,
      hasMoreAfter: hasMoreAfterRef.current,
      metadata: metadataRef.current,
      models: modelsRef.current,
      live: liveRef.current,
      draft: draftSnap.draft,
      pendingImages: draftSnap.pendingImages,
      pendingTerminals: draftSnap.pendingTerminals,
    });
  }, []);

  const upsertTabMeta = useCallback(
    (
      session: OpenedSessionDto["session"],
      mode: OpenedSessionDto["mode"],
      markRead = false,
      hostIdOverride?: string,
      hostNameOverride?: string
    ) => {
      const resolvedHostId = hostIdOverride ?? getSessionHost(session.id);
      registerSessionHost(session.id, resolvedHostId);
      const resolvedHostName =
        hostNameOverride ?? (resolvedHostId === "local" ? undefined : hostNameFor(resolvedHostId));
      setOpenTabs((prev) => {
        const idx = prev.findIndex((t) => t.sessionId === session.id);
        if (idx >= 0) {
          const next = [...prev];
          next[idx] = {
            ...next[idx],
            hostId: resolvedHostId,
            hostName: resolvedHostName ?? next[idx].hostName,
            title: session.title || next[idx].title,
            workspace: session.workspace || next[idx].workspace,
            mode,
            unread: markRead ? false : next[idx].unread,
          };
          return next;
        }
        return [
          ...prev,
          {
            sessionId: session.id,
            hostId: resolvedHostId,
            hostName: resolvedHostName,
            title: session.title || "Untitled session",
            workspace: session.workspace,
            mode,
            status: "idle",
            waitingCount: 0,
            unread: false,
          },
        ];
      });
    },
    [hostNameFor]
  );

  const restoreTabState = useCallback((state: TabState) => {
    windowGeneration.current++;
    registerSessionHost(state.opened.session.id, state.hostId);
    setActiveSessionHost(state.hostId);
    setActiveTabId(state.opened.session.id);
    setOpened(state.opened);
    setSelectedThreadId(state.selectedThreadId);
    setView(state.view);
    setOlderEntries(state.olderEntries);
    setNewerEntries(state.newerEntries);
    setHasMoreBefore(state.hasMoreBefore);
    setHasMoreAfter(state.hasMoreAfter);
    setHighlightSequence(null);
    setMetadata(state.metadata);
    setModels(state.models);
    setLive(state.live);
    callbacksRef.current.draftAdapter.restoreDraftSnapshot(
      {
        draft: state.draft,
        pendingImages: state.pendingImages,
        pendingTerminals: state.pendingTerminals,
      },
      true
    );
    callbacksRef.current.onError(null);
    lastSeqRef.current = state.view.sequence;
    callbacksRef.current.onEnterSessionsNav();
    setOpenTabs((prev) =>
      prev.map((t) =>
        t.sessionId === state.opened.session.id ? { ...t, unread: false } : t
      )
    );
  }, []);

  const applyOpenedForTab = useCallback(
    (
      res: OpenedSessionDto,
      focusIfActiveOnly = false,
      hostIdOverride?: string,
      hostNameOverride?: string
    ) => {
      const sid = res.session.id;
      const existing = tabStateRef.current.get(sid);
      const tabHostId = hostIdOverride ?? existing?.hostId ?? getSessionHost(sid);
      const tabHostName =
        hostNameOverride ?? existing?.hostName ?? hostNameFor(tabHostId);
      registerSessionHost(sid, tabHostId);
      const isFocused = !focusIfActiveOnly || activeTabIdRef.current === sid;
      // The preview and live attach can both resolve before the draft and view
      // for this tab have rendered. Never snapshot the previous owner's state.
      const isFocusedActive = isFocused && activeTabIdRef.current === sid &&
        openedRef.current?.session.id === sid;
      const curSelectedThread = isFocusedActive
        ? selectedThreadRef.current || existing?.selectedThreadId || res.session.thread
        : existing?.selectedThreadId || res.session.thread;
      const curView = isFocusedActive
        ? (viewRef.current ?? existing?.view)
        : existing?.view;
      const curOlder = isFocusedActive
        ? olderEntriesRef.current
        : (existing?.olderEntries ?? []);
      const curNewer = isFocusedActive
        ? newerEntriesRef.current
        : (existing?.newerEntries ?? []);
      const curHasMoreAfter = isFocusedActive
        ? hasMoreAfterRef.current
        : (existing?.hasMoreAfter ?? false);
      const curHasMoreBefore = isFocusedActive
        ? hasMoreBeforeRef.current
        : (existing?.hasMoreBefore ?? false);
      const keepHistoricalWindow = Boolean(curHasMoreAfter);
      const staleOpen = curView && curView.sequence > res.view.sequence;
      const keepExistingThreadEntries =
        curSelectedThread !== res.session.thread && Boolean(curView);
      const nextView =
        staleOpen ? curView : (keepHistoricalWindow || keepExistingThreadEntries) && curView
          ? { ...res.view, entries: curView.entries }
          : res.view;
      const nextOlder =
        keepHistoricalWindow || keepExistingThreadEntries
          ? curOlder
          : mergeDisplacedEntries(curOlder, curView?.entries, nextView.entries);
      const nextHasMoreBefore =
        curOlder.length > 0 || curHasMoreAfter || keepExistingThreadEntries
          ? curHasMoreBefore
          : hasEarlierHistory(nextView.entries, PAGE_SIZE);
      const liveDraftSnap = isFocusedActive
        ? callbacksRef.current.draftAdapter.readDraftSnapshot()
        : null;
      const nextState: TabState = {
        hostId: tabHostId,
        hostName: tabHostName,
        opened: res,
        selectedThreadId: curSelectedThread,
        view: nextView,
        olderEntries: nextOlder,
        newerEntries: curNewer,
        hasMoreBefore: nextHasMoreBefore,
        hasMoreAfter: curHasMoreAfter,
        metadata: res.metadata ?? existing?.metadata ?? null,
        // A concurrent tab re-attach can carry an older list than a completed refresh.
        models: existing?.opened.mode === "live" && res.mode === "live"
          ? existing.models
          : res.models,
        live: existing?.live ?? null,
        draft: liveDraftSnap ? liveDraftSnap.draft : (existing?.draft ?? ""),
        pendingImages: liveDraftSnap
          ? liveDraftSnap.pendingImages
          : (existing?.pendingImages ?? []),
        pendingTerminals: liveDraftSnap
          ? liveDraftSnap.pendingTerminals
          : (existing?.pendingTerminals ?? []),
      };
      tabStateRef.current.set(sid, nextState);
      upsertTabMeta(res.session, res.mode, isFocused, tabHostId, tabHostName);

      if (isFocused) {
        windowGeneration.current++;
        setActiveSessionHost(tabHostId);
        setActiveTabId(sid);
        setOpened(res);
        setSelectedThreadId(nextState.selectedThreadId);
        setView(nextState.view);
        setOlderEntries(nextState.olderEntries);
        setNewerEntries(nextState.newerEntries);
        setHasMoreBefore(nextState.hasMoreBefore);
        setHasMoreAfter(nextState.hasMoreAfter);
        setHighlightSequence(null);
        setMetadata(nextState.metadata);
        setModels(nextState.models);
        setLive(nextState.live);
        callbacksRef.current.draftAdapter.restoreDraftSnapshot(
          {
            draft: nextState.draft,
            pendingImages: nextState.pendingImages,
            pendingTerminals: nextState.pendingTerminals,
          },
          false
        );
        callbacksRef.current.onError(null);
        lastSeqRef.current = nextState.view.sequence;
        callbacksRef.current.onEnterSessionsNav();
      }
    },
    [hostNameFor, upsertTabMeta]
  );

  const refreshMachines = useCallback(async () => {
    try {
      const list = await api.listMachines();
      setMachines(list);
      setOpenTabs((prev) =>
        prev.map((t) => {
          if (!t.hostId || t.hostId === "local") return t;
          const found = list.find((m) => m.id === t.hostId);
          return found && found.name !== t.hostName
            ? { ...t, hostName: found.name }
            : t;
        })
      );
    } catch {
      // ignore if client store unavailable
    }
  }, []);

  const refreshSessionsList = useCallback(
    async (opts?: { search?: string; appendBefore?: number; hostId?: string }) => {
      const q = opts?.search ?? search;
      const targetHost = opts?.hostId ?? sidebarHostIdRef.current;
      setLoadingSessions(true);
      try {
        const res = await api.listSessions({
          search: q,
          before: opts?.appendBefore,
          limit: 50,
          hostId: targetHost,
        });
        if (sidebarHostIdRef.current !== targetHost) return;
        if (res.workspace_groups) {
          setWorkspaceGroups((prev) => ({ ...prev, ...res.workspace_groups }));
        }
        setNextBefore(res.page.next_before);
        if (opts?.appendBefore) {
          setActiveIds((prev) => {
            const next = new Set(prev);
            for (const id of res.active_session_ids) next.add(id);
            return next;
          });
          setSessions((prev) => {
            const seen = new Set(prev.map((s) => s.id));
            const extra = res.page.sessions.filter((s) => !seen.has(s.id));
            return extra.length > 0 ? [...prev, ...extra] : prev;
          });
        } else {
          setActiveIds(new Set(res.active_session_ids));
          setSessions(res.page.sessions);
        }
      } catch (e) {
        if (sidebarHostIdRef.current === targetHost) {
          callbacksRef.current.onError(String(e));
        }
      } finally {
        if (sidebarHostIdRef.current === targetHost) {
          setLoadingSessions(false);
        }
      }
    },
    [search]
  );

  const selectHost = useCallback(
    async (nextHostId: string) => {
      const normalized = nextHostId || "local";
      sidebarHostIdRef.current = normalized;
      setSidebarHostId(normalized);
      setActiveSidebarHost(normalized);
      setSwitchingHost(true);
      setLoadingSessions(true);
      callbacksRef.current.onError(null);
      try {
        const boot = await api.getBootstrap(normalized);
        if (sidebarHostIdRef.current !== normalized) return;
        setBootstrap(boot);
        setAuthStatus(boot.auth ?? null);
        setSessions(boot.sessions.sessions);
        setWorkspaceGroups(boot.workspace_groups ?? {});
        setActiveIds(new Set(boot.active_session_ids));
        setNextBefore(boot.sessions.next_before);
        if (normalized !== "local") {
          void refreshMachines();
        }
      } catch (e) {
        if (sidebarHostIdRef.current === normalized) {
          setSessions([]);
          setWorkspaceGroups({});
          setActiveIds(new Set());
          setNextBefore(null);
          callbacksRef.current.onError(String(e));
          void refreshMachines();
        }
      } finally {
        if (sidebarHostIdRef.current === normalized) {
          setSwitchingHost(false);
          setLoadingSessions(false);
        }
      }
    },
    [refreshMachines]
  );

  // Instant multi-tab switch/open:
  // 1) Saves current tab's draft/attachments/view without shutting down its runtime.
  // 2) If already open in a tab, restores cached state in 0ms and silently refreshes.
  // 3) Otherwise previews in ~2ms, adds a tab, and attaches its runtime concurrently.
  const openSession = useCallback(
    async (sessionId: string, hostIdOverride?: string) => {
      const existingTab = openTabsRef.current.find((t) => t.sessionId === sessionId);
      const cachedBefore = tabStateRef.current.get(sessionId);
      const targetHost =
        hostIdOverride ??
        existingTab?.hostId ??
        cachedBefore?.hostId ??
        sidebarHostIdRef.current;
      const targetHostName =
        existingTab?.hostName ?? cachedBefore?.hostName ?? hostNameFor(targetHost);
      registerSessionHost(sessionId, targetHost);
      setActiveSessionHost(targetHost);

      if (
        activeTabIdRef.current === sessionId &&
        openedRef.current?.session.id === sessionId
      ) {
        callbacksRef.current.onError(null);
        callbacksRef.current.onEnterSessionsNav();
        upsertTabMeta(
          openedRef.current.session,
          openedRef.current.mode,
          true,
          targetHost,
          targetHostName
        );
        if (openedRef.current.mode === "live") {
          return;
        }
      } else {
        if (activeTabIdRef.current && activeTabIdRef.current !== sessionId) {
          saveActiveTabState();
        }
        callbacksRef.current.onError(null);
        callbacksRef.current.onEnterSessionsNav();

        const cached = tabStateRef.current.get(sessionId);
        if (cached) {
          activeTabIdRef.current = sessionId;
          restoreTabState(cached);
          upsertTabMeta(
            cached.opened.session,
            cached.opened.mode,
            true,
            cached.hostId,
            cached.hostName
          );
        } else {
          activeTabIdRef.current = sessionId;
          setActiveTabId(sessionId);
          try {
            const preview = await api.previewSession(sessionId, targetHost);
            const previewDto: OpenedSessionDto = {
              mode: preview.in_use ? "read_only" : "connecting",
              session: preview.session,
              view: preview.view,
              metadata: null,
              models: [],
              warning: preview.in_use
                ? "Owned by another bob process (Live Inspect — read-only)"
                : null,
            };
            const previewState: TabState = {
              hostId: targetHost,
              hostName: targetHostName,
              opened: previewDto,
              selectedThreadId: preview.session.thread,
              view: preview.view,
              olderEntries: [],
              newerEntries: [],
              hasMoreBefore: hasEarlierHistory(preview.view.entries, PAGE_SIZE),
              hasMoreAfter: false,
              metadata: null,
              models: [],
              live: null,
              draft: "",
              pendingImages: [],
              pendingTerminals: [],
            };
            tabStateRef.current.set(sessionId, previewState);
            upsertTabMeta(
              preview.session,
              previewDto.mode,
              activeTabIdRef.current === sessionId,
              targetHost,
              targetHostName
            );
            if (activeTabIdRef.current === sessionId) {
              restoreTabState(previewState);
            }
          } catch (e) {
            const msg = String(e);
            if (msg.includes("Query returned no rows") || msg.includes("not found")) {
              setOpenTabs((prev) => prev.filter((t) => t.sessionId !== sessionId));
              tabStateRef.current.delete(sessionId);
              tabStatusRef.current.delete(sessionId);
              tabWaitingCountRef.current.delete(sessionId);
              if (activeTabIdRef.current === sessionId) {
                activeTabIdRef.current = null;
                setActiveTabId(null);
              }
            } else if (activeTabIdRef.current === sessionId) {
              callbacksRef.current.onError(msg);
            }
            return;
          }
        }
      }

      // Phase 2: attach or refresh live runtime concurrently for this tab
      try {
        const res = await api.openSession(sessionId, targetHost);
        if (!res) return;
        // Guard against race if the tab was closed while opening
        const stillOpen = openTabsRef.current.some((t) => t.sessionId === sessionId);
        if (!stillOpen && activeTabIdRef.current !== sessionId) {
          void api.closeSession(sessionId, targetHost);
          return;
        }
        applyOpenedForTab(res, true, targetHost, targetHostName);
      } catch (e) {
        if (activeTabIdRef.current === sessionId) {
          callbacksRef.current.onError(String(e));
        }
      }
    },
    [applyOpenedForTab, hostNameFor, restoreTabState, saveActiveTabState, upsertTabMeta]
  );

  const closeTab = useCallback(
    async (sessionId: string) => {
      const prevTabs = openTabsRef.current;
      const idx = prevTabs.findIndex((t) => t.sessionId === sessionId);
      if (idx < 0) return;

      const remaining = prevTabs.filter((t) => t.sessionId !== sessionId);
      openTabsRef.current = remaining;
      setOpenTabs(remaining);
      tabStateRef.current.delete(sessionId);
      tabStatusRef.current.delete(sessionId);
      tabWaitingCountRef.current.delete(sessionId);
      setLspBySession((prev) => {
        if (!(sessionId in prev)) return prev;
        const next = { ...prev };
        delete next[sessionId];
        return next;
      });

      if (activeTabIdRef.current === sessionId) {
        activeTabIdRef.current = null;
        const nextTab = remaining[Math.min(idx, remaining.length - 1)] ?? null;
        if (nextTab) {
          void openSession(nextTab.sessionId);
        } else {
          setActiveTabId(null);
          setOpened(null);
          setSelectedThreadId("");
          setView(null);
          setOlderEntries([]);
          setNewerEntries([]);
          setHasMoreBefore(false);
          setHasMoreAfter(false);
          setHighlightSequence(null);
          setMetadata(null);
          setLive(null);
          callbacksRef.current.draftAdapter.resetDraft();
          callbacksRef.current.onAllTabsClosed();
          lastSeqRef.current = -1;
        }
      }

      try {
        await api.closeSession(sessionId);
      } catch (e) {
        callbacksRef.current.onError(String(e));
      }
    },
    [openSession]
  );

  const refreshActiveThread = useCallback(async (threadOverride?: string) => {
    const cur = openedRef.current;
    const tid = threadOverride || selectedThreadRef.current;
    if (!cur || !tid) return;
    const sid = cur.session.id;
    const generation = windowGeneration.current;
    const current = () => activeTabIdRef.current === sid && selectedThreadRef.current === tid &&
      generation === windowGeneration.current;
    try {
      const [v, m] = await Promise.all([
        api.getView(tid, null, PAGE_SIZE, sid),
        cur.mode === "live" ? api.getMetadata(tid, sid).catch((error) => {
          if (current()) callbacksRef.current.onError(String(error));
          return null;
        }) : null,
      ]);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid ||
          !acceptsRefresh(generation, windowGeneration.current, v.sequence, lastSeqRef.current)) return;
      const prevView = viewRef.current;
      const nextView =
        hasMoreAfterRef.current && prevView
          ? { ...v, entries: prevView.entries }
          : v;
      let nextOlder = olderEntriesRef.current;
      if (!hasMoreAfterRef.current && prevView) {
        const preserved = mergeDisplacedEntries(
          olderEntriesRef.current,
          prevView.entries,
          nextView.entries
        );
        if (preserved !== olderEntriesRef.current) {
          nextOlder = preserved;
          setOlderEntries(preserved);
        }
      }
      viewRef.current = nextView;
      olderEntriesRef.current = nextOlder;
      setView(nextView);
      lastSeqRef.current = v.sequence;
      if (m) {
        setMetadata(m);
        setOpened((prev) => (prev ? { ...prev, session: m.session } : prev));
        setOpenTabs((prev) =>
          prev.map((t) =>
            t.sessionId === sid && m.session.title
              ? { ...t, title: m.session.title }
              : t
          )
        );
      }
      const existing = tabStateRef.current.get(sid);
      if (existing) {
        tabStateRef.current.set(sid, {
          ...existing,
          view: nextView,
          olderEntries: nextOlder,
          metadata: m ?? existing.metadata,
          opened: m ? { ...existing.opened, session: m.session } : existing.opened,
        });
      }
    } catch (e) {
      if (current()) callbacksRef.current.onError(String(e));
    }
  }, []);

  const scheduleRefresh = useCallback(() => {
    if (refreshTimerRef.current !== null) return;
    refreshTimerRef.current = window.setTimeout(() => {
      refreshTimerRef.current = null;
      refreshActiveThread();
    }, 90);
  }, [refreshActiveThread]);

  // Persist open tabs and active tab across Desktop restarts (excluding empty 0-message sessions)
  useEffect(() => {
    if (!tabsHydratedRef.current) return;
    try {
      const nonEmptySessionIds = new Set(
        sessions.filter((s) => s.message_count > 0).map((s) => s.id)
      );
      const persistable = openTabs.filter((t) => {
        if (nonEmptySessionIds.has(t.sessionId)) return true;
        if (opened?.session.id === t.sessionId) {
          return (
            olderEntries.length > 0 ||
            (view?.entries ?? []).some(
              (e) => e.kind === "submission" || e.kind === "assistant"
            )
          );
        }
        const st = tabStateRef.current.get(t.sessionId);
        if (!st) return true; // restored from disk and not yet inspected
        return (
          st.olderEntries.length > 0 ||
          (st.view?.entries ?? []).some(
            (e) => e.kind === "submission" || e.kind === "assistant"
          )
        );
      });
      const persistedActive =
        activeTabId && persistable.some((t) => t.sessionId === activeTabId)
          ? activeTabId
          : persistable[0]?.sessionId ?? null;
      const payload = {
        tabs: persistable.slice(0, 20).map((t) => ({
          sessionId: t.sessionId,
          hostId: t.hostId || "local",
          hostName: t.hostName,
          title: t.title,
          workspace: t.workspace,
        })),
        activeTabId: persistedActive,
      };
      localStorage.setItem(openTabsStorageKeyRef.current, JSON.stringify(payload));
    } catch {
      // ignore storage quota errors
    }
  }, [
    activeTabId,
    olderEntries.length,
    openTabs,
    opened?.session.id,
    sessions,
    view?.entries,
  ]);

  // Initial bootstrap + paired machines list
  useEffect(() => {
    let alive = true;
    let unlistenMachine: (() => void) | null = null;

    void refreshMachines();
    api
      .onMachineState((st) => {
        if (!alive) return;
        setMachines((prev) => {
          const idx = prev.findIndex((m) => m.id === st.id);
          if (idx >= 0) {
            const next = [...prev];
            next[idx] = st;
            return next;
          }
          return [st, ...prev];
        });
      })
      .then((fn) => {
        if (!alive) fn();
        else unlistenMachine = fn;
      })
      .catch(() => {});

    api
      .getBootstrap("local")
      .then((boot) => {
        if (!alive) return;
        setBootstrap(boot);
        setAuthStatus(boot.auth ?? null);
        openTabsStorageKeyRef.current = boot.auth?.isolated_home
          ? `bob-open-tabs-v1:${boot.database}`
          : "bob-open-tabs-v1";
        setSessions(boot.sessions.sessions);
        if (boot.workspace_groups) {
          setWorkspaceGroups(boot.workspace_groups);
        }
        setActiveIds(new Set(boot.active_session_ids));
        setNextBefore(boot.sessions.next_before);
        setLoadingSessions(false);

        if (boot.auth && !boot.auth.has_any_auth) {
          tabsHydratedRef.current = true;
          return;
        }

        const knownById = new Map(boot.sessions.sessions.map((s) => [s.id, s]));
        let restoredTabs: OpenTab[] = [];
        let restoredActive: string | null = null;
        try {
          const raw = localStorage.getItem(openTabsStorageKeyRef.current);
          if (raw) {
            const parsed = JSON.parse(raw) as {
              tabs?: Array<{
                sessionId?: string;
                hostId?: string;
                hostName?: string;
                title?: string;
                workspace?: string;
              }>;
              activeTabId?: string | null;
            };
            const seen = new Set<string>();
            for (const item of parsed.tabs ?? []) {
              const sid = typeof item?.sessionId === "string" ? item.sessionId : "";
              if (!sid || seen.has(sid)) continue;
              seen.add(sid);
              const tabHost = typeof item?.hostId === "string" && item.hostId ? item.hostId : "local";
              registerSessionHost(sid, tabHost);
              const meta = tabHost === "local" ? knownById.get(sid) : undefined;
              restoredTabs.push({
                sessionId: sid,
                hostId: tabHost,
                hostName: typeof item?.hostName === "string" ? item.hostName : undefined,
                title: meta?.title || item.title || "Untitled session",
                workspace: meta?.workspace || item.workspace || "",
                mode: "connecting",
                status: "idle",
                waitingCount: 0,
                unread: false,
              });
            }
            if (
              typeof parsed.activeTabId === "string" &&
              restoredTabs.some((t) => t.sessionId === parsed.activeTabId)
            ) {
              restoredActive = parsed.activeTabId;
            }
          }
        } catch {
          restoredTabs = [];
          restoredActive = null;
        }

        tabsHydratedRef.current = true;
        if (restoredTabs.length > 0) {
          setOpenTabs(restoredTabs);
          const targetTab =
            restoredTabs.find((t) => t.sessionId === restoredActive) ?? restoredTabs[0];
          openSession(targetTab.sessionId, targetTab.hostId);
        } else if (boot.sessions.sessions.length > 0) {
          openSession(boot.sessions.sessions[0].id, "local");
        }
      })
      .catch((e) => {
        if (!alive) return;
        callbacksRef.current.onError(String(e));
        setLoadingSessions(false);
      });
    return () => {
      alive = false;
      unlistenMachine?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Debounced session search filter
  useEffect(() => {
    if (!bootstrap) return;
    if (!initialSearchSyncedRef.current) {
      initialSearchSyncedRef.current = true;
      if (search === "") return;
    }
    const timer = window.setTimeout(() => {
      void refreshSessionsList({ search });
    }, 180);
    return () => window.clearTimeout(timer);
  }, [search, bootstrap, refreshSessionsList]);

  // Live streaming, per-session status/notifications, read-only tick, and LSP status listeners
  useEffect(() => {
    let disposed = false;
    let unlistenLive: (() => void) | null = null;
    let unlistenTick: (() => void) | null = null;
    let unlistenStatus: (() => void) | null = null;
    let unlistenLsp: (() => void) | null = null;

    api
      .onLiveSnapshot((snap) => {
        if (disposed) return;
        const cached = tabStateRef.current.get(snap.session_id);
        if (!acceptsSnapshot(cached?.live ?? liveRef.current, snap)) return;
        if (cached) {
          cached.live = snap;
        }
        if (activeTabIdRef.current === snap.session_id) {
          liveRef.current = snap;
          setLive(snap);
          if (snap.sequence > lastSeqRef.current) {
            scheduleRefresh();
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenLive = fn;
      });

    api
      .onReadonlyTick((tick) => {
        if (disposed) return;
        if (activeTabIdRef.current === tick.session_id) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenTick = fn;
      });

    api
      .onSessionStatus((ev) => {
        if (disposed) return;
        const prevStatus = tabStatusRef.current.get(ev.session_id);
        const prevWaitingCount = tabWaitingCountRef.current.get(ev.session_id) ?? 0;
        tabStatusRef.current.set(ev.session_id, ev.status);
        tabWaitingCountRef.current.set(ev.session_id, ev.waiting_count);

        const isActiveTab = activeTabIdRef.current === ev.session_id;
        if (isActiveTab && prevStatus !== ev.status) scheduleRefresh();
        const newlyWaiting =
          ev.status === "waiting" &&
          (prevStatus !== "waiting" || ev.waiting_count > prevWaitingCount);
        const newlyFailed = ev.status === "failed" && prevStatus !== "failed";
        const newlyDone = prevStatus === "working" && ev.status === "idle";
        if (isActiveTab && (newlyFailed || newlyDone)) void modelReader.current?.read();
        const shouldMarkUnread = !isActiveTab && (newlyWaiting || newlyFailed || newlyDone);

        setOpenTabs((prev) =>
          prev.map((t) =>
            t.sessionId === ev.session_id
              ? {
                  ...t,
                  status: ev.status,
                  waitingCount: ev.waiting_count,
                  unread: shouldMarkUnread ? true : t.unread,
                }
              : t
          )
        );

        const prefs = readNotificationPreferences();
        if (prefs.enabled && prevStatus !== undefined) {
          const tabTitle =
            openTabsRef.current.find((t) => t.sessionId === ev.session_id)?.title ||
            "Session";
          // Always suppress notifications when the user is actively focused on this tab;
          // for other tabs, honor `onlyWhenUnfocused` via the native window focus check.
          const onlyWhenUnfocused = isActiveTab ? true : prefs.onlyWhenUnfocused;
          if (newlyWaiting && prefs.onWaiting) {
            void api.sendNotification(
              "bob · Input needed",
              `${tabTitle} is waiting for approval or input`,
              { urgent: true, sound: prefs.sound, onlyWhenUnfocused }
            );
          } else if (newlyFailed && prefs.onFailed) {
            void api.sendNotification(
              "bob · Session failed",
              `${tabTitle}: ${ev.error || "Turn failed"}`,
              { urgent: true, sound: prefs.sound, onlyWhenUnfocused }
            );
          } else if (newlyDone && prefs.onDone) {
            void api.sendNotification("bob · Done", `${tabTitle} finished responding`, {
              urgent: false,
              sound: prefs.sound,
              onlyWhenUnfocused,
            });
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenStatus = fn;
      });

    api
      .onLspStatus((ev) => {
        if (disposed) return;
        setLspBySession((prev) => ({
          ...prev,
          [ev.session_id]: ev.servers,
        }));
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenLsp = fn;
      });

    return () => {
      disposed = true;
      unlistenLive?.();
      unlistenTick?.();
      unlistenStatus?.();
      unlistenLsp?.();
      if (refreshTimerRef.current !== null) {
        clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
    };
  }, [scheduleRefresh]);

  const handleSelectThread = useCallback(async (threadId: string) => {
    const sid = openedRef.current?.session.id ?? null;
    const generation = ++windowGeneration.current;
    if (selectedThreadRef.current !== threadId) {
      setView((prev) => prev && { ...prev, entries: [] });
    }
    selectedThreadRef.current = threadId;
    setSelectedThreadId(threadId);
    setOlderEntries([]);
    setNewerEntries([]);
    setHasMoreBefore(false);
    setHasMoreAfter(false);
    setHighlightSequence(null);
    try {
      const [v, m] = await Promise.all([
        api.getView(threadId, null, PAGE_SIZE, sid),
        openedRef.current?.mode === "live"
          ? api.getMetadata(threadId, sid).catch((error) => {
              if (generation === windowGeneration.current) callbacksRef.current.onError(String(error));
              return null;
            })
          : null,
      ]);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== threadId ||
          generation !== windowGeneration.current) return;
      if (v.sequence < lastSeqRef.current && viewRef.current) {
        setHasMoreBefore(hasEarlierHistory(viewRef.current.entries, PAGE_SIZE));
        return;
      }
      const nextHasMoreBefore = hasEarlierHistory(v.entries, PAGE_SIZE);
      setView(v);
      setHasMoreBefore(nextHasMoreBefore);
      setHasMoreAfter(false);
      if (m) setMetadata(m);
      lastSeqRef.current = v.sequence;
      if (sid) {
        const existing = tabStateRef.current.get(sid);
        if (existing) {
          tabStateRef.current.set(sid, {
            ...existing,
            selectedThreadId: threadId,
            view: v,
            olderEntries: [],
            newerEntries: [],
            hasMoreBefore: nextHasMoreBefore,
            hasMoreAfter: false,
            metadata: m ?? existing.metadata,
          });
        }
      }
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, []);

  const handleLoadMore = useCallback(async () => {
    const curView = viewRef.current;
    const tid = selectedThreadRef.current;
    if (!curView || loadingMoreRef.current || !tid) return;
    const generation = windowGeneration.current;
    const sid = openedRef.current?.session.id ?? null;
    const curOlder = olderEntriesRef.current;
    const curNewer = newerEntriesRef.current;
    const earliest =
      curOlder[0]?.sequence ?? curView.entries[0]?.sequence ?? curNewer[0]?.sequence;
    if (earliest === undefined || earliest <= 1) {
      setHasMoreBefore(false);
      return;
    }
    loadingMoreRef.current = true;
    setLoadingMore(true);
    try {
      const older = await api.getView(tid, earliest, OLDER_PAGE_SIZE, sid);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid || generation !== windowGeneration.current) return;
      if (older.entries.length === 0) {
        setHasMoreBefore(false);
        if (sid) {
          const existing = tabStateRef.current.get(sid);
          if (existing && existing.selectedThreadId === tid) {
            existing.hasMoreBefore = false;
          }
        }
      } else {
        const nextHasMore = hasEarlierHistory(older.entries, OLDER_PAGE_SIZE);
        setOlderEntries((prev) => {
          const merged = [...older.entries, ...prev];
          if (sid) {
            const existing = tabStateRef.current.get(sid);
            if (existing && existing.selectedThreadId === tid) {
              existing.olderEntries = merged;
              existing.hasMoreBefore = nextHasMore;
            }
          }
          return merged;
        });
        setHasMoreBefore(nextHasMore);
      }
    } catch (e) {
      if (generation !== windowGeneration.current) return;
      callbacksRef.current.onError(String(e));
      // Clear loading after the cooldown so the viewport prefetch effect runs again.
      await new Promise((resolve) => window.setTimeout(resolve, 2000));
    } finally {
      loadingMoreRef.current = false;
      setLoadingMore(false);
    }
  }, []);

  const handleLoadNewer = useCallback(async () => {
    const curView = viewRef.current;
    const tid = selectedThreadRef.current;
    if (!curView || loadingNewerRef.current || !tid || !hasMoreAfterRef.current) return;
    const sid = openedRef.current?.session.id ?? null;
    const generation = windowGeneration.current;
    const curNewer = newerEntriesRef.current;
    const curOlder = olderEntriesRef.current;
    const latest =
      curNewer[curNewer.length - 1]?.sequence ??
      curView.entries[curView.entries.length - 1]?.sequence ??
      curOlder[curOlder.length - 1]?.sequence;
    if (latest === undefined) return;
    loadingNewerRef.current = true;
    setLoadingNewer(true);
    try {
      const newer = await api.getView(tid, null, NEWER_PAGE_SIZE, sid, {
        after: latest,
      });
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid || generation !== windowGeneration.current) return;
      if (newer.entries.length === 0) {
        setHasMoreAfter(false);
        if (sid) {
          const existing = tabStateRef.current.get(sid);
          if (existing) tabStateRef.current.set(sid, { ...existing, hasMoreAfter: false });
        }
      } else {
        const nextNewer = [...newerEntriesRef.current, ...newer.entries];
        const nextHasMoreAfter = newer.entries.length >= NEWER_PAGE_SIZE;
        setNewerEntries(nextNewer);
        setHasMoreAfter(nextHasMoreAfter);
        if (sid) {
          const existing = tabStateRef.current.get(sid);
          if (existing) {
            tabStateRef.current.set(sid, {
              ...existing,
              newerEntries: nextNewer,
              hasMoreAfter: nextHasMoreAfter,
            });
          }
        }
      }
    } catch (e) {
      if (generation !== windowGeneration.current) return;
      callbacksRef.current.onError(String(e));
      await new Promise((resolve) => window.setTimeout(resolve, 2000));
    } finally {
      loadingNewerRef.current = false;
      setLoadingNewer(false);
    }
  }, []);

  const handleJumpToLatest = useCallback(async () => {
    const sid = openedRef.current?.session.id ?? null;
    const tid = selectedThreadRef.current;
    if (!sid || !tid) return;
    const generation = ++windowGeneration.current;
    setOlderEntries([]);
    setNewerEntries([]);
    setHasMoreAfter(false);
    setHighlightSequence(null);
    try {
      const v = await api.getView(tid, null, PAGE_SIZE, sid);
      if (activeTabIdRef.current !== sid || selectedThreadRef.current !== tid ||
          !acceptsRefresh(generation, windowGeneration.current, v.sequence, lastSeqRef.current)) return;
      const nextHasMoreBefore = hasEarlierHistory(v.entries, PAGE_SIZE);
      setView(v);
      setHasMoreBefore(nextHasMoreBefore);
      setHasMoreAfter(false);
      lastSeqRef.current = v.sequence;
      const existing = tabStateRef.current.get(sid);
      if (existing) {
        tabStateRef.current.set(sid, {
          ...existing,
          view: v,
          olderEntries: [],
          newerEntries: [],
          hasMoreBefore: nextHasMoreBefore,
          hasMoreAfter: false,
        });
      }
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, []);

  const handleJumpToSequenceInThread = useCallback(
    async (
      sessionId: string,
      threadId: string,
      sequence: number | null,
      align: "center" | "start" = "center"
    ) => {
      if (activeTabIdRef.current !== sessionId) {
        await openSession(sessionId);
      }
      if (activeTabIdRef.current !== sessionId) return;
      const sameThread = selectedThreadRef.current === threadId;
      selectedThreadRef.current = threadId;
      setSelectedThreadId(threadId);

      if (sequence === null) {
        await handleSelectThread(threadId);
        return;
      }

      // Check if sequence is already loaded in the current window for this thread.
      const curEntries =
        sameThread && viewRef.current
          ? [
              ...olderEntriesRef.current,
              ...viewRef.current.entries,
              ...newerEntriesRef.current,
            ]
          : [];
      if (curEntries.some((e) => e.sequence === sequence)) {
        setHighlightAlign(align);
        setHighlightSequence(sequence);
        setHighlightToken((t) => t + 1);
        return;
      }

      const generation = ++windowGeneration.current;
      try {
        const [v, m] = await Promise.all([
          api.getView(threadId, null, 80, sessionId, { around: sequence }),
          openedRef.current?.mode === "live"
            ? api.getMetadata(threadId, sessionId)
            : Promise.resolve(null),
        ]);
        if (activeTabIdRef.current !== sessionId || selectedThreadRef.current !== threadId) {
          return;
        }
        if (generation !== windowGeneration.current) return;
        windowGeneration.current++;
        const latest = viewRef.current;
        const windowView = latest && latest.sequence > v.sequence
          ? { ...latest, entries: v.entries }
          : v;
        lastSeqRef.current = windowView.sequence;
        const firstSeq = v.entries[0]?.sequence ?? 0;
        const lastSeq = v.entries[v.entries.length - 1]?.sequence ?? 0;
        setView(windowView);
        setOlderEntries([]);
        setNewerEntries([]);
        setHasMoreBefore(firstSeq > 1 && v.entries.length >= 20);
        setHasMoreAfter(lastSeq < windowView.entry_sequence);
        if (m) setMetadata(m);
        setHighlightAlign(align);
        setHighlightSequence(sequence);
        setHighlightToken((t) => t + 1);

        const existing = tabStateRef.current.get(sessionId);
        if (existing) {
          tabStateRef.current.set(sessionId, {
            ...existing,
            selectedThreadId: threadId,
            view: windowView,
            olderEntries: [],
            newerEntries: [],
            hasMoreBefore: firstSeq > 1 && v.entries.length >= 20,
            hasMoreAfter: lastSeq < windowView.entry_sequence,
            metadata: m ?? existing.metadata,
          });
        }
      } catch (e) {
        callbacksRef.current.onError(String(e));
      }
    },
    [handleSelectThread, openSession]
  );

  const activeSessionIdForJump = opened?.session.id ?? null;
  const handleJumpToActiveSequence = useCallback(
    (seq: number, align?: "center" | "start") => {
      if (!activeSessionIdForJump || !selectedThreadId) return;
      void handleJumpToSequenceInThread(
        activeSessionIdForJump,
        selectedThreadId,
        seq,
        align
      );
    },
    [activeSessionIdForJump, handleJumpToSequenceInThread, selectedThreadId]
  );

  const entrySequence = view?.entry_sequence ?? 0;
  useEffect(() => {
    if (!selectedThreadId) {
      setThreadTurns(null);
      return;
    }
    const cached = turnsCacheRef.current.get(selectedThreadId);
    setThreadTurns(cached ?? null);
    let alive = true;
    api
      .getThreadTurns(selectedThreadId)
      .then((list) => {
        if (!alive) return;
        const prev = turnsCacheRef.current.get(selectedThreadId);
        const unchanged =
          prev !== undefined &&
          prev.length === list.length &&
          (list.length === 0 ||
            (prev[0].sequence === list[0].sequence &&
              prev[prev.length - 1].sequence === list[list.length - 1].sequence));
        if (unchanged) {
          setThreadTurns((cur) => (cur === prev ? cur : prev));
          return;
        }
        turnsCacheRef.current.set(selectedThreadId, list);
        if (turnsCacheRef.current.size > 64) {
          const oldest = turnsCacheRef.current.keys().next().value;
          if (oldest) turnsCacheRef.current.delete(oldest);
        }
        setThreadTurns(list);
      })
      .catch(() => {
        if (alive) {
          setThreadTurns((cur) => cur ?? []);
        }
      });
    return () => {
      alive = false;
    };
  }, [entrySequence, selectedThreadId]);

  const combinedEntries = useMemo(
    () => combineTranscriptEntries(view, olderEntries, newerEntries),
    [newerEntries, olderEntries, view]
  );

  const committedOperations = useMemo(
    () => collectCommittedOperations(combinedEntries),
    [combinedEntries]
  );

  const fallbackTodos = useMemo(
    () => extractTodosFromEntries(combinedEntries),
    [combinedEntries]
  );

  const threads = view?.threads ?? [];
  const activeThreadSummary = useMemo(
    () => threads.find((t) => t.id === selectedThreadId) ?? null,
    [selectedThreadId, threads]
  );

  const liveAttempt = useMemo(
    () =>
      selectLiveAttempt(
        live,
        opened?.session.id ?? null,
        selectedThreadId,
        view?.sequence ?? 0,
        committedOperations,
        activeThreadSummary?.state
      ),
    [committedOperations, live, opened, selectedThreadId, view?.sequence, activeThreadSummary?.state]
  );

  const isThreadBusy =
    Boolean(liveAttempt && liveAttempt.settled_sequence === null) ||
    activeThreadSummary?.state === "active" ||
    activeThreadSummary?.state === "stopping";
  // Notifications are lossy. Reconcile a busy or lagging view even if the final
  // snapshot never arrived. A moving cursor resets the timer during normal work.
  const behind = live?.session_id === activeTabId && live.sequence > (view?.sequence ?? -1);
  useEffect(() => {
    if (opened?.mode !== "live" || !activeTabId || !selectedThreadId) return;
    const reconcile = () => {
      if (!document.hidden) scheduleRefresh();
    };
    const timer = (isThreadBusy || behind)
      ? window.setInterval(reconcile, behind ? 1500 : 5000)
      : undefined;
    window.addEventListener("focus", reconcile);
    document.addEventListener("visibilitychange", reconcile);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", reconcile);
      document.removeEventListener("visibilitychange", reconcile);
    };
  }, [activeTabId, selectedThreadId, opened?.mode, isThreadBusy, behind, view?.sequence, scheduleRefresh]);

  const isThreadStopping =
    Boolean(liveAttempt?.stopping) || activeThreadSummary?.state === "stopping";
  const isThreadHeldOrInterrupted =
    activeThreadSummary?.state === "interrupted" ||
    activeThreadSummary?.state === "held";

  const queuedMessages = useMemo(
    () => deriveQueuedMessages(combinedEntries, metadata?.queue, selectedThreadId),
    [combinedEntries, metadata?.queue, selectedThreadId]
  );

  const rootThreadId = opened?.session.thread ?? "";
  const waitingAgentsCount = useMemo(
    () =>
      threads.filter(
        (t) =>
          t.id !== rootThreadId &&
          (t.needs_approval || t.state === "held" || t.state === "interrupted")
      ).length,
    [rootThreadId, threads]
  );

  const activeAgentsCount = useMemo(
    () =>
      threads.filter(
        (t) =>
          t.id !== rootThreadId &&
          (t.state === "active" || t.state === "stopping")
      ).length,
    [rootThreadId, threads]
  );

  const otherWaitingChildren = useMemo(() => {
    const list = view?.threads ?? [];
    return list.filter(
      (t) =>
        t.id !== selectedThreadId &&
        t.id !== opened?.session.thread &&
        (t.needs_approval || t.state === "held" || t.state === "interrupted")
    );
  }, [opened?.session.thread, selectedThreadId, view?.threads]);

  const currentProfile = metadata?.context.profile ?? opened?.session.profile ?? null;
  const currentMode: PermissionMode = opened?.session.permissions.mode ?? "normal";
  const currentYolo = Boolean(opened?.session.policy.yolo);
  const budget = metadata?.context.budget ?? null;
  const usedTokens = budget
    ? (budget.measured_input_tokens ?? budget.estimated_input_tokens)
    : 0;
  const budgetPct =
    budget && budget.context_window > 0
      ? Math.min(100, Math.round((usedTokens / budget.context_window) * 100))
      : 0;
  const isRootThread = Boolean(opened && selectedThreadId === opened.session.thread);
  const isLive = opened?.mode === "live";
  const isModelUnavailable = isLive && modelUnavailable(models, currentProfile?.model);
  const liveSessionId = isLive && opened.session.id === activeTabId ? activeTabId : null;
  useEffect(() => {
    setRefreshingModels(false);
    if (!liveSessionId) return;
    const reader = createModelReader(
      (refresh) => api.listModels(liveSessionId, refresh),
      (next) => {
        const tab = tabStateRef.current.get(liveSessionId);
        if (!tab || tab.opened.mode !== "live" || activeTabIdRef.current !== liveSessionId) return;
        if (next.length === tab.models.length && next.every((model, i) =>
          model.id === tab.models[i].id && model.context_window === tab.models[i].context_window
        )) return;
        tabStateRef.current.set(liveSessionId, { ...tab, models: next });
        modelsRef.current = next;
        setModels(next);
      },
      setRefreshingModels
    );
    modelReader.current = reader;
    const check = () => {
      if (!document.hidden) void reader.read();
    };
    check();
    const timer = window.setInterval(check, 30_000);
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      reader.dispose();
      modelReader.current = null;
      window.clearInterval(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [liveSessionId]);

  const refreshModels = useCallback(() => {
    void modelReader.current?.read(true);
  }, []);

  const canSubmitToModel = useCallback(async () => {
    if (!liveSessionId || !currentProfile || isModelUnavailable) return false;
    const reader = modelReader.current;
    if (!reader) return false;
    await reader.read();
    const profile = metadataRef.current?.context.profile ?? openedRef.current?.session.profile;
    return reader === modelReader.current && activeTabIdRef.current === liveSessionId &&
      selectedThreadRef.current === selectedThreadId && profile?.model === currentProfile.model &&
      !modelUnavailable(modelsRef.current, currentProfile.model);
  }, [currentProfile, isModelUnavailable, liveSessionId, selectedThreadId]);

  const handleResumeAllInterrupted = useCallback(async () => {
    if (!opened || opened.mode !== "live") return;
    const targets = otherWaitingChildren.filter(
      (t) => t.state === "held" || t.state === "interrupted"
    );
    if (targets.length === 0) return;
    try {
      await Promise.all(
        targets.map((t) => api.resumeThread(t.id, opened.session.id))
      );
      await refreshActiveThread();
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, [opened, otherWaitingChildren, refreshActiveThread]);

  const handleModeChange = useCallback(
    async (mode: PermissionMode) => {
      if (!opened || opened.mode !== "live") return;
      try {
        await api.setPermissionMode(mode, opened.session.id);
        await refreshActiveThread();
      } catch (e) {
        callbacksRef.current.onError(String(e));
      }
    },
    [opened, refreshActiveThread]
  );

  const handleToggleYolo = useCallback(async () => {
    if (!opened || opened.mode !== "live") return;
    const next = !currentYolo;
    try {
      await api.setYolo(next, opened.session.id);
      await refreshActiveThread();
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, [currentYolo, opened, refreshActiveThread]);

  const handleModelChange = useCallback(
    async (model: string, reasoning?: ReasoningEffort) => {
      if (!opened || opened.mode !== "live" || !selectedThreadId) return;
      try {
        const updated = await api.setModel(
          selectedThreadId,
          model,
          reasoning,
          opened.session.id
        );
        if (activeTabIdRef.current !== opened.session.id) return;
        setOpened((prev) => (prev?.session.id === updated.id ? { ...prev, session: updated } : prev));
        await refreshActiveThread();
      } catch (e) {
        if (activeTabIdRef.current !== opened.session.id) return;
        void modelReader.current?.read();
        callbacksRef.current.onError(String(e));
      }
    },
    [opened, refreshActiveThread, selectedThreadId]
  );

  const handleSelectPolicyOption = useCallback(
    async (choice: "normal" | "auto_accept" | "plan" | "yolo") => {
      if (!opened || opened.mode !== "live") return;
      try {
        if (choice === "yolo") {
          if (currentMode === "plan") {
            await api.setPermissionMode("normal", opened.session.id);
          }
          if (!currentYolo) {
            await api.setYolo(true, opened.session.id);
          }
        } else if (choice === "plan") {
          await api.setPermissionMode("plan", opened.session.id);
        } else {
          if (currentYolo) {
            await api.setYolo(false, opened.session.id);
          }
          if (currentMode !== choice) {
            await api.setPermissionMode(choice, opened.session.id);
          }
        }
        await refreshActiveThread();
      } catch (e) {
        callbacksRef.current.onError(String(e));
      }
    },
    [currentMode, currentYolo, opened, refreshActiveThread]
  );

  const handleCreateSession = useCallback(
    async (workspace: string, reasoning?: ReasoningEffort) => {
      saveActiveTabState();
      const targetHost = sidebarHostIdRef.current;
      const targetHostName = hostNameFor(targetHost);
      const res = await api.createSession({ workspace, reasoning, hostId: targetHost });
      registerSessionHost(res.session.id, targetHost);
      setActiveSessionHost(targetHost);
      applyOpenedForTab(res, false, targetHost, targetHostName);
      refreshSessionsList({ hostId: targetHost });
    },
    [applyOpenedForTab, hostNameFor, refreshSessionsList, saveActiveTabState]
  );

  const handleForkSession = useCallback(
    async (sessionId?: string) => {
      const targetId = sessionId ?? openedRef.current?.session.id;
      if (!targetId) return;
      saveActiveTabState();
      const existingTab = openTabsRef.current.find((t) => t.sessionId === targetId);
      const targetHost = existingTab?.hostId ?? sidebarHostIdRef.current;
      const targetHostName = existingTab?.hostName ?? hostNameFor(targetHost);
      try {
        const res = await api.forkSession(targetId, targetHost);
        registerSessionHost(res.session.id, targetHost);
        setActiveSessionHost(targetHost);
        applyOpenedForTab(res, false, targetHost, targetHostName);
        refreshSessionsList({ hostId: targetHost });
      } catch (e) {
        callbacksRef.current.onError(String(e));
      }
    },
    [applyOpenedForTab, hostNameFor, refreshSessionsList, saveActiveTabState]
  );

  const handleRenameSession = useCallback(
    async (sessionId: string, title: string) => {
      const existingTab = openTabsRef.current.find((t) => t.sessionId === sessionId);
      const targetHost = existingTab?.hostId ?? sidebarHostIdRef.current;
      const renamed = await api.renameSession(sessionId, title, targetHost);

      setSessions((prev) =>
        prev.map((s) => (s.id === sessionId ? { ...s, title: renamed } : s))
      );
      setOpenTabs((prev) => {
        const next = prev.map((t) =>
          t.sessionId === sessionId ? { ...t, title: renamed } : t
        );
        openTabsRef.current = next;
        return next;
      });
      const cached = tabStateRef.current.get(sessionId);
      if (cached) {
        tabStateRef.current.set(sessionId, {
          ...cached,
          opened: {
            ...cached.opened,
            session: { ...cached.opened.session, title: renamed },
          },
        });
      }
      setOpened((prev) =>
        prev && prev.session.id === sessionId
          ? { ...prev, session: { ...prev.session, title: renamed } }
          : prev
      );
      return renamed;
    },
    []
  );

  const handleDeleteSession = useCallback(
    async (sessionId: string) => {
      const existingTab = openTabsRef.current.find((t) => t.sessionId === sessionId);
      const targetHost = existingTab?.hostId ?? sidebarHostIdRef.current;
      await api.deleteSession(sessionId, targetHost);

      setSessions((prev) => prev.filter((s) => s.id !== sessionId));

      const prevTabs = openTabsRef.current;
      const idx = prevTabs.findIndex((t) => t.sessionId === sessionId);
      if (idx >= 0) {
        const remaining = prevTabs.filter((t) => t.sessionId !== sessionId);
        openTabsRef.current = remaining;
        setOpenTabs(remaining);
        tabStateRef.current.delete(sessionId);
        tabStatusRef.current.delete(sessionId);
        tabWaitingCountRef.current.delete(sessionId);
        setLspBySession((prev) => {
          if (!(sessionId in prev)) return prev;
          const next = { ...prev };
          delete next[sessionId];
          return next;
        });

        if (activeTabIdRef.current === sessionId) {
          activeTabIdRef.current = null;
          const nextTab = remaining[Math.min(idx, remaining.length - 1)] ?? null;
          if (nextTab) {
            void openSession(nextTab.sessionId);
          } else {
            setActiveTabId(null);
            setOpened(null);
            setSelectedThreadId("");
            setView(null);
            setOlderEntries([]);
            setNewerEntries([]);
            setHasMoreBefore(false);
            setHasMoreAfter(false);
            setHighlightSequence(null);
            setMetadata(null);
            setLive(null);
            callbacksRef.current.draftAdapter.resetDraft();
            callbacksRef.current.onAllTabsClosed();
            lastSeqRef.current = -1;
          }
        }
      }

      refreshSessionsList({ hostId: targetHost });
    },
    [openSession, refreshSessionsList]
  );

  const handleOnboardingComplete = useCallback(
    (status: ProviderAuthStatusDto) => {
      setAuthStatus(status);
      if (bootstrap?.default_workspace && !opened) {
        void handleCreateSession(bootstrap.default_workspace).catch((e) => {
          callbacksRef.current.onError(String(e));
        });
      }
    },
    [bootstrap?.default_workspace, handleCreateSession, opened]
  );

  const handleClearThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      await api.clearThread(selectedThreadId, opened.session.id);
      setOlderEntries([]);
      setNewerEntries([]);
      setHasMoreBefore(false);
      setHasMoreAfter(false);
      setHighlightSequence(null);
      callbacksRef.current.onClearThreadOverlays();
      await refreshActiveThread();
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, [isLive, opened, refreshActiveThread, selectedThreadId]);

  const handleUnwindThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      const receipt = await api.unwindThread(selectedThreadId, opened.session.id);
      if (receipt.detail && receipt.detail.trim()) {
        callbacksRef.current.onUnwindDraft(receipt.detail);
      }
      await refreshActiveThread();
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, [isLive, opened, refreshActiveThread, selectedThreadId]);

  const handleCompactThread = useCallback(async () => {
    if (!isLive || !selectedThreadId || !opened) return;
    try {
      await api.compactThread(selectedThreadId, opened.session.id);
      await refreshActiveThread();
    } catch (e) {
      callbacksRef.current.onError(String(e));
    }
  }, [isLive, opened, refreshActiveThread, selectedThreadId]);

  const handleStopThread = useCallback(
    (threadId: string) => {
      const cur = openedRef.current;
      if (!cur) return;
      api
        .stopThread(threadId, cur.session.id)
        .then(() => refreshActiveThread())
        .catch((err) => callbacksRef.current.onError(String(err)));
    },
    [refreshActiveThread]
  );

  const handleResumeThread = useCallback(
    (threadId: string) => {
      const cur = openedRef.current;
      if (!cur) return;
      api
        .resumeThread(threadId, cur.session.id)
        .then(() => refreshActiveThread())
        .catch((err) => callbacksRef.current.onError(String(err)));
    },
    [refreshActiveThread]
  );

  const threadDecisions = useMemo(
    () => (view?.decisions ?? []).filter((d) => d.thread === selectedThreadId),
    [selectedThreadId, view?.decisions]
  );

  const openTabStatuses = useMemo<Record<string, SessionTabStatus>>(() => {
    const out: Record<string, SessionTabStatus> = {};
    for (const t of openTabs) {
      out[t.sessionId] = t.status;
    }
    return out;
  }, [openTabs]);

  const hasWaitingTabs = useMemo(
    () =>
      openTabs.some(
        (t) =>
          t.sessionId !== activeTabId &&
          (t.status === "waiting" || t.status === "failed" || t.unread)
      ),
    [activeTabId, openTabs]
  );

  const runningJobsCount = useMemo(
    () =>
      (metadata?.jobs ?? []).filter(
        (j) =>
          j.kind === "shell" &&
          j.background &&
          (j.state === "running" || j.state === "stopping")
      ).length,
    [metadata?.jobs]
  );

  const groupedSessions = useMemo(
    () =>
      groupSessionsByWorkspace(
        sessions,
        openTabs,
        activeIds,
        opened?.session.id,
        workspaceGroups
      ),
    [activeIds, openTabs, opened?.session.id, sessions, workspaceGroups]
  );

  const activeSessionHostId = useMemo(() => {
    if (!activeTabId) return sidebarHostId;
    return openTabs.find((t) => t.sessionId === activeTabId)?.hostId || "local";
  }, [activeTabId, openTabs, sidebarHostId]);

  const sidebarHostName = useMemo(() => {
    if (sidebarHostId === "local") return "Local";
    return machines.find((m) => m.id === sidebarHostId)?.name || sidebarHostId.slice(0, 8);
  }, [machines, sidebarHostId]);

  const onboardingActive = Boolean(
    sidebarHostId === "local" &&
      openTabs.length === 0 &&
      bootstrap &&
      authStatus &&
      !authStatus.has_any_auth
  );

  return {
    machines,
    sidebarHostId,
    sidebarHostName,
    activeSessionHostId,
    switchingHost,
    selectHost,
    refreshMachines,
    bootstrap,
    authStatus,
    setAuthStatus,
    onboardingActive,
    workspaceGroups,
    sessions,
    groupedSessions,
    activeIds,
    nextBefore,
    search,
    setSearch,
    loadingSessions,
    openTabs,
    openTabsRef,
    activeTabId,
    activeTabIdRef,
    opened,
    openedRef,
    selectedThreadId,
    view,
    hasMoreBefore,
    hasMoreAfter,
    hasMoreAfterRef,
    loadingMore,
    loadingNewer,
    highlightSequence,
    highlightToken,
    highlightAlign,
    threadTurns,
    metadata,
    models,
    refreshingModels,
    refreshModels,
    isModelUnavailable,
    canSubmitToModel,
    live,
    lspBySession,
    combinedEntries,
    fallbackTodos,
    threads,
    activeThreadSummary,
    liveAttempt,
    isThreadBusy,
    isThreadStopping,
    isThreadHeldOrInterrupted,
    queuedMessages,
    waitingAgentsCount,
    activeAgentsCount,
    otherWaitingChildren,
    currentProfile,
    currentMode,
    currentYolo,
    budget,
    usedTokens,
    budgetPct,
    isRootThread,
    isLive,
    threadDecisions,
    openTabStatuses,
    hasWaitingTabs,
    runningJobsCount,
    refreshSessionsList,
    openSession,
    closeTab,
    refreshActiveThread,
    handleSelectThread,
    handleLoadMore,
    handleLoadNewer,
    handleJumpToLatest,
    handleJumpToSequenceInThread,
    handleJumpToActiveSequence,
    handleResumeAllInterrupted,
    handleModeChange,
    handleToggleYolo,
    handleModelChange,
    handleSelectPolicyOption,
    handleCreateSession,
    handleForkSession,
    handleRenameSession,
    handleDeleteSession,
    handleOnboardingComplete,
    handleClearThread,
    handleUnwindThread,
    handleCompactThread,
    handleStopThread,
    handleResumeThread,
  };
}
