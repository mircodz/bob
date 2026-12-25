import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  Layers,
  Loader2,
  Maximize2,
  Minimize2,
  RefreshCw,
  Square,
  XCircle,
} from "lucide-react";
import { highlightCode, Markdown } from "@bob/ui";
import { api } from "../api/tauri";
import type { JobSummary } from "../types/bob";
import { formatRelativeTime, formatToolBody } from "../utils/format";

interface JobsPaneProps {
  visible: boolean;
  sessionId: string;
  hostId?: string;
  jobs: JobSummary[];
  mode: "live" | "read_only" | "connecting";
  initialJobId?: string | null;
  initialJobToken?: number;
  onRefresh: () => void;
  onError: (message: string) => void;
}

function isJobActive(state: JobSummary["state"]): boolean {
  return state === "queued" || state === "running" || state === "stopping";
}

function stateBadge(state: JobSummary["state"]): { label: string; cls: string } {
  switch (state) {
    case "running":
      return { label: "Running", cls: "badge-live" };
    case "queued":
      return { label: "Queued", cls: "badge-neutral" };
    case "stopping":
      return { label: "Stopping…", cls: "badge-readonly" };
    case "completed":
      return { label: "Done", cls: "badge-neutral" };
    case "failed":
      return { label: "Failed", cls: "badge-danger" };
    case "cancelled":
      return { label: "Stopped", cls: "badge-neutral" };
    default:
      return { label: "Unknown", cls: "badge-readonly" };
  }
}

interface ShellStreamSegment {
  stream: "stdout" | "stderr";
  text: string;
}

interface ParsedShellOutput {
  structured: boolean;
  segments: ShellStreamSegment[];
  stdout: string;
  stderr: string;
  exitCode: number | null;
  outcome: string | null;
  signal: string | null;
}

function parseShellJobOutput(raw: string): ParsedShellOutput | null {
  if (!raw) return null;
  const trimmed = raw.trim();

  // 1. Finished shell JSON payload from native_worker.
  if (trimmed.startsWith("{")) {
    try {
      const parsed = JSON.parse(trimmed) as Record<string, unknown>;
      const stdoutObj =
        parsed.stdout && typeof parsed.stdout === "object"
          ? (parsed.stdout as Record<string, unknown>)
          : null;
      const stderrObj =
        parsed.stderr && typeof parsed.stderr === "object"
          ? (parsed.stderr as Record<string, unknown>)
          : null;
      if (stdoutObj || stderrObj) {
        const stdout = typeof stdoutObj?.text === "string" ? stdoutObj.text : "";
        const stderr = typeof stderrObj?.text === "string" ? stderrObj.text : "";
        const segments: ShellStreamSegment[] = [];
        if (stdout) segments.push({ stream: "stdout", text: stdout });
        if (stderr) segments.push({ stream: "stderr", text: stderr });
        return {
          structured: true,
          segments,
          stdout,
          stderr,
          exitCode: typeof parsed.exit_code === "number" ? parsed.exit_code : null,
          outcome: typeof parsed.outcome === "string" ? parsed.outcome : null,
          signal: typeof parsed.signal === "string" ? parsed.signal : null,
        };
      }
    } catch {
      // Fall through to spooled stream parser.
    }
  }

  // 2. Live spooled frames prefixed with "stdout:\n" or "stderr:\n".
  if (raw.startsWith("stdout:\n") || raw.startsWith("stderr:\n")) {
    const marker = /(stdout|stderr):\n/g;
    const matches: { stream: "stdout" | "stderr"; start: number; contentStart: number }[] = [];
    let match: RegExpExecArray | null;
    while ((match = marker.exec(raw)) !== null) {
      matches.push({
        stream: match[1] as "stdout" | "stderr",
        start: match.index,
        contentStart: match.index + match[0].length,
      });
    }
    if (matches.length > 0) {
      const segments: ShellStreamSegment[] = [];
      let stdout = "";
      let stderr = "";
      for (let i = 0; i < matches.length; i++) {
        const cur = matches[i];
        const end = i + 1 < matches.length ? matches[i + 1].start : raw.length;
        const chunk = raw.slice(cur.contentStart, end);
        if (!chunk) continue;
        if (cur.stream === "stdout") stdout += chunk;
        else stderr += chunk;
        const prev = segments[segments.length - 1];
        if (prev && prev.stream === cur.stream) {
          prev.text += chunk;
        } else {
          segments.push({ stream: cur.stream, text: chunk });
        }
      }
      return {
        structured: true,
        segments,
        stdout,
        stderr,
        exitCode: null,
        outcome: null,
        signal: null,
      };
    }
  }

  // Case 3: Finished shell job rendered as `<stdout>\nstderr:\n<stderr>` (no leading `stdout:` prefix).
  const stderrSep = raw.indexOf("\nstderr:\n");
  if (stderrSep !== -1) {
    const stdout = raw.slice(0, stderrSep + 1);
    const stderr = raw.slice(stderrSep + "\nstderr:\n".length);
    const segments: ShellStreamSegment[] = [];
    if (stdout) segments.push({ stream: "stdout", text: stdout });
    if (stderr) segments.push({ stream: "stderr", text: stderr });
    return {
      structured: true,
      segments,
      stdout,
      stderr,
      exitCode: null,
      outcome: null,
      signal: null,
    };
  }

  return null;
}

