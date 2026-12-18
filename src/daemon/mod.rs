//! Background P2P daemon (`bob daemon`), QR pairing (`bob pair`), and device management (`bob devices`).

pub mod host;
pub mod ipc;
pub mod qr;
pub mod service;

use anyhow::{Context, Result};
use bob_p2p::{DeviceBook, P2pServer, RemotePaths, ServerConfig, TrustedDevice};
use bob_rpc::{read_frame, write_frame};
use host::DaemonHost;
use ipc::{platform as ipc_platform, ControlRequest, ControlResponse};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinHandle;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteDeviceInfo {
    pub endpoint_id: String,
    pub name: String,
    pub paired_at: u64,
    pub last_seen_at: u64,
    pub allow_yolo: bool,
}

impl From<TrustedDevice> for RemoteDeviceInfo {
    fn from(d: TrustedDevice) -> Self {
        Self {
            endpoint_id: d.endpoint_id,
            name: d.name,
            paired_at: d.paired_at,
            last_seen_at: d.last_seen_at,
            allow_yolo: d.allow_yolo,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteStatusInfo {
    pub running: bool,
    pub embedded: bool,
    pub pid: Option<u32>,
    pub endpoint_id: Option<String>,
    pub machine_name: String,
    pub relay_url: Option<String>,
    pub active_sessions: usize,
    pub service_installed: bool,
    pub devices: Vec<RemoteDeviceInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairTicketInfo {
    pub url: String,
    pub qr_svg: String,
    pub endpoint_id: String,
    pub machine_name: String,
    pub expires_in_secs: u64,
}

/// Handle for an in-process remote daemon started by Desktop.
pub struct EmbeddedDaemonHandle {
    shutdown: Arc<Notify>,
    task: JoinHandle<()>,
}

impl EmbeddedDaemonHandle {
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub async fn stop(self) {
        self.shutdown.notify_one();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.task).await;
    }
}

pub fn default_machine_name() -> String {
    std::env::var("BOB_MACHINE_NAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .or_else(|| std::env::var("COMPUTERNAME").ok())
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "bob-host".into())
}

pub async fn run_foreground(name: Option<String>, local_only: bool) -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    let identity = paths.load_or_create_identity()?;
    let machine_id = identity.public().to_string();
    let machine_name = name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_machine_name);

    let explicit_db = std::env::var_os("BOB_DATABASE").map(PathBuf::from);
    let database = crate::storage::resolve_database(explicit_db.as_deref(), std::env::home_dir)?;
    let default_workspace = std::env::current_dir()
        .ok()
        .or_else(std::env::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    let host = Arc::new(DaemonHost::new(
        database,
        default_workspace,
        machine_id.clone(),
        machine_name.clone(),
    ));
    let reaper = host.spawn_idle_reaper();

    let server = Arc::new(
        P2pServer::bind(
            ServerConfig {
                paths: paths.clone(),
                machine_name: machine_name.clone(),
                use_n0_network: !local_only,
            },
            host.clone(),
        )
        .await?,
    );
    if !local_only {
        server.wait_online(Duration::from_secs(5)).await;
    }

    let listener = ipc_platform::ControlListener::bind(&paths)?;
    let shutdown_signal = Arc::new(Notify::new());

    println!("bob daemon listening");
    println!("  machine : {machine_name}");
    println!("  node id : {}", server.endpoint_id());
    if let Some(relay) = server.relay_url() {
        println!("  relay   : {relay}");
    }
    println!("  devices : {}", server.list_devices().len());
    println!("Run `bob pair` in another terminal to pair your phone. Press Ctrl+C to stop.");

    let ipc_task = spawn_ipc_loop(
        listener,
        server.clone(),
        host.clone(),
        shutdown_signal.clone(),
        machine_name.clone(),
    );

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = shutdown_signal.notified() => {}
    }

    println!("\nShutting down bob daemon…");
    ipc_task.abort();
    let _ = ipc_task.await;
    reaper.abort();
    host.shutdown().await;
    server.shutdown().await;
    Ok(())
}

/// Start an in-process P2P daemon serving the standard `~/.bob/remote/daemon.sock` IPC
/// using a shared `SessionHost` and `PtyManager` so Desktop and remote clients never
/// contend on SQLite session leases.
pub async fn start_embedded_shared(
    session_host: Arc<crate::host::SessionHost>,
    pty_manager: Arc<crate::host::PtyManager>,
    name: Option<String>,
) -> Result<EmbeddedDaemonHandle> {
    let paths = RemotePaths::default_dir()?;
    let identity = paths.load_or_create_identity()?;
    let machine_id = identity.public().to_string();
    let machine_name = name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_machine_name);

