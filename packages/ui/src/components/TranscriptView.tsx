import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  ArrowDown,
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  FileDiff,
  FileText,
  Folder,
  Image as ImageIcon,
  Loader2,
  Maximize2,
  MessageSquare,
  Search,
  Sparkles,
  X,
} from "lucide-react";
import { useBobTransport } from "../transport";
import type {
  AttachmentSummary,
  ContentSearchMatch,
  Entry,
  LiveAttemptDto,
  ThreadSummary,
  ThreadTurn,
} from "../types/bob";
import {
  COLLAPSIBLE_WORK_TOOLS,
  agentMessage,
  formatBytes,
  formatRecoveryNotice,
  formatToolBody,
  formatToolText,
  formatToolTitle,
  isEntryVisible,
  isFullContrastNotice,
  isProviderRetry,
  parseChildReportAlert,
  resolveAgentThread,
  summarizeToolGroup,
  summarizeTurnChanges,
  type ChildReportAlert,
  type TurnDiffSummary,
} from "../utils/format";
import { Markdown } from "./Markdown";
import { ToolCard } from "./ToolCard";
import { TurnTimeline } from "./TurnTimeline";
import { useVirtualList } from "./useVirtualList";

// Bounded in-memory data-URL cache for historical image thumbnails
const attachmentDataCache = new Map<string, string>();
const MAX_ATTACHMENT_CACHE = 64;

function cacheAttachmentUrl(id: string, url: string) {
  attachmentDataCache.delete(id);
  attachmentDataCache.set(id, url);
  if (attachmentDataCache.size > MAX_ATTACHMENT_CACHE) {
    const oldest = attachmentDataCache.keys().next().value;
    if (oldest) attachmentDataCache.delete(oldest);
  }
}

// Bounded in-memory cache for auto-fetched full entry text (avoids re-fetching on virtual scroll)
const fullEntryTextCache = new Map<string, string>();
const MAX_FULL_ENTRY_CACHE = 128;

function cacheFullEntryText(key: string, text: string) {
  fullEntryTextCache.delete(key);
  fullEntryTextCache.set(key, text);
  if (fullEntryTextCache.size > MAX_FULL_ENTRY_CACHE) {
    const oldest = fullEntryTextCache.keys().next().value;
    if (oldest) fullEntryTextCache.delete(oldest);
  }
}

function useFullEntryText(entry: Entry, threadId: string): string {
  const transport = useBobTransport();
  const cacheKey = `${threadId}:${entry.sequence}`;
  const [fullText, setFullText] = useState<string | null>(
    () => fullEntryTextCache.get(cacheKey) ?? null
  );

  useEffect(() => {
    const cached = fullEntryTextCache.get(cacheKey) ?? null;
    setFullText(cached);
    if (!entry.is_preview || cached !== null) return;
    let alive = true;
    transport
      .getEntryText(threadId, entry.sequence)
      .then((text) => {
        if (!alive) return;
        cacheFullEntryText(cacheKey, text);
        setFullText(text);
      })
      .catch(() => {
        // Keep preview text if fetch fails
      });
    return () => {
      alive = false;
    };
  }, [cacheKey, entry.is_preview, entry.sequence, threadId, transport]);

  return fullText ?? entry.text;
}

const EMPTY_THREADS: ThreadSummary[] = [];
const EMPTY_STRING_SET = new Set<string>();

type FindFilter = "all" | "text" | "tools" | "errors";

interface TranscriptViewProps {
  sessionId: string;
  entries: Entry[];
  isRootThread: boolean;
  threadId: string;
  threads?: ThreadSummary[];
  onSelectThread?: (threadId: string) => void;
  onOpenDiagnostics?: (threadId: string, operationId: string) => void;
  liveAttempt: LiveAttemptDto | null;
  isBusy: boolean;
  isStopping: boolean;
  hasMoreBefore: boolean;
  loadingMore: boolean;
  onLoadMore: () => void;
  hasMoreAfter?: boolean;
  loadingNewer?: boolean;
  onLoadNewer?: () => void;
  onJumpToLatest?: () => void;
  highlightSequence?: number | null;
  highlightToken?: number;
  highlightAlign?: "center" | "start";
  turns?: ThreadTurn[] | null;
  findOpen?: boolean;
  findFocusToken?: number;
  onCloseFind?: () => void;
  onJumpToSequence?: (sequence: number, align?: "center" | "start") => void;
  onInspect: (title: string, text: string, markdown?: boolean) => void;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
  showTimeline?: boolean;
  overscanPx?: number;
  hidePendingSubmissions?: boolean;
}

type DisplayItem =
  | { kind: "entry"; entry: Entry }
  | { kind: "retry_group"; entry: Entry; count: number }
  | { kind: "tool_group"; entries: Entry[] }
  | { kind: "turn_diff"; key: string; sequence: number; summary: TurnDiffSummary };

function getDisplayItemSequence(item: DisplayItem): number {
  switch (item.kind) {
    case "turn_diff":
      return item.sequence;
    case "tool_group":
      return item.entries[0].sequence;
    case "retry_group":
    case "entry":
      return item.entry.sequence;
  }
}

function findTurnIndexForSequence(turns: ThreadTurn[], sequence: number): number {
  if (turns.length === 0) return 0;
  let lo = 0;
  let hi = turns.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >>> 1;
    if (turns[mid].sequence <= sequence) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return lo;
}

function getDisplayItemKey(item: DisplayItem): string {
  switch (item.kind) {
    case "turn_diff":
      return item.key;
    case "tool_group":
      return `grp-${item.entries[0].sequence}`;
    case "retry_group":
      return `retry-${item.entry.sequence}`;
    case "entry":
      return `e-${item.entry.sequence}`;
  }
}

function estimateDisplayItemHeight(item: DisplayItem): number {
  if (item.kind === "turn_diff") return 52;
  if (item.kind === "tool_group") return 56;
  if (item.kind === "retry_group") return 56;
  const e = item.entry;
  if (e.kind === "submission" || e.kind === "coordination") {
    const alert = e.kind === "coordination" ? parseChildReportAlert(e) : null;
    if (alert) {
      const bodyLines = Math.max(1, Math.min(20, Math.ceil(alert.body.length / 80)));
      return alert.state === "cancelled" ? 56 : 72 + bodyLines * 20;
    }
    const lines = Math.max(1, e.text.split("\n").length + Math.floor(e.text.length / 72));
    const attHeight = e.attachments && e.attachments.length > 0 ? 124 : 0;
    return Math.min(640, 52 + lines * 21 + attHeight);
  }
  if (e.kind === "assistant") {
    const lines = Math.max(1, e.text.split("\n").length + Math.floor(e.text.length / 86));
    const thinkPad = e.thinking && e.thinking.trim() ? 30 : 0;
    return Math.min(1200, 48 + lines * 22 + thinkPad);
  }
  if (e.tool) return 56;
  if (e.kind === "recovery") return 56;
  return 42;
}

function itemContainsSequence(item: DisplayItem, seq: number): boolean {
  if (item.kind === "entry" || item.kind === "retry_group") {
    return item.entry.sequence === seq;
  }
  if (item.kind === "tool_group") {
    return item.entries.some((e) => e.sequence === seq);
  }
  return false;
}

function isErrorItem(item: DisplayItem): boolean {
  if (item.kind === "retry_group") return true;
  if (item.kind !== "entry") return false;
  const e = item.entry;
  if (e.kind === "tool_error" || e.kind === "recovery") return true;
  if (e.kind === "coordination") {
    const alert = parseChildReportAlert(e);
    if (alert && (alert.state === "failed" || alert.state === "unknown")) return true;
  }
  if (e.tool && (e.tool.state === "failed" || e.tool.state === "unknown")) return true;
  if (typeof e.tool?.presentation?.exit_code === "number" && e.tool.presentation.exit_code !== 0) {
    return true;
  }
  return false;
}

function itemSearchableText(item: DisplayItem, threads: ThreadSummary[]): string {
  if (item.kind === "turn_diff") {
    return item.summary.files.map((f) => f.path).join(" ");
  }
  if (item.kind === "tool_group") {
    return item.entries
      .map((e) => {
        const t = e.tool;
        if (!t) return `${e.thinking ?? ""} ${e.text}`;
        const disp = formatToolTitle(t);
        return `${disp.verb} ${disp.target ?? ""} ${t.name} ${t.presentation?.summary ?? ""} ${e.text}`;
      })
      .join("\n");
  }
  const e = item.entry;
  if (e.tool) {
    if (e.tool.name === "send_message") {
      const title = formatToolTitle(e.tool, resolveAgentThread(e, threads)?.name);
      const error = e.kind === "tool_error" ? e.text : "";
      return `${title.verb} ${title.target} ${e.tool.name} ${agentMessage(e.tool)} ${error}`;
    }
    const disp = formatToolTitle(e.tool);
    const previewStr = e.tool.input_preview ? JSON.stringify(e.tool.input_preview) : "";
    return `${disp.verb} ${disp.target ?? ""} ${e.tool.name} ${e.tool.presentation?.summary ?? ""} ${e.tool.presentation?.body_preview ?? ""} ${previewStr} ${e.text}`;
  }
  return `${e.text}\n${e.thinking ?? ""}\n${e.sender?.name ?? ""}`;
}

