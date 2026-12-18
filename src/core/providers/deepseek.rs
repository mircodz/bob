//! DeepSeek's OpenAI-compatible Chat Completions API. DeepSeek has no OAuth login,
//! only API keys from https://platform.deepseek.com/api_keys.

use crate::core::auth::StaticKey;
use crate::core::providers::openai::OpenAiProvider;
use crate::core::providers::provider::{Provider, StreamTimeouts};
use std::sync::Arc;

const BASE_URL: &str = "https://api.deepseek.com";
const DEFAULT_MODEL: &str = "deepseek-flash";
const API_KEY_VAR: &str = "DEEPSEEK_API_KEY";
/// DeepSeek accepts `max` above `high`; it maps `medium` to `high` itself.
const REASONING_EFFORTS: [&str; 4] = ["low", "medium", "high", "max"];

pub(crate) async fn create_with_options(
    model: Option<String>,
    timeouts: StreamTimeouts,
) -> anyhow::Result<Arc<dyn Provider>> {
    let stored = crate::core::auth::AuthStore::load()
        .get("deepseek")
        .filter(|c| !c.token.is_empty())
        .map(|c| (c.token.clone(), c.base_url().map(str::to_string)));
    let (key, base_url) = match stored {
        Some((token, base_url)) => (api_key(Some(token))?, base_url),
        None => (api_key(std::env::var(API_KEY_VAR).ok())?, None),
    };
    Ok(Arc::new(provider_with_base_url(
        model,
        key,
        base_url.unwrap_or_else(|| BASE_URL.to_string()),
        timeouts,
    )))
}

#[cfg(test)]
fn provider(model: Option<String>, key: String, timeouts: StreamTimeouts) -> OpenAiProvider {
    provider_with_base_url(model, key, BASE_URL.to_string(), timeouts)
}

fn provider_with_base_url(
    model: Option<String>,
    key: String,
    base_url: String,
    timeouts: StreamTimeouts,
) -> OpenAiProvider {
    OpenAiProvider::with_auth(
        model.unwrap_or_else(|| DEFAULT_MODEL.to_string()),
        base_url,
        Arc::new(StaticKey(key)),
    )
    .with_deepseek_dialect()
    .with_reasoning_efforts(REASONING_EFFORTS.map(String::from).to_vec())
    .with_stream_timeouts(timeouts)
}

fn api_key(env: Option<String>) -> anyhow::Result<String> {
    env.filter(|key| !key.is_empty()).ok_or_else(|| {
        anyhow::anyhow!(
            "no DeepSeek API key — set {API_KEY_VAR} (create one at https://platform.deepseek.com/api_keys)"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_comes_from_the_environment_and_a_missing_key_explains_where_to_get_one() {
        assert_eq!(api_key(Some("env".into())).unwrap(), "env");
        for env in [None, Some(String::new())] {
            let error = api_key(env).unwrap_err().to_string();
            assert!(error.contains(API_KEY_VAR), "{error}");
            assert!(error.contains("platform.deepseek.com"), "{error}");
        }
    }

    #[test]
    fn defaults_to_flash_with_its_1m_window_and_deepseek_labels() {
        let flash = provider(None, "test".into(), StreamTimeouts::default());
        assert_eq!(flash.name(), "deepseek");
        assert_eq!(flash.model(), "deepseek-flash");
        assert_eq!(flash.context_window(), 1_000_000);
        let pro = provider(
            Some("deepseek-v4-pro".into()),
            "test".into(),
            StreamTimeouts::default(),
        );
        assert_eq!(pro.model(), "deepseek-v4-pro");
        assert_eq!(pro.context_window(), 1_000_000);
    }
}
