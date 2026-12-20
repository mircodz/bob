import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  Check,
  Code2,
  FileCode2,
  FolderGit2,
  Globe,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Save,
  Sparkles,
  Trash2,
} from "lucide-react";
import { SelectMenu } from "./SelectMenu";
import {
  api,
  type ConfigFileDto,
  type LspPresetDto,
  type LspServerViewDto,
  type LspSnapshotDto,
  type SaveLspServerInput,
} from "../api/tauri";

interface LspModalProps {
  workspace?: string | null;
  sessionId?: string | null;
}

type ModalMode =
  | { kind: "list" }
  | { kind: "form"; editing: LspServerViewDto | null }
  | { kind: "config"; path: string; title: string };

function lspStateLabel(server: LspServerViewDto): string {
  switch (server.state) {
    case "ready":
      return "ready";
    case "indexing":
      return server.progress !== null ? `indexing ${server.progress}%` : "indexing";
    case "starting":
      return "starting";
    case "failed":
      return "failed";
    default:
      return "not loaded";
  }
}

function parseExtensions(raw: string): string[] {
  return Array.from(
    new Set(
      raw
        .split(/[\s,;]+/)
        .map((ext) => ext.trim().replace(/^\.+/, "").toLowerCase())
        .filter(Boolean)
    )
  );
}

