pub use bob::host::dto::{
    ImageAttachmentInput, PtySpawnDto, SaveLspServerInput, SaveMcpServerInput,
};
use serde::Serialize;

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceEventDto {
    Loading,
    Listening,
    Level { rms: f32 },
    Transcribing,
    Text { text: String },
    Idle,
    Error { message: String },
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Debug, Serialize)]
pub struct VoiceInstallProgressDto {
    pub model: String,
    pub phase: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub message: Option<String>,
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
#[derive(Clone, Debug, Serialize)]
pub struct VoiceModelDto {
    pub name: String,
    pub summary: String,
    pub bytes: u64,
    pub installed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct VoiceStatusDto {
    pub supported: bool,
    pub installed_models: Vec<String>,
    pub available_models: Vec<VoiceModelDto>,
    pub active_model: Option<String>,
    pub configured_model: Option<String>,
    pub installing_model: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClipboardImageDto {
    pub filename: String,
    pub media_type: String,
    pub data_base64: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClipboardReadDto {
    Empty,
    Images { images: Vec<ClipboardImageDto> },
    Text { text: String },
}
