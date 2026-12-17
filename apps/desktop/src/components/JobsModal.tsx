import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Loader2,
  RefreshCw,
  Square,
  Terminal,
  X,
  XCircle,
} from "lucide-react";
import { api } from "../api/tauri";
import type { JobSummary } from "../types/bob";
import { formatRelativeTime } from "../utils/format";

interface JobsModalProps {
  sessionId: string;
  jobs: JobSummary[];
  mode: "live" | "read_only" | "connecting";
  initialJobId?: string | null;
  onRefresh: () => void;
  onError: (message: string) => void;
  onClose: () => void;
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

export const JobsModal: React.FC<JobsModalProps> = ({
  sessionId,
  jobs,
  mode,
  initialJobId,
  onRefresh,
  onError,
  onClose,
}) => {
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

  const [selectedId, setSelectedId] = useState<string | null>(
    initialJobId ?? sortedJobs[0]?.id ?? null
  );
  const [output, setOutput] = useState<string>("");
  const [loadingOutput, setLoadingOutput] = useState(false);

  const selectedJob = useMemo(
    () => sortedJobs.find((j) => j.id === selectedId) ?? sortedJobs[0] ?? null,
    [selectedId, sortedJobs]
  );
  const selectedJobRef = useRef<JobSummary | null>(selectedJob);
  selectedJobRef.current = selectedJob;
  const outputReqIdRef = useRef(0);

  useEffect(() => {
    if (initialJobId) {
      setSelectedId(initialJobId);
    }
  }, [initialJobId]);

  const loadOutput = useCallback(
    async (job: JobSummary | null, silent = false) => {
      const reqId = ++outputReqIdRef.current;
      if (!job) {
        setOutput("");
        setLoadingOutput(false);
        return;
      }
      if (mode !== "live") {
        setOutput(job.result || "(Attach live session to read retained job output)");
        setLoadingOutput(false);
        return;
      }
      if (!silent) setLoadingOutput(true);
      try {
        const text = await api.getJobOutput(job.id, sessionId);
        if (outputReqIdRef.current === reqId) {
          setOutput(text || job.result || "(No output yet)");
        }
      } catch (e) {
        if (outputReqIdRef.current === reqId) {
          setOutput(job.result || `Unable to fetch job output: ${String(e)}`);
        }
      } finally {
        if (!silent && outputReqIdRef.current === reqId) {
          setLoadingOutput(false);
        }
      }
    },
    [mode, sessionId]
  );

  const selectedJobId = selectedJob?.id ?? null;
  const selectedJobState = selectedJob?.state ?? null;

  useEffect(() => {
    void loadOutput(selectedJobRef.current, false);
  }, [loadOutput, selectedJobId, selectedJobState]);

  // Poll output smoothly while the selected job is still active.
  useEffect(() => {
    if (!selectedJobId || !selectedJobState || !isJobActive(selectedJobState) || mode !== "live") {
      return;
    }
    const timer = window.setInterval(() => {
      void loadOutput(selectedJobRef.current, true);
    }, 1500);
    return () => window.clearInterval(timer);
  }, [loadOutput, mode, selectedJobId, selectedJobState]);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card jobs-modal-card"
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Terminal size={15} color="var(--text-2)" />
            Session Jobs
            <span className="badge badge-neutral mono">{sortedJobs.length}</span>
          </h2>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 26, padding: "0 8px", fontSize: 11.5 }}
              onClick={() => {
                onRefresh();
                void loadOutput(selectedJob, false);
              }}
            >
              <RefreshCw size={12} />
              Refresh
            </button>
            <button
              type="button"
              className="btn-ghost"
              style={{ width: 26, height: 26, padding: 0 }}
              onClick={onClose}
              title="Close (Esc)"
            >
              <X size={15} />
            </button>
          </div>
        </div>

        {sortedJobs.length === 0 ? (
          <div className="git-diff-empty" style={{ minHeight: 160 }}>
            No jobs recorded in this session
          </div>
        ) : (
          <div className="jobs-modal-body">
            <div className="jobs-list-pane">
              {sortedJobs.map((job) => {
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
                      <span className="job-list-title mono" title={job.title}>
                        {job.title}
                      </span>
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

            <div className="jobs-output-pane">
              {selectedJob && (
                <>
                  <div className="git-diff-toolbar">
                    <span className="mono git-diff-target" title={selectedJob.title}>
                      {selectedJob.title}
                    </span>
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      {selectedJob.state === "stopping" && (
                        <span className="badge badge-readonly">
                          <Loader2 size={10} className="spin" />
                          Stopping…
                        </span>
                      )}
                      {mode === "live" && selectedJob.state === "running" && (
                        <button
                          type="button"
                          className="btn-danger"
                          style={{ height: 24, padding: "0 8px", fontSize: 11.5 }}
                          onClick={() => {
                            api
                              .stopJob(selectedJob.id, sessionId)
                              .then(onRefresh)
                              .catch((e) => onError(String(e)));
                          }}
                        >
                          <Square size={10} />
                          Stop
                        </button>
                      )}
                    </div>
                  </div>
                  <div className="git-diff-scroll" style={{ padding: "10px 12px" }}>
                    {loadingOutput ? (
                      <div className="git-diff-empty">
                        <Loader2 size={14} className="spin" />
                        <span>Loading output…</span>
                      </div>
                    ) : (
                      <pre className="tool-output-pre">{output}</pre>
                    )}
                  </div>
                </>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
