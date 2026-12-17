use super::{
    base64_decode, detect_image_magic, filename_for_media_type, read_image_file, ClipboardContent,
    ClipboardImage, MAX_IMAGES, MAX_IMAGE_BYTES,
};
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

const JXA_READ_SCRIPT: &str = r#"
ObjC.import("AppKit");
ObjC.import("Foundation");

function run() {
  const pb = $.NSPasteboard.generalPasteboard;
  if (!pb) return "";

  const opts = $({ NSPasteboardURLReadingFileURLsOnlyKey: true });
  const urls = pb.readObjectsForClassesOptions($([$.NSURL]), opts);
  if (urls && urls.count > 0) {
    const imagePaths = [];
    for (let i = 0; i < urls.count; i++) {
      const u = urls.objectAtIndex(i);
      if (!u || !u.isFileURL) continue;
      const p = ObjC.unwrap(u.path);
      if (!p) continue;
      const lower = p.toLowerCase();
      if (
        lower.endsWith(".png") ||
        lower.endsWith(".jpg") ||
        lower.endsWith(".jpeg") ||
        lower.endsWith(".webp") ||
        lower.endsWith(".gif") ||
        lower.endsWith(".tiff") ||
        lower.endsWith(".tif") ||
        lower.endsWith(".bmp")
      ) {
        imagePaths.push(p);
      }
    }
    if (imagePaths.length > 0) {
      return "FILES\n" + imagePaths.join("\0");
    }
  }

  const directTypes = [
    ["public.png", "image/png"],
    ["public.jpeg", "image/jpeg"],
    ["org.webmproject.webp", "image/webp"],
    ["com.compuserve.gif", "image/gif"],
  ];
  for (const [uti, mime] of directTypes) {
    const data = pb.dataForType(uti);
    if (data && data.length > 0) {
      if (data.length > 10485760) {
        return "ERR\nClipboard image exceeds 10 MiB limit.";
      }
      const b64 = ObjC.unwrap(data.base64EncodedStringWithOptions(0));
      return "IMAGE\n" + mime + "\n" + b64;
    }
  }

  const tiff = pb.dataForType("public.tiff");
  if (tiff && tiff.length > 0) {
    const rep = $.NSBitmapImageRep.imageRepWithData(tiff);
    if (rep) {
      const png = rep.representationUsingTypeProperties($.NSPNGFileType, $({}));
      if (png && png.length > 0) {
        if (png.length > 10485760) {
          return "ERR\nClipboard image exceeds 10 MiB limit.";
        }
        const b64 = ObjC.unwrap(png.base64EncodedStringWithOptions(0));
        return "IMAGE\nimage/png\n" + b64;
      }
    }
  }

  const text = pb.stringForType($.NSPasteboardTypeString);
  if (text) {
    const s = ObjC.unwrap(text);
    if (s && s.length > 0) {
      return "TEXT\n" + s;
    }
  }

  return "";
}
"#;

const JXA_CONVERT_TIFF_SCRIPT: &str = r#"
ObjC.import("AppKit");
ObjC.import("Foundation");

function run(argv) {
  if (!argv || argv.length === 0) return "";
  const data = $.NSData.dataWithContentsOfFile(argv[0]);
  if (!data || data.length === 0) return "";
  const rep = $.NSBitmapImageRep.imageRepWithData(data);
  if (!rep) return "";
  const png = rep.representationUsingTypeProperties($.NSPNGFileType, $({}));
  if (!png || png.length === 0) return "";
  if (png.length > 10485760) return "ERR";
  return ObjC.unwrap(png.base64EncodedStringWithOptions(0));
}
"#;

pub(super) fn read() -> io::Result<ClipboardContent> {
    let output = Command::new("osascript")
        .args(["-l", "JavaScript", "-e", JXA_READ_SCRIPT])
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!(
            "Failed to read macOS clipboard: {}",
            stderr.trim()
        )));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.strip_suffix('\n').unwrap_or(&raw);
    if trimmed.is_empty() {
        return Ok(ClipboardContent::Empty);
    }
    if let Some(err_msg) = trimmed.strip_prefix("ERR\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            err_msg.trim().to_owned(),
        ));
    }
    if let Some(files_payload) = trimmed.strip_prefix("FILES\n") {
        let mut images = Vec::new();
        for path_str in files_payload.split('\0').filter(|s| !s.is_empty()) {
            if images.len() >= MAX_IMAGES {
                break;
            }
            let path = Path::new(path_str);
            if let Ok(img) = read_image_file(path) {
                images.push(img);
            } else if let Some(img) = convert_macos_bitmap_file(path)? {
                images.push(img);
            }
        }
        if !images.is_empty() {
            return Ok(ClipboardContent::Images(images));
        }
        return Ok(ClipboardContent::Empty);
    }
    if let Some(rest) = trimmed.strip_prefix("IMAGE\n") {
        let Some((declared_mime, b64)) = rest.split_once('\n') else {
            return Ok(ClipboardContent::Empty);
        };
        let bytes = base64_decode(b64.trim()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid clipboard image encoding",
            )
        })?;
        if bytes.is_empty() {
            return Ok(ClipboardContent::Empty);
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Clipboard image exceeds 10 MiB limit.",
            ));
        }
        let media_type = detect_image_magic(&bytes).unwrap_or(declared_mime.trim());
        let filename = filename_for_media_type(media_type).to_owned();
        return Ok(ClipboardContent::Images(vec![ClipboardImage {
            media_type: media_type.to_owned(),
            filename,
            bytes,
        }]));
    }
    if let Some(text) = trimmed.strip_prefix("TEXT\n") {
        return Ok(ClipboardContent::Text(text.to_owned()));
    }
    Ok(ClipboardContent::Empty)
}

fn convert_macos_bitmap_file(path: &Path) -> io::Result<Option<ClipboardImage>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(ext.as_str(), "tiff" | "tif" | "bmp") {
        return Ok(None);
    }
    let Some(path_str) = path.to_str() else {
        return Ok(None);
    };
    let output = Command::new("osascript")
        .args(["-l", "JavaScript", "-e", JXA_CONVERT_TIFF_SCRIPT, path_str])
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let out = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if out.is_empty() {
        return Ok(None);
    }
    if out == "ERR" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Clipboard image exceeds 10 MiB limit.",
        ));
    }
    let Some(bytes) = base64_decode(&out) else {
        return Ok(None);
    };
    if detect_image_magic(&bytes) != Some("image/png") || bytes.len() > MAX_IMAGE_BYTES {
        return Ok(None);
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("clipboard");
    Ok(Some(ClipboardImage {
        media_type: "image/png".to_owned(),
        filename: format!("{stem}.png"),
        bytes,
    }))
}
