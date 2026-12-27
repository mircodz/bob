use super::*;
use std::ops::Range;
use std::sync::{Arc, Weak};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Hash, Eq, PartialEq)]
enum FileKey {
    Path(PathBuf),
    Identity(Value),
}

#[derive(Default)]
pub(super) struct FileLocks(Mutex<std::collections::HashMap<FileKey, Weak<Semaphore>>>);

impl FileLocks {
    // Keep a name locked across replacement, and guard the prepared identity too
    // so alternate names for the same file can't bypass the pre-publication check.
    async fn acquire(&self, action: &Action) -> Vec<OwnedSemaphorePermit> {
        const READERS: u32 = u16::MAX as u32;
        let (mut paths, identity, permits) = match action {
            Action::Read { path, snapshot } => (vec![path], Some(&snapshot.identity), 1),
            Action::Edit {
                path,
                snapshot,
                staged,
                backup,
                ..
            } => (
                vec![path, staged, backup],
                Some(&snapshot.identity),
                READERS,
            ),
            Action::Create { path, staged, .. } => (vec![path, staged], None, READERS),
            _ => unreachable!(),
        };
        paths.sort_unstable();
        paths.dedup();
        let keys = paths
            .into_iter()
            .map(|path| FileKey::Path(path.clone()))
            .chain(identity.cloned().map(FileKey::Identity));
        let mut locks = Vec::new();
        {
            let mut registry = self.0.lock().await;
            registry.retain(|_, lock| lock.strong_count() != 0);
            for key in keys {
                let slot = registry.entry(key).or_default();
                let lock = slot.upgrade().unwrap_or_else(|| {
                    let lock = Arc::new(Semaphore::new(READERS as usize));
                    *slot = Arc::downgrade(&lock);
                    lock
                });
                locks.push(lock);
            }
        }
        let mut guards = Vec::new();
        for lock in locks {
            guards.push(
                lock.acquire_many_owned(permits)
                    .await
                    .expect("open file lock"),
            );
        }
        guards
    }
}

/// The line break a file mostly uses; `None` when it has none or as many LF as CRLF.
pub(super) fn line_ending(text: &str) -> Option<&'static str> {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    match crlf.cmp(&lf) {
        std::cmp::Ordering::Greater => Some("\r\n"),
        std::cmp::Ordering::Less => Some("\n"),
        std::cmp::Ordering::Equal => None,
    }
}

/// Rewrites the line breaks of model-written text to the file's own, so an
/// edit never leaves a CRLF file with LF lines (or the reverse).
pub(super) fn with_line_ending(text: &str, ending: Option<&str>) -> String {
    match ending {
        Some(ending) if text.contains('\n') => text.replace("\r\n", "\n").replace('\n', ending),
        _ => text.to_owned(),
    }
}

/// Matches of `needle` where each line break may be LF or CRLF in either string,
/// as byte ranges of `text`.
fn line_break_matches(text: &str, needle: &str) -> Vec<Range<usize>> {
    let needle = needle.replace("\r\n", "\n");
    // Positions in the normalized text where a CRLF lost its CR.
    let mut collapsed = Vec::new();
    let mut normalized = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find("\r\n") {
        normalized.push_str(&rest[..index]);
        collapsed.push(normalized.len());
        normalized.push('\n');
        rest = &rest[index + 2..];
    }
    normalized.push_str(rest);
    let original = |index: usize| index + collapsed.partition_point(|&at| at < index);
    normalized
        .match_indices(&needle)
        .map(|(start, found)| original(start)..original(start + found.len()))
        .collect()
}

