use super::{
    state::Draft,
    style::{safe, wrap, Palette},
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use std::sync::Arc;

pub(super) const INPUT_LIMIT: usize = 64 * 1024;
pub(super) const LIMIT_NOTICE: &str = "Input rejected: 64 KiB limit; existing draft preserved.";

pub(super) struct Layout {
    revision: u64,
    cursor: usize,
    width: usize,
    pub rows: Vec<Line<'static>>,
    pub cursor_row: usize,
    pub cursor_col: usize,
}

fn style_composer_line(logical: &str) -> Line<'static> {
    if !logical.contains('@') {
        return Line::raw(logical.to_owned());
    }
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    let bytes = logical.as_bytes();
    while let Some(rel) = logical[cursor..].find('@') {
        let at = cursor + rel;
        let valid_lead = logical[..at].chars().next_back().is_none_or(|c| {
            c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ':' | ';' | '"' | '\'' | '`')
        });
        let rest = &logical[at + 1..];
        let token_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '}' | '"' | '\'' | '`'))
            .unwrap_or(rest.len());
        let token = &rest[..token_len];
        let trimmed = token.trim_end_matches(['.', ',', '!', '?', ';', ':']);
        let looks_like_file = !trimmed.is_empty()
            && (trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty()
                        && !ext.is_empty()
                        && ext.len() <= 10
                        && ext.chars().all(|c| c.is_ascii_alphanumeric())
                }));
        if valid_lead && looks_like_file {
            if at > cursor {
                spans.push(Span::raw(logical[cursor..at].to_owned()));
            }
            let end = at + 1 + trimmed.len();
            spans.push(Span::styled(
                logical[at..end].to_owned(),
                Style::default().fg(Palette::ACCENT()),
            ));
            cursor = end;
        } else {
            let next = (at + 1).min(bytes.len());
            spans.push(Span::raw(logical[cursor..next].to_owned()));
            cursor = next;
        }
    }
    if cursor < logical.len() {
        spans.push(Span::raw(logical[cursor..].to_owned()));
    }
    if spans.is_empty() {
        Line::raw(logical.to_owned())
    } else {
        Line::from(spans)
    }
}

