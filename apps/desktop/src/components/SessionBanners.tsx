import React from "react";
import { ArrowLeft, Bot } from "lucide-react";
import type { OpenedSessionDto, ThreadSummary } from "../types/bob";
import { shortModelName } from "../utils/format";

interface SessionBannersProps {
  opened: OpenedSessionDto | null;
  bannerError: string | null;
  isRootThread: boolean;
  activeThreadSummary: ThreadSummary | null;
  onNewSession: () => void;
  onDismissError: () => void;
  onBackToMain: (rootThreadId: string) => void;
}

export const SessionBanners: React.FC<SessionBannersProps> = ({
  opened,
  bannerError,
  isRootThread,
  activeThreadSummary,
  onNewSession,
  onDismissError,
  onBackToMain,
}) => {
  return (
    <>
      {opened?.warning && (
        <div className="banner-strip">
          <span>{opened.warning}</span>
          <button
            type="button"
            className="btn-secondary"
            style={{ height: 25, fontSize: 11.5 }}
            onClick={onNewSession}
          >
            New interactive session
          </button>
        </div>
      )}

      {bannerError && (
        <div className="banner-strip error">
          <span>{bannerError}</span>
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 24, fontSize: 11.5, color: "var(--red-text)" }}
            onClick={onDismissError}
          >
            Dismiss
          </button>
        </div>
      )}

      {opened && !isRootThread && activeThreadSummary && (
        <div className="thread-banner">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Bot size={14} />
            <span>
              Inspecting agent <strong>{activeThreadSummary.name || "Subagent"}</strong>{" "}
              <span className="mono" style={{ color: "var(--text-3)", fontSize: 11.5 }}>
                ({shortModelName(activeThreadSummary.model)})
              </span>
            </span>
          </div>
          <button
            type="button"
            className="btn-secondary"
            style={{ height: 25, fontSize: 11.5 }}
            onClick={() => onBackToMain(opened.session.thread)}
          >
            <ArrowLeft size={12} />
            Back to Main
          </button>
        </div>
      )}
    </>
  );
};
