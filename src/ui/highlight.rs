use super::sanitize::safe_display_text;
use once_cell::sync::Lazy;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::collections::HashMap;
use std::sync::Mutex;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, ThemeSet};
use syntect::parsing::SyntaxSet;

struct Highlighter {
    syntaxes: SyntaxSet,
    themes: ThemeSet,
}

static HIGHLIGHTER: Lazy<Highlighter> = Lazy::new(|| Highlighter {
    syntaxes: SyntaxSet::load_defaults_newlines(),
    themes: ThemeSet::load_defaults(),
});

static WARM_UP: std::sync::Once = std::sync::Once::new();

/// Preload syntax and theme tables off the UI thread so the first highlighted
/// code block does not stall interactive rendering.
pub fn warm_up() {
    WARM_UP.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("bob-syntect".into())
            .spawn(|| {
                let _ = &*HIGHLIGHTER;
            });
    });
}

const HIGHLIGHT_LINE_BYTES: usize = 2048;
const HIGHLIGHT_BLOCK_BYTES: usize = 256 * 1024;

/// Source bytes kept per memo generation; the highlighted spans take several
/// times that. Transcript rebuilds (new entries, resizes, toggling the
/// sidebar) highlight the same code again, and syntect is far slower than the
/// rest of a rebuild.
const MEMO_BYTES: usize = 1 << 20;

struct Memo<V> {
    theme: u64,
    bytes: usize,
    current: HashMap<(String, String), V>,
    previous: HashMap<(String, String), V>,
}
impl<V: Clone> Memo<V> {
    fn new() -> Mutex<Self> {
        Mutex::new(Self {
            theme: 0,
            bytes: 0,
            current: HashMap::new(),
            previous: HashMap::new(),
        })
    }
}

static LINES: Lazy<Mutex<Memo<Vec<Span<'static>>>>> = Lazy::new(Memo::new);
static BLOCKS: Lazy<Mutex<Memo<Vec<Line<'static>>>>> = Lazy::new(Memo::new);

fn memoized<V: Clone>(
    memo: &Mutex<Memo<V>>,
    code: &str,
    lang: &str,
    compute: fn(&str, &str) -> V,
) -> V {
    let theme = super::theme::generation();
    let key = (lang.to_owned(), code.to_owned());
    {
        let mut memo = memo.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if memo.theme != theme {
            memo.theme = theme;
            memo.bytes = 0;
            memo.current.clear();
            memo.previous.clear();
        }
        if let Some(value) = memo.current.get(&key) {
            return value.clone();
        }
        if let Some(value) = memo.previous.remove(&key) {
            memo.bytes += key.0.len() + key.1.len();
            memo.current.insert(key, value.clone());
            return value;
        }
    }
    let value = compute(code, lang);
    let mut memo = memo.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if memo.theme == theme {
        if memo.bytes > MEMO_BYTES {
            memo.previous = std::mem::take(&mut memo.current);
            memo.bytes = 0;
        }
        memo.bytes += key.0.len() + key.1.len();
        memo.previous.remove(&key);
        memo.current.insert(key, value.clone());
    }
    value
}

pub fn highlight(code: &str, lang: &str) -> Vec<Line<'static>> {
    memoized(&BLOCKS, code, lang, highlight_block)
}

fn highlight_block(code: &str, lang: &str) -> Vec<Line<'static>> {
    let code = safe_display_text(code);
    if code.len() > HIGHLIGHT_BLOCK_BYTES
        || code
            .split('\n')
            .any(|line| line.len() > HIGHLIGHT_LINE_BYTES)
    {
        return plain(&code);
    }
    let hl = &*HIGHLIGHTER;
    let theme = active_theme(&hl.themes);

    let syntax = lang_syntax(&hl.syntaxes, lang);
    let syntax = match syntax {
        Some(s) => s,
        None => return plain(&code),
    };

    let mut h = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for line in code.split('\n') {
        // syntect wants the trailing newline for correct state.
        let with_nl = format!("{}\n", line);
        match h.highlight_line(&with_nl, &hl.syntaxes) {
            Ok(ranges) => {
                let spans: Vec<Span<'static>> = ranges
                    .iter()
                    .map(|(style, text)| {
                        let mut s = Style::default().fg(syntect_color(style.foreground));
                        if style.font_style.contains(FontStyle::BOLD) {
                            s = s.add_modifier(ratatui::style::Modifier::BOLD);
                        }
                        if style.font_style.contains(FontStyle::ITALIC) {
                            s = s.add_modifier(ratatui::style::Modifier::ITALIC);
                        }
                        Span::styled(text.trim_end_matches('\n').to_string(), s)
                    })
                    .collect();
                out.push(Line::from(spans));
            }
            Err(_) => out.push(Line::from(line.to_string())),
        }
    }
    if matches!(out.last(), Some(l) if l.width() == 0) {
        out.pop();
    }
    out
}

fn lang_syntax<'a>(
    syntaxes: &'a SyntaxSet,
    lang: &str,
) -> Option<&'a syntect::parsing::SyntaxReference> {
    if lang.is_empty() {
        return None;
    }
    if let Some(s) = syntaxes.find_syntax_by_token(lang) {
        return Some(s);
    }
    if let Some(s) = syntaxes.find_syntax_by_extension(lang) {
        return Some(s);
    }
    let ext = lang.rsplit(['/', '.']).next().unwrap_or(lang);
    syntaxes.find_syntax_by_extension(ext)
}

pub fn highlight_line(code: &str, lang: &str) -> Vec<Span<'static>> {
    memoized(&LINES, code, lang, highlight_single)
}

