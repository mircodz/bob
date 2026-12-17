import React, { useMemo } from "react";
import { Play, Square, X } from "lucide-react";
import type { ThreadDetails, ThreadSummary } from "../types/bob";

interface AgentsSidebarProps {
  threads: ThreadSummary[];
  threadDetails: ThreadDetails[];
  rootThreadId: string;
  selectedThreadId: string;
  mode: "live" | "read_only" | "connecting";
  onSelect: (threadId: string) => void;
  onStop: (threadId: string) => void;
  onResume: (threadId: string) => void;
  onClose?: () => void;
  embedded?: boolean;
}

function isTerminal(state: ThreadSummary["state"]): boolean {
  return state === "completed" || state === "cancelled";
}

function dotClass(t: ThreadSummary): string {
  if (t.needs_approval || t.state === "held" || t.state === "interrupted") {
    return "waiting";
  }
  if (t.state === "active" || t.state === "stopping") return "active";
  if (t.state === "failed") return "failed";
  if (t.state === "completed" || t.state === "cancelled") return "completed";
  return "idle";
}

export const AgentsSidebar: React.FC<AgentsSidebarProps> = ({
  threads,
  threadDetails,
  rootThreadId,
  selectedThreadId,
  mode,
  onSelect,
  onStop,
  onResume,
  onClose,
  embedded = false,
}) => {
  const depthMap = useMemo(() => {
    const map = new Map<string, number>();
    for (const d of threadDetails) {
      map.set(d.thread, d.depth);
    }
    return map;
  }, [threadDetails]);

  const { activeGroup, doneGroup } = useMemo(() => {
    const active: ThreadSummary[] = [];
    const done: ThreadSummary[] = [];
    for (const t of threads) {
      if (t.id !== rootThreadId && isTerminal(t.state)) {
        done.push(t);
      } else {
        active.push(t);
      }
    }
    active.sort((a, b) => {
      if (a.id === rootThreadId) return -1;
      if (b.id === rootThreadId) return 1;
      const aUrgent =
        a.needs_approval || a.state === "held" || a.state === "interrupted"
          ? 0
          : a.state === "failed"
            ? 1
            : 2;
      const bUrgent =
        b.needs_approval || b.state === "held" || b.state === "interrupted"
          ? 0
          : b.state === "failed"
            ? 1
            : 2;
      return aUrgent - bUrgent;
    });
    return { activeGroup: active, doneGroup: done };
  }, [threads, rootThreadId]);

  const { waitingCount, failedCount } = useMemo(() => {
    let waiting = 0;
    let failed = 0;
    for (const t of threads) {
      if (t.id === rootThreadId) continue;
      if (t.needs_approval || t.state === "held" || t.state === "interrupted") {
        waiting += 1;
      } else if (t.state === "failed") {
        failed += 1;
      }
    }
    return { waitingCount: waiting, failedCount: failed };
  }, [rootThreadId, threads]);

  const renderRow = (t: ThreadSummary, done: boolean) => {
    const isRoot = t.id === rootThreadId;
    const rawDepth = isRoot ? 0 : depthMap.get(t.id) ?? 1;
    // Align top-level subagents cleanly with Main; indent only nested grandchildren
    const extraIndent = rawDepth > 1 ? Math.min(rawDepth - 1, 3) * 10 : 0;
    const label = isRoot ? "Main" : t.name || "Agent";
    const selected = t.id === selectedThreadId;
    const canStop = mode === "live" && (t.state === "active" || t.state === "stopping");
    const canResume =
      mode === "live" &&
      (t.state === "interrupted" ||
        t.state === "held" ||
        t.state === "failed" ||
        t.state === "cancelled");

    return (
      <div
        key={t.id}
        className={`agent-row ${selected ? "selected" : ""} ${done ? "done" : ""}`}
        style={extraIndent ? { paddingLeft: 8 + extraIndent } : undefined}
        onClick={() => onSelect(t.id)}
        role="button"
        tabIndex={0}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onSelect(t.id);
          }
        }}
        title={`${label} (${t.model})`}
      >
        <span className={`agent-dot ${dotClass(t)}`} />
        <span className="agent-name">{label}</span>
        {canStop && (
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 20, width: 20, padding: 0 }}
            title="Stop agent"
            onClick={(e) => {
              e.stopPropagation();
              onStop(t.id);
            }}
          >
            <Square size={10} color="var(--red-text)" />
          </button>
        )}
        {canResume && (
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 20, width: 20, padding: 0 }}
            title="Resume agent"
            onClick={(e) => {
              e.stopPropagation();
              onResume(t.id);
            }}
          >
            <Play size={10} color="var(--green)" />
          </button>
        )}
      </div>
    );
  };

  const listBody = (
    <div className="agents-list">
      {activeGroup.map((t) => renderRow(t, false))}
      {doneGroup.length > 0 && (
        <div className="agent-done-section">
          <div className="agent-section-label">Completed · {doneGroup.length}</div>
          {doneGroup.map((t) => renderRow(t, true))}
        </div>
      )}
    </div>
  );

  if (embedded) {
    return (
      <div className="agents-embedded">
        {(waitingCount > 0 || failedCount > 0) && (
          <div className="agents-embedded-status">
            {waitingCount > 0 && (
              <span className="badge badge-warn mono" style={{ height: 18, fontSize: 10 }}>
                {waitingCount} waiting
              </span>
            )}
            {failedCount > 0 && (
              <span className="badge badge-danger mono" style={{ height: 18, fontSize: 10 }}>
                {failedCount} failed
              </span>
            )}
          </div>
        )}
        {listBody}
      </div>
    );
  }

  return (
    <aside className="agents-rail">
      <div className="agents-head">
        <div className="agents-head-title">
          <span>Agents</span>
          <span className="agents-count mono">{threads.length}</span>
          {waitingCount > 0 && (
            <span className="badge badge-warn mono" style={{ height: 18, fontSize: 10 }}>
              {waitingCount} waiting
            </span>
          )}
          {failedCount > 0 && (
            <span className="badge badge-danger mono" style={{ height: 18, fontSize: 10 }}>
              {failedCount} failed
            </span>
          )}
        </div>
        {onClose && (
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 24, width: 24, padding: 0 }}
            onClick={onClose}
            title="Close sidebar (Ctrl+T)"
          >
            <X size={13} />
          </button>
        )}
      </div>

      {listBody}
    </aside>
  );
};
