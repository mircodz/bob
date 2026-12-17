use super::{
    detect_image_magic, encode_dib_to_png, filename_for_media_type, parse_dropfiles,
    read_image_file, unicode_text, ClipboardContent, ClipboardImage, CopyOutcome, MAX_IMAGES,
    MAX_IMAGE_BYTES,
};
use std::{io, path::Path, ptr, time::Duration};
use windows_sys::Win32::{
    Foundation::{GetLastError, GlobalFree, SetLastError, HGLOBAL, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
            OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
        },
        Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
    },
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const OPEN_ATTEMPTS: usize = 6;

struct Owner(HWND);
impl Owner {
    fn new() -> io::Result<Self> {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // A real, process-owned HWND is required: OpenClipboard(NULL) followed by
        // EmptyClipboard leaves no owner and SetClipboardData can then fail.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(window))
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

struct Memory {
    handle: HGLOBAL,
    locked: bool,
}
impl Drop for Memory {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            if self.locked {
                unsafe { GlobalUnlock(self.handle) };
            }
            unsafe { GlobalFree(self.handle) };
        }
    }
}

struct Open(bool);
impl Open {
    fn close(&mut self) -> io::Result<()> {
        if self.0 {
            if unsafe { CloseClipboard() } == 0 {
                return Err(io::Error::last_os_error());
            }
            self.0 = false;
        }
        Ok(())
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn retry_open(
    mut attempt: impl FnMut() -> io::Result<()>,
    mut pause: impl FnMut(),
) -> io::Result<()> {
    for index in 0..OPEN_ATTEMPTS {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(error) if index + 1 == OPEN_ATTEMPTS => return Err(error),
            Err(_) => pause(),
        }
    }
    unreachable!()
}

pub(super) fn copy(text: &str) -> io::Result<CopyOutcome> {
    let wide = unicode_text(text)?;
    let bytes = wide
        .len()
        .checked_mul(std::mem::size_of::<u16>())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Clipboard text is too large")
        })?;
    let mut memory = Memory {
        handle: unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) },
        locked: false,
    };
    if memory.handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let target = unsafe { GlobalLock(memory.handle) }.cast::<u16>();
    if target.is_null() {
        return Err(io::Error::last_os_error());
    }
    memory.locked = true;
    unsafe {
        ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
    }
    unsafe {
        SetLastError(0);
    }
    if unsafe { GlobalUnlock(memory.handle) } == 0 {
        let error = unsafe { GetLastError() };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
    }
    memory.locked = false;
    let owner = Owner::new()?;
    retry_open(
        || {
            if unsafe { OpenClipboard(owner.0) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        },
        || std::thread::sleep(Duration::from_millis(10)),
    )?;
    let mut opened = Open(true);
    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { SetClipboardData(CF_UNICODETEXT, memory.handle) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    memory.handle = ptr::null_mut(); // Ownership transfers only on successful SetClipboardData.
    opened.close()?;
    Ok(CopyOutcome::NativeCopied)
}

fn read_format_bytes(format: u32) -> Option<Vec<u8>> {
    if unsafe { IsClipboardFormatAvailable(format) } == 0 {
        return None;
    }
    let handle = unsafe { GetClipboardData(format) };
    if handle.is_null() {
        return None;
    }
    let size = unsafe { GlobalSize(handle) };
    if size == 0 {
        return None;
    }
    let ptr = unsafe { GlobalLock(handle) }.cast::<u8>();
    if ptr.is_null() {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, size) };
    let out = slice.to_vec();
    unsafe {
        GlobalUnlock(handle);
    }
    Some(out)
}

fn registered_format(name: &str) -> Option<u32> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    (id != 0).then_some(id)
}

