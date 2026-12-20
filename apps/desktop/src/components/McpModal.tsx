import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  ChevronDown,
  ChevronRight,
  FileCode2,
  FolderGit2,
  Globe,
  Loader2,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  Save,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { SelectMenu } from "./SelectMenu";
import {
  api,
  type ConfigFileDto,
  type McpOAuthConfigDto,
  type McpPresetDto,
  type McpServerViewDto,
  type McpSnapshotDto,
  type SaveMcpServerInput,
} from "../api/tauri";

interface McpModalProps {
  workspace?: string | null;
  sessionId?: string | null;
}

interface EnvRow {
  id: number;
  key: string;
  value: string;
}

type ModalMode =
  | { kind: "list" }
  | { kind: "form"; editing: McpServerViewDto | null }
  | {
      kind: "config";
      path: string;
      title: string;
      reloadServer: string | null;
      returnTo?: { kind: "form"; editing: McpServerViewDto | null };
    };

let nextEnvRowId = 1;

function makeEnvRows(env?: Record<string, string>): EnvRow[] {
  const entries = Object.entries(env ?? {});
  if (entries.length === 0) return [];
  return entries
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([key, value]) => ({ id: nextEnvRowId++, key, value }));
}

function statusDotClass(state: McpServerViewDto["state"]): string {
  switch (state) {
    case "ready":
      return "ready";
    case "failed":
      return "failed";
    case "disconnected":
      return "disconnected";
    default:
      return "not_loaded";
  }
}