fn highlight_single(code: &str, lang: &str) -> Vec<Span<'static>> {
    let code = safe_display_text(code);
    if code.len() > HIGHLIGHT_LINE_BYTES {
        return vec![Span::styled(
            code.to_string(),
            Style::default().fg(super::theme::Palette::CODE_DEFAULT()),
        )];
    }
    let hl = &*HIGHLIGHTER;
    let theme = active_theme(&hl.themes);
    let syntax = match lang_syntax(&hl.syntaxes, lang) {
        Some(s) => s,
        None => {
            return vec![Span::styled(
                code.to_string(),
                Style::default().fg(super::theme::Palette::CODE_DEFAULT()),
            )]
        }
    };
    let mut h = HighlightLines::new(syntax, theme);
    let with_nl = format!("{}\n", code);
    match h.highlight_line(&with_nl, &hl.syntaxes) {
        Ok(ranges) => ranges
            .iter()
            .map(|(style, text)| {
                let mut s = Style::default().fg(syntect_color(style.foreground));
                if style.font_style.contains(FontStyle::BOLD) {
                    s = s.add_modifier(ratatui::style::Modifier::BOLD);
                }
                if style.font_style.contains(FontStyle::ITALIC) {
                    s = s.add_modifier(ratatui::style::Modifier::ITALIC);
                }
                Span::styled(text.trim_end_matches('\n').to_string(), s)
            })
            .collect(),
        Err(_) => vec![Span::styled(
            code.to_string(),
            Style::default().fg(super::theme::Palette::CODE_DEFAULT()),
        )],
    }
}

fn plain(code: &str) -> Vec<Line<'static>> {
    code.split('\n')
        .map(|l| {
            Line::from(Span::styled(
                l.to_string(),
                Style::default().fg(super::theme::Palette::CODE_DEFAULT()),
            ))
        })
        .collect()
}

fn active_theme(themes: &ThemeSet) -> &syntect::highlighting::Theme {
    let name = syntect_theme_name(super::theme::Palette::BG());
    themes
        .themes
        .get(name)
        .unwrap_or_else(|| &themes.themes["base16-eighties.dark"])
}

fn syntect_theme_name(bg: Color) -> &'static str {
    if is_light_bg(bg) {
        "InspiredGitHub"
    } else {
        "base16-eighties.dark"
    }
}

fn is_light_bg(bg: Color) -> bool {
    match bg {
        Color::Rgb(r, g, b) => {
            u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 >= 128_000
        }
        _ => false,
    }
}

fn syntect_color(c: syntect::highlighting::Color) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_syntax_is_plain_without_losing_or_splitting_source() {
        let source = format!("printf {}", "界x".repeat(25000));
        let highlighted = highlight_line(&source, "sh");
        assert_eq!(highlighted.len(), 1);
        assert_eq!(highlighted[0].content, source);
        assert_eq!(
            highlighted[0].style.fg,
            Some(super::super::theme::Palette::CODE_DEFAULT())
        );
        let block = format!("fn main() {{\n{source}\n}}");
        assert_eq!(highlight(&block, "rust"), plain(&block));
        let many = "let value = 1;\n".repeat(20000);
        assert_eq!(highlight(&many, "rust"), plain(&many));
    }

    #[test]
    fn language_tokens_extensions_and_paths_share_syntax_and_preserve_source() {
        let code = "let café = \"日本語\";";
        let expected = highlight_line(code, "rust");
        assert_eq!(
            expected
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            code
        );
        for language in ["rs", "src/main.rs", "nested/path/main.rs"] {
            assert_eq!(highlight_line(code, language), expected, "{language}");
        }
        let plain = highlight_line(code, "not-a-real-language");
        assert_eq!(plain.len(), 1);
        assert_eq!(plain[0].content, code);
        assert_eq!(
            plain[0].style.fg,
            Some(super::super::theme::Palette::CODE_DEFAULT())
        );
        assert_ne!(
            expected, plain,
            "recognized syntax must actually add highlighting"
        );
    }

    #[test]
    fn highlighting_strips_controls_before_syntax_splitting_and_preserves_styles() {
        let clean = "let café = \"日本語\";";
        let raw = format!("\u{1b}[31m{clean}\u{1b}[0m\u{9d}52;c;payload\u{9c}");
        for lang in ["rust", "sh", "unknown-language"] {
            assert_eq!(highlight_line(&raw, lang), highlight_line(clean, lang));
            assert_eq!(highlight(&raw, lang), highlight(clean, lang));
            assert_eq!(
                highlight(&format!("{raw}\n\t{clean}"), lang),
                highlight(&format!("{clean}\n\t{clean}"), lang)
            );
        }
    }

    #[test]
    fn light_and_dark_themes_select_matching_syntect_themes() {
        let hl = &*HIGHLIGHTER;
        assert!(hl.themes.themes.contains_key("InspiredGitHub"));
        assert!(hl.themes.themes.contains_key("base16-eighties.dark"));
        for name in [
            "light",
            "catppuccin-latte",
            "solarized-light",
            "github-light",
        ] {
            assert_eq!(
                syntect_theme_name(super::super::theme::Theme::by_name(name).bg),
                "InspiredGitHub",
                "{name}"
            );
        }
        for name in [
            "dark",
            "catppuccin",
            "catppuccin-macchiato",
            "catppuccin-frappe",
            "base16-dark",
            "solarized-dark",
            "github-dark",
        ] {
            assert_eq!(
                syntect_theme_name(super::super::theme::Theme::by_name(name).bg),
                "base16-eighties.dark",
                "{name}"
            );
        }
    }
}
