use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RELEASE: &str = "https://api.github.com/repos/mircodz/bob/releases/latest";
/// Installed in this order, so a busy helper or desktop app stops the update before bob changes.
const EXECUTABLES: [(&str, bool); 4] = [
    ("bob-exec", true),
    ("bob-desktop", false),
    ("graft", false),
    ("bob", true),
];
const TARGET: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("aarch64-apple-darwin")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("x86_64-unknown-linux-gnu")
} else if cfg!(all(windows, target_arch = "x86_64")) {
    Some("x86_64-pc-windows-msvc")
} else {
    None
};

struct Swap {
    target: PathBuf,
    staged: PathBuf,
    aside: PathBuf,
}

impl Swap {
    fn new(directory: &Path, name: &str) -> Self {
        let pid = std::process::id();
        let file =
            |tag: &str| directory.join(format!("{name}{tag}{}", std::env::consts::EXE_SUFFIX));
        Self {
            target: file(""),
            staged: file(&format!(".{pid}.new")),
            aside: file(&format!(".{pid}.old")),
        }
    }
}

struct Download {
    name: &'static str,
    swap: Swap,
    url: String,
    sha256: String,
}

pub async fn run() -> Result<()> {
    let target = TARGET.context(
        "there is no prebuilt bob for this platform; build it from source with cargo install",
    )?;
    let executable = std::env::current_exe().context("locate the running bob")?;
    let directory = executable
        .parent()
        .context("the running bob has no parent directory")?;
    remove_leftovers(directory, false);
    let client = reqwest::Client::builder()
        .user_agent(bob::core::USER_AGENT)
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .build()?;
    let response = client
        .get(RELEASE)
        .send()
        .await
        .context("fetch the latest release from GitHub")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("no release has been published yet; try again once CI on main has finished");
    }
    let release: serde_json::Value = response.error_for_status()?.json().await?;
    let tag = release["tag_name"]
        .as_str()
        .context("the latest release has no tag")?;
    let asset_url = |name: &str| {
        release["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|asset| asset["name"] == name)
            .and_then(|asset| asset["browser_download_url"].as_str())
            .map(str::to_owned)
    };
    let sums_url =
        asset_url("SHA256SUMS").with_context(|| format!("release {tag} has no SHA256SUMS"))?;
    let sums = client
        .get(sums_url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;

    let mut all = Vec::new();
    for (name, required) in EXECUTABLES {
        let asset = format!("{name}-{target}{}", std::env::consts::EXE_SUFFIX);
        let Some(expected) = checksum(&sums, &asset).map(str::to_owned) else {
            if required {
                bail!("SHA256SUMS does not list {asset}");
            }
            continue;
        };
        let Some(url) = asset_url(&asset) else {
            if required {
                bail!("release {tag} has no {asset}");
            }
            continue;
        };
        let swap = if name == "graft" {
            let tools = prepare_tools(directory)?;
            remove_leftovers(&tools, true);
            Swap::new(&tools, name)
        } else {
            Swap::new(directory, name)
        };
        all.push(Download {
            name,
            swap,
            url,
            sha256: expected,
        });
    }

    let pending: Vec<Download> = all
        .into_iter()
        .filter(|download| {
            !std::fs::read(&download.swap.target)
                .is_ok_and(|bytes| sha256(&bytes) == download.sha256)
        })
        .collect();
    if pending.is_empty() {
        println!("bob is already up to date ({tag}).");
        return Ok(());
    }

    let names: Vec<&str> = pending.iter().map(|d| d.name).collect();
    println!("Downloading {} {tag} for {target} …", names.join(", "));
    let result = download_and_install(&client, &pending).await;
    for download in &pending {
        let _ = std::fs::remove_file(&download.swap.staged);
        if result.is_ok() {
            let _ = std::fs::remove_file(&download.swap.aside);
        }
    }
    let version = result?;
    let has_desktop = pending.iter().any(|d| d.name == "bob-desktop");
    if let Some(version) = version {
        let extra = if has_desktop { " (+ desktop)" } else { "" };
        println!(
            "Updated bob {} → {}{extra} in {}.",
            env!("BOB_VERSION"),
            version.strip_prefix("bob ").unwrap_or(&version),
            directory.display()
        );
        println!("Restart any open bob sessions to use it.");
    } else if has_desktop {
        println!("Installed bob-desktop ({tag}) in {}.", directory.display());
        println!("Run `bob desktop` to launch it.");
    } else {
        println!(
            "Updated {} ({tag}) in {}.",
            names.join(", "),
            directory.display()
        );
    }
    Ok(())
}

fn prepare_tools(directory: &Path) -> Result<PathBuf> {
    if let Err(error) = std::fs::create_dir(directory.join("tools")) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
    }
    let tools = bob::bundled_tools::directory(directory)?;
    let target = Swap::new(&tools, "graft").target;
    if let Ok(metadata) = std::fs::symlink_metadata(&target) {
        ensure!(
            metadata.is_file(),
            "expected a regular file at {}",
            target.display()
        );
    }
    Ok(tools)
}