    let host = Arc::new(DaemonHost::with_shared_host(
        session_host,
        pty_manager,
        machine_id,
        machine_name.clone(),
        false,
    ));
    let reaper = host.spawn_idle_reaper();

    let server = Arc::new(
        P2pServer::bind(
            ServerConfig {
                paths: paths.clone(),
                machine_name: machine_name.clone(),
                use_n0_network: true,
            },
            host.clone(),
        )
        .await?,
    );
    server.wait_online(Duration::from_secs(5)).await;

    let listener = ipc_platform::ControlListener::bind(&paths)?;
    let shutdown_signal = Arc::new(Notify::new());
    let ipc_task = spawn_ipc_loop(
        listener,
        server.clone(),
        host.clone(),
        shutdown_signal.clone(),
        machine_name,
    );

    let wait_shutdown = shutdown_signal.clone();
    let task = tokio::spawn(async move {
        wait_shutdown.notified().await;
        ipc_task.abort();
        let _ = ipc_task.await;
        reaper.abort();
        host.shutdown().await;
        server.shutdown().await;
    });

    Ok(EmbeddedDaemonHandle {
        shutdown: shutdown_signal,
        task,
    })
}

/// Start an in-process P2P daemon with its own standalone `SessionHost`.
pub async fn start_embedded(
    database: PathBuf,
    default_workspace: PathBuf,
    name: Option<String>,
) -> Result<EmbeddedDaemonHandle> {
    let session_host = Arc::new(crate::host::SessionHost::new(
        database,
        default_workspace,
        true,
    ));
    let pty_manager = Arc::new(crate::host::PtyManager::new());
    start_embedded_shared(session_host, pty_manager, name).await
}

fn spawn_ipc_loop(
    listener: ipc_platform::ControlListener,
    ipc_server: Arc<P2pServer>,
    ipc_host: Arc<DaemonHost>,
    ipc_shutdown: Arc<Notify>,
    ipc_machine_name: String,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok(mut stream) = listener.accept().await else {
                break;
            };
            let srv = ipc_server.clone();
            let h = ipc_host.clone();
            let stop = ipc_shutdown.clone();
            let mname = ipc_machine_name.clone();
            tokio::spawn(async move {
                let Ok(Some(req)) = read_frame::<_, ControlRequest>(&mut stream).await else {
                    return;
                };
                match req {
                    ControlRequest::Status => {
                        let resp = ControlResponse::Status {
                            pid: std::process::id(),
                            endpoint_id: srv.endpoint_id().to_string(),
                            machine_name: mname,
                            relay_url: srv.relay_url(),
                            active_sessions: h.active_session_count().await,
                            paired_devices: srv.list_devices().len(),
                        };
                        let _ = write_frame(&mut stream, &resp).await;
                    }
                    ControlRequest::StartPair { timeout_secs } => {
                        let ttl = Duration::from_secs(timeout_secs.clamp(15, 900));
                        let (ticket, rx) = srv.start_pairing(ttl).await;
                        let ticket_resp = ControlResponse::PairTicket {
                            url: ticket.to_url(),
                            endpoint_id: ticket.endpoint_id.to_string(),
                            machine_name: ticket.machine_name,
                        };
                        if write_frame(&mut stream, &ticket_resp).await.is_err() {
                            srv.cancel_pairing().await;
                            return;
                        }
                        let mut eof_buf = [0u8; 1];
                        tokio::select! {
                            res = tokio::time::timeout(ttl, rx) => {
                                match res {
                                    Ok(Ok(ev)) => {
                                        let _ = write_frame(
                                            &mut stream,
                                            &ControlResponse::PairComplete { device: ev.device },
                                        )
                                        .await;
                                    }
                                    _ => {
                                        srv.cancel_pairing().await;
                                        let _ =
                                            write_frame(&mut stream, &ControlResponse::PairTimeout).await;
                                    }
                                }
                            }
                            _ = tokio::io::AsyncReadExt::read(&mut stream, &mut eof_buf) => {
                                srv.cancel_pairing().await;
                            }
                        }
                    }
                    ControlRequest::CancelPair => {
                        srv.cancel_pairing().await;
                        let _ = write_frame(&mut stream, &ControlResponse::Ok).await;
                    }
                    ControlRequest::ReloadDevices => {
                        let resp = match srv.reload_devices() {
                            Ok(()) => ControlResponse::Ok,
                            Err(e) => ControlResponse::Err {
                                message: format!("{e:#}"),
                            },
                        };
                        let _ = write_frame(&mut stream, &resp).await;
                    }
                    ControlRequest::Stop => {
                        let _ = write_frame(&mut stream, &ControlResponse::Ok).await;
                        stop.notify_one();
                    }
                }
            });
        }
    })
}

