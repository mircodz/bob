//! Native clipboard transfer, or an explicitly unconfirmed terminal request.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(unix, not(target_os = "macos")))]
mod unix;
#[cfg(windows)]
mod windows;

pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_IMAGES: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardImage {
    pub media_type: String,
    pub filename: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipboardContent {
    Empty,
    Images(Vec<ClipboardImage>),
    Text(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyOutcome {
    NativeCopied,
    TerminalRequestSent,
}

impl CopyOutcome {
    pub fn notice(self) -> &'static str {
        match self {
            Self::NativeCopied => "Copied last message to clipboard.",
            Self::TerminalRequestSent => {
                "Clipboard request sent to terminal; acceptance is unconfirmed."
            }
        }
    }
}

pub fn copy(text: &str) -> io::Result<CopyOutcome> {
    #[cfg(windows)]
    {
        windows::copy(text)
    }
    #[cfg(not(windows))]
    {
        osc52_copy(text)
    }
}

/// Reads the native OS clipboard, preferring copied image files and raw image data
/// (PNG, JPEG, WebP, GIF, or converted TIFF/DIB bitmaps) before plain UTF-8 text.
pub fn read() -> io::Result<ClipboardContent> {
    #[cfg(target_os = "macos")]
    {
        macos::read()
    }
    #[cfg(windows)]
    {
        windows::read()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        unix::read()
    }
}

pub fn detect_image_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub fn filename_for_media_type(media_type: &str) -> &'static str {
    match media_type {
        "image/jpeg" | "image/jpg" => "clipboard.jpg",
        "image/webp" => "clipboard.webp",
        "image/gif" => "clipboard.gif",
        _ => "clipboard.png",
    }
}

pub fn decode_file_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.len() > 4096 {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let decoded = percent_decode_utf8(rest)?;
        #[cfg(windows)]
        if let Some(win) = decoded.strip_prefix('/') {
            if win.as_bytes().get(1) == Some(&b':') {
                return Some(win.to_owned());
            }
        }
        return Some(decoded);
    }
    if trimmed.len() >= 2
        && ((trimmed.starts_with('\'') && trimmed.ends_with('\''))
            || (trimmed.starts_with('"') && trimmed.ends_with('"')))
    {
        return Some(trimmed[1..trimmed.len() - 1].to_owned());
    }
    #[cfg(unix)]
    {
        if trimmed.contains('\\') {
            let mut out = String::with_capacity(trimmed.len());
            let mut chars = trimmed.chars();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    } else {
                        out.push('\\');
                    }
                } else {
                    out.push(ch);
                }
            }
            return Some(out);
        }
    }
    Some(trimmed.to_owned())
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn expand_tilde_path(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

pub fn read_image_file(path: &Path) -> io::Result<ClipboardImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported image file extension: .{ext}"),
        ));
    }
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Image file is empty or not a regular file",
        ));
    }
    if meta.len() as usize > MAX_IMAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Image exceeds 10 MiB limit.",
        ));
    }
    let bytes = std::fs::read(path)?;
    let Some(media_type) = detect_image_magic(&bytes) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "File contents are not a supported PNG, JPEG, WebP, or GIF image.",
        ));
    };
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("image")
        .to_owned();
    Ok(ClipboardImage {
        media_type: media_type.to_owned(),
        filename,
        bytes,
    })
}

pub fn try_load_image_from_text(raw: &str) -> Option<ClipboardImage> {
    let candidate = decode_file_path(raw)?;
    let path = expand_tilde_path(&candidate);
    read_image_file(&path).ok()
}

pub fn read_image_files(paths: &[String]) -> io::Result<Vec<ClipboardImage>> {
    let mut images = Vec::new();
    let mut last_err = None;
    for raw in paths {
        if images.len() >= MAX_IMAGES {
            break;
        }
        let decoded = decode_file_path(raw).unwrap_or_else(|| raw.clone());
        let path = expand_tilde_path(&decoded);
        match read_image_file(&path) {
            Ok(img) => images.push(img),
            Err(err) => last_err = Some(err),
        }
    }
    if images.is_empty() {
        if let Some(err) = last_err {
            return Err(err);
        }
    }
    Ok(images)
}

/// Explicit terminal/remote route; never used as a silent native fallback.
pub fn osc52_copy(text: &str) -> io::Result<CopyOutcome> {
    osc52_copy_to(text, &mut io::stdout().lock())
}

fn osc52_copy_to(text: &str, output: &mut impl Write) -> io::Result<CopyOutcome> {
    let b64 = base64_encode(text.as_bytes());
    write!(output, "\x1b]52;c;{b64}\x07")?;
    output.flush()?;
    Ok(CopyOutcome::TerminalRequestSent)
}

#[cfg(any(windows, test))]
fn unicode_text(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Clipboard text contains an interior NUL",
        ));
    }
    Ok(text.encode_utf16().chain(Some(0)).collect())
}

