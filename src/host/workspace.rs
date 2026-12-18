use crate::host::dto::{
    HostDirEntryDto, HostDirListingDto, WorkspaceDirEntryDto, WorkspaceFileDto,
};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

const MAX_WORKSPACE_FILE_BYTES: usize = 512 * 1024;
const MAX_DIR_ENTRIES: usize = 2_000;

pub async fn list_workspace_dir(
    workspace: String,
    rel_path: Option<String>,
) -> Result<Vec<WorkspaceDirEntryDto>> {
    tokio::task::spawn_blocking(move || {
        read_workspace_dir_entries(Path::new(&workspace), rel_path.as_deref())
    })
    .await
    .context("list workspace dir task failed")?
}

pub async fn read_workspace_file(workspace: String, rel_path: String) -> Result<WorkspaceFileDto> {
    tokio::task::spawn_blocking(move || {
        read_workspace_file_content(Path::new(&workspace), &rel_path)
    })
    .await
    .context("read workspace file task failed")?
}

pub async fn list_host_directories(
    path: Option<String>,
    default_workspace: PathBuf,
) -> Result<HostDirListingDto> {
    tokio::task::spawn_blocking(move || read_host_directories(path.as_deref(), &default_workspace))
        .await
        .context("list host directories task failed")?
}

fn resolve_workspace_subpath(workspace: &Path, rel: Option<&str>) -> Result<(PathBuf, PathBuf)> {
    let root = std::fs::canonicalize(workspace).context("workspace directory not found")?;
    anyhow::ensure!(root.is_dir(), "workspace is not a directory");
    let trimmed = rel.map(str::trim).unwrap_or("");
    if trimmed.is_empty() || trimmed == "." {
        return Ok((root.clone(), root));
    }
    let rel_path = Path::new(trimmed);
    anyhow::ensure!(
        !rel_path.is_absolute()
            && !rel_path.components().any(|c| matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )),
        "path must stay within the workspace"
    );
    let target = std::fs::canonicalize(root.join(rel_path)).context("path not found")?;
    anyhow::ensure!(target.starts_with(&root), "path escapes workspace boundary");
    Ok((root, target))
}

fn is_dimmed_workspace_entry(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | ".turbo"
            | ".venv"
            | "__pycache__"
            | ".cache"
            | ".DS_Store"
    )
}