/// Structured status snapshot for Desktop and programmatic callers.
pub async fn query_status(embedded_running: bool) -> Result<RemoteStatusInfo> {
    let paths = RemotePaths::default_dir()?;
    let book = DeviceBook::load(&paths).unwrap_or_default();
    let devices: Vec<RemoteDeviceInfo> = book.devices.into_iter().map(Into::into).collect();
    let service_installed = service::is_installed();

    if let Ok(mut stream) = ipc_platform::connect(&paths).await {
        if let Ok(ControlResponse::Status {
            pid,
            endpoint_id,
            machine_name,
            relay_url,
            active_sessions,
            ..
        }) = ipc::send_control(&mut stream, &ControlRequest::Status).await
        {
            return Ok(RemoteStatusInfo {
                running: true,
                embedded: embedded_running && pid == std::process::id(),
                pid: Some(pid),
                endpoint_id: Some(endpoint_id),
                machine_name,
                relay_url,
                active_sessions,
                service_installed,
                devices,
            });
        }
    }

    let endpoint_id = paths
        .identity_file()
        .is_file()
        .then(|| {
            paths
                .load_or_create_identity()
                .ok()
                .map(|k| k.public().to_string())
        })
        .flatten();
    Ok(RemoteStatusInfo {
        running: false,
        embedded: false,
        pid: None,
        endpoint_id,
        machine_name: default_machine_name(),
        relay_url: None,
        active_sessions: 0,
        service_installed,
        devices,
    })
}

/// Open a pairing window on the running daemon and return the QR/link ticket immediately,
/// along with a oneshot receiver that resolves once the phone pairs or the window expires.
pub async fn start_pair_session(
    timeout_secs: u64,
) -> Result<(PairTicketInfo, oneshot::Receiver<Result<RemoteDeviceInfo>>)> {
    let paths = RemotePaths::default_dir()?;
    let ttl_secs = timeout_secs.clamp(15, 900);
    let mut stream = ipc_platform::connect(&paths)
        .await
        .context("bob daemon is not running")?;
    let resp = ipc::send_control(
        &mut stream,
        &ControlRequest::StartPair {
            timeout_secs: ttl_secs,
        },
    )
    .await?;
    let ControlResponse::PairTicket {
        url,
        endpoint_id,
        machine_name,
    } = resp
    else {
        anyhow::bail!("unexpected daemon pairing response: {resp:?}");
    };
    let qr_svg = qr::render_svg_qr(&url)?;
    let ticket = PairTicketInfo {
        url,
        qr_svg,
        endpoint_id,
        machine_name,
        expires_in_secs: ttl_secs,
    };

    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let outcome = match read_frame::<_, ControlResponse>(&mut stream).await {
            Ok(Some(ControlResponse::PairComplete { device })) => Ok(device.into()),
            Ok(Some(ControlResponse::PairTimeout)) | Ok(None) => {
                Err(anyhow::anyhow!("Pairing window expired"))
            }
            Ok(Some(ControlResponse::Err { message })) => Err(anyhow::anyhow!("{message}")),
            Ok(Some(other)) => Err(anyhow::anyhow!("Unexpected pairing response: {other:?}")),
            Err(err) => Err(err),
        };
        let _ = tx.send(outcome);
    });

    Ok((ticket, rx))
}

pub async fn cancel_pair_session() -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    if let Ok(mut stream) = ipc_platform::connect(&paths).await {
        let _ = ipc::send_control(&mut stream, &ControlRequest::CancelPair).await;
    }
    Ok(())
}