pub(super) fn replacement(text: &str, input: &EditInput) -> Result<String> {
    ensure!(!input.old_string.is_empty(), "old_string must not be empty");
    ensure!(
        input.old_string.len() <= READ_LIMIT && input.new_string.len() <= READ_LIMIT,
        "edit strings exceed the {READ_LIMIT}-byte limit"
    );
    ensure!(
        input.old_string != input.new_string,
        "old_string and new_string are identical"
    );
    let mut matches: Vec<Range<usize>> = text
        .match_indices(&input.old_string)
        .map(|(start, found)| start..start + found.len())
        .collect();
    if matches.is_empty() && input.old_string.contains('\n') {
        matches = line_break_matches(text, &input.old_string);
    }
    if matches.is_empty() {
        let hint = whitespace_mismatch_line(text, &input.old_string)
            .map(|line| format!(" (whitespace or indentation differs near line {line})"))
            .or_else(|| nearest_match_hint(text, &input.old_string))
            .unwrap_or_default();
        anyhow::bail!("old_string not found{hint}");
    }
    if matches.len() > 1 && !input.replace_all {
        let lines: Vec<String> = matches
            .iter()
            .take(10)
            .map(|range| {
                (text[..range.start].bytes().filter(|&b| b == b'\n').count() + 1).to_string()
            })
            .collect();
        let more = if matches.len() > 10 { ", ..." } else { "" };
        anyhow::bail!(
            "old_string must match exactly once; found {} matches (lines {}{more}); add context or set replace_all",
            matches.len(),
            lines.join(", ")
        );
    }
    if !input.replace_all {
        matches.truncate(1);
    }
    let new_string = with_line_ending(&input.new_string, line_ending(text));
    let removed: usize = matches.iter().map(|range| range.len()).sum();
    let size = (text.len() - removed)
        .checked_add(
            new_string
                .len()
                .checked_mul(matches.len())
                .context("replacement size overflow")?,
        )
        .context("replacement size overflow")?;
    ensure!(
        size <= READ_LIMIT,
        "replacement exceeds the {READ_LIMIT}-byte limit"
    );
    let mut result = String::with_capacity(size);
    let mut copied = 0;
    for range in matches {
        result.push_str(&text[copied..range.start]);
        result.push_str(&new_string);
        copied = range.end;
    }
    result.push_str(&text[copied..]);
    ensure!(
        result != text,
        "old_string and new_string differ only in line endings, which follow the file"
    );
    Ok(result)
}

async fn update_write_evidence(
    files: &Mutex<FileState>,
    invocation: &Invocation,
    path: &Path,
    known: Option<(&Path, &str)>,
    fully_known: bool,
) {
    let confirmed = known.and_then(|(root, expected)| {
        let (text, snapshot) = read_snapshot(path).ok()?;
        if text != expected {
            return None;
        }
        let visible = if fully_known {
            std::iter::once(0..text.len()).collect()
        } else {
            Vec::new()
        };
        let key = (
            invocation.thread_id.clone(),
            root.to_owned(),
            path.to_owned(),
        );
        Some((
            key,
            Evidence {
                snapshot,
                text,
                visible,
            },
        ))
    });
    // Once publication has been attempted, finish invalidation even on cancellation.
    let mut state = files.lock().await;
    state.reads.retain(|(_, _, target), _| target != path);
    if let Some((key, evidence)) = confirmed {
        state.reads.insert(key.clone(), evidence);
        state.touch_and_bound(&key);
    }
}

fn whitespace_mismatch_line(text: &str, needle: &str) -> Option<usize> {
    let needle_lines: Vec<&str> = needle.lines().map(str::trim).collect();
    if needle_lines.is_empty() || needle_lines.iter().all(|line| line.is_empty()) {
        return None;
    }
    let hay_lines: Vec<&str> = text.lines().map(str::trim).collect();
    hay_lines
        .windows(needle_lines.len())
        .position(|window| window == needle_lines.as_slice())
        .map(|index| index + 1)
}

fn nearest_match_hint(text: &str, needle: &str) -> Option<String> {
    const MAX_SCAN_LINES: usize = 20_000;
    const MAX_SNIPPET_CHARS: usize = 100;
    let needle_lines: Vec<&str> = needle
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let anchor = needle_lines
        .iter()
        .copied()
        .max_by_key(|line| line.len())
        .filter(|line| line.chars().count() >= 4)?;
    let hay: Vec<&str> = text.lines().take(MAX_SCAN_LINES).collect();
    if hay.is_empty() {
        return None;
    }

    // 1. If a multi-line needle has an exact anchor line in the file, report it.
    if needle_lines.len() > 1 {
        if let Some(idx) = hay.iter().position(|line| line.trim() == anchor) {
            return Some(format_nearest_line(idx + 1, hay[idx], MAX_SNIPPET_CHARS));
        }
    }

    // 2. Otherwise find the highest bigram Dice-similarity line (threshold >= 0.60).
    let anchor_bigrams = char_bigrams(anchor);
    if anchor_bigrams.is_empty() {
        return None;
    }
    let mut best: Option<(usize, f64)> = None;
    for (idx, raw) in hay.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.chars().count() < 4 {
            continue;
        }
        let score = if trimmed.contains(anchor) || anchor.contains(trimmed) {
            let shorter = trimmed.len().min(anchor.len()) as f64;
            let longer = trimmed.len().max(anchor.len()) as f64;
            0.5 + 0.5 * (shorter / longer)
        } else {
            dice_similarity(&anchor_bigrams, &char_bigrams(trimmed))
        };
        if score >= 0.60 && best.is_none_or(|(_, best_score)| score > best_score) {
            best = Some((idx, score));
        }
    }
    let (idx, _) = best?;
    Some(format_nearest_line(idx + 1, hay[idx], MAX_SNIPPET_CHARS))
}

