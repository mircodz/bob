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
  ChevronDown,
  ChevronRight,
  FileDiff,
  Image as ImageIcon,
  Loader2,
  Sparkles,
} from "lucide-react";
import { api } from "../api/tauri";
import type { AttachmentSummary, Entry, LiveAttemptDto } from "../types/bob";
import {
  COLLAPSIBLE_WORK_TOOLS,
  formatBytes,
  formatRecoveryNotice,
  isEntryVisible,
  isFullContrastNotice,
  summarizeToolGroup,
  summarizeTurnChanges,
  type TurnDiffSummary,
} from "../utils/format";
import { Markdown } from "./Markdown";
import { ToolCard } from "./ToolCard";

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

interface TranscriptViewProps {
  sessionId: string;
  entries: Entry[];
  isRootThread: boolean;
  threadId: string;
  liveAttempt: LiveAttemptDto | null;
  isBusy: boolean;
  isStopping: boolean;
  hasMoreBefore: boolean;
  loadingMore: boolean;
  onLoadMore: () => void;
  onInspect: (title: string, text: string) => void;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
}

type DisplayItem =
  | { kind: "entry"; entry: Entry }
  | { kind: "retry_group"; entry: Entry; count: number }
  | { kind: "tool_group"; entries: Entry[] }
  | { kind: "turn_diff"; key: string; summary: TurnDiffSummary };

function isRetryNotice(entry: Entry): boolean {
  if (entry.kind !== "notice" && entry.kind !== "recovery") return false;
  return /retrying in \d+s/i.test(entry.text) || /model request interrupted/i.test(entry.text);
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
  entry: Entry;
  count?: number;
}> = React.memo(({ entry, count = 1 }) => {
  const [open, setOpen] = useState(false);
  const parsed = useMemo(() => formatRecoveryNotice(entry.text), [entry.text]);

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

  const hasDetail = Boolean(parsed.detail && parsed.detail !== entry.text);

  return (
    <div className={`tool-row ${parsed.tone === "failed" ? "error" : ""}`}>
      <button
        type="button"
        className="tool-head"
        onClick={() => hasDetail && setOpen((v) => !v)}
        style={hasDetail ? undefined : { cursor: "default" }}
        title={hasDetail ? "Click to inspect error details" : undefined}
      >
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
          {hasDetail &&
            (open ? (
              <ChevronDown size={13} color="var(--text-3)" />
            ) : (
              <ChevronRight size={13} color="var(--text-3)" />
            ))}
        </div>
      </button>
      {open && hasDetail && (
        <div className="tool-body">
          <pre className="tool-output-pre">{parsed.detail}</pre>
        </div>
      )}
    </div>
  );
});
RecoveryRow.displayName = "RecoveryRow";

const ToolGroupRow: React.FC<{
  entries: Entry[];
  onInspect: (title: string, text: string) => void;
}> = React.memo(({ entries, onInspect }) => {
  const [open, setOpen] = useState(false);
  const summary = useMemo(() => summarizeToolGroup(entries), [entries]);

  return (
    <div className="tool-row">
      <button
        type="button"
        className="tool-head"
        onClick={() => setOpen((v) => !v)}
        title="Click to expand grouped tool calls"
      >
        <div className="tool-head-left">
          <span className="tool-bullet done" />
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
        entries.map((entry) => (
          <ToolCard
            key={entry.sequence}
            entry={entry}
            nested
            onInspect={onInspect}
          />
        ))}
    </div>
  );
});
ToolGroupRow.displayName = "ToolGroupRow";

