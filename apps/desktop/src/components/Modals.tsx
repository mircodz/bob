import React, { useEffect, useRef, useState } from "react";
import { ArrowUp, Folder, FolderGit2, FolderOpen, Home, Loader2, Pencil, Plus, Server, Trash2, X } from "lucide-react";
import { api, type HostDirListingDto } from "../api/tauri";
import type { ReasoningEffort } from "../types/bob";
import { workspaceName } from "../utils/format";
import { Markdown } from "./Markdown";
import { SelectMenu } from "./SelectMenu";

export const NewSessionModal: React.FC<{
  hostId?: string;
  hostName?: string;
  defaultWorkspace: string;
  recentWorkspaces: string[];
  onClose: () => void;
  onCreate: (workspace: string, reasoning?: ReasoningEffort) => Promise<void>;
}> = ({ hostId = "local", hostName, defaultWorkspace, recentWorkspaces, onClose, onCreate }) => {
  const isRemote = hostId !== "local";
  const [workspace, setWorkspace] = useState(defaultWorkspace);
  const [reasoning, setReasoning] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [browserOpen, setBrowserOpen] = useState(false);
  const [listing, setListing] = useState<HostDirListingDto | null>(null);
  const [browsing, setBrowsing] = useState(false);

  const loadRemoteDir = async (targetPath?: string | null) => {
    setBrowsing(true);
    setError(null);
    try {
      const res = await api.listHostDirectories(targetPath ?? null, hostId);
      setListing(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setBrowsing(false);
    }
  };

  const pick = async () => {
    if (isRemote) {
      if (browserOpen) {
        setBrowserOpen(false);
        return;
      }
      setBrowserOpen(true);
      await loadRemoteDir(workspace.trim() || null);
      return;
    }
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
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <h2 className="modal-title">New Session</h2>
            {isRemote && (
              <span className="badge badge-accent mono" style={{ gap: 4 }}>
                <Server size={11} />
                {hostName || hostId}
              </span>
            )}
          </div>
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
          <label className="field-label">
            {isRemote ? `Remote workspace directory (${hostName || "remote"})` : "Workspace directory"}
          </label>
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

        {isRemote && browserOpen && (
          <div className="remote-dir-browser">
            <div className="remote-dir-bar">
              {listing?.home && (
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ width: 24, height: 24, padding: 0 }}
                  title="Home directory"
                  onClick={() => void loadRemoteDir(listing.home)}
                >
                  <Home size={13} />
                </button>
              )}
              {listing?.parent && (
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ width: 24, height: 24, padding: 0 }}
                  title="Parent directory"
                  onClick={() => void loadRemoteDir(listing.parent)}
                >
                  <ArrowUp size={13} />
                </button>
              )}
              <span className="remote-dir-path mono" title={listing?.path || ""}>
                {listing?.path || "Loading…"}
              </span>
              {listing?.path && (
                <button
                  type="button"
                  className="btn-secondary"
                  style={{ height: 24, padding: "0 8px", fontSize: 11.2 }}
                  onClick={() => {
                    setWorkspace(listing.path);
                    setBrowserOpen(false);
                  }}
                >
                  Use folder
                </button>
              )}
            </div>
            {browsing ? (
              <div style={{ display: "flex", alignItems: "center", gap: 6, padding: "8px 4px", fontSize: 12, color: "var(--text-3)" }}>
                <Loader2 size={13} className="spin" />
                Loading remote directories…
              </div>
            ) : (
              <div className="remote-dir-list">
                {(listing?.entries ?? []).length === 0 ? (
                  <div style={{ padding: "8px 6px", fontSize: 11.8, color: "var(--text-3)" }}>
                    No subdirectories
                  </div>
                ) : (
                  (listing?.entries ?? []).map((entry) => (
                    <button
                      key={entry.path}
                      type="button"
                      className="remote-dir-row"
                      onClick={() => {
                        setWorkspace(entry.path);
                        void loadRemoteDir(entry.path);
                      }}
                    >
                      {entry.is_git_repo ? (
                        <FolderGit2 size={13} color="var(--accent)" />
                      ) : (
                        <Folder size={13} color="var(--text-3)" />
                      )}
                      <span className="mono" style={{ fontSize: 11.8, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {entry.name}
                      </span>
                    </button>
                  ))
                )}
              </div>
            )}
          </div>
        )}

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

export const DeleteSessionModal: React.FC<{
  title: string;
  onClose: () => void;
  onConfirm: () => Promise<void>;
}> = ({ title, onClose, onConfirm }) => {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [busy, onClose]);

  const handleDelete = async () => {
    setBusy(true);
    setError(null);
    try {
      await onConfirm();
      onClose();
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => !busy && onClose()}>
      <div
        className="modal-card"
        style={{ maxWidth: 420 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Trash2 size={15} color="var(--red-text)" />
            Delete session?
          </h2>
          <button
            type="button"
            className="btn-ghost"
            style={{ width: 26, height: 26, padding: 0 }}
            disabled={busy}
            onClick={onClose}
            aria-label="Close"
          >
            <X size={14} />
          </button>
        </div>

        <p style={{ margin: "10px 0 0", fontSize: 12.8, color: "var(--text-2)", lineHeight: 1.5 }}>
          Permanently delete{" "}
          <strong style={{ color: "var(--text)" }}>{title || "Untitled session"}</strong>{" "}
          and its conversation history? This cannot be undone.
        </p>

        {error && (
          <div className="banner-error" style={{ marginTop: 12, marginBottom: 0 }}>
            <span>{error}</span>
          </div>
        )}

        <div className="modal-actions" style={{ marginTop: 16 }}>
          <button
            type="button"
            className="btn-secondary"
            disabled={busy}
            onClick={onClose}
          >
            Cancel
          </button>
          <button
            type="button"
            className="btn-danger"
            disabled={busy}
            onClick={() => void handleDelete()}
          >
            {busy ? <Loader2 size={13} className="spin" /> : <Trash2 size={13} />}
            {busy ? "Deleting…" : "Delete"}
          </button>
        </div>
      </div>
    </div>
  );
};

export const RenameSessionModal: React.FC<{
  initialTitle: string;
  onClose: () => void;
  onConfirm: (title: string) => Promise<void>;
}> = ({ initialTitle, onClose, onConfirm }) => {
  const [title, setTitle] = useState(initialTitle);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [busy, onClose]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = title.trim();
    if (!cleaned) {
      setError("Session title cannot be empty.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onConfirm(cleaned);
      onClose();
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => !busy && onClose()}>
      <form
        className="modal-card"
        style={{ maxWidth: 420 }}
        onClick={(e) => e.stopPropagation()}
        onSubmit={(e) => void submit(e)}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Pencil size={14} color="var(--text-2)" />
            Rename session
          </h2>
          <button
            type="button"
            className="btn-ghost"
            style={{ width: 26, height: 26, padding: 0 }}
            disabled={busy}
            onClick={onClose}
            aria-label="Close"
          >
            <X size={14} />
          </button>
        </div>

        <input
          ref={inputRef}
          type="text"
          className="text-input"
          style={{ marginTop: 12, width: "100%" }}
          maxLength={120}
          placeholder="Session title"
          value={title}
          disabled={busy}
          onChange={(e) => setTitle(e.target.value)}
        />

        {error && (
          <div className="banner-error" style={{ marginTop: 10, marginBottom: 0 }}>
            <span>{error}</span>
          </div>
        )}

        <div className="modal-actions" style={{ marginTop: 16 }}>
          <button
            type="button"
            className="btn-secondary"
            disabled={busy}
            onClick={onClose}
          >
            Cancel
          </button>
          <button
            type="submit"
            className="btn-primary"
            disabled={busy || !title.trim()}
          >
            {busy && <Loader2 size={13} className="spin" />}
            {busy ? "Saving…" : "Save"}
          </button>
        </div>
      </form>
    </div>
  );
};
