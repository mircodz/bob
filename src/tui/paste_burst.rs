use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Duration;
use tokio::time::Instant;

/// Maximum gap between consecutive keystrokes in a paste burst.
const CHAR_INTERVAL: Duration = Duration::from_millis(12);
/// Idle time after the last burst key before flushing buffered text.
const IDLE_FLUSH: Duration = Duration::from_millis(20);
/// Cap burst buffering above `Draft::paste`'s 64 KiB `INPUT_LIMIT` so an unbounded paste never buffers indefinitely.
const MAX_BUFFER_BYTES: usize = 128 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Output {
    Key(KeyEvent),
    Paste(String),
}

/// Detects rapid key-event bursts on terminals without bracketed paste (such as
/// Windows console `INPUT_RECORD` mode) so pasted newlines stay inside the paste
/// instead of submitting prompts or confirming approvals.
#[derive(Default)]
pub(super) struct PasteBurst {
    first: Option<KeyEvent>,
    buffer: String,
    last_at: Option<Instant>,
    burst: bool,
}

impl PasteBurst {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.last_at.map(|at| at + IDLE_FLUSH)
    }

    pub(super) fn flush_if_due(&mut self, now: Instant) -> Option<Output> {
        if self.deadline().is_some_and(|at| now >= at) {
            self.flush()
        } else {
            None
        }
    }

    pub(super) fn flush(&mut self) -> Option<Output> {
        self.last_at = None;
        let was_burst = std::mem::replace(&mut self.burst, false);
        let first = self.first.take();
        if self.buffer.is_empty() {
            return first.map(Output::Key);
        }
        let text = std::mem::take(&mut self.buffer);
        if was_burst || first.is_none() {
            Some(Output::Paste(text))
        } else {
            first.map(Output::Key)
        }
    }

    /// Feed one non-release key event. Returns zero, one, or two outputs (for example,
    /// a flushed pending burst followed by an interrupting control/navigation key).
    pub(super) fn on_key(&mut self, key: KeyEvent, now: Instant) -> Vec<Output> {
        let mut out = Vec::new();
        let within_burst = self
            .last_at
            .is_some_and(|at| now.saturating_duration_since(at) <= CHAR_INTERVAL);

        if !within_burst {
            if let Some(flushed) = self.flush() {
                out.push(flushed);
            }
        }

        let plain_mods = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let eligible_char = match key.code {
            KeyCode::Char(c) if plain_mods => Some(c),
            KeyCode::Enter
                if plain_mods && (self.burst || (within_burst && self.first.is_some())) =>
            {
                Some('\n')
            }
            KeyCode::Tab if plain_mods && self.burst => Some('\t'),
            _ => None,
        };

        let Some(ch) = eligible_char else {
            if let Some(flushed) = self.flush() {
                out.push(flushed);
            }
            out.push(Output::Key(key));
            return out;
        };

        if self.first.is_none() && !self.burst {
            self.first = Some(key);
            self.buffer.push(ch);
            self.last_at = Some(now);
            return out;
        }

        self.burst = true;
        self.first = None;
        self.buffer.push(ch);
        self.last_at = Some(now);
        if self.buffer.len() >= MAX_BUFFER_BYTES {
            if let Some(flushed) = self.flush() {
                out.push(flushed);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventKind;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press)
    }

    #[test]
    fn standalone_enter_passes_through_immediately() {
        let mut detector = PasteBurst::default();
        let start = Instant::now();
        assert_eq!(
            detector.on_key(key(KeyCode::Enter), start),
            vec![Output::Key(key(KeyCode::Enter))]
        );
        assert!(detector.deadline().is_none());
    }

    #[test]
    fn slow_typing_emits_individual_keys() {
        let mut detector = PasteBurst::default();
        let t0 = Instant::now();
        assert!(detector.on_key(key(KeyCode::Char('a')), t0).is_empty());
        let t1 = t0 + Duration::from_millis(50);
        assert_eq!(
            detector.on_key(key(KeyCode::Char('b')), t1),
            vec![Output::Key(key(KeyCode::Char('a')))]
        );
        let t2 = t1 + Duration::from_millis(50);
        assert_eq!(
            detector.flush_if_due(t2),
            Some(Output::Key(key(KeyCode::Char('b'))))
        );
    }

    #[test]
    fn fast_multiline_burst_becomes_paste_without_submitting_enter() {
        let mut detector = PasteBurst::default();
        let mut now = Instant::now();
        let seq = [
            KeyCode::Char('1'),
            KeyCode::Enter,
            KeyCode::Char('l'),
            KeyCode::Char('i'),
            KeyCode::Char('n'),
            KeyCode::Char('e'),
            KeyCode::Char('2'),
            KeyCode::Enter,
        ];
        for code in seq {
            assert!(detector.on_key(key(code), now).is_empty());
            now += Duration::from_millis(2);
        }
        assert_eq!(
            detector.flush_if_due(now + IDLE_FLUSH),
            Some(Output::Paste("1\nline2\n".into()))
        );
    }

    #[test]
    fn interrupting_control_key_flushes_burst_before_passing_key() {
        let mut detector = PasteBurst::default();
        let t0 = Instant::now();
        assert!(detector.on_key(key(KeyCode::Char('h')), t0).is_empty());
        assert!(detector
            .on_key(key(KeyCode::Char('i')), t0 + Duration::from_millis(2))
            .is_empty());
        let esc = key(KeyCode::Esc);
        assert_eq!(
            detector.on_key(esc, t0 + Duration::from_millis(4)),
            vec![Output::Paste("hi".into()), Output::Key(esc)]
        );
    }
}
