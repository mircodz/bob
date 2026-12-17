use ratatui::text::Line;
use std::borrow::Cow;

/// Remove terminal controls from display text without changing the stored source.
/// Newlines and tabs remain for text layout; buffer symbols need to exclude those too.
pub fn safe_display_text(text: &str) -> Cow<'_, str> {
    DisplaySanitizer::default().text(text)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlState {
    #[default]
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    String {
        osc: bool,
        escape: bool,
    },
}

impl ControlState {
    pub fn accept(&mut self, c: char) -> Option<char> {
        if let Self::String { osc, escape } = *self {
            *self = if matches!(c, '\u{9c}' | '\u{18}' | '\u{1a}')
                || (osc && c == '\u{7}')
                || (escape && c == '\\')
            {
                Self::Text
            } else {
                Self::String {
                    osc,
                    escape: c == '\u{1b}',
                }
            };
            return None;
        }
        match c {
            '\u{1b}' => *self = Self::Escape,
            '\u{9b}' => *self = Self::Csi,
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => {
                *self = Self::String {
                    osc: c == '\u{9d}',
                    escape: false,
                };
            }
            '\u{18}' | '\u{1a}' | '\u{9c}' => *self = Self::Text,
            '\n' | '\t' => return Some(c),
            c if c.is_control() => {}
            _ => match *self {
                Self::Text => return Some(c),
                Self::Escape => {
                    *self = match c {
                        '[' => Self::Csi,
                        ']' | 'P' | 'X' | '^' | '_' => Self::String {
                            osc: c == ']',
                            escape: false,
                        },
                        '\u{20}'..='\u{2f}' => Self::EscapeIntermediate,
                        '\u{30}'..='\u{7e}' => Self::Text,
                        _ => {
                            *self = Self::Text;
                            return Some(c);
                        }
                    };
                }
                Self::EscapeIntermediate => match c {
                    '\u{20}'..='\u{2f}' => {}
                    '\u{30}'..='\u{7e}' => *self = Self::Text,
                    _ => {
                        *self = Self::Text;
                        return Some(c);
                    }
                },
                Self::Csi => match c {
                    '\u{20}'..='\u{3f}' => {}
                    '\u{40}'..='\u{7e}' => *self = Self::Text,
                    _ => {
                        *self = Self::Text;
                        return Some(c);
                    }
                },
                Self::String { .. } => unreachable!(),
            },
        }
        None
    }
}

#[derive(Default)]
struct DisplaySanitizer {
    state: ControlState,
}

impl DisplaySanitizer {
    fn text<'a>(&mut self, text: &'a str) -> Cow<'a, str> {
        if self.state == ControlState::Text
            && !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Cow::Borrowed(text);
        }
        let mut clean = String::with_capacity(text.len());
        for c in text.chars() {
            if let Some(ch) = self.state.accept(c) {
                clean.push(ch);
            }
        }
        Cow::Owned(clean)
    }
}

/// Keep parser-produced controls and sequences split across spans out of display output.
pub fn sanitize_display_lines(lines: &mut [Line<'_>]) {
    let mut sanitizer = DisplaySanitizer::default();
    for line in lines {
        for span in &mut line.spans {
            if let Cow::Owned(clean) = sanitizer.text(span.content.as_ref()) {
                span.content = Cow::Owned(clean);
            }
        }
    }
}
