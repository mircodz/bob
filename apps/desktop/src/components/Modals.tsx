import React, { useState } from "react";
import { Activity, FolderOpen, Plus, X } from "lucide-react";
import { api } from "../api/tauri";
import type { Diagnosis, ReasoningEffort } from "../types/bob";
import { formatBytes, formatDuration, percentile, workspaceName } from "../utils/format";
import { Markdown } from "./Markdown";
import { SelectMenu } from "./SelectMenu";

export const NewSessionModal: React.FC<{
  defaultWorkspace: string;
  recentWorkspaces: string[];
  onClose: () => void;
  onCreate: (workspace: string, reasoning?: ReasoningEffort) => Promise<void>;
}> = ({ defaultWorkspace, recentWorkspaces, onClose, onCreate }) => {
  const [workspace, setWorkspace] = useState(defaultWorkspace);
  const [reasoning, setReasoning] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const pick = async () => {
    try {
      const folder = await api.pickFolder();
      if (folder) setWorkspace(folder);
    } catch {
      // cancelled
    }
  };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!workspace.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await onCreate(
        workspace.trim(),
        reasoning ? (reasoning as ReasoningEffort) : undefined
      );
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <form
        className="modal-card"
        onClick={(e) => e.stopPropagation()}
        onSubmit={submit}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <h2 className="modal-title">New Session</h2>
          <button
            type="button"
            className="btn-ghost"
            style={{ width: 26, height: 26, padding: 0 }}
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>

        <div>
          <label className="field-label">Workspace directory</label>
          <div style={{ display: "flex", gap: 8 }}>
            <input
              type="text"
              className="text-input mono"
              value={workspace}
              onChange={(e) => setWorkspace(e.target.value)}
              placeholder="/path/to/repository"
              autoFocus
            />
            <button type="button" className="btn-secondary" style={{ height: 34 }} onClick={pick}>
              <FolderOpen size={14} />
              Browse
            </button>
          </div>
        </div>

        {recentWorkspaces.length > 0 && (
          <div>
            <label className="field-label">Recent workspaces</label>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 5 }}>
              {recentWorkspaces.slice(0, 6).map((ws) => (
                <button
                  key={ws}
                  type="button"
                  className={`pill-btn ${workspace === ws ? "active" : ""}`}
                  onClick={() => setWorkspace(ws)}
                  title={ws}
                >
                  {workspaceName(ws)}
                </button>
              ))}
            </div>
          </div>
        )}

        <div>
          <label className="field-label">Reasoning effort</label>
          <SelectMenu
            value={reasoning}
            onChange={setReasoning}
            ariaLabel="Reasoning effort"
            options={[
              {
                value: "",
                label: "Default",
                badge: "config",
                description: "Inherit default from bob config",
              },
              { value: "off", label: "Off", description: "No extended thinking" },
              { value: "low", label: "Low", description: "Fast, light reasoning" },
              { value: "medium", label: "Medium", description: "Balanced depth & speed" },
              { value: "high", label: "High", description: "Deep multi-step reasoning" },
              { value: "max", label: "Max", description: "Maximum reasoning budget" },
            ]}
          />
        </div>

        {error && <div style={{ color: "var(--red-text)", fontSize: 12.5 }}>{error}</div>}

        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <button type="button" className="btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            className="btn-primary"
            disabled={busy || !workspace.trim()}
          >
            <Plus size={14} />
            {busy ? "Creating…" : "Create Session"}
          </button>
        </div>
      </form>
    </div>
  );
};

