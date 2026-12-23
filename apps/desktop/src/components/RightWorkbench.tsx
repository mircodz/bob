import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Palette } from "../utils/themes";
import {
  FileDiff,
  FolderTree,
  Layers,
  Plus,
  Terminal,
  Users,
  X,
} from "lucide-react";
import { AgentsSidebar } from "./AgentsSidebar";
import { GitChangesDrawer, type WorkspaceDrawerTab } from "./GitChangesDrawer";
import { JobsPane } from "./JobsPane";
import {
  TerminalPane,
  type TerminalPaneHandle,
  type TerminalSnapshot,
} from "./TerminalPane";
import type {
  GitStatusDto,
  JobSummary,
  ThreadDetails,
  ThreadSummary,
} from "../types/bob";

export type WorkbenchKind = "agents" | "files" | "diffs" | "terminal" | "jobs";

export interface WorkbenchTab {
  id: string;
  kind: WorkbenchKind;
  title: string;
  initialPath?: string | null;
  initialPathToken?: number;
  workspace?: string;
  hostId?: string;
  terminalNumber?: number;
}

const LAUNCHER_ID = "__launcher__";
const DEFAULT_WIDTH = 520;
const MIN_WIDTH = 280;

function clampWorkbenchWidth(w: number): number {
  const maxW = Math.max(MIN_WIDTH, window.innerWidth - 360);
  if (!Number.isFinite(w)) return Math.min(DEFAULT_WIDTH, maxW);
  return Math.max(MIN_WIDTH, Math.min(maxW, Math.round(w)));
}

function readWidth(key: string, fallback: number): number {
  try {
    const raw = localStorage.getItem(key);
    if (raw) {
      const n = Number(raw);
      if (Number.isFinite(n) && n >= MIN_WIDTH) return clampWorkbenchWidth(n);
    }
  } catch {
    // ignore
  }
  return clampWorkbenchWidth(fallback);
}

interface RightWorkbenchProps {
  visible: boolean;
  workspace: string;
  hostId?: string;
  theme: Palette;
  tabs: WorkbenchTab[];
  activeTabId: string | null;
  onSelectTab: (id: string | null) => void;
  onOpenKind: (kind: WorkbenchKind, initialPath?: string | null) => void;
  onCloseTab: (id: string) => void;
  onRenameTab: (id: string, title: string) => void;
  onCollapse: () => void;
  // Agents props
  threads: ThreadSummary[];
  threadDetails: ThreadDetails[];
  rootThreadId: string;
  selectedThreadId: string;
  mode: "live" | "read_only" | "connecting";
  onSelectThread: (threadId: string) => void;
  onStopThread: (threadId: string) => void;
  onResumeThread: (threadId: string) => void;
  // Git / Files props
  gitStatus: GitStatusDto | null;
  onRefreshGitStatus: () => Promise<void> | void;
  onInsertMention?: (path: string) => void;
  // Terminal integration props
  onRegisterTerminalHandle?: (tabId: string, handle: TerminalPaneHandle | null) => void;
  onAttachTerminal?: (snapshot: TerminalSnapshot) => void;
  // Jobs props
  sessionId: string;
  jobs: JobSummary[];
  onRefreshJobs: () => void;
  onError: (message: string) => void;
}

function tabIcon(kind: WorkbenchKind) {
  switch (kind) {
    case "agents":
      return <Users size={12} />;
    case "files":
      return <FolderTree size={12} />;
    case "diffs":
      return <FileDiff size={12} />;
    case "terminal":
      return <Terminal size={12} />;
    case "jobs":
      return <Layers size={12} />;
  }
}

