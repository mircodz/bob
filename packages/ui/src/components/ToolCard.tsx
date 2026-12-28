import React, { useEffect, useMemo, useState } from "react";
import { ArrowUpRight, ChevronDown, ChevronRight, Maximize2 } from "lucide-react";
import { useBobTransport } from "../transport";
import type { Entry, OperationState, ThreadSummary } from "../types/bob";
import {
  agentMessage,
  cleanErrorText,
  extractFileEditDelta,
  formatToolBody,
  formatToolInputFallback,
  formatToolText,
  formatToolTitle,
  isMarkdownTool,
  isRedundantToolSummary,
} from "../utils/format";
import { highlightCode, highlightCodeLines, languageForPath } from "../utils/highlight";
import { Markdown } from "./Markdown";

interface ToolCardProps {
  entry: Entry;
  nested?: boolean;
  initialExpanded?: boolean;
  forceExpanded?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  onInspect?: (title: string, text: string, markdown?: boolean) => void;
  navigateThread?: ThreadSummary | null;
  onNavigateThread?: (threadId: string) => void;
}

const FILE_DIFF_TOOLS = new Set(["edit_file", "multi_edit", "write_file", "create_file"]);
const NUMBERED_LINE_RE = /^(\s*\d+)\t(.*)$/;

interface ParsedReadOutput {
  codeLines: Array<{ num: string; text: string }>;
  trailers: string[];
}

function parseReadOutput(body: string): ParsedReadOutput | null {
  const rawLines = body.split("\n");
  const codeLines: Array<{ num: string; text: string }> = [];
  const trailers: string[] = [];
  let inTrailers = false;

  for (const line of rawLines) {
    if (!inTrailers) {
      const m = NUMBERED_LINE_RE.exec(line);
      if (m) {
        codeLines.push({ num: m[1].trim(), text: m[2] });
        continue;
      }
      if (codeLines.length === 0) {
        return null;
      }
      inTrailers = true;
    }
    if (line.trim().length > 0 || trailers.length > 0) {
      trailers.push(line);
    }
  }

  return codeLines.length > 0 ? { codeLines, trailers } : null;
}

function renderReadCode(
  body: string,
  filePath?: string | null
): React.ReactNode | null {
  const lang = languageForPath(filePath);
  const parsed = parseReadOutput(body);
  if (parsed) {
    const highlighted = highlightCodeLines(
      parsed.codeLines.map((l) => l.text),
      lang
    );
    return (
      <div className="read-code-box hljs">
        {parsed.codeLines.map((line, i) => (
          <div key={i} className="read-code-row">
            <span className="read-line-num">{line.num}</span>
            {highlighted && highlighted[i] !== undefined ? (
              <span
                className="read-line-text"
                dangerouslySetInnerHTML={{ __html: highlighted[i] || " " }}
              />
            ) : (
              <span className="read-line-text">{line.text || " "}</span>
            )}
          </div>
        ))}
        {parsed.trailers.length > 0 && (
          <div className="read-code-trailer">{parsed.trailers.join("\n").trimEnd()}</div>
        )}
      </div>
    );
  }
  const highlighted = highlightCode(body, lang);
  if (highlighted) {
    return (
      <pre className="tool-output-pre">
        <code
          className="hljs"
          dangerouslySetInnerHTML={{ __html: highlighted }}
        />
      </pre>
    );
  }
  return null;
}

function bulletClass(state: OperationState, isErrorKind: boolean): string {
  if (isErrorKind || state === "failed" || state === "unknown") return "failed";
  if (state === "done" || state === "resolved") return "done";
  if (state === "approval") return "approval";
  if (
    state === "started" ||
    state === "waiting" ||
    state === "preparing" ||
    state === "ready" ||
    state === "pending"
  ) {
    return "running";
  }
  return "neutral";
}

function renderUnifiedDiff(source: string): React.ReactNode | null {
  const rawLines = source.split("\n");
  const hunkIdx = rawLines.findIndex((l) => l.startsWith("@@ "));
  if (hunkIdx < 0) return null;

  const diffLines = rawLines.slice(hunkIdx);
  const capped = diffLines.slice(0, 140);
  return (
    <div className="diff-box">
      {capped.map((line, i) => {
        const cls = line.startsWith("@@")
          ? "ctx"
          : line.startsWith("+")
            ? "add"
            : line.startsWith("-")
              ? "del"
              : "ctx";
        return (
          <div key={i} className={`diff-line ${cls}`}>
            {line || " "}
          </div>
        );
      })}
      {diffLines.length > 140 && (
        <div className="diff-line ctx">… {diffLines.length - 140} more lines</div>
      )}
    </div>
  );
}