async fn download_and_install(
    client: &reqwest::Client,
    downloads: &[Download],
) -> Result<Option<String>> {
    for download in downloads {
        let bytes = client
            .get(&download.url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        ensure!(
            sha256(&bytes) == download.sha256,
            "{} does not match its published checksum; the release may have been replaced mid-download, so try again",
            download.url
        );
        write_executable(&download.swap.staged, &bytes)?;
    }
    let version = if let Some(bob) = downloads.iter().find(|d| d.name == "bob") {
        Some(
            version_of(&bob.swap.staged)
                .await
                .context("the downloaded bob does not run on this machine")?,
        )
    } else {
        None
    };
    install(
        &downloads
            .iter()
            .map(|download| &download.swap)
            .collect::<Vec<_>>(),
    )?;
    Ok(version)
}

fn write_executable(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file =
        std::fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

async fn version_of(path: &Path) -> Result<String> {
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(path)
            .arg("--version")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("it did not answer --version within 30 seconds")??;
    ensure!(
        output.status.success(),
        "--version exited with {}",
        output.status
    );
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Moves each target aside and its staged replacement into place, restoring
/// every earlier pair if a later one fails.
fn install(swaps: &[&Swap]) -> Result<()> {
    for (index, swap) in swaps.iter().enumerate() {
        if let Err(error) = replace(swap) {
            for done in swaps[..index].iter().rev() {
                let _ = std::fs::rename(&done.target, &done.staged);
                let _ = std::fs::rename(&done.aside, &done.target);
            }
            return Err(error);
        }
    }
    Ok(())
}

fn replace(swap: &Swap) -> Result<()> {
    let moved = match std::fs::rename(&swap.target, &swap.aside) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            let hint = if cfg!(windows) {
                ". If an open bob session is running a shell command or bob desktop is open, wait for it to finish (or close desktop) and run bob update again"
            } else {
                ""
            };
            return Err(error)
                .with_context(|| format!("could not move {} aside{hint}", swap.target.display()));
        }
    };
    if let Err(error) = std::fs::rename(&swap.staged, &swap.target) {
        if moved {
            let _ = std::fs::rename(&swap.aside, &swap.target);
        }
        return Err(error).with_context(|| format!("could not install {}", swap.target.display()));
    }
    Ok(())
}

fn remove_leftovers(directory: &Path, bundled: bool) {
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("graft.") == bundled && is_leftover(&name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn is_leftover(file: &str) -> bool {
    let Some(file) = file.strip_suffix(std::env::consts::EXE_SUFFIX) else {
        return false;
    };
    EXECUTABLES.iter().any(|(name, _)| {
        file.strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('.'))
            .and_then(|rest| {
                rest.strip_suffix(".new")
                    .or_else(|| rest.strip_suffix(".old"))
            })
            .is_some_and(|pid| pid.parse::<u32>().is_ok())
    })
}

fn checksum<'a>(sums: &'a str, asset: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (digest, name) = line.split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == asset).then_some(digest)
    })
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("bob-update-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pair(directory: &Path) -> (Swap, Swap) {
        let helper = Swap::new(directory, "bob-exec");
        let bob = Swap::new(directory, "bob");
        std::fs::write(&helper.target, "old exec").unwrap();
        std::fs::write(&helper.staged, "new exec").unwrap();
        std::fs::write(&bob.target, "old bob").unwrap();
        std::fs::write(&bob.staged, "new bob").unwrap();
        (helper, bob)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn checksums_are_found_by_asset_name() {
        let sums = "aaa  bob-aarch64-apple-darwin\nbbb *bob-exec-aarch64-apple-darwin\nccc  bob-desktop-aarch64-apple-darwin\n";
        assert_eq!(checksum(sums, "bob-aarch64-apple-darwin"), Some("aaa"));
        assert_eq!(checksum(sums, "bob-exec-aarch64-apple-darwin"), Some("bbb"));
        assert_eq!(
            checksum(sums, "bob-desktop-aarch64-apple-darwin"),
            Some("ccc")
        );
        assert_eq!(checksum(sums, "bob"), None);
    }

    #[test]
    fn only_files_left_by_an_update_count_as_leftovers() {
        let suffix = std::env::consts::EXE_SUFFIX;
        assert!(is_leftover(&format!("bob.123.old{suffix}")));
        assert!(is_leftover(&format!("bob-exec.9.new{suffix}")));
        assert!(is_leftover(&format!("bob-desktop.42.old{suffix}")));
        assert!(!is_leftover(&format!("bob{suffix}")));
        assert!(!is_leftover(&format!("bob-exec{suffix}")));
        assert!(!is_leftover(&format!("bob-desktop{suffix}")));
        assert!(!is_leftover(&format!("bob.old{suffix}")));
        assert!(!is_leftover(&format!("bobcat.1.old{suffix}")));
    }

    #[test]
    fn install_replaces_both_executables() {
        let directory = TestDir::new("install");
        let (helper, bob) = pair(&directory.0);
        install(&[&helper, &bob]).unwrap();
        assert_eq!(read(&helper.target), "new exec");
        assert_eq!(read(&bob.target), "new bob");
        assert_eq!(read(&bob.aside), "old bob");
        assert!(!helper.staged.exists() && !bob.staged.exists());
    }

    #[test]
    fn install_can_add_new_desktop_binary_without_existing_target() {
        let directory = TestDir::new("install-desktop");
        let desktop = Swap::new(&directory.0, "bob-desktop");
        std::fs::write(&desktop.staged, "new desktop").unwrap();
        install(&[&desktop]).unwrap();
        assert_eq!(read(&desktop.target), "new desktop");
        assert!(!desktop.staged.exists());
        assert!(!desktop.aside.exists());
    }

    #[test]
    fn graft_is_installed_under_tools_and_rolled_back_with_bob() {
        let directory = TestDir::new("graft");
        let tools = prepare_tools(&directory.0).unwrap();
        assert_eq!(tools, directory.0.join("tools"));
        let graft = Swap::new(&tools, "graft");
        std::fs::write(&graft.staged, "v1").unwrap();
        install(&[&graft]).unwrap();
        assert_eq!(prepare_tools(&directory.0).unwrap(), tools);
        std::fs::write(&graft.staged, "v2").unwrap();
        let bob = Swap::new(&directory.0, "bob");
        assert!(install(&[&graft, &bob]).is_err());
        assert_eq!(read(&graft.target), "v1");
        remove_leftovers(&tools, true);
        assert!(!graft.staged.exists());
        assert!(graft.target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn update_rejects_linked_tools_directory() {
        let directory = TestDir::new("graft-link");
        std::os::unix::fs::symlink(&directory.0, directory.0.join("tools")).unwrap();
        assert!(prepare_tools(&directory.0).is_err());
    }

    #[test]
    fn failed_install_restores_the_previous_pair() {
        let directory = TestDir::new("rollback");
        let (helper, bob) = pair(&directory.0);
        std::fs::remove_file(&bob.staged).unwrap();
        assert!(install(&[&helper, &bob]).is_err());
        assert_eq!(read(&helper.target), "old exec");
        assert_eq!(read(&bob.target), "old bob");
        assert!(!helper.aside.exists() && !bob.aside.exists());
    }

    #[cfg(windows)]
    #[test]
    fn busy_helper_stops_the_update_before_bob_changes() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = TestDir::new("busy");
        let (helper, bob) = pair(&directory.0);
        let _running = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
            .open(&helper.target)
            .unwrap();
        let error = install(&[&helper, &bob]).unwrap_err();
        assert!(
            format!("{error:#}").contains("wait for it to finish"),
            "{error:#}"
        );
        assert_eq!(read(&bob.target), "old bob");
        assert_eq!(read(&bob.staged), "new bob");
    }
}
