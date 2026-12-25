use crate::host::dto::{GitFileDto, GitStatusDto};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_GIT_DIFF_BYTES: usize = 256 * 1024;
const MAX_WORKSPACE_SCAN: usize = 8_000;
const MAX_GIT_FILES: usize = 500;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

pub fn empty_git_status() -> GitStatusDto {
    GitStatusDto {
        is_repo: false,
        branch: String::new(),
        ahead: 0,
        behind: 0,
        dirty: 0,
        files: Vec::new(),
    }
}

pub async fn run_git(workspace: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(workspace)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .ok()
        .and_then(Result::ok)
}

pub async fn git_status_for(workspace: &str) -> GitStatusDto {
    let root = PathBuf::from(workspace);
    if !root.is_dir() {
        return empty_git_status();
    }
    let Some(output) = run_git(
        &root,
        &[
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "-b",
        ],
    )
    .await
    else {
        return empty_git_status();
    };
    if !output.status.success() {
        return empty_git_status();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_git_status(&text)
}

pub async fn git_diff_for(workspace: &str, path: Option<&str>) -> String {
    let root = PathBuf::from(workspace);
    if !root.is_dir() {
        return String::new();
    }
    let target = path.map(str::trim).filter(|s| !s.is_empty());

    let mut args = vec!["-c", "core.quotepath=false", "diff", "HEAD"];
    if let Some(file) = target {
        args.push("--");
        args.push(file);
    }
    let diff_out = match run_git(&root, &args).await {
        Some(out) if out.status.success() => Some(out.stdout),
        _ => {
            let mut fallback = vec!["-c", "core.quotepath=false", "diff"];
            if let Some(file) = target {
                fallback.push("--");
                fallback.push(file);
            }
            run_git(&root, &fallback)
                .await
                .filter(|out| out.status.success())
                .map(|out| out.stdout)
        }
    };

    if let Some(bytes) = diff_out.filter(|b| !b.is_empty()) {
        return truncate_utf8_lossy(&bytes, MAX_GIT_DIFF_BYTES);
    }

    if let Some(rel) = target {
        if let Some(preview) = read_untracked_diff(&root, rel) {
            return preview;
        }
    }
    String::new()
}

pub async fn list_workspace_files(workspace: &str, query: &str) -> Vec<String> {
    let root = PathBuf::from(workspace);
    if !root.is_dir() {
        return Vec::new();
    }
    let files = if let Some(out) = run_git(
        &root,
        &[
            "-c",
            "core.quotepath=false",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .await
    .filter(|o| o.status.success())
    {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(MAX_WORKSPACE_SCAN)
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>()
    } else {
        let root_clone = root.clone();
        tokio::task::spawn_blocking(move || walk_workspace_files(&root_clone))
            .await
            .unwrap_or_default()
    };
    rank_workspace_files(files, query, 40)
}

pub fn parse_git_status(porcelain: &str) -> GitStatusDto {
    let mut branch = String::new();
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut files = Vec::new();
    let mut dirty = 0usize;

    for line in porcelain.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            parse_branch_header(rest, &mut branch, &mut ahead, &mut behind);
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = line[3..].trim();
        let path = raw_path
            .rsplit_once(" -> ")
            .map(|(_, dst)| dst)
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();
        let untracked = x == '?' && y == '?';
        let staged = !untracked && x != ' ' && x != '!';
        let unstaged = !untracked && y != ' ' && y != '!';
        let status = if untracked {
            "untracked".to_string()
        } else if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
            "conflict".to_string()
        } else if x == 'R' || y == 'R' {
            "renamed".to_string()
        } else if x == 'A' || y == 'A' {
            "added".to_string()
        } else if x == 'D' || y == 'D' {
            "deleted".to_string()
        } else {
            "modified".to_string()
        };
        dirty += 1;
        if files.len() < MAX_GIT_FILES {
            files.push(GitFileDto {
                path,
                status,
                staged,
                unstaged,
                untracked,
            });
        }
    }

    GitStatusDto {
        is_repo: true,
        branch,
        ahead,
        behind,
        dirty,
        files,
    }
}

fn parse_branch_header(header: &str, branch: &mut String, ahead: &mut u32, behind: &mut u32) {
    let head = header.strip_prefix("No commits yet on ").unwrap_or(header);
    let (main_part, bracket) = match head.split_once(" [") {
        Some((left, right)) => (left, Some(right.trim_end_matches(']'))),
        None => (head, None),
    };
    let name = main_part
        .split_once("...")
        .map(|(local, _)| local)
        .unwrap_or(main_part)
        .trim();
    *branch = if name == "HEAD (no branch)" {
        "detached".to_string()
    } else {
        name.to_string()
    };
    if let Some(info) = bracket {
        for part in info.split(',') {
            let part = part.trim();
            if let Some(n) = part.strip_prefix("ahead ") {
                if let Ok(v) = n.trim().parse::<u32>() {
                    *ahead = v;
                }
            } else if let Some(n) = part.strip_prefix("behind ") {
                if let Ok(v) = n.trim().parse::<u32>() {
                    *behind = v;
                }
            }
        }
    }
}

fn truncate_utf8_lossy(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.len() <= max_bytes {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut out = String::from_utf8_lossy(&bytes[..max_bytes]).into_owned();
    let kib = max_bytes / 1024;
    out.push_str(&format!("\n\n… diff truncated at {kib} KiB …\n"));
    out
}

fn read_untracked_diff(workspace: &Path, rel: &str) -> Option<String> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let root = std::fs::canonicalize(workspace).ok()?;
    let target = std::fs::canonicalize(root.join(rel_path)).ok()?;
    if !target.starts_with(&root) || !target.is_file() {
        return None;
    }
    let file = std::fs::File::open(&target).ok()?;
    let total_len = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    let max_read = (MAX_GIT_DIFF_BYTES / 2) + 1;
    let mut data = Vec::with_capacity(max_read.min(total_len as usize));
    std::io::Read::read_to_end(&mut std::io::Read::take(file, max_read as u64), &mut data).ok()?;
    if data.iter().take(4096).any(|&b| b == 0) {
        return Some(format!("Binary file {rel} ({total_len} bytes)\n"));
    }
    let text = truncate_utf8_lossy(&data, MAX_GIT_DIFF_BYTES / 2);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = format!(
        "--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for line in lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

fn walk_workspace_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(
                name_str.as_ref(),
                ".git" | "node_modules" | "target" | "dist" | ".next" | ".turbo" | ".venv"
            ) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                if let Ok(rel) = path.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                    if out.len() >= MAX_WORKSPACE_SCAN {
                        return out;
                    }
                }
            }
        }
    }
    out
}

