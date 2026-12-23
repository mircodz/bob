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

fn thinking_binding_mismatch(message: &str) -> bool {
    let message = message
        .strip_prefix("provider stream failed: ")
        .unwrap_or(message);
    let Some((label, response)) = message.split_once(' ') else {
        return false;
    };
    // Native Messages may report the error object after opening the stream.
    let streaming = matches!(label, "copilot:" | "anthropic:") && response.starts_with('{');
    if !streaming && !response.starts_with("400 Bad Request") {
        return false;
    }
    let Some(start) = response.find('{') else {
        return false;
    };
    let Ok(body) = serde_json::from_str::<serde_json::Value>(&response[start..]) else {
        return false;
    };
    let error = if streaming { &body } else { &body["error"] };
    // Copilot Chat used to report the OpenAI transport label.
    let invalid_chat =
        matches!(label, "copilot" | "openai") && error["code"] == "invalid_request_body";
    let invalid_messages = (streaming || matches!(label, "copilot" | "anthropic"))
        && error["type"] == "invalid_request_error";
    let Some(detail) = error["message"].as_str() else {
        return false;
    };
    let detail = detail.replace('`', "").to_ascii_lowercase();
    (invalid_chat || invalid_messages)
        && detail.contains("invalid signature in thinking block")
        && (detail.contains("bound to a different conversation")
            || detail.contains("thinking.block_binding.prefix_mismatch_behavior")
            || detail.contains("prefix mismatch"))
}

pub(super) fn classify(error: &anyhow::Error) -> ModelFailureKind {
    if let Some(failure) = error.downcast_ref::<AdapterFailure>() {
        failure.kind
    } else if thinking_binding_mismatch(&error.root_cause().to_string()) {
        ModelFailureKind::ThinkingBinding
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

#[cfg(test)]
mod tests {
    use super::*;

    const COPILOT: &str = concat!(
        "provider stream failed: copilot 400 Bad Request ",
        "(request-id: 00000-7e44a1c8-aaaa-4338-871d-43a23a97d5cd): ",
        r#"{"error":{"message":"messages.1.content.0: Invalid `signature` in `thinking` block. "#,
        r#"The block is bound to a different conversation. Remove the block, or set "#,
        r#"`thinking.block_binding.prefix_mismatch_behavior` to \"drop_block\". That setting requires "#,
        r#"the `thinking-binding-controls-2026-08-01` value in the `anthropic-beta` header. "#,
        r#"The `system` prompt differs from the one this block was created with.","code":"invalid_request_body"}}"#,
    );

    const COPILOT_MESSAGES: &str = concat!(
        "provider stream failed: copilot 400 Bad Request (request-id: req_123): ",
        r#"{"type":"error","error":{"type":"invalid_request_error","message":"messages.2.content.1: "#,
        r#"Invalid `signature` in `thinking` block. The block is bound to a different conversation."}}"#,
    );

    const STREAM_ERROR: &str = r#"provider stream failed: copilot: {"type":"invalid_request_error","message":"Invalid `signature` in `thinking` block. The block is bound to a different conversation."}"#;

    #[test]
    fn recognizes_thinking_binding_rejections_through_both_transports() {
        for message in [
            COPILOT.to_owned(),
            COPILOT_MESSAGES.to_owned(),
            STREAM_ERROR.to_owned(),
            STREAM_ERROR.replace("copilot:", "anthropic:"),
            COPILOT.replace("copilot", "openai"),
            r#"anthropic 400 Bad Request: {"type":"error","error":{"type":"invalid_request_error","message":"messages.2.content.1: Invalid `signature` in `thinking` block. The block is bound to a different conversation."}}"#.into(),
            COPILOT.replace("The block is bound to a different conversation. ", ""),
        ] {
            let error = anyhow::Error::msg(message).context("generating reply");
            assert_eq!(classify(&error), ModelFailureKind::ThinkingBinding, "{error:#}");
        }
    }

    #[test]
    fn unrelated_invalid_requests_do_not_trigger_thinking_recovery() {
        for message in [
            STREAM_ERROR.replace("copilot:", "openai:"),
            STREAM_ERROR.replace("invalid_request_error", "authentication_error"),
            COPILOT_MESSAGES.replace("copilot", "openai"),
            COPILOT_MESSAGES.replace("invalid_request_error", "authentication_error"),
            COPILOT_MESSAGES.replace("The block is bound to a different conversation.", ""),
            COPILOT_MESSAGES.replace("Invalid `signature` in `thinking` block.", ""),
            COPILOT.replace("400 Bad Request", "403 Forbidden"),
            COPILOT.replace("copilot", "deepseek"),
            COPILOT.replace("invalid_request_body", "invalid_api_key"),
            COPILOT.replace("`thinking`", "`tool_use`"),
            COPILOT.replace("\"message\"", "\"metadata\""),
            r#"anthropic 400 Bad Request: {"error":{"type":"invalid_request_error","message":"Invalid `signature` in `thinking` block."}}"#.into(),
            "copilot 400 Bad Request: Invalid signature in thinking block. The block is bound to a different conversation.".into(),
        ] {
            let error = anyhow::Error::msg(message);
            assert_eq!(classify(&error), ModelFailureKind::Fatal, "{error}");
        }
    }
}
