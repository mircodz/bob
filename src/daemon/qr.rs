use anyhow::{Context, Result};
use qrcode::{Color, QrCode};

/// Render a compact UTF-8 half-block QR code scannable directly from a terminal.
pub fn render_terminal_qr(payload: &str) -> Result<String> {
    let code = QrCode::new(payload.as_bytes()).context("encode pairing QR code")?;
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;
    let is_dark = |x: usize, y: usize| -> bool {
        if x < quiet || y < quiet || x >= width + quiet || y >= width + quiet {
            return false;
        }
        code[(x - quiet, y - quiet)] == Color::Dark
    };

    let mut out = String::new();
    let mut y = 0;
    while y < total {
        out.push_str("  ");
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = if y + 1 < total {
                is_dark(x, y + 1)
            } else {
                false
            };
            // Light terminal background contrast: render dark modules as empty and quiet/light as filled
            // blocks so dark-themed terminals display dark modules against a white QR canvas.
            let ch = match (top, bottom) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            };
            out.push(ch);
        }
        out.push('\n');
        y += 2;
    }
    Ok(out)
}

/// Render a crisp inline SVG QR code suitable for desktop/web pairing dialogs.
pub fn render_svg_qr(payload: &str) -> Result<String> {
    let code = QrCode::new(payload.as_bytes()).context("encode pairing QR code")?;
    let width = code.width();
    let quiet = 3usize;
    let total = width + quiet * 2;

    let mut path = String::with_capacity(width * width * 6);
    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == Color::Dark {
                use std::fmt::Write;
                let _ = write!(path, "M{},{}h1v1h-1z", x + quiet, y + quiet);
            }
        }
    }

    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#ffffff"/><path d="{path}" fill="#0f172a"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_non_empty_qr() {
        let rendered = render_terminal_qr("bobpair://v2?id=abc&token=def&name=test").unwrap();
        assert!(rendered.contains('█'));
        assert!(rendered.lines().count() > 10);
    }

    #[test]
    fn renders_svg_qr() {
        let svg = render_svg_qr("bobpair://v2?id=abc&token=def&name=test").unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("viewBox="));
        assert!(svg.contains("<path d=\"M"));
    }
}
