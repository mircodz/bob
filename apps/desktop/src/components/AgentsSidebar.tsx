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
  onClose: () => void;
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
      const aWait = a.needs_approval || a.state === "held" ? 0 : 1;
      const bWait = b.needs_approval || b.state === "held" ? 0 : 1;
      return aWait - bWait;
    });
    return { activeGroup: active, doneGroup: done };
  }, [threads, rootThreadId]);

  const renderRow = (t: ThreadSummary, done: boolean) => {
    const isRoot = t.id === rootThreadId;
    const rawDepth = isRoot ? 0 : depthMap.get(t.id) ?? 1;
    // Align top-level subagents cleanly with Main; indent only nested grandchildren
    const extraIndent = rawDepth > 1 ? Math.min(rawDepth - 1, 3) * 10 : 0;
    const label = isRoot ? "Main" : t.name || "Agent";
    const selected = t.id === selectedThreadId;
    const canStop = mode === "live" && (t.state === "active" || t.state === "stopping");
    const canResume =
      mode === "live" && (t.state === "interrupted" || t.state === "held");

    return (
      <div
        key={t.id}
        className={`agent-row ${selected ? "selected" : ""} ${done ? "done" : ""}`}
        style={extraIndent ? { paddingLeft: 8 + extraIndent } : undefined}
        onClick={() => onSelect(t.id)}
        role="button"
        tabIndex={0}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") onSelect(t.id);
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

  return (
    <aside className="agents-rail">
      <div className="agents-head">
        <div className="agents-head-title">
          <span>Agents</span>
          <span className="agents-count mono">{threads.length}</span>
        </div>
        <button
          type="button"
          className="btn-ghost"
          style={{ height: 24, width: 24, padding: 0 }}
          onClick={onClose}
          title="Close sidebar (Ctrl+T)"
        >
          <X size={13} />
        </button>
      </div>

      <div className="agents-list">
        {activeGroup.map((t) => renderRow(t, false))}
        {doneGroup.length > 0 && (
          <div className="agent-done-section">
            <div className="agent-section-label">Completed · {doneGroup.length}</div>
            {doneGroup.map((t) => renderRow(t, true))}
          </div>
        )}
      </div>
    </aside>
  );
};
