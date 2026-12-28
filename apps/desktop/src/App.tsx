import React, { useCallback, useEffect, useRef, useState } from "react";
import { Activity, BarChart3, Brain, Plus, Terminal } from "lucide-react";
import { api } from "./api/tauri";
import { ActivityBar } from "./components/ActivityBar";
import { BrowserRequestBanner } from "./components/BrowserRequestBanner";
import { ChildAttentionBar } from "./components/ChildAttentionBar";
import { CommandPalette } from "./components/CommandPalette";
import { Composer } from "./components/Composer";
import { MemoryView } from "./components/MemoryView";
import {
  DeleteSessionModal,
  InspectorModal,
  NewSessionModal,
  RenameSessionModal,
} from "./components/Modals";
import { PromptDeck } from "./components/PromptDeck";
import { ProviderOnboarding } from "./components/ProviderOnboarding";
import { RightWorkbench, type WorkbenchKind } from "./components/RightWorkbench";
import { SessionBanners } from "./components/SessionBanners";
import { SessionDiagnosticsView } from "./components/SessionDiagnosticsView";
import { SessionsSidebar } from "./components/SessionsSidebar";
import { SessionTopbar } from "./components/SessionTopbar";
import { SettingsModal, type SettingsTab } from "./components/SettingsModal";
import { StatsView } from "./components/StatsView";
import { TabBar } from "./components/TabBar";
import { TranscriptView } from "./components/TranscriptView";
import { useCommandRegistry } from "./hooks/useCommandRegistry";
import { useComposerPopovers, useComposerState } from "./hooks/useComposerState";
import { useGlobalShortcuts } from "./hooks/useGlobalShortcuts";
import { useSessionTabs, type DraftAdapter } from "./hooks/useSessionTabs";
import { useSidebarLayout } from "./hooks/useSidebarLayout";
import { useVoiceDictation } from "./hooks/useVoiceDictation";
import { useWorkbench } from "./hooks/useWorkbench";
import type { JobSummary } from "./types/bob";
import type { ExecuteSlashCommand } from "./utils/promptCommands";

interface InspectorState {
  title: string;
  text?: string;
  markdown?: boolean;
  imageUrl?: string;
  imageMeta?: string;
}