const TurnDiffPill: React.FC<{
  summary: TurnDiffSummary;
  onInspect: (title: string, text: string) => void;
}> = React.memo(({ summary, onInspect }) => {
  const [open, setOpen] = useState(false);
  const [openFile, setOpenFile] = useState<string | null>(null);
  const fileCount = summary.files.length;

  return (
    <div className="turn-diff-wrap">
      <button
        type="button"
        className={`turn-diff-pill ${open ? "open" : ""}`}
        onClick={() => setOpen((v) => !v)}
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
}> = React.memo(({ entry, threadId }) => {
  const [thinkingOpen, setThinkingOpen] = useState(false);
  const [fullText, setFullText] = useState<string | null>(null);
  const [loadingFull, setLoadingFull] = useState(false);

  const loadFull = async () => {
    if (loadingFull) return;
    setLoadingFull(true);
    try {
      const text = await api.getEntryText(threadId, entry.sequence);
      setFullText(text);
    } finally {
      setLoadingFull(false);
    }
  };

  const body = fullText ?? entry.text;

  return (
    <div className="msg-assistant">
      {entry.thinking && entry.thinking.trim() && (
        <>
          <button
            type="button"
            className="thinking-toggle"
            onClick={() => setThinkingOpen((v) => !v)}
          >
            Thinking
          </button>
          {thinkingOpen && <div className="thinking-body">{entry.thinking}</div>}
        </>
      )}
      {body.trim() && <Markdown content={body} />}
      {entry.is_preview && fullText === null && (
        <button
          type="button"
          className="btn-secondary"
          style={{ alignSelf: "flex-start", height: 26, fontSize: 12 }}
          onClick={loadFull}
          disabled={loadingFull}
        >
          {loadingFull ? "Loading full message…" : "Show full message"}
        </button>
      )}
    </div>
  );
});
AssistantEntryRow.displayName = "AssistantEntryRow";

const EntryAttachmentThumb: React.FC<{
  attachment: AttachmentSummary;
  sessionId: string;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
}> = React.memo(({ attachment, sessionId, onInspectImage }) => {
  const [url, setUrl] = useState<string | null>(
    () => attachmentDataCache.get(attachment.id) ?? null
  );
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (url || failed) return;
    let alive = true;
    api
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
  }, [attachment.id, failed, sessionId, url]);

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

const HumanEntryRow: React.FC<{
  entry: Entry;
  sessionId: string;
  threadId: string;
  onInspectImage?: (title: string, imageUrl: string, meta?: string) => void;
}> = React.memo(({ entry, sessionId, threadId, onInspectImage }) => {
  const [fullText, setFullText] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const body = fullText ?? entry.text;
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
        {body.trim().length > 0 && <div className="msg-human-body">{body}</div>}
        {entry.is_preview && fullText === null && (
          <button
            type="button"
            className="btn-ghost"
            style={{ marginTop: 6, height: 24, fontSize: 12 }}
            disabled={loading}
            onClick={async () => {
              setLoading(true);
              try {
                setFullText(await api.getEntryText(threadId, entry.sequence));
              } finally {
                setLoading(false);
              }
            }}
          >
            {loading ? "Loading…" : "Load full prompt"}
          </button>
        )}
      </div>
    </div>
  );
});
HumanEntryRow.displayName = "HumanEntryRow";

export const TranscriptView: React.FC<TranscriptViewProps> = ({
  sessionId,
  entries,
  isRootThread,
  threadId,
  liveAttempt,
  isBusy,
  isStopping,
  hasMoreBefore,
  loadingMore,
  onLoadMore,
  onInspect,
  onInspectImage,
}) => {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [stickToBottom, setStickToBottom] = useState(true);
  const [liveThinkingOpen, setLiveThinkingOpen] = useState(false);

  // Track scroll anchor for seamless upward infinite scroll without jump
  const prependAnchorRef = useRef<{
    firstSeq: number;
    scrollHeight: number;
    scrollTop: number;
  } | null>(null);
  const prevFirstSeqRef = useRef<number | undefined>(entries[0]?.sequence);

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
        if (e.submission.state === "recalled" || e.submission.state === "cancelled") {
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

    const flushTurnDiff = (suffix: string) => {
      const diff = summarizeTurnChanges(turnEntries);
      if (diff) {
        out.push({ kind: "turn_diff", key: `diff-${suffix}`, summary: diff });
      }
      turnEntries = [];
    };

    for (const entry of visible) {
      if (entry.kind === "submission") {
        flushReads();
        flushTurnDiff(`before-${entry.sequence}`);
        out.push({ kind: "entry", entry });
        continue;
      }

      turnEntries.push(entry);

      if (isCollapsibleTool(entry)) {
        pendingReads.push(entry);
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
    if (!liveAttempt) {
      flushTurnDiff(`tail-${visible[visible.length - 1]?.sequence ?? 0}`);
    }
    return out;
  }, [entries, isRootThread, liveAttempt]);

  const triggerLoadMore = useCallback(() => {
    if (!hasMoreBefore || loadingMore) return;
    const el = scrollRef.current;
    const firstSeq = entries[0]?.sequence;
    if (el && firstSeq !== undefined) {
      prependAnchorRef.current = {
        firstSeq,
        scrollHeight: el.scrollHeight,
        scrollTop: el.scrollTop,
      };
    }
    onLoadMore();
  }, [entries, hasMoreBefore, loadingMore, onLoadMore]);

  // Restore scroll offset immediately before paint when older entries prepend
  useLayoutEffect(() => {
    const curFirst = entries[0]?.sequence;
    const anchor = prependAnchorRef.current;
    const el = scrollRef.current;
    if (
      anchor &&
      el &&
      curFirst !== undefined &&
      curFirst < anchor.firstSeq
    ) {
      const delta = el.scrollHeight - anchor.scrollHeight;
      el.scrollTop = anchor.scrollTop + delta;
      prependAnchorRef.current = null;
    }
    prevFirstSeqRef.current = curFirst;
  }, [entries]);

  const handleScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    setStickToBottom(distanceFromBottom < 80);

    if (el.scrollTop < 180 && hasMoreBefore && !loadingMore) {
      triggerLoadMore();
    }
  }, [hasMoreBefore, loadingMore, triggerLoadMore]);

  const scrollToBottom = useCallback((smooth = true) => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTo({
      top: el.scrollHeight,
      behavior: smooth ? "smooth" : "auto",
    });
    setStickToBottom(true);
  }, []);

  useEffect(() => {
    if (stickToBottom && !prependAnchorRef.current) {
      const el = scrollRef.current;
      if (el) el.scrollTop = el.scrollHeight;
    }
  }, [items.length, liveAttempt?.text, isBusy, stickToBottom]);

  useEffect(() => {
    prependAnchorRef.current = null;
    setStickToBottom(true);
    setLiveThinkingOpen(false);
    const id = requestAnimationFrame(() => {
      const el = scrollRef.current;
      if (el) el.scrollTop = el.scrollHeight;
    });
    return () => cancelAnimationFrame(id);
  }, [threadId]);

  return (
    <div className="viewport-wrap">
      <div className="transcript-scroll" ref={scrollRef} onScroll={handleScroll}>
        <div className="transcript-inner">
          {loadingMore && (
            <div className="infinite-loader">
              <Loader2 size={13} className="spin" />
              <span>Loading earlier messages…</span>
            </div>
          )}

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

          {items.map((item) => {
            if (item.kind === "turn_diff") {
              return (
                <TurnDiffPill
                  key={item.key}
                  summary={item.summary}
                  onInspect={onInspect}
                />
              );
            }

            if (item.kind === "tool_group") {
              return (
                <ToolGroupRow
                  key={`grp-${item.entries[0].sequence}`}
                  entries={item.entries}
                  onInspect={onInspect}
                />
              );
            }

            if (item.kind === "retry_group") {
              return (
                <RecoveryRow
                  key={`retry-${item.entry.sequence}`}
                  entry={item.entry}
                  count={item.count}
                />
              );
            }

            const entry = item.entry;
            if (entry.kind === "submission" || entry.kind === "coordination") {
              return (
                <HumanEntryRow
                  key={entry.sequence}
                  entry={entry}
                  sessionId={sessionId}
                  threadId={threadId}
                  onInspectImage={onInspectImage}
                />
              );
            }

            if (entry.kind === "assistant") {
              return (
                <AssistantEntryRow
                  key={entry.sequence}
                  entry={entry}
                  threadId={threadId}
                />
              );
            }

            if (
              entry.tool &&
              (entry.kind === "tool_call" ||
                entry.kind === "tool_result" ||
                entry.kind === "tool_error")
            ) {
              return (
                <ToolCard
                  key={entry.sequence}
                  entry={entry}
                  onInspect={onInspect}
                />
              );
            }

            if (entry.kind === "recovery") {
              return <RecoveryRow key={entry.sequence} entry={entry} />;
            }

            if (entry.kind === "agent_started" || isFullContrastNotice(entry)) {
              return (
                <div key={entry.sequence} className="notice-row contrast">
                  <span
                    className={`tool-bullet ${
                      entry.kind === "agent_started" ? "running" : "done"
                    }`}
                    style={entry.kind === "agent_started" ? { animation: "none" } : undefined}
                  />
                  <span>{entry.text}</span>
                </div>
              );
            }

            return (
              <div key={entry.sequence} className="notice-row muted">
                <span>{entry.text}</span>
              </div>
            );
          })}

          {liveAttempt &&
            (liveAttempt.reasoning.length > 0 ||
              Boolean(liveAttempt.text) ||
              Boolean(liveAttempt.error)) && (
              <div className="live-stream-body">
                {liveAttempt.reasoning.length > 0 && (
                  <>
                    <button
                      type="button"
                      className="thinking-toggle"
                      onClick={() => setLiveThinkingOpen((v) => !v)}
                    >
                      Thinking
                    </button>
                    {liveThinkingOpen && (
                      <div className="thinking-body">
                        {liveAttempt.reasoning.map((r) => r.text).join("\n\n")}
                      </div>
                    )}
                  </>
                )}

                {liveAttempt.text && <Markdown content={liveAttempt.text} />}
                {liveAttempt.error && (
                  <div style={{ color: "var(--red-text)", fontSize: 12.5 }}>
                    {liveAttempt.error}
                  </div>
                )}
              </div>
            )}

          {isBusy && (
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

      {!stickToBottom && (
        <div className="scroll-jump-wrap">
          <button
            type="button"
            className="scroll-jump-btn"
            onClick={() => scrollToBottom(true)}
          >
            <ArrowDown size={13} />
            Jump to latest
          </button>
        </div>
      )}
    </div>
  );
};
