use crate::host::dto::{ConfigFileDto, ConfigFileWriteResultDto};
use crate::host::sessions::SessionHost;
use anyhow::{Context, Result};
use std::path::PathBuf;

impl SessionHost {
    pub async fn read_config_file(
        &self,
        path: String,
        workspace: Option<String>,
    ) -> Result<ConfigFileDto> {
        let ws = workspace
            .map(PathBuf::from)
            .unwrap_or_else(|| self.default_workspace.clone());
        let raw = path.clone();
        tokio::task::spawn_blocking(move || {
            let resolved = crate::core::config::resolve_user_config_path(&raw, Some(ws.as_path()))?;
            let (content, exists) = crate::core::config::read_editable_config_file(&resolved)?;
            Ok(ConfigFileDto {
                path: raw,
                resolved_path: resolved.display().to_string(),
                exists,
                content,
            })
        })
        .await
        .context("read config file task failed")?
    }

    pub async fn write_config_file(
        &self,
        path: String,
        content: String,
        workspace: Option<String>,
        reload_server: Option<String>,
        session_id: Option<String>,
    ) -> Result<ConfigFileWriteResultDto> {
        let ws = workspace
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.default_workspace.clone());
        let raw = path.clone();
        let saved_content = content.clone();
        let (resolved, is_bob_config) = tokio::task::spawn_blocking(move || -> Result<_> {
            let resolved = crate::core::config::resolve_user_config_path(&raw, Some(ws.as_path()))?;
            crate::core::config::write_editable_config_file(&resolved, &saved_content)?;
            let global_cfg = crate::core::config::global_config_path().ok();
            let project_cfg = crate::core::config::project_config_file(&ws).ok();
            let is_bob_cfg = global_cfg.as_deref() == Some(resolved.as_path())
                || project_cfg.as_deref() == Some(resolved.as_path())
                || resolved
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == ".bob.config.toml" || n == "config.toml");
            Ok((resolved, is_bob_cfg))
        })
        .await
        .context("write config file task failed")??;

        let mcp = if let Some(server) = reload_server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.hot_reload_mcp_sessions(
                None,
                crate::services::McpReloadMode::ForceOne(server.to_owned()),
            )
            .await?;
            Some(
                self.list_mcp_servers(workspace.clone(), session_id.clone())
                    .await?,
            )
        } else if is_bob_config {
            self.hot_reload_mcp_sessions(None, crate::services::McpReloadMode::Diff)
                .await?;
            Some(
                self.list_mcp_servers(workspace.clone(), session_id.clone())
                    .await?,
            )
        } else {
            None
        };

        let lsp = if is_bob_config {
            self.hot_reload_lsp_sessions(None, None).await?;
            Some(self.list_lsp_servers(workspace, session_id).await?)
        } else {
            None
        };

        Ok(ConfigFileWriteResultDto {
            file: ConfigFileDto {
                path,
                resolved_path: resolved.display().to_string(),
                exists: true,
                content,
            },
            mcp,
            lsp,
        })
    }
}