interface JobCommandDisplay {
  kind: "shell" | "markdown" | "json" | "text";
  command: string;
  timeoutSec: number | null;
}

function extractCommandDisplay(
  job: JobSummary,
  toolInput: Record<string, unknown> | null | undefined
): JobCommandDisplay {
  if (toolInput && typeof toolInput === "object") {
    const cmd = toolInput.command;
    const timeout =
      typeof toolInput.timeout === "number" && Number.isFinite(toolInput.timeout)
        ? toolInput.timeout
        : null;
    if (typeof cmd === "string" && cmd.trim()) {
      return { kind: "shell", command: cmd, timeoutSec: timeout };
    }
    if (Array.isArray(toolInput.tasks) && toolInput.tasks.length > 0) {
      const blocks = toolInput.tasks
        .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
        .map((task, idx) => {
          const desc =
            typeof task.description === "string" && task.description.trim()
              ? task.description.trim()
              : `Task ${idx + 1}`;
          const prompt =
            typeof task.prompt === "string" && task.prompt.trim()
              ? task.prompt.trim()
              : "";
          const meta: string[] = [];
          if (typeof task.subagent_type === "string" && task.subagent_type.trim()) {
            meta.push(task.subagent_type.trim());
          }
          if (typeof task.model === "string" && task.model.trim()) {
            meta.push(`\`${task.model.trim()}\``);
          }
          const heading = meta.length > 0 ? `### ${desc} (${meta.join(" · ")})` : `### ${desc}`;
          return prompt ? `${heading}\n\n${prompt}` : heading;
        });
      if (blocks.length > 0) {
        return { kind: "markdown", command: blocks.join("\n\n---\n\n"), timeoutSec: timeout };
      }
    }
    if (typeof toolInput.query === "string" && toolInput.query.trim()) {
      const desc =
        typeof toolInput.description === "string" && toolInput.description.trim()
          ? `### ${toolInput.description.trim()}\n\n`
          : "";
      return {
        kind: "markdown",
        command: `${desc}${toolInput.query.trim()}`,
        timeoutSec: timeout,
      };
    }
    const keys = Object.keys(toolInput);
    if (keys.length > 0) {
      return {
        kind: "json",
        command: JSON.stringify(toolInput, null, 2),
        timeoutSec: timeout,
      };
    }
  }
  return {
    kind: job.kind === "shell" ? "shell" : "text",
    command: job.title,
    timeoutSec: null,
  };
}