pub fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if cleaned.is_empty() {
        return Some(Vec::new());
    }
    if !cleaned.len().is_multiple_of(4) {
        return None;
    }
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    for chunk in cleaned.as_chunks::<4>().0.iter() {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        if pad2 && !pad3 {
            return None;
        }
        let c = if pad2 { 0 } else { val(chunk[2])? };
        let d = if pad3 { 0 } else { val(chunk[3])? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if !pad2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if !pad3 {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

/// Parses a Win32 `CF_HDROP` (`DROPFILES`) byte buffer into file path strings.
#[cfg(any(windows, test))]
pub(crate) fn parse_dropfiles(raw: &[u8]) -> Vec<String> {
    if raw.len() < 20 {
        return Vec::new();
    }
    let offset = u32::from_le_bytes(raw[0..4].try_into().unwrap_or([0; 4])) as usize;
    let is_wide = u32::from_le_bytes(raw[16..20].try_into().unwrap_or([0; 4])) != 0;
    if offset >= raw.len() {
        return Vec::new();
    }
    let payload = &raw[offset..];
    let mut paths = Vec::new();
    if is_wide {
        let units: Vec<u16> = payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let mut start = 0;
        while start < units.len() {
            let Some(rel_end) = units[start..].iter().position(|&u| u == 0) else {
                break;
            };
            if rel_end == 0 {
                break;
            }
            paths.push(String::from_utf16_lossy(&units[start..start + rel_end]));
            start += rel_end + 1;
        }
    } else {
        let mut start = 0;
        while start < payload.len() {
            let Some(rel_end) = payload[start..].iter().position(|&b| b == 0) else {
                break;
            };
            if rel_end == 0 {
                break;
            }
            paths.push(String::from_utf8_lossy(&payload[start..start + rel_end]).into_owned());
            start += rel_end + 1;
        }
    }
    paths
}

/// Converts a Windows `CF_DIB` / `CF_DIBV5` bitmap buffer (24bpp or 32bpp uncompressed)
/// into a valid PNG byte buffer using zero external dependencies.
#[cfg(any(windows, test))]
pub(crate) fn encode_dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if header_size < 40 || header_size > dib.len() {
        return None;
    }
    let width_i32 = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let height_i32 = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    if width_i32 <= 0 || height_i32 == 0 {
        return None;
    }
    let width = width_i32 as usize;
    let height = height_i32.unsigned_abs() as usize;
    let top_down = height_i32 < 0;
    // Cap dimensions to prevent runaway memory allocation (max ~16 megapixels).
    if width > 8192 || height > 8192 || width.checked_mul(height)? > 16_777_216 {
        return None;
    }
    // BI_RGB = 0, BI_BITFIELDS = 3
    if !matches!((bit_count, compression), (24, 0) | (32, 0) | (32, 3)) {
        return None;
    }
    let extra_masks = if compression == 3 && header_size == 40 {
        12usize
    } else {
        0usize
    };
    let pixel_offset = header_size.checked_add(extra_masks)?;
    let bpp = (bit_count / 8) as usize;
    let row_stride = (width.checked_mul(bpp)? + 3) & !3;
    let needed = pixel_offset.checked_add(row_stride.checked_mul(height)?)?;
    if dib.len() < needed {
        return None;
    }
    let pixels = &dib[pixel_offset..needed];

    // Check if 32bpp image has meaningful alpha (Win32 GDI screenshots often set alpha=0).
    let has_alpha = if bit_count == 32 {
        let mut any_nonzero = false;
        let mut any_non255 = false;
        for y in 0..height {
            let row = &pixels[y * row_stride..y * row_stride + width * 4];
            for px in row.as_chunks::<4>().0 {
                if px[3] != 0 {
                    any_nonzero = true;
                }
                if px[3] != 255 {
                    any_non255 = true;
                }
            }
            if any_nonzero && any_non255 {
                break;
            }
        }
        any_nonzero && any_non255
    } else {
        false
    };

    let color_type: u8 = if has_alpha { 6 } else { 2 };
    let out_bpp = if has_alpha { 4 } else { 3 };
    let scanline_len = 1 + width * out_bpp;
    let raw_len = scanline_len.checked_mul(height)?;
    if raw_len > MAX_IMAGE_BYTES {
        return None;
    }

    let mut raw_scanlines = Vec::with_capacity(raw_len);
    for out_y in 0..height {
        let src_y = if top_down { out_y } else { height - 1 - out_y };
        let src_row = &pixels[src_y * row_stride..src_y * row_stride + width * bpp];
        raw_scanlines.push(0u8); // PNG filter type 0 (None)
        if bit_count == 24 {
            for px in src_row.as_chunks::<3>().0 {
                raw_scanlines.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        } else if has_alpha {
            for px in src_row.as_chunks::<4>().0 {
                raw_scanlines.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        } else {
            for px in src_row.as_chunks::<4>().0 {
                raw_scanlines.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
    }

    let zlib = zlib_stored(&raw_scanlines);
    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(width as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(height as u32).to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = color_type;
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    if png.len() > MAX_IMAGE_BYTES {
        return None;
    }
    Some(png)
}

#[cfg(any(windows, test))]
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let blocks = data.len().div_ceil(65535).max(1);
    let mut out = Vec::with_capacity(2 + data.len() + blocks * 5 + 4);
    out.push(0x78); // CMF: deflate, 32K window
    out.push(0x01); // FLG: check bits
    let mut offset = 0;
    loop {
        let end = (offset + 65535).min(data.len());
        let is_final = end == data.len();
        let chunk = &data[offset..end];
        let len = chunk.len() as u16;
        out.push(u8::from(is_final));
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
        offset = end;
        if is_final {
            break;
        }
    }
    let adler = adler32(data);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

#[cfg(any(windows, test))]
fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

#[cfg(any(windows, test))]
fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for part in parts {
        for &byte in *part {
            crc ^= byte as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }
    !crc
}

#[cfg(any(windows, test))]
fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&[kind, data]);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_request_is_unconfirmed_and_propagates_write_and_flush_errors() {
        let mut bytes = Vec::new();
        assert_eq!(
            osc52_copy_to("é", &mut bytes).unwrap(),
            CopyOutcome::TerminalRequestSent
        );
        assert_eq!(bytes, b"\x1b]52;c;w6k=\x07");
        struct Failure(bool);
        impl Write for Failure {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.0 {
                    Err(io::Error::other("write"))
                } else {
                    Ok(bytes.len())
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("flush"))
            }
        }
        assert_eq!(
            osc52_copy_to("text", &mut Failure(true))
                .unwrap_err()
                .to_string(),
            "write"
        );
        assert_eq!(
            osc52_copy_to("text", &mut Failure(false))
                .unwrap_err()
                .to_string(),
            "flush"
        );
    }

    #[test]
    fn native_text_rejects_nul_and_preserves_surrogate_pairs_and_empty_text() {
        assert!(unicode_text("before\0after").is_err());
        assert_eq!(unicode_text("").unwrap(), vec![0]);
        assert_eq!(
            unicode_text("é🦀").unwrap(),
            vec![0x00e9, 0xd83e, 0xdd80, 0]
        );
    }

    #[test]
    fn standard_base64_vectors_cover_padding_and_binary_bytes() {
        for (input, expected) in [
            (b"".as_slice(), ""),
            (b"f".as_slice(), "Zg=="),
            (b"fo".as_slice(), "Zm8="),
            (b"foo".as_slice(), "Zm9v"),
            (b"foob".as_slice(), "Zm9vYg=="),
            (b"fooba".as_slice(), "Zm9vYmE="),
            (b"foobar".as_slice(), "Zm9vYmFy"),
            (b"\x00\xfb\xff".as_slice(), "APv/"),
            (b"\xfb\xff\xff".as_slice(), "+///"),
            ("é".as_bytes(), "w6k="),
        ] {
            assert_eq!(base64_encode(input), expected, "{input:?}");
            assert_eq!(base64_decode(expected).as_deref(), Some(input));
        }
        assert!(base64_decode("abc").is_none());
        assert!(base64_decode("a=aa").is_none());
    }

    #[test]
    fn parse_dropfiles_reads_wide_and_ansi_paths() {
        let mut wide = Vec::new();
        wide.extend_from_slice(&20u32.to_le_bytes()); // pFiles
        wide.extend_from_slice(&[0u8; 12]); // pt + fNC
        wide.extend_from_slice(&1u32.to_le_bytes()); // fWide = true
        for p in ["C:\\tmp\\shot.png", "C:\\tmp\\two.jpg"] {
            for u in p.encode_utf16().chain(Some(0)) {
                wide.extend_from_slice(&u.to_le_bytes());
            }
        }
        wide.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            parse_dropfiles(&wide),
            vec!["C:\\tmp\\shot.png", "C:\\tmp\\two.jpg"]
        );

        let mut ansi = Vec::new();
        ansi.extend_from_slice(&20u32.to_le_bytes());
        ansi.extend_from_slice(&[0u8; 16]); // fWide = false
        ansi.extend_from_slice(b"/tmp/a.png\0/tmp/b.webp\0\0");
        assert_eq!(parse_dropfiles(&ansi), vec!["/tmp/a.png", "/tmp/b.webp"]);
    }

    #[test]
    fn encode_dib_to_png_produces_valid_png_and_strips_zero_alpha() {
        let mut dib = vec![0u8; 40 + 4 * 2]; // 2x1 32bpp BGRA with alpha=0
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&2i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        // Pixel 0: B=10, G=20, R=30, A=0; Pixel 1: B=40, G=50, R=60, A=0
        dib[40..48].copy_from_slice(&[10, 20, 30, 0, 40, 50, 60, 0]);
        let png = encode_dib_to_png(&dib).expect("valid png");
        assert_eq!(detect_image_magic(&png), Some("image/png"));
        // Color type at IHDR byte 25 (8 sig + 4 len + 4 type + 9 offset) must be 2 (RGB, stripped alpha)
        assert_eq!(png[25], 2);
    }
}