export const RightWorkbench: React.FC<RightWorkbenchProps> = ({
  visible,
  workspace,
  hostId,
  theme,
  tabs,
  activeTabId,
  onSelectTab,
  onOpenKind,
  onCloseTab,
  onRenameTab,
  onCollapse,
  threads,
  threadDetails,
  rootThreadId,
  selectedThreadId,
  mode,
  onSelectThread,
  onStopThread,
  onResumeThread,
  gitStatus,
  onRefreshGitStatus,
  onInsertMention,
  onRegisterTerminalHandle,
  onAttachTerminal,
  sessionId,
  jobs,
  onRefreshJobs,
  onError,
}) => {
  const showLauncher = tabs.length === 0 || activeTabId === LAUNCHER_ID;
  const activeTab = useMemo(
    () => (showLauncher ? null : tabs.find((t) => t.id === activeTabId) ?? tabs[0] ?? null),
    [activeTabId, showLauncher, tabs]
  );

  const [width, setWidth] = useState<number>(() =>
    readWidth("bob-wb-width", DEFAULT_WIDTH)
  );
  const [resizing, setResizing] = useState(false);
  const resizeCleanupRef = useRef<(() => void) | null>(null);

  const startResize = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      resizeCleanupRef.current?.();
      const startX = e.clientX;
      const startW = width;
      let latest = startW;
      const prevUserSelect = document.body.style.userSelect;
      document.body.style.userSelect = "none";
      setResizing(true);

      const onMove = (ev: MouseEvent) => {
        latest = clampWorkbenchWidth(startW + (startX - ev.clientX));
        setWidth(latest);
      };
      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        document.body.style.userSelect = prevUserSelect;
        resizeCleanupRef.current = null;
      };
      const onUp = () => {
        cleanup();
        setResizing(false);
        try {
          localStorage.setItem("bob-wb-width", String(latest));
        } catch {
          // ignore
        }
      };
      resizeCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [width]
  );

  useEffect(() => {
    return () => {
      resizeCleanupRef.current?.();
    };
  }, []);

  // Clamp width if window shrinks
  useEffect(() => {
    const onWinResize = () => {
      setWidth((w) => clampWorkbenchWidth(w));
    };
    window.addEventListener("resize", onWinResize);
    return () => window.removeEventListener("resize", onWinResize);
  }, []);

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
        (t) => t.id !== rootThreadId && (t.state === "active" || t.state === "stopping")
      ).length,
    [rootThreadId, threads]
  );

  const subagentCount = useMemo(
    () => threads.filter((t) => t.id !== rootThreadId).length,
    [rootThreadId, threads]
  );

  const dirtyCount = gitStatus?.dirty ?? 0;
  const runningJobsCount = useMemo(
    () =>
      jobs.filter(
        (j) => j.state === "running" || j.state === "queued" || j.state === "stopping"
      ).length,
    [jobs]
  );

  const handleOpenSibling = useCallback(
    (target: WorkspaceDrawerTab, path: string) => {
      onOpenKind(target === "files" ? "files" : "diffs", path);
    },
    [onOpenKind]
  );

  const terminalTabs = useMemo(() => tabs.filter((t) => t.kind === "terminal"), [tabs]);
  const diffsTab = useMemo(() => tabs.find((t) => t.kind === "diffs") ?? null, [tabs]);
  const filesTab = useMemo(() => tabs.find((t) => t.kind === "files") ?? null, [tabs]);
  const jobsTab = useMemo(() => tabs.find((t) => t.kind === "jobs") ?? null, [tabs]);

  return (
    <aside
      className={`workbench-rail ${resizing ? "resizing" : ""}`}
      style={{ width, display: visible ? "flex" : "none" }}
    >
      <div
        className={`workbench-resize-handle ${resizing ? "dragging" : ""}`}
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize side panel"
        title="Drag to resize · double-click to reset"
        onMouseDown={startResize}
        onDoubleClick={() => {
          const reset = clampWorkbenchWidth(DEFAULT_WIDTH);
          setWidth(reset);
          try {
            localStorage.setItem("bob-wb-width", String(reset));
          } catch {
            // ignore
          }
        }}
      />

      <div className="workbench-head">
        {tabs.length === 0 ? (
          <div className="workbench-head-label">Panel</div>
        ) : (
          <div className="workbench-tabs" role="tablist" aria-label="Side panel tabs">
            {tabs.map((tab) => {
              const selected = !showLauncher && activeTab?.id === tab.id;
              return (
                <div
                  key={tab.id}
                  role="tab"
                  tabIndex={0}
                  aria-selected={selected}
                  className={`workbench-tab ${selected ? "active" : ""}`}
                  onClick={() => onSelectTab(tab.id)}
                  onKeyDown={(e) => {
                    if (e.target !== e.currentTarget) return;
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      onSelectTab(tab.id);
                    }
                  }}
                  onMouseDown={(e) => {
                    if (e.button === 1) {
                      e.preventDefault();
                      onCloseTab(tab.id);
                    }
                  }}
                  title={tab.title}
                >
                  <span className="workbench-tab-icon">{tabIcon(tab.kind)}</span>
                  <span className="workbench-tab-label">{tab.title}</span>
                  {tab.kind === "agents" && waitingAgentsCount > 0 && (
                    <span className="workbench-tab-dot waiting" />
                  )}
                  {tab.kind === "agents" && waitingAgentsCount === 0 && activeAgentsCount > 0 && (
                    <span className="workbench-tab-dot active" />
                  )}
                  {tab.kind === "diffs" && dirtyCount > 0 && (
                    <span className="workbench-tab-count mono">{dirtyCount}</span>
                  )}
                  {tab.kind === "jobs" && runningJobsCount > 0 && (
                    <span className="workbench-tab-dot active" />
                  )}
                  {tab.kind === "jobs" && runningJobsCount === 0 && jobs.length > 0 && (
                    <span className="workbench-tab-count mono">{jobs.length}</span>
                  )}
                  <button
                    type="button"
                    className="workbench-tab-close"
                    aria-label={`Close ${tab.title}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      onCloseTab(tab.id);
                    }}
                  >
                    <X size={11} />
                  </button>
                </div>
              );
            })}
            <button
              type="button"
              className={`workbench-add-btn ${showLauncher ? "active" : ""}`}
              title="Open panel tab"
              onClick={() =>
                onSelectTab(showLauncher ? tabs[0]?.id ?? null : LAUNCHER_ID)
              }
            >
              <Plus size={13} />
            </button>
          </div>
        )}

        <button
          type="button"
          className="btn-ghost workbench-collapse-btn"
          onClick={onCollapse}
          title="Hide panel (Ctrl+T)"
        >
          <X size={13} />
        </button>
      </div>

      <div className="workbench-body">
        {showLauncher && (
          <div className="workbench-launcher">
            <div className="workbench-launcher-title">Open in panel</div>
            <div className="workbench-launcher-list">
              <button
                type="button"
                className="workbench-launcher-card"
                onClick={() => onOpenKind("agents")}
              >
                <span className="workbench-launcher-icon">
                  <Users size={15} />
                </span>
                <span className="workbench-launcher-copy">
                  <span className="workbench-launcher-name">
                    Agents
                    {waitingAgentsCount > 0 ? (
                      <span className="badge badge-warn mono">{waitingAgentsCount} waiting</span>
                    ) : activeAgentsCount > 0 ? (
                      <span className="badge badge-neutral mono">{activeAgentsCount} active</span>
                    ) : subagentCount > 0 ? (
                      <span className="badge badge-neutral mono">{subagentCount}</span>
                    ) : null}
                  </span>
                  <span className="workbench-launcher-desc">Inspect &amp; message subagents</span>
                </span>
              </button>

              <button
                type="button"
                className="workbench-launcher-card"
                onClick={() => onOpenKind("files")}
              >
                <span className="workbench-launcher-icon">
                  <FolderTree size={15} />
                </span>
                <span className="workbench-launcher-copy">
                  <span className="workbench-launcher-name">Files</span>
                  <span className="workbench-launcher-desc">Browse workspace files &amp; code</span>
                </span>
              </button>

              <button
                type="button"
                className="workbench-launcher-card"
                onClick={() => onOpenKind("diffs")}
              >
                <span className="workbench-launcher-icon">
                  <FileDiff size={15} />
                </span>
                <span className="workbench-launcher-copy">
                  <span className="workbench-launcher-name">
                    Diffs
                    {dirtyCount > 0 && (
                      <span className="badge badge-neutral mono">{dirtyCount} changed</span>
                    )}
                  </span>
                  <span className="workbench-launcher-desc">Git status &amp; working-tree diffs</span>
                </span>
              </button>

              <button
                type="button"
                className="workbench-launcher-card"
                onClick={() => onOpenKind("terminal")}
              >
                <span className="workbench-launcher-icon">
                  <Terminal size={15} />
                </span>
                <span className="workbench-launcher-copy">
                  <span className="workbench-launcher-name">Terminal</span>
                  <span className="workbench-launcher-desc">Interactive shell in workspace</span>
                </span>
              </button>

              <button
                type="button"
                className="workbench-launcher-card"
                onClick={() => onOpenKind("jobs")}
              >
                <span className="workbench-launcher-icon">
                  <Layers size={15} />
                </span>
                <span className="workbench-launcher-copy">
                  <span className="workbench-launcher-name">
                    Jobs
                    {runningJobsCount > 0 ? (
                      <span className="badge badge-live mono">
                        {runningJobsCount} running
                      </span>
                    ) : jobs.length > 0 ? (
                      <span className="badge badge-neutral mono">{jobs.length}</span>
                    ) : null}
                  </span>
                  <span className="workbench-launcher-desc">
                    Background commands &amp; live stdout
                  </span>
                </span>
              </button>
            </div>
          </div>
        )}

        {!showLauncher && activeTab?.kind === "agents" && (
          <AgentsSidebar
            embedded
            threads={threads}
            threadDetails={threadDetails}
            rootThreadId={rootThreadId}
            selectedThreadId={selectedThreadId}
            mode={mode}
            onSelect={onSelectThread}
            onStop={onStopThread}
            onResume={onResumeThread}
          />
        )}

        {/* Keep Diffs and Files tabs mounted while open so tree expansion, filters, and selection persist */}
        {diffsTab && (
          <div
            className="wb-terminal-slot"
            style={{
              display: !showLauncher && activeTab?.id === diffsTab.id ? "flex" : "none",
            }}
          >
            <GitChangesDrawer
              mode="changes"
              workspace={workspace}
              hostId={hostId}
              status={gitStatus}
              initialPath={diffsTab.initialPath}
              initialPathToken={diffsTab.initialPathToken}
              onOpenSiblingTab={handleOpenSibling}
              onRefreshStatus={onRefreshGitStatus}
              onInsertMention={onInsertMention}
            />
          </div>
        )}

        {filesTab && (
          <div
            className="wb-terminal-slot"
            style={{
              display: !showLauncher && activeTab?.id === filesTab.id ? "flex" : "none",
            }}
          >
            <GitChangesDrawer
              mode="files"
              workspace={workspace}
              hostId={hostId}
              status={gitStatus}
              initialPath={filesTab.initialPath}
              initialPathToken={filesTab.initialPathToken}
              onOpenSiblingTab={handleOpenSibling}
              onRefreshStatus={onRefreshGitStatus}
              onInsertMention={onInsertMention}
            />
          </div>
        )}

        {jobsTab && (
          <div
            className="wb-terminal-slot"
            style={{
              display: !showLauncher && activeTab?.id === jobsTab.id ? "flex" : "none",
            }}
          >
            <JobsPane
              sessionId={sessionId}
              hostId={hostId}
              jobs={jobs}
              mode={mode}
              initialJobId={jobsTab.initialPath}
              initialJobToken={jobsTab.initialPathToken}
              onRefresh={onRefreshJobs}
              onError={onError}
            />
          </div>
        )}

        {/* Keep terminal tabs mounted while hidden so shells stay alive across tab switches */}
        {terminalTabs.map((tab) => {
          const isVisible = visible && !showLauncher && activeTab?.id === tab.id;
          return (
            <div
              key={tab.id}
              className="wb-terminal-slot"
              style={{ display: isVisible ? "flex" : "none" }}
            >
              <TerminalPane
                tabId={tab.id}
                title={tab.title}
                workspace={tab.workspace || workspace}
                hostId={tab.hostId || hostId}
                theme={theme}
                visible={isVisible}
                onRegisterHandle={onRegisterTerminalHandle}
                onAttachToChat={onAttachTerminal}
                onTitleChange={(shell) => {
                  const num = tab.terminalNumber ?? 1;
                  onRenameTab(tab.id, num > 1 ? `${shell} ${num}` : shell);
                }}
              />
            </div>
          );
        })}
      </div>
    </aside>
  );
};
