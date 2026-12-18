use super::DesktopState;
use crate::dto::{ProviderAuthEntryDto, ProviderAuthStatusDto, ProviderLoginStartDto};
use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

impl DesktopState {
    pub fn provider_auth_status(&self) -> ProviderAuthStatusDto {
        build_provider_auth_status(&self.host.default_workspace)
    }

    pub async fn provider_start_login(
        &self,
        app: &AppHandle,
        provider: String,
    ) -> Result<ProviderLoginStartDto> {
        if let Some(watcher) = self.auth_watcher.lock().await.take() {
            watcher.abort();
        }
        let provider_id = provider.trim().to_ascii_lowercase();
        let workspace = self.host.default_workspace.clone();
        let app_handle = app.clone();

        match provider_id.as_str() {
            "copilot" => {
                let device = bob::core::auth::copilot::begin_login().await?;
                let verification_uri = device.verification_uri.clone();
                let user_code = device.user_code.clone();
                let browser_opened = open_external_url(&verification_uri).is_ok();
                let watcher = tokio::spawn(async move {
                    let result = bob::core::auth::copilot::finish_login(&device, || {}).await;
                    emit_provider_auth_result(&app_handle, &workspace, "copilot", result);
                });
                *self.auth_watcher.lock().await = Some(watcher);
                Ok(ProviderLoginStartDto {
                    provider: "copilot".to_string(),
                    flow: "device_code".to_string(),
                    verification_uri,
                    user_code: Some(user_code),
                    browser_opened,
                })
            }
            "openai" => {
                let device = bob::core::auth::openai::begin_login().await?;
                let verification_uri = device.verification_uri.clone();
                let user_code = device.user_code.clone();
                let browser_opened = open_external_url(&verification_uri).is_ok();
                let watcher = tokio::spawn(async move {
                    let result = bob::core::auth::openai::finish_login(&device, || {}).await;
                    emit_provider_auth_result(&app_handle, &workspace, "openai", result);
                });
                *self.auth_watcher.lock().await = Some(watcher);
                Ok(ProviderLoginStartDto {
                    provider: "openai".to_string(),
                    flow: "device_code".to_string(),
                    verification_uri,
                    user_code: Some(user_code),
                    browser_opened,
                })
            }
            "anthropic" => {
                let handle = bob::core::auth::anthropic::begin_login();
                let verification_uri = handle.url.clone();
                let watcher = tokio::spawn(async move {
                    let result = bob::core::auth::anthropic::finish_login(handle).await;
                    emit_provider_auth_result(&app_handle, &workspace, "anthropic", result);
                });
                *self.auth_watcher.lock().await = Some(watcher);
                tokio::time::sleep(Duration::from_millis(60)).await;
                let browser_opened = open_external_url(&verification_uri).is_ok();
                Ok(ProviderLoginStartDto {
                    provider: "anthropic".to_string(),
                    flow: "oauth_browser".to_string(),
                    verification_uri,
                    user_code: None,
                    browser_opened,
                })
            }
            other => anyhow::bail!(
                "OAuth login is not supported for \"{other}\". Supported: copilot, anthropic, openai."
            ),
        }
    }

    pub async fn provider_cancel_login(&self) -> Result<()> {
        if let Some(watcher) = self.auth_watcher.lock().await.take() {
            watcher.abort();
        }
        Ok(())
    }

    pub async fn provider_set_api_key(
        &self,
        provider: String,
        api_key: String,
        base_url: Option<String>,
    ) -> Result<ProviderAuthStatusDto> {
        let provider_id = provider.trim().to_ascii_lowercase();
        if !matches!(provider_id.as_str(), "anthropic" | "openai" | "deepseek") {
            anyhow::bail!(
                "API keys are supported for anthropic, openai, and deepseek (got \"{provider_id}\")."
            );
        }
        let key = api_key.trim().to_string();
        if key.is_empty() {
            anyhow::bail!("API key cannot be empty.");
        }
        let base_url = base_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        if let Some(ref url) = base_url {
            if !url.starts_with("https://") && !url.starts_with("http://") {
                anyhow::bail!("Base URL must start with http:// or https://");
            }
        }
        let cred = bob::core::auth::Credential::api_key(key, base_url);
        bob::core::auth::AuthStore::set_credential(&provider_id, cred).await?;
        let _ = bob::core::config::set_default_provider_if_unset(&provider_id);
        Ok(self.provider_auth_status())
    }

