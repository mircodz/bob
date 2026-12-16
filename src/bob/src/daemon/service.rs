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
fn install_for_exe(exe: &std::path::Path) -> Result<String> {
    let task_cmd = format!("\"{}\" daemon run", exe.display());
    let status = std::process::Command::new("schtasks")
        .args([
            "/Create",
            "/F",
            "/SC",
            "ONLOGON",
            "/TN",
            "BobDaemon",
            "/TR",
            &task_cmd,
        ])
        .status()
        .context("register Windows scheduled task")?;
    if !status.success() {
        bail!("schtasks /Create failed with status {status}");
    }
    let _ = std::process::Command::new("schtasks")
        .args(["/Run", "/TN", "BobDaemon"])
        .status();
    Ok("Installed and started Windows logon task 'BobDaemon'.".into())
}

#[cfg(target_os = "windows")]
fn uninstall_platform() -> Result<String> {
    let _ = std::process::Command::new("schtasks")
        .args(["/End", "/TN", "BobDaemon"])
        .status();
    let status = std::process::Command::new("schtasks")
        .args(["/Delete", "/F", "/TN", "BobDaemon"])
        .status()
        .context("remove Windows scheduled task")?;
    if status.success() {
        Ok("Removed Windows logon task 'BobDaemon'.".into())
    } else {
        Ok("No Windows task 'BobDaemon' installed.".into())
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
    std::process::Command::new("schtasks")
        .args(["/Query", "/TN", "BobDaemon"])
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