function renderInlineDiff(
  input: Record<string, unknown>,
  toolName: string,
  bodySource: string
): React.ReactNode | null {
  if (!FILE_DIFF_TOOLS.has(toolName)) return null;

  // Prefer the real unified diff returned by bob (works for multi_edit, edit_file, write_file, create_file)
  const unified = renderUnifiedDiff(bodySource);
  if (unified) return unified;

  if (toolName === "edit_file") {
    const oldStr = typeof input.old_string === "string" ? input.old_string : null;
    const newStr = typeof input.new_string === "string" ? input.new_string : null;
    if (oldStr !== null && newStr !== null) {
      const delLines = oldStr.split("\n").slice(0, 60);
      const addLines = newStr.split("\n").slice(0, 60);
      return (
        <div className="diff-box">
          {delLines.map((line, i) => (
            <div key={`d-${i}`} className="diff-line del">
              - {line}
            </div>
          ))}
          {addLines.map((line, i) => (
            <div key={`a-${i}`} className="diff-line add">
              + {line}
            </div>
          ))}
        </div>
      );
    }
  }
  if (toolName === "create_file" || toolName === "write_file") {
    const content = typeof input.content === "string" ? input.content : null;
    if (content) {
      const lines = content.split("\n");
      const preview = lines.slice(0, 80);
      return (
        <div className="diff-box">
          {preview.map((line, i) => (
            <div key={`c-${i}`} className="diff-line add">
              + {line}
            </div>
          ))}
          {lines.length > 80 && (
            <div className="diff-line ctx">… {lines.length - 80} more lines</div>
          )}
        </div>
      );
    }
  }
  return null;
}

