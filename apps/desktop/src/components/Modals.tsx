import React, { useState } from "react";
import { FolderOpen, Plus, X } from "lucide-react";
import { api } from "../api/tauri";
import type { ReasoningEffort } from "../types/bob";
import { workspaceName } from "../utils/format";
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