fn char_bigrams(s: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = s.chars().take(256).collect();
    if chars.len() < 2 {
        return Vec::new();
    }
    let mut pairs: Vec<(char, char)> = chars.windows(2).map(|w| (w[0], w[1])).collect();
    pairs.sort_unstable();
    pairs
}

fn dice_similarity(a: &[(char, char)], b: &[(char, char)]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut overlap) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Equal => {
                overlap += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    (2.0 * overlap as f64) / ((a.len() + b.len()) as f64)
}

fn format_nearest_line(line: usize, raw: &str, max_chars: usize) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect();
    let ellipsis = if raw.trim().chars().count() > max_chars {
        "..."
    } else {
        ""
    };
    format!(" (closest match near line {line}: `{clean}{ellipsis}`)")
}

pub(super) fn verify_file(
    invocation: &Invocation,
    bound: &Bound,
    requested: &str,
    path: &Path,
    snapshot: &Snapshot,
) -> Result<String> {
    verify_root(invocation, bound)?;
    ensure!(
        workspace_file(&bound.root, requested)? == path,
        "file target changed since preparation"
    );
    let (text, actual) = read_snapshot(path)?;
    ensure!(
        &actual == snapshot,
        "file target or contents changed since preparation; read and prepare again"
    );
    ensure!(
        workspace_file(&bound.root, requested)? == path,
        "file path changed during verification"
    );
    Ok(text)
}
struct Staged<'a> {
    directory: &'a filesystem::Directory,
    name: &'a std::ffi::OsStr,
    snapshot: Snapshot,
    #[cfg(windows)]
    pinned: Option<File>,
    keep: bool,
}

impl<'a> Staged<'a> {
    fn create(
        directory: &'a filesystem::Directory,
        name: &'a std::ffi::OsStr,
        text: &str,
        source: &File,
    ) -> Result<Self> {
        #[cfg(not(windows))]
        let mut file = directory.create_file(name)?;
        #[cfg(windows)]
        let mut file = directory.create_pinned_stage(name)?;
        let created = file_identity(&file)?;
        let result = (|| -> Result<Snapshot> {
            file.write_all(text.as_bytes())?;
            copy_metadata(source, &file)?;
            file.sync_all()?;
            #[cfg(not(windows))]
            {
                drop(file);
                read_open_snapshot(directory.open_file(name)?, directory.identities()?)
                    .map(|(_, snapshot)| snapshot)
            }
            #[cfg(windows)]
            {
                #[cfg(test)]
                STAGE_SNAPSHOT_HOOK.with(|slot| {
                    if let Some(hook) = slot.borrow_mut().take() {
                        hook();
                    }
                });
                read_created_stage(directory, name, &created, text)
            }
        })();
        match result {
            Ok(snapshot) => Ok(Self {
                directory,
                name,
                snapshot,
                #[cfg(windows)]
                pinned: Some(file),
                keep: false,
            }),
            Err(error) => {
                #[cfg(windows)]
                let _ = filesystem::discard_pinned_stage(&file);
                #[cfg(not(windows))]
                if directory
                    .open_file(name)
                    .and_then(|file| file_identity(&file))
                    .is_ok_and(|id| id == created)
                {
                    let _ = directory.remove_file(name);
                }
                Err(error)
            }
        }
    }
    fn verify(&self) -> Result<()> {
        ensure!(
            read_open_snapshot(
                self.directory.open_file(self.name)?,
                self.directory.identities()?
            )?
            .1 == self.snapshot,
            "staged file changed"
        );
        Ok(())
    }
}

