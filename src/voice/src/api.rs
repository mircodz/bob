//! The high-level, embeddable API: [`Voice`] and its [`builder`](Voice::builder).
//!
//! It owns a transcriber and a cleanup pass, and exposes
//! [`transcribe`](Voice::transcribe) plus a [`Session`] for live dictation.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;

use crate::cleanup::{Cleanup, RuleBasedCleanup};
use crate::session::Session;
use crate::stt::Transcriber;

/// Builder for [`Voice`]. Configure the model and language, then
/// [`build`](VoiceBuilder::build).
#[derive(Default)]
pub struct VoiceBuilder {
    model: Option<PathBuf>,
    language: Option<String>,
}

impl VoiceBuilder {
    /// Path to the Whisper ggml model (e.g. `models/ggml-large-v3-turbo.bin`).
    pub fn model(mut self, path: impl Into<PathBuf>) -> Self {
        self.model = Some(path.into());
        self
    }

    /// Transcription language (e.g. `"en"`). Omit for auto-detect.
    pub fn language(mut self, lang: impl Into<String>) -> Self {
        self.language = Some(lang.into());
        self
    }

    /// Load and warm up the model, producing a ready [`Voice`]. Warming compiles
    /// GPU kernels so the first real transcription isn't slow.
    pub fn build(self) -> Result<Voice> {
        let transcriber = build_transcriber(self.model.as_deref(), self.language)?;
        let mut voice = Voice {
            transcriber: Mutex::new(transcriber),
            cleanup: RuleBasedCleanup::default(),
        };
        voice.warmup()?;
        Ok(voice)
    }
}

/// A loaded, ready speech-to-text engine. Cheap to share behind an `Arc`.
pub struct Voice {
    // Behind a Mutex so `&self` methods can drive the mutable transcriber and
    // the type stays `Sync` for easy embedding (Arc<Voice>).
    transcriber: Mutex<Box<dyn Transcriber>>,
    cleanup: RuleBasedCleanup,
}

impl Voice {
    /// Start configuring a new instance.
    pub fn builder() -> VoiceBuilder {
        VoiceBuilder::default()
    }

    /// Warm up the underlying model (compile kernels / page in weights).
    pub fn warmup(&mut self) -> Result<()> {
        self.transcriber.get_mut().unwrap().warmup()
    }

    /// Transcribe raw mono 16 kHz f32 samples, returning cleaned text.
    pub fn transcribe(&self, samples: &[f32]) -> Result<String> {
        let mut t = self.transcriber.lock().unwrap();
        t.reset();
        t.accept_audio(samples)?;
        let finals = t.finish()?;
        drop(t);
        let raw = finals
            .into_iter()
            .filter(|x| x.is_final)
            .map(|x| x.text)
            .collect::<Vec<_>>()
            .join(" ");
        Ok(self.cleanup.clean(&raw))
    }

    /// Begin a live dictation [`Session`] driven by the microphone. Consumes
    /// the `Voice`; the session owns it.
    pub fn into_session(self) -> Result<Session> {
        Session::new(std::sync::Arc::new(self))
    }

    /// Internal: run one utterance for a session (used by [`Session`]).
    pub(crate) fn transcribe_locked(&self, samples: &[f32]) -> Result<String> {
        self.transcribe(samples)
    }
}

fn build_transcriber(
    model: Option<&Path>,
    language: Option<String>,
) -> Result<Box<dyn Transcriber>> {
    match model {
        #[cfg(feature = "whisper")]
        Some(path) => {
            let t = crate::stt::WhisperTranscriber::new(path, language)?;
            Ok(Box::new(t))
        }
        #[cfg(not(feature = "whisper"))]
        Some(_) => {
            let _ = language;
            anyhow::bail!("bob-voice built without the `whisper` feature")
        }
        None => Ok(Box::new(crate::stt::MockTranscriber)),
    }
}
