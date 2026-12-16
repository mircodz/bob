//! User-level background service registration for `bob daemon install` / `uninstall`.

use anyhow::{bail, Context, Result};

pub fn install() -> Result<String> {
    let exe = std::env::current_exe().context("locate current bob executable")?;
    install_for_exe(&exe)
}

pub fn install_for_path(exe: &std::path::Path) -> Result<String> {
    install_for_exe(exe)
}

pub fn uninstall() -> Result<String> {
    uninstall_platform()
}

pub fn is_installed() -> bool {
    is_installed_platform()
}

/// Spawn `bob daemon run` detached in the background, logging to `~/.bob/remote/daemon.log`.
pub fn spawn_background(exe: &std::path::Path) -> Result<()> {
    let clean_exe = strip_verbatim_prefix(exe);
    let mut cmd = std::process::Command::new(&clean_exe);
    cmd.args(["daemon", "run"])
        .stdin(std::process::Stdio::null());

    if let Some(home) = std::env::home_dir() {
        let log_dir = home.join(".bob").join("remote");
        if std::fs::create_dir_all(&log_dir).is_ok() {
            if let Ok(log_file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_dir.join("daemon.log"))
            {
                if let Ok(err_file) = log_file.try_clone() {
                    cmd.stdout(std::process::Stdio::from(log_file))
                        .stderr(std::process::Stdio::from(err_file));
                } else {
                    cmd.stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                }
            } else {
                cmd.stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
            }
        }
    } else {
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .with_context(|| format!("spawn background daemon ({clean_exe})"))?;
    Ok(())
}

fn strip_verbatim_prefix(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_run_command(exe: &std::path::Path) -> String {
    format!("\"{}\" daemon start", strip_verbatim_prefix(exe))
}

#[cfg(target_os = "macos")]
fn install_for_exe(exe: &std::path::Path) -> Result<String> {
    let home = std::env::home_dir().context("locate home directory")?;
    let agents_dir = home.join("Library").join("LaunchAgents");
    std::fs::create_dir_all(&agents_dir)?;
    let log_dir = home.join(".bob").join("remote");
    std::fs::create_dir_all(&log_dir)?;
    let plist_path = agents_dir.join("dev.bob.daemon.plist");
    let exe_str = exe.to_string_lossy();
    let log_path = log_dir.join("daemon.log");
    let log_str = log_path.to_string_lossy();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.bob.daemon</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe_str}</string>
    <string>daemon</string>
    <string>run</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{log_str}</string>
  <key>StandardErrorPath</key>
  <string>{log_str}</string>
</dict>
</plist>
"#
    );
    std::fs::write(&plist_path, plist)?;
    let _ = std::process::Command::new("launchctl")
        .args(["unload", "-w"])
        .arg(&plist_path)
        .status();
    let status = std::process::Command::new("launchctl")
        .args(["load", "-w"])
        .arg(&plist_path)
        .status()
        .context("run launchctl load")?;
    if !status.success() {
        bail!("launchctl load failed with status {status}");
    }
    Ok(format!(
        "Installed and started LaunchAgent at {}",
        plist_path.display()
    ))
}

#[cfg(target_os = "macos")]
fn uninstall_platform() -> Result<String> {
    let home = std::env::home_dir().context("locate home directory")?;
    let plist_path = home
        .join("Library")
        .join("LaunchAgents")
        .join("dev.bob.daemon.plist");
    if plist_path.exists() {
        let _ = std::process::Command::new("launchctl")
            .args(["unload", "-w"])
            .arg(&plist_path)
            .status();
        std::fs::remove_file(&plist_path)?;
        Ok(format!("Removed LaunchAgent {}", plist_path.display()))
    } else {
        Ok("No LaunchAgent installed.".into())
    }
}

#[cfg(target_os = "linux")]
fn install_for_exe(exe: &std::path::Path) -> Result<String> {
    let home = std::env::home_dir().context("locate home directory")?;
    let unit_dir = home.join(".config").join("systemd").join("user");
    std::fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("bob-daemon.service");
    let unit = format!(
        "[Unit]\nDescription=bob P2P remote control daemon\nAfter=network-online.target\n\n[Service]\nExecStart={} daemon run\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n",
        exe.display()
    );
    std::fs::write(&unit_path, unit)?;
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    let status = std::process::Command::new("systemctl")
        .args(["--user", "enable", "--now", "bob-daemon.service"])
        .status()
        .context("run systemctl --user enable --now")?;
    if !status.success() {
        bail!("systemctl enable failed with status {status}");
    }
    Ok(format!(
        "Installed and started systemd user unit at {}",
        unit_path.display()
    ))
}

