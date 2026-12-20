use crate::host::dto::{LspPresetDto, LspServerViewDto, LspSnapshotDto, SaveLspServerInput};
use crate::host::sessions::{lsp_status_event, HostEvent, LiveSessionInfo, SessionHost};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

impl SessionHost {
    pub async fn list_lsp_servers(
        &self,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<LspSnapshotDto> {
        let live = self
            .matching_live_session(session_id.as_deref(), workspace.as_deref())
            .await;
        let effective_ws = workspace
            .clone()
            .map(PathBuf::from)
            .or_else(|| live.as_ref().map(|s| s.workspace.clone()))
            .unwrap_or_else(|| self.default_workspace.clone());
        let has_live_session = live.is_some();
        let live_statuses = live.map(|s| s.services.lsp_statuses()).unwrap_or_default();

        tokio::task::spawn_blocking(move || {
            let global_path = crate::core::config::global_config_path()?;
            let project_path = if effective_ws.is_dir() {
                crate::core::config::project_config_file(&effective_ws).ok()
            } else {
                None
            };
            let global_servers = crate::core::config::list_global_lsp_servers().unwrap_or_default();
            let project_servers = if effective_ws.is_dir() {
                crate::core::config::list_lsp_servers(&effective_ws).unwrap_or_default()
            } else {
                Vec::new()
            };
            let merged = if effective_ws.is_dir() {
                crate::core::config::load_config(&effective_ws)?.lsp_servers
            } else {
                global_servers.clone()
            };

            let global_names: HashSet<String> =
                global_servers.iter().map(|s| s.name.clone()).collect();
            let project_names: HashSet<String> =
                project_servers.iter().map(|s| s.name.clone()).collect();
            let configured_names: HashSet<String> = merged.iter().map(|s| s.name.clone()).collect();
            let status_map: HashMap<String, crate::core::lsp::Health> =
                live_statuses.into_iter().collect();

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
                    let (state, progress, message) = match status_map.get(&cfg.name) {
                        Some(crate::core::lsp::Health::Starting) => ("starting", None, None),
                        Some(crate::core::lsp::Health::Indexing(pct)) => ("indexing", *pct, None),
                        Some(crate::core::lsp::Health::Ready) => ("ready", None, None),
                        Some(crate::core::lsp::Health::Failed(reason)) => {
                            ("failed", None, Some(reason.clone()))
                        }
                        None => ("not_loaded", None, None),
                    };
                    let command_available = crate::core::lsp::is_command_available(&cfg.command);
                    LspServerViewDto {
                        name: cfg.name,
                        scope: scope.into(),
                        command: cfg.command,
                        args: cfg.args,
                        extensions: cfg.extensions,
                        root: cfg.root,
                        command_available,
                        state: state.into(),
                        progress,
                        message,
                    }
                })
                .collect();

            let presets = if effective_ws.is_dir() {
                crate::core::lsp::detect_presets(&effective_ws)
                    .into_iter()
                    .map(|p| LspPresetDto {
                        already_configured: configured_names.contains(&p.name),
                        name: p.name,
                        label: p.label,
                        command: p.command,
                        args: p.args,
                        extensions: p.extensions,
                        root: p.root,
                        command_available: p.installed,
                        detected_in_workspace: p.detected_in_workspace,
                        note: p.note,
                    })
                    .collect()
            } else {
                Vec::new()
            };

            Ok(LspSnapshotDto {
                global_config_path: global_path.display().to_string(),
                project_config_path: project_path.map(|p| p.display().to_string()),
                has_live_session,
                servers,
                presets,
            })
        })
        .await
        .context("list LSP servers task failed")?
    }

    pub async fn save_lsp_server(
        &self,
        input: SaveLspServerInput,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<LspSnapshotDto> {
        let name = input.name.trim().to_string();
        anyhow::ensure!(!name.is_empty(), "LSP server name cannot be empty");
        anyhow::ensure!(
            !name.chars().any(char::is_whitespace),
            "LSP server name cannot contain spaces"
        );
        let command = input.command.trim().to_string();
        anyhow::ensure!(!command.is_empty(), "LSP server command cannot be empty");
        let extensions: Vec<String> = input
            .extensions
            .into_iter()
            .map(|e| e.trim().trim_start_matches('.').to_string())
            .filter(|e| !e.is_empty())
            .collect();
        anyhow::ensure!(
            !extensions.is_empty(),
            "LSP server requires at least one file extension (e.g. rs, ts)"
        );
        let root = {
            let trimmed = input.root.trim();
            if trimmed.is_empty() {
                ".".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let server = crate::core::config::LspServerConfig {
            name: name.clone(),
            command,
            args: input.args,
            extensions,
            root,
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
            if scope == "global" {
                if let Some(old) = prev_name {
                    let _ = crate::core::config::remove_global_lsp_server(&old);
                }
                crate::core::config::add_global_lsp_server(server)?;
            } else {
                let ws_path = PathBuf::from(&ws_for_save);
                anyhow::ensure!(ws_path.is_dir(), "workspace directory does not exist");
                if let Some(old) = prev_name {
                    let _ = crate::core::config::remove_lsp_server(&ws_path, &old);
                }
                crate::core::config::add_lsp_server(&ws_path, server)?;
            }
            Ok(())
        })
        .await
        .context("save LSP server task failed")??;

        let only_ws = if input.scope == "global" {
            None
        } else {
            workspace.as_deref()
        };
        self.hot_reload_lsp_sessions(only_ws, Some(&name)).await?;
        self.list_lsp_servers(workspace, session_id).await
    }

    pub async fn remove_lsp_server(
        &self,
        name: String,
        scope: String,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<LspSnapshotDto> {
        let name_clone = name.clone();
        let scope_clone = scope.clone();
        let ws_for_remove = workspace
            .clone()
            .unwrap_or_else(|| self.default_workspace.display().to_string());
        tokio::task::spawn_blocking(move || -> Result<()> {
            if scope_clone == "global" {
                crate::core::config::remove_global_lsp_server(&name_clone)?;
            } else {
                let ws_path = PathBuf::from(&ws_for_remove);
                crate::core::config::remove_lsp_server(&ws_path, &name_clone)?;
            }
            Ok(())
        })
        .await
        .context("remove LSP server task failed")??;

        let only_ws = if scope == "global" {
            None
        } else {
            workspace.as_deref()
        };
        self.hot_reload_lsp_sessions(only_ws, None).await?;
        self.list_lsp_servers(workspace, session_id).await
    }

    pub async fn reload_lsp_servers(
        &self,
        server_name: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<LspSnapshotDto> {
        let target = server_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let force = target.or(Some("*"));
        self.hot_reload_lsp_sessions(None, force).await?;
        self.list_lsp_servers(workspace, session_id).await
    }

    pub(crate) async fn hot_reload_lsp_sessions(
        &self,
        only_workspace: Option<&str>,
        force_target: Option<&str>,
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
            target.services.reload_lsp(&cfg.lsp_servers, force_target);
            let _ = target.handle.refresh_tools().await;
            let event = lsp_status_event(&target.session_id.0, &target.services);
            self.emit_event(HostEvent::LspStatus(event));
        }
        Ok(())
    }
}