    pub async fn provider_logout(&self, provider: String) -> Result<ProviderAuthStatusDto> {
        let provider_id = provider.trim().to_ascii_lowercase();
        if !matches!(
            provider_id.as_str(),
            "copilot" | "anthropic" | "openai" | "deepseek"
        ) {
            anyhow::bail!("Unknown provider \"{provider_id}\".");
        }
        bob::core::auth::AuthStore::remove_credential(&provider_id).await?;
        let status = self.provider_auth_status();
        let configured = bob::core::config::load_config(&self.host.default_workspace)
            .ok()
            .map(|c| c.provider);
        if configured.as_deref() == Some(provider_id.as_str()) {
            if let Some(next) = status.providers.iter().find(|p| p.connected) {
                let _ = bob::core::config::set_default_model(&next.id, "");
                return Ok(self.provider_auth_status());
            }
        }
        Ok(status)
    }

    pub async fn provider_set_default(&self, provider: String) -> Result<ProviderAuthStatusDto> {
        let provider_id = provider.trim().to_ascii_lowercase();
        if !matches!(
            provider_id.as_str(),
            "copilot" | "anthropic" | "openai" | "deepseek"
        ) {
            anyhow::bail!("Unknown provider \"{provider_id}\".");
        }
        bob::core::config::set_default_model(&provider_id, "")?;
        Ok(self.provider_auth_status())
    }
}

fn emit_provider_auth_result(
    app: &AppHandle,
    workspace: &Path,
    provider: &str,
    result: Result<()>,
) {
    let payload = match result {
        Ok(()) => {
            let _ = bob::core::config::set_default_provider_if_unset(provider);
            let status = build_provider_auth_status(workspace);
            serde_json::json!({
                "kind": "completed",
                "provider": provider,
                "status": status,
            })
        }
        Err(err) => serde_json::json!({
            "kind": "error",
            "provider": provider,
            "message": format!("{err:#}"),
        }),
    };
    let _ = app.emit("bob:provider-auth-event", payload);
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn build_provider_auth_status(default_workspace: &Path) -> ProviderAuthStatusDto {
    let store = bob::core::auth::AuthStore::load();
    let specs: &[(&str, &str, bool, bool, Option<&str>)] = &[
        ("copilot", "GitHub Copilot", true, false, None),
        (
            "anthropic",
            "Claude (Anthropic)",
            true,
            true,
            Some("ANTHROPIC_API_KEY"),
        ),
        (
            "openai",
            "OpenAI (ChatGPT)",
            true,
            true,
            Some("OPENAI_API_KEY"),
        ),
        (
            "deepseek",
            "DeepSeek",
            false,
            true,
            Some("DEEPSEEK_API_KEY"),
        ),
    ];

    let mut providers = Vec::with_capacity(specs.len());
    for &(id, label, supports_oauth, supports_api_key, env_var) in specs {
        let cred = store.get(id).filter(|c| !c.token.is_empty());
        let (connected, method, base_url) = if let Some(c) = cred {
            if c.is_api_key() {
                (
                    true,
                    Some("api_key".to_string()),
                    c.base_url().map(str::to_string),
                )
            } else {
                (true, Some("oauth".to_string()), None)
            }
        } else if env_var.and_then(non_empty_env).is_some() {
            let env_base = if id == "openai" {
                non_empty_env("OPENAI_BASE_URL")
            } else {
                None
            };
            (true, Some("env".to_string()), env_base)
        } else {
            (false, None, None)
        };
        providers.push(ProviderAuthEntryDto {
            id: id.to_string(),
            label: label.to_string(),
            connected,
            method,
            supports_oauth,
            supports_api_key,
            base_url,
        });
    }

    let has_any_auth = providers.iter().any(|p| p.connected);
    let default_provider = if has_any_auth {
        let configured = bob::core::config::load_config(default_workspace)
            .ok()
            .map(|c| c.provider);
        if let Some(ref prov) = configured {
            if providers.iter().any(|p| p.id == *prov && p.connected) {
                configured
            } else {
                providers.iter().find(|p| p.connected).map(|p| p.id.clone())
            }
        } else {
            providers.iter().find(|p| p.connected).map(|p| p.id.clone())
        }
    } else {
        None
    };

    let isolated_home = std::env::var_os("BOB_HOME").is_some_and(|v| !v.is_empty());
    ProviderAuthStatusDto {
        default_provider,
        has_any_auth,
        isolated_home,
        providers,
    }
}

pub fn open_external_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
        anyhow::bail!("Refusing to open non-HTTP URL");
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(trimmed)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to launch browser via open")?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(trimmed)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to launch browser via xdg-open")?;
    }
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to launch browser via rundll32")?;
    }
    Ok(())
}
