use crate::core::types::{Completion, GenerateOptions, StreamEvent};
use anyhow::Context;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy)]
pub struct StreamTimeouts {
    pub startup: Duration,
    pub idle: Duration,
}

impl Default for StreamTimeouts {
    fn default() -> Self {
        Self {
            startup: Duration::from_secs(300),
            idle: Duration::from_secs(600),
        }
    }
}

// Large enough that a slow consumer buffers instead of aborting the reply.
pub(crate) const STREAM_EVENT_CAPACITY: usize = 1 << 20;
pub(crate) const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

pub(crate) struct StreamSender {
    tx: mpsc::Sender<StreamEvent>,
    stopped: AtomicBool,
}

pub(crate) fn stream_channel() -> (StreamSender, mpsc::Receiver<StreamEvent>) {
    let (tx, rx) = mpsc::channel(STREAM_EVENT_CAPACITY);
    (
        StreamSender {
            tx,
            stopped: AtomicBool::new(false),
        },
        rx,
    )
}

impl StreamSender {
    pub(crate) fn send(&self, event: StreamEvent) -> Result<(), ()> {
        if self.is_stopped() {
            return Err(());
        }
        if matches!(
            event,
            StreamEvent::Error { .. } | StreamEvent::MessageStop { .. }
        ) {
            self.stopped.store(true, Ordering::Relaxed);
        }
        self.tx.try_send(event).map_err(|_| ())
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed) || self.tx.is_closed()
    }

    pub(crate) async fn closed(&self) {
        self.tx.closed().await;
    }
}

pub(crate) async fn start_stream(
    tx: &StreamSender,
    timeout: Duration,
    request: impl std::future::Future<Output = anyhow::Result<reqwest::Response>>,
) -> Option<reqwest::Response> {
    let result = tokio::select! {
        biased;
        _ = tx.closed() => return None,
        result = tokio::time::timeout(timeout, request) => result,
    };
    match result {
        Ok(Ok(response)) => Some(response),
        result => {
            let message = match result {
                Ok(Err(error)) => format!("{error:#}"),
                Err(_) => "provider startup deadline exceeded".to_string(),
                Ok(Ok(_)) => unreachable!(),
            };
            let _ = tx.send(StreamEvent::Error { message });
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelEntry {
    pub id: String,
    /// Context window (input-token budget) in tokens, if the provider knows it.
    pub context_window: Option<usize>,
}

pub(crate) const MAX_RETRIES: u32 = 10;
pub(crate) const RETRY_DELAY: Duration = Duration::from_secs(10);

pub(crate) async fn send_once(
    req: reqwest::RequestBuilder,
    label: &str,
) -> anyhow::Result<reqwest::Response> {
    let res = req.send().await.with_context(|| label.to_owned())?;
    let status = res.status();
    if !status.is_success() {
        let request_id = ["x-request-id", "x-github-request-id", "request-id"]
            .iter()
            .find_map(|name| res.headers().get(*name)?.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!(" (request-id: {value})"))
            .unwrap_or_default();
        let retry_after = parse_retry_after_header(res.headers())
            .map(|ms| format!(" [retry-after-ms={ms}]"))
            .unwrap_or_default();
        let body = String::from_utf8_lossy(&response_bytes(res).await?).into_owned();
        anyhow::bail!("{label} {status}{request_id}{retry_after}: {body}");
    }
    Ok(res)
}

fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    if let Some(ms) = headers
        .get("retry-after-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        return Some(ms.min(120_000));
    }
    let raw = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs.saturating_mul(1000).min(120_000));
    }
    None
}

pub fn retry_after_delay(message: &str) -> Option<Duration> {
    let (_, rest) = message.split_once("[retry-after-ms=")?;
    let (digits, _) = rest.split_once(']')?;
    let ms = digits.trim().parse::<u64>().ok()?;
    Some(Duration::from_millis(ms.min(120_000)))
}

fn jittered_delay(base: Duration) -> Duration {
    let mut byte = [0u8; 1];
    let _ = getrandom::getrandom(&mut byte);
    // ±20% jitter so parallel agents hitting a shared 429 do not retry in lockstep.
    let factor = 80 + (u64::from(byte[0]) % 41);
    Duration::from_millis((base.as_millis() as u64).saturating_mul(factor) / 100)
}

pub(crate) async fn response_json(res: reqwest::Response) -> anyhow::Result<serde_json::Value> {
    let body = response_bytes(res).await?;
    serde_json::from_slice(&body).context("invalid response JSON")
}

