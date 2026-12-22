use crate::core::providers::provider::{is_context_overflow, is_transient_error};
use crate::kernel::ModelFailureKind;
use std::fmt;

#[derive(Debug)]
pub(super) struct AdapterFailure {
    pub kind: ModelFailureKind,
    pub message: String,
}

impl fmt::Display for AdapterFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AdapterFailure {}

pub(super) fn unsupported_model(message: &str) -> bool {
    fn unsupported(code: &str) -> bool {
        matches!(
            code,
            "model_not_supported" | "unsupported_model" | "model_not_found"
        )
    }

    // Responses emits `responses: <code>: <message>`; the other transports
    // retain either the JSON error object or the entire HTTP response body.
    if let Some((code, _)) = message
        .strip_prefix("responses: ")
        .and_then(|s| s.split_once(':'))
    {
        return unsupported(code);
    }
    let Some(start) = message.find('{') else {
        return false;
    };
    let Ok(body) = serde_json::from_str::<serde_json::Value>(&message[start..]) else {
        return false;
    };
    let error = body.get("error").unwrap_or(&body);
    error["code"].as_str().is_some_and(unsupported)
}

pub(super) fn classify(error: &anyhow::Error) -> ModelFailureKind {
    if let Some(failure) = error.downcast_ref::<AdapterFailure>() {
        failure.kind
    } else if is_context_overflow(error) {
        ModelFailureKind::ContextOverflow
    } else if is_transient_error(&format!("{error:#}")) || is_cancelled(error) {
        // A cancelled generation says nothing about the request, so it may be retried.
        ModelFailureKind::Transient
    } else {
        ModelFailureKind::Fatal
    }
}

fn is_cancelled(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.to_string() == CANCELLED)
}

pub(super) const CANCELLED: &str = "generation cancelled";

pub(super) fn timeout(phase: &str) -> anyhow::Error {
    AdapterFailure {
        kind: ModelFailureKind::Transient,
        message: format!("provider {phase} deadline exceeded"),
    }
    .into()
}