#[cfg(windows)]
fn read_created_stage(
    directory: &filesystem::Directory,
    name: &std::ffi::OsStr,
    created: &Value,
    expected: &str,
) -> Result<Snapshot> {
    let (text, snapshot) = read_open_snapshot(directory.open_file(name)?, directory.identities()?)?;
    ensure!(
        snapshot.identity == *created && text == expected,
        "staged file identity or contents differ from the created replacement"
    );
    Ok(snapshot)
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.keep && self.verify().is_ok() {
            #[cfg(not(windows))]
            let _ = self.directory.remove_file(self.name);
            #[cfg(windows)]
            if let Some(file) = &self.pinned {
                #[cfg(test)]
                STAGE_DISCARD_HOOK.with(|slot| {
                    if let Some(hook) = slot.borrow_mut().take() {
                        hook();
                    }
                });
                let _ = filesystem::discard_pinned_stage(file);
            }
        }
    }
}

#[cfg(test)]
type RaceHook = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
thread_local! {
    pub(super) static PUBLISH_HOOK: RaceHook = const { std::cell::RefCell::new(None) };
    pub(super) static PUBLISHED_HOOK: RaceHook = const { std::cell::RefCell::new(None) };
    pub(super) static STAGE_HOOK: RaceHook = const { std::cell::RefCell::new(None) };
    pub(super) static READ_INSTRUCTIONS_HOOK: RaceHook = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, windows))]
thread_local! {
    static STAGE_SNAPSHOT_HOOK: RaceHook = const { std::cell::RefCell::new(None) };
    static STAGE_DISCARD_HOOK: RaceHook = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, windows))]
#[path = "staged_windows_tests.rs"]
mod staged_windows_tests;

fn displaced_matches(actual: &Snapshot, approved: &Snapshot) -> bool {
    // Exchanging names changes ctime on Unix, but not the approved data's mtime.
    #[cfg(unix)]
    let modified =
        actual.modified[0] == approved.modified[0] && actual.modified[1] == approved.modified[1];
    #[cfg(not(unix))]
    let modified = actual.modified == approved.modified;
    actual.identity == approved.identity
        && actual.ancestors == approved.ancestors
        && actual.sha256 == approved.sha256
        && actual.len == approved.len
        && modified
}

pub(super) fn guarded_replace(
    target: &Path,
    staged_path: &Path,
    backup_path: &Path,
    approved: (&str, &Snapshot),
    after: &str,
    validate: impl Fn() -> Result<()>,
    cancelled: impl Fn() -> bool,
) -> Result<ToolOutcome> {
    let (before, snapshot) = approved;
    let (directory, source) = filesystem::open_regular(target)?;
    let directory_identity = file_identity(directory.file())?;
    let target_name = target.file_name().context("missing target name")?;
    let staged_name = staged_path.file_name().context("missing stage name")?;
    let backup_name = backup_path.file_name().context("missing backup name")?;
    ensure!(
        staged_path.parent() == target.parent() && backup_path.parent() == target.parent(),
        "recovery path outside target directory"
    );
    validate()?;
    ensure!(
        read_open_snapshot(source.try_clone()?, directory.identities()?)?.1 == *snapshot,
        "anchored target differs from approved snapshot"
    );
    #[cfg(test)]
    STAGE_HOOK.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
    directory.verify()?;
    let mut staged = Staged::create(&directory, staged_name, after, &source)?;
    validate()?;
    directory.verify()?;
    staged.verify()?;
    if cancelled() {
        return Ok(cancelled_before_effect(
            "cancelled before atomic replacement; target unchanged",
        ));
    }
    #[cfg(test)]
    PUBLISH_HOOK.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
    staged.keep = true;
    #[cfg(unix)]
    let recovery_name = staged_name;
    #[cfg(not(unix))]
    let recovery_name = backup_name;
    let checked = (|| -> Result<()> {
        directory.publish(
            target_name,
            staged_name,
            backup_name,
            #[cfg(windows)]
            staged.pinned.take().context("missing pinned stage")?,
        )?;
        #[cfg(test)]
        PUBLISHED_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let (displaced, actual) =
            read_open_snapshot(directory.open_file(recovery_name)?, directory.identities()?)?;
        ensure!(
            displaced == before && displaced_matches(&actual, snapshot),
            "actual displaced inode/content differs from approved snapshot"
        );
        let (installed, actual) =
            read_open_snapshot(directory.open_file(target_name)?, directory.identities()?)?;
        ensure!(
            installed == after && actual.identity == staged.snapshot.identity,
            "published target changed after replacement"
        );
        directory.verify()?;
        directory.sync()?;
        Ok(())
    })();
    match checked {
        Ok(()) => {
            // The displaced file is verified to be exactly the approved original, so nothing is lost.
            let _ = directory.remove_file(recovery_name);
            Ok(ToolOutcome {
                text: format!("Edited {} (sha256 {})\n{}", dunce::simplified(target).display(), digest(after.as_bytes()), presentation::diff_preview(before, after, 256 * 1024)),
                is_error: false,
                interrupted: false,
                presentation: Some(crate::kernel::ToolResultPresentation { summary: Some("File edited".into()), body_preview: Some(presentation::diff_preview(before, after, 2048)), exit_code: None }),
            })
        }
        Err(error) => Ok(unknown_effect(format!("replacement of {} could not be verified: {error:#}; no automatic rollback or recovery deletion attempted. Inspect the target, staged name {} and backup name {} in the original directory (identity {}). If that directory moved, these names remain relative to that moved directory.", target.display(), staged_path.display(), backup_path.display(), directory_identity))),
    }
}

