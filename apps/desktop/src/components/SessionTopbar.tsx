import React from "react";
import {
  Eye,
  Folder,
  GitBranch,
  Layers,
  Loader2,
  Minimize2,
  Search,
  Server,
  Zap,
} from "lucide-react";
import type { LspServerHealthDto } from "../api/tauri";
import type { ContextBudget, GitStatusDto, OpenedSessionDto } from "../types/bob";
import { formatTokens, workspaceName } from "../utils/format";
import { summarizeLspServers } from "../utils/lsp";

interface SessionTopbarProps {
  opened: OpenedSessionDto;
  hostName?: string;
  gitStatus: GitStatusDto | null;
  lspServers: LspServerHealthDto[];
  budget: ContextBudget | null;
  usedTokens: number;
  budgetPct: number;
  findOpen: boolean;
  onOpenFiles: () => void;
  onOpenDiffs: () => void;
  onOpenLspSettings: () => void;
  onCompact: () => void;
  onToggleFind: () => void;
}

export const SessionTopbar: React.FC<SessionTopbarProps> = ({
  opened,
  hostName,
  gitStatus,
  lspServers,
  budget,
  usedTokens,
  budgetPct,
  findOpen,
  onOpenFiles,
  onOpenDiffs,
  onOpenLspSettings,
  onCompact,
  onToggleFind,
}) => {
  const lspSummary = summarizeLspServers(lspServers);

  return (
    <header className="topbar" data-tauri-drag-region>
      <div className="topbar-left">
        <span className="topbar-title" title={opened.session.title}>
          {opened.session.title || "Untitled session"}
        </span>
        {hostName && (
          <span
            className="badge badge-accent mono"
            style={{ gap: 4 }}
            title={`Running on remote machine ${hostName}`}
          >
            <Server size={10} />
            {hostName}
          </span>
        )}
        <button
          type="button"
          className="badge badge-neutral badge-btn"
          onClick={onOpenFiles}
          title={`${opened.session.workspace} — click to browse workspace files`}
        >
          <Folder size={11} />
          {workspaceName(opened.session.workspace)}
        </button>
        {gitStatus?.is_repo && (
          <button
            type="button"
            className={`git-chip ${gitStatus.dirty > 0 ? "dirty" : ""}`}
            onClick={onOpenDiffs}
            title={`Git branch ${gitStatus.branch}${
              gitStatus.dirty > 0
                ? ` · ${gitStatus.dirty} uncommitted changes`
                : " · clean"
            } — click to inspect changes`}
          >
            <GitBranch size={11} />
            <span className="mono">{gitStatus.branch || "HEAD"}</span>
            {gitStatus.ahead > 0 && (
              <span className="git-chip-sync mono">↑{gitStatus.ahead}</span>
            )}
            {gitStatus.behind > 0 && (
              <span className="git-chip-sync mono">↓{gitStatus.behind}</span>
            )}
            {gitStatus.dirty > 0 && (
              <span className="git-chip-dirty mono">{gitStatus.dirty}</span>
            )}
          </button>
        )}
        {lspSummary && (
          <button
            type="button"
            className={`lsp-chip ${lspSummary.tone}`}
            onClick={onOpenLspSettings}
            title={lspSummary.tooltip}
          >
            <span className={`lsp-chip-dot ${lspSummary.tone}`} />
            <span className="mono">{lspSummary.label}</span>
          </button>
        )}
        {opened.mode === "live" ? (
          <span className="badge badge-live">
            <Zap size={10} />
            Live
          </span>
        ) : opened.mode === "connecting" ? (
          <span className="badge badge-neutral">
            <Loader2 size={10} className="spin" />
            Connecting
          </span>
        ) : (
          <span className="badge badge-readonly">
            <Eye size={10} />
            Read-only
          </span>
        )}
      </div>

      <div className="topbar-right">
        {budget && budget.context_window > 0 && (
          <div
            className="budget-pill"
            title={`Context: ${usedTokens.toLocaleString()} / ${budget.context_window.toLocaleString()} tokens (${budgetPct}%)`}
          >
            <Layers size={11} color="var(--text-3)" />
            <span>
              {formatTokens(usedTokens)} / {formatTokens(budget.context_window)}
            </span>
            <div className="budget-bar">
              <div
                className={`budget-bar-fill ${
                  budgetPct >= 85 ? "danger" : budgetPct >= 65 ? "warn" : ""
                }`}
                style={{ width: `${budgetPct}%` }}
              />
            </div>
          </div>
        )}

        {opened.mode === "live" && (
          <button
            type="button"
            className="btn-ghost"
            title="Compact context"
            onClick={onCompact}
          >
            <Minimize2 size={13} />
            Compact
          </button>
        )}

        <button
          type="button"
          className={`btn-ghost ${findOpen ? "active" : ""}`}
          style={{ width: 26, height: 26, padding: 0 }}
          title="Find in conversation (⌘F / Ctrl+F)"
          onClick={onToggleFind}
        >
          <Search size={13} />
        </button>
      </div>
    </header>
  );
};