fn read_workspace_dir_entries(
    workspace: &Path,
    rel: Option<&str>,
) -> Result<Vec<WorkspaceDirEntryDto>> {
    let (root, dir) = resolve_workspace_subpath(workspace, rel)?;
    anyhow::ensure!(dir.is_dir(), "path is not a directory");
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let (is_dir, size) = if ft.is_symlink() {
            let Ok(resolved) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !resolved.starts_with(&root) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&resolved) else {
                continue;
            };
            (meta.is_dir(), if meta.is_dir() { 0 } else { meta.len() })
        } else if ft.is_dir() {
            (true, 0)
        } else if ft.is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            (false, size)
        } else {
            continue;
        };
        let Ok(rel_entry) = path.strip_prefix(&root) else {
            continue;
        };
        let rel_str = rel_entry.to_string_lossy().replace('\\', "/");
        entries.push(WorkspaceDirEntryDto {
            ignored: is_dimmed_workspace_entry(&name),
            name,
            path: rel_str,
            is_dir,
            size,
        });
        if entries.len() >= MAX_DIR_ENTRIES {
            break;
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

fn read_workspace_file_content(workspace: &Path, rel: &str) -> Result<WorkspaceFileDto> {
    use std::io::Read;

    let (root, target) = resolve_workspace_subpath(workspace, Some(rel))?;
    anyhow::ensure!(target.is_file(), "path is not a file");
    let rel_str = target
        .strip_prefix(&root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| rel.to_owned());
    let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    let file = std::fs::File::open(&target).context("failed to open file")?;
    let mut buf = Vec::new();
    file.take((MAX_WORKSPACE_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .context("failed to read file")?;
    if buf.iter().take(8192).any(|&b| b == 0) {
        return Ok(WorkspaceFileDto {
            path: rel_str,
            content: String::new(),
            size,
            line_count: 0,
            truncated: false,
            is_binary: true,
        });
    }
    let truncated = buf.len() > MAX_WORKSPACE_FILE_BYTES;
    if truncated {
        buf.truncate(MAX_WORKSPACE_FILE_BYTES);
    }
    let content = String::from_utf8_lossy(&buf).into_owned();
    let line_count = if content.is_empty() {
        0
    } else {
        content.lines().count()
    };
    Ok(WorkspaceFileDto {
        path: rel_str,
        content,
        size,
        line_count,
        truncated,
        is_binary: false,
    })
}

fn read_host_directories(
    path: Option<&str>,
    default_workspace: &Path,
) -> Result<HostDirListingDto> {
    let home = std::env::home_dir();
    let raw_target = path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some(rest) = s.strip_prefix("~/") {
                if let Some(ref h) = home {
                    return h.join(rest);
                }
            } else if s == "~" {
                if let Some(ref h) = home {
                    return h.clone();
                }
            }
            PathBuf::from(s)
        })
        .unwrap_or_else(|| {
            if default_workspace.is_dir() {
                default_workspace.to_path_buf()
            } else {
                home.clone().unwrap_or_else(|| PathBuf::from("/"))
            }
        });
    let dir = std::fs::canonicalize(&raw_target)
        .with_context(|| format!("directory not found: {}", raw_target.display()))?;
    anyhow::ensure!(dir.is_dir(), "path is not a directory: {}", dir.display());

    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let entry_path = entry.path();
        let Ok(meta) = std::fs::metadata(&entry_path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let is_git_repo = entry_path.join(".git").exists();
        entries.push(HostDirEntryDto {
            name,
            path: entry_path.to_string_lossy().into_owned(),
            is_git_repo,
        });
        if entries.len() >= MAX_DIR_ENTRIES {
            break;
        }
    }
    entries.sort_by(|a, b| {
        let a_hidden = a.name.starts_with('.');
        let b_hidden = b.name.starts_with('.');
        a_hidden
            .cmp(&b_hidden)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(HostDirListingDto {
        path: dir.to_string_lossy().into_owned(),
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
        home: home.map(|h| h.to_string_lossy().into_owned()),
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_dir_and_file_reads_enforce_boundaries_and_handle_binary_and_truncation() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("bob-fs-explorer-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("README.md"), "hello\nworld\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("bin.dat"), b"\x00\x01\x02\x03").unwrap();
        std::fs::write(
            root.join("big.txt"),
            "a".repeat(MAX_WORKSPACE_FILE_BYTES + 128),
        )
        .unwrap();

        let entries = read_workspace_dir_entries(&root, None).unwrap();
        assert!(!entries.iter().any(|e| e.name == ".git"));
        let first_file = entries.iter().position(|e| !e.is_dir).unwrap();
        assert!(entries[..first_file].iter().all(|e| e.is_dir));
        assert!(entries.iter().any(|e| e.name == "target" && e.ignored));
        assert!(entries.iter().any(|e| e.name == "src" && !e.ignored));

        let nested = read_workspace_dir_entries(&root, Some("src")).unwrap();
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].path, "src/main.rs");

        let readme = read_workspace_file_content(&root, "README.md").unwrap();
        assert!(!readme.is_binary && !readme.truncated);
        assert_eq!(readme.line_count, 2);
        assert_eq!(readme.content, "hello\nworld\n");

        let bin = read_workspace_file_content(&root, "bin.dat").unwrap();
        assert!(bin.is_binary);
        assert!(bin.content.is_empty());

        let big = read_workspace_file_content(&root, "big.txt").unwrap();
        assert!(big.truncated);
        assert_eq!(big.content.len(), MAX_WORKSPACE_FILE_BYTES);

        assert!(read_workspace_dir_entries(&root, Some("../")).is_err());
        assert!(read_workspace_file_content(&root, "../etc/passwd").is_err());
        assert!(read_workspace_file_content(&root, "/etc/passwd").is_err());

        let listing = read_host_directories(Some(root.to_str().unwrap()), &root).unwrap();
        assert!(listing.entries.iter().any(|e| e.name == "src"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
