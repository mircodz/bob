use super::{DesktopState, MainEmitter};
use anyhow::{anyhow, Result};
use std::path::PathBuf;
use std::time::Duration;
use tauri::AppHandle;

impl DesktopState {
    async fn has_live_embedded_daemon(&self) -> bool {
        let mut guard = self.embedded_daemon.lock().await;
        if let Some(handle) = guard.as_ref() {
            if handle.is_finished() {
                *guard = None;
                return false;
            }
            return true;
        }
        false
    }

    pub async fn remote_status(&self) -> Result<bob::daemon::RemoteStatusInfo> {
        let embedded = self.has_live_embedded_daemon().await;
        bob::daemon::query_status(embedded).await
    }

    pub async fn remote_start(&self) -> Result<bob::daemon::RemoteStatusInfo> {
        let status = self.remote_status().await?;
        if status.running {
            return Ok(status);
        }
        let handle = bob::daemon::start_embedded_shared(
            std::sync::Arc::clone(&self.host),
            std::sync::Arc::clone(&self.pty),
            None,
        )
        .await?;
        *self.embedded_daemon.lock().await = Some(handle);
        self.remote_status().await
    }

    pub async fn remote_stop(&self) -> Result<bob::daemon::RemoteStatusInfo> {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        if let Some(handle) = self.embedded_daemon.lock().await.take() {
            handle.stop().await;
        } else {
            let _ = bob::daemon::stop_daemon().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.remote_status().await
    }

    pub async fn remote_start_pair(
        &self,
        app: &AppHandle,
        timeout_secs: Option<u64>,
    ) -> Result<bob::daemon::PairTicketInfo> {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        let status = self.remote_status().await?;
        if !status.running {
            self.remote_start().await?;
        }
        let (ticket, rx) = bob::daemon::start_pair_session(timeout_secs.unwrap_or(180)).await?;
        let app_handle = app.clone();
        let watcher = tokio::spawn(async move {
            let payload = match rx.await {
                Ok(Ok(device)) => serde_json::json!({ "kind": "paired", "device": device }),
                Ok(Err(err)) => {
                    let msg = format!("{err:#}");
                    if msg.to_lowercase().contains("expired")
                        || msg.to_lowercase().contains("timed out")
                    {
                        serde_json::json!({ "kind": "timeout" })
                    } else {
                        serde_json::json!({ "kind": "error", "message": msg })
                    }
                }
                Err(_) => serde_json::json!({ "kind": "timeout" }),
            };
            let _ = app_handle.emit_main("bob:remote-pair-event", payload);
        });
        *self.pair_watcher.lock().await = Some(watcher);
        Ok(ticket)
    }

    pub async fn remote_cancel_pair(&self) -> Result<()> {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        let _ = bob::daemon::cancel_pair_session().await;
        Ok(())
    }

    pub async fn remote_revoke_device(
        &self,
        endpoint_id: String,
    ) -> Result<bob::daemon::RemoteStatusInfo> {
        let _ = bob::daemon::revoke_device(&endpoint_id).await?;
        self.remote_status().await
    }

    pub async fn remote_set_service(&self, enabled: bool) -> Result<bob::daemon::RemoteStatusInfo> {
        if enabled {
            let cli_exe = locate_bob_cli_binary().ok_or_else(|| {
                anyhow!("Could not locate the `bob` CLI binary. Build it (`cargo build -p bob`) or install it into PATH to enable the background service.")
            })?;
            if let Some(handle) = self.embedded_daemon.lock().await.take() {
                handle.stop().await;
            }
            if bob::daemon::stop_daemon().await.is_ok() {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            bob::daemon::service::install_for_path(&cli_exe)?;
            for _ in 0..20 {
                if self
                    .remote_status()
                    .await
                    .map(|s| s.running)
                    .unwrap_or(false)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        } else {
            bob::daemon::service::uninstall()?;
            let _ = bob::daemon::stop_daemon().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.remote_status().await
    }
}

fn locate_bob_cli_binary() -> Option<PathBuf> {
    let name = if cfg!(windows) { "bob.exe" } else { "bob" };
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo) = manifest
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    {
        candidates.push(repo.join("target/release").join(name));
        candidates.push(repo.join("target/debug").join(name));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".cargo/bin").join(name));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(name));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
}
