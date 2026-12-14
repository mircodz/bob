use super::{
    decode_file_path, detect_image_magic, filename_for_media_type, read_image_file,
    ClipboardContent, ClipboardImage, MAX_IMAGES, MAX_IMAGE_BYTES,
};
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

const IMAGE_MIMES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];

pub(super) fn read() -> io::Result<ClipboardContent> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Some(content) = try_wl_paste()? {
            return Ok(content);
        }
    }
    if let Some(content) = try_xclip()? {
        return Ok(content);
    }
    if let Some(content) = try_xsel()? {
        return Ok(content);
    }
    Ok(ClipboardContent::Empty)
}

fn try_wl_paste() -> io::Result<Option<ClipboardContent>> {
    let Ok(types_out) = Command::new("wl-paste")
        .arg("--list-types")
        .stdin(Stdio::null())
        .output()
    else {
        return Ok(None);
    };
    if !types_out.status.success() {
        return Ok(None);
    }
    let types_str = String::from_utf8_lossy(&types_out.stdout);
    let types: Vec<&str> = types_str.lines().map(str::trim).collect();

    if types.contains(&"text/uri-list") {
        if let Some(bytes) = run_capture("wl-paste", &["--no-newline", "--type", "text/uri-list"]) {
            let images = load_uri_list_images(&String::from_utf8_lossy(&bytes));
            if !images.is_empty() {
                return Ok(Some(ClipboardContent::Images(images)));
            }
        }
    }

    for &mime in IMAGE_MIMES {
        if types.contains(&mime) {
            if let Some(bytes) = run_capture("wl-paste", &["--no-newline", "--type", mime]) {
                return parse_raw_image(bytes, mime).map(Some);
            }
        }
    }

    if let Some(bytes) = run_capture("wl-paste", &["--no-newline"]) {
        if !bytes.is_empty() {
            return Ok(Some(ClipboardContent::Text(
                String::from_utf8_lossy(&bytes).into_owned(),
            )));
        }
    }
    Ok(Some(ClipboardContent::Empty))
}

fn try_xclip() -> io::Result<Option<ClipboardContent>> {
    let Ok(types_out) = Command::new("xclip")
        .args(["-selection", "clipboard", "-t", "TARGETS", "-o"])
        .stdin(Stdio::null())
        .output()
    else {
        return Ok(None);
    };
    if !types_out.status.success() {
        return Ok(None);
    }
    let types_str = String::from_utf8_lossy(&types_out.stdout);
    let types: Vec<&str> = types_str.lines().map(str::trim).collect();

    if types.contains(&"text/uri-list") {
        if let Some(bytes) = run_capture(
            "xclip",
            &["-selection", "clipboard", "-t", "text/uri-list", "-o"],
        ) {
            let images = load_uri_list_images(&String::from_utf8_lossy(&bytes));
            if !images.is_empty() {
                return Ok(Some(ClipboardContent::Images(images)));
            }
        }
    }

    for &mime in IMAGE_MIMES {
        if types.contains(&mime) {
            if let Some(bytes) =
                run_capture("xclip", &["-selection", "clipboard", "-t", mime, "-o"])
            {
                return parse_raw_image(bytes, mime).map(Some);
            }
        }
    }

    for target in ["UTF8_STRING", "text/plain;charset=utf-8", "STRING"] {
        if types.contains(&target) {
            if let Some(bytes) =
                run_capture("xclip", &["-selection", "clipboard", "-t", target, "-o"])
            {
                if !bytes.is_empty() {
                    return Ok(Some(ClipboardContent::Text(
                        String::from_utf8_lossy(&bytes).into_owned(),
                    )));
                }
            }
        }
    }
    Ok(Some(ClipboardContent::Empty))
}

fn try_xsel() -> io::Result<Option<ClipboardContent>> {
    let Some(bytes) = run_capture("xsel", &["-ob"]) else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Ok(Some(ClipboardContent::Empty));
    }
    Ok(Some(ClipboardContent::Text(
        String::from_utf8_lossy(&bytes).into_owned(),
    )))
}

fn run_capture(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn parse_raw_image(bytes: Vec<u8>, declared_mime: &str) -> io::Result<ClipboardContent> {
    if bytes.is_empty() {
        return Ok(ClipboardContent::Empty);
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Clipboard image exceeds 10 MiB limit.",
        ));
    }
    let media_type = detect_image_magic(&bytes).unwrap_or(declared_mime);
    Ok(ClipboardContent::Images(vec![ClipboardImage {
        media_type: media_type.to_owned(),
        filename: filename_for_media_type(media_type).to_owned(),
        bytes,
    }]))
}

fn load_uri_list_images(raw: &str) -> Vec<ClipboardImage> {
    let mut images = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if images.len() >= MAX_IMAGES {
            break;
        }
        if let Some(decoded) = decode_file_path(trimmed) {
            if let Ok(img) = read_image_file(Path::new(&decoded)) {
                images.push(img);
            }
        }
    }
    images
}
