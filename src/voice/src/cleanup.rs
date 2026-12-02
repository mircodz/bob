//! Post-transcription text cleanup.
//!
//! Raw ASR output is usually lowercase, unpunctuated, and full of disfluencies
//! ("um", "uh"). A cleanup pass is what makes dictation feel polished.

/// Transforms a raw transcript into final text to inject.
///
/// `Send + Sync` so a `Voice` (which owns its cleanup) can be shared across
/// threads via `Arc` — needed to drive a background dictation session.
pub trait Cleanup: Send + Sync {
    fn clean(&self, raw: &str) -> String;
}

/// Fast, dependency-free tidy: strip fillers, collapse whitespace, capitalize
/// sentence starts, ensure terminal punctuation.
pub struct RuleBasedCleanup {
    fillers: Vec<&'static str>,
}

impl Default for RuleBasedCleanup {
    fn default() -> Self {
        Self {
            fillers: vec!["um", "uh", "erm", "uhh", "umm", "hmm"],
        }
    }
}

impl Cleanup for RuleBasedCleanup {
    fn clean(&self, raw: &str) -> String {
        // Drop filler tokens (whole-word, case-insensitive).
        let kept: Vec<&str> = raw
            .split_whitespace()
            .filter(|w| {
                let bare = w
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase();
                !self.fillers.contains(&bare.as_str())
            })
            .collect();
        let mut text = kept.join(" ");

        // Capitalize the first alphabetic char.
        if let Some(pos) = text.find(|c: char| c.is_alphabetic()) {
            let mut chars: Vec<char> = text.chars().collect();
            let idx = text[..pos].chars().count();
            chars[idx] = chars[idx].to_ascii_uppercase();
            text = chars.into_iter().collect();
        }

        // Ensure terminal punctuation.
        if !text.is_empty() && !text.ends_with(['.', '!', '?', ',', ':']) {
            text.push('.');
        }
        text
    }
}