pub async fn stop_daemon() -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    let mut stream = ipc_platform::connect(&paths)
        .await
        .context("bob daemon is not running")?;
    let _ = ipc::send_control(&mut stream, &ControlRequest::Stop).await?;
    Ok(())
}

pub async fn revoke_device(query: &str) -> Result<RemoteDeviceInfo> {
    let paths = RemotePaths::default_dir()?;
    let mut book = DeviceBook::load(&paths)?;
    let removed = book.revoke(query)?;
    book.save(&paths)?;
    if let Ok(mut stream) = ipc_platform::connect(&paths).await {
        let _ = ipc::send_control(&mut stream, &ControlRequest::ReloadDevices).await;
    }
    Ok(removed.into())
}

pub async fn run_status() -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    match ipc_platform::connect(&paths).await {
        Ok(mut stream) => match ipc::send_control(&mut stream, &ControlRequest::Status).await? {
            ControlResponse::Status {
                pid,
                endpoint_id,
                machine_name,
                relay_url,
                active_sessions,
                paired_devices,
            } => {
                println!("bob daemon is running (pid {pid})");
                println!("  machine         : {machine_name}");
                println!("  node id         : {endpoint_id}");
                if let Some(relay) = relay_url {
                    println!("  relay           : {relay}");
                }
                println!("  active sessions : {active_sessions}");
                println!("  paired devices  : {paired_devices}");
            }
            other => println!("Unexpected status response: {other:?}"),
        },
        Err(_) => {
            let book = DeviceBook::load(&paths).unwrap_or_default();
            println!("bob daemon is not running.");
            println!("  paired devices : {}", book.devices.len());
            println!("Start it with `bob daemon run`, or install as a background service with `bob daemon install`.");
        }
    }
    Ok(())
}

pub async fn run_stop() -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    let mut stream = ipc_platform::connect(&paths)
        .await
        .context("bob daemon does not appear to be running")?;
    let _ = ipc::send_control(&mut stream, &ControlRequest::Stop).await?;
    println!("Stopped bob daemon.");
    Ok(())
}

pub async fn run_pair(name: Option<String>, timeout_secs: u64) -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    let ttl_secs = timeout_secs.clamp(15, 900);

    // Preferred path: ask the already-running daemon to open a pairing window.
    if let Ok(mut stream) = ipc_platform::connect(&paths).await {
        let resp = ipc::send_control(
            &mut stream,
            &ControlRequest::StartPair {
                timeout_secs: ttl_secs,
            },
        )
        .await?;
        let ControlResponse::PairTicket {
            url, machine_name, ..
        } = resp
        else {
            anyhow::bail!("unexpected daemon pairing response: {resp:?}");
        };
        print_pairing_banner(&machine_name, &url, ttl_secs)?;
        match read_frame::<_, ControlResponse>(&mut stream).await? {
            Some(ControlResponse::PairComplete { device }) => {
                println!(
                    "\n✓ Paired '{}' ({}). Your phone can now reconnect anytime.",
                    device.name, device.endpoint_id
                );
                return Ok(());
            }
            Some(ControlResponse::PairTimeout) | None => {
                anyhow::bail!("pairing timed out after {ttl_secs}s; run `bob pair` again");
            }
            Some(ControlResponse::Err { message }) => anyhow::bail!("{message}"),
            Some(other) => anyhow::bail!("unexpected pairing result: {other:?}"),
        }
    }

    // Fallback: daemon isn't running yet, so open a temporary pairing endpoint directly.
    let identity = paths.load_or_create_identity()?;
    let machine_id = identity.public().to_string();
    let machine_name = name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_machine_name);
    let explicit_db = std::env::var_os("BOB_DATABASE").map(PathBuf::from);
    let database = crate::storage::resolve_database(explicit_db.as_deref(), std::env::home_dir)?;
    let default_workspace = std::env::current_dir()
        .ok()
        .or_else(std::env::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    let host = Arc::new(DaemonHost::new(
        database,
        default_workspace,
        machine_id,
        machine_name.clone(),
    ));
    let server = P2pServer::bind(
        ServerConfig {
            paths,
            machine_name: machine_name.clone(),
            use_n0_network: true,
        },
        host,
    )
    .await?;
    server.wait_online(Duration::from_secs(5)).await;
    let (ticket, rx) = server.start_pairing(Duration::from_secs(ttl_secs)).await;
    print_pairing_banner(&machine_name, &ticket.to_url(), ttl_secs)?;

    let res = tokio::select! {
        paired = tokio::time::timeout(Duration::from_secs(ttl_secs), rx) => {
            match paired {
                Ok(Ok(ev)) => {
                    println!(
                        "\n✓ Paired '{}' ({}).",
                        ev.device.name, ev.device.endpoint_id
                    );
                    println!("Start the daemon with `bob daemon run` (or `bob daemon install`) so your phone can connect anytime.");
                    Ok(())
                }
                _ => Err(anyhow::anyhow!("pairing timed out after {ttl_secs}s")),
            }
        }
        _ = tokio::signal::ctrl_c() => {
            println!("\nPairing cancelled.");
            Ok(())
        }
    };
    server.shutdown().await;
    res
}