export const JobsPane: React.FC<JobsPaneProps> = ({
  visible,
  sessionId,
  hostId,
  jobs,
  mode,
  initialJobId,
  initialJobToken,
  onRefresh,
  onError,
}) => {
  const [filter, setFilter] = useState<"all" | "running">("all");
  const [fullscreen, setFullscreen] = useState(false);

  const sortedJobs = useMemo(() => {
    const copy = [...jobs];
    copy.sort((a, b) => {
      const aAct = isJobActive(a.state) ? 0 : 1;
      const bAct = isJobActive(b.state) ? 0 : 1;
      if (aAct !== bAct) return aAct - bAct;
      return b.started_at - a.started_at;
    });
    return copy;
  }, [jobs]);

  const runningCount = useMemo(
    () => sortedJobs.filter((j) => isJobActive(j.state)).length,
    [sortedJobs]
  );

  const visibleJobs = useMemo(
    () => (filter === "running" ? sortedJobs.filter((j) => isJobActive(j.state)) : sortedJobs),
    [filter, sortedJobs]
  );

  const [selectedId, setSelectedId] = useState<string | null>(
    initialJobId ?? sortedJobs[0]?.id ?? null
  );
  const [output, setOutput] = useState<string>("");
  const [loadingOutput, setLoadingOutput] = useState(false);
  const [commandMap, setCommandMap] = useState<
    Record<string, Record<string, unknown> | null>
  >({});
  const [copiedCmd, setCopiedCmd] = useState(false);
  const [copiedOut, setCopiedOut] = useState(false);
  const [showRawOutput, setShowRawOutput] = useState(false);
  const [streamView, setStreamView] = useState<"combined" | "stdout" | "stderr">("combined");

  const selectedJob = useMemo(
    () =>
      visibleJobs.find((j) => j.id === selectedId) ??
      sortedJobs.find((j) => j.id === selectedId) ??
      visibleJobs[0] ??
      sortedJobs[0] ??
      null,
    [selectedId, sortedJobs, visibleJobs]
  );

  const selectedJobRef = useRef<JobSummary | null>(selectedJob);
  selectedJobRef.current = selectedJob;
  const outputReqIdRef = useRef(0);
  const outputScrollRef = useRef<HTMLDivElement | null>(null);
  const stickToBottomRef = useRef(true);

  useEffect(() => {
    if (initialJobId) {
      setFilter("all");
      setSelectedId(initialJobId);
    }
  }, [initialJobId, initialJobToken]);

  // Exit fullscreen on Escape without letting global Esc handlers fire.
  useEffect(() => {
    if (!visible || !fullscreen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setFullscreen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [fullscreen, visible]);

  // Fetch original tool input (full command) for the selected job's operation.
  const selectedOperation = selectedJob?.operation ?? null;
  useEffect(() => {
    if (!selectedOperation) return;
    if (Object.prototype.hasOwnProperty.call(commandMap, selectedOperation)) return;
    let cancelled = false;
    api
      .getToolInput(selectedOperation, sessionId, hostId)
      .then((val) => {
        if (cancelled) return;
        const obj =
          val && typeof val === "object" && !Array.isArray(val)
            ? (val as Record<string, unknown>)
            : null;
        setCommandMap((prev) => ({ ...prev, [selectedOperation]: obj }));
      })
      .catch(() => {
        if (cancelled) return;
        setCommandMap((prev) => ({ ...prev, [selectedOperation]: null }));
      });
    return () => {
      cancelled = true;
    };
  }, [commandMap, hostId, selectedOperation, sessionId]);

  const loadOutput = useCallback(
    async (job: JobSummary | null, silent = false) => {
      const reqId = ++outputReqIdRef.current;
      if (!job) {
        setOutput("");
        setLoadingOutput(false);
        return;
      }
      if (!silent) setLoadingOutput(true);
      try {
        const text = await api.getJobOutput(job.id, sessionId);
        if (outputReqIdRef.current === reqId) {
          setOutput(text);
        }
      } catch (e) {
        if (outputReqIdRef.current === reqId) {
          setOutput(`Unable to fetch job output: ${String(e)}`);
        }
      } finally {
        if (!silent && outputReqIdRef.current === reqId) {
          setLoadingOutput(false);
        }
      }
    },
    [sessionId]
  );

  const selectedJobId = selectedJob?.id ?? null;
  const selectedJobState = selectedJob?.state ?? null;

  const lastJobId = useRef<string | null>(null);
  useEffect(() => {
    if (!visible) return;
    if (lastJobId.current !== selectedJobId) {
      lastJobId.current = selectedJobId;
      stickToBottomRef.current = true;
      setCopiedCmd(false);
      setCopiedOut(false);
      setShowRawOutput(false);
      setStreamView("combined");
    }
    void loadOutput(selectedJobRef.current, false);
    return () => {
      outputReqIdRef.current++;
    };
  }, [loadOutput, selectedJobId, selectedJobState, visible]);

  // Poll stdout while the selected job is active.
  useEffect(() => {
    if (!visible || !selectedJobId || !selectedJobState || !isJobActive(selectedJobState)) {
      return;
    }
    const timer = window.setInterval(() => {
      void loadOutput(selectedJobRef.current, true);
    }, 1200);
    return () => window.clearInterval(timer);
  }, [loadOutput, selectedJobId, selectedJobState, visible]);

  // Keep stdout scrolled to bottom while streaming if user hasn't scrolled up.
  useEffect(() => {
    const el = outputScrollRef.current;
    if (!el || !stickToBottomRef.current) return;
    if (selectedJobState && isJobActive(selectedJobState)) {
      el.scrollTop = el.scrollHeight;
    }
  }, [output, selectedJobState]);

  const commandDisplay = useMemo(() => {
    if (!selectedJob) return null;
    const rawInput = selectedJob.operation ? commandMap[selectedJob.operation] : null;
    return extractCommandDisplay(selectedJob, rawInput);
  }, [commandMap, selectedJob]);

  const highlightedCommandHtml = useMemo(() => {
    if (!commandDisplay) return null;
    if (commandDisplay.kind === "shell") {
      return highlightCode(commandDisplay.command, "bash");
    }
    if (commandDisplay.kind === "json") {
      return highlightCode(commandDisplay.command, "json");
    }
    return null;
  }, [commandDisplay]);

  const isMarkdownJobOutput = selectedJob?.kind === "task";
  const formattedTaskOutput = useMemo(() => {
    if (!isMarkdownJobOutput || !output) return "";
    return formatToolBody("task", output, selectedJob?.state === "failed");
  }, [isMarkdownJobOutput, output, selectedJob?.state]);

  const shellOutput = useMemo(() => {
    if (selectedJob?.kind !== "shell" || !output) return null;
    return parseShellJobOutput(output);
  }, [output, selectedJob?.kind]);

  const handleCopyCommand = useCallback(() => {
    if (!commandDisplay?.command) return;
    void navigator.clipboard.writeText(commandDisplay.command).then(() => {
      setCopiedCmd(true);
      window.setTimeout(() => setCopiedCmd(false), 1400);
    });
  }, [commandDisplay]);

  const handleCopyOutput = useCallback(() => {
    let text = output;
    if (isMarkdownJobOutput && !showRawOutput && formattedTaskOutput) {
      text = formattedTaskOutput;
    } else if (shellOutput?.structured) {
      if (streamView === "stdout") {
        text = shellOutput.stdout;
      } else if (streamView === "stderr") {
        text = shellOutput.stderr;
      } else {
        text = shellOutput.segments.map((s) => s.text).join("");
      }
    }
    if (!text) return;
    void navigator.clipboard.writeText(text).then(() => {
      setCopiedOut(true);
      window.setTimeout(() => setCopiedOut(false), 1400);
    });
  }, [formattedTaskOutput, isMarkdownJobOutput, output, shellOutput, showRawOutput, streamView]);

  if (!visible) return null;
  return (
    <div className={`jobs-pane ${fullscreen ? "fullscreen" : ""}`}>
      <div className="jobs-pane-toolbar">
        <div className="jobs-pane-toolbar-left">
          {fullscreen && (
            <span className="jobs-pane-fs-title">
              <Layers size={14} color="var(--text-2)" />
              Session Jobs
            </span>
          )}
          <div className="jobs-filter-pills" role="tablist" aria-label="Job filter">
            <button
              type="button"
              className={`jobs-filter-pill ${filter === "all" ? "active" : ""}`}
              onClick={() => setFilter("all")}
            >
              All
              <span className="mono">{sortedJobs.length}</span>
            </button>
            <button
              type="button"
              className={`jobs-filter-pill ${filter === "running" ? "active" : ""}`}
              onClick={() => setFilter("running")}
            >
              Running
              <span className="mono">{runningCount}</span>
            </button>
          </div>
        </div>

        <div className="jobs-pane-toolbar-right">
          <button
            type="button"
            className="btn-ghost jobs-toolbar-btn"
            onClick={() => {
              onRefresh();
              void loadOutput(selectedJob, false);
            }}
            title="Refresh jobs and output"
          >
            <RefreshCw size={12} />
            {fullscreen && <span>Refresh</span>}
          </button>
          <button
            type="button"
            className="btn-ghost jobs-toolbar-btn"
            onClick={() => setFullscreen((v) => !v)}
            title={fullscreen ? "Exit fullscreen (Esc)" : "Expand to fullscreen"}
          >
            {fullscreen ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
            {fullscreen && <span>Exit fullscreen</span>}
          </button>
        </div>
      </div>

      {visibleJobs.length === 0 ? (
        <div className="git-diff-empty" style={{ flex: 1 }}>
          {filter === "running"
            ? "No running jobs in this session"
            : "No jobs recorded in this session"}
        </div>
      ) : (
        <div className={`jobs-pane-split ${fullscreen ? "horizontal" : "vertical"}`}>
          <div className="jobs-list-pane">
            {visibleJobs.map((job) => {
              const badge = stateBadge(job.state);
              const selected = selectedJob?.id === job.id;
              return (
                <button
                  key={job.id}
                  type="button"
                  className={`job-list-row ${selected ? "selected" : ""}`}
                  onClick={() => setSelectedId(job.id)}
                >
                  <div className="job-list-row-top">
                    {job.state === "running" ? (
                      <Loader2 size={12} color="var(--accent)" className="spin" />
                    ) : job.state === "stopping" ? (
                      <Loader2 size={12} color="var(--amber)" className="spin" />
                    ) : job.state === "completed" ? (
                      <CheckCircle2 size={12} color="var(--green)" />
                    ) : job.state === "failed" ? (
                      <XCircle size={12} color="var(--red)" />
                    ) : (
                      <AlertTriangle size={12} color="var(--text-3)" />
                    )}
                    {(() => {
                      const highlightedTitle =
                        job.kind === "shell" ? highlightCode(job.title, "bash") : null;
                      return highlightedTitle ? (
                        <span
                          className="job-list-title mono hljs"
                          title={job.title}
                          dangerouslySetInnerHTML={{ __html: highlightedTitle }}
                        />
                      ) : (
                        <span className="job-list-title mono" title={job.title}>
                          {job.title}
                        </span>
                      );
                    })()}
                  </div>
                  <div className="job-list-row-meta">
                    <span className={`badge ${badge.cls}`}>{badge.label}</span>
                    {job.background && <span className="badge badge-neutral">bg</span>}
                    <span className="mono" style={{ fontSize: 10.5, color: "var(--text-3)" }}>
                      {formatRelativeTime(job.started_at)}
                    </span>
                  </div>
                </button>
              );
            })}
          </div>

          {selectedJob && (
            <div className="jobs-detail-pane">
              <div className="jobs-command-section">
                <div className="jobs-section-head">
                  <div className="jobs-section-head-left">
                    <span className="jobs-section-label">
                      {commandDisplay?.kind === "shell" ? "Command" : "Input"}
                    </span>
                    <span className={`badge ${stateBadge(selectedJob.state).cls}`}>
                      {stateBadge(selectedJob.state).label}
                    </span>
                    {commandDisplay?.timeoutSec != null && (
                      <span className="badge badge-neutral mono">
                        timeout {commandDisplay.timeoutSec}s
                      </span>
                    )}
                  </div>
                  <div className="jobs-section-head-right">
                    <button
                      type="button"
                      className="btn-ghost jobs-mini-btn"
                      onClick={handleCopyCommand}
                      title="Copy command"
                    >
                      {copiedCmd ? <Check size={11} /> : <Copy size={11} />}
                      <span>{copiedCmd ? "Copied" : "Copy"}</span>
                    </button>
                    {selectedJob.state === "stopping" && (
                      <span className="badge badge-readonly">
                        <Loader2 size={10} className="spin" />
                        Stopping…
                      </span>
                    )}
                    {mode === "live" && selectedJob.state === "running" && (
                      <button
                        type="button"
                        className="btn-danger jobs-mini-btn"
                        onClick={() => {
                          api
                            .stopJob(selectedJob.id, sessionId)
                            .then(onRefresh)
                            .catch((e) => onError(String(e)));
                        }}
                      >
                        <Square size={10} />
                        <span>Stop</span>
                      </button>
                    )}
                  </div>
                </div>
                <div className="jobs-command-scroll">
                  {commandDisplay?.kind === "markdown" ? (
                    <div className="tool-markdown-body">
                      <Markdown content={commandDisplay.command} />
                    </div>
                  ) : commandDisplay?.kind === "shell" ? (
                    <pre className="tool-output-pre jobs-command-pre">
                      <span className="jobs-shell-prompt">$ </span>
                      {highlightedCommandHtml ? (
                        <code
                          className="hljs"
                          dangerouslySetInnerHTML={{ __html: highlightedCommandHtml }}
                        />
                      ) : (
                        commandDisplay.command
                      )}
                    </pre>
                  ) : highlightedCommandHtml ? (
                    <pre className="tool-output-pre jobs-command-pre">
                      <code
                        className="hljs"
                        dangerouslySetInnerHTML={{ __html: highlightedCommandHtml }}
                      />
                    </pre>
                  ) : (
                    <pre className="tool-output-pre jobs-command-pre">
                      {commandDisplay?.command}
                    </pre>
                  )}
                </div>
              </div>

              <div className="jobs-stdout-section">
                <div className="jobs-section-head">
                  <div className="jobs-section-head-left">
                    <span className="jobs-section-label">Output</span>
                    {shellOutput?.exitCode != null && (
                      <span
                        className={`badge mono ${
                          shellOutput.exitCode === 0 ? "badge-live" : "badge-danger"
                        }`}
                      >
                        exit {shellOutput.exitCode}
                      </span>
                    )}
                    {isJobActive(selectedJob.state) && (
                      <span className="jobs-live-pill">
                        <span className="jobs-live-dot" />
                        Live
                      </span>
                    )}
                  </div>
                  <div className="jobs-section-head-right">
                    {shellOutput?.structured && (
                      <div className="jobs-filter-pills jobs-stream-pills" role="tablist" aria-label="Output stream">
                        <button
                          type="button"
                          className={`jobs-filter-pill ${streamView === "combined" ? "active" : ""}`}
                          onClick={() => setStreamView("combined")}
                        >
                          All
                        </button>
                        <button
                          type="button"
                          className={`jobs-filter-pill mono ${streamView === "stdout" ? "active" : ""}`}
                          disabled={!shellOutput.stdout}
                          onClick={() => setStreamView("stdout")}
                        >
                          stdout
                        </button>
                        <button
                          type="button"
                          className={`jobs-filter-pill mono ${streamView === "stderr" ? "active" : ""}`}
                          disabled={!shellOutput.stderr}
                          onClick={() => setStreamView("stderr")}
                        >
                          {shellOutput.stderr && <span className="jobs-stderr-dot" />}
                          stderr
                        </button>
                      </div>
                    )}
                    {isMarkdownJobOutput && output && (
                      <button
                        type="button"
                        className="btn-ghost jobs-mini-btn"
                        onClick={() => setShowRawOutput((v) => !v)}
                        title={showRawOutput ? "Render Markdown" : "View raw output"}
                      >
                        <span>{showRawOutput ? "Rendered" : "Raw"}</span>
                      </button>
                    )}
                    {output && (
                      <button
                        type="button"
                        className="btn-ghost jobs-mini-btn"
                        onClick={handleCopyOutput}
                        title="Copy output"
                      >
                        {copiedOut ? <Check size={11} /> : <Copy size={11} />}
                        <span>{copiedOut ? "Copied" : "Copy"}</span>
                      </button>
                    )}
                  </div>
                </div>
                <div
                  ref={outputScrollRef}
                  className="jobs-stdout-scroll"
                  onScroll={(e) => {
                    const el = e.currentTarget;
                    const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
                    stickToBottomRef.current = dist < 40;
                  }}
                >
                  {loadingOutput ? (
                    <div className="git-diff-empty">
                      <Loader2 size={14} className="spin" />
                      <span>Loading output…</span>
                    </div>
                  ) : output ? (
                    isMarkdownJobOutput && !showRawOutput ? (
                      <div className="tool-markdown-body">
                        <Markdown content={formattedTaskOutput || output} />
                      </div>
                    ) : shellOutput?.structured ? (
                      streamView === "stdout" ? (
                        shellOutput.stdout ? (
                          <pre className="tool-output-pre">{shellOutput.stdout}</pre>
                        ) : (
                          <div className="jobs-empty-output">(No stdout)</div>
                        )
                      ) : streamView === "stderr" ? (
                        shellOutput.stderr ? (
                          <pre className="tool-output-pre jobs-stderr-text">
                            {shellOutput.stderr}
                          </pre>
                        ) : (
                          <div className="jobs-empty-output">(No stderr)</div>
                        )
                      ) : shellOutput.segments.length > 0 ? (
                        <pre className="tool-output-pre">
                          {shellOutput.segments.map((seg, idx) => (
                            <span
                              key={idx}
                              className={seg.stream === "stderr" ? "jobs-stderr-text" : undefined}
                            >
                              {seg.text}
                            </span>
                          ))}
                        </pre>
                      ) : (
                        <div className="jobs-empty-output">
                          {isJobActive(selectedJob.state)
                            ? "Waiting for output…"
                            : "(No output captured)"}
                        </div>
                      )
                    ) : (
                      <pre className="tool-output-pre">{output}</pre>
                    )
                  ) : (
                    <div className="jobs-empty-output">
                      {isJobActive(selectedJob.state)
                        ? "Waiting for output…"
                        : "(No output captured)"}
                    </div>
                  )}
                </div>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
};