export const McpModal: React.FC<McpModalProps> = ({
  workspace,
  sessionId,
}) => {
  const [snapshot, setSnapshot] = useState<McpSnapshotDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [mode, setMode] = useState<ModalMode>({ kind: "list" });
  const [expandedTools, setExpandedTools] = useState<Set<string>>(() => new Set());

  // Add/Edit form state
  const [formName, setFormName] = useState("");
  const [formScope, setFormScope] = useState<"global" | "project">("global");
  const [formTransport, setFormTransport] = useState<"stdio" | "http">("stdio");
  const [formCommand, setFormCommand] = useState("");
  const [formArgsText, setFormArgsText] = useState("");
  const [formEnvRows, setFormEnvRows] = useState<EnvRow[]>([]);
  const [formUrl, setFormUrl] = useState("");
  const [formBearerToken, setFormBearerToken] = useState("");
  const [formClearAuth, setFormClearAuth] = useState(false);
  const [formConfigFile, setFormConfigFile] = useState("");
  const [formOauthOpen, setFormOauthOpen] = useState(false);
  const [formOauthAuthUrl, setFormOauthAuthUrl] = useState("");
  const [formOauthTokenUrl, setFormOauthTokenUrl] = useState("");
  const [formOauthClientId, setFormOauthClientId] = useState("");
  const [formOauthScope, setFormOauthScope] = useState("");
  const [formOauthPort, setFormOauthPort] = useState("54546");

  // Generic config file editor state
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
      const data = await api.listMcpServers(workspace, sessionId);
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

  // Intercept Escape while editing a config file or server form so it steps
  // back to the previous sub-view instead of dismissing SettingsModal.
  useEffect(() => {
    if (mode.kind === "list") return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (document.querySelector(".select-menu-popover")) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      setError(null);
      setMode(
        mode.kind === "config" && mode.returnTo
          ? mode.returnTo
          : { kind: "list" }
      );
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [mode]);

  const openAddForm = (preset?: McpPresetDto) => {
    setError(null);
    setNotice(null);
    setFormName(preset?.name ?? "");
    setFormScope("global");
    setFormTransport(preset?.transport ?? "stdio");
    setFormCommand(preset?.command ?? "");
    setFormArgsText(preset ? preset.args.join("\n") : "");
    setFormEnvRows([]);
    setFormUrl(preset?.url ?? "");
    setFormBearerToken("");
    setFormClearAuth(false);
    setFormConfigFile("");
    setFormOauthOpen(false);
    setFormOauthAuthUrl("");
    setFormOauthTokenUrl("");
    setFormOauthClientId("");
    setFormOauthScope("");
    setFormOauthPort("54546");
    setMode({ kind: "form", editing: null });
  };

  const handleQuickAddPreset = async (preset: McpPresetDto) => {
    if (!preset.command_available || preset.requires_setup) {
      openAddForm(preset);
      return;
    }
    setError(null);
    setNotice(null);
    setBusy(`preset:${preset.name}`);
    try {
      const payload: SaveMcpServerInput = {
        name: preset.name,
        previous_name: null,
        scope: "global",
        transport: preset.transport,
        command: preset.transport === "stdio" ? preset.command : "",
        args: preset.transport === "stdio" ? preset.args : [],
        env: {},
        url: preset.transport === "http" ? preset.url : null,
        oauth: null,
        config_file: null,
        bearer_token: null,
        clear_auth: false,
      };
      const updated = await api.saveMcpServer(payload, workspace, sessionId);
      setSnapshot(updated);
      setNotice(
        updated.has_live_session
          ? `Added "${preset.name}" and hot-reloaded live sessions.`
          : `Added "${preset.name}" to configuration.`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const openEditForm = (server: McpServerViewDto) => {
    setError(null);
    setNotice(null);
    setFormName(server.name);
    setFormScope(server.scope === "global" ? "global" : "project");
    setFormTransport(server.transport);
    setFormCommand(server.command);
    setFormArgsText(server.args.join("\n"));
    setFormEnvRows(makeEnvRows(server.env));
    setFormUrl(server.url ?? "");
    setFormBearerToken("");
    setFormClearAuth(false);
    setFormConfigFile(server.config_file ?? "");
    const hasOauth = Boolean(server.oauth);
    setFormOauthOpen(hasOauth);
    setFormOauthAuthUrl(server.oauth?.authorize_url ?? "");
    setFormOauthTokenUrl(server.oauth?.token_url ?? "");
    setFormOauthClientId(server.oauth?.client_id ?? "");
    setFormOauthScope(server.oauth?.scope ?? "");
    setFormOauthPort(String(server.oauth?.callback_port ?? 54546));
    setMode({ kind: "form", editing: server });
  };

  const openConfigEditor = async (
    path: string,
    title: string,
    reloadServer: string | null,
    returnTo?: { kind: "form"; editing: McpServerViewDto | null }
  ) => {
    const reqId = ++configReqIdRef.current;
    setError(null);
    setNotice(null);
    setMode({ kind: "config", path, title, reloadServer, returnTo });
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
    const env: Record<string, string> = {};
    for (const row of formEnvRows) {
      const k = row.key.trim();
      if (k) env[k] = row.value;
    }
    const args = formArgsText
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);

    let oauth: McpOAuthConfigDto | null = null;
    if (
      formTransport === "http" &&
      formOauthOpen &&
      (formOauthAuthUrl.trim() || formOauthTokenUrl.trim() || formOauthClientId.trim())
    ) {
      const port = Number.parseInt(formOauthPort, 10);
      if (!formOauthAuthUrl.trim() || !formOauthTokenUrl.trim() || !formOauthClientId.trim()) {
        setError("OAuth requires authorize URL, token URL, and client ID.");
        return;
      }
      if (!Number.isFinite(port) || port < 1 || port > 65535) {
        setError("OAuth callback port must be between 1 and 65535.");
        return;
      }
      oauth = {
        authorize_url: formOauthAuthUrl.trim(),
        token_url: formOauthTokenUrl.trim(),
        client_id: formOauthClientId.trim(),
        scope: formOauthScope.trim(),
        callback_port: port,
      };
    }

    const payload: SaveMcpServerInput = {
      name: trimmedName,
      previous_name: mode.editing ? mode.editing.name : null,
      scope: formScope,
      transport: formTransport,
      command: formTransport === "stdio" ? formCommand.trim() : "",
      args: formTransport === "stdio" ? args : [],
      env: formTransport === "stdio" ? env : {},
      url: formTransport === "http" ? formUrl.trim() : null,
      oauth,
      config_file: formConfigFile.trim() || null,
      bearer_token:
        formTransport === "http" && formBearerToken.trim()
          ? formBearerToken.trim()
          : null,
      clear_auth: formTransport === "http" ? formClearAuth : false,
    };

    setBusy("save");
    try {
      const updated = await api.saveMcpServer(payload, workspace, sessionId);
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

  const handleRemove = async (server: McpServerViewDto) => {
    setError(null);
    setNotice(null);
    setBusy(`remove:${server.name}`);
    try {
      const updated = await api.removeMcpServer(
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
      const updated = await api.reloadMcpServers(
        serverName ?? null,
        workspace,
        sessionId
      );
      setSnapshot(updated);
      setNotice(
        serverName
          ? `Hot-reloaded "${serverName}".`
          : "Hot-reloaded all configured MCP servers."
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
        mode.reloadServer,
        sessionId
      );
      setConfigDto(res.file);
      if (res.mcp) {
        setSnapshot(res.mcp);
      }
      setNotice(
        mode.reloadServer
          ? `Saved ${res.file.resolved_path} and hot-reloaded "${mode.reloadServer}".`
          : res.mcp
            ? `Saved ${res.file.resolved_path} and hot-reloaded MCP servers.`
            : `Saved ${res.file.resolved_path}.`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const toggleToolsList = (name: string) => {
    setExpandedTools((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  return (
    <div className="settings-panel-stack mcp-embedded">
        {/* Header */}
        <div className="mcp-modal-head">
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            {mode.kind !== "list" && (
              <button
                type="button"
                className="btn-ghost"
                style={{ width: 26, height: 26, padding: 0 }}
                onClick={() => {
                  setError(null);
                  setMode(
                    mode.kind === "config" && mode.returnTo
                      ? mode.returnTo
                      : { kind: "list" }
                  );
                }}
                title={
                  mode.kind === "config" && mode.returnTo
                    ? "Back to server form"
                    : "Back to servers"
                }
              >
                <ArrowLeft size={14} />
              </button>
            )}
            <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Plug size={15} color="var(--accent)" />
              {mode.kind === "list"
                ? "MCP Servers & Config"
                : mode.kind === "form"
                  ? mode.editing
                    ? `Edit "${mode.editing.name}"`
                    : "Add MCP Server"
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
                  disabled={busy !== null}
                  onClick={() => void handleReload()}
                  title="Reconnect and rediscover tools for all configured MCP servers"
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

        {/* List Mode */}
        {mode.kind === "list" && (
          <>
            <p className="mcp-subtext">
              Add, edit, or reload MCP servers dynamically — changes persist to config and
              hot-reload into open sessions without restarting.
            </p>

            {loading || !snapshot ? (
              <div className="mcp-loading">
                <Loader2 size={15} className="spin" />
                <span>Loading MCP servers…</span>
              </div>
            ) : snapshot.servers.length === 0 ? (
              <div className="mcp-empty">
                <Plug size={20} color="var(--text-3)" />
                <div style={{ fontWeight: 600, color: "var(--text)" }}>
                  No MCP servers configured
                </div>
                <div style={{ fontSize: 12.5, color: "var(--text-3)", maxWidth: 360 }}>
                  Add any stdio or HTTP MCP server and its tools become available immediately on
                  the next turn.
                </div>
              </div>
            ) : (
              <div className="mcp-list">
                {snapshot.servers.map((server) => {
                  const toolsExpanded = expandedTools.has(server.name);
                  const rowBusy =
                    busy === `reload:${server.name}` || busy === `remove:${server.name}`;
                  return (
                    <div key={server.name} className="mcp-card">
                      <div className="mcp-card-top">
                        <div className="mcp-card-title-group">
                          <span
                            className={`mcp-status-dot ${statusDotClass(server.state)}`}
                            title={`Status: ${server.state}`}
                          />
                          <span className="mcp-server-name">{server.name}</span>
                          <span className="mcp-pill mono">{server.transport}</span>
                          <span className="mcp-pill">{server.scope}</span>
                          {server.tools > 0 && (
                            <button
                              type="button"
                              className="mcp-tools-toggle mono"
                              onClick={() => toggleToolsList(server.name)}
                              title="Show discovered tools"
                            >
                              {toolsExpanded ? (
                                <ChevronDown size={11} />
                              ) : (
                                <ChevronRight size={11} />
                              )}
                              {server.tools} {server.tools === 1 ? "tool" : "tools"}
                            </button>
                          )}
                        </div>

                        <div className="mcp-card-actions">
                          {server.config_file && (
                            <button
                              type="button"
                              className="btn-secondary mcp-action-btn"
                              disabled={busy !== null}
                              onClick={() =>
                                void openConfigEditor(
                                  server.config_file!,
                                  `${server.name} config`,
                                  server.name
                                )
                              }
                              title={`Edit ${server.config_file}`}
                            >
                              <FileCode2 size={12} />
                              Config
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn-ghost mcp-icon-btn"
                            disabled={busy !== null}
                            onClick={() => openEditForm(server)}
                            title="Edit server settings"
                          >
                            <Pencil size={13} />
                          </button>
                          <button
                            type="button"
                            className="btn-ghost mcp-icon-btn"
                            disabled={busy !== null}
                            onClick={() => void handleReload(server.name)}
                            title="Hot-reload this server"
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
                            title="Remove server"
                          >
                            <Trash2 size={13} />
                          </button>
                        </div>
                      </div>

                      <div className="mcp-card-detail mono">
                        {server.transport === "http"
                          ? server.url
                          : [server.command, ...server.args].join(" ")}
                      </div>

                      {server.config_file && (
                        <div className="mcp-card-meta">
                          Config file: <span className="mono">{server.config_file}</span>
                        </div>
                      )}

                      {server.message && (
                        <div
                          className={`mcp-card-msg ${
                            server.state === "failed" || server.state === "disconnected"
                              ? "error"
                              : ""
                          }`}
                        >
                          {server.message}
                        </div>
                      )}

                      {toolsExpanded && server.tool_names.length > 0 && (
                        <div className="mcp-tools-grid">
                          {server.tool_names.map((tool) => (
                            <span key={tool} className="mcp-tool-chip mono">
                              {tool}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}

            {(() => {
              const unconfiguredPresets = (snapshot?.presets ?? []).filter(
                (p) => !p.already_configured
              );
              if (unconfiguredPresets.length === 0) return null;
              return (
                <div className="lsp-presets-section">
                  <div className="lsp-presets-heading">
                    <Sparkles size={12} color="var(--accent)" />
                    <span>Quick-Add Presets</span>
                  </div>
                  <div className="lsp-presets-grid">
                    {unconfiguredPresets.map((preset) => {
                      const isAdding = busy === `preset:${preset.name}`;
                      const oneClick = preset.command_available && !preset.requires_setup;
                      return (
                        <div key={preset.name} className="lsp-preset-card">
                          <div className="lsp-preset-info">
                            <div className="lsp-preset-title-row">
                              <span className="lsp-preset-label">{preset.label}</span>
                              <span className="mcp-pill mono">{preset.transport}</span>
                              {!preset.command_available && (
                                <span className="mcp-pill">needs {preset.command}</span>
                              )}
                            </div>
                            <div className="lsp-preset-meta">{preset.description}</div>
                          </div>
                          <button
                            type="button"
                            className="btn-secondary"
                            style={{ height: 25, fontSize: 11.5, padding: "0 9px", flexShrink: 0 }}
                            disabled={busy !== null}
                            onClick={() => void handleQuickAddPreset(preset)}
                            title={
                              oneClick
                                ? `Add ${preset.label} and hot-reload live sessions`
                                : `Configure ${preset.label} before saving`
                            }
                          >
                            {isAdding ? (
                              <Loader2 size={11} className="spin" />
                            ) : (
                              <Plus size={11} />
                            )}
                            {oneClick ? "Add" : "Configure"}
                          </button>
                        </div>
                      );
                    })}
                  </div>
                </div>
              );
            })()}

            {snapshot && (
              <div className="mcp-footer-configs">
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 26, fontSize: 12 }}
                  onClick={() =>
                    void openConfigEditor(
                      snapshot.global_config_path,
                      "Global bob config.toml",
                      null
                    )
                  }
                >
                  <FileCode2 size={12} />
                  Edit ~/.bob/config.toml
                </button>
                {snapshot.project_config_path && (
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 26, fontSize: 12 }}
                    onClick={() =>
                      void openConfigEditor(
                        snapshot.project_config_path!,
                        "Workspace .bob.config.toml",
                        null
                      )
                    }
                  >
                    <FileCode2 size={12} />
                    Edit .bob.config.toml
                  </button>
                )}
              </div>
            )}
          </>
        )}

        {/* Add / Edit Form Mode */}
        {mode.kind === "form" && (
          <form className="mcp-form" onSubmit={handleSaveServer}>
            <div className="mcp-form-grid-2">
              <label className="mcp-field">
                <span>Server name</span>
                <input
                  type="text"
                  className="mcp-input mono"
                  placeholder="e.g. kusto, github, postgres"
                  value={formName}
                  onChange={(e) => setFormName(e.target.value)}
                  required
                />
              </label>

              <div className="mcp-field">
                <span>Scope</span>
                <SelectMenu<"global" | "project">
                  value={formScope}
                  onChange={setFormScope}
                  ariaLabel="Scope"
                  options={[
                    {
                      value: "global",
                      label: "Global",
                      badge: "~/.bob/config.toml",
                      description: "Shared across all workspaces",
                      icon: <Globe size={13} />,
                    },
                    ...(snapshot?.project_config_path
                      ? [
                          {
                            value: "project" as const,
                            label: "Workspace",
                            badge: ".bob.config.toml",
                            description: "Applies only to this repository",
                            icon: <FolderGit2 size={13} />,
                          },
                        ]
                      : []),
                  ]}
                />
              </div>
            </div>

            <div className="mcp-field">
              <span>Transport</span>
              <div className="mcp-segmented">
                <button
                  type="button"
                  className={formTransport === "stdio" ? "active" : ""}
                  onClick={() => setFormTransport("stdio")}
                >
                  Stdio (local command)
                </button>
                <button
                  type="button"
                  className={formTransport === "http" ? "active" : ""}
                  onClick={() => setFormTransport("http")}
                >
                  Streamable HTTP (remote)
                </button>
              </div>
            </div>

            {formTransport === "stdio" ? (
              <>
                <label className="mcp-field">
                  <span>Command</span>
                  <input
                    type="text"
                    className="mcp-input mono"
                    placeholder="e.g. uv, npx, node, python3"
                    value={formCommand}
                    onChange={(e) => setFormCommand(e.target.value)}
                    required
                  />
                </label>

                <label className="mcp-field">
                  <span>Arguments (one per line)</span>
                  <textarea
                    rows={3}
                    className="mcp-textarea mono"
                    placeholder={"run\nmcp/kusto/server.py"}
                    value={formArgsText}
                    onChange={(e) => setFormArgsText(e.target.value)}
                  />
                </label>

                <div className="mcp-field">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                    }}
                  >
                    <span>Environment variables</span>
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 22, fontSize: 11.5, padding: "0 6px" }}
                      onClick={() =>
                        setFormEnvRows((prev) => [
                          ...prev,
                          { id: nextEnvRowId++, key: "", value: "" },
                        ])
                      }
                    >
                      <Plus size={11} />
                      Add var
                    </button>
                  </div>
                  {formEnvRows.length > 0 && (
                    <div className="mcp-env-list">
                      {formEnvRows.map((row) => (
                        <div key={row.id} className="mcp-env-row">
                          <input
                            type="text"
                            className="mcp-input mono"
                            placeholder="KEY"
                            value={row.key}
                            onChange={(e) =>
                              setFormEnvRows((prev) =>
                                prev.map((r) =>
                                  r.id === row.id ? { ...r, key: e.target.value } : r
                                )
                              )
                            }
                          />
                          <input
                            type="text"
                            className="mcp-input mono"
                            placeholder="value"
                            value={row.value}
                            onChange={(e) =>
                              setFormEnvRows((prev) =>
                                prev.map((r) =>
                                  r.id === row.id ? { ...r, value: e.target.value } : r
                                )
                              )
                            }
                          />
                          <button
                            type="button"
                            className="btn-ghost mcp-icon-btn"
                            onClick={() =>
                              setFormEnvRows((prev) =>
                                prev.filter((r) => r.id !== row.id)
                              )
                            }
                            title="Remove variable"
                          >
                            <X size={13} />
                          </button>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </>
            ) : (
              <>
                <label className="mcp-field">
                  <span>Server URL</span>
                  <input
                    type="url"
                    className="mcp-input mono"
                    placeholder="https://api.example.com/mcp"
                    value={formUrl}
                    onChange={(e) => setFormUrl(e.target.value)}
                    required
                  />
                </label>

                <label className="mcp-field">
                  <span>Bearer token (optional, stored in ~/.bob/auth.json)</span>
                  <input
                    type="password"
                    className="mcp-input mono"
                    placeholder={
                      mode.editing?.has_auth
                        ? "Saved token present — leave blank to keep"
                        : "Paste static bearer token if required"
                    }
                    value={formBearerToken}
                    onChange={(e) => {
                      setFormBearerToken(e.target.value);
                      if (e.target.value) setFormClearAuth(false);
                    }}
                  />
                </label>

                {mode.editing?.has_auth && (
                  <label className="mcp-checkbox">
                    <input
                      type="checkbox"
                      checked={formClearAuth}
                      onChange={(e) => setFormClearAuth(e.target.checked)}
                    />
                    <span>Clear stored token for this server</span>
                  </label>
                )}

                <div>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 24, fontSize: 12, padding: "0 4px" }}
                    onClick={() => setFormOauthOpen((v) => !v)}
                  >
                    {formOauthOpen ? (
                      <ChevronDown size={13} />
                    ) : (
                      <ChevronRight size={13} />
                    )}
                    OAuth settings (optional)
                  </button>
                  {formOauthOpen && (
                    <div className="mcp-oauth-box">
                      <label className="mcp-field">
                        <span>Authorize URL</span>
                        <input
                          type="url"
                          className="mcp-input mono"
                          value={formOauthAuthUrl}
                          onChange={(e) => setFormOauthAuthUrl(e.target.value)}
                        />
                      </label>
                      <label className="mcp-field">
                        <span>Token URL</span>
                        <input
                          type="url"
                          className="mcp-input mono"
                          value={formOauthTokenUrl}
                          onChange={(e) => setFormOauthTokenUrl(e.target.value)}
                        />
                      </label>
                      <div className="mcp-form-grid-2">
                        <label className="mcp-field">
                          <span>Client ID</span>
                          <input
                            type="text"
                            className="mcp-input mono"
                            value={formOauthClientId}
                            onChange={(e) => setFormOauthClientId(e.target.value)}
                          />
                        </label>
                        <label className="mcp-field">
                          <span>Callback port</span>
                          <input
                            type="number"
                            className="mcp-input mono"
                            value={formOauthPort}
                            onChange={(e) => setFormOauthPort(e.target.value)}
                          />
                        </label>
                      </div>
                      <label className="mcp-field">
                        <span>Scope (optional)</span>
                        <input
                          type="text"
                          className="mcp-input mono"
                          value={formOauthScope}
                          onChange={(e) => setFormOauthScope(e.target.value)}
                        />
                      </label>
                    </div>
                  )}
                </div>
              </>
            )}

            <label className="mcp-field">
              <span>External config file (optional, editable directly in UI)</span>
              <div style={{ display: "flex", gap: 6 }}>
                <input
                  type="text"
                  className="mcp-input mono"
                  style={{ flex: 1 }}
                  placeholder="e.g. ~/.bob/kusto.toml or ./mcp-config.json"
                  value={formConfigFile}
                  onChange={(e) => setFormConfigFile(e.target.value)}
                />
                {formConfigFile.trim() && (
                  <button
                    type="button"
                    className="btn-secondary"
                    style={{ height: 32, fontSize: 12, flexShrink: 0 }}
                    onClick={() =>
                      void openConfigEditor(
                        formConfigFile.trim(),
                        `${formName.trim() || "Server"} config`,
                        formName.trim() || null,
                        { kind: "form", editing: mode.editing }
                      )
                    }
                  >
                    <FileCode2 size={12} />
                    Edit
                  </button>
                )}
              </div>
            </label>

            <div className="mcp-form-actions">
              <button
                type="button"
                className="btn-secondary"
                onClick={() => {
                  setError(null);
                  setMode({ kind: "list" });
                }}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="btn-primary"
                disabled={busy !== null}
              >
                {busy === "save" ? (
                  <Loader2 size={13} className="spin" />
                ) : (
                  <Save size={13} />
                )}
                Save &amp; Hot-Reload
              </button>
            </div>
          </form>
        )}

        {/* Generic Config File Editor Mode */}
        {mode.kind === "config" && (
          <div className="mcp-config-editor">
            <div className="mcp-config-path-bar">
              <span className="mono" style={{ fontSize: 11.5, color: "var(--text-2)" }}>
                {configDto?.resolved_path ?? mode.path}
              </span>
              {configDto && !configDto.exists && (
                <span className="mcp-pill">new file</span>
              )}
            </div>

            {configLoading ? (
              <div className="mcp-loading">
                <Loader2 size={15} className="spin" />
                <span>Reading file…</span>
              </div>
            ) : (
              <textarea
                className="mcp-code-editor mono"
                spellCheck={false}
                rows={16}
                placeholder="# Add TOML / JSON configuration here…"
                value={configDraft}
                onChange={(e) => setConfigDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Tab") {
                    e.preventDefault();
                    const el = e.currentTarget;
                    const start = el.selectionStart;
                    const end = el.selectionEnd;
                    const next = `${configDraft.slice(0, start)}  ${configDraft.slice(end)}`;
                    setConfigDraft(next);
                    requestAnimationFrame(() => {
                      el.selectionStart = el.selectionEnd = start + 2;
                    });
                  } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
                    e.preventDefault();
                    void handleSaveConfigFile();
                  }
                }}
              />
            )}

            <div className="mcp-form-actions">
              <button
                type="button"
                className="btn-secondary"
                onClick={() => {
                  setError(null);
                  setMode(mode.returnTo ?? { kind: "list" });
                }}
              >
                Back
              </button>
              <button
                type="button"
                className="btn-primary"
                disabled={busy !== null || configLoading}
                onClick={() => void handleSaveConfigFile()}
              >
                {busy === "save-config" ? (
                  <Loader2 size={13} className="spin" />
                ) : (
                  <Save size={13} />
                )}
                Save &amp; Reload
              </button>
            </div>
          </div>
        )}
      </div>
  );
};