pub(super) fn read() -> io::Result<ClipboardContent> {
    let owner = Owner::new()?;
    retry_open(
        || {
            if unsafe { OpenClipboard(owner.0) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        },
        || std::thread::sleep(Duration::from_millis(10)),
    )?;
    let mut opened = Open(true);

    // 1. Copied files in Explorer (CF_HDROP) -> load any valid image files.
    if let Some(raw) = read_format_bytes(CF_HDROP) {
        let paths = parse_dropfiles(&raw);
        let mut images = Vec::new();
        for p in paths {
            if images.len() >= MAX_IMAGES {
                break;
            }
            if let Ok(img) = read_image_file(Path::new(&p)) {
                images.push(img);
            }
        }
        if !images.is_empty() {
            let _ = opened.close();
            return Ok(ClipboardContent::Images(images));
        }
    }

    // 2. Registered encoded image formats (Snipping Tool, browsers, Slack, Figma).
    for name in [
        "PNG",
        "image/png",
        "JFIF",
        "image/jpeg",
        "image/webp",
        "image/gif",
    ] {
        if let Some(fmt) = registered_format(name) {
            if let Some(bytes) = read_format_bytes(fmt) {
                if bytes.len() > MAX_IMAGE_BYTES {
                    let _ = opened.close();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Clipboard image exceeds 10 MiB limit.",
                    ));
                }
                if let Some(media_type) = detect_image_magic(&bytes) {
                    let _ = opened.close();
                    return Ok(ClipboardContent::Images(vec![ClipboardImage {
                        media_type: media_type.to_owned(),
                        filename: filename_for_media_type(media_type).to_owned(),
                        bytes,
                    }]));
                }
            }
        }
    }

    // 3. Raw Windows bitmap (CF_DIBV5 / CF_DIB) -> encode to PNG.
    for fmt in [CF_DIBV5, CF_DIB] {
        if let Some(dib) = read_format_bytes(fmt) {
            if let Some(png) = encode_dib_to_png(&dib) {
                let _ = opened.close();
                return Ok(ClipboardContent::Images(vec![ClipboardImage {
                    media_type: "image/png".to_owned(),
                    filename: "clipboard.png".to_owned(),
                    bytes: png,
                }]));
            }
        }
    }

    // 4. Plain Unicode text (CF_UNICODETEXT).
    if let Some(raw) = read_format_bytes(CF_UNICODETEXT) {
        let units: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..len]);
        let _ = opened.close();
        if !text.is_empty() {
            return Ok(ClipboardContent::Text(text));
        }
        return Ok(ClipboardContent::Empty);
    }

    opened.close()?;
    Ok(ClipboardContent::Empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contention_has_a_bounded_retry_budget_and_reports_failure() {
        let (mut attempts, mut pauses) = (0, 0);
        let error = retry_open(
            || {
                attempts += 1;
                Err(io::Error::other("busy"))
            },
            || pauses += 1,
        )
        .unwrap_err();
        assert_eq!((attempts, pauses), (OPEN_ATTEMPTS, OPEN_ATTEMPTS - 1));
        assert_eq!(error.to_string(), "busy");
        attempts = 0;
        retry_open(
            || {
                attempts += 1;
                if attempts == 2 {
                    Ok(())
                } else {
                    Err(io::Error::other("busy"))
                }
            },
            || {},
        )
        .unwrap();
        assert_eq!(attempts, 2);
    }

    #[test]
    #[ignore = "writes the real clipboard; isolated native acceptance only"]
    fn isolated_native_unicode_readback() {
        assert_eq!(
            std::env::var("BOB_ISOLATED_CLIPBOARD_ACCEPTANCE").as_deref(),
            Ok("1"),
            "run only on an isolated acceptance desktop, never a developer clipboard"
        );
        for text in ["", "native é 界 🦀\r\nclipboard"] {
            assert_eq!(copy(text).unwrap(), CopyOutcome::NativeCopied);
            assert!(copy("invalid\0text").is_err());
            let (held_tx, held_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let holder = std::thread::spawn(move || {
                let owner = Owner::new().unwrap();
                retry_open(
                    || {
                        if unsafe { OpenClipboard(owner.0) } == 0 {
                            Err(io::Error::last_os_error())
                        } else {
                            Ok(())
                        }
                    },
                    || std::thread::sleep(Duration::from_millis(10)),
                )
                .unwrap();
                let mut opened = Open(true);
                held_tx.send(()).unwrap();
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
                opened.close().unwrap();
            });
            held_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let busy = copy("must not replace clipboard during contention");
            let _ = release_tx.send(());
            holder.join().unwrap();
            assert!(busy.is_err());
            let owner = Owner::new().unwrap();
            retry_open(
                || {
                    if unsafe { OpenClipboard(owner.0) } == 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                },
                || std::thread::sleep(Duration::from_millis(10)),
            )
            .unwrap();
            let mut opened = Open(true);
            let memory = unsafe { GetClipboardData(CF_UNICODETEXT) };
            assert!(!memory.is_null());
            let size = unsafe { GlobalSize(memory) } / 2;
            let data = unsafe { GlobalLock(memory) }.cast::<u16>();
            assert!(!data.is_null());
            let units = unsafe { std::slice::from_raw_parts(data, size) };
            let length = units.iter().position(|unit| *unit == 0).unwrap();
            let actual = String::from_utf16(&units[..length]).unwrap();
            unsafe {
                GlobalUnlock(memory);
            }
            opened.close().unwrap();
            assert_eq!(actual, text);
        }
    }
}
