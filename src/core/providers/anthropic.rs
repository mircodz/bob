//! Anthropic Messages API with prompt caching.

use crate::core::auth::AuthProvider;
use crate::core::providers::codec::BlockWire;
use crate::core::providers::provider::{
    context_window_for, has_status_code, send_once, Provider, StreamTimeouts,
};
use crate::core::providers::sse::{parse_provider_sse, SseEvent};
use crate::core::types::*;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::sync::Arc;
use tokio::sync::mpsc;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";
const OAUTH_BETA: &str = "oauth-2025-04-20";
const INTERLEAVED_BETA: &str = "interleaved-thinking-2025-05-14";
const BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

#[cfg(test)]
mod copilot_tests;

/// Prefer stored OAuth over `ANTHROPIC_API_KEY`.
pub(crate) async fn create_with_options(
    model: Option<String>,
    timeouts: StreamTimeouts,
) -> anyhow::Result<std::sync::Arc<dyn Provider>> {
    Ok(std::sync::Arc::new(
        AnthropicProvider::new(model)?.with_stream_timeouts(timeouts),
    ))
}

#[derive(Clone)]
enum AuthMode {
    ApiKey(String),
    /// Subscription OAuth requires Bearer auth and the OAuth beta header.
    Oauth(Arc<dyn AuthProvider>),
    Copilot {
        source: Arc<dyn AuthProvider>,
        window: Option<usize>,
        efforts: Vec<String>,
    },
}

#[derive(Clone)]
pub struct AnthropicProvider {
    auth: AuthMode,
    model: String,
    base_url: String,
    client: reqwest::Client,
    timeouts: StreamTimeouts,
}

impl AnthropicProvider {
    pub fn new(model: Option<String>) -> anyhow::Result<Self> {
        if crate::core::auth::anthropic::is_logged_in() {
            return Ok(AnthropicProvider {
                auth: AuthMode::Oauth(std::sync::Arc::new(crate::core::auth::AnthropicOAuth)),
                model: model.unwrap_or_else(|| "claude-sonnet-4-5-20250929".to_string()),
                base_url: API_URL.to_string(),
                client: super::openai::http_client(),
                timeouts: StreamTimeouts::default(),
            });
        }
        let (api_key, stored_base_url) = match crate::core::auth::anthropic::stored_api_key() {
            Some((key, base_url)) => (key, base_url),
            None => (std::env::var("ANTHROPIC_API_KEY").unwrap_or_default(), None),
        };
        if api_key.is_empty() {
            anyhow::bail!("no Anthropic auth — sign in with Claude or set an Anthropic API key");
        }
        let base_url = messages_url(stored_base_url.as_deref().unwrap_or(API_URL));
        Ok(AnthropicProvider {
            auth: AuthMode::ApiKey(api_key),
            model: model.unwrap_or_else(|| "claude-sonnet-4-5-20250929".to_string()),
            base_url,
            client: super::openai::http_client(),
            timeouts: StreamTimeouts::default(),
        })
    }

    pub(super) fn for_copilot(
        model: String,
        api_base: String,
        source: Arc<dyn AuthProvider>,
        window: Option<usize>,
        efforts: Vec<String>,
        timeouts: StreamTimeouts,
    ) -> Self {
        Self {
            auth: AuthMode::Copilot {
                source,
                window,
                efforts,
            },
            model,
            base_url: messages_url(&api_base),
            client: super::openai::http_client(),
            timeouts,
        }
    }

