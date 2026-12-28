use super::DesktopState;
#[cfg(any(target_os = "macos", windows))]
use super::MainEmitter;
use crate::dto::VoiceStatusDto;
#[cfg(any(target_os = "macos", windows))]
use crate::dto::{VoiceEventDto, VoiceInstallProgressDto, VoiceModelDto};
use anyhow::Result;
#[cfg(any(target_os = "macos", windows))]
use anyhow::{anyhow, Context};
#[cfg(any(target_os = "macos", windows))]
use std::path::PathBuf;
use tauri::AppHandle;

impl DesktopState {
    pub async fn voice_status(&self, workspace: Option<String>) -> Result<VoiceStatusDto> {
        let installing_model = self.voice_installing.lock().ok().and_then(|g| g.clone());
        #[cfg(any(target_os = "macos", windows))]
        {
            let ws = workspace
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| self.host.default_workspace.clone());
            let status = tokio::task::spawn_blocking(move || bob::voice::inspect(&ws))
                .await
                .context("voice inspect panicked")??;
            Ok(VoiceStatusDto {
                supported: status.supported,
                installed_models: status.installed_models,
                available_models: status
                    .available_models
                    .into_iter()
                    .map(|m| VoiceModelDto {
                        name: m.name,
                        summary: m.summary,
                        bytes: m.bytes,
                        installed: m.installed,
                    })
                    .collect(),
                active_model: status.active_model,
                configured_model: status.configured_model,
                installing_model,
            })
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = workspace;
            Ok(VoiceStatusDto {
                supported: false,
                installed_models: Vec::new(),
                available_models: Vec::new(),
                active_model: None,
                configured_model: None,
                installing_model,
            })
        }
    }

    pub async fn voice_start(
        &self,
        tauri_app: &AppHandle,
        workspace: Option<String>,
    ) -> Result<()> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let ws = workspace
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| self.host.default_workspace.clone());
            let (model_info, _) = bob::voice::selected(&ws)?;
            let model_key = model_info.name.to_owned();
            let mut guard = self
                .voice_recorder
                .lock()
                .map_err(|_| anyhow!("voice mutex poisoned"))?;
            if let Some((loaded_key, recorder)) = guard.as_ref() {
                if loaded_key == &model_key && recorder.try_start() {
                    return Ok(());
                }
            }
            let emitter = tauri_app.clone();
            let recorder = bob::voice::Recorder::spawn_with_callback(&ws, move |update| {
                let dto = match update {
                    bob::voice::Update::Loading => VoiceEventDto::Loading,
                    bob::voice::Update::Listening => VoiceEventDto::Listening,
                    bob::voice::Update::Level(rms) => VoiceEventDto::Level { rms },
                    bob::voice::Update::Transcribing => VoiceEventDto::Transcribing,
                    bob::voice::Update::Text(text) => VoiceEventDto::Text { text },
                    bob::voice::Update::Idle => VoiceEventDto::Idle,
                    bob::voice::Update::Error(message) => VoiceEventDto::Error { message },
                };
                let _ = emitter.emit_main("bob:voice-event", &dto);
            })?;
            recorder.start();
            *guard = Some((model_key, recorder));
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (tauri_app, workspace);
            anyhow::bail!("local voice dictation is available on macOS and Windows")
        }
    }

    pub fn voice_stop(&self) -> Result<()> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let guard = self
                .voice_recorder
                .lock()
                .map_err(|_| anyhow!("voice mutex poisoned"))?;
            if let Some((_, recorder)) = guard.as_ref() {
                recorder.stop();
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Ok(())
        }
    }

    pub fn voice_cancel(&self) -> Result<()> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let guard = self
                .voice_recorder
                .lock()
                .map_err(|_| anyhow!("voice mutex poisoned"))?;
            if let Some((_, recorder)) = guard.as_ref() {
                recorder.cancel();
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Ok(())
        }
    }

    pub async fn voice_set_model(
        &self,
        model: String,
        workspace: Option<String>,
    ) -> Result<VoiceStatusDto> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let choice = model.clone();
            tokio::task::spawn_blocking(move || bob::voice::set_model(&choice))
                .await
                .context("set voice model panicked")??;
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
            self.voice_status(workspace).await
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (model, workspace);
            anyhow::bail!("local voice dictation is available on macOS and Windows")
        }
    }

    pub async fn voice_install_model(
        &self,
        tauri_app: &AppHandle,
        model: String,
        workspace: Option<String>,
    ) -> Result<VoiceStatusDto> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let turbo = match model.trim() {
                "base.en" => false,
                "large-v3-turbo" => true,
                other => anyhow::bail!("unknown voice model {other:?}"),
            };
            {
                let mut guard = self
                    .voice_installing
                    .lock()
                    .map_err(|_| anyhow!("voice install mutex poisoned"))?;
                if let Some(active) = guard.as_ref() {
                    anyhow::bail!("already downloading {active}");
                }
                *guard = Some(model.clone());
            }
            let emitter = tauri_app.clone();
            let model_name = model.clone();
            let result = bob::voice::install_with_progress(turbo, None, |phase, done, total| {
                let _ = emitter.emit_main(
                    "bob:voice-install-progress",
                    &VoiceInstallProgressDto {
                        model: model_name.clone(),
                        phase: phase.to_owned(),
                        done_bytes: done,
                        total_bytes: total,
                        message: None,
                    },
                );
            })
            .await;
            if let Ok(mut guard) = self.voice_installing.lock() {
                *guard = None;
            }
            if let Err(err) = result {
                let _ = tauri_app.emit_main(
                    "bob:voice-install-progress",
                    &VoiceInstallProgressDto {
                        model,
                        phase: "error".into(),
                        done_bytes: 0,
                        total_bytes: 0,
                        message: Some(format!("{err:#}")),
                    },
                );
                return Err(err);
            }
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
            self.voice_status(workspace).await
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (tauri_app, model, workspace);
            anyhow::bail!("local voice dictation is available on macOS and Windows")
        }
    }
}