function itemMatchesFilter(item: DisplayItem, filter: FindFilter): boolean {
  if (filter === "all") return true;
  if (filter === "errors") return isErrorItem(item);
  if (filter === "tools") {
    if (item.kind === "turn_diff") return true;
    if (item.kind === "tool_group") return item.entries.some((e) => Boolean(e.tool));
    return item.kind === "entry" && Boolean(item.entry.tool);
  }
  // "text"
  if (item.kind !== "entry") return false;
  return (
    item.entry.kind === "submission" ||
    item.entry.kind === "assistant" ||
    item.entry.kind === "coordination"
  );
}

function isRetryNotice(entry: Entry): boolean {
  if (entry.kind !== "notice" && entry.kind !== "recovery") return false;
  return isProviderRetry(entry.text);
}

function isThinkingOnly(entry: Entry): boolean {
  return (
    entry.kind === "assistant" &&
    !entry.text.trim() &&
    !entry.is_preview &&
    Boolean(entry.thinking?.trim())
  );
}

function isCollapsibleTool(entry: Entry): boolean {
  if (!entry.tool) return false;
  if (
    entry.kind !== "tool_call" &&
    entry.kind !== "tool_result" &&
    entry.kind !== "tool_error"
  ) {
    return false;
  }
  if (entry.kind === "tool_error") return false;
  const st = entry.tool.state;
  if (st !== "done" && st !== "resolved") return false;
  if (
    typeof entry.tool.presentation?.exit_code === "number" &&
    entry.tool.presentation.exit_code !== 0
  ) {
    return false;
  }
  return COLLAPSIBLE_WORK_TOOLS.has(entry.tool.name);
}