export const DiagnoseModal: React.FC<{
  diagnosis: Diagnosis;
  onClose?: () => void;
  embedded?: boolean;
}> = ({ diagnosis, onClose, embedded = false }) => {
  const p50First = percentile(diagnosis.first_output_ms, 0.5);
  const p95Req = percentile(diagnosis.request_ms, 0.95);

  const content = (
    <div
      className={embedded ? "settings-panel-stack" : "modal-card"}
      style={embedded ? undefined : { maxWidth: 620 }}
      onClick={embedded ? undefined : (e) => e.stopPropagation()}
    >
      {!embedded && (
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Activity size={15} color="var(--text-2)" />
            Session Diagnostics
          </h2>
          {onClose && (
            <button
              type="button"
              className="btn-ghost"
              style={{ width: 26, height: 26, padding: 0 }}
              onClick={onClose}
            >
              <X size={15} />
            </button>
          )}
        </div>
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(3, 1fr)",
          gap: 10,
        }}
      >
        <div className="kpi-card" style={{ padding: 12 }}>
          <div className="kpi-label">Threads</div>
          <div className="kpi-value" style={{ fontSize: 18 }}>
            {diagnosis.threads}
          </div>
          <div className="kpi-meta">{diagnosis.held_threads} held</div>
        </div>
        <div className="kpi-card" style={{ padding: 12 }}>
          <div className="kpi-label">Requests</div>
          <div className="kpi-value" style={{ fontSize: 18 }}>
            {diagnosis.model_requests}
          </div>
          <div className="kpi-meta">
            {diagnosis.failed_model_requests} failed · {diagnosis.retries} retries
          </div>
        </div>
        <div className="kpi-card" style={{ padding: 12 }}>
          <div className="kpi-label">Latency</div>
          <div className="kpi-value" style={{ fontSize: 18 }}>
            {p50First !== null ? formatDuration(p50First) : "—"}
          </div>
          <div className="kpi-meta">
            p95 req {p95Req !== null ? formatDuration(p95Req) : "—"}
          </div>
        </div>
      </div>

      <div className="mono" style={{ fontSize: 12, color: "var(--text-2)" }}>
        Database: {diagnosis.database || "local"} ({formatBytes(diagnosis.database_bytes)}) ·{" "}
        {diagnosis.tool_calls} tool calls · {diagnosis.pending_approvals} pending approvals
      </div>

      {diagnosis.slow_tools.length > 0 && (
        <div>
          <div className="field-label">Slowest tool calls</div>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            {diagnosis.slow_tools.slice(0, 5).map(([name, detail, ms], i) => (
              <div
                key={i}
                className="mono"
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: 12,
                  padding: "4px 8px",
                  background: "var(--bg-subtle)",
                  borderRadius: 5,
                }}
              >
                <span>
                  {name}{" "}
                  {detail && <span style={{ color: "var(--text-3)" }}>{detail}</span>}
                </span>
                <span style={{ color: "var(--amber-text)" }}>{formatDuration(ms)}</span>
              </div>
            ))}
          </div>
        </div>
      )}

      {diagnosis.last_problem && (
        <div style={{ fontSize: 12, color: "var(--red-text)" }}>
          Last problem: {diagnosis.last_problem}
        </div>
      )}
    </div>
  );

  if (embedded) return content;
  return (
    <div className="modal-backdrop" onClick={onClose}>
      {content}
    </div>
  );
};

export const InspectorModal: React.FC<{
  title: string;
  text?: string;
  markdown?: boolean;
  imageUrl?: string;
  imageMeta?: string;
  onClose: () => void;
}> = ({ title, text, markdown = false, imageUrl, imageMeta, onClose }) => {
  const [showRaw, setShowRaw] = useState(false);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card"
        style={{ maxWidth: imageUrl ? 920 : 840, maxHeight: "86vh" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <h2
              className="modal-title mono"
              style={{
                fontSize: 13.5,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {title}
            </h2>
            {imageMeta && (
              <span className="badge badge-neutral mono">{imageMeta}</span>
            )}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {markdown && !imageUrl && (
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 24, padding: "0 8px", fontSize: 11.2 }}
                onClick={() => setShowRaw((v) => !v)}
              >
                {showRaw ? "Rendered" : "Raw"}
              </button>
            )}
            <button
              type="button"
              className="btn-ghost"
              style={{ width: 26, height: 26, padding: 0, flexShrink: 0 }}
              onClick={onClose}
            >
              <X size={15} />
            </button>
          </div>
        </div>
        {imageUrl ? (
          <div className="image-lightbox-wrap">
            <img src={imageUrl} alt={title} className="image-lightbox-img" />
          </div>
        ) : (
          <div
            className="tool-body"
            style={{
              maxHeight: "66vh",
              margin: 0,
              borderRadius: "var(--radius-sm)",
            }}
          >
            {markdown && !showRaw ? (
              <div className="tool-markdown-body">
                <Markdown content={text ?? ""} />
              </div>
            ) : (
              <pre className="tool-output-pre">{text ?? ""}</pre>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
