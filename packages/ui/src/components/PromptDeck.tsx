import React, { useEffect, useState } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  HelpCircle,
  ListTodo,
  Loader2,
  ShieldAlert,
  Square,
  Terminal,
  X,
} from "lucide-react";
import { useBobTransport } from "../transport";
import type {
  ApprovalOption,
  ApprovalOptions,
  ControlSnapshot,
  Decision,
  JobSummary,
  PermissionGrant,
  TodoItem,
} from "../types/bob";
import { cleanErrorText, formatToolText } from "../utils/format";
import { highlightCode } from "../utils/highlight";
import { ActionRow } from "./ActionRow";
import { Button } from "./Button";
import { Markdown } from "./Markdown";

interface PromptDeckProps {
  sessionId: string;
  mode: "live" | "read_only" | "connecting";
  decisions: Decision[];
  controls: ControlSnapshot | null;
  jobs: JobSummary[];
  onRefresh: () => void;
  onError: (message: string) => void;
  onInspectJob?: (job: JobSummary) => void;
}

export const TodoShelf: React.FC<{ sessionId: string; todos: TodoItem[]; embedded?: boolean }> = ({
  sessionId,
  todos,
  embedded = false,
}) => {
  const completedTodos = todos.filter((t) => t.status === "completed").length;
  const hasUnfinishedTodos = todos.length > 0 && completedTodos < todos.length;
  const activeTodo = todos.find((t) => t.status === "in_progress");

  const storageKey = `bob-tasks-open:${sessionId}`;
  const [savedOpen, setSavedOpen] = useState<boolean | null>(() => {
    try {
      const value = localStorage.getItem(storageKey);
      return value === null ? null : value === "true";
    } catch {
      return null;
    }
  });
  const todosOpen = savedOpen ?? hasUnfinishedTodos;
  const toggle = () => {
    setSavedOpen(!todosOpen);
    try {
      localStorage.setItem(storageKey, String(!todosOpen));
    } catch {}
  };

  if (todos.length === 0) return null;

  return (
    <div className={`todo-card ${embedded ? "embedded" : ""}`}>
      <button
        type="button"
        className="todo-head"
        aria-expanded={todosOpen}
        onClick={toggle}
      >
        <span className="todo-head-main">
          {todosOpen ? (
            <ChevronDown size={13} color="var(--text-3)" style={{ flexShrink: 0 }} />
          ) : (
            <ChevronRight size={13} color="var(--text-3)" style={{ flexShrink: 0 }} />
          )}
          <ListTodo size={13} color="var(--text-2)" style={{ flexShrink: 0 }} />
          <span style={{ fontWeight: 600, color: "var(--text)", flexShrink: 0 }}>
            Tasks
          </span>
          <span className="todo-count mono">
            {completedTodos}/{todos.length}
          </span>
          {!todosOpen && activeTodo && (
            <span
              className="todo-active-preview"
              title={activeTodo.active_form || activeTodo.content}
            >
              · {activeTodo.active_form || activeTodo.content}
            </span>
          )}
        </span>
      </button>

      {todosOpen && (
        <div className="todo-list">
          {todos.map((item, idx) => (
            <div
              key={idx}
              className={`todo-item ${item.status}`}
              title={item.content}
            >
              <span
                className={`todo-checkbox ${item.status}`}
                aria-hidden="true"
              >
                {item.status === "completed" ? (
                  <Check size={10} strokeWidth={3} />
                ) : item.status === "in_progress" ? (
                  <span className="todo-checkbox-dot" />
                ) : null}
              </span>
              <span className="todo-item-text">{item.content}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
};

const fallbackOptions: ApprovalOption[] = [
  { label: "Approve once", approve: true, grant: null },
  { label: "Deny", approve: false, grant: null },
];

const ApprovalCard: React.FC<{
  sessionId: string;
  decision: Decision;
  disabled: boolean;
  onDecide: (approve: boolean, grant: PermissionGrant | null) => Promise<void>;
}> = ({ sessionId, decision, disabled, onDecide }) => {
  const transport = useBobTransport();
  const [options, setOptions] = useState<ApprovalOptions | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    transport
      .getApprovalOptions(decision.operation, decision.revision, sessionId)
      .then((res) => {
        if (alive) setOptions(res);
      })
      .catch(() => {
        if (alive) setOptions(null);
      });
    return () => {
      alive = false;
    };
  }, [decision.operation, decision.revision, sessionId, transport]);

  const act = async (approve: boolean, grant: PermissionGrant | null) => {
    setBusy(true);
    try {
      await onDecide(approve, grant);
    } finally {
      setBusy(false);
    }
  };

  const pres = decision.presentation;
  const actions = options?.options.length ? options.options : fallbackOptions;
  return (
    <div className="prompt-card">
      <div className="prompt-card-head">
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <ShieldAlert size={15} color="var(--amber)" />
          <span>{pres ? formatToolText(pres.title) : `Approve ${decision.name}`}</span>
          {pres?.target && (
            <span
              className="badge badge-neutral"
              style={{ maxWidth: 360, overflow: "hidden", textOverflow: "ellipsis" }}
            >
              {formatToolText(pres.target)}
            </span>
          )}
        </div>
        <span className="badge badge-readonly">Approval required</span>
      </div>

      <div
        className="tool-body"
        style={{
          margin: 0,
          borderRadius: "var(--radius-sm)",
          maxHeight: 200,
        }}
      >
        {pres?.body.kind === "edit" ? (
          <div className="diff-box">
            {pres.body.old_string.split("\n").slice(0, 30).map((l, i) => (
              <div key={`od-${i}`} className="diff-line del">
                - {l}
              </div>
            ))}
            {pres.body.new_string.split("\n").slice(0, 30).map((l, i) => (
              <div key={`na-${i}`} className="diff-line add">
                + {l}
              </div>
            ))}
          </div>
        ) : pres?.body.kind === "command" ? (
          <pre className="tool-output-pre">
            {(() => {
              const highlighted = highlightCode(pres.body.command, "bash");
              return highlighted ? (
                <code
                  className="hljs"
                  dangerouslySetInnerHTML={{ __html: highlighted }}
                />
              ) : (
                pres.body.command
              );
            })()}
          </pre>
        ) : pres?.body.kind === "create" ? (
          <pre className="tool-output-pre">{pres.body.content.slice(0, 1500)}</pre>
        ) : (
          <pre className="tool-output-pre">{formatToolText(pres?.body.text || decision.preview)}</pre>
        )}
      </div>

      <ActionRow className="prompt-approval">
        {actions.map((opt, idx) => (
          <Button
            key={`${idx}:${opt.label}`}
            disabled={disabled || busy}
            variant={!opt.approve ? "danger" : opt.grant ? "secondary" : "primary"}
            onClick={() => act(opt.approve, opt.grant)}
          >
            {opt.approve ? <Check size={13} /> : <X size={13} />}
            {opt.label}
          </Button>
        ))}
      </ActionRow>
    </div>
  );
};

export const PromptDeck: React.FC<PromptDeckProps> = ({
  sessionId,
  mode,
  decisions,
  controls,
  jobs,
  onRefresh,
  onError,
  onInspectJob,
}) => {
  const transport = useBobTransport();
  const [customAnswers, setCustomAnswers] = useState<Record<string, string>>({});
  const [planFeedback, setPlanFeedback] = useState<Record<string, string>>({});
  const [expandedJobs, setExpandedJobs] = useState<Record<string, boolean>>({});

  const runningShellJobs = jobs.filter(
    (j) =>
      j.kind === "shell" &&
      j.background &&
      (j.state === "running" || j.state === "stopping")
  );
  const groupJobs = runningShellJobs.length > 2;
  const jobsOpen = !groupJobs || !!expandedJobs[sessionId];
  const questions = controls?.questions ?? [];
  const plans = controls?.plans ?? [];

  const disabled = mode !== "live";

  if (
    runningShellJobs.length === 0 &&
    decisions.length === 0 &&
    questions.length === 0 &&
    plans.length === 0
  ) {
    return null;
  }

  return (
    <>
      {runningShellJobs.length > 0 && (
        <div className="shell-jobs-bar">
          {groupJobs && (
            <button
              type="button"
              className="shell-jobs-toggle"
              aria-expanded={jobsOpen}
              onClick={() => setExpandedJobs((prev) => ({ ...prev, [sessionId]: !jobsOpen }))}
            >
              {jobsOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
              <Loader2 size={13} className="spin" color="var(--accent)" />
              {runningShellJobs.length} background jobs
            </button>
          )}
          <div className="shell-jobs-list" hidden={!jobsOpen}>
            {jobsOpen && runningShellJobs.map((job) => {
              const stopping = job.state === "stopping";
              return (
                <div
                  key={job.id}
                  className={`shell-job-row ${onInspectJob ? "clickable" : ""}`}
                  onClick={() => onInspectJob?.(job)}
                  role={onInspectJob ? "button" : undefined}
                  tabIndex={onInspectJob ? 0 : undefined}
                  onKeyDown={(e) => {
                    if (e.target !== e.currentTarget) return;
                    if (onInspectJob && (e.key === "Enter" || e.key === " ")) {
                      e.preventDefault();
                      onInspectJob(job);
                    }
                  }}
                  title="Click to inspect background job output"
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    <Loader2
                      size={13}
                      color={stopping ? "var(--amber)" : "var(--accent)"}
                      className="spin"
                      style={{ flexShrink: 0 }}
                    />
                    <Terminal size={13} color="var(--text-2)" style={{ flexShrink: 0 }} />
                    {(() => {
                      const title = formatToolText(job.title);
                      const highlighted = highlightCode(title, "bash");
                      return highlighted ? (
                        <span
                          className="shell-job-cmd hljs"
                          style={{
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                          dangerouslySetInnerHTML={{ __html: highlighted }}
                        />
                      ) : (
                        <span
                          style={{
                            color: "var(--text)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {title}
                        </span>
                      );
                    })()}
                  </div>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    {stopping && (
                      <span className="shell-job-stopping">
                        Stopping…
                      </span>
                    )}
                    {mode === "live" && job.state === "running" && (
                      <button
                        type="button"
                        className="btn-danger"
                        style={{ height: 24, padding: "0 8px", fontSize: 11.5 }}
                        onClick={(e) => {
                          e.stopPropagation();
                          transport
                            .stopJob(job.id, sessionId)
                            .then(onRefresh)
                            .catch((err) => onError(cleanErrorText(String(err))));
                        }}
                      >
                        <Square size={10} />
                        Stop
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      {decisions.map((decision) => (
        <ApprovalCard
          key={`${decision.operation}:${decision.revision}`}
          sessionId={sessionId}
          decision={decision}
          disabled={disabled}
          onDecide={async (approve, grant) => {
            try {
              await transport.decideApproval(
                decision.operation,
                decision.revision,
                approve,
                grant,
                sessionId
              );
              onRefresh();
            } catch (e) {
              onError(cleanErrorText(String(e)));
            }
          }}
        />
      ))}

      {questions.map((q) => (
        <div key={`${q.operation}:${q.revision}`} className="prompt-card">
          <div className="prompt-card-head">
            <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <HelpCircle size={15} color="var(--amber)" />
              {q.question}
            </span>
            <span className="badge badge-readonly">Input requested</span>
          </div>
          {q.detail && (
            <div style={{ fontSize: 12.5, color: "var(--text-2)" }}>{q.detail}</div>
          )}
          {q.options.length > 0 && (
            <div className="prompt-actions">
              {q.options.map((opt, i) => (
                <button
                  key={i}
                  type="button"
                  disabled={disabled}
                  className="btn-secondary"
                  onClick={() => {
                    transport
                      .answerQuestion(q.operation, q.revision, opt, sessionId)
                      .then(onRefresh)
                      .catch((e) => onError(String(e)));
                  }}
                >
                  {opt}
                </button>
              ))}
            </div>
          )}
          <div style={{ display: "flex", gap: 8 }}>
            <input
              type="text"
              className="text-input"
              disabled={disabled}
              placeholder="Or type a custom answer…"
              value={customAnswers[q.operation] || ""}
              onChange={(e) =>
                setCustomAnswers((prev) => ({ ...prev, [q.operation]: e.target.value }))
              }
              onKeyDown={(e) => {
                if (disabled) return;
                if (e.key === "Enter" && (customAnswers[q.operation] || "").trim()) {
                  transport
                    .answerQuestion(
                      q.operation,
                      q.revision,
                      customAnswers[q.operation].trim(),
                      sessionId
                    )
                    .then(() => {
                      setCustomAnswers((prev) => ({ ...prev, [q.operation]: "" }));
                      onRefresh();
                    })
                    .catch((err) => onError(String(err)));
                }
              }}
            />
            <button
              type="button"
              disabled={disabled || !(customAnswers[q.operation] || "").trim()}
              className="btn-primary"
              style={{ height: 34 }}
              onClick={() => {
                const text = (customAnswers[q.operation] || "").trim();
                if (!text) return;
                transport
                  .answerQuestion(q.operation, q.revision, text, sessionId)
                  .then(() => {
                    setCustomAnswers((prev) => ({ ...prev, [q.operation]: "" }));
                    onRefresh();
                  })
                  .catch((err) => onError(String(err)));
              }}
            >
              Answer
            </button>
          </div>
        </div>
      ))}

      {plans.map((plan) => (
        <div key={`${plan.operation}:${plan.revision}`} className="prompt-card plan">
          <div className="prompt-card-head">
            <span>Implementation Plan Proposal</span>
            <span className="badge badge-accent">Plan approval</span>
          </div>
          <div
            style={{
              maxHeight: 280,
              overflowY: "auto",
              padding: "10px 14px",
              background: "var(--bg-code)",
              borderRadius: "var(--radius-sm)",
            }}
          >
            <Markdown content={plan.plan} />
          </div>
          <ActionRow
            className="prompt-plan-actions"
            field={
              <input
                type="text"
                className="text-input"
                aria-label="Optional feedback if requesting changes"
                disabled={disabled}
                placeholder="Optional feedback if requesting changes…"
                value={planFeedback[plan.operation] || ""}
                onChange={(e) =>
                  setPlanFeedback((prev) => ({ ...prev, [plan.operation]: e.target.value }))
                }
              />
            }
          >
            <Button
              disabled={disabled}
              variant="primary"
              onClick={() => {
                transport
                  .decidePlan(plan.operation, plan.revision, true, null, sessionId)
                  .then(onRefresh)
                  .catch((e) => onError(String(e)));
              }}
            >
              <Check size={14} />
              Approve Plan
            </Button>
            <Button
              disabled={disabled}
              variant="secondary"
              onClick={() => {
                const fb = (planFeedback[plan.operation] || "").trim() || null;
                transport
                  .decidePlan(plan.operation, plan.revision, false, fb, sessionId)
                  .then(onRefresh)
                  .catch((e) => onError(String(e)));
              }}
            >
              Revise
            </Button>
          </ActionRow>
        </div>
      ))}
    </>
  );
};
