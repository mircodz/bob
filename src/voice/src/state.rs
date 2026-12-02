//! Dictation states and the events a [`Session`](crate::Session) emits.

/// High-level dictation states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationState {
    /// Not recording; waiting for the next utterance.
    Idle,
    /// Mic is open and capturing audio.
    Listening,
    /// Audio captured; model is producing text.
    Transcribing,
}

/// Events emitted by a dictation session.
#[derive(Debug, Clone)]
pub enum Event {
    /// State machine transitioned.
    State { state: DictationState },
    /// Final transcription for an utterance.
    Final { text: String },
    /// Human-readable error.
    Error { message: String },
}