    pub fn with_stream_timeouts(mut self, timeouts: StreamTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    fn build_body(&self, opts: &GenerateOptions, stream: bool) -> Value {
        let max_tokens = opts.max_tokens.unwrap_or_else(|| {
            crate::core::providers::provider::max_output_tokens_for(&self.model)
        });
        let mut tools: Vec<_> = opts
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.input_schema,
                })
            })
            .collect();
        let mut messages = api_messages(&opts.messages);
        if opts.cache {
            if let Some(tool) = tools.last_mut() {
                mark_cached(tool);
            }
            // Cache the prefix before the newest turn, never a signed block.
            if let Some(block) = messages
                .iter_mut()
                .rev()
                .nth(1)
                .and_then(|m| m["content"].as_array_mut())
                .and_then(|blocks| blocks.last_mut())
            {
                mark_cached(block);
            }
        }

        let mut body = json!({
            "model": self.model,
            "max_tokens": max_tokens,
            "stream": stream,
        });
        body["messages"] = Value::Array(messages);
        body["tools"] = Value::Array(tools);
        if let Some(system) = &opts.system {
            body["system"] = system_blocks(system, opts.cache);
        }
        self.apply_reasoning(&mut body, opts, max_tokens);
        body
    }

    fn apply_reasoning(&self, body: &mut Value, opts: &GenerateOptions, max_tokens: u32) {
        let version = claude_version(&self.model);
        if version >= (4, 6) {
            if opts.reasoning != ReasoningEffort::Off {
                body["thinking"] = json!({"type":"adaptive", "display":"summarized"});
                if version >= (5, 1) {
                    body["thinking"]["block_binding"] =
                        json!({"prefix_mismatch_behavior":"drop_block"});
                }
                let efforts = match &self.auth {
                    AuthMode::Copilot { efforts, .. } => efforts.as_slice(),
                    _ => &[],
                };
                let effort = adaptive_effort(opts.reasoning, efforts);
                body["output_config"] = json!({"effort": effort});
            }
        } else if let Some(budget) = opts.reasoning.thinking_budget() {
            // The kernel has already reserved the output allowance against the context window.
            if max_tokens > 1024 {
                let budget = budget.min(max_tokens.saturating_sub(4096).max(1024));
                body["thinking"] = json!({ "type": "enabled", "budget_tokens": budget });
            }
        } else if let Some(t) = opts.temperature {
            body["temperature"] = json!(t);
        }
    }

    async fn authorized(
        &self,
        mut req: reqwest::RequestBuilder,
        body: Option<&Value>,
    ) -> anyhow::Result<(reqwest::RequestBuilder, Option<String>)> {
        let mut betas = Vec::new();
        let token = match &self.auth {
            AuthMode::ApiKey(key) => {
                req = req.header("x-api-key", key);
                None
            }
            AuthMode::Oauth(source) => {
                betas.push(OAUTH_BETA);
                Some(source.token().await?)
            }
            AuthMode::Copilot { source, .. } => {
                for (key, value) in source.extra_headers() {
                    req = req.header(key, value);
                }
                if let Some(body) = body {
                    betas.push(INTERLEAVED_BETA);
                    if body["messages"].as_array().into_iter().flatten().any(|m| {
                        m["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|b| b["type"] == "image")
                    }) {
                        req = req.header("copilot-vision-request", "true");
                    }
                }
                Some(source.token().await?)
            }
        };
        if let Some(token) = &token {
            req = req.bearer_auth(token);
        }
        if body.is_some_and(|b| b["thinking"].get("block_binding").is_some()) {
            betas.push(BINDING_BETA);
        }
        if !betas.is_empty() {
            req = req.header("anthropic-beta", betas.join(","));
        }
        Ok((req, token))
    }

    async fn request(
        &self,
        body: &Value,
    ) -> anyhow::Result<(reqwest::RequestBuilder, Option<String>)> {
        let req = self
            .client
            .post(&self.base_url)
            .header("anthropic-version", API_VERSION)
            .json(body);
        self.authorized(req, Some(body)).await
    }

    async fn send_authed(&self, body: &Value) -> anyhow::Result<reqwest::Response> {
        let (req, token) = self.request(body).await?;
        let result = send_once(req, self.name()).await;
        if let (Err(error), Some(token)) = (&result, token) {
            let source = match &self.auth {
                AuthMode::Oauth(source) | AuthMode::Copilot { source, .. } => source,
                AuthMode::ApiKey(_) => return result,
            };
            if has_status_code(&format!("{error:#}").to_ascii_lowercase(), "401")
                && source.invalidate(&token).await
            {
                return send_once(self.request(body).await?.0, self.name()).await;
            }
        }
        result
    }
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn name(&self) -> &str {
        if matches!(self.auth, AuthMode::Copilot { .. }) {
            "copilot"
        } else {
            "anthropic"
        }
    }
    fn context_window(&self) -> usize {
        match &self.auth {
            AuthMode::Copilot {
                window: Some(window),
                ..
            } => *window,
            _ => context_window_for(&self.model),
        }
    }
    fn model(&self) -> &str {
        &self.model
    }

    async fn stream(&self, opts: GenerateOptions) -> anyhow::Result<mpsc::Receiver<StreamEvent>> {
        let body = self.build_body(&opts, true);
        let provider = self.clone();
        let (tx, rx) = crate::core::providers::provider::stream_channel();
        tokio::spawn(async move {
            let Some(res) = crate::core::providers::provider::start_stream(
                &tx,
                provider.timeouts.startup,
                async { provider.send_authed(&body).await },
            )
            .await
            else {
                return;
            };
            let mut blocks: Vec<Option<ContentBlock>> = Vec::new();
            let mut tool_json: Vec<String> = Vec::new();
            let mut stop_reason = None;
            let mut open_blocks = BTreeSet::new();
            let mut usage = Usage::default();
            let mut stopped = false;

            let consume = parse_provider_sse(
                res,
                |event| {
                    if tx.is_stopped() {
                        return ControlFlow::Break(());
                    }
                    let SseEvent::Json(data) = event else {
                        return ControlFlow::Break(());
                    };
                    if data["index"].as_u64().is_some_and(|index| index >= 4096) {
                        let _ = tx.send(StreamEvent::Error {
                            message: "provider resource limit exceeded: Anthropic block index exceeds 4095".into(),
                        });
                        return ControlFlow::Break(());
                    }
                    let typ = data["type"].as_str().unwrap_or("");
                    match typ {
                        "message_start" => {
                            let u = &data["message"]["usage"];
                            usage.input_tokens = u["input_tokens"].as_u64().unwrap_or(0);
                            usage.cache_creation_input_tokens =
                                u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                            usage.cache_read_input_tokens =
                                u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                        }
                        "content_block_start" => {
                            let idx = data["index"].as_u64().unwrap_or(0) as usize;
                            open_blocks.insert(idx);
                            ensure_len(&mut blocks, &mut tool_json, idx);
                            let b = &data["content_block"];
                            match b["type"].as_str() {
                                Some("text") => {
                                    let text = b["text"].as_str().unwrap_or("").to_string();
                                    if !text.is_empty() {
                                        let _ =
                                            tx.send(StreamEvent::TextDelta { text: text.clone() });
                                    }
                                    blocks[idx] = Some(ContentBlock::Text { text });
                                }
                                Some("tool_use") => {
                                    let id = b["id"].as_str().unwrap_or("").to_string();
                                    let name = b["name"].as_str().unwrap_or("").to_string();
                                    blocks[idx] = Some(ContentBlock::ToolUse {
                                        id: id.clone(),
                                        name: name.clone(),
                                        input: b["input"].clone(),
                                    });
                                    let _ = tx.send(StreamEvent::ToolUseStart { id, name });
                                }
                                Some("thinking") => {
                                    if let Some(text) =
                                        b["thinking"].as_str().filter(|text| !text.is_empty())
                                    {
                                        let _ = tx.send(StreamEvent::ReasoningDelta {
                                            block_id: idx.to_string(),
                                            kind: ReasoningKind::Thinking,
                                            text: text.to_owned(),
                                        });
                                    }
                                    blocks[idx] = Some(ContentBlock::Thinking {
                                        thinking: b["thinking"].as_str().unwrap_or("").to_string(),
                                        signature: b["signature"]
                                            .as_str()
                                            .unwrap_or("")
                                            .to_string(),
                                    });
                                }
                                Some("redacted_thinking") => {
                                    blocks[idx] = Some(ContentBlock::RedactedThinking {
                                        data: b["data"].as_str().unwrap_or("").to_string(),
                                    });
                                }
                                _ => {}
                            }
                        }
                        "content_block_delta" => {
                            let idx = data["index"].as_u64().unwrap_or(0) as usize;
                            ensure_len(&mut blocks, &mut tool_json, idx);
                            let d = &data["delta"];
                            match d["type"].as_str() {
                                Some("text_delta") => {
                                    let t = d["text"].as_str().unwrap_or("").to_string();
                                    if let Some(Some(ContentBlock::Text { text })) =
                                        blocks.get_mut(idx)
                                    {
                                        text.push_str(&t);
                                    }
                                    let _ = tx.send(StreamEvent::TextDelta { text: t });
                                }
                                Some("input_json_delta") => {
                                    let pj = d["partial_json"].as_str().unwrap_or("").to_string();
                                    let id = match blocks.get(idx) {
                                        Some(Some(ContentBlock::ToolUse { id, .. })) => id.clone(),
                                        _ => {
                                            let _ = tx.send(StreamEvent::Error { message: "anthropic protocol error: tool arguments without a tool block".into() });
                                            return ControlFlow::Break(());
                                        }
                                    };
                                    tool_json[idx].push_str(&pj);
                                    let _ = tx.send(StreamEvent::ToolUseInputDelta {
                                        id,
                                        partial_json: pj,
                                    });
                                }
                                Some("thinking_delta") => {
                                    let t = d["thinking"].as_str().unwrap_or("");
                                    if let Some(Some(ContentBlock::Thinking { thinking, .. })) =
                                        blocks.get_mut(idx)
                                    {
                                        thinking.push_str(t);
                                        if !t.is_empty() {
                                            let _ = tx.send(StreamEvent::ReasoningDelta {
                                                block_id: idx.to_string(),
                                                kind: ReasoningKind::Thinking,
                                                text: t.to_owned(),
                                            });
                                        }
                                    }
                                }
                                Some("signature_delta") => {
                                    let s = d["signature"].as_str().unwrap_or("");
                                    if let Some(Some(ContentBlock::Thinking {
                                        signature, ..
                                    })) = blocks.get_mut(idx)
                                    {
                                        signature.push_str(s);
                                    }
                                }
                                _ => {}
                            }
                        }
                        "content_block_stop" => {
                            if let Some(idx) = data["index"].as_u64() {
                                open_blocks.remove(&(idx as usize));
                            }
                        }
                        "message_delta" => {
                            if let Some(sr) = data["delta"]["stop_reason"].as_str() {
                                stop_reason = Some(sr.to_string());
                            }
                            let u = &data["usage"];
                            if let Some(tokens) = u["input_tokens"].as_u64() {
                                usage.input_tokens = tokens;
                            }
                            if let Some(tokens) = u["cache_creation_input_tokens"].as_u64() {
                                usage.cache_creation_input_tokens = tokens;
                            }
                            if let Some(tokens) = u["cache_read_input_tokens"].as_u64() {
                                usage.cache_read_input_tokens = tokens;
                            }
                            if let Some(ot) = u["output_tokens"].as_u64() {
                                usage.output_tokens = ot;
                            }
                        }
                        "message_stop" => {
                            stopped = true;
                            let completion = if !open_blocks.is_empty() {
                                Err(anyhow::anyhow!(
                                    "anthropic terminal event with unfinished content blocks"
                                ))
                            } else if let Some(reason) = &stop_reason {
                                finalize(&mut blocks, &tool_json, reason, usage)
                            } else {
                                Err(anyhow::anyhow!(
                                    "anthropic terminal event without stop_reason"
                                ))
                            };
                            let event = match completion {
                                Ok(completion) => StreamEvent::MessageStop { completion },
                                Err(error) => StreamEvent::Error {
                                    message: error.to_string(),
                                },
                            };
                            let _ = tx.send(event);
                        }
                        "error" => {
                            stopped = true;
                            let _ = tx.send(StreamEvent::Error {
                                message: format!("{}: {}", provider.name(), data["error"]),
                            });
                        }
                        _ => {}
                    }
                    if stopped || tx.is_stopped() {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                },
                provider.timeouts.idle,
            );
            let sse = tokio::select! {
                biased;
                _ = tx.closed() => return,
                result = consume => result,
            };
            if !stopped {
                let message = match sse {
                    Err(error) => format!("{} stream ended: {error:#}", provider.name()),
                    Ok(_) => format!("{} stream ended without message_stop", provider.name()),
                };
                let _ = tx.send(StreamEvent::Error { message });
            }
        });

        Ok(rx)
    }

    async fn list_models_detailed(
        &self,
    ) -> anyhow::Result<Vec<crate::core::providers::provider::ModelEntry>> {
        if let AuthMode::Copilot { source, .. } = &self.auth {
            let base = self.base_url.trim_end_matches("/v1/messages");
            let limits =
                crate::core::auth::copilot::fetch_model_limits(&source.token().await?, base).await;
            return Ok(limits
                .into_iter()
                .map(|m| super::provider::ModelEntry {
                    id: m.id,
                    context_window: m.max_prompt_tokens.or(m.max_context_window_tokens),
                })
                .collect());
        }
        let url = self.base_url.replace("/messages", "/models");
        let req = self
            .client
            .get(&url)
            .header("anthropic-version", API_VERSION);
        let res = self.authorized(req, None).await?.0.send().await?;
        if !res.status().is_success() {
            anyhow::bail!(
                "models {}: {}",
                res.status(),
                res.text().await.unwrap_or_default()
            );
        }
        let data: Value = res.json().await?;
        let mut ids: Vec<String> = data["data"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m["id"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids.dedup();
        Ok(ids
            .into_iter()
            .map(|id| {
                let window = crate::core::providers::provider::context_window_for(&id);
                crate::core::providers::provider::ModelEntry {
                    id,
                    context_window: Some(window),
                }
            })
            .collect())
    }
}

fn messages_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.ends_with("/messages") {
        base.to_owned()
    } else if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}

// Copilot uses dotted versions; Anthropic uses dashes and may append a snapshot date.
fn claude_version(model: &str) -> (u8, u8) {
    let model = model.to_ascii_lowercase();
    let Some((_, version)) = model
        .strip_prefix("claude-")
        .and_then(|s| s.split_once('-'))
    else {
        return (0, 0);
    };
    let mut parts = version.split(['.', '-']);
    let major = parts
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    let minor = parts
        .next()
        .filter(|s| s.len() <= 2)
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    (major, minor)
}

fn adaptive_effort(effort: ReasoningEffort, advertised: &[String]) -> &str {
    let requested = effort.label();
    if advertised.is_empty() {
        return effort.as_str().unwrap_or("high");
    }
    let levels = ["low", "medium", "high", "xhigh", "max"];
    let eligible = |level: &&str| advertised.iter().any(|s| s == *level);
    let target = levels.iter().position(|s| *s == requested).unwrap_or(2);
    levels[..=target]
        .iter()
        .rev()
        .copied()
        .find(eligible)
        .or_else(|| levels.into_iter().find(eligible))
        .unwrap_or("high")
}

fn ensure_len(blocks: &mut Vec<Option<ContentBlock>>, tool_json: &mut Vec<String>, idx: usize) {
    while blocks.len() <= idx {
        blocks.push(None);
        tool_json.push(String::new());
    }
}

fn finalize(
    blocks: &mut [Option<ContentBlock>],
    tool_json: &[String],
    stop_reason: &str,
    usage: Usage,
) -> anyhow::Result<Completion> {
    for (i, b) in blocks.iter_mut().enumerate() {
        if let Some(ContentBlock::ToolUse { id, name, input }) = b {
            if stop_reason == "max_tokens" {
                *b = None;
                continue;
            }
            let raw = if tool_json[i].is_empty() {
                input.to_string()
            } else {
                tool_json[i].clone()
            };
            *input = crate::core::providers::codec::complete_tool_input(id, name, &raw, &[])?;
        }
    }
    let content: Vec<ContentBlock> = blocks.iter().flatten().cloned().collect();
    Ok(Completion {
        message: Message {
            role: Role::Assistant,
            content,
        },
        stop_reason: map_stop_reason(stop_reason),
        usage,
    })
}

fn mark_cached(block: &mut Value) {
    if !matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking")
    ) {
        block["cache_control"] = json!({"type": "ephemeral"});
    }
}

fn system_blocks(system: &str, cache: bool) -> Value {
    // Keep per-thread identity outside the shared cache prefix.
    const IDENTITY: &str = "\n\n# Session identity\n";
    let split = system.rfind(IDENTITY).filter(|&i| cache && i > 0);
    let (prefix, tail) = system.split_at(split.unwrap_or(system.len()));
    let mut block = json!({"type": "text", "text": prefix});
    if cache {
        mark_cached(&mut block);
    }
    let mut blocks = vec![block];
    if !tail.is_empty() {
        blocks.push(json!({"type": "text", "text": tail}));
    }
    Value::Array(blocks)
}

fn map_stop_reason(reason: &str) -> StopReason {
    crate::core::providers::codec::map_stop_reason(reason)
}

fn api_messages(history: &[Message]) -> Vec<Value> {
    // Anthropic requires all parallel tool results together in the next user turn.
    history
        .chunk_by(|a, b| a.role == Role::Tool && b.role == Role::Tool)
        .filter_map(to_api_message)
        .collect()
}

fn to_api_message(group: &[Message]) -> Option<Value> {
    let role = match group.first()?.role {
        Role::System => "system",
        Role::User | Role::Tool => "user",
        Role::Assistant => "assistant",
    };
    let content: Vec<Value> = group
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| block_to_wire(b).into_value())
        .collect();
    if content.is_empty() {
        return None;
    }
    let mut message = json!({"role": role});
    message["content"] = Value::Array(content);
    Some(message)
}