export const App: React.FC = () => {
  const layout = useSidebarLayout();

  const [page, setNav] = useState<
    | "sessions" | "stats" | "memories" | "diagnostics"
    | { sessionId: string; threadId: string; operationId: string }
  >("sessions");
  const nav = typeof page === "string" ? page : "diagnostics";
  const [bannerError, setBannerError] = useState<string | null>(null);
  const [findOpen, setFindOpen] = useState(false);
  const [findFocusToken, setFindFocusToken] = useState(0);
  const [newSessionOpen, setNewSessionOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<{
    sessionId: string;
    title: string;
  } | null>(null);
  const [renameTarget, setRenameTarget] = useState<{
    sessionId: string;
    title: string;
  } | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [inspector, setInspector] = useState<InspectorState | null>(null);
  const [remoteRunning, setRemoteRunning] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab | null>(null);

  useEffect(() => {
    api
      .remoteStatus()
      .then((s) => setRemoteRunning(s.running))
      .catch(() => {});
  }, []);

  // Bridge refs connect session/voice callbacks to later hooks without circular
  // dependencies; each ref is updated synchronously during render.
  const bridgeRef = useRef<{
    draftAdapter: DraftAdapter;
    onUnwindDraft: (text: string) => void;
    insertSpokenText: (text: string) => void;
  }>({
    draftAdapter: {
      readDraftSnapshot: () => ({
        draft: "",
        pendingImages: [],
        pendingTerminals: [],
      }),
      restoreDraftSnapshot: () => {},
      resetDraft: () => {},
    },
    onUnwindDraft: () => {},
    insertSpokenText: () => {},
  });
  const executeSlashCommandRef = useRef<ExecuteSlashCommand>(async () => false);

  const enterSessionsNav = useCallback(() => setNav("sessions"), []);

  const sessionTabs = useSessionTabs({
    draftAdapter: {
      readDraftSnapshot: () => bridgeRef.current.draftAdapter.readDraftSnapshot(),
      restoreDraftSnapshot: (snapshot, syncCursor) =>
        bridgeRef.current.draftAdapter.restoreDraftSnapshot(snapshot, syncCursor),
      resetDraft: () => bridgeRef.current.draftAdapter.resetDraft(),
    },
    onAllTabsClosed: () => {
      setFindOpen(false);
    },
    onClearThreadOverlays: () => {
      setFindOpen(false);
    },
    onUnwindDraft: (text) => bridgeRef.current.onUnwindDraft(text),
    onError: setBannerError,
    onEnterSessionsNav: enterSessionsNav,
  });

  // An uncached switch selects the new tab before its preview replaces `opened`.
  const activeSession = sessionTabs.opened?.session.id === sessionTabs.activeTabId
    ? sessionTabs.opened
    : null;
  const workbench = useWorkbench({
    openTabs: sessionTabs.openTabs,
    activeSessionId: activeSession?.session.id ?? null,
    activeHostId: sessionTabs.activeSessionHostId,
    activeWorkspace: activeSession?.session.workspace ?? null,
    viewSequence: sessionTabs.view?.sequence,
    onEnterSessionsNav: enterSessionsNav,
  });

  const voice = useVoiceDictation({
    sessionWorkspace: sessionTabs.opened?.session.workspace,
    defaultWorkspace: sessionTabs.bootstrap?.default_workspace,
    onInsertSpokenText: (text) => bridgeRef.current.insertSpokenText(text),
    onOpenVoiceSettings: () => setSettingsTab("voice"),
    onError: setBannerError,
  });

  const composer = useComposerState({
    opened: activeSession,
    activeTabId: sessionTabs.activeTabId,
    view: sessionTabs.view,
    selectedThreadId: sessionTabs.selectedThreadId,
    canSubmitToModel: sessionTabs.canSubmitToModel,
    sessions: sessionTabs.sessions,
    hasMoreAfterRef: sessionTabs.hasMoreAfterRef,
    workbenchTabsRef: workbench.workbenchTabsRef,
    readTerminalSnapshotById: workbench.readTerminalSnapshotById,
    executeSlashCommandRef,
    handleJumpToLatest: sessionTabs.handleJumpToLatest,
    refreshActiveThread: sessionTabs.refreshActiveThread,
    refreshSessionsList: sessionTabs.refreshSessionsList,
    onError: setBannerError,
  });
  bridgeRef.current.draftAdapter = composer.draftAdapter;
  bridgeRef.current.onUnwindDraft = (text) =>
    composer.replaceDraftAndFocus(text, false);
  bridgeRef.current.insertSpokenText = composer.insertSpokenText;

  const {
    agentsOpen, setAgentsOpen, openWorkbenchKind, workbenchTabs,
    activeWorkbenchTabId, setActiveWorkbenchTabId, refreshGitStatus,
  } = workbench;
  const { textareaRef } = composer;

  const handleOpenNewSession = useCallback(() => setNewSessionOpen(true), []);
  const handleOpenFind = useCallback(() => {
    setFindOpen(true);
    setFindFocusToken((t) => t + 1);
  }, []);
  const handleToggleFind = useCallback(() => {
    setFindOpen((open) => {
      if (!open) {
        setFindFocusToken((t) => t + 1);
        return true;
      }
      return false;
    });
  }, []);
  const handleCloseFind = useCallback(() => setFindOpen(false), []);
  const handleOpenJobs = useCallback(
    (job?: JobSummary) => {
      openWorkbenchKind("jobs", job?.id ?? undefined);
    },
    [openWorkbenchKind]
  );
  const handleToggleNav = useCallback(
    (target: "stats" | "memories" | "diagnostics") => {
      setNav(nav === target ? "sessions" : target);
    },
    [nav]
  );
  const handleOpenSettings = useCallback((tab: SettingsTab) => {
    setSettingsTab(tab);
  }, []);
  const selectedPanel = workbenchTabs.find((t) => t.id === activeWorkbenchTabId);
  const activeWorkbenchKind = nav === "sessions" && agentsOpen ? selectedPanel?.kind ?? null : null;

  const handleToggleActivityWorkbench = useCallback(
    (kind: WorkbenchKind) => {
      if (activeWorkbenchKind === kind) {
        setAgentsOpen(false);
        textareaRef.current?.focus();
        return;
      }
      if (kind === "terminal") {
        const existing = selectedPanel?.kind === "terminal"
          ? selectedPanel
          : workbenchTabs.find((t) => t.kind === "terminal");
        if (existing) {
          enterSessionsNav();
          setAgentsOpen(true);
          setActiveWorkbenchTabId(existing.id);
          return;
        }
      } else if (document.activeElement?.closest(".workbench-rail")) {
        textareaRef.current?.focus();
      }
      if (kind === "diffs" || kind === "files") void refreshGitStatus();
      openWorkbenchKind(kind);
    },
    [activeWorkbenchKind, enterSessionsNav, openWorkbenchKind, refreshGitStatus, selectedPanel,
      setActiveWorkbenchTabId, setAgentsOpen, textareaRef, workbenchTabs]
  );

  const handleToggleAgents = useCallback(() => {
    setAgentsOpen((v) => !v);
  }, [setAgentsOpen]);
  const handleInspect = useCallback(
    (title: string, text: string, markdown?: boolean) => {
      setInspector({ title, text, markdown });
    },
    []
  );
  const handleInspectImage = useCallback(
    (title: string, imageUrl: string, imageMeta?: string) => {
      setInspector({ title, imageUrl, imageMeta });
    },
    []
  );
  const handleCloseInspector = useCallback(() => setInspector(null), []);

  const handleRequestRenameSession = useCallback(
    (sessionId: string, title: string) => {
      setRenameTarget({ sessionId, title });
    },
    []
  );

  const handleRequestDeleteSession = useCallback(
    (sessionId: string, title: string) => {
      setDeleteTarget({ sessionId, title });
    },
    []
  );

  const commands = useCommandRegistry({
    composer,
    paletteOpen,
    sessionTabs,
    workbench,
    layout,
    remoteRunning,
    voiceActiveModel: voice.voiceStatus?.active_model,
    onOpenNewSession: handleOpenNewSession,
    onRequestRenameSession: handleRequestRenameSession,
    onRequestDeleteSession: handleRequestDeleteSession,
    onOpenFind: handleOpenFind,
    onOpenJobs: handleOpenJobs,
    onToggleNav: handleToggleNav,
    onOpenSettings: handleOpenSettings,
    onToggleAgents: handleToggleAgents,
    onToggleWorkbench: handleToggleActivityWorkbench,
    onError: setBannerError,
  });
  executeSlashCommandRef.current = commands.executeSlashCommand;

  const popovers = useComposerPopovers({
    composer,
    slashInput: commands.slashInput,
    slashSuggestions: commands.slashSuggestions,
    slashArgContext: commands.slashArgContext,
    isLive: activeSession?.mode === "live",
    workspace: activeSession?.session.workspace,
    workbenchTabs: workbench.workbenchTabs,
    activeWorkbenchTabId: workbench.activeWorkbenchTabId,
    readTerminalSnapshotById: workbench.readTerminalSnapshotById,
    onError: setBannerError,
  });

  useGlobalShortcuts({
    nav,
    sessionTabs,
    composer,
    popovers,
    voice,
    paletteOpen,
    setPaletteOpen,
    findOpen,
    setFindOpen,
    onOpenFind: handleOpenFind,
    settingsTab,
    setSettingsTab,
    inspectorOpen: Boolean(inspector),
    onCloseInspector: handleCloseInspector,
    newSessionOpen,
    setNewSessionOpen,
    onToggleSidebar: layout.toggleSidebar,
    onToggleWorkbench: handleToggleActivityWorkbench,
    sessionDialogOpen: Boolean(renameTarget || deleteTarget),
    setAgentsOpen,
  });

  const { view, bootstrap, metadata } = sessionTabs;
  const opened = activeSession;
  const sessionId = opened?.session.id;
  const diagnosticTarget =
    typeof page !== "string" && page.sessionId === sessionId ? page : null;
  const handleOpenDiagnostics = useCallback(
    (threadId: string, operationId: string) => {
      if (sessionId) setNav({ sessionId, threadId, operationId });
    },
    [sessionId]
  );
  const activeTodos =
    metadata?.controls?.todos && metadata.controls.todos.length > 0
      ? metadata.controls.todos
      : sessionTabs.fallbackTodos;

  const renderSubViewTopbar = (icon: React.ReactNode, title: string) => (
    <header className="topbar">
      <div className="topbar-left">
        {icon}
        <span className="topbar-title">{title}</span>
      </div>
      <div className="topbar-right">
        <button type="button" className="btn-secondary" onClick={enterSessionsNav}>
          Back to Session
        </button>
      </div>
    </header>
  );

  if (sessionTabs.onboardingActive) {
    return (
      <ProviderOnboarding onAuthenticated={sessionTabs.handleOnboardingComplete} />
    );
  }

  return (
    <div className="app-frame">
      <TabBar
        tabs={sessionTabs.openTabs}
        activeTabId={nav === "sessions" ? sessionTabs.activeTabId : null}
        agentsOpen={workbench.agentsOpen}
        showAgentsToggle={nav === "sessions" && Boolean(activeSession)}
        activeAgentsCount={sessionTabs.activeAgentsCount}
        waitingAgentsCount={sessionTabs.waitingAgentsCount}
        onToggleAgents={handleToggleAgents}
        onOpenPalette={() => setPaletteOpen(true)}
        onSelectTab={(sid) => void sessionTabs.openSession(sid)}
        onCloseTab={(sid) => void sessionTabs.closeTab(sid)}
        onNewTab={handleOpenNewSession}
      />

      <div
        className={`app-shell ${!layout.sidebarOpen ? "rail-collapsed" : ""} ${
          layout.resizingSidebar ? "rail-resizing" : ""
        }`}
        style={
          { "--left-rail-width": `${layout.sidebarWidth}px` } as React.CSSProperties
        }
      >
        <ActivityBar
          nav={nav}
          sidebarOpen={layout.sidebarOpen}
          activeWorkbenchKind={activeWorkbenchKind}
          hasWaitingTabs={sessionTabs.hasWaitingTabs}
          activeAgentsCount={activeSession ? sessionTabs.activeAgentsCount : 0}
          waitingAgentsCount={activeSession ? sessionTabs.waitingAgentsCount : 0}
          gitDirtyCount={workbench.gitStatus?.dirty ?? 0}
          hasWorkspace={Boolean(activeSession?.session.workspace)}
          runningJobsCount={activeSession ? sessionTabs.runningJobsCount : 0}
          hasSession={Boolean(activeSession)}
          voiceListening={voice.voiceState === "listening"}
          remoteRunning={remoteRunning}
          settingsOpen={settingsTab !== null}
          onClickSessions={() => {
            if (nav !== "sessions") {
              setNav("sessions");
              if (!layout.sidebarOpen) layout.toggleSidebar();
            } else {
              layout.toggleSidebar();
            }
          }}
          onNewSession={handleOpenNewSession}
          onToggleWorkbench={handleToggleActivityWorkbench}
          onClickDiagnostics={() => handleToggleNav("diagnostics")}
          onClickStats={() => handleToggleNav("stats")}
          onClickMemories={() => handleToggleNav("memories")}
          onOpenSettings={() =>
            setSettingsTab((prev) => (prev ? null : "general"))
          }
        />

        {layout.sidebarOpen && (
          <SessionsSidebar
            machines={sessionTabs.machines}
            activeHostId={sessionTabs.sidebarHostId}
            switchingHost={sessionTabs.switchingHost}
            onSelectHost={(hostId) => void sessionTabs.selectHost(hostId)}
            onManageMachines={() => setSettingsTab("remote")}
            groupedSessions={sessionTabs.groupedSessions}
            workspaceGroups={sessionTabs.workspaceGroups}
            openTabs={sessionTabs.openTabs}
            activeIds={sessionTabs.activeIds}
            openedSessionId={opened?.session.id}
            collapsedWorkspaces={layout.collapsedWorkspaces}
            search={sessionTabs.search}
            loadingSessions={sessionTabs.loadingSessions}
            nextBefore={sessionTabs.nextBefore}
            resizingSidebar={layout.resizingSidebar}
            onSearchChange={sessionTabs.setSearch}
            onNewSession={handleOpenNewSession}
            onRefresh={() => void sessionTabs.refreshSessionsList()}
            onLoadMore={(appendBefore) =>
              void sessionTabs.refreshSessionsList({ appendBefore })
            }
            onToggleWorkspaceGroup={layout.toggleWorkspaceGroup}
            onOpenSession={(sid) => void sessionTabs.openSession(sid)}
            onForkSession={(sid) => void sessionTabs.handleForkSession(sid)}
            onRequestRenameSession={handleRequestRenameSession}
            onRequestDeleteSession={handleRequestDeleteSession}
            onStartResize={layout.startSidebarResize}
            onResetWidth={layout.resetSidebarWidth}
          />
        )}

        <main className="main-column">
          {nav === "stats" ? (
            <>
              {renderSubViewTopbar(
                <BarChart3 size={15} color="var(--text-2)" />,
                sessionTabs.sidebarHostId === "local"
                  ? "Usage & Telemetry"
                  : `Usage & Telemetry · ${sessionTabs.sidebarHostName}`
              )}
              <StatsView key={sessionTabs.sidebarHostId} />
            </>
          ) : nav === "memories" ? (
            <>
              {renderSubViewTopbar(
                <Brain size={15} color="var(--text-2)" />,
                sessionTabs.sidebarHostId === "local"
                  ? "Memories"
                  : `Memories · ${sessionTabs.sidebarHostName}`
              )}
              <MemoryView
                key={sessionTabs.sidebarHostId}
                workspace={
                  opened?.session.workspace ?? bootstrap?.default_workspace ?? null
                }
              />
            </>
          ) : nav === "diagnostics" ? (
            <>
              {renderSubViewTopbar(
                <Activity size={15} color="var(--accent)" />,
                "Session Diagnostics"
              )}
              <SessionDiagnosticsView
                key={sessionId}
                sessionId={sessionId ?? null}
                sessionTitle={opened?.session.title ?? null}
                initialThreadId={diagnosticTarget?.threadId ?? sessionTabs.selectedThreadId}
                initialOperationId={diagnosticTarget?.operationId}
              />
            </>
          ) : (
            <>
              {opened && (
                <SessionTopbar
                  opened={opened}
                  hostName={
                    sessionTabs.activeSessionHostId === "local"
                      ? undefined
                      : sessionTabs.openTabs.find(
                          (t) => t.sessionId === opened.session.id
                        )?.hostName ||
                        sessionTabs.machines.find(
                          (m) => m.id === sessionTabs.activeSessionHostId
                        )?.name ||
                        sessionTabs.activeSessionHostId.slice(0, 8)
                  }
                  gitStatus={workbench.gitStatus}
                  lspServers={sessionTabs.lspBySession[opened.session.id] ?? []}
                  budget={sessionTabs.budget}
                  usedTokens={sessionTabs.usedTokens}
                  budgetPct={sessionTabs.budgetPct}
                  findOpen={findOpen}
                  onOpenFiles={() => {
                    void workbench.refreshGitStatus();
                    workbench.openWorkbenchKind("files");
                  }}
                  onOpenDiffs={() => {
                    void workbench.refreshGitStatus();
                    workbench.openWorkbenchKind("diffs");
                  }}
                  onOpenLspSettings={() => setSettingsTab("lsp")}
                  onToggleFind={handleToggleFind}
                />
              )}

              {activeSession?.mode === "live" && sessionTabs.activeSessionHostId === "local" && (
                <BrowserRequestBanner
                  key={activeSession.session.id}
                  sessionId={activeSession.session.id}
                  onOpen={url => openWorkbenchKind("browser", url)}
                />
              )}
              <SessionBanners
                opened={opened}
                bannerError={bannerError}
                isRootThread={sessionTabs.isRootThread}
                activeThreadSummary={sessionTabs.activeThreadSummary}
                onNewSession={handleOpenNewSession}
                onDismissError={() => setBannerError(null)}
                onBackToMain={(rootTid) =>
                  void sessionTabs.handleSelectThread(rootTid)
                }
              />

              {opened && view ? (
                <>
                  <TranscriptView
                    sessionId={opened.session.id}
                    entries={sessionTabs.combinedEntries}
                    isRootThread={sessionTabs.isRootThread}
                    threadId={sessionTabs.selectedThreadId}
                    threads={view.threads}
                    onSelectThread={sessionTabs.handleSelectThread}
                    onOpenDiagnostics={handleOpenDiagnostics}
                    liveAttempt={sessionTabs.liveAttempt}
                    isBusy={sessionTabs.isThreadBusy}
                    isStopping={sessionTabs.isThreadStopping}
                    hasMoreBefore={sessionTabs.hasMoreBefore}
                    loadingMore={sessionTabs.loadingMore}
                    onLoadMore={sessionTabs.handleLoadMore}
                    hasMoreAfter={sessionTabs.hasMoreAfter}
                    loadingNewer={sessionTabs.loadingNewer}
                    onLoadNewer={sessionTabs.handleLoadNewer}
                    onJumpToLatest={sessionTabs.handleJumpToLatest}
                    highlightSequence={sessionTabs.highlightSequence}
                    highlightToken={sessionTabs.highlightToken}
                    highlightAlign={sessionTabs.highlightAlign}
                    turns={sessionTabs.threadTurns}
                    findOpen={findOpen}
                    findFocusToken={findFocusToken}
                    onCloseFind={handleCloseFind}
                    onJumpToSequence={sessionTabs.handleJumpToActiveSequence}
                    onInspect={handleInspect}
                    onInspectImage={handleInspectImage}
                    hidePendingSubmissions
                  />

                  <div className="composer-deck">
                    <div className="composer-deck-inner">
                      <ChildAttentionBar
                        mode={opened.mode}
                        childrenNeedingAttention={sessionTabs.otherWaitingChildren}
                        onSelectThread={(tid) =>
                          void sessionTabs.handleSelectThread(tid)
                        }
                        onResumeThread={sessionTabs.handleResumeThread}
                        onOpenAgents={() => workbench.openWorkbenchKind("agents")}
                        onResumeAllInterrupted={() =>
                          void sessionTabs.handleResumeAllInterrupted()
                        }
                      />

                      <PromptDeck
                        sessionId={opened.session.id}
                        mode={opened.mode}
                        decisions={sessionTabs.threadDecisions}
                        controls={metadata?.controls ?? null}
                        jobs={metadata?.jobs ?? []}
                        onRefresh={() => sessionTabs.refreshActiveThread()}
                        onError={(msg) => setBannerError(msg)}
                        onInspectJob={handleOpenJobs}
                      />

                      <Composer
                        opened={opened}
                        isRootThread={sessionTabs.isRootThread}
                        activeThreadSummary={sessionTabs.activeThreadSummary}
                        isThreadBusy={sessionTabs.isThreadBusy}
                        isThreadStopping={sessionTabs.isThreadStopping}
                        isThreadHeldOrInterrupted={
                          sessionTabs.isThreadHeldOrInterrupted
                        }
                        activeTodos={activeTodos}
                        queuedMessages={sessionTabs.queuedMessages}
                        currentMode={sessionTabs.currentMode}
                        currentYolo={sessionTabs.currentYolo}
                        currentProfile={sessionTabs.currentProfile}
                        isModelUnavailable={sessionTabs.isModelUnavailable}
                        refreshingModels={sessionTabs.refreshingModels}
                        onRefreshModels={sessionTabs.refreshModels}
                        composer={composer}
                        popovers={popovers}
                        commands={commands}
                        voice={voice}
                        onOpenFileInWorkbench={(filePath) =>
                          workbench.openWorkbenchKind("files", filePath)
                        }
                        onInspectText={(title, text) => handleInspect(title, text)}
                        onInspectImage={handleInspectImage}
                        onSelectPolicyOption={sessionTabs.handleSelectPolicyOption}
                        onModelChange={sessionTabs.handleModelChange}
                        onResumeActiveThread={() =>
                          sessionTabs.handleResumeThread(
                            sessionTabs.selectedThreadId
                          )
                        }
                        onStopActiveThread={() =>
                          sessionTabs.handleStopThread(
                            sessionTabs.selectedThreadId
                          )
                        }
                      />
                    </div>
                  </div>
                </>
              ) : (
                <div className="empty-state">
                  <div className="empty-icon">
                    <Terminal size={20} />
                  </div>
                  <div
                    style={{
                      fontSize: 15,
                      fontWeight: 600,
                      color: "var(--text)",
                    }}
                  >
                    Welcome to bob
                  </div>
                  <div style={{ maxWidth: 400, fontSize: 13 }}>
                    Select any session on the left or start a new one.
                  </div>
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={handleOpenNewSession}
                  >
                    <Plus size={14} />
                    New Session
                  </button>
                </div>
              )}
            </>
          )}
        </main>

        {sessionTabs.openTabs.length > 0 && (
          <RightWorkbench
            visible={nav === "sessions" && workbench.agentsOpen}
            browserObscured={Boolean(
              newSessionOpen || renameTarget || deleteTarget || inspector || settingsTab ||
              paletteOpen || composer.policyMenuOpen || popovers.slashPopoverOpen ||
              popovers.slashArgPopoverOpen || popovers.filePopoverOpen
            )}
            theme={layout.palette}
            tabs={workbench.workbenchTabs}
            mountedTabs={workbench.mountedTabs}
            activeTabId={workbench.activeWorkbenchTabId}
            onSelectTab={workbench.setActiveWorkbenchTabId}
            onOpenKind={workbench.openWorkbenchKind}
            onCloseTab={workbench.closeWorkbenchTab}
            onRenameTab={workbench.renameWorkbenchTab}
            onCollapse={() => workbench.setAgentsOpen(false)}
            threads={sessionTabs.threads}
            threadDetails={metadata?.threads ?? []}
            rootThreadId={activeSession?.session.thread ?? ""}
            selectedThreadId={sessionTabs.selectedThreadId}
            mode={activeSession?.mode ?? "connecting"}
            onSelectThread={sessionTabs.handleSelectThread}
            onStopThread={sessionTabs.handleStopThread}
            onResumeThread={sessionTabs.handleResumeThread}
            gitStatus={workbench.gitStatus}
            onRefreshGitStatus={workbench.refreshGitStatus}
            onInsertMention={
              sessionTabs.isLive ? popovers.insertMentionAtCaret : undefined
            }
            onRegisterTerminalHandle={workbench.registerTerminalHandle}
            onAttachTerminal={
              sessionTabs.isLive ? composer.attachTerminalSnapshot : undefined
            }
            jobs={metadata?.jobs ?? []}
            onRefreshJobs={() => sessionTabs.refreshActiveThread()}
            onError={setBannerError}
          />
        )}

        {newSessionOpen && (
          <NewSessionModal
            hostId={sessionTabs.sidebarHostId}
            hostName={sessionTabs.sidebarHostName}
            defaultWorkspace={bootstrap?.default_workspace || ""}
            recentWorkspaces={bootstrap?.workspaces || []}
            onClose={() => setNewSessionOpen(false)}
            onCreate={sessionTabs.handleCreateSession}
          />
        )}

        {renameTarget && (
          <RenameSessionModal
            initialTitle={renameTarget.title}
            onClose={() => setRenameTarget(null)}
            onConfirm={async (title) => {
              await sessionTabs.handleRenameSession(renameTarget.sessionId, title);
            }}
          />
        )}

        {deleteTarget && (
          <DeleteSessionModal
            title={deleteTarget.title}
            onClose={() => setDeleteTarget(null)}
            onConfirm={() => sessionTabs.handleDeleteSession(deleteTarget.sessionId)}
          />
        )}

        {inspector && (
          <InspectorModal
            title={inspector.title}
            text={inspector.text}
            markdown={inspector.markdown}
            imageUrl={inspector.imageUrl}
            imageMeta={inspector.imageMeta}
            onClose={handleCloseInspector}
          />
        )}

        {settingsTab && (
          <SettingsModal
            initialTab={settingsTab}
            theme={layout.theme}
            onSetTheme={layout.setThemeExplicit}
            databasePath={bootstrap?.database}
            databaseHostId={sessionTabs.sidebarHostId}
            workspace={
              opened?.session.workspace ?? bootstrap?.default_workspace
            }
            sessionId={opened?.session.id ?? null}
            lspServers={
              opened ? (sessionTabs.lspBySession[opened.session.id] ?? []) : []
            }
            voiceStatus={voice.voiceStatus}
            voiceInstallProgress={voice.voiceInstallProgress}
            voiceListening={voice.voiceState === "listening"}
            voiceSupported={voice.voiceStatus?.supported !== false}
            onVoiceStatusChange={voice.setVoiceStatus}
            remoteRunning={remoteRunning}
            onRemoteStatusChange={(s) => setRemoteRunning(s.running)}
            machines={sessionTabs.machines}
            activeHostId={sessionTabs.sidebarHostId}
            onSelectMachine={(hostId) => void sessionTabs.selectHost(hostId)}
            onRefreshMachines={sessionTabs.refreshMachines}
            authStatus={sessionTabs.authStatus}
            onAuthStatusChange={sessionTabs.setAuthStatus}
            onClose={() => setSettingsTab(null)}
          />
        )}

        {paletteOpen && (
          <CommandPalette
            actions={commands.paletteActions}
            sessions={sessionTabs.sessions}
            currentSessionId={opened?.session.id ?? null}
            openTabStatuses={sessionTabs.openTabStatuses}
            onSelectSession={(sid) => void sessionTabs.openSession(sid)}
            onSelectMessageMatch={(sid, tid, seq) =>
              void sessionTabs.handleJumpToSequenceInThread(sid, tid, seq)
            }
            onClose={() => setPaletteOpen(false)}
          />
        )}
      </div>
    </div>
  );
};