fn copy_metadata(source: &File, destination: &File) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        let before = source.metadata()?;
        let current = destination.metadata()?;
        if (before.uid(), before.gid()) != (current.uid(), current.gid()) {
            ensure!(
                unsafe { libc::fchown(destination.as_raw_fd(), before.uid(), before.gid()) } == 0,
                "cannot preserve file ownership: {}",
                std::io::Error::last_os_error()
            );
        }
        destination.set_permissions(before.permissions())?;
        #[cfg(target_os = "macos")]
        {
            ensure!(
                unsafe {
                    libc::fcopyfile(
                        source.as_raw_fd(),
                        destination.as_raw_fd(),
                        std::ptr::null_mut(),
                        libc::COPYFILE_METADATA,
                    )
                } == 0,
                "cannot preserve file metadata: {}",
                std::io::Error::last_os_error()
            );
            // COPYFILE_METADATA also copies the old modification time, and an
            // edit that looks old is skipped by cargo and other build tools.
            destination.set_modified(std::time::SystemTime::now())?;
        }
        #[cfg(target_os = "linux")]
        {
            let attributes = extended_attributes(source)?;
            for name in extended_attributes(destination)?.keys() {
                if !attributes.contains_key(name) {
                    ensure!(
                        unsafe {
                            libc::fremovexattr(destination.as_raw_fd(), name.as_ptr().cast())
                        } == 0,
                        "cannot clear inherited extended attribute"
                    );
                }
            }
            for (name, value) in &attributes {
                ensure!(
                    unsafe {
                        libc::fsetxattr(
                            destination.as_raw_fd(),
                            name.as_ptr().cast(),
                            value.as_ptr().cast(),
                            value.len(),
                            0,
                        )
                    } == 0,
                    "cannot preserve extended attribute"
                );
            }
            ensure!(
                extended_attributes(destination)? == attributes,
                "extended attribute copy verification failed"
            );
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bail!("safe metadata-preserving replacement is unavailable on this Unix platform");
        Ok(())
    }
    #[cfg(windows)]
    {
        destination
            .set_permissions(source.metadata()?.permissions())
            .map_err(Into::into)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (source, destination);
        bail!("safe file replacement is unavailable on this platform")
    }
}

