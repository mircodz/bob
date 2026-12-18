import React from "react";
import { CornerDownLeft, Loader2, Pencil, X } from "lucide-react";
import type { OpenedSessionDto } from "../types/bob";
import type { QueuedMessageItem } from "../utils/transcript";

interface QueuedMessagesShelfProps {
  mode: OpenedSessionDto["mode"];
  queuedMessages: QueuedMessageItem[];
  hasTodos: boolean;
  steeringIds: Record<string, boolean>;
  recallingIds: Record<string, boolean>;
  onSteer: (submissionId: string) => void;
  onRecall: (submissionId: string, editText?: string) => void;
}

export const QueuedMessagesShelf: React.FC<QueuedMessagesShelfProps> = ({
  mode,
  queuedMessages,
  hasTodos,
  steeringIds,
  recallingIds,
  onSteer,
  onRecall,
}) => {
  if (queuedMessages.length === 0) return null;

  return (
    <div className={`queue-shelf ${hasTodos ? "stacked" : "top"}`}>
      <div className="queue-shelf-head">
        <span>Queued ({queuedMessages.length})</span>
      </div>
      <div className="queue-shelf-list">
        {queuedMessages.map((item) => {
          const isSteering = Boolean(steeringIds[item.id]);
          const isRecalling = Boolean(recallingIds[item.id]);
          const oneLine = item.text.replace(/\s+/g, " ").trim();
          return (
            <div key={item.id} className="queue-shelf-row">
              <span
                className="queue-shelf-text"
                title={item.text || "Queued image attachment"}
              >
                {item.attachments > 0 && (
                  <span className="queue-shelf-att">[{item.attachments} img]</span>
                )}
                {oneLine || "Image attachment"}
              </span>
              {mode === "live" && (
                <div className="queue-shelf-actions">
                  <button
                    type="button"
                    className="queue-steer-btn"
                    disabled={isSteering || isRecalling}
                    title="Interrupt current step and steer model with this message immediately"
                    onClick={() => onSteer(item.id)}
                  >
                    {isSteering ? (
                      <>
                        <Loader2 size={10} className="spin" />
                        Steering…
                      </>
                    ) : (
                      <>
                        <CornerDownLeft size={10} />
                        Steer
                      </>
                    )}
                  </button>
                  <button
                    type="button"
                    className="queue-icon-btn"
                    disabled={isSteering || isRecalling}
                    title="Recall into composer to edit"
                    onClick={() => onRecall(item.id, item.text)}
                  >
                    <Pencil size={11} />
                  </button>
                  <button
                    type="button"
                    className="queue-icon-btn"
                    disabled={isSteering || isRecalling}
                    title="Remove queued message"
                    onClick={() => onRecall(item.id)}
                  >
                    <X size={12} />
                  </button>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
};
