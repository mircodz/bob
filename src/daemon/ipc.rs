//! Local daemon control IPC so `bob pair`, `bob daemon status`, and `bob devices revoke`
//! communicate with the running background daemon.
//!
//! Uses a Unix domain socket (`~/.bob/remote/daemon.sock`) on Unix, and a loopback
//! TCP listener authenticated by a `0600` secret file (`~/.bob/remote/daemon.ctl`)
//! on Windows.

use anyhow::{Context, Result};
use bob_p2p::{RemotePaths, TrustedDevice};
use bob_rpc::{read_frame, write_frame};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ControlRequest {
    Status,
    StartPair { timeout_secs: u64 },
    CancelPair,
    ReloadDevices,
    Stop,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlResponse {
    Status {
        pid: u32,
        endpoint_id: String,
        machine_name: String,
        relay_url: Option<String>,
        active_sessions: usize,
        paired_devices: usize,
    },
    PairTicket {
        url: String,
        endpoint_id: String,
        machine_name: String,
    },
    PairComplete {
        device: TrustedDevice,
    },
    PairTimeout,
    Ok,
    Err {
        message: String,
    },
}

#[cfg(unix)]
pub mod platform {
    use super::*;
    use anyhow::bail;
    use std::path::PathBuf;
    use tokio::net::{UnixListener, UnixStream};

    pub struct ControlListener {
        listener: UnixListener,
        path: PathBuf,
    }

    impl ControlListener {
        pub fn bind(paths: &RemotePaths) -> Result<Self> {
            paths.ensure_dir()?;
            let path = paths.daemon_socket();
            if path.exists() {
                // Only unlink if stale (no daemon listening).
                if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                    bail!("bob daemon is already running ({})", path.display());
                }
                let _ = std::fs::remove_file(&path);
            }
            let listener = UnixListener::bind(&path)
                .with_context(|| format!("bind daemon control socket {}", path.display()))?;
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
            Ok(Self { listener, path })
        }

        pub async fn accept(&self) -> Result<UnixStream> {
            let (stream, _) = self.listener.accept().await?;
            Ok(stream)
        }
    }

    impl Drop for ControlListener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub async fn connect(paths: &RemotePaths) -> Result<UnixStream> {
        let path = paths.daemon_socket();
        UnixStream::connect(&path)
            .await
            .with_context(|| format!("connect to bob daemon at {}", path.display()))
    }
}

#[cfg(not(unix))]
pub mod platform {
    use super::*;
    use std::path::PathBuf;
    use tokio::net::{TcpListener, TcpStream};

    #[derive(Serialize, Deserialize)]
    struct ControlInfo {
        port: u16,
        secret: String,
    }

    fn ctl_path(paths: &RemotePaths) -> PathBuf {
        paths.dir.join("daemon.ctl")
    }

    pub struct ControlListener {
        listener: TcpListener,
        secret: String,
        path: PathBuf,
    }

    impl ControlListener {
        pub fn bind(paths: &RemotePaths) -> Result<Self> {
            paths.ensure_dir()?;
            let path = ctl_path(paths);
            if path.exists() {
                let already_running = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<ControlInfo>(&raw).ok())
                    .is_some_and(|info| {
                        std::net::TcpStream::connect(("127.0.0.1", info.port)).is_ok()
                    });
                if already_running {
                    anyhow::bail!("bob daemon is already running ({})", path.display());
                }
                let _ = std::fs::remove_file(&path);
            }
            let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
                .context("bind loopback daemon control port")?;
            std_listener.set_nonblocking(true)?;
            let port = std_listener.local_addr()?.port();
            let secret = uuid::Uuid::new_v4().to_string();
            let info = serde_json::to_vec(&ControlInfo {
                port,
                secret: secret.clone(),
            })?;
            std::fs::write(&path, info)?;
            let listener = TcpListener::from_std(std_listener)?;
            Ok(Self {
                listener,
                secret,
                path,
            })
        }

        pub async fn accept(&self) -> Result<TcpStream> {
            loop {
                let (mut stream, _) = self.listener.accept().await?;
                if let Ok(Ok(Some(token))) = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    read_frame::<_, String>(&mut stream),
                )
                .await
                {
                    if token == self.secret {
                        return Ok(stream);
                    }
                }
            }
        }
    }

    impl Drop for ControlListener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub async fn connect(paths: &RemotePaths) -> Result<TcpStream> {
        let raw = std::fs::read_to_string(ctl_path(paths)).context("bob daemon is not running")?;
        let info: ControlInfo = serde_json::from_str(&raw)?;
        let mut stream = TcpStream::connect(("127.0.0.1", info.port))
            .await
            .context("connect to bob daemon")?;
        write_frame(&mut stream, &info.secret).await?;
        Ok(stream)
    }
}

pub async fn send_control<S>(stream: &mut S, req: &ControlRequest) -> Result<ControlResponse>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    write_frame(stream, req).await?;
    read_frame(stream)
        .await?
        .context("daemon closed control connection")
}