fn print_pairing_banner(machine_name: &str, url: &str, ttl_secs: u64) -> Result<()> {
    println!("\nPair a phone with '{machine_name}' (expires in {ttl_secs}s):\n");
    print!("{}", qr::render_terminal_qr(url)?);
    println!("\nOr paste this pairing link into bob Mobile:\n  {url}\n");
    println!("Waiting for device to connect…");
    Ok(())
}

pub async fn run_devices_list() -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    let book = DeviceBook::load(&paths)?;
    if book.devices.is_empty() {
        println!("No paired devices. Run `bob pair` to pair a phone.");
        return Ok(());
    }
    println!("Paired devices ({}):", book.devices.len());
    for dev in &book.devices {
        let short_id: String = dev.endpoint_id.chars().take(12).collect();
        println!(
            "  {}  ({}…)  yolo={}",
            dev.name,
            short_id,
            if dev.allow_yolo { "allowed" } else { "blocked" }
        );
    }
    Ok(())
}

pub async fn run_devices_revoke(query: &str) -> Result<()> {
    let paths = RemotePaths::default_dir()?;
    let mut book = DeviceBook::load(&paths)?;
    let removed = book.revoke(query)?;
    book.save(&paths)?;
    // Notify running daemon if active so revocation applies immediately.
    if let Ok(mut stream) = ipc_platform::connect(&paths).await {
        let _ = ipc::send_control(&mut stream, &ControlRequest::ReloadDevices).await;
    }
    println!("Revoked '{}' ({}).", removed.name, removed.endpoint_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bob_p2p::{P2pClient, PairingTicket};
    use bob_rpc::RpcRequest;

    #[tokio::test]
    async fn daemon_host_serves_bootstrap_and_machine_info_over_p2p() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("bob-daemon-test-{}-{stamp}", std::process::id()));
        let host_paths = RemotePaths::in_dir(base.join("host"));
        let client_paths = RemotePaths::in_dir(base.join("client"));
        let db = base.join("sessions.sqlite");
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let id = host_paths.load_or_create_identity().unwrap();
        let host = Arc::new(DaemonHost::new(
            db,
            ws.clone(),
            id.public().to_string(),
            "Dev Laptop".into(),
        ));
        let server = P2pServer::bind(
            ServerConfig {
                paths: host_paths,
                machine_name: "Dev Laptop".into(),
                use_n0_network: false,
            },
            host.clone(),
        )
        .await
        .unwrap();
        let client = P2pClient::bind(client_paths, false).await.unwrap();

        let (ticket, _rx) = server.start_pairing(Duration::from_secs(30)).await;
        let parsed = PairingTicket::from_url(&ticket.to_url()).unwrap();
        let paired = client.pair(&parsed, "My iPhone").await.unwrap();
        assert_eq!(paired.name, "Dev Laptop");

        let session = client.connect_addr(server.addr()).await.unwrap();
        let info = session.call(RpcRequest::GetMachineInfo).await.unwrap();
        assert_eq!(info["machine_name"], "Dev Laptop");

        let boot = session.call(RpcRequest::GetBootstrap).await.unwrap();
        assert_eq!(boot["database_exists"], false);
        assert_eq!(boot["default_workspace"], ws.to_string_lossy().as_ref());

        let list = session
            .call(RpcRequest::ListSessions {
                search: None,
                workspace: None,
                before: None,
                limit: Some(10),
            })
            .await
            .unwrap();
        assert!(list["page"]["sessions"].as_array().unwrap().is_empty());

        session.close();
        client.close().await;
        host.shutdown().await;
        server.shutdown().await;
        let _ = std::fs::remove_dir_all(base);
    }
}