#[cfg(target_os = "linux")]
fn uninstall_platform() -> Result<String> {
    let home = std::env::home_dir().context("locate home directory")?;
    let unit_path = home
        .join(".config")
        .join("systemd")
        .join("user")
        .join("bob-daemon.service");
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "disable", "--now", "bob-daemon.service"])
        .status();
    if unit_path.exists() {
        std::fs::remove_file(&unit_path)?;
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        Ok(format!("Removed systemd user unit {}", unit_path.display()))
    } else {
        Ok("No systemd user unit installed.".into())
    }
}

#[cfg(target_os = "windows")]
const WINDOWS_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const WINDOWS_RUN_VALUE: &str = "BobDaemon";

#[cfg(target_os = "windows")]
fn hidden_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(target_os = "windows")]
fn install_for_exe(exe: &std::path::Path) -> Result<String> {
    let run_cmd = windows_run_command(exe);
    let output = hidden_command("reg")
        .args([
            "add",
            WINDOWS_RUN_KEY,
            "/v",
            WINDOWS_RUN_VALUE,
            "/t",
            "REG_SZ",
            "/d",
            &run_cmd,
            "/f",
        ])
        .output()
        .context("register Windows logon autostart entry")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        if detail.is_empty() {
            bail!("reg add failed with status {}", output.status);
        }
        bail!("reg add failed with status {}: {detail}", output.status);
    }
    // Best-effort cleanup of any legacy scheduled task from earlier versions.
    let _ = hidden_command("schtasks")
        .args(["/End", "/TN", WINDOWS_RUN_VALUE])
        .output();
    let _ = hidden_command("schtasks")
        .args(["/Delete", "/F", "/TN", WINDOWS_RUN_VALUE])
        .output();

    spawn_background(exe)?;
    Ok("Installed Windows logon autostart (HKCU\\...\\Run\\BobDaemon) and started background daemon.".into())
}

#[cfg(target_os = "windows")]
fn uninstall_platform() -> Result<String> {
    let reg_removed = hidden_command("reg")
        .args(["delete", WINDOWS_RUN_KEY, "/v", WINDOWS_RUN_VALUE, "/f"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let _ = hidden_command("schtasks")
        .args(["/End", "/TN", WINDOWS_RUN_VALUE])
        .output();
    let task_removed = hidden_command("schtasks")
        .args(["/Delete", "/F", "/TN", WINDOWS_RUN_VALUE])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if reg_removed || task_removed {
        Ok("Removed Windows logon autostart 'BobDaemon'.".into())
    } else {
        Ok("No Windows background service 'BobDaemon' installed.".into())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn install_for_exe(_exe: &std::path::Path) -> Result<String> {
    bail!("background service installation is not supported on this OS; run `bob daemon run`")
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn uninstall_platform() -> Result<String> {
    Ok("No background service installed.".into())
}

#[cfg(target_os = "macos")]
fn is_installed_platform() -> bool {
    std::env::home_dir()
        .map(|h| {
            h.join("Library")
                .join("LaunchAgents")
                .join("dev.bob.daemon.plist")
                .is_file()
        })
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn is_installed_platform() -> bool {
    std::env::home_dir()
        .map(|h| {
            h.join(".config")
                .join("systemd")
                .join("user")
                .join("bob-daemon.service")
                .is_file()
        })
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn is_installed_platform() -> bool {
    let reg_present = hidden_command("reg")
        .args(["query", WINDOWS_RUN_KEY, "/v", WINDOWS_RUN_VALUE])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if reg_present {
        return true;
    }
    hidden_command("schtasks")
        .args(["/Query", "/TN", WINDOWS_RUN_VALUE])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn is_installed_platform() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn strip_verbatim_prefix_normalizes_local_and_unc_paths() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\alice\bin\bob.exe")),
            r"C:\Users\alice\bin\bob.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\bob.exe")),
            r"\\server\share\bob.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new("/usr/local/bin/bob")),
            "/usr/local/bin/bob"
        );
    }

    #[test]
    fn windows_run_command_quotes_clean_executable_for_detached_start() {
        assert_eq!(
            windows_run_command(Path::new(r"\\?\C:\Program Files\bob\bob.exe")),
            r#""C:\Program Files\bob\bob.exe" daemon start"#
        );
    }
}
