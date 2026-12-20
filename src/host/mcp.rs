use crate::host::dto::{McpPresetDto, McpServerViewDto, McpSnapshotDto, SaveMcpServerInput};
use crate::host::sessions::{LiveSessionInfo, SessionHost};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

impl SessionHost {
    pub async fn list_mcp_servers(
        &self,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let live = self
            .matching_live_session(session_id.as_deref(), workspace.as_deref())
            .await;
        let effective_ws = workspace
            .clone()
            .map(PathBuf::from)
            .or_else(|| live.as_ref().map(|s| s.workspace.clone()))
            .unwrap_or_else(|| self.default_workspace.clone());
        let has_live_session = live.is_some();
        let (live_statuses, live_tools) = live
            .map(|s| (s.services.mcp_statuses(), s.services.mcp_tool_names()))
            .unwrap_or_else(|| (Vec::new(), HashMap::new()));

        tokio::task::spawn_blocking(move || {
            let global_path = crate::core::config::global_config_path()?;
            let project_path = if effective_ws.is_dir() {
                crate::core::config::project_config_file(&effective_ws).ok()
            } else {
                None
            };
            let global_servers = crate::core::config::list_mcp_servers().unwrap_or_default();
            let project_servers = if effective_ws.is_dir() {
                crate::core::config::list_project_mcp_servers(&effective_ws).unwrap_or_default()
            } else {
                Vec::new()
            };
            let merged = if effective_ws.is_dir() {
                crate::core::config::load_config(&effective_ws)?.mcp_servers
            } else {
                global_servers.clone()
            };

            let global_names: HashSet<String> =
                global_servers.iter().map(|s| s.name.clone()).collect();
            let project_names: HashSet<String> =
                project_servers.iter().map(|s| s.name.clone()).collect();
            let status_map: HashMap<String, crate::services::McpStatus> = live_statuses
                .into_iter()
                .map(|s| (s.name.clone(), s))
                .collect();

            let configured_names: HashSet<String> = merged.iter().map(|s| s.name.clone()).collect();
            let servers = merged
                .into_iter()
                .map(|cfg| {
                    let scope = if project_names.contains(&cfg.name) {
                        if global_names.contains(&cfg.name) {
                            "override"
                        } else {
                            "project"
                        }
                    } else {
                        "global"
                    };
                    let status = status_map.get(&cfg.name);
                    let state = match status.map(|s| s.state) {
                        Some(crate::services::McpState::Ready) => "ready",
                        Some(crate::services::McpState::Failed) => "failed",
                        Some(crate::services::McpState::Disconnected) => "disconnected",
                        None => "not_loaded",
                    };
                    let mut tool_names = live_tools.get(&cfg.name).cloned().unwrap_or_default();
                    tool_names.sort();
                    let has_auth = crate::core::auth::mcp::stored_token(&cfg.name).is_some();
                    McpServerViewDto {
                        transport: if cfg.is_http() { "http" } else { "stdio" }.into(),
                        name: cfg.name,
                        scope: scope.into(),
                        command: cfg.command,
                        args: cfg.args,
                        env: cfg.env.into_iter().collect(),
                        url: cfg.url,
                        oauth: cfg.oauth,
                        config_file: cfg.config_file,
                        has_auth,
                        state: state.into(),
                        tools: status.map_or(0, |s| s.tools),
                        tool_names,
                        message: status.and_then(|s| s.message.clone()),
                    }
                })
                .collect();

            let presets = build_mcp_presets(&configured_names);

            Ok(McpSnapshotDto {
                global_config_path: global_path.display().to_string(),
                project_config_path: project_path.map(|p| p.display().to_string()),
                has_live_session,
                servers,
                presets,
            })
        })
        .await
        .context("list MCP servers task failed")?
    }

    pub async fn save_mcp_server(
        &self,
        input: SaveMcpServerInput,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let name = input.name.trim().to_string();
        anyhow::ensure!(!name.is_empty(), "MCP server name cannot be empty");
        anyhow::ensure!(
            !name.chars().any(char::is_whitespace),
            "MCP server name cannot contain spaces"
        );
        let is_http = input.transport == "http";
        let url = if is_http {
            let u = input.url.as_deref().unwrap_or("").trim().to_string();
            anyhow::ensure!(!u.is_empty(), "HTTP MCP server requires a URL");
            Some(u)
        } else {
            None
        };
        let command = if is_http {
            String::new()
        } else {
            let c = input.command.trim().to_string();
            anyhow::ensure!(!c.is_empty(), "Stdio MCP server requires a command");
            c
        };
        let config_file = input
            .config_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let server = crate::core::config::McpServerConfig {
            name: name.clone(),
            command,
            args: if is_http { Vec::new() } else { input.args },
            env: if is_http { HashMap::new() } else { input.env },
            url,
            oauth: if is_http { input.oauth } else { None },
            config_file,
        };
        let scope = input.scope.clone();
        let prev_name = input
            .previous_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != name)
            .map(ToOwned::to_owned);
        let ws_for_save = workspace
            .clone()
            .unwrap_or_else(|| self.default_workspace.display().to_string());

        tokio::task::spawn_blocking(move || -> Result<()> {
            if scope == "project" || scope == "override" {
                let ws_path = PathBuf::from(&ws_for_save);
                anyhow::ensure!(ws_path.is_dir(), "workspace directory does not exist");
                if let Some(old) = prev_name {
                    let _ = crate::core::config::remove_mcp_server_in_project(&ws_path, &old);
                }
                crate::core::config::add_mcp_server_in_project(&ws_path, server)?;
            } else {
                if let Some(old) = prev_name {
                    let _ = crate::core::config::remove_mcp_server(&old);
                }
                crate::core::config::add_mcp_server(server)?;
            }
            Ok(())
        })
        .await
        .context("save MCP server task failed")??;