fn block_to_wire(b: &ContentBlock) -> BlockWire {
    match b {
        ContentBlock::Text { text } => BlockWire::Emit(json!({ "type": "text", "text": text })),
        ContentBlock::Image {
            media_type, data, ..
        } if !data.is_empty() => BlockWire::Emit(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": media_type,
                "data": data,
            }
        })),
        ContentBlock::Image { .. } => BlockWire::Skip,
        ContentBlock::ToolUse { id, name, input } => {
            BlockWire::Emit(json!({ "type": "tool_use", "id": id, "name": name, "input": input }))
        }
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => BlockWire::Emit(json!({
            "type": "tool_result",
            "tool_use_id": tool_use_id,
            "content": content.model_text(),
            "is_error": is_error,
        })),
        // Unsigned or Copilot-signed thinking came from another provider; Anthropic rejects it.
        ContentBlock::Thinking { signature, .. }
            if signature.is_empty()
                || crate::core::providers::codec::copilot_opaque(signature).is_some() =>
        {
            BlockWire::Skip
        }
        ContentBlock::Thinking {
            thinking,
            signature,
        } => BlockWire::Emit(json!({
            "type": "thinking",
            "thinking": thinking,
            "signature": signature,
        })),
        ContentBlock::RedactedThinking { data } => {
            BlockWire::Emit(json!({ "type": "redacted_thinking", "data": data }))
        }
        // OpenAI Responses-specific; Anthropic has no representation — drop it.
        ContentBlock::ReasoningItem { .. } => BlockWire::Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod requests {
        use super::*;
        use crate::core::test_support::http::{
            all_content_blocks, assert_nested_schema_tool, nested_schema_tool_spec,
        };

        #[tokio::test]
        async fn nested_schema_request_preserves_details_without_root_combiners() {
            let spec = nested_schema_tool_spec();
            let provider = AnthropicProvider {
                auth: AuthMode::ApiKey("test".into()),
                model: "claude-sonnet-4-5-20250929".into(),
                base_url: API_URL.into(),
                client: reqwest::Client::new(),
                timeouts: StreamTimeouts::default(),
            };
            for stream in [false, true] {
                for cache in [false, true] {
                    let opts = GenerateOptions {
                        messages: vec![Message {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: "Hello".into(),
                            }],
                        }],
                        tools: vec![spec.clone()],
                        cache,
                        ..Default::default()
                    };
                    let request = provider
                        .request(&provider.build_body(&opts, stream))
                        .await
                        .unwrap()
                        .0
                        .build()
                        .unwrap();
                    assert_eq!(request.url().as_str(), API_URL);
                    assert_eq!(request.headers()["x-api-key"], "test");
                    assert_eq!(request.headers()["anthropic-version"], "2023-06-01");
                    assert!(request.headers().get("authorization").is_none());
                    let payload: Value =
                        serde_json::from_slice(request.body().unwrap().as_bytes().unwrap())
                            .unwrap();
                    let tool = &payload["tools"][0];
                    assert_nested_schema_tool(tool, "input_schema", &spec);
                    assert_eq!(tool.get("cache_control").is_some(), cache);
                }
            }
        }

        #[test]
        fn thinking_block_round_trips_through_api_message() {
            let msg = Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        thinking: "let me reason".to_string(),
                        signature: "sig-abc".to_string(),
                    },
                    ContentBlock::ToolUse {
                        id: "tu_1".to_string(),
                        name: "read_file".to_string(),
                        input: json!({"path": "x"}),
                    },
                ],
            };
            let v = to_api_message(&[msg]).unwrap();
            let blocks = v["content"].as_array().unwrap();
            assert_eq!(blocks[0]["type"], "thinking");
            assert_eq!(blocks[0]["thinking"], "let me reason");
            assert_eq!(blocks[0]["signature"], "sig-abc");
            assert_eq!(blocks[1]["type"], "tool_use");
        }

        #[test]
        fn copilot_signed_thinking_is_dropped_for_anthropic() {
            let msg = Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        thinking: "Check the parser".to_string(),
                        signature: crate::core::providers::codec::copilot_signature("opaque"),
                    },
                    ContentBlock::Text {
                        text: "hi".to_string(),
                    },
                ],
            };
            let v = to_api_message(&[msg]).unwrap();
            let blocks = v["content"].as_array().unwrap();
            assert_eq!(blocks.len(), 1);
            assert_eq!(blocks[0]["type"], "text");
        }

        #[test]
        fn reasoning_item_is_dropped_for_anthropic() {
            let msg = Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ReasoningItem {
                        item: json!({"type": "reasoning"}),
                    },
                    ContentBlock::Text {
                        text: "hi".to_string(),
                    },
                ],
            };
            let v = to_api_message(&[msg]).unwrap();
            let blocks = v["content"].as_array().unwrap();
            assert_eq!(blocks.len(), 1);
            assert_eq!(blocks[0]["type"], "text");
        }

        #[test]
        fn every_content_block_has_an_explicit_wire_or_skip_expectation() {
            for block in all_content_blocks() {
                let expected = match &block {
                    ContentBlock::Text { .. } => Some(json!({"type":"text","text":"hi"})),
                    ContentBlock::Image { .. } => Some(json!({
                        "type":"image",
                        "source":{"type":"base64","media_type":"image/png","data":"aGVsbG8="}
                    })),
                    ContentBlock::ToolUse { .. } => Some(json!({
                        "type":"tool_use","id":"t1","name":"read_file","input":{"path":"a.rs"}
                    })),
                    ContentBlock::ToolResult { .. } => Some(json!({
                        "type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false
                    })),
                    ContentBlock::Thinking { .. } => Some(json!({
                        "type":"thinking","thinking":"hmm","signature":"sig"
                    })),
                    ContentBlock::RedactedThinking { .. } => {
                        Some(json!({"type":"redacted_thinking","data":"xxx"}))
                    }
                    ContentBlock::ReasoningItem { .. } => None,
                };
                let message = Message {
                    role: Role::Assistant,
                    content: vec![block],
                };
                assert_eq!(
                    to_api_message(&[message]),
                    expected.map(|block| json!({"role":"assistant","content":[block]}))
                );
            }
        }

        fn request_provider() -> AnthropicProvider {
            AnthropicProvider {
                auth: AuthMode::ApiKey("test".into()),
                model: "claude-sonnet-5".into(),
                base_url: API_URL.into(),
                client: reqwest::Client::new(),
                timeouts: StreamTimeouts::default(),
            }
        }

        #[test]
        fn thinking_budget_respects_explicit_caps() {
            let mut provider = request_provider();
            assert_eq!(
                provider.build_body(&GenerateOptions::default(), false),
                json!({
                    "model":"claude-sonnet-5","max_tokens":64000,"stream":false,"messages":[],"tools":[]
                })
            );
            provider.model = "claude-sonnet-4-5-20250929".into();
            for (effort, budget, floor) in [
                (ReasoningEffort::Low, 4000, 8096),
                (ReasoningEffort::Medium, 10000, 14096),
                (ReasoningEffort::High, 24000, 28096),
                (ReasoningEffort::Max, 48000, 52096),
            ] {
                for (cap, expected) in [
                    (1, 0),
                    (1024, 0),
                    (1025, 1024),
                    (floor, budget),
                    (64000, budget),
                ] {
                    let body = provider.build_body(
                        &GenerateOptions {
                            reasoning: effort,
                            max_tokens: Some(cap),
                            temperature: Some(0.5),
                            ..Default::default()
                        },
                        true,
                    );
                    if expected == 0 {
                        assert!(body.get("thinking").is_none());
                    } else {
                        assert_eq!(
                            body["thinking"],
                            json!({"type":"enabled","budget_tokens":expected})
                        );
                    }
                    assert_eq!(body["max_tokens"], cap);
                    assert!(body.get("temperature").is_none());
                }
            }
            let body = provider.build_body(
                &GenerateOptions {
                    temperature: Some(0.5),
                    max_tokens: Some(17),
                    ..Default::default()
                },
                false,
            );
            assert_eq!(body["temperature"], 0.5);
            assert_eq!(body["max_tokens"], 17);
            assert!(body.get("thinking").is_none());
        }

        #[test]
        fn cache_marks_only_system_last_tool_and_penultimate_message_last_block() {
            let provider = request_provider();
            let mut options = GenerateOptions {
                system: Some("Be precise".into()),
                messages: vec![
                    Message::user_text("first"),
                    Message {
                        role: Role::Assistant,
                        content: vec![
                            ContentBlock::Text { text: "one".into() },
                            ContentBlock::Text { text: "two".into() },
                        ],
                    },
                    Message::user_text("latest"),
                ],
                tools: vec![
                    ToolSpec {
                        name: "first".into(),
                        description: "First".into(),
                        input_schema: json!({"type":"object"}),
                    },
                    ToolSpec {
                        name: "last".into(),
                        description: "Last".into(),
                        input_schema: json!({"type":"object"}),
                    },
                ],
                cache: true,
                ..Default::default()
            };
            let cached = provider.build_body(&options, true);
            assert_eq!(
                cached["system"],
                json!([{"type":"text","text":"Be precise","cache_control":{"type":"ephemeral"}}])
            );
            let mut split_options = options.clone();
            split_options.system = Some(
                "Static prefix\n\n# Session identity\nCurrent thread: t-1\nParent thread: root"
                    .into(),
            );
            let split_cached = provider.build_body(&split_options, true);
            assert_eq!(
                split_cached["system"],
                json!([
                    {"type":"text","text":"Static prefix","cache_control":{"type":"ephemeral"}},
                    {"type":"text","text":"\n\n# Session identity\nCurrent thread: t-1\nParent thread: root"}
                ])
            );
            assert_eq!(
                cached["tools"],
                json!([
                    {"name":"first","description":"First","input_schema":{"type":"object"}},
                    {"name":"last","description":"Last","input_schema":{"type":"object"},"cache_control":{"type":"ephemeral"}}
                ])
            );
            assert_eq!(
                cached["messages"],
                json!([
                    {"role":"user","content":[{"type":"text","text":"first"}]},
                    {"role":"assistant","content":[{"type":"text","text":"one"},{"type":"text","text":"two","cache_control":{"type":"ephemeral"}}]},
                    {"role":"user","content":[{"type":"text","text":"latest"}]}
                ])
            );
            options.cache = false;
            let uncached = provider.build_body(&options, false);
            assert!(uncached["system"][0].get("cache_control").is_none());
            for tool in uncached["tools"].as_array().unwrap() {
                assert!(tool.get("cache_control").is_none());
            }
            for message in uncached["messages"].as_array().unwrap() {
                for block in message["content"].as_array().unwrap() {
                    assert!(block.get("cache_control").is_none());
                }
            }
        }

        #[tokio::test]
        async fn tool_outputs_remain_strings_in_serialized_requests() {
            let provider = request_provider();
            let (message, shell) = crate::core::test_support::http::tool_output_fixture();
            let options = GenerateOptions {
                messages: vec![message],
                ..Default::default()
            };
            for stream in [false, true] {
                let request = provider
                    .request(&provider.build_body(&options, stream))
                    .await
                    .unwrap()
                    .0
                    .build()
                    .unwrap();
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                let content = &body["messages"][0]["content"][0]["content"];
                let decoded: ShellOutput = serde_json::from_str(content.as_str().unwrap()).unwrap();
                assert_eq!(decoded, shell);
                assert_eq!(
                    body["messages"],
                    json!([{"role":"user","content":[
                        {"type":"tool_result","tool_use_id":"shell-call","content":content,"is_error":true},
                        {"type":"tool_result","tool_use_id":"text-call","content":"plain \"text\"\n日本語","is_error":false}
                    ]}])
                );
            }
        }

        #[test]
        fn tool_results_use_user_role_and_keep_error_identity_and_unicode() {
            let message = Message {
                role: Role::Tool,
                content: vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "call-2".into(),
                        content: "日本語\nnot found".into(),
                        is_error: Some(true),
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "call-1".into(),
                        content: "😀".into(),
                        is_error: Some(false),
                    },
                ],
            };
            assert_eq!(
                to_api_message(&[message]).unwrap(),
                json!({"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"call-2","content":"日本語\nnot found","is_error":true},
                    {"type":"tool_result","tool_use_id":"call-1","content":"😀","is_error":false}
                ]})
            );
        }
    }

    mod streams {
        use super::*;
        use crate::core::test_support::http::*;
        use std::sync::Arc;

        fn provider(base: String, timeouts: StreamTimeouts) -> Arc<dyn Provider> {
            Arc::new(AnthropicProvider {
                auth: AuthMode::ApiKey("test".into()),
                model: "test".into(),
                base_url: format!("{base}/v1/messages"),
                client: reqwest::Client::new(),
                timeouts,
            })
        }

        #[tokio::test]
        async fn thinking_observations_exclude_signature_and_redacted_continuity() {
            let frames = [
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"Check ","signature":"sig-start"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"files"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"-end"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"SECRET"}}),
                json!({"type":"content_block_stop","index":1}),
                json!({"type":"content_block_start","index":2,"content_block":{"type":"text","text":"Answer"}}),
                json!({"type":"content_block_stop","index":2}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
                json!({"type":"message_stop"}),
            ];
            let body = frames
                .iter()
                .map(|frame| format!("data: {frame}\n\n"))
                .collect::<String>();
            let (base, server) = serve(&body, true).await;
            let events = collect(provider(base, deadlines())).await;
            server.await.unwrap();
            assert!(matches!(events.as_slice(), [
                StreamEvent::ReasoningDelta { block_id: first, kind: ReasoningKind::Thinking, text: start },
                StreamEvent::ReasoningDelta { block_id: second, kind: ReasoningKind::Thinking, text: delta },
                StreamEvent::TextDelta { text: answer },
                StreamEvent::MessageStop { .. },
            ] if first == "0" && second == "0" && start == "Check " && delta == "files" && answer == "Answer"));
            let Some(StreamEvent::MessageStop { completion }) = events.last() else {
                panic!("missing completion")
            };
            assert_eq!(completion.message.text(), "Answer");
            assert!(
                matches!(&completion.message.content[0], ContentBlock::Thinking { thinking, signature } if thinking == "Check files" && signature == "sig-start-end")
            );
            assert!(
                matches!(&completion.message.content[1], ContentBlock::RedactedThinking { data } if data == "SECRET")
            );
        }

        #[tokio::test]
        async fn sparse_untrusted_block_index_fails_without_allocating() {
            let frame = json!({"type":"content_block_start","index":u64::MAX,
                "content_block":{"type":"tool_use","id":"t1","name":"read_file","input":{}}});
            let (base, server) = serve(&format!("data: {frame}\n\n"), true).await;
            let events = collect(provider(base, deadlines())).await;
            assert_error(&events);
            assert!(
                matches!(&events[0], StreamEvent::Error { message } if message.contains("resource limit exceeded"))
            );
            server.await.unwrap();
        }

        #[tokio::test]
        async fn terminal_eof_deadlines_and_cancellation() {
            lifecycle_checks(provider,
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n",
            ).await;
        }

        #[tokio::test]
        async fn explicit_error_and_unfinished_blocks_fail() {
            for body in [
                "data: {\"type\":\"error\",\"error\":{\"message\":\"overloaded\"}}\n\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"memory\",\"input\":{}}}\n\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n",
            ] {
                let (base, server) = serve(body, true).await;
                assert_error(&collect(provider(base, deadlines())).await);
                server.await.unwrap();
            }
        }

        #[test]
        fn tools_require_complete_json_but_truncation_keeps_usage() {
            let mut blocks = vec![Some(ContentBlock::ToolUse {
                id: "t1".into(),
                name: "memory".into(),
                input: json!({}),
            })];
            assert!(finalize(
                &mut blocks,
                &["{\"action\":".into()],
                "tool_use",
                Usage::default()
            )
            .is_err());
            let completion = finalize(
                &mut blocks,
                &["{\"action\":".into()],
                "max_tokens",
                Usage {
                    output_tokens: 19,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(completion.stop_reason, StopReason::MaxTokens);
            assert!(completion.message.content.is_empty());
            assert_eq!(completion.usage.output_tokens, 19);
        }

        #[test]
        fn sparse_blocks_finalize_in_order_with_arguments_and_all_usage_counters() {
            let mut blocks = Vec::new();
            let mut arguments = Vec::new();
            ensure_len(&mut blocks, &mut arguments, 4);
            blocks[0] = Some(ContentBlock::Thinking {
                thinking: "考える".into(),
                signature: "sig".into(),
            });
            blocks[2] = Some(ContentBlock::Text {
                text: "日本語 😀".into(),
            });
            blocks[3] = Some(ContentBlock::ToolUse {
                id: "call-b".into(),
                name: "read_file".into(),
                input: json!({}),
            });
            blocks[4] = Some(ContentBlock::ToolUse {
                id: "call-a".into(),
                name: "list_agents".into(),
                input: json!({}),
            });
            arguments[3] = ["{\"path\":", "\"日本", "語.rs\"}"].concat();
            ensure_len(&mut blocks, &mut arguments, 2);
            let completion = finalize(
                &mut blocks,
                &arguments,
                "tool_use",
                Usage {
                    input_tokens: 11,
                    output_tokens: 7,
                    cache_creation_input_tokens: 13,
                    cache_read_input_tokens: 17,
                },
            )
            .unwrap();
            assert_eq!(completion.stop_reason, StopReason::ToolUse);
            assert_eq!(
                serde_json::to_value(&completion.message).unwrap(),
                json!({"role":"assistant","content":[
                    {"type":"thinking","thinking":"考える","signature":"sig"},
                    {"type":"text","text":"日本語 😀"},
                    {"type":"tool_use","id":"call-b","name":"read_file","input":{"path":"日本語.rs"}},
                    {"type":"tool_use","id":"call-a","name":"list_agents","input":{}}
                ]})
            );
            assert_eq!(
                serde_json::to_value(completion.usage).unwrap(),
                json!({
                    "input_tokens":11,"output_tokens":7,"cache_creation_input_tokens":13,"cache_read_input_tokens":17
                })
            );
        }

        #[test]
        fn truncation_discards_even_valid_calls_but_keeps_text_and_thinking() {
            let mut blocks = vec![
                Some(ContentBlock::Thinking {
                    thinking: "partial thought".into(),
                    signature: "sig".into(),
                }),
                Some(ContentBlock::ToolUse {
                    id: "call-1".into(),
                    name: "list_agents".into(),
                    input: json!({}),
                }),
                Some(ContentBlock::Text {
                    text: "partial answer".into(),
                }),
                Some(ContentBlock::ToolUse {
                    id: "call-2".into(),
                    name: "read_file".into(),
                    input: json!({}),
                }),
            ];
            let completion = finalize(
                &mut blocks,
                &["".into(), "{}".into(), "".into(), "{".into()],
                "max_tokens",
                Usage::default(),
            )
            .unwrap();
            assert_eq!(completion.stop_reason, StopReason::MaxTokens);
            assert_eq!(
                serde_json::to_value(completion.message).unwrap(),
                json!({"role":"assistant","content":[
                    {"type":"thinking","thinking":"partial thought","signature":"sig"},
                    {"type":"text","text":"partial answer"}
                ]})
            );
        }

        #[test]
        fn finalization_rejects_missing_identity_and_non_object_inputs() {
            for (id, name, input, raw) in [
                ("", "read_file", json!({}), "{}"),
                ("call-1", "", json!({}), "{}"),
                ("call-1", "read_file", json!(null), ""),
                ("call-1", "read_file", json!({}), "[]"),
            ] {
                let mut blocks = vec![Some(ContentBlock::ToolUse {
                    id: id.into(),
                    name: name.into(),
                    input,
                })];
                assert!(
                    finalize(&mut blocks, &[raw.into()], "tool_use", Usage::default()).is_err()
                );
            }
        }
    }
}
