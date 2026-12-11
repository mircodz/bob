import React, { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Maximize2 } from "lucide-react";
import { api } from "../api/tauri";
import type { Entry, OperationState } from "../types/bob";
import {
  cleanErrorText,
  extractFileEditDelta,
  formatToolBody,
  formatToolTitle,
  isRedundantToolSummary,
} from "../utils/format";

interface ToolCardProps {
  entry: Entry;
  nested?: boolean;
  onInspect?: (title: string, text: string) => void;
}

const FILE_DIFF_TOOLS = new Set(["edit_file", "multi_edit", "write_file", "create_file"]);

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
  ({ entry, nested = false, onInspect }) => {
    const tool = entry.tool;
    const [expanded, setExpanded] = useState(false);
    const [fullOutput, setFullOutput] = useState<string | null>(null);
    const [loading, setLoading] = useState(false);

    if (!tool) return null;

    const display = useMemo(() => formatToolTitle(tool), [tool]);
    const fileDelta = useMemo(() => extractFileEditDelta(entry), [entry]);
    const isError =
      entry.kind === "tool_error" ||
      tool.state === "failed" ||
      tool.state === "unknown";
    const bClass = bulletClass(tool.state, isError);
    const pres = tool.presentation;
    const rawSummary = pres?.summary ?? (isError ? entry.text : null);
    const showSummary =
      rawSummary && (isError || !isRedundantToolSummary(tool.name, rawSummary));
    const summaryText = showSummary
      ? isError
        ? cleanErrorText(rawSummary)
        : rawSummary
      : null;

    const exitBadge =
      typeof pres?.exit_code === "number" && pres.exit_code !== 0
        ? `exit ${pres.exit_code}`
        : null;

    const rawBody = fullOutput ?? pres?.body_preview ?? entry.text;

    const diffPreview = useMemo(
      () =>
        expanded && !isError
          ? renderInlineDiff(tool.input_preview || {}, tool.name, rawBody)
          : null,
      [expanded, isError, rawBody, tool.input_preview, tool.name]
    );

    const formattedBody = useMemo(() => {
      if (!expanded || diffPreview) return "";
      return formatToolBody(tool.name, rawBody, isError);
    }, [diffPreview, expanded, isError, rawBody, tool.name]);

    const hasExpandable = Boolean(
      FILE_DIFF_TOOLS.has(tool.name) ||
        pres?.body_preview ||
        tool.result ||
        entry.text.trim() ||
        Object.keys(tool.input_preview || {}).length > 0
    );

    const toggleExpand = async () => {
      if (!hasExpandable) return;
      const next = !expanded;
      setExpanded(next);
      if (next && fullOutput === null && tool.result) {
        setLoading(true);
        try {
          const text = await api.getToolOutput(tool.id);
          setFullOutput(text);
        } catch {
          setFullOutput(pres?.body_preview || entry.text || "");
        } finally {
          setLoading(false);
        }
      }
    };

    const handleInspect = async (e: React.MouseEvent) => {
      e.stopPropagation();
      if (!onInspect) return;
      const label = display.target ? `${display.verb} ${display.target}` : display.verb;
      if (fullOutput !== null) {
        onInspect(label, formatToolBody(tool.name, fullOutput, isError));
        return;
      }
      if (tool.result) {
        try {
          const text = await api.getToolOutput(tool.id);
          setFullOutput(text);
          onInspect(label, formatToolBody(tool.name, text, isError));
          return;
        } catch {
          // fall through
        }
      }
      onInspect(
        label,
        formatToolBody(
          tool.name,
          pres?.body_preview || entry.text || JSON.stringify(tool.input_preview, null, 2),
          isError
        )
      );
    };

    return (
      <div className={`tool-row ${nested ? "nested" : ""} ${isError ? "error" : ""}`}>
        <button
          type="button"
          className="tool-head"
          onClick={toggleExpand}
          title="Click to expand or collapse"
        >
          <div className="tool-head-left">
            <span className={`tool-bullet ${bClass}`} />
            <span className="tool-verb">{display.verb}</span>
            {display.target && <span className="tool-target">{display.target}</span>}
            {isError && summaryText && !expanded && (
              <span className="tool-error-inline">· {summaryText}</span>
            )}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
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
            {expanded && onInspect && (
              <span
                role="button"
                tabIndex={0}
                onClick={handleInspect}
                onKeyDown={(e) => {
                  if (e.key === "Enter") handleInspect(e as unknown as React.MouseEvent);
                }}
                className="btn-ghost"
                style={{ height: 22, padding: "0 5px" }}
                title="Open full output"
              >
                <Maximize2 size={12} />
              </span>
            )}
            {hasExpandable &&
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

        {expanded && (
          <div className="tool-body">
            {loading ? (
              <div style={{ color: "var(--text-3)" }}>Loading output…</div>
            ) : diffPreview ? (
              diffPreview
            ) : formattedBody ? (
              <pre className="tool-output-pre">{formattedBody}</pre>
            ) : (
              <pre className="tool-output-pre">
                {JSON.stringify(tool.input_preview, null, 2)}
              </pre>
            )}
          </div>
        )}
      </div>
    );
  }
);

ToolCard.displayName = "ToolCard";