async fn response_bytes(mut res: reqwest::Response) -> anyhow::Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
            anyhow::bail!("provider resource limit exceeded: response body exceeds {MAX_RESPONSE_BYTES} bytes");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(crate) async fn generate_with_retry(
    provider: &dyn Provider,
    opts: GenerateOptions,
    on_retry: &(dyn Fn(u32) + Sync),
) -> anyhow::Result<Completion> {
    let mut retries = 0;
    loop {
        match provider.generate_once(opts.clone()).await {
            Err(error) => {
                let text = format!("{error:#}");
                if is_transient_error(&text) {
                    if retries < MAX_RETRIES {
                        retries += 1;
                        on_retry(retries);
                        let base = retry_after_delay(&text).unwrap_or(RETRY_DELAY);
                        tokio::time::sleep(jittered_delay(base)).await;
                        continue;
                    }
                    return Err(retries_exhausted(error));
                }
                return Err(error);
            }
            Ok(completion) => return Ok(completion),
        }
    }
}

pub(crate) fn retries_exhausted(error: anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!("provider request failed after {MAX_RETRIES} retries: {error:#}")
}

pub fn is_context_overflow(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_ascii_lowercase();
    [
        "context_length_exceeded",
        "context window",
        "context length",
        "maximum context",
        "prompt is too long",
        "prompt too long",
        "too many input tokens",
        "input is too long",
        "exceeds the model's maximum",
        "request too large",
        "request_too_large",
        "payload too large",
        "content too large",
    ]
    .iter()
    .any(|pattern| text.contains(pattern))
        || has_status_code(&text, "413")
}

pub fn is_transient_error(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    if [
        "provider resource limit exceeded",
        "invalid api key",
        "invalid_api_key",
        "authentication",
        "unauthorized",
        "invalid credential",
        "invalid request",
        "invalid_request",
        "invalid schema",
        "invalid response json",
        "malformed sse json",
        "invalid sse utf-8",
        "incomplete or malformed arguments",
        "invalid tool",
        "protocol error",
        "certificate",
        "cert error",
        "tls error",
        "builder error",
        "relative url without a base",
    ]
    .iter()
    .any(|pattern| m.contains(pattern))
        || (has_status_code(&m, "400") && !is_bare_gateway_400(&m))
        || ["401", "403", "404", "405", "422"]
            .iter()
            .any(|code| has_status_code(&m, code))
    {
        return false;
    }
    is_bare_gateway_400(&m)
        || m.contains("rate limit")
        || m.contains("rate_limit")
        || m.contains("server_error")
        || m.contains("internal server error")
        || m.contains("service unavailable")
        || m.contains("service_unavailable")
        || m.contains("overloaded")
        || m.contains("timeout")
        || m.contains("timed out")
        || m.contains("deadline exceeded")
        || m.contains("stream ended")
        || m.contains("error sending request for url")
        || m.contains("error decoding response body")
        || m.contains("error reading a body from connection")
        || m.contains("dns error")
        || m.contains("unexpected eof")
        || ["408", "429", "500", "502", "503", "504", "529"]
            .iter()
            .any(|code| has_status_code(&m, code))
        || (m.contains("connection")
            && ["reset", "refused", "closed", "error", "aborted"]
                .iter()
                .any(|pattern| m.contains(pattern)))
}

/// Edge proxies occasionally reject a request with a bare-text or HTML `400 Bad Request`
/// before reaching the upstream model API; structured JSON/API 400s remain fatal.
fn is_bare_gateway_400(hay: &str) -> bool {
    if !has_status_code(hay, "400") || hay.contains('{') {
        return false;
    }
    let Some((_, body)) = hay.split_once("400 bad request") else {
        return false;
    };
    let body = body
        .trim_start()
        .strip_prefix("(request-id:")
        .and_then(|rest| rest.split_once(')').map(|(_, after)| after))
        .unwrap_or(body)
        .trim_start_matches(':')
        .trim();
    body.is_empty() || body == "400 bad request" || body == "bad request" || body.starts_with('<')
}

/// Match HTTP status context, not token counts or parser column numbers.
pub(crate) fn has_status_code(hay: &str, code: &str) -> bool {
    let bytes = hay.as_bytes();
    let mut from = 0;
    while let Some(pos) = hay[from..].find(code) {
        let start = from + pos;
        let end = start + code.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_digit();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_digit();
        let prefix = hay[..start].trim_end_matches(|c: char| {
            c.is_ascii_whitespace() || matches!(c, ':' | '(' | '[' | '=')
        });
        let label = prefix.split_whitespace().next_back().unwrap_or("");
        let status_context = prefix.is_empty()
            || [
                "http",
                "status",
                "error",
                "failed",
                "openai",
                "anthropic",
                "deepseek",
                "responses",
            ]
            .iter()
            .any(|candidate| label.eq_ignore_ascii_case(candidate));
        if left_ok && right_ok && status_context {
            return true;
        }
        from = start + 1;
    }
    false
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    fn model(&self) -> &str;
    async fn generate(&self, opts: GenerateOptions) -> anyhow::Result<Completion>;
    /// Single attempt for callers that own retry progress and cancellation.
    async fn generate_once(&self, opts: GenerateOptions) -> anyhow::Result<Completion> {
        self.generate(opts).await
    }
    /// Single streaming attempt; dropping the bounded receiver cancels its work.
    /// Slow consumers receive an explicit terminal error on overflow, never a partial success.
    /// The consumer owns retries, including midstream failures.
    async fn stream(&self, opts: GenerateOptions) -> anyhow::Result<mpsc::Receiver<StreamEvent>>;

    async fn list_models(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }

    /// Context windows are input-token budgets; backend limits override heuristics.
    async fn list_models_detailed(&self) -> anyhow::Result<Vec<ModelEntry>> {
        Ok(self
            .list_models()
            .await?
            .into_iter()
            .map(|id| {
                let window = context_window_for(&id);
                ModelEntry {
                    id,
                    context_window: Some(window),
                }
            })
            .collect())
    }

    /// Maximum input tokens for the active model, used to size compaction.
    fn context_window(&self) -> usize {
        context_window_for(self.model())
    }
}

