use anyhow::{ensure, Result};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

fn plain_metadata(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "unexpected reparse point at {}",
            path.display()
        );
    }
    Ok(metadata)
}

pub fn directory(bin: &Path) -> Result<PathBuf> {
    let tools = bin.join("tools");
    ensure!(
        plain_metadata(&tools)?.is_dir(),
        "expected a directory without links at {}",
        tools.display()
    );
    Ok(tools)
}

pub(crate) fn agent_path() -> Option<OsString> {
    let exe = env::current_exe().ok()?;
    let bin = dunce::simplified(&exe).parent()?;
    path_with_graft(bin, env::var_os("PATH").as_deref())
}

fn path_with_graft(bin: &Path, inherited: Option<&OsStr>) -> Option<OsString> {
    let tools = directory(bin).ok()?;
    let graft = tools.join(format!("graft{}", env::consts::EXE_SUFFIX));
    let metadata = plain_metadata(&graft).ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    let rest = inherited.into_iter().flat_map(env::split_paths);
    env::join_paths(std::iter::once(tools).chain(rest)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_path_only_prepends_an_installed_bundle() {
        let bin = env::temp_dir().join(format!("bob tools {}", uuid::Uuid::new_v4()));
        let tools = bin.join("tools");
        fs::create_dir_all(&tools).unwrap();
        let original = env::join_paths([bin.join("other"), bin.join("git")]).unwrap();
        assert!(path_with_graft(&bin, Some(&original)).is_none());
        let graft = tools.join(format!("graft{}", env::consts::EXE_SUFFIX));
        fs::write(&graft, b"test").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(path_with_graft(&bin, Some(&original)).is_none());
            fs::set_permissions(&graft, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let result = path_with_graft(&bin, Some(&original)).unwrap();
        assert_eq!(
            env::split_paths(&result).collect::<Vec<_>>(),
            [tools, bin.join("other"), bin.join("git")]
        );
        fs::remove_dir_all(&bin).unwrap();
    }
}
