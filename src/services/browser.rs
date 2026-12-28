use super::{outcome, Services};
use crate::kernel::{EffectClass, Invocation, ThreadId, ToolDescriptor, ToolOutcome};
use crate::types::ToolSpec;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

const MAX_URL_BYTES: usize = 2048;

pub(super) fn descriptor() -> ToolDescriptor {
    ToolDescriptor {
        effect: EffectClass::Write,
        spec: ToolSpec {
            name: "open_browser".into(),
            description: "When the user asks for a sidebar preview, request that Bob Desktop open a local HTTP(S) URL (localhost, 127.0.0.1 or [::1]). Requires local confirmation; does not read, control or verify the page.".into(),
            input_schema: json!({
                "type":"object", "additionalProperties":false, "required":["url"],
                "properties":{"url":{"type":"string","minLength":1,"maxLength":MAX_URL_BYTES}}
            }),
        },
    }
}

pub(super) struct Target {
    root: ThreadId,
    generation: String,
    // Only this independent nonce, not the desktop's token, enters persisted preparations.
    activation: String,
    send: Box<dyn Fn(String, String) -> Result<()> + Send>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub(super) url: String,
    activation: String,
}

fn validate(invocation: &Invocation) -> Result<String> {
    ensure!(invocation.name == "open_browser", "browser tool changed");
    let url = invocation
        .input
        .as_object()
        .filter(|input| input.len() == 1)
        .and_then(|input| input.get("url")?.as_str())
        .context("expected only a URL string named url")?
        .to_owned();
    ensure!(
        url.len() <= MAX_URL_BYTES
            && !url.contains('\\')
            && !url.chars().any(|c| c.is_whitespace() || c.is_control()),
        "expected a URL up to {MAX_URL_BYTES} bytes without spaces, controls or backslashes"
    );
    let parsed = reqwest::Url::parse(&url)?;
    // Check the literal authority too: URL parsers normalize empty userinfo,
    // percent escapes, extra slashes and non-canonical IPv4 spellings.
    let (_, rest) = url
        .split_once("://")
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case(parsed.scheme()))
        .context("expected an absolute URL")?;
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let host = parsed.host_str().context("expected a local host")?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && matches!(host, "localhost" | "127.0.0.1" | "[::1]")
            && (authority == host
                || authority
                    .strip_prefix(host)
                    .and_then(|suffix| suffix.strip_prefix(':'))
                    .is_some_and(|port| {
                        port.bytes().all(|b| b.is_ascii_digit())
                            && port.parse::<u16>().is_ok_and(|n| n != 0)
                    })),
        "use HTTP(S) with localhost, 127.0.0.1 or [::1], no credentials and a valid port"
    );
    Ok(url)
}

impl Services {
    pub(crate) fn enable_browser(
        &self,
        root: ThreadId,
        generation: String,
        send: impl Fn(String, String) -> Result<()> + Send + 'static,
    ) {
        *self.browser.lock().unwrap() = Some(Target {
            root,
            generation,
            activation: Uuid::new_v4().to_string(),
            send: Box::new(send),
        });
    }

    pub(crate) fn disable_browser(&self, generation: Option<&str>) -> bool {
        self.browser
            .lock()
            .unwrap()
            .take_if(|target| generation.is_none_or(|g| target.generation == g))
            .is_some()
    }

    pub(super) fn prepare_browser(&self, invocation: &Invocation) -> Result<Request> {
        let url = validate(invocation)?;
        let guard = self.browser.lock().unwrap();
        let target = guard.as_ref().context("desktop preview is inactive")?;
        ensure!(target.root == invocation.thread_id, "main agent only");
        Ok(Request {
            url,
            activation: target.activation.clone(),
        })
    }

    pub(super) fn request_browser(
        &self,
        invocation: &Invocation,
        request: Request,
    ) -> Result<ToolOutcome> {
        ensure!(request.url == validate(invocation)?, "browser URL changed");
        let guard = self.browser.lock().unwrap();
        let target = guard.as_ref().context("desktop preview is inactive")?;
        ensure!(
            target.activation == request.activation && target.root == invocation.thread_id,
            "desktop preview session changed"
        );
        (target.send)(invocation.operation_id.0.clone(), request.url)?;
        Ok(outcome(
            "Requested a sidebar preview in Bob Desktop. Navigation is not confirmed.".into(),
        ))
    }
}