export const LspModal: React.FC<LspModalProps> = ({ workspace, sessionId }) => {
  const [snapshot, setSnapshot] = useState<LspSnapshotDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [mode, setMode] = useState<ModalMode>({ kind: "list" });

  // Add / Edit form state
  const [formName, setFormName] = useState("");
  const [formScope, setFormScope] = useState<"project" | "global">("project");
  const [formCommand, setFormCommand] = useState("");
  const [formArgsText, setFormArgsText] = useState("");
  const [formExtensions, setFormExtensions] = useState("");
  const [formRoot, setFormRoot] = useState(".");

  // Config file editor state
  const [configDto, setConfigDto] = useState<ConfigFileDto | null>(null);
  const [configDraft, setConfigDraft] = useState("");
  const [configLoading, setConfigLoading] = useState(false);
  const configReqIdRef = useRef(0);

  useEffect(() => {
    if (mode.kind !== "config") {
      configReqIdRef.current += 1;
    }
  }, [mode.kind]);

  const refresh = useCallback(async () => {
    try {
      const data = await api.listLspServers(workspace, sessionId);
      setSnapshot(data);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [workspace, sessionId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Live-update health states as servers transition starting -> indexing -> ready/failed
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    api
      .onLspStatus((ev) => {
        if (disposed) return;
        if (sessionId && ev.session_id !== sessionId) return;
        setSnapshot((prev) => {
          if (!prev) return prev;
          const byName = new Map(ev.servers.map((s) => [s.name, s]));
          return {
            ...prev,
            has_live_session: true,
            servers: prev.servers.map((server) => {
              const live = byName.get(server.name);
              if (!live) return server;
              return {
                ...server,
                state: live.state,
                progress: live.progress,
                message: live.message,
              };
            }),
          };
        });
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [sessionId]);

  useEffect(() => {
    if (mode.kind === "list") return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (document.querySelector(".select-menu-popover")) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      setError(null);
      setMode({ kind: "list" });
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [mode]);

  const openAddForm = (preset?: LspPresetDto) => {
    setError(null);
    setNotice(null);
    setFormName(preset?.name ?? "");
    setFormScope(snapshot?.project_config_path ? "project" : "global");
    setFormCommand(preset?.command ?? "");
    setFormArgsText(preset ? preset.args.join("\n") : "");
    setFormExtensions(preset ? preset.extensions.join(", ") : "");
    setFormRoot(preset?.root ?? ".");
    setMode({ kind: "form", editing: null });
  };

  const openEditForm = (server: LspServerViewDto) => {
    setError(null);
    setNotice(null);
    setFormName(server.name);
    setFormScope(server.scope === "global" ? "global" : "project");
    setFormCommand(server.command);
    setFormArgsText(server.args.join("\n"));
    setFormExtensions(server.extensions.join(", "));
    setFormRoot(server.root || ".");
    setMode({ kind: "form", editing: server });
  };

  const openConfigEditor = async (path: string, title: string) => {
    const reqId = ++configReqIdRef.current;
    setError(null);
    setNotice(null);
    setMode({ kind: "config", path, title });
    setConfigLoading(true);
    setConfigDto(null);
    setConfigDraft("");
    try {
      const dto = await api.readConfigFile(path, workspace);
      if (configReqIdRef.current !== reqId) return;
      setConfigDto(dto);
      setConfigDraft(dto.content);
    } catch (err) {
      if (configReqIdRef.current !== reqId) return;
      setError(String(err));
    } finally {
      if (configReqIdRef.current === reqId) {
        setConfigLoading(false);
      }
    }
  };

  const handleQuickAddPreset = async (preset: LspPresetDto) => {
    if (!preset.command_available || preset.note) {
      openAddForm(preset);
      return;
    }
    setError(null);
    setNotice(null);
    setBusy(`preset:${preset.name}`);
    try {
      const payload: SaveLspServerInput = {
        name: preset.name,
        previous_name: null,
        scope: snapshot?.project_config_path ? "project" : "global",
        command: preset.command,
        args: preset.args,
        extensions: preset.extensions,
        root: preset.root || ".",
      };
      const updated = await api.saveLspServer(payload, workspace, sessionId);
      setSnapshot(updated);
      setNotice(
        updated.has_live_session
          ? `Added "${preset.name}" and started in live sessions.`
          : `Added "${preset.name}" to configuration.`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleSaveServer = async (e: React.FormEvent) => {
    e.preventDefault();
    if (mode.kind !== "form") return;
    setError(null);
    setNotice(null);
    const trimmedName = formName.trim();
    if (!trimmedName) {
      setError("Server name is required.");
      return;
    }
    const extensions = parseExtensions(formExtensions);
    if (extensions.length === 0) {
      setError("Provide at least one file extension (e.g. rs, ts, py).");
      return;
    }
    const args = formArgsText
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);

    const payload: SaveLspServerInput = {
      name: trimmedName,
      previous_name: mode.editing ? mode.editing.name : null,
      scope: formScope,
      command: formCommand.trim(),
      args,
      extensions,
      root: formRoot.trim() || ".",
    };

    setBusy("save");
    try {
      const updated = await api.saveLspServer(payload, workspace, sessionId);
      setSnapshot(updated);
      setMode({ kind: "list" });
      setNotice(
        updated.has_live_session
          ? `Saved "${trimmedName}" and hot-reloaded live sessions.`
          : `Saved "${trimmedName}".`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleRemove = async (server: LspServerViewDto) => {
    setError(null);
    setNotice(null);
    setBusy(`remove:${server.name}`);
    try {
      const updated = await api.removeLspServer(
        server.name,
        server.scope,
        workspace,
        sessionId
      );
      setSnapshot(updated);
      setNotice(
        updated.has_live_session
          ? `Removed "${server.name}" and updated live sessions.`
          : `Removed "${server.name}".`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleReload = async (serverName?: string) => {
    setError(null);
    setNotice(null);
    setBusy(serverName ? `reload:${serverName}` : "reload:all");
    try {
      const updated = await api.reloadLspServers(
        serverName ?? null,
        workspace,
        sessionId
      );
      setSnapshot(updated);
      setNotice(
        serverName
          ? `Restarted "${serverName}".`
          : "Restarted all configured language servers."
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleSaveConfigFile = async () => {
    if (mode.kind !== "config") return;
    setError(null);
    setNotice(null);
    setBusy("save-config");
    try {
      const res = await api.writeConfigFile(
        mode.path,
        configDraft,
        workspace,
        null,
        sessionId
      );
      setConfigDto(res.file);
      if (res.lsp) {
        setSnapshot(res.lsp);
      }
      setNotice(
        res.lsp
          ? `Saved ${res.file.resolved_path} and hot-reloaded language servers.`
          : `Saved ${res.file.resolved_path}.`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const unconfiguredPresets = (snapshot?.presets ?? [])
    .filter((p) => !p.already_configured)
    .sort((a, b) => {
      if (a.detected_in_workspace !== b.detected_in_workspace) {
        return a.detected_in_workspace ? -1 : 1;
      }
      if (a.command_available !== b.command_available) {
        return a.command_available ? -1 : 1;
      }
      return a.label.localeCompare(b.label);
    });

  return (
    <div className="settings-panel-stack mcp-embedded">
      <div className="mcp-modal-head">
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
          {mode.kind !== "list" && (
            <button
              type="button"
              className="btn-ghost"
              style={{ width: 26, height: 26, padding: 0 }}
              onClick={() => {
                setError(null);
                setMode({ kind: "list" });
              }}
              title="Back to language servers"
            >
              <ArrowLeft size={14} />
            </button>
          )}
          <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Code2 size={15} color="var(--accent)" />
            {mode.kind === "list"
              ? "Language Servers (LSP)"
              : mode.kind === "form"
                ? mode.editing
                  ? `Edit "${mode.editing.name}"`
                  : "Add Language Server"
                : mode.title}
          </h2>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          {mode.kind === "list" && (
            <>
              <button
                type="button"
                className="btn-secondary"
                style={{ height: 27, fontSize: 12 }}
                disabled={busy !== null || (snapshot?.servers.length ?? 0) === 0}
                onClick={() => void handleReload()}
                title="Restart all configured language servers"
              >
                {busy === "reload:all" ? (
                  <Loader2 size={12} className="spin" />
                ) : (
                  <RefreshCw size={12} />
                )}
                Reload All
              </button>
              <button
                type="button"
                className="btn-primary"
                style={{ height: 27, fontSize: 12 }}
                disabled={busy !== null}
                onClick={() => openAddForm()}
              >
                <Plus size={13} />
                Add Server
              </button>
            </>
          )}
        </div>
      </div>

      {error && (
        <div
          className="banner-strip"
          style={{
            borderRadius: "var(--radius-sm)",
            background: "var(--red-bg)",
            color: "var(--red-text)",
          }}
        >
          {error}
        </div>
      )}

      {notice && (
        <div
          className="banner-strip"
          style={{
            borderRadius: "var(--radius-sm)",
            background: "var(--green-bg)",
            color: "var(--green-text)",
            display: "flex",
            alignItems: "center",
            gap: 7,
          }}
        >
          <Check size={14} />
          <span>{notice}</span>
        </div>
      )}

      {mode.kind === "list" && (
        <>
          <p className="mcp-subtext">
            Configure Language Servers for definitions, references, hover, rename, code actions, and
            on-demand diagnostics. Changes save to config and hot-reload into open sessions.
          </p>

          {loading || !snapshot ? (
            <div className="mcp-loading">
              <Loader2 size={15} className="spin" />
              <span>Loading language servers…</span>
            </div>
          ) : snapshot.servers.length === 0 ? (
            <div className="mcp-empty">
              <Code2 size={20} color="var(--text-3)" />
              <div style={{ fontWeight: 600, color: "var(--text)" }}>
                No language servers configured
              </div>
              <div style={{ fontSize: 12.5, color: "var(--text-3)", maxWidth: 380 }}>
                Add a preset below or configure any LSP server manually to enable semantic code
                intelligence in this workspace.
              </div>
            </div>
          ) : (
            <div className="mcp-list">
              {snapshot.servers.map((server) => {
                const rowBusy =
                  busy === `reload:${server.name}` || busy === `remove:${server.name}`;
                return (
                  <div key={server.name} className="mcp-card">
                    <div className="mcp-card-top">
                      <div className="mcp-card-title-group">
                        <span
                          className={`mcp-status-dot ${server.state}`}
                          title={`Status: ${lspStateLabel(server)}`}
                        />
                        <span className="mcp-server-name">{server.name}</span>
                        <span className="mcp-pill mono">{lspStateLabel(server)}</span>
                        <span className="mcp-pill">{server.scope}</span>
                        {!server.command_available && (
                          <span
                            className="mcp-pill lsp-pill-warn"
                            title={`Executable "${server.command}" was not found on PATH`}
                          >
                            <AlertTriangle size={10} />
                            not on PATH
                          </span>
                        )}
                      </div>

                      <div className="mcp-card-actions">
                        <button
                          type="button"
                          className="btn-ghost mcp-icon-btn"
                          disabled={busy !== null}
                          onClick={() => openEditForm(server)}
                          title="Edit language server"
                        >
                          <Pencil size={13} />
                        </button>
                        <button
                          type="button"
                          className="btn-ghost mcp-icon-btn"
                          disabled={busy !== null}
                          onClick={() => void handleReload(server.name)}
                          title="Restart this language server"
                        >
                          {busy === `reload:${server.name}` ? (
                            <Loader2 size={13} className="spin" />
                          ) : (
                            <RefreshCw size={13} />
                          )}
                        </button>
                        <button
                          type="button"
                          className="btn-ghost mcp-icon-btn danger"
                          disabled={busy !== null || rowBusy}
                          onClick={() => void handleRemove(server)}
                          title="Remove language server"
                        >
                          <Trash2 size={13} />
                        </button>
                      </div>
                    </div>

                    <div className="mcp-card-detail mono">
                      {[server.command, ...server.args].join(" ")}
                    </div>

                    <div className="lsp-card-exts">
                      {server.extensions.map((ext) => (
                        <span key={ext} className="mcp-tool-chip mono">
                          .{ext}
                        </span>
                      ))}
                      {server.root && server.root !== "." && (
                        <span className="mcp-card-meta mono" style={{ marginLeft: 4 }}>
                          root: {server.root}
                        </span>
                      )}
                    </div>

                    {server.message && (
                      <div
                        className={`mcp-card-msg ${server.state === "failed" ? "error" : ""}`}
                      >
                        {server.message}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {unconfiguredPresets.length > 0 && (
            <div className="lsp-presets-section">
              <div className="lsp-presets-heading">
                <Sparkles size={12} color="var(--accent)" />
                <span>Quick-Add Presets</span>
              </div>
              <div className="lsp-presets-grid">
                {unconfiguredPresets.map((preset) => {
                  const isAdding = busy === `preset:${preset.name}`;
                  return (
                    <div
                      key={preset.name}
                      className={`lsp-preset-card ${preset.detected_in_workspace ? "detected" : ""}`}
                    >
                      <div className="lsp-preset-info">
                        <div className="lsp-preset-title-row">
                          <span className="lsp-preset-label">{preset.label}</span>
                          {preset.detected_in_workspace && (
                            <span className="mcp-pill lsp-pill-accent">detected</span>
                          )}
                          {!preset.command_available && (
                            <span className="mcp-pill">not installed</span>
                          )}
                        </div>
                        <div className="lsp-preset-meta mono">
                          {[preset.command, ...preset.args].join(" ")} ·{" "}
                          {preset.extensions.map((e) => `.${e}`).join(" ")}
                        </div>
                        {preset.note && (
                          <div className="lsp-preset-meta">{preset.note}</div>
                        )}
                      </div>
                      <button
                        type="button"
                        className={preset.detected_in_workspace && preset.command_available && !preset.note ? "btn-primary" : "btn-secondary"}
                        style={{ height: 25, fontSize: 11.5, padding: "0 9px", flexShrink: 0 }}
                        disabled={busy !== null}
                        onClick={() => void handleQuickAddPreset(preset)}
                        title={
                          preset.command_available && !preset.note
                            ? `Add ${preset.label} (${[preset.command, ...preset.args].join(" ")}) and start immediately`
                            : `Customize ${preset.label} command/arguments before saving`
                        }
                      >
                        {isAdding ? (
                          <Loader2 size={11} className="spin" />
                        ) : (
                          <Plus size={11} />
                        )}
                        {preset.command_available && !preset.note ? "Add" : "Configure"}
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {snapshot && (
            <div className="mcp-footer-configs">
              {snapshot.project_config_path && (
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 26, fontSize: 12 }}
                  onClick={() =>
                    void openConfigEditor(
                      snapshot.project_config_path!,
                      "Workspace .bob.config.toml"
                    )
                  }
                >
                  <FileCode2 size={12} />
                  Edit .bob.config.toml
                </button>
              )}
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 26, fontSize: 12 }}
                onClick={() =>
                  void openConfigEditor(
                    snapshot.global_config_path,
                    "Global bob config.toml"
                  )
                }
              >
                <FileCode2 size={12} />
                Edit ~/.bob/config.toml
              </button>
            </div>
          )}
        </>
      )}

      {mode.kind === "form" && (
        <form className="mcp-form" onSubmit={handleSaveServer}>
          <div className="mcp-form-grid-2">
            <label className="mcp-field">
              <span>Server name</span>
              <input
                type="text"
                className="mcp-input mono"
                placeholder="e.g. rust, ts, python"
                value={formName}
                onChange={(e) => setFormName(e.target.value)}
                required
              />
            </label>

            <div className="mcp-field">
              <span>Scope</span>
              <SelectMenu<"project" | "global">
                value={formScope}
                onChange={setFormScope}
                ariaLabel="Scope"
                options={[
                  ...(snapshot?.project_config_path
                    ? [
                        {
                          value: "project" as const,
                          label: "Workspace",
                          badge: ".bob.config.toml",
                          description: "Applies to this repository (recommended)",
                          icon: <FolderGit2 size={13} />,
                        },
                      ]
                    : []),
                  {
                    value: "global",
                    label: "Global",
                    badge: "~/.bob/config.toml",
                    description: "Shared across all workspaces",
                    icon: <Globe size={13} />,
                  },
                ]}
              />
            </div>
          </div>

          <div className="mcp-form-grid-2">
            <label className="mcp-field">
              <span>Command</span>
              <input
                type="text"
                className="mcp-input mono"
                placeholder="e.g. rust-analyzer, gopls, pyright-langserver"
                value={formCommand}
                onChange={(e) => setFormCommand(e.target.value)}
                required
              />
            </label>

            <label className="mcp-field">
              <span>Root directory</span>
              <input
                type="text"
                className="mcp-input mono"
                placeholder="."
                value={formRoot}
                onChange={(e) => setFormRoot(e.target.value)}
              />
            </label>
          </div>

          <label className="mcp-field">
            <span>File extensions (comma-separated, without dots)</span>
            <input
              type="text"
              className="mcp-input mono"
              placeholder="e.g. rs  or  ts, tsx, js, jsx"
              value={formExtensions}
              onChange={(e) => setFormExtensions(e.target.value)}
              required
            />
          </label>

          <label className="mcp-field">
            <span>Arguments (one per line, optional)</span>
            <textarea
              rows={3}
              className="mcp-textarea mono"
              placeholder={"--stdio\n-s\nMySolution.sln"}
              value={formArgsText}
              onChange={(e) => setFormArgsText(e.target.value)}
            />
          </label>

          <div className="mcp-form-actions">
            <button
              type="button"
              className="btn-secondary"
              disabled={busy !== null}
              onClick={() => {
                setError(null);
                setMode({ kind: "list" });
              }}
            >
              Cancel
            </button>
            <button type="submit" className="btn-primary" disabled={busy !== null}>
              {busy === "save" ? <Loader2 size={13} className="spin" /> : <Save size={13} />}
              {mode.editing ? "Save & Restart" : "Add & Start"}
            </button>
          </div>
        </form>
      )}

      {mode.kind === "config" && (
        <div className="mcp-config-editor">
          {configLoading ? (
            <div className="mcp-loading">
              <Loader2 size={15} className="spin" />
              <span>Loading file…</span>
            </div>
          ) : (
            <>
              <div className="mcp-config-path mono">
                {configDto?.resolved_path ?? mode.path}
                {configDto && !configDto.exists && (
                  <span className="mcp-pill" style={{ marginLeft: 8 }}>
                    new file
                  </span>
                )}
              </div>
              <textarea
                className="mcp-config-textarea mono"
                rows={16}
                spellCheck={false}
                value={configDraft}
                onChange={(e) => setConfigDraft(e.target.value)}
                placeholder="[[lsp_servers]]&#10;name = &quot;rust&quot;&#10;command = &quot;rust-analyzer&quot;&#10;extensions = [&quot;rs&quot;]"
              />
              <div className="mcp-form-actions">
                <button
                  type="button"
                  className="btn-secondary"
                  disabled={busy !== null}
                  onClick={() => {
                    setError(null);
                    setMode({ kind: "list" });
                  }}
                >
                  Back
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  disabled={busy !== null}
                  onClick={() => void handleSaveConfigFile()}
                >
                  {busy === "save-config" ? (
                    <Loader2 size={13} className="spin" />
                  ) : (
                    <Save size={13} />
                  )}
                  Save & Hot-Reload
                </button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
};