#[cfg(target_os = "linux")]
fn extended_attributes(file: &File) -> Result<HashMap<Vec<u8>, Vec<u8>>> {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    let size = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) };
    ensure!(
        (0..=1024 * 1024).contains(&size),
        "cannot read bounded extended attribute names"
    );
    let mut names = vec![0u8; size as usize];
    let size = unsafe { libc::flistxattr(fd, names.as_mut_ptr().cast(), names.len()) };
    ensure!(
        size >= 0 && size as usize <= names.len(),
        "extended attributes changed"
    );
    names.truncate(size as usize);
    let mut attributes = HashMap::new();
    let mut total = 0usize;
    for name in names.split_inclusive(|b| *b == 0) {
        let name = std::ffi::CStr::from_bytes_with_nul(name)?;
        let size = unsafe { libc::fgetxattr(fd, name.as_ptr(), std::ptr::null_mut(), 0) };
        ensure!(size >= 0, "cannot read extended attribute");
        total = total
            .checked_add(size as usize)
            .context("extended attribute size overflow")?;
        ensure!(total <= 1024 * 1024, "extended attributes exceed 1 MiB");
        let mut value = vec![0u8; size as usize];
        let size =
            unsafe { libc::fgetxattr(fd, name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
        ensure!(
            size >= 0 && size as usize <= value.len(),
            "extended attribute changed"
        );
        value.truncate(size as usize);
        attributes.insert(name.to_bytes_with_nul().to_vec(), value);
    }
    Ok(attributes)
}

/// Moves files an unverified replacement left next to `target` into `~/.bob/recovery`,
/// so the workspace stays clean; anything that cannot be copied stays where it is.
pub(super) fn relocate_leftovers(
    target: &Path,
    leftovers: [&PathBuf; 2],
    home: &Path,
) -> Vec<String> {
    let directory = home.join(".bob").join("recovery");
    let target_name = target.file_name().unwrap_or_default().to_string_lossy();
    let mut notes = Vec::new();
    for leftover in leftovers {
        if !std::fs::symlink_metadata(leftover).is_ok_and(|metadata| metadata.is_file()) {
            continue;
        }
        let name = leftover.file_name().unwrap_or_default().to_string_lossy();
        let destination = directory.join(format!(
            "{target_name}.{}",
            name.trim_start_matches(".bob-")
        ));
        let moved = std::fs::create_dir_all(&directory)
            .and_then(|_| {
                // Flushing needs a writable handle on Windows.
                let mut copy = std::fs::File::create(&destination)?;
                std::io::copy(&mut std::fs::File::open(leftover)?, &mut copy)?;
                copy.sync_all()
            })
            .and_then(|_| std::fs::remove_file(leftover));
        notes.push(match moved {
            Ok(()) => format!("{} -> {}", leftover.display(), destination.display()),
            Err(error) => format!("{} kept in place ({error})", leftover.display()),
        });
    }
    notes
}

pub(super) async fn execute(
    service: &ToolService,
    invocation: Invocation,
    bound: Bound,
    cancel: &mut watch::Receiver<bool>,
) -> Result<ToolOutcome> {
    let _guards = tokio::select! {
        biased;
        _ = crate::kernel::cancelled(cancel) => return Ok(cancelled_before_effect("cancelled before file execution")),
        guards = service.file_locks.acquire(&bound.action) => guards,
    };
    let files = &service.files;
    let discovery_home = service.discovery_home.as_deref();
    match &bound.action {
        Action::Create { path, .. } => {
            let outcome = create::execute(&invocation, &bound, cancel)?;
            let root =
                if invocation.name == "write_file" && !outcome.is_error && !outcome.interrupted {
                    effect_root(&invocation, &bound.workspace_root).ok()
                } else {
                    None
                };
            let known = root.as_deref().zip(invocation.input["content"].as_str());
            update_write_evidence(files, &invocation, path, known, true).await;
            Ok(outcome)
        }
        Action::Read { path, snapshot } => {
            ensure!(
                invocation.name == "read_file",
                "prepared tool kind mismatch"
            );
            let input: ReadInput = serde_json::from_value(invocation.input.clone())?;
            let text = verify_file(&invocation, &bound, &input.path, path, snapshot)?;
            if cancellation_requested(cancel) {
                return Ok(cancelled_before_effect(
                    "cancelled before returning file contents",
                ));
            }
            #[cfg(test)]
            READ_INSTRUCTIONS_HOOK.with(|slot| {
                if let Some(hook) = slot.take() {
                    hook();
                }
            });
            let report = (|| -> Result<crate::project_instructions::InstructionReport> {
                let directory =
                    filesystem::Directory::open(path.parent().context("missing file parent")?)?;
                ensure!(
                    directory.identities()? == snapshot.ancestors,
                    "instruction scope changed since file read"
                );
                let context = crate::project_instructions::DiscoveryContext::from_workspace(
                    &bound.workspace_root,
                    discovery_home,
                )?;
                crate::project_instructions::load_with_context(
                    &bound.root,
                    &directory,
                    &context,
                    || cancellation_requested(cancel),
                )
            })()
            .unwrap_or_else(|error| {
                crate::project_instructions::InstructionReport {
                    failures: vec![format!("Project conventions unavailable: {error:#}")],
                    truncated: true,
                    ..Default::default()
                }
            });
            let page = read::page(&text, &input)?;
            let presentation = page.presentation(&report);
            let mut state = tokio::select! {
                biased;
                _ = crate::kernel::cancelled(cancel) => return Ok(cancelled_before_effect("cancelled before returning file conventions")),
                state = files.lock() => state,
            };
            let attachment = if report.failures.is_empty()
                && !report.truncated
                && !report.sources.is_empty()
                && state.instructions_already_attached(
                    &invocation.thread_id,
                    &bound.root,
                    report
                        .sources
                        .iter()
                        .map(|s| (s.source.clone(), s.scope.clone(), s.sha256.clone()))
                        .collect(),
                ) {
                String::new()
            } else {
                crate::project_instructions::attachment(&report)?
            };
            if cancellation_requested(cancel) {
                return Ok(cancelled_before_effect(
                    "cancelled before returning file conventions",
                ));
            }
            if !page.visible.is_empty() {
                let key = (invocation.thread_id, bound.root, path.clone());
                match state.reads.get_mut(&key) {
                    Some(evidence) if evidence.snapshot == *snapshot => {
                        evidence.add_visible(page.visible);
                    }
                    _ => {
                        let mut evidence = Evidence {
                            snapshot: snapshot.clone(),
                            text,
                            visible: Vec::new(),
                        };
                        evidence.add_visible(page.visible);
                        state.reads.insert(key.clone(), evidence);
                    }
                }
                state.touch_and_bound(&key);
            }
            drop(state);
            Ok(ToolOutcome {
                text: format!("{}{attachment}", page.body),
                is_error: false,
                interrupted: false,
                presentation: Some(presentation),
            })
        }
        Action::Edit {
            path,
            snapshot,
            result_sha256,
            staged,
            backup,
        } => {
            ensure!(
                matches!(
                    invocation.name.as_str(),
                    "edit_file" | "multi_edit" | "write_file"
                ),
                "prepared tool kind mismatch"
            );
            let requested = mutation_path(&invocation)?;
            let before = verify_file(&invocation, &bound, &requested, path, snapshot)?;
            let state = tokio::select! {
                biased;
                _ = crate::kernel::cancelled(cancel) => return Ok(cancelled_before_effect("cancelled before file replacement")),
                state = files.lock() => state,
            };
            require_evidence(&state, &invocation, &bound.root, path, snapshot)?;
            let fully_known = state
                .reads
                .get(&(
                    invocation.thread_id.clone(),
                    bound.root.clone(),
                    path.clone(),
                ))
                .is_some_and(Evidence::fully_read);
            drop(state);
            let after = mutation_result(&before, &invocation)?;
            ensure!(
                digest(after.as_bytes()) == *result_sha256,
                "prepared replacement hash mismatch"
            );
            if cancellation_requested(cancel) {
                return Ok(cancelled_before_effect("cancelled before file replacement"));
            }
            ensure!(
                staged.parent() == path.parent()
                    && backup.parent() == path.parent()
                    && staged != backup
                    && staged != path
                    && backup != path,
                "invalid staged recovery paths"
            );
            let mut outcome = guarded_replace(
                path,
                staged,
                backup,
                (&before, snapshot),
                &after,
                || verify_file(&invocation, &bound, &requested, path, snapshot).map(|_| ()),
                || cancellation_requested(cancel),
            );
            if let (Some(home), Ok(outcome)) = (discovery_home, outcome.as_mut()) {
                let moved = relocate_leftovers(path, [staged, backup], home);
                if !moved.is_empty() {
                    outcome.text.push_str(&format!(
                        "\nLeftover files moved out of the workspace: {}",
                        moved.join("; ")
                    ));
                }
            }
            let known = outcome
                .as_ref()
                .is_ok_and(|outcome| !outcome.is_error && !outcome.interrupted)
                .then_some((bound.root.as_path(), after.as_str()));
            update_write_evidence(files, &invocation, path, known, fully_known).await;
            outcome
        }
        Action::Shell { .. }
        | Action::Repository { .. }
        | Action::Skill { .. }
        | Action::Instructions { .. } => unreachable!(),
    }
}