/// Estimated context window in tokens. Match specific families first;
/// unknown models use a conservative 128k budget.
pub fn context_window_for(model: &str) -> usize {
    let m = model.to_ascii_lowercase();
    // Explicit window markers override family defaults.
    if m.contains("-1m") || m.ends_with("1m") || m.contains("1m-") {
        return 1_000_000;
    }
    if m.contains("claude") {
        return 200_000;
    }
    if m.contains("gemini") {
        return 1_000_000;
    }
    if is_deepseek_v4(&m) {
        return 1_000_000;
    }
    if m.contains("gpt-5") || m.contains("o3") || m.contains("o4") {
        return 400_000;
    }
    if m.contains("gpt-4.1") {
        return 1_000_000;
    }
    if m.contains("gpt-4") {
        return 128_000;
    }
    128_000
}

/// Output-token ceiling for Anthropic's required `max_tokens` field.
/// Match specific families first; OpenAI may omit the cap.
pub fn max_output_tokens_for(model: &str) -> u32 {
    let m = model.to_ascii_lowercase();
    if m.contains("opus") {
        return 32_000;
    }
    if m.contains("sonnet") || m.contains("claude") {
        return 64_000;
    }
    if is_deepseek_v4(&m) {
        return 384_000;
    }
    16_000
}

/// DeepSeek's V4 API models (`deepseek-flash`, `deepseek-v4-pro`), excluding older 128k ones.
fn is_deepseek_v4(model: &str) -> bool {
    model.contains("deepseek-flash") || model.contains("deepseek-v4")
}

#[cfg(test)]
mod tests {
    use super::*;

    mod policy {
        use super::*;

        #[test]
        fn windows_by_family() {
            assert_eq!(context_window_for("claude-opus-4.8"), 200_000);
            assert_eq!(context_window_for("claude-sonnet-5"), 200_000);
            assert_eq!(context_window_for("gemini-3.1-pro-preview"), 1_000_000);
            assert_eq!(context_window_for("gpt-5.4"), 400_000);
            assert_eq!(context_window_for("gpt-5.3-codex"), 400_000);
            assert_eq!(context_window_for("gpt-4o"), 128_000);
            assert_eq!(context_window_for("gpt-4.1"), 1_000_000);
            assert_eq!(context_window_for("deepseek-flash"), 1_000_000);
            assert_eq!(context_window_for("deepseek-v4-pro"), 1_000_000);
            assert_eq!(context_window_for("deepseek-chat"), 128_000);
            assert_eq!(context_window_for("some-new-llm"), 128_000);
        }

        #[test]
        fn explicit_1m_marker_overrides_family() {
            assert_eq!(context_window_for("claude-opus-1m"), 1_000_000);
            assert_eq!(context_window_for("claude-opus-4.8-1m"), 1_000_000);
        }

        #[test]
        fn anthropic_output_ceiling_by_family() {
            assert_eq!(max_output_tokens_for("claude-opus-4.8"), 32_000);
            assert_eq!(max_output_tokens_for("claude-sonnet-5"), 64_000);
            assert_eq!(max_output_tokens_for("claude-future"), 64_000);
            assert_eq!(max_output_tokens_for("DeepSeek-V4-Pro"), 384_000);
            assert_eq!(max_output_tokens_for("something-else"), 16_000);
        }

