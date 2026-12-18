import React from "react";
import { Play } from "lucide-react";
import type { OpenedSessionDto, ThreadSummary } from "../types/bob";

interface ChildAttentionBarProps {
  mode: OpenedSessionDto["mode"];
  childrenNeedingAttention: ThreadSummary[];
  onSelectThread: (threadId: string) => void;
  onResumeThread: (threadId: string) => void;
  onOpenAgents: () => void;
  onResumeAllInterrupted: () => void;
}

export const ChildAttentionBar: React.FC<ChildAttentionBarProps> = ({
  mode,
  childrenNeedingAttention,
  onSelectThread,
  onResumeThread,
  onOpenAgents,
  onResumeAllInterrupted,
}) => {
  if (childrenNeedingAttention.length === 0) return null;

  return (
    <div className="child-attention-bar" role="status">
      <div className="child-attention-items">
        {childrenNeedingAttention.slice(0, 3).map((child) => {
          const needsInput = child.needs_approval;
          const interrupted =
            child.state === "held" || child.state === "interrupted";
          return (
            <div key={child.id} className="child-attention-row">
              <span className="agent-dot waiting" />
              <span className="child-attention-label">
                <strong>{child.name || "Agent"}</strong>
                <span>
                  {needsInput ? " needs input or approval" : " was interrupted"}
                </span>
              </span>
              <div className="child-attention-actions">
                <button
                  type="button"
                  className="btn-secondary child-att-btn"
                  onClick={() => onSelectThread(child.id)}
                >
                  {needsInput ? "Respond" : "Inspect"}
                </button>
                {mode === "live" && interrupted && (
                  <button
                    type="button"
                    className="btn-secondary child-att-btn"
                    onClick={() => onResumeThread(child.id)}
                  >
                    <Play size={10} color="var(--green)" />
                    Resume
                  </button>
                )}
              </div>
            </div>
          );
        })}
        {childrenNeedingAttention.length > 3 && (
          <div className="child-attention-more">
            <span>
              +{childrenNeedingAttention.length - 3} more agents need attention
            </span>
            <div className="child-attention-actions">
              <button
                type="button"
                className="btn-ghost child-att-btn"
                onClick={onOpenAgents}
              >
                Open Agents
              </button>
              {mode === "live" &&
                childrenNeedingAttention.some(
                  (t) => t.state === "held" || t.state === "interrupted"
                ) && (
                  <button
                    type="button"
                    className="btn-secondary child-att-btn"
                    onClick={onResumeAllInterrupted}
                  >
                    Resume all
                  </button>
                )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