pub fn rank_workspace_files(files: Vec<String>, query: &str, limit: usize) -> Vec<String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let mut sorted = files;
        sorted.sort();
        sorted.truncate(limit);
        return sorted;
    }
    let mut scored: Vec<(i32, String)> = files
        .into_iter()
        .filter_map(|path| fuzzy_file_score(&path, &q).map(|score| (score, path)))
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.len().cmp(&b.1.len()))
            .then_with(|| a.1.cmp(&b.1))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, p)| p).collect()
}

fn fuzzy_file_score(path: &str, query_lower: &str) -> Option<i32> {
    let lower = path.to_lowercase();
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    if basename == query_lower {
        return Some(1000);
    }
    if basename.starts_with(query_lower) {
        return Some(800 - (basename.len() as i32).min(200));
    }
    if basename.contains(query_lower) {
        return Some(600 - (basename.len() as i32).min(200));
    }
    if lower.contains(query_lower) {
        return Some(400 - (lower.len() as i32).min(200));
    }
    let mut chars = query_lower.chars().peekable();
    let mut gaps = 0i32;
    let mut started = false;
    for ch in lower.chars() {
        if chars.peek() == Some(&ch) {
            chars.next();
            started = true;
        } else if started {
            gaps += 1;
        }
    }
    if chars.peek().is_none() {
        Some(200 - gaps.min(180))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn untracked_directories_list_previewable_files() {
        let root = std::env::temp_dir().join(format!("bob-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        assert!(run_git(&root, &["init", "-q"])
            .await
            .unwrap()
            .status
            .success());
        let dir = root.join("apps/desktop/screenshots");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fixture.js"), "export const demo = true;\n").unwrap();
        let workspace = root.to_str().unwrap();
        let status = git_status_for(workspace).await;
        assert_eq!(status.files.len(), 1);
        let file = &status.files[0];
        assert!(file.untracked);
        assert_eq!(file.path, "apps/desktop/screenshots/fixture.js");
        let diff = git_diff_for(workspace, Some(&file.path)).await;
        assert!(diff.contains("+export const demo = true;"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_branch_ahead_behind_and_files() {
        let sample = "## main...origin/main [ahead 2, behind 1]\n M src/main.rs\nA  src/new.rs\n?? notes.txt\nR  old.rs -> moved.rs\n";
        let status = parse_git_status(sample);
        assert!(status.is_repo);
        assert_eq!(status.branch, "main");
        assert_eq!(status.ahead, 2);
        assert_eq!(status.behind, 1);
        assert_eq!(status.dirty, 4);
        assert_eq!(status.files[0].path, "src/main.rs");
        assert!(status.files[0].unstaged && !status.files[0].staged);
        assert_eq!(status.files[1].status, "added");
        assert!(status.files[1].staged);
        assert!(status.files[2].untracked);
        assert_eq!(status.files[3].path, "moved.rs");
        assert_eq!(status.files[3].status, "renamed");
    }

    #[test]
    fn ranks_basename_matches_ahead_of_subsequences() {
        let files = vec![
            "a/b/r/i/d/g/e.txt".to_string(),
            "apps/desktop/src-tauri/src/bridge.rs".to_string(),
            "src/bridge_helper.rs".to_string(),
        ];
        let ranked = rank_workspace_files(files, "bridge.rs", 10);
        assert_eq!(ranked[0], "apps/desktop/src-tauri/src/bridge.rs");
    }
}
