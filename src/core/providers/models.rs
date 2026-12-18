use crate::core::providers::provider::{context_window_for, max_output_tokens_for};

#[derive(Clone, Debug)]
pub struct ModelSpec {
    pub provider: String,
    pub model: String,
    /// Max input tokens (context window).
    pub context_window: usize,
    /// Default max output tokens for this model (Anthropic requires a value; the
    /// OpenAI providers may omit their cap, but this is the recovery ceiling).
    pub max_output: u32,
}

impl ModelSpec {
    /// Parse a `"provider/model"` (or bare `"provider"`) spec string and resolve
    /// its capabilities. A bare provider leaves `model` empty for the provider to
    /// fill with its own default. Also accepts the legacy `"provider:model"` form.
    pub fn parse(spec: &str) -> ModelSpec {
        let sep = spec.find(['/', ':']);
        let (provider, model) = match sep {
            Some(i) => (&spec[..i], spec[i + 1..].trim()),
            None => (spec, ""),
        };
        ModelSpec::new(provider, model)
    }

    pub fn new(provider: &str, model: &str) -> ModelSpec {
        ModelSpec {
            provider: provider.to_string(),
            model: model.to_string(),
            context_window: context_window_for(model),
            max_output: max_output_tokens_for(model),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_splits_provider_and_model() {
        let s = ModelSpec::parse("anthropic/claude-opus-4.8");
        assert_eq!(s.provider, "anthropic");
        assert_eq!(s.model, "claude-opus-4.8");
        assert_eq!(s.context_window, 200_000);

        let c = ModelSpec::parse("openai:gpt-4o");
        assert_eq!(c.provider, "openai");
        assert_eq!(c.model, "gpt-4o");
    }

    #[test]
    fn parsing_preserves_model_suffixes_and_resolves_capabilities() {
        for (input, provider, model, window, output) in [
            (
                "openai/  gpt-5.6-sol  ",
                "openai",
                "gpt-5.6-sol",
                400_000,
                16_000,
            ),
            (
                "copilot:vendor/model:preview",
                "copilot",
                "vendor/model:preview",
                128_000,
                16_000,
            ),
            (
                "anthropic/CLAUDE-OPUS-1M",
                "anthropic",
                "CLAUDE-OPUS-1M",
                1_000_000,
                32_000,
            ),
            (
                "openai/日本語:preview",
                "openai",
                "日本語:preview",
                128_000,
                16_000,
            ),
            ("anthropic", "anthropic", "", 128_000, 16_000),
            (
                "deepseek/deepseek-v4-pro",
                "deepseek",
                "deepseek-v4-pro",
                1_000_000,
                384_000,
            ),
            ("openai:", "openai", "", 128_000, 16_000),
        ] {
            let spec = ModelSpec::parse(input);
            assert_eq!(spec.provider, provider, "{input}");
            assert_eq!(spec.model, model, "{input}");
            assert_eq!(spec.context_window, window, "{input}");
            assert_eq!(spec.max_output, output, "{input}");
        }
    }
}