export const ToolCard: React.FC<ToolCardProps> = React.memo(
  ({
    entry,
    nested = false,
    initialExpanded = false,
    forceExpanded = false,
    onExpandedChange,
    onInspect,
    navigateThread = null,
    onNavigateThread,
  }) => {
    const transport = useBobTransport();
    const tool = entry.tool;
    const [expanded, setExpanded] = useState(initialExpanded || forceExpanded);
    const [fullOutput, setFullOutput] = useState<string | null>(null);
    const [loadedResultId, setLoadedResultId] = useState<string | null>(null);

    useEffect(() => {
      if (forceExpanded && !expanded) {
        setExpanded(true);
        onExpandedChange?.(true);
      }
    }, [expanded, forceExpanded, onExpandedChange]);

    // Fetch full output (including Markdown display_result for task/explore)
    // whenever expanded via click, initialExpanded, or forceExpanded.
    const toolId = tool?.id ?? null;
    const isError =
      entry.kind === "tool_error" ||
      tool?.state === "failed" ||
      tool?.state === "unknown";
    const message = tool?.name === "send_message" ? agentMessage(tool) : null;
    const toolResultId = message && !isError ? null : tool?.result ?? null;
    const loading = expanded && !!toolId && !!toolResultId && loadedResultId !== toolResultId;
    const resultText = entry.kind === "tool_call" ? "" : entry.text;
    const fallbackPreview = tool?.presentation?.body_preview || resultText;
    useEffect(() => {
      if (!expanded || !toolId || !toolResultId || loadedResultId === toolResultId) return;
      let cancelled = false;
      transport
        .getToolOutput(toolId)
        .then((text) => {
          if (!cancelled) {
            setFullOutput(text);
            setLoadedResultId(toolResultId);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setFullOutput(fallbackPreview);
            setLoadedResultId(toolResultId);
          }
        });
      return () => {
        cancelled = true;
      };
    }, [expanded, fallbackPreview, loadedResultId, toolId, toolResultId, transport]);

    const toolName = tool?.name ?? "";
    const toolInputPreview = tool?.input_preview;
    const pres = tool?.presentation;
    const rawBody = (loadedResultId === toolResultId ? fullOutput : null) ?? fallbackPreview;

    const display = useMemo(
      () => (tool ? formatToolTitle(tool, navigateThread?.name) : null),
      [tool, navigateThread?.name]
    );
    const fileDelta = useMemo(() => extractFileEditDelta(entry), [entry]);

    const diffPreview = useMemo(
      () =>
        tool && expanded && !isError
          ? renderInlineDiff(toolInputPreview || {}, toolName, rawBody)
          : null,
      [expanded, isError, rawBody, tool, toolInputPreview, toolName]
    );

    const formattedBody = useMemo(() => {
      if (!tool || !expanded || diffPreview || (message && !isError)) return "";
      return formatToolBody(toolName, rawBody, isError);
    }, [diffPreview, expanded, isError, message, rawBody, tool, toolName]);

    const isBashTool = toolName === "bash" || toolName === "shell";
    const bashCommand = useMemo(() => {
      if (!isBashTool) return null;
      const cmd = toolInputPreview?.command;
      return typeof cmd === "string" && cmd.trim().length > 0 ? cmd : null;
    }, [isBashTool, toolInputPreview]);

    const bashTargetHtml = useMemo(() => {
      if (!isBashTool || !display?.target) return null;
      return highlightCode(display.target, "bash");
    }, [display?.target, isBashTool]);

    const bashCommandHtml = useMemo(() => {
      if (!expanded || !bashCommand) return null;
      return highlightCode(bashCommand, "bash");
    }, [bashCommand, expanded]);

    const readPreview = useMemo(() => {
      if (!expanded || isError || toolName !== "read_file" || !formattedBody) {
        return null;
      }
      const path =
        typeof toolInputPreview?.path === "string" ? toolInputPreview.path : null;
      return renderReadCode(formattedBody, path);
    }, [expanded, formattedBody, isError, toolInputPreview, toolName]);

    if (!tool || !display) return null;

    const bClass = bulletClass(tool.state, isError);
    const rawSummary = message && !isError ? null : pres?.summary ?? (isError ? resultText : null);
    const showSummary =
      rawSummary && (isError || !isRedundantToolSummary(tool.name, rawSummary));
    const summaryText = showSummary
      ? isError
        ? cleanErrorText(rawSummary)
        : formatToolText(rawSummary)
      : null;

    const exitBadge =
      typeof pres?.exit_code === "number" && pres.exit_code !== 0
        ? `exit ${pres.exit_code}`
        : null;

    const hasExpandable = Boolean(
      message ||
        FILE_DIFF_TOOLS.has(tool.name) ||
        fallbackPreview.trim() ||
        tool.result ||
        Object.keys(tool.input_preview || {}).length > 0
    );

    const renderAsMarkdown = isMarkdownTool(tool.name);

    const canNavigateToAgent = Boolean(
      (tool.name === "spawn_agent" || tool.name === "launch_agent") &&
        navigateThread &&
        onNavigateThread
    );

    const agentBulletClass = navigateThread
      ? navigateThread.needs_approval ||
        navigateThread.state === "held" ||
        navigateThread.state === "interrupted"
        ? "approval"
        : navigateThread.state === "active" || navigateThread.state === "stopping"
          ? "running"
          : navigateThread.state === "failed"
            ? "failed"
            : navigateThread.state === "completed" || navigateThread.state === "cancelled"
              ? "done"
              : "neutral"
      : bClass;

    const toggleExpand = () => {
      if (canNavigateToAgent && navigateThread && onNavigateThread) {
        onNavigateThread(navigateThread.id);
        return;
      }
      if (!hasExpandable) return;
      const next = !expanded;
      setExpanded(next);
      onExpandedChange?.(next);
    };

    const handleInspect = async (e: React.SyntheticEvent) => {
      e.stopPropagation();
      if (!onInspect) return;
      const label = display.target ? `${display.verb} ${display.target}` : display.verb;
      if (message && !isError) {
        onInspect(label, message, false);
        return;
      }
      if (fullOutput !== null && loadedResultId === toolResultId) {
        onInspect(label, formatToolBody(tool.name, fullOutput, isError), renderAsMarkdown);
        return;
      }
      if (tool.result) {
        try {
          const text = await transport.getToolOutput(tool.id);
          setFullOutput(text);
          setLoadedResultId(tool.result);
          onInspect(label, formatToolBody(tool.name, text, isError), renderAsMarkdown);
          return;
        } catch {
          // fall through
        }
      }
      onInspect(
        label,
        formatToolBody(tool.name, fallbackPreview, isError) ||
          formatToolInputFallback(tool.name, tool.input_preview, tool.state),
        renderAsMarkdown
      );
    };

    return (
      <div className={`tool-row ${nested ? "nested" : ""} ${isError ? "error" : ""}`}>
        <button
          type="button"
          className={`tool-head ${canNavigateToAgent ? "agent-nav-head" : ""}`}
          onClick={toggleExpand}
          title={
            canNavigateToAgent && navigateThread
              ? `Open agent "${navigateThread.name}"`
              : "Click to expand or collapse"
          }
        >
          <div className="tool-head-left">
            <span className={`tool-bullet ${canNavigateToAgent ? agentBulletClass : bClass}`} />
            <span className="tool-verb">{display.verb}</span>
            {display.target &&
              (bashTargetHtml ? (
                <span
                  className="tool-target tool-target-bash hljs"
                  dangerouslySetInnerHTML={{ __html: bashTargetHtml }}
                />
              ) : (
                <span className="tool-target">{display.target}</span>
              ))}
            {isError && summaryText && !expanded && (
              <span className="tool-error-inline">· {summaryText}</span>
            )}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {canNavigateToAgent && (
              <span className="agent-jump-pill">
                Open
                <ArrowUpRight size={12} />
              </span>
            )}
            {fileDelta && (fileDelta.added > 0 || fileDelta.removed > 0) && (
              <span className="tool-diff-counts mono">
                {fileDelta.added > 0 && (
                  <span className="diff-stat-add">+{fileDelta.added}</span>
                )}
                {fileDelta.removed > 0 && (
                  <span className="diff-stat-del">-{fileDelta.removed}</span>
                )}
              </span>
            )}
            {exitBadge && (
              <span className="badge badge-readonly" style={{ height: 18 }}>
                {exitBadge}
              </span>
            )}
            {!canNavigateToAgent && expanded && onInspect && (
              <span
                role="button"
                tabIndex={0}
                onClick={handleInspect}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                    void handleInspect(e);
                  }
                }}
                onKeyUp={(e) => {
                  if (e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                  }
                }}
                className="btn-ghost"
                style={{ height: 22, padding: "0 5px" }}
                title="Open full output"
              >
                <Maximize2 size={12} />
              </span>
            )}
            {!canNavigateToAgent &&
              hasExpandable &&
              (expanded ? (
                <ChevronDown size={13} color="var(--text-3)" />
              ) : (
                <ChevronRight size={13} color="var(--text-3)" />
              ))}
          </div>
        </button>

        {!isError && summaryText && (
          <div className="tool-summary-line">{summaryText}</div>
        )}

        {message && (
          <div className={`tool-message${expanded ? "" : " collapsed"}`}>{message}</div>
        )}

        {expanded && (!message || isError) &&
          (isBashTool && bashCommand ? (
            <div className="tool-body tool-body-bash">
              <div className="bash-cmd-part">
                <pre className="tool-output-pre">
                  {bashCommandHtml ? (
                    <code
                      className="hljs"
                      dangerouslySetInnerHTML={{ __html: bashCommandHtml }}
                    />
                  ) : (
                    bashCommand
                  )}
                  {toolInputPreview?.preview_truncated === true && "\n…"}
                </pre>
              </div>
              <div className="bash-divider" />
              <div className="bash-out-part">
                {loading ? (
                  <div style={{ color: "var(--text-3)" }}>Loading output…</div>
                ) : formattedBody ? (
                  <pre className="tool-output-pre">{formattedBody}</pre>
                ) : (
                  <div style={{ color: "var(--text-3)" }}>
                    {tool.state === "started" || tool.state === "waiting"
                      ? "Running…"
                      : "(no output)"}
                  </div>
                )}
              </div>
            </div>
          ) : (
            <div className="tool-body">
              {loading ? (
                <div style={{ color: "var(--text-3)" }}>Loading output…</div>
              ) : diffPreview ? (
                diffPreview
              ) : readPreview ? (
                readPreview
              ) : formattedBody ? (
                renderAsMarkdown ? (
                  <div className="tool-markdown-body">
                    <Markdown content={formattedBody} />
                  </div>
                ) : (
                  <pre className="tool-output-pre">{formattedBody}</pre>
                )
              ) : (
                <pre className="tool-output-pre">
                  {formatToolInputFallback(tool.name, tool.input_preview, tool.state)}
                </pre>
              )}
            </div>
          ))}
      </div>
    );
  }
);

ToolCard.displayName = "ToolCard";
