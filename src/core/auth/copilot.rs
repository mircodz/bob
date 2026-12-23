//! Long-lived GitHub device-flow tokens exchange for short-lived Copilot API tokens.

use super::{
    poll_for_token, request_device_code, AuthStore, Credential, DeviceCode, DeviceFlowConfig,
};

/// The public GitHub OAuth client id used by the Copilot/VS Code integration.
const GITHUB_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const COPILOT_TOKEN_URL: &str = "https://api.github.com/copilot_internal/v2/token";

fn device_flow() -> DeviceFlowConfig {
    DeviceFlowConfig {
        client_id: GITHUB_CLIENT_ID.to_string(),
        scope: "read:user".to_string(),
        device_code_url: DEVICE_CODE_URL.to_string(),
        token_url: TOKEN_URL.to_string(),
    }
}

/// Show the returned code and URL before finishing login.
pub async fn begin_login() -> anyhow::Result<DeviceCode> {
    request_device_code(&device_flow()).await
}

pub async fn finish_login<F: FnMut()>(device: &DeviceCode, on_wait: F) -> anyhow::Result<()> {
    let github_token = poll_for_token(&device_flow(), device, on_wait).await?;
    AuthStore::set_credential(
        "copilot",
        Credential {
            token: github_token,
            refresh_token: None,
            extra: Default::default(),
        },
    )
    .await?;
    Ok(())
}

/// Returns (token, expiry in Unix seconds, API base URL).
/// Use the returned endpoint for Enterprise account routing.
pub async fn fetch_copilot_token(github_token: &str) -> anyhow::Result<(String, u64, String)> {
    let client = super::auth_http_client();
    let res = client
        .get(COPILOT_TOKEN_URL)
        .header("authorization", format!("token {}", github_token))
        .header("user-agent", crate::core::USER_AGENT)
        .header("accept", "application/json")
        .send()
        .await?;
    if !res.status().is_success() {
        anyhow::bail!(
            "copilot token exchange failed ({}); try `bob login copilot` again",
            res.status()
        );
    }
    let v: serde_json::Value = res.json().await?;
    let token = v["token"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("no copilot token in response"))?
        .to_string();
    let expires_at = v["expires_at"].as_u64().unwrap_or(0);
    let api_base = v["endpoints"]["api"]
        .as_str()
        .unwrap_or("https://api.githubcopilot.com")
        .to_string();
    Ok((token, expires_at, api_base))
}

pub fn github_token() -> Option<String> {
    AuthStore::load().get("copilot").map(|c| c.token.clone())
}

/// `/models` limits; embedding models may omit them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelLimits {
    pub id: String,
    /// Total context window (input + output) the backend advertises.
    pub max_context_window_tokens: Option<usize>,
    /// Input budget for compaction, excluding reserved output tokens.
    pub max_prompt_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
    /// `reasoning_effort` values the backend accepts, lowest to highest.
    pub reasoning_efforts: Vec<String>,
    pub supports_messages: bool,
}

/// Returns no limits on failure so callers can use static heuristics.
pub async fn fetch_model_limits(copilot_token: &str, api_base: &str) -> Vec<ModelLimits> {
    let client = super::auth_http_client();
    let res = client
        .get(format!("{}/models", api_base.trim_end_matches('/')))
        .header("authorization", format!("Bearer {}", copilot_token))
        .header("user-agent", crate::core::USER_AGENT)
        .header("editor-version", crate::core::USER_AGENT)
        .header("copilot-integration-id", "vscode-chat")
        .send()
        .await;
    let Ok(res) = res else {
        return Vec::new();
    };
    if !res.status().is_success() {
        return Vec::new();
    }
    let Ok(v) = res.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    parse_model_limits(&v)
}

fn parse_model_limits(v: &serde_json::Value) -> Vec<ModelLimits> {
    v["data"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m["id"].as_str()?.to_string();
                    let limits = &m["capabilities"]["limits"];
                    Some(ModelLimits {
                        id,
                        max_context_window_tokens: limits["max_context_window_tokens"]
                            .as_u64()
                            .map(|n| n as usize),
                        max_prompt_tokens: limits["max_prompt_tokens"].as_u64().map(|n| n as usize),
                        max_output_tokens: limits["max_output_tokens"].as_u64().map(|n| n as usize),
                        supports_messages: m["supported_endpoints"]
                            .as_array()
                            .is_some_and(|paths| paths.iter().any(|path| path == "/v1/messages")),
                        reasoning_efforts: m["capabilities"]["supports"]["reasoning_effort"]
                            .as_array()
                            .map(|levels| {
                                levels
                                    .iter()
                                    .filter_map(|level| level.as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_requires_an_exact_advertised_endpoint() {
        let models = parse_model_limits(&json!({"data": [
            {
                "id": "claude-sonnet-4.6",
                "supported_endpoints": ["/chat/completions", "/v1/messages"],
                "capabilities": {
                    "limits": {"max_prompt_tokens": 12345},
                    "supports": {"reasoning_effort": ["low", "high"]}
                }
            },
            {"id": "missing"},
            {"id": "malformed", "supported_endpoints": "/v1/messages"},
            {"id": "other", "supported_endpoints": [null, "/v1/messages/count_tokens"]}
        ]}));
        assert_eq!(models.len(), 4);
        assert!(models[0].supports_messages);
        assert_eq!(models[0].max_prompt_tokens, Some(12345));
        assert_eq!(models[0].reasoning_efforts, ["low", "high"]);
        assert!(models[1..].iter().all(|model| !model.supports_messages));
    }
}