        if input.clear_auth {
            let _ = crate::core::auth::AuthStore::remove_credential(&format!("mcp:{name}")).await;
        } else if let Some(token) = input
            .bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            crate::core::auth::mcp::store_static_token(&name, token).await?;
        }

        let only_ws = if input.scope == "project" || input.scope == "override" {
            workspace.as_deref()
        } else {
            None
        };
        self.hot_reload_mcp_sessions(only_ws, crate::services::McpReloadMode::ForceOne(name))
            .await?;
        self.list_mcp_servers(workspace, session_id).await
    }

    pub async fn remove_mcp_server(
        &self,
        name: String,
        scope: String,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let name_clone = name.clone();
        let scope_clone = scope.clone();
        let ws_for_remove = workspace
            .clone()
            .unwrap_or_else(|| self.default_workspace.display().to_string());
        tokio::task::spawn_blocking(move || -> Result<()> {
            if scope_clone == "project" || scope_clone == "override" {
                let ws_path = PathBuf::from(&ws_for_remove);
                crate::core::config::remove_mcp_server_in_project(&ws_path, &name_clone)?;
            } else {
                crate::core::config::remove_mcp_server(&name_clone)?;
            }
            Ok(())
        })
        .await
        .context("remove MCP server task failed")??;

        if scope == "global" {
            let _ = crate::core::auth::AuthStore::remove_credential(&format!("mcp:{name}")).await;
        }
        let only_ws = if scope == "project" || scope == "override" {
            workspace.as_deref()
        } else {
            None
        };
        self.hot_reload_mcp_sessions(only_ws, crate::services::McpReloadMode::Diff)
            .await?;
        self.list_mcp_servers(workspace, session_id).await
    }

    pub async fn reload_mcp_servers(
        &self,
        server_name: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let mode = match server_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => crate::services::McpReloadMode::ForceOne(name.to_owned()),
            None => crate::services::McpReloadMode::ForceAll,
        };
        self.hot_reload_mcp_sessions(None, mode).await?;
        self.list_mcp_servers(workspace, session_id).await
    }

    pub(crate) async fn hot_reload_mcp_sessions(
        &self,
        only_workspace: Option<&str>,
        mode: crate::services::McpReloadMode,
    ) -> Result<()> {
        let target_ws = only_workspace.and_then(|w| std::fs::canonicalize(w).ok());
        let targets: Vec<LiveSessionInfo> = self
            .live_sessions()
            .await
            .into_iter()
            .filter(|s| {
                target_ws
                    .as_ref()
                    .is_none_or(|filter| filter == &s.workspace)
            })
            .collect();
        for target in targets {
            let ws = target.workspace.clone();
            let cfg = tokio::task::spawn_blocking(move || crate::core::config::load_config(&ws))
                .await
                .context("reload config task failed")??;
            target
                .services
                .reload_mcp(&cfg.mcp_servers, mode.clone())
                .await;
            let _ = target.handle.refresh_tools().await;
        }
        Ok(())
    }
}

fn build_mcp_presets(configured_names: &HashSet<String>) -> Vec<McpPresetDto> {
    struct Spec {
        name: &'static str,
        label: &'static str,
        description: &'static str,
        transport: &'static str,
        command: &'static str,
        args: &'static [&'static str],
        url: Option<&'static str>,
        requires_setup: bool,
    }
    const SPECS: &[Spec] = &[
        Spec {
            name: "playwright",
            label: "Playwright Browser",
            description: "Control Chromium for UI testing, screenshots, console & network logs",
            transport: "stdio",
            command: "npx",
            args: &["-y", "@playwright/mcp@latest"],
            url: None,
            requires_setup: false,
        },
        Spec {
            name: "chrome-devtools",
            label: "Chrome DevTools",
            description: "Inspect live Chrome tabs, DOM, console, performance & network",
            transport: "stdio",
            command: "npx",
            args: &["-y", "chrome-devtools-mcp@latest"],
            url: None,
            requires_setup: false,
        },
        Spec {
            name: "context7",
            label: "Context7 Docs",
            description: "Fetch up-to-date library and framework documentation on demand",
            transport: "stdio",
            command: "npx",
            args: &["-y", "@upstash/context7-mcp"],
            url: None,
            requires_setup: false,
        },
        Spec {
            name: "github",
            label: "GitHub",
            description: "Repositories, pull requests, issues, code search & Actions",
            transport: "http",
            command: "",
            args: &[],
            url: Some("https://api.githubcopilot.com/mcp/"),
            requires_setup: true,
        },
        Spec {
            name: "postgres",
            label: "PostgreSQL",
            description: "Read-only schema inspection and SQL queries",
            transport: "stdio",
            command: "npx",
            args: &[
                "-y",
                "@modelcontextprotocol/server-postgres",
                "postgresql://localhost/mydb",
            ],
            url: None,
            requires_setup: true,
        },
    ];

    SPECS
        .iter()
        .map(|spec| {
            let command_available = if spec.transport == "http" {
                true
            } else {
                crate::core::lsp::is_command_available(spec.command)
            };
            McpPresetDto {
                name: spec.name.to_string(),
                label: spec.label.to_string(),
                description: spec.description.to_string(),
                transport: spec.transport.to_string(),
                command: spec.command.to_string(),
                args: spec.args.iter().map(|s| (*s).to_string()).collect(),
                url: spec.url.map(str::to_string),
                command_available,
                already_configured: configured_names.contains(spec.name),
                requires_setup: spec.requires_setup,
            }
        })
        .collect()
}