const RecoveryRow: React.FC<{
  entry: Pick<Entry, "thread" | "operation" | "text">;
  count?: number;
  retrying?: boolean;
  onOpenDiagnostics?: TranscriptViewProps["onOpenDiagnostics"];
}> = React.memo(({ entry, count = 1, retrying, onOpenDiagnostics }) => {
  const [open, setOpen] = useState(false);
  const parsed = formatRecoveryNotice(entry.text, retrying);
  const { thread, operation } = entry;
  const inspect = parsed?.provider && operation && onOpenDiagnostics
    ? () => onOpenDiagnostics(thread, operation)
    : null;

  if (!parsed) {
    return (
      <div className="notice-row contrast">
        <span className="tool-bullet approval" />
        <span>
          {entry.text}
          {count > 1 && <span className="recovery-attempt mono">(attempt {count})</span>}
        </span>
      </div>
    );
  }

  return (
    <div className={`tool-row ${parsed.tone === "failed" ? "error" : ""}`}>
      <div className="tool-head">
        <div className="tool-head-left">
          <span className={`tool-bullet ${parsed.tone}`} />
          <span className="tool-verb">{parsed.title}</span>
          {parsed.cause && <span className="recovery-cause">· {parsed.cause}</span>}
          {parsed.next && (
            <span className={`recovery-next ${parsed.tone}`}>· {parsed.next}</span>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          {count > 1 && <span className="recovery-attempt mono">attempt {count}</span>}
          {(inspect || entry.text !== parsed.title) && (
            <button
              type="button"
              className="btn-secondary"
              style={{ height: 24, fontSize: 11.5 }}
              onClick={inspect ?? (() => setOpen((v) => !v))}
              aria-expanded={inspect ? undefined : open}
            >
              {inspect ? "Diagnostics" : open ? "Hide details" : "Details"}
            </button>
          )}
        </div>
      </div>
      {!inspect && open && (
        <div className="tool-body">
          <pre className="tool-output-pre">{formatToolText(entry.text)}</pre>
        </div>
      )}
    </div>
  );
});
RecoveryRow.displayName = "RecoveryRow";

const AgentAlertRow: React.FC<{
  alert: ChildReportAlert;
  initialOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  onInspect: (title: string, text: string, markdown?: boolean) => void;
}> = React.memo(({ alert, initialOpen, onOpenChange, onInspect }) => {
  const defaultOpen = initialOpen ?? false;
  const [open, setOpen] = useState(defaultOpen);
  const verb =
    alert.state === "failed"
      ? "Agent failed"
      : alert.state === "unknown"
        ? "Agent interrupted"
        : "Agent stopped";
  const bullet =
    alert.state === "failed"
      ? "failed"
      : alert.state === "unknown"
        ? "approval"
        : "neutral";
  const fullTitle = alert.senderName ? `${verb} · ${alert.senderName}` : verb;

  return (
    <div className={`tool-row ${alert.state === "failed" ? "error" : ""}`}>
      <button
        type="button"
        className="tool-head"
        onClick={() =>
          setOpen((v) => {
            const next = !v;
            onOpenChange?.(next);
            return next;
          })
        }
        title="Click to expand or collapse agent report"
      >
        <div className="tool-head-left">
          <span className={`tool-bullet ${bullet}`} />
          <span className="tool-verb">{verb}</span>
          {alert.senderName && <span className="tool-target">{alert.senderName}</span>}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          {open && alert.body && (
            <span
              role="button"
              tabIndex={0}
              className="btn-ghost"
              style={{ height: 22, padding: "0 5px" }}
              title="Open full report"
              onClick={(e) => {
                e.stopPropagation();
                onInspect(fullTitle, alert.body, true);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  e.stopPropagation();
                  onInspect(fullTitle, alert.body, true);
                }
              }}
              onKeyUp={(e) => {
                if (e.key === " ") {
                  e.preventDefault();
                  e.stopPropagation();
                }
              }}
            >
              <Maximize2 size={12} />
            </span>
          )}
          {open ? (
            <ChevronDown size={13} color="var(--text-3)" />
          ) : (
            <ChevronRight size={13} color="var(--text-3)" />
          )}
        </div>
      </button>
      {open && alert.body && (
        <div className="tool-body">
          <div className="tool-markdown-body">
            <Markdown content={alert.body} />
          </div>
        </div>
      )}
    </div>
  );
});
AgentAlertRow.displayName = "AgentAlertRow";

const ThoughtCloudIcon: React.FC<{ className?: string }> = ({ className }) => (
  <svg
    className={className}
    width={14}
    height={14}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    strokeWidth={1.9}
    strokeLinecap="round"
    strokeLinejoin="round"
    aria-hidden="true"
  >
    <path d="M7.5 15h9a3.5 3.5 0 0 0 1-6.85A5.2 5.2 0 0 0 7.6 7.3 3.85 3.85 0 0 0 7.5 15Z" />
    <circle cx="7.5" cy="18.6" r="1.35" fill="currentColor" stroke="none" />
    <circle cx="4.5" cy="21" r="0.95" fill="currentColor" stroke="none" />
  </svg>
);

const ThinkingCard: React.FC<{
  thinking: string;
  nested?: boolean;
  initialOpen?: boolean;
  forceOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}> = React.memo(
  ({
    thinking,
    nested = false,
    initialOpen = false,
    forceOpen = false,
    onOpenChange,
  }) => {
    const [open, setOpen] = useState(initialOpen || forceOpen);

    useEffect(() => {
      if (forceOpen && !open) {
        setOpen(true);
        onOpenChange?.(true);
      }
    }, [forceOpen, onOpenChange, open]);

    return (
      <div className={`tool-row thinking-card ${nested ? "nested" : ""}`}>
        <button
          type="button"
          className="tool-head"
          onClick={() =>
            setOpen((v) => {
              const next = !v;
              onOpenChange?.(next);
              return next;
            })
          }
          title={open ? "Hide reasoning" : "Show reasoning"}
        >
          <div className="tool-head-left">
            <ThoughtCloudIcon className="thinking-icon" />
            <span className="tool-verb thinking-verb">Thought</span>
          </div>
          {open ? (
            <ChevronDown size={13} color="var(--text-3)" />
          ) : (
            <ChevronRight size={13} color="var(--text-3)" />
          )}
        </button>
        {open && (
          <div className="tool-body">
            <div className="thinking-body">
              <Markdown content={thinking} />
            </div>
          </div>
        )}
      </div>
    );
  }
);
ThinkingCard.displayName = "ThinkingCard";

const ToolGroupRow: React.FC<{
  entries: Entry[];
  initialOpen?: boolean;
  forceOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  onInspect: (title: string, text: string, markdown?: boolean) => void;
}> = React.memo(({ entries, initialOpen = false, forceOpen = false, onOpenChange, onInspect }) => {
  const [open, setOpen] = useState(initialOpen || forceOpen);
  const summary = useMemo(() => summarizeToolGroup(entries), [entries]);

  useEffect(() => {
    if (forceOpen && !open) {
      setOpen(true);
      onOpenChange?.(true);
    }
  }, [forceOpen, onOpenChange, open]);

  return (
    <div className="tool-row">
      <button
        type="button"
        className="tool-head"
        onClick={() =>
          setOpen((v) => {
            const next = !v;
            onOpenChange?.(next);
            return next;
          })
        }
        title={
          summary.thoughtOnly
            ? "Click to expand reasoning steps"
            : "Click to expand grouped work steps"
        }
      >
        <div className="tool-head-left">
          {summary.thoughtOnly ? (
            <ThoughtCloudIcon className="thinking-icon" />
          ) : (
            <span className="tool-bullet done" />
          )}
          <span className="tool-verb" style={{ color: "var(--text-2)", fontWeight: 500 }}>
            {summary.label}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          {(summary.added > 0 || summary.removed > 0) && (
            <span className="tool-diff-counts mono">
              {summary.added > 0 && (
                <span className="diff-stat-add">+{summary.added}</span>
              )}
              {summary.removed > 0 && (
                <span className="diff-stat-del">-{summary.removed}</span>
              )}
            </span>
          )}
          {open ? (
            <ChevronDown size={13} color="var(--text-3)" />
          ) : (
            <ChevronRight size={13} color="var(--text-3)" />
          )}
        </div>
      </button>
      {open &&
        entries.map((entry) =>
          entry.tool ? (
            <ToolCard
              key={entry.sequence}
              entry={entry}
              nested
              onInspect={onInspect}
            />
          ) : entry.thinking?.trim() ? (
            <ThinkingCard
              key={entry.sequence}
              thinking={entry.thinking}
              nested
            />
          ) : null
        )}
    </div>
  );
});
ToolGroupRow.displayName = "ToolGroupRow";

const TurnDiffPill: React.FC<{
  summary: TurnDiffSummary;
  initialOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  onInspect: (title: string, text: string, markdown?: boolean) => void;
}> = React.memo(({ summary, initialOpen = false, onOpenChange, onInspect }) => {
  const [open, setOpen] = useState(initialOpen);
  const [openFile, setOpenFile] = useState<string | null>(null);
  const fileCount = summary.files.length;

  return (
    <div className="turn-diff-wrap">
      <button
        type="button"
        className={`turn-diff-pill ${open ? "open" : ""}`}
        onClick={() =>
          setOpen((v) => {
            const next = !v;
            onOpenChange?.(next);
            return next;
          })
        }
        title="Show files changed in this turn"
      >
        <FileDiff size={12} color="var(--text-3)" />
        <span>
          {fileCount} {fileCount === 1 ? "file" : "files"}
        </span>
        {summary.totalAdded > 0 && (
          <span className="diff-stat-add">+{summary.totalAdded}</span>
        )}
        {summary.totalRemoved > 0 && (
          <span className="diff-stat-del">-{summary.totalRemoved}</span>
        )}
        {open ? (
          <ChevronDown size={12} color="var(--text-3)" />
        ) : (
          <ChevronRight size={12} color="var(--text-3)" />
        )}
      </button>

      {open && (
        <div className="turn-diff-panel">
          {summary.files.map((file) => {
            const expanded = openFile === file.path;
            return (
              <div key={file.path} className="turn-diff-file">
                <button
                  type="button"
                  className="turn-diff-file-head"
                  onClick={() => setOpenFile(expanded ? null : file.path)}
                >
                  <span className="turn-diff-file-path" title={file.path}>
                    {expanded ? (
                      <ChevronDown size={12} color="var(--text-3)" />
                    ) : (
                      <ChevronRight size={12} color="var(--text-3)" />
                    )}
                    <span>{file.path}</span>
                  </span>
                  <span className="turn-diff-file-stats">
                    {file.added > 0 && <span className="diff-stat-add">+{file.added}</span>}
                    {file.removed > 0 && <span className="diff-stat-del">-{file.removed}</span>}
                  </span>
                </button>
                {expanded &&
                  file.entries.map((entry) => (
                    <ToolCard
                      key={entry.sequence}
                      entry={entry}
                      nested
                      onInspect={onInspect}
                    />
                  ))}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
});
TurnDiffPill.displayName = "TurnDiffPill";

const AssistantEntryRow: React.FC<{
  entry: Entry;
  threadId: string;
  initialThinkingOpen?: boolean;
  forceThinkingOpen?: boolean;
  onThinkingOpenChange?: (open: boolean) => void;
}> = React.memo(
  ({
    entry,
    threadId,
    initialThinkingOpen = false,
    forceThinkingOpen = false,
    onThinkingOpenChange,
  }) => {
    const body = useFullEntryText(entry, threadId);
    const hasThinking = Boolean(entry.thinking && entry.thinking.trim());
    const hasBody = Boolean(body.trim());

    if (hasThinking && !hasBody) {
      return (
        <ThinkingCard
          thinking={entry.thinking!}
          initialOpen={initialThinkingOpen}
          forceOpen={forceThinkingOpen}
          onOpenChange={onThinkingOpenChange}
        />
      );
    }

    return (
      <div className="msg-assistant">
        {hasThinking && (
          <ThinkingCard
            thinking={entry.thinking!}
            initialOpen={initialThinkingOpen}
            forceOpen={forceThinkingOpen}
            onOpenChange={onThinkingOpenChange}
          />
        )}
        {hasBody && <Markdown content={body} />}
      </div>
    );
  }
);
AssistantEntryRow.displayName = "AssistantEntryRow";

const EntryAttachmentThumb: React.FC<{
  attachment: AttachmentSummary;
  sessionId: string;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
}> = React.memo(({ attachment, sessionId, onInspectImage }) => {
  const transport = useBobTransport();
  const [url, setUrl] = useState<string | null>(
    () => attachmentDataCache.get(attachment.id) ?? null
  );
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (url || failed) return;
    let alive = true;
    transport
      .getAttachment(attachment.id, sessionId)
      .then((data) => {
        if (!alive) return;
        const dataUrl = `data:${data.media_type};base64,${data.data_base64}`;
        cacheAttachmentUrl(attachment.id, dataUrl);
        setUrl(dataUrl);
      })
      .catch(() => {
        if (alive) setFailed(true);
      });
    return () => {
      alive = false;
    };
  }, [attachment.id, failed, sessionId, transport, url]);

  const title = attachment.filename || "image";
  const meta = `${attachment.media_type.replace(/^image\//, "").toUpperCase()} · ${formatBytes(attachment.bytes)}`;

  if (failed) {
    return (
      <span className="attachment-fallback-pill mono" title={`${title} (${meta})`}>
        <ImageIcon size={11} />
        <span>{title}</span>
      </span>
    );
  }

  if (!url) {
    return (
      <div className="attachment-thumb-placeholder" title={title}>
        <Loader2 size={13} className="spin" color="var(--text-3)" />
      </div>
    );
  }

  return (
    <button
      type="button"
      className="attachment-thumb-btn"
      title={`${title} (${meta}) — click to zoom`}
      onClick={() => onInspectImage?.(title, url, meta)}
    >
      <img src={url} alt={title} className="attachment-thumb-img" />
      <span className="attachment-thumb-label">{title}</span>
    </button>
  );
});
EntryAttachmentThumb.displayName = "EntryAttachmentThumb";

const FILE_MENTION_RE =
  /(^|\s)@((?:[^\s@()[\]{}<>"'`]+\/[^\s@()[\]{}<>"'`]*|[^\s@()[\]{}<>"'`]+\.[a-zA-Z0-9]{1,10}))(?=$|\s|[.,!?;:)\]}](?:\s|$))/g;

function mentionDisplayName(rawPath: string): { label: string; isDir: boolean } {
  const isDir = rawPath.endsWith("/");
  const clean = isDir ? rawPath.slice(0, -1) : rawPath;
  const slash = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
  const base = slash >= 0 ? clean.slice(slash + 1) : clean;
  return { label: isDir ? `${base}/` : base, isDir };
}

function renderHumanBodyWithMentions(body: string): React.ReactNode {
  if (!body.includes("@")) return body;
  // Leave fenced code blocks (such as <terminal-output> blocks) untouched.
  const segments = body.split(/(```[\s\S]*?```)/g);
  let foundAny = false;
  const nodes: React.ReactNode[] = [];
  segments.forEach((segment, segIdx) => {
    if (!segment) return;
    if (segment.startsWith("```") && segment.endsWith("```")) {
      nodes.push(segment);
      return;
    }
    let lastIdx = 0;
    FILE_MENTION_RE.lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = FILE_MENTION_RE.exec(segment)) !== null) {
      const lead = m[1] ?? "";
      const rawPath = m[2];
      // Strip any stray trailing sentence punctuation from the captured path
      const trimmedPath = rawPath.replace(/[.,!?;:)\]}]+$/, "");
      const trailingPunct = rawPath.slice(trimmedPath.length);
      if (!trimmedPath) continue;
      foundAny = true;
      const tokenStart = m.index + lead.length;
      if (tokenStart > lastIdx) {
        nodes.push(segment.slice(lastIdx, tokenStart));
      }
      const { label, isDir } = mentionDisplayName(trimmedPath);
      nodes.push(
        <span
          key={`mention-${segIdx}-${tokenStart}`}
          className="mention-pill"
          title={trimmedPath}
        >
          {isDir ? <Folder size={11} /> : <FileText size={11} />}
          <span className="mention-pill-name">{label}</span>
        </span>
      );
      if (trailingPunct) {
        nodes.push(trailingPunct);
      }
      lastIdx = m.index + m[0].length;
    }
    if (lastIdx < segment.length) {
      nodes.push(segment.slice(lastIdx));
    }
  });
  return foundAny ? nodes : body;
}

const HumanEntryRow: React.FC<{
  entry: Entry;
  sessionId: string;
  threadId: string;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
}> = React.memo(({ entry, sessionId, threadId, onInspectImage }) => {
  const body = useFullEntryText(entry, threadId);
  const renderedBody = useMemo(() => renderHumanBodyWithMentions(body), [body]);
  const isGuidance = Boolean(entry.parent_guidance || entry.sender?.name);
  const senderLabel = entry.parent_guidance
    ? `Parent${entry.sender?.name ? ` · ${entry.sender.name}` : ""}`
    : entry.sender?.name || "";
  const isPending = entry.submission?.state === "pending";
  const attachments = entry.attachments ?? [];

  return (
    <div className={`msg-human-row ${isGuidance ? "guidance" : ""}`}>
      <div className="msg-human">
        {(senderLabel || isPending) && (
          <div className="msg-human-header">
            {senderLabel && <span>{senderLabel}</span>}
            {isPending && (
              <span className="badge badge-accent" style={{ height: 18, fontSize: 10.5 }}>
                Queued
              </span>
            )}
          </div>
        )}
        {attachments.length > 0 && (
          <div className="entry-attachments-row">
            {attachments.map((att) => (
              <EntryAttachmentThumb
                key={att.id}
                attachment={att}
                sessionId={sessionId}
                onInspectImage={onInspectImage}
              />
            ))}
          </div>
        )}
        {body.trim().length > 0 && <div className="msg-human-body">{renderedBody}</div>}
      </div>
    </div>
  );
});
HumanEntryRow.displayName = "HumanEntryRow";

const CoordinationEntryRow: React.FC<{
  entry: Entry;
  threadId: string;
  isRootThread: boolean;
  senderThread: ThreadSummary | null;
  onSelectThread?: (threadId: string) => void;
  initialOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}> = React.memo(
  ({
    entry,
    threadId,
    isRootThread,
    senderThread,
    onSelectThread,
    initialOpen = false,
    onOpenChange,
  }) => {
    const raw = useFullEntryText(entry, threadId);
    const body = useMemo(() => {
      const task = /^Task job \S+ (\w+):\s*([\s\S]*)$/i.exec(raw);
      if (!task) return formatToolText(raw);
      const result = task[2].replace(/\nUse job_output with id=\S+[\s\S]*$/i, "");
      return `Task ${task[1]}\n\n${formatToolBody("task", result, false)}`;
    }, [raw]);
    const [open, setOpen] = useState(initialOpen);
    const isParent = Boolean(
      entry.parent_guidance || (senderThread && senderThread.parent_thread === null)
    );
    const senderName =
      entry.sender?.name?.trim() ||
      senderThread?.name?.trim() ||
      (isParent ? "Parent" : "Agent");
    const label = isParent
      ? entry.sender?.name && entry.sender.name.toLowerCase() !== "root"
        ? `From Parent · ${entry.sender.name}`
        : "From Parent"
      : `From ${senderName}`;
    const canJump = Boolean(senderThread && onSelectThread && senderThread.id !== threadId);

    if (isRootThread) {
      const preview = body.replace(/\s+/g, " ").trim();
      return (
        <div className={`coord-compact ${isParent ? "parent" : ""}`}>
          <div className="coord-compact-head">
            <button
              type="button"
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                minWidth: 0,
                flex: 1,
                border: "none",
                background: "transparent",
                padding: 0,
                textAlign: "left",
                color: "inherit",
                cursor: "pointer",
              }}
              onClick={() =>
                setOpen((v) => {
                  const next = !v;
                  onOpenChange?.(next);
                  return next;
                })
              }
            >
              {open ? (
                <ChevronDown size={13} color="var(--text-3)" style={{ flexShrink: 0 }} />
              ) : (
                <ChevronRight size={13} color="var(--text-3)" style={{ flexShrink: 0 }} />
              )}
              <MessageSquare size={12} style={{ flexShrink: 0, opacity: 0.78 }} />
              <span className="coord-compact-tag">{label}</span>
              {!open && preview && (
                <span className="coord-compact-preview">{preview}</span>
              )}
            </button>
            {canJump && senderThread && onSelectThread && (
              <button
                type="button"
                className="coord-jump-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  onSelectThread(senderThread.id);
                }}
                title={`Open ${senderThread.name}`}
              >
                Open
                <ArrowUpRight size={11} />
              </button>
            )}
          </div>
          {open && body.trim() && (
            <div className="coord-compact-body">
              <Markdown content={body} />
            </div>
          )}
        </div>
      );
    }

    return (
      <div className={`coord-card ${isParent ? "parent" : "peer"}`}>
        <div className="coord-card-head">
          <span className="coord-card-label">
            <MessageSquare size={12} />
            <span>{label}</span>
          </span>
          {canJump && senderThread && onSelectThread && (
            <button
              type="button"
              className="coord-jump-btn"
              onClick={() => onSelectThread(senderThread.id)}
              title={`Open ${senderThread.name}`}
            >
              Open
              <ArrowUpRight size={11} />
            </button>
          )}
        </div>
        {body.trim() && (
          <div className="coord-card-body">
            <Markdown content={body} />
          </div>
        )}
      </div>
    );
  }
);
CoordinationEntryRow.displayName = "CoordinationEntryRow";

interface VirtualRowItemProps {
  item: DisplayItem;
  vKey: string;
  sessionId: string;
  threadId: string;
  isRootThread: boolean;
  threads: ThreadSummary[];
  onSelectThread?: (threadId: string) => void;
  onOpenDiagnostics?: TranscriptViewProps["onOpenDiagnostics"];
  retrying: boolean;
  rowHighlightClass: string;
  isActiveFind: boolean;
  isJumpPulse: boolean;
  hasFindTerms: boolean;
  matchInThinkingOnly: boolean;
  initialOpen: boolean;
  initialThinkingOpen: boolean;
  setExpandedFlag: (key: string, open: boolean) => void;
  onInspect: (title: string, text: string, markdown?: boolean) => void;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
  rowRef: (el: HTMLDivElement | null) => void;
}

const VirtualRowItem = React.memo<VirtualRowItemProps>(
  ({
    item,
    vKey,
    sessionId,
    threadId,
    isRootThread,
    threads,
    onSelectThread,
    onOpenDiagnostics,
    retrying,
    rowHighlightClass,
    isActiveFind,
    isJumpPulse,
    hasFindTerms,
    matchInThinkingOnly,
    initialOpen,
    initialThinkingOpen,
    setExpandedFlag,
    onInspect,
    onInspectImage,
    rowRef,
  }) => {
    const handleOpenChange = useCallback(
      (open: boolean) => setExpandedFlag(vKey, open),
      [setExpandedFlag, vKey]
    );
    const handleThinkOpenChange = useCallback(
      (open: boolean) => setExpandedFlag(`${vKey}:think`, open),
      [setExpandedFlag, vKey]
    );

    let content: React.ReactNode;
    if (item.kind === "turn_diff") {
      content = (
        <TurnDiffPill
          summary={item.summary}
          initialOpen={initialOpen}
          onOpenChange={handleOpenChange}
          onInspect={onInspect}
        />
      );
    } else if (item.kind === "tool_group") {
      content = (
        <ToolGroupRow
          entries={item.entries}
          initialOpen={initialOpen}
          forceOpen={isActiveFind || isJumpPulse}
          onOpenChange={handleOpenChange}
          onInspect={onInspect}
        />
      );
    } else if (item.kind === "retry_group") {
      content = (
        <RecoveryRow
          entry={item.entry}
          count={item.count}
          retrying={retrying}
          onOpenDiagnostics={onOpenDiagnostics}
        />
      );
    } else {
      const entry = item.entry;
      const childAlert =
        entry.kind === "coordination" ? parseChildReportAlert(entry) : null;
      if (childAlert) {
        content = (
          <AgentAlertRow
            alert={childAlert}
            initialOpen={initialOpen || undefined}
            onOpenChange={handleOpenChange}
            onInspect={onInspect}
          />
        );
      } else if (entry.kind === "coordination") {
        const senderThread = resolveAgentThread(entry, threads);
        content = (
          <CoordinationEntryRow
            entry={entry}
            threadId={threadId}
            isRootThread={isRootThread}
            senderThread={senderThread}
            onSelectThread={onSelectThread}
            initialOpen={initialOpen}
            onOpenChange={handleOpenChange}
          />
        );
      } else if (entry.kind === "submission") {
        content = (
          <HumanEntryRow
            entry={entry}
            sessionId={sessionId}
            threadId={threadId}
            onInspectImage={onInspectImage}
          />
        );
      } else if (entry.kind === "assistant") {
        content = (
          <AssistantEntryRow
            entry={entry}
            threadId={threadId}
            initialThinkingOpen={initialThinkingOpen}
            forceThinkingOpen={matchInThinkingOnly}
            onThinkingOpenChange={handleThinkOpenChange}
          />
        );
      } else if (
        entry.tool &&
        (entry.kind === "tool_call" ||
          entry.kind === "tool_result" ||
          entry.kind === "tool_error")
      ) {
        const navigateThread =
          entry.tool.name === "spawn_agent" || entry.tool.name === "launch_agent" || entry.tool.name === "send_message"
            ? resolveAgentThread(entry, threads)
            : null;
        content = (
          <ToolCard
            entry={entry}
            initialExpanded={initialOpen}
            forceExpanded={isActiveFind && hasFindTerms}
            onExpandedChange={handleOpenChange}
            onInspect={onInspect}
            navigateThread={navigateThread}
            onNavigateThread={onSelectThread}
          />
        );
      } else if (
        entry.kind === "recovery" ||
        (entry.kind === "notice" && formatRecoveryNotice(entry.text)?.provider)
      ) {
        content = (
          <RecoveryRow
            entry={entry}
            retrying={retrying}
            onOpenDiagnostics={onOpenDiagnostics}
          />
        );
      } else if (entry.kind === "agent_started" || isFullContrastNotice(entry)) {
        const startedThread =
          entry.kind === "agent_started" ? resolveAgentThread(entry, threads) : null;
        const startedBulletClass = startedThread
          ? startedThread.needs_approval ||
            startedThread.state === "held" ||
            startedThread.state === "interrupted"
            ? "approval"
            : startedThread.state === "active" || startedThread.state === "stopping"
              ? "running"
              : startedThread.state === "failed"
                ? "failed"
                : startedThread.state === "completed" || startedThread.state === "cancelled"
                  ? "done"
                  : "neutral"
          : entry.kind === "agent_started"
            ? "running"
            : "done";

        if (startedThread && onSelectThread) {
          content = (
            <button
              type="button"
              className="notice-row contrast agent-launch-link"
              onClick={() => onSelectThread(startedThread.id)}
              title={`Open agent "${startedThread.name}"`}
            >
              <span className="agent-launch-left">
                <span className={`tool-bullet ${startedBulletClass}`} />
                <span>{formatToolText(entry.text)}</span>
              </span>
              <span className="agent-jump-pill">
                Open
                <ArrowUpRight size={12} />
              </span>
            </button>
          );
        } else {
          content = (
            <div className="notice-row contrast">
              <span
                className={`tool-bullet ${startedBulletClass}`}
                style={
                  entry.kind === "agent_started" ? { animation: "none" } : undefined
                }
              />
              <span>{formatToolText(entry.text)}</span>
            </div>
          );
        }
      } else {
        content = (
          <div className="notice-row muted">
            <span>{formatToolText(entry.text)}</span>
          </div>
        );
      }
    }

    return (
      <div ref={rowRef} className={`virtual-row ${rowHighlightClass}`}>
        {content}
      </div>
    );
  }
);

export const TranscriptView: React.FC<TranscriptViewProps> = ({
  sessionId,
  entries,
  isRootThread,
  threadId,
  threads = EMPTY_THREADS,
  onSelectThread,
  onOpenDiagnostics,
  liveAttempt,
  isBusy,
  isStopping,
  hasMoreBefore,
  loadingMore,
  onLoadMore,
  hasMoreAfter = false,
  loadingNewer = false,
  onLoadNewer,
  onJumpToLatest,
  highlightSequence = null,
  highlightToken = 0,
  highlightAlign = "center",
  turns = null,
  findOpen = false,
  findFocusToken = 0,
  onCloseFind,
  onJumpToSequence,
  onInspect,
  onInspectImage,
  showTimeline = true,
  overscanPx = 2400,
  hidePendingSubmissions = false,
}) => {
  const transport = useBobTransport();
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const lastScrollTopRef = useRef(0);
  const programmaticScrollRef = useRef<{ target: number; expiresAt: number } | null>(null);
  const scrollFadeTimerRef = useRef<number | null>(null);
  const isScrollingRef = useRef(false);
  const activeTurnRafRef = useRef<number | null>(null);
  const pulseTimerRef = useRef<number | null>(null);
  const activeTurnIndexRef = useRef(0);
  const [stickToBottom, setStickToBottom] = useState(true);
  const [showTopLoader, setShowTopLoader] = useState(false);
  const [isScrolling, setIsScrolling] = useState(false);
  const [activeTurnIndex, setActiveTurnIndex] = useState(0);
  const [liveThinkingOpen, setLiveThinkingOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findFilter, setFindFilter] = useState<FindFilter>("all");
  const [findCursor, setFindCursor] = useState(0);
  const [earlierMatches, setEarlierMatches] = useState<ContentSearchMatch[]>([]);
  const [searchingEarlier, setSearchingEarlier] = useState(false);
  const [pulseKey, setPulseKey] = useState<string | null>(null);

  const noteProgrammaticScroll = useCallback((nextTop: number) => {
    lastScrollTopRef.current = nextTop;
    programmaticScrollRef.current = {
      target: nextTop,
      expiresAt: performance.now() + 120,
    };
  }, []);

  const resetKey = `${sessionId}:${threadId}`;
  // Persist expand/collapse state across virtual row unmounts within the active thread.
  const expandedStateRef = useRef<{ resetKey: string; keys: Set<string> }>({
    resetKey,
    keys: new Set(),
  });
  const setExpandedFlag = useCallback(
    (key: string, open: boolean) => {
      if (expandedStateRef.current.resetKey !== resetKey) {
        expandedStateRef.current = { resetKey, keys: new Set() };
      }
      if (open) {
        expandedStateRef.current.keys.add(key);
      } else {
        expandedStateRef.current.keys.delete(key);
      }
    },
    [resetKey]
  );
  const expandedKeys =
    expandedStateRef.current.resetKey === resetKey
      ? expandedStateRef.current.keys
      : EMPTY_STRING_SET;

  const hasLiveAttempt = Boolean(liveAttempt);

  const items = useMemo<DisplayItem[]>(() => {
    // 1. Deduplicate queued/steered submissions by submission.id (matching TUI history.rs):
    //    when a queued submission is consumed, keep only its latest delivery entry and
    //    drop recalled/cancelled submissions.
    const latestSubmissionSeq = new Map<string, number>();
    for (const e of entries) {
      if (e.submission) {
        const prev = latestSubmissionSeq.get(e.submission.id);
        if (prev === undefined || e.sequence > prev) {
          latestSubmissionSeq.set(e.submission.id, e.sequence);
        }
      }
    }

    const filtered = entries.filter((e) => {
      if (!isEntryVisible(e, isRootThread)) return false;
      if (e.submission) {
        if (latestSubmissionSeq.get(e.submission.id) !== e.sequence) return false;
        if (
          e.submission.state === "recalled" ||
          e.submission.state === "cancelled" ||
          (hidePendingSubmissions && e.submission.state === "pending")
        ) {
          return false;
        }
      }
      return true;
    });

    // 2. Merge paired tool_call + tool_result/tool_error entries by tool.id (matching TUI
    //    render.rs `seen.insert(&tool.id)`) so every tool renders and counts exactly once.
    const mergedToolById = new Map<string, Entry>();
    for (const e of filtered) {
      if (!e.tool) continue;
      const existing = mergedToolById.get(e.tool.id);
      if (!existing) {
        mergedToolById.set(e.tool.id, e);
      } else {
        const prefersIncoming =
          e.kind === "tool_result" ||
          e.kind === "tool_error" ||
          existing.kind === "tool_call";
        if (prefersIncoming) {
          const prevInput = existing.tool?.input_preview ?? {};
          const nextInput = e.tool.input_preview ?? {};
          const mergedInput =
            Object.keys(nextInput).length > 0 ? nextInput : prevInput;
          mergedToolById.set(e.tool.id, {
            ...e,
            sequence: existing.sequence,
            tool: {
              ...existing.tool,
              ...e.tool,
              input_preview: mergedInput,
            },
          });
        }
      }
    }

    const visible: Entry[] = [];
    const seenToolIds = new Set<string>();
    for (const e of filtered) {
      if (e.tool) {
        if (seenToolIds.has(e.tool.id)) continue;
        seenToolIds.add(e.tool.id);
        visible.push(mergedToolById.get(e.tool.id) ?? e);
      } else {
        visible.push(e);
      }
    }

    const out: DisplayItem[] = [];
    let pendingReads: Entry[] = [];
    let turnEntries: Entry[] = [];

    const flushReads = () => {
      if (pendingReads.length === 1) {
        out.push({ kind: "entry", entry: pendingReads[0] });
      } else if (pendingReads.length > 1) {
        out.push({ kind: "tool_group", entries: pendingReads });
      }
      pendingReads = [];
    };

    const flushTurnDiff = (suffix: string, sequence: number) => {
      const diff = summarizeTurnChanges(turnEntries);
      if (diff) {
        out.push({ kind: "turn_diff", key: `diff-${suffix}`, sequence, summary: diff });
      }
      turnEntries = [];
    };

    for (const entry of visible) {
      if (entry.kind === "submission") {
        flushReads();
        const prevSeq = turnEntries[turnEntries.length - 1]?.sequence ?? entry.sequence;
        flushTurnDiff(`before-${entry.sequence}`, prevSeq);
        out.push({ kind: "entry", entry });
        continue;
      }

      turnEntries.push(entry);

      if (isCollapsibleTool(entry) || isThinkingOnly(entry)) {
        pendingReads.push(entry);
        continue;
      }
      if (
        pendingReads.length > 0 &&
        entry.kind === "assistant" &&
        entry.thinking?.trim()
      ) {
        // Fold the final thought into the preceding compacted work group so it
        // stays inspectable inside the expanded group instead of rendering a
        // separate standalone Thought card right above the reply.
        pendingReads.push({ ...entry, text: "", is_preview: false });
        flushReads();
        out.push({ kind: "entry", entry: { ...entry, thinking: null } });
        continue;
      }
      flushReads();

      if (isRetryNotice(entry)) {
        const prev = out[out.length - 1];
        if (prev && prev.kind === "retry_group") {
          prev.entry = entry;
          prev.count += 1;
          continue;
        }
        out.push({ kind: "retry_group", entry, count: 1 });
        continue;
      }

      out.push({ kind: "entry", entry });
    }
    flushReads();
    if (!hasLiveAttempt && !hasMoreAfter) {
      const tailSeq = visible[visible.length - 1]?.sequence ?? 0;
      flushTurnDiff(`tail-${tailSeq}`, tailSeq);
    }
    return out;
  }, [entries, hasLiveAttempt, hasMoreAfter, hidePendingSubmissions, isRootThread]);

  const {
    startIndex,
    endIndex,
    topPad,
    bottomPad,
    totalHeight,
    measureRowRef,
    scrollToIndex,
    getVisibleIndexAtViewportY,
  } = useVirtualList({
    scrollRef,
    items,
    getKey: getDisplayItemKey,
    estimateHeight: estimateDisplayItemHeight,
    gap: 0,
    overscanPx,
    hysteresisPx: Math.min(1000, Math.max(300, Math.floor(overscanPx / 3))),
    stickToBottom: stickToBottom && !hasMoreAfter,
    resetKey,
    topOffsetPx: 20,
    onProgrammaticScroll: noteProgrammaticScroll,
  });

  // In-transcript search matches over loaded items.
  const findTerms = useMemo(
    () =>
      findQuery
        .trim()
        .toLowerCase()
        .split(/\s+/)
        .filter(Boolean),
    [findQuery]
  );

  const loadedMatches = useMemo(() => {
    if (!findOpen) return [] as number[];
    const hasFilter = findFilter !== "all";
    if (findTerms.length === 0 && !hasFilter) return [] as number[];
    const indices: number[] = [];
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (!itemMatchesFilter(item, findFilter)) continue;
      if (findTerms.length > 0) {
        const hay = itemSearchableText(item, threads).toLowerCase();
        if (!findTerms.every((t) => hay.includes(t))) continue;
      }
      indices.push(i);
    }
    return indices;
  }, [findFilter, findOpen, findTerms, items, threads]);

  const loadedMatchSet = useMemo(() => {
    const s = new Set<number>();
    for (const idx of loadedMatches) s.add(idx);
    return s;
  }, [loadedMatches]);

  // Clamp cursor when matches shrink.
  const safeFindCursor =
    loadedMatches.length > 0 ? ((findCursor % loadedMatches.length) + loadedMatches.length) % loadedMatches.length : 0;
  const activeMatchIndex =
    findOpen && loadedMatches.length > 0 ? loadedMatches[safeFindCursor] : -1;

  // Query SQLite for unloaded earlier matches in this thread when typing in Cmd/Ctrl+F.
  const earliestLoadedSeq = entries[0]?.sequence ?? null;
  useEffect(() => {
    const trimmed = findQuery.trim();
    if (!findOpen || trimmed.length < 2 || !hasMoreBefore || earliestLoadedSeq === null) {
      setEarlierMatches([]);
      setSearchingEarlier(false);
      return;
    }
    let alive = true;
    setSearchingEarlier(true);
    const timer = window.setTimeout(() => {
      transport
        .searchContent({
          query: trimmed,
          sessionId,
          threadId,
          beforeSequence: earliestLoadedSeq,
          limit: 40,
        })
        .then((page) => {
          if (!alive) return;
          const filtered = page.matches.filter((m) => {
            if (m.sequence === null) return false;
            if (findFilter === "errors") {
              return m.kind === "tool_error" || m.kind === "recovery";
            }
            if (findFilter === "tools") {
              return m.kind === "tool_call" || m.kind === "tool_result" || m.kind === "tool_error";
            }
            if (findFilter === "text") {
              return m.kind === "submission" || m.kind === "assistant" || m.kind === "coordination";
            }
            return true;
          });
          setEarlierMatches(filtered);
        })
        .catch(() => {
          if (alive) setEarlierMatches([]);
        })
        .finally(() => {
          if (alive) setSearchingEarlier(false);
        });
    }, 180);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [earliestLoadedSeq, findFilter, findOpen, findQuery, hasMoreBefore, sessionId, threadId, transport]);

  // Focus & select find input when Cmd/Ctrl+F is triggered.
  useEffect(() => {
    if (!findOpen) return;
    const id = requestAnimationFrame(() => {
      findInputRef.current?.focus();
      findInputRef.current?.select();
    });
    return () => cancelAnimationFrame(id);
  }, [findOpen, findFocusToken]);

  // Scroll to active find match whenever cursor or query changes.
  useEffect(() => {
    if (!findOpen || activeMatchIndex < 0) return;
    setStickToBottom(false);
    scrollToIndex(activeMatchIndex, "center");
  }, [activeMatchIndex, findOpen, scrollToIndex]);

  const stepFindMatch = useCallback(
    (delta: number) => {
      if (loadedMatches.length === 0) {
        if (earlierMatches.length > 0 && onJumpToSequence) {
          const target = earlierMatches[0].sequence;
          if (target !== null) onJumpToSequence(target);
        }
        return;
      }
      // Stepping backwards past the first loaded match jumps into earlier unloaded history if available.
      if (delta < 0 && safeFindCursor === 0 && earlierMatches.length > 0 && onJumpToSequence) {
        const target = earlierMatches[0].sequence;
        if (target !== null) {
          onJumpToSequence(target);
          return;
        }
      }
      setFindCursor(
        (prev) =>
          ((prev + delta) % loadedMatches.length + loadedMatches.length) %
          loadedMatches.length
      );
    },
    [earlierMatches, loadedMatches.length, onJumpToSequence, safeFindCursor]
  );

  // Jump-to-sequence from cross-session search or earlier in-thread search.
  const handledJumpTokenRef = useRef<number>(0);
  useEffect(() => {
    if (highlightSequence === null || highlightToken === 0) return;
    if (handledJumpTokenRef.current === highlightToken) return;
    const idx = items.findIndex((item) => itemContainsSequence(item, highlightSequence));
    if (idx < 0) return;
    handledJumpTokenRef.current = highlightToken;
    const targetItem = items[idx];
    const key = getDisplayItemKey(targetItem);
    if (targetItem.kind === "tool_group") {
      setExpandedFlag(key, true);
    }
    setStickToBottom(false);
    setPulseKey(key);
    scrollToIndex(idx, highlightAlign);
    if (pulseTimerRef.current !== null) {
      window.clearTimeout(pulseTimerRef.current);
    }
    pulseTimerRef.current = window.setTimeout(() => {
      pulseTimerRef.current = null;
      setPulseKey((cur) => (cur === key ? null : cur));
    }, 2400);
  }, [highlightAlign, highlightSequence, highlightToken, items, scrollToIndex, setExpandedFlag]);

  // Merge full server turn list with any freshly submitted entries not yet in the server snapshot.
  // While turns === null (initial load for an uncached thread), stay empty so the rail doesn't
  // flash a partial tick count and jump when the full thread index resolves moments later.
  const effectiveTurns = useMemo<ThreadTurn[]>(() => {
    if (turns === null) return [];
    const out = turns.slice();
    const lastServerSeq = out.length > 0 ? out[out.length - 1].sequence : -1;
    for (const item of items) {
      if (item.kind !== "entry") continue;
      const e = item.entry;
      const isTurnEntry =
        e.kind === "submission" || (!isRootThread && e.kind === "coordination");
      if (!isTurnEntry || e.sequence <= lastServerSeq) continue;
      const collapsed = e.text.replace(/\s+/g, " ").trim();
      const preview =
        collapsed.length > 140
          ? `${collapsed.slice(0, 140)}…`
          : collapsed || "(image prompt)";
      out.push({
        index: out.length + 1,
        sequence: e.sequence,
        preview,
      });
    }
    return out;
  }, [isRootThread, items, turns]);

  // Monotonically non-decreasing turn index per DisplayItem so merged out-of-order
  // tool_result sequences can never bounce the active tick back and forth.
  const itemTurnIndices = useMemo(() => {
    const n = items.length;
    const out = new Int32Array(n);
    if (n === 0 || effectiveTurns.length === 0) return out;

    const turnIdxBySeq = new Map<number, number>();
    for (let t = 0; t < effectiveTurns.length; t++) {
      turnIdxBySeq.set(effectiveTurns[t].sequence, t);
    }

    let firstBoundaryPos = -1;
    let firstBoundaryTurn = -1;
    for (let i = 0; i < n; i++) {
      const it = items[i];
      if (it.kind === "entry") {
        const ti = turnIdxBySeq.get(it.entry.sequence);
        if (ti !== undefined) {
          firstBoundaryPos = i;
          firstBoundaryTurn = ti;
          break;
        }
      }
    }

    let curTurn: number;
    if (firstBoundaryPos === 0) {
      curTurn = firstBoundaryTurn;
    } else if (firstBoundaryPos > 0) {
      curTurn = Math.max(0, firstBoundaryTurn - 1);
    } else {
      let minSeq = Infinity;
      for (let i = 0; i < n; i++) {
        const seq = getDisplayItemSequence(items[i]);
        if (seq < minSeq) minSeq = seq;
      }
      curTurn = findTurnIndexForSequence(
        effectiveTurns,
        Number.isFinite(minSeq) ? minSeq : 0
      );
    }

    for (let i = 0; i < n; i++) {
      const it = items[i];
      if (it.kind === "entry") {
        const ti = turnIdxBySeq.get(it.entry.sequence);
        if (ti !== undefined && ti >= curTurn) {
          curTurn = ti;
        }
      }
      out[i] = curTurn;
    }
    return out;
  }, [effectiveTurns, items]);

  const effectiveTurnsRef = useRef(effectiveTurns);
  effectiveTurnsRef.current = effectiveTurns;
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const itemTurnIndicesRef = useRef(itemTurnIndices);
  itemTurnIndicesRef.current = itemTurnIndices;

  const syncActiveTurn = useCallback(() => {
    const turnList = effectiveTurnsRef.current;
    const turnIndices = itemTurnIndicesRef.current;
    if (turnList.length === 0) return;

    let nextIdx: number;
    const el = scrollRef.current;
    if (stickToBottom && !hasMoreAfter) {
      nextIdx = turnList.length - 1;
    } else if (!el || turnIndices.length === 0) {
      nextIdx = turnList.length - 1;
    } else if (!hasMoreAfter && el.scrollHeight - el.scrollTop - el.clientHeight <= 24) {
      nextIdx = turnList.length - 1;
    } else {
      const refY = Math.min(el.clientHeight * 0.12, 64);
      const itemIdx = getVisibleIndexAtViewportY(refY);
      if (itemIdx < 0 || itemIdx >= turnIndices.length) return;
      nextIdx = turnIndices[itemIdx];
    }

    if (nextIdx !== activeTurnIndexRef.current) {
      activeTurnIndexRef.current = nextIdx;
      setActiveTurnIndex(nextIdx);
    }
  }, [getVisibleIndexAtViewportY, hasMoreAfter, stickToBottom]);

  useEffect(() => {
    syncActiveTurn();
  }, [effectiveTurns, itemTurnIndices, resetKey, syncActiveTurn, totalHeight]);

  useEffect(() => {
    return () => {
      if (scrollFadeTimerRef.current !== null) {
        window.clearTimeout(scrollFadeTimerRef.current);
        scrollFadeTimerRef.current = null;
      }
      if (activeTurnRafRef.current !== null) {
        cancelAnimationFrame(activeTurnRafRef.current);
        activeTurnRafRef.current = null;
      }
      if (pulseTimerRef.current !== null) {
        window.clearTimeout(pulseTimerRef.current);
        pulseTimerRef.current = null;
      }
    };
  }, []);

  const handleSelectTurn = useCallback(
    (turn: ThreadTurn) => {
      const nextActive = Math.max(0, turn.index - 1);
      activeTurnIndexRef.current = nextActive;
      setActiveTurnIndex(nextActive);

      const idx = itemsRef.current.findIndex((item) =>
        itemContainsSequence(item, turn.sequence)
      );
      if (idx >= 0) {
        const key = getDisplayItemKey(itemsRef.current[idx]);
        setStickToBottom(false);
        setPulseKey(key);
        scrollToIndex(idx, "start");
        if (pulseTimerRef.current !== null) {
          window.clearTimeout(pulseTimerRef.current);
        }
        pulseTimerRef.current = window.setTimeout(() => {
          pulseTimerRef.current = null;
          setPulseKey((cur) => (cur === key ? null : cur));
        }, 1800);
        return;
      }
      onJumpToSequence?.(turn.sequence, "start");
    },
    [onJumpToSequence, scrollToIndex]
  );

  const handleScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const st = el.scrollTop;
    const distanceFromBottom = el.scrollHeight - st - el.clientHeight;
    const prog = programmaticScrollRef.current;
    const isProgrammatic =
      prog !== null &&
      performance.now() <= prog.expiresAt &&
      Math.abs(st - prog.target) <= 2;

    if (isProgrammatic) {
      lastScrollTopRef.current = st;
      programmaticScrollRef.current = null;
      return;
    }

    const scrolledUp = st < lastScrollTopRef.current - 1;
    lastScrollTopRef.current = st;

    if (!isScrollingRef.current) {
      isScrollingRef.current = true;
      setIsScrolling(true);
    }
    if (scrollFadeTimerRef.current !== null) {
      window.clearTimeout(scrollFadeTimerRef.current);
    }
    scrollFadeTimerRef.current = window.setTimeout(() => {
      scrollFadeTimerRef.current = null;
      isScrollingRef.current = false;
      setIsScrolling(false);
    }, 900);

    if (activeTurnRafRef.current === null) {
      activeTurnRafRef.current = requestAnimationFrame(() => {
        activeTurnRafRef.current = null;
        syncActiveTurn();
      });
    }

    if (hasMoreAfter) {
      setStickToBottom(false);
    } else if (scrolledUp && distanceFromBottom > 4) {
      setStickToBottom(false);
    } else if (distanceFromBottom <= 24) {
      setStickToBottom(true);
    } else {
      setStickToBottom(false);
    }

    const prefetchPx = Math.max(2400, el.clientHeight * 3);
    if (st < prefetchPx && hasMoreBefore && !loadingMore) {
      onLoadMore();
    }
    if (loadingMore && st < 160 && !stickToBottom) {
      setShowTopLoader(true);
    }
    if (distanceFromBottom < prefetchPx && hasMoreAfter && !loadingNewer && onLoadNewer) {
      onLoadNewer();
    }
  }, [
    hasMoreAfter,
    hasMoreBefore,
    loadingMore,
    loadingNewer,
    onLoadMore,
    onLoadNewer,
    stickToBottom,
    syncActiveTurn,
  ]);

  // Keep a generous upward/downward runway preloaded so scrolling never hits
  // a dead boundary — including when the initial page is short (collapsed tool
  // groups) or when a prepended page collapses to fewer pixels than prefetchPx.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const prefetchPx = Math.max(2400, el.clientHeight * 3);
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const needsInitialRunway = el.scrollHeight <= el.clientHeight + 600;
    if (
      hasMoreBefore &&
      !loadingMore &&
      (needsInitialRunway || (!stickToBottom && el.scrollTop < prefetchPx))
    ) {
      onLoadMore();
      return;
    }
    if (hasMoreAfter && !loadingNewer && onLoadNewer && distanceFromBottom < prefetchPx) {
      onLoadNewer();
    }
  }, [
    hasMoreAfter,
    hasMoreBefore,
    items.length,
    loadingMore,
    loadingNewer,
    onLoadMore,
    onLoadNewer,
    resetKey,
    stickToBottom,
    totalHeight,
  ]);

  // Only surface the loading pill when the user actually reaches near the top
  // while a fetch is still in flight; silent prefetches stay invisible.
  useEffect(() => {
    if (!loadingMore) {
      setShowTopLoader(false);
      return;
    }
    const timer = window.setTimeout(() => {
      const el = scrollRef.current;
      if (el && !stickToBottom && el.scrollTop < 320) {
        setShowTopLoader(true);
      }
    }, 150);
    return () => window.clearTimeout(timer);
  }, [loadingMore, stickToBottom]);

  const scrollToBottom = useCallback(() => {
    if (hasMoreAfter && onJumpToLatest) {
      onJumpToLatest();
      setStickToBottom(true);
      return;
    }
    const el = scrollRef.current;
    if (!el) return;
    const target = Math.max(0, el.scrollHeight - el.clientHeight);
    noteProgrammaticScroll(target);
    el.scrollTop = el.scrollHeight;
    noteProgrammaticScroll(el.scrollTop);
    setStickToBottom(true);
  }, [hasMoreAfter, noteProgrammaticScroll, onJumpToLatest]);

  const liveReasoningLen = liveAttempt
    ? liveAttempt.reasoning.reduce((acc, r) => acc + r.text.length, 0)
    : 0;

  useLayoutEffect(() => {
    if (stickToBottom && !hasMoreAfter) {
      const el = scrollRef.current;
      if (el) {
        const target = Math.max(0, el.scrollHeight - el.clientHeight);
        noteProgrammaticScroll(target);
        el.scrollTop = el.scrollHeight;
        noteProgrammaticScroll(el.scrollTop);
      }
    }
  }, [
    items.length,
    totalHeight,
    liveAttempt?.text,
    liveReasoningLen,
    isBusy,
    stickToBottom,
    hasMoreAfter,
    noteProgrammaticScroll,
  ]);

  useLayoutEffect(() => {
    if (expandedStateRef.current.resetKey !== resetKey) {
      expandedStateRef.current = { resetKey, keys: new Set() };
    }
    if (pulseTimerRef.current !== null) {
      window.clearTimeout(pulseTimerRef.current);
      pulseTimerRef.current = null;
    }
    setPulseKey(null);
    setFindCursor(0);
    setEarlierMatches([]);
    setLiveThinkingOpen(false);
    setShowTopLoader(false);
    if (
      highlightSequence !== null &&
      highlightToken > 0 &&
      handledJumpTokenRef.current !== highlightToken
    ) {
      setStickToBottom(false);
      return;
    }
    setStickToBottom(!hasMoreAfter);
    const el = scrollRef.current;
    if (el && !hasMoreAfter) {
      const target = Math.max(0, el.scrollHeight - el.clientHeight);
      noteProgrammaticScroll(target);
      el.scrollTop = el.scrollHeight;
      noteProgrammaticScroll(el.scrollTop);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [resetKey]);

  const visibleSlice = items.slice(startIndex, endIndex);

  return (
    <div className="viewport-wrap">
      {findOpen && (
        <div className="find-bar" role="search" aria-label="Find in conversation">
          <div className="find-bar-row">
            <Search size={13} color="var(--text-3)" style={{ flexShrink: 0 }} />
            <input
              ref={findInputRef}
              className="find-bar-input"
              placeholder="Find in thread…"
              value={findQuery}
              onChange={(e) => {
                setFindQuery(e.target.value);
                setFindCursor(0);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  stepFindMatch(e.shiftKey ? -1 : 1);
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  onCloseFind?.();
                }
              }}
            />
            <span className="find-bar-count mono">
              {findTerms.length === 0 && findFilter === "all"
                ? ""
                : loadedMatches.length > 0
                  ? `${safeFindCursor + 1}/${loadedMatches.length}`
                  : "0/0"}
            </span>
            <button
              type="button"
              className="find-bar-icon-btn"
              disabled={loadedMatches.length === 0 && earlierMatches.length === 0}
              onClick={() => stepFindMatch(-1)}
              title="Previous match (Shift+Enter)"
            >
              <ChevronUp size={13} />
            </button>
            <button
              type="button"
              className="find-bar-icon-btn"
              disabled={loadedMatches.length === 0 && earlierMatches.length === 0}
              onClick={() => stepFindMatch(1)}
              title="Next match (Enter)"
            >
              <ChevronDown size={13} />
            </button>
            <button
              type="button"
              className="find-bar-icon-btn"
              onClick={() => onCloseFind?.()}
              title="Close find (Esc)"
            >
              <X size={13} />
            </button>
          </div>

          <div className="find-bar-filters">
            {(
              [
                ["all", "All"],
                ["text", "Messages"],
                ["tools", "Tools"],
                ["errors", "Errors"],
              ] as Array<[FindFilter, string]>
            ).map(([f, label]) => (
              <button
                key={f}
                type="button"
                className={`find-filter-chip ${findFilter === f ? "active" : ""}`}
                onClick={() => {
                  setFindFilter(f);
                  setFindCursor(0);
                }}
              >
                {label}
              </button>
            ))}

            {searchingEarlier && (
              <span className="find-earlier-note">
                <Loader2 size={10} className="spin" />
                searching history…
              </span>
            )}
            {!searchingEarlier && earlierMatches.length > 0 && onJumpToSequence && (
              <button
                type="button"
                className="find-earlier-btn"
                onClick={() => {
                  const target = earlierMatches[0].sequence;
                  if (target !== null) onJumpToSequence(target);
                }}
                title="Jump to latest matching entry in unloaded earlier history"
              >
                +{earlierMatches.length} earlier
              </button>
            )}
          </div>
        </div>
      )}

      {loadingMore && showTopLoader && (
        <div className="scroll-loading-pill" aria-live="polite">
          <Loader2 size={12} className="spin" />
          <span>Loading earlier…</span>
        </div>
      )}

      <div className="transcript-scroll" ref={scrollRef} onScroll={handleScroll}>
        <div className="transcript-inner">
          {items.length === 0 && !liveAttempt && (
            <div className="empty-state" style={{ paddingTop: 90 }}>
              <div className="empty-icon">
                <Sparkles size={20} />
              </div>
              <div style={{ fontSize: 15, fontWeight: 600, color: "var(--text)" }}>
                Ready to build
              </div>
              <div style={{ maxWidth: 420, fontSize: 13 }}>
                Ask bob to inspect code, make targeted edits, run tests, or spin up parallel
                agents.
              </div>
            </div>
          )}

          {topPad > 0 && (
            <div
              className="virtual-spacer"
              style={{ height: topPad }}
              aria-hidden="true"
            />
          )}

          {visibleSlice.map((item, offsetIdx) => {
            const absIdx = startIndex + offsetIdx;
            const vKey = getDisplayItemKey(item);
            const isActiveFind = absIdx === activeMatchIndex;
            const isOtherFind = !isActiveFind && findOpen && loadedMatchSet.has(absIdx);
            const isJumpPulse = pulseKey === vKey;
            const rowHighlightClass = isActiveFind
              ? "vrow-find-active"
              : isJumpPulse
                ? "vrow-jump-pulse"
                : isOtherFind
                  ? "vrow-find-match"
                  : "";
            const matchInThinkingOnly =
              isActiveFind &&
              findTerms.length > 0 &&
              item.kind === "entry" &&
              item.entry.kind === "assistant" &&
              Boolean(item.entry.thinking) &&
              !findTerms.every((t) => item.entry.text.toLowerCase().includes(t));

            return (
              <VirtualRowItem
                key={vKey}
                item={item}
                vKey={vKey}
                sessionId={sessionId}
                threadId={threadId}
                isRootThread={isRootThread}
                threads={threads}
                onSelectThread={onSelectThread}
                onOpenDiagnostics={onOpenDiagnostics}
                retrying={isBusy && !isStopping && !hasMoreAfter && absIdx === items.length - 1}
                rowHighlightClass={rowHighlightClass}
                isActiveFind={isActiveFind}
                isJumpPulse={isJumpPulse}
                hasFindTerms={findTerms.length > 0}
                matchInThinkingOnly={matchInThinkingOnly}
                initialOpen={expandedKeys.has(vKey)}
                initialThinkingOpen={expandedKeys.has(`${vKey}:think`)}
                setExpandedFlag={setExpandedFlag}
                onInspect={onInspect}
                onInspectImage={onInspectImage}
                rowRef={measureRowRef(vKey)}
              />
            );
          })}

          {bottomPad > 0 && (
            <div
              className="virtual-spacer"
              style={{ height: bottomPad }}
              aria-hidden="true"
            />
          )}

          {loadingNewer && (
            <div className="infinite-loader">
              <Loader2 size={13} className="spin" />
              <span>Loading newer messages…</span>
            </div>
          )}

          {!hasMoreAfter &&
            liveAttempt &&
            (liveAttempt.reasoning.length > 0 ||
              Boolean(liveAttempt.text) ||
              Boolean(liveAttempt.error)) && (
              <div className="live-stream-body">
                {liveAttempt.reasoning.length > 0 && (
                  <div className="tool-row thinking-card">
                    <button
                      type="button"
                      className="tool-head"
                      onClick={() => setLiveThinkingOpen((v) => !v)}
                      title={liveThinkingOpen ? "Hide reasoning" : "Show reasoning"}
                    >
                      <div className="tool-head-left">
                        <ThoughtCloudIcon className="thinking-icon thinking-live" />
                        <span className="tool-verb thinking-verb">Thinking…</span>
                      </div>
                      {liveThinkingOpen ? (
                        <ChevronDown size={13} color="var(--text-3)" />
                      ) : (
                        <ChevronRight size={13} color="var(--text-3)" />
                      )}
                    </button>
                    {liveThinkingOpen && (
                      <div className="tool-body">
                        <div className="thinking-body">
                          <Markdown
                            content={liveAttempt.reasoning.map((r) => r.text).join("\n\n")}
                          />
                        </div>
                      </div>
                    )}
                  </div>
                )}

                {liveAttempt.text && <Markdown content={liveAttempt.text} />}
                {liveAttempt.error && (
                  <RecoveryRow
                    key={liveAttempt.operation}
                    entry={{
                      thread: liveAttempt.thread,
                      operation: liveAttempt.operation,
                      text: `Model request failed: ${liveAttempt.error}`,
                    }}
                    onOpenDiagnostics={onOpenDiagnostics}
                  />
                )}
              </div>
            )}

          {!hasMoreAfter && isBusy && (
            <div className="working-indicator" aria-live="polite">
              <Loader2
                size={13}
                color={isStopping ? "var(--amber)" : "var(--text-3)"}
                className="spin"
              />
              <span>
                {isStopping
                  ? "Stopping…"
                  : liveAttempt?.compacting
                    ? "Compacting…"
                    : "Working"}
              </span>
            </div>
          )}
        </div>
      </div>

      {showTimeline && (
        <TurnTimeline
          turns={effectiveTurns}
          activeIndex={activeTurnIndex}
          isScrolling={isScrolling}
          onSelectTurn={handleSelectTurn}
        />
      )}

      {(!stickToBottom || hasMoreAfter) && (
        <div className="scroll-jump-wrap">
          <button
            type="button"
            className="scroll-jump-btn"
            onClick={() => scrollToBottom()}
          >
            <ArrowDown size={13} />
            Jump to latest
          </button>
        </div>
      )}
    </div>
  );
};