pub(super) fn layout(draft: &mut Draft, width: usize) -> Arc<Layout> {
    let width = width.max(1);
    if let Some(layout) = &draft.layout {
        if (layout.revision, layout.cursor, layout.width) == (draft.revision, draft.cursor, width) {
            return layout.clone();
        }
    }
    let clean_draft = safe(&draft.text);
    let clean_cursor = safe(&draft.text[..draft.cursor]).len();
    let mut rows = Vec::new();
    let mut cursor_row = 0;
    let mut cursor_col = 0;
    let mut start = 0;
    for logical in clean_draft.split('\n') {
        let mut wrapped = wrap(&style_composer_line(logical), width);
        if wrapped
            .last()
            .is_some_and(|(_, line)| line.width() == width)
        {
            wrapped.push((logical.len(), Line::default()));
        }
        for (i, (offset, line)) in wrapped.iter().enumerate() {
            let end = wrapped
                .get(i + 1)
                .map_or(logical.len() + 1, |(offset, _)| *offset);
            let local = clean_cursor.saturating_sub(start);
            if clean_cursor >= start && local >= *offset && local < end && local <= logical.len() {
                cursor_row = rows.len();
                cursor_col = unicode_width::UnicodeWidthStr::width(&logical[*offset..local]);
            }
            rows.push(line.clone());
        }
        start += logical.len() + 1;
    }
    let layout = Arc::new(Layout {
        revision: draft.revision,
        cursor: draft.cursor,
        width,
        rows,
        cursor_row,
        cursor_col,
    });
    draft.layout = Some(layout.clone());
    #[cfg(test)]
    {
        draft.layout_builds += 1;
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::{App, Focus};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tokio::task::JoinSet;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn emacs_word_motion_and_deletion_preserve_unicode() {
        let mut draft = Draft::default();
        draft.insert("αβ café 界");
        draft.key(key(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(&draft.text[draft.cursor..], "界");
        draft.key(key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(draft.text, "αβ 界");
        draft.key(key(KeyCode::Char('a'), KeyModifiers::CONTROL));
        draft.key(key(KeyCode::Char('d'), KeyModifiers::ALT));
        assert_eq!(draft.text, " 界");
        draft.key(key(KeyCode::Char('f'), KeyModifiers::CONTROL));
        draft.key(key(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(draft.text, " ");
    }

    #[test]
    fn multiline_up_down_and_line_editing_preserve_history_at_edges() {
        let mut draft = Draft::default();
        draft.insert("earlier");
        draft.clear();
        draft.insert("alpha beta\ngamma\ndelta epsilon");
        // Cursor is at end of line 3; Up moves to line 2 end (clamped), Up moves to line 1 col 5, Up hits history.
        draft.key(key(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(&draft.text[draft.cursor..], "\ndelta epsilon");
        draft.key(key(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(&draft.text[..draft.cursor], "alpha");
        draft.key(key(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(draft.text, "earlier");
        draft.key(key(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(draft.text, "alpha beta\ngamma\ndelta epsilon");
        // Home / End and Ctrl+A / Ctrl+E stay on the current line.
        draft.key(key(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(&draft.text[draft.cursor..], "delta epsilon");
        draft.key(key(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(draft.cursor, draft.text.len());
        // Move to middle of line 2 and verify Ctrl+K and Ctrl+U operate line-locally.
        draft.key(key(KeyCode::Up, KeyModifiers::NONE));
        draft.key(key(KeyCode::Char('a'), KeyModifiers::CONTROL));
        draft.key(key(KeyCode::Right, KeyModifiers::NONE));
        draft.key(key(KeyCode::Right, KeyModifiers::NONE));
        draft.key(key(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(draft.text, "alpha beta\nga\ndelta epsilon");
        draft.key(key(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(draft.text, "alpha beta\n\ndelta epsilon");
    }

    #[test]
    fn multiline_paste_is_compact_but_resolves_and_survives_history() {
        let mut draft = Draft::default();
        draft.insert("before ");
        draft.paste("α\nβ");
        assert_eq!(draft.text, "before [Pasted text #1 +2 lines]");
        assert_eq!(draft.resolved_text().as_deref(), Some("before α\nβ"));
        draft.clear();
        draft.insert("unfinished");
        draft.key(key(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert_eq!(draft.resolved_text().as_deref(), Some("before α\nβ"));
        draft.key(key(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(draft.text, "unfinished");
    }

    #[test]
    fn paste_limit_is_atomic_and_expansion_is_bounded() {
        let mut draft = Draft::default();
        draft.insert("keep");
        let revision = draft.revision;
        draft.paste(&"x".repeat(INPUT_LIMIT));
        assert_eq!(draft.text, "keep");
        assert_eq!(draft.revision, revision);
        assert!(draft.limit_reached);
        draft.clear();
        draft.paste(&"x".repeat(INPUT_LIMIT / 2 + 1));
        let marker = draft.text.clone();
        let revision = draft.revision;
        let cursor = draft.cursor;
        draft.insert(&marker);
        assert!(draft.limit_reached);
        assert_eq!(draft.text, marker);
        assert_eq!(draft.revision, revision);
        assert_eq!(draft.cursor, cursor);
        assert_eq!(draft.resolved_text(), Some("x".repeat(INPUT_LIMIT / 2 + 1)));
    }

    #[test]
    fn native_backspace_encodings_do_not_insert_control_characters() {
        let mut draft = Draft::default();
        draft.insert("界ab");
        draft.key(key(KeyCode::Char('\u{8}'), KeyModifiers::NONE));
        draft.key(key(KeyCode::Char('\u{7f}'), KeyModifiers::NONE));
        draft.key(key(KeyCode::Char('\u{1b}'), KeyModifiers::NONE));
        assert_eq!(draft.text, "界");
    }

    #[test]
    fn sidebar_toggle_keeps_composer_and_control_p_n_are_history() {
        let mut app = App::new(80);
        let mut jobs = JoinSet::new();
        app.draft_mut().insert("previous");
        app.draft_mut().clear();
        app.draft_mut().insert("draft");
        app.key(key(KeyCode::Char('t'), KeyModifiers::CONTROL), &mut jobs);
        assert!(app.sidebar);
        assert_eq!(app.focus, Focus::Composer);
        app.key(key(KeyCode::Char('P'), KeyModifiers::CONTROL), &mut jobs);
        assert_eq!(app.draft_mut().text, "previous");
        app.key(key(KeyCode::Char('n'), KeyModifiers::CONTROL), &mut jobs);
        assert_eq!(app.draft_mut().text, "draft");
    }

    #[test]
    fn selected_slash_enter_executes_selection_not_prefix() {
        let mut app = App::new(80);
        let mut jobs = JoinSet::new();
        app.draft_mut().insert("/e");
        app.refresh_completion();
        assert!(app.key(key(KeyCode::Enter, KeyModifiers::NONE), &mut jobs));
        assert_eq!(app.draft_mut().text, "/exit");
    }

    #[test]
    fn invalidated_permission_does_not_accept_slash_completion() {
        let mut app = App::new(80);
        let mut jobs = JoinSet::new();
        app.draft_mut().insert("/e");
        app.refresh_completion();
        app.focus = Focus::PermissionInvalidated;
        assert!(!app.key(key(KeyCode::Enter, KeyModifiers::NONE), &mut jobs));
        assert_eq!(app.draft_mut().text, "/e");
    }
}