        #[test]
        fn provider_labelled_http_statuses_classify_alike() {
            for label in ["openai", "anthropic", "deepseek"] {
                for status in ["429 Too Many Requests", "502 Bad Gateway"] {
                    let message = format!("{label} {status}: try again");
                    assert!(is_transient_error(&message), "{message}");
                }
                let message = format!("{label} 402 Payment Required: Insufficient Balance");
                assert!(!is_transient_error(&message), "{message}");
                let bare_400 = format!("{label} 400 Bad Request: 400 Bad Request\n");
                assert!(is_transient_error(&bare_400), "{bare_400}");
                let bare_400_req_id =
                    format!("{label} 400 Bad Request (request-id: req_123): 400 Bad Request\n");
                assert!(is_transient_error(&bare_400_req_id), "{bare_400_req_id}");
                let api_400 =
                    format!("{label} 400 Bad Request: {{\"error\":{{\"message\":\"bad tool\"}}}}");
                assert!(!is_transient_error(&api_400), "{api_400}");
            }
        }

        #[test]
        fn family_matching_is_case_insensitive_and_specific_first() {
            for (model, expected) in [
                ("vendor/CLAUDE-OPUS-4.8", 200_000),
                ("GPT-4.1-MINI", 1_000_000),
                ("O3-MINI", 400_000),
                ("o4-mini", 400_000),
                ("claude-sonnet-1m-preview", 1_000_000),
                ("", 128_000),
            ] {
                assert_eq!(context_window_for(model), expected, "{model}");
            }
            assert_eq!(max_output_tokens_for("CLAUDE-OPUS-4.8"), 32_000);
            assert_eq!(max_output_tokens_for("CLAUDE-SONNET-5"), 64_000);
            assert_eq!(max_output_tokens_for(""), 16_000);
        }

        #[test]
        fn classifies_token_refresh_transient_413_overflow_and_retry_after() {
            assert!(is_transient_error("token refresh failed (429): slow down"));
            assert!(is_transient_error(
                "copilot token exchange failed (502 Bad Gateway): bad gateway"
            ));
            assert!(is_context_overflow(&anyhow::anyhow!(
                "openai 413 Payload Too Large: body"
            )));
            assert!(is_context_overflow(&anyhow::anyhow!(
                "anthropic error: request_too_large"
            )));
            assert_eq!(
                retry_after_delay("openai 429 [retry-after-ms=3500]: limit"),
                Some(Duration::from_millis(3500))
            );
            assert_eq!(
                retry_after_delay("openai 429 [retry-after-ms=999999]: limit"),
                Some(Duration::from_millis(120_000))
            );
        }
    }

    mod streams {
        use super::*;
        use crate::auth::StaticKey;
        use crate::providers::openai::OpenAiProvider;
        use crate::test_support::http::*;
        use std::sync::Arc;
        use tokio::io::AsyncWriteExt;

        fn chat(base: String, timeouts: StreamTimeouts) -> Arc<dyn Provider> {
            Arc::new(
                OpenAiProvider::with_auth("test".into(), base, Arc::new(StaticKey("test".into())))
                    .with_stream_timeouts(timeouts),
            )
        }

        #[tokio::test]
        async fn startup_error_emits_one_error_without_a_completion() {
            let (tx, mut rx) = stream_channel();
            assert!(start_stream(&tx, Duration::from_secs(1), async {
                anyhow::bail!("credential unavailable")
            })
            .await
            .is_none());
            assert!(
                matches!(rx.try_recv().unwrap(), StreamEvent::Error { message }
                if message == "credential unavailable")
            );
            assert!(matches!(
                rx.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
        }

        #[tokio::test]
        async fn already_closed_receiver_does_not_poll_request() {
            let (tx, rx) = stream_channel();
            drop(rx);
            let polled = std::cell::Cell::new(false);
            let result = start_stream(&tx, Duration::from_secs(1), async {
                polled.set(true);
                anyhow::bail!("must not run")
            })
            .await;
            assert!(result.is_none());
            assert!(!polled.get());
        }

        #[tokio::test]
        async fn dropping_receiver_cancels_startup_future() {
            use std::sync::atomic::{AtomicBool, Ordering};
            struct Cancelled(Arc<AtomicBool>);
            impl Drop for Cancelled {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let entered = Arc::new(tokio::sync::Notify::new());
            let cancelled = Arc::new(AtomicBool::new(false));
            let (tx, rx) = stream_channel();
            let task = {
                let entered = entered.clone();
                let cancelled = cancelled.clone();
                tokio::spawn(async move {
                    start_stream(&tx, Duration::from_secs(120), async move {
                        let _guard = Cancelled(cancelled);
                        entered.notify_one();
                        std::future::pending::<anyhow::Result<reqwest::Response>>().await
                    })
                    .await
                })
            };
            entered.notified().await;
            drop(rx);
            assert!(tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .unwrap()
                .unwrap()
                .is_none());
            assert!(cancelled.load(Ordering::SeqCst));
        }

        #[tokio::test]
        async fn streaming_leaves_http_retries_to_the_consumer() {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                read_request(&mut socket).await;
                socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            });
            assert_error(&collect(chat(base, deadlines())).await);
            tokio::time::timeout(Duration::from_secs(3), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}
