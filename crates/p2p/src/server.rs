use crate::identity::{DeviceBook, RemotePaths, TrustedDevice};
use crate::pairing::{ActivePairing, PairingEvent, PairingTicket};
use crate::{PAIR_ALPN, RPC_ALPN};
use anyhow::{Context, Result};
use async_trait::async_trait;
use bob_rpc::{
    read_frame, write_frame, PairRequest, PairResponse, RpcEvent, RpcRequest, RpcResponse,
};
use iroh::endpoint::{presets, Connection};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::{broadcast, oneshot, Mutex};
use tokio::task::JoinHandle;

#[derive(Clone, Debug)]
pub struct PeerContext {
    pub endpoint_id: EndpointId,
    pub device: TrustedDevice,
}

#[async_trait]
pub trait RpcHandler: Send + Sync + 'static {
    async fn handle(&self, peer: PeerContext, req: RpcRequest) -> RpcResponse;
    fn subscribe_events(&self) -> broadcast::Receiver<RpcEvent>;
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub paths: RemotePaths,
    pub machine_name: String,
    /// Set to `false` for deterministic offline unit tests (direct loopback only).
    pub use_n0_network: bool,
}

impl ServerConfig {
    pub fn default_with_name(machine_name: impl Into<String>) -> Result<Self> {
        Ok(Self {
            paths: RemotePaths::default_dir()?,
            machine_name: machine_name.into(),
            use_n0_network: true,
        })
    }
}

pub struct P2pServer {
    endpoint: Endpoint,
    paths: RemotePaths,
    machine_name: String,
    devices: Arc<StdMutex<DeviceBook>>,
    active_pairing: Arc<Mutex<Option<ActivePairing>>>,
    accept_task: JoinHandle<()>,
}

impl P2pServer {
    pub async fn bind<H: RpcHandler>(config: ServerConfig, handler: Arc<H>) -> Result<Self> {
        let secret: SecretKey = config.paths.load_or_create_identity()?;
        let book = DeviceBook::load(&config.paths)?;
        let devices = Arc::new(StdMutex::new(book));
        let active_pairing: Arc<Mutex<Option<ActivePairing>>> = Arc::new(Mutex::new(None));

        let endpoint = if config.use_n0_network {
            Endpoint::builder(presets::N0)
                .secret_key(secret)
                .alpns(vec![RPC_ALPN.to_vec(), PAIR_ALPN.to_vec()])
                .bind()
                .await
                .context("bind iroh P2P endpoint")?
        } else {
            Endpoint::builder(presets::Minimal)
                .secret_key(secret)
                .relay_mode(RelayMode::Disabled)
                .alpns(vec![RPC_ALPN.to_vec(), PAIR_ALPN.to_vec()])
                .bind()
                .await
                .context("bind local-only iroh P2P endpoint")?
        };

        let ep_clone = endpoint.clone();
        let devices_clone = devices.clone();
        let pairing_clone = active_pairing.clone();
        let paths_clone = config.paths.clone();
        let machine_name_clone = config.machine_name.clone();

        let accept_task = tokio::spawn(async move {
            while let Some(incoming) = ep_clone.accept().await {
                let devices = devices_clone.clone();
                let pairing = pairing_clone.clone();
                let paths = paths_clone.clone();
                let machine_name = machine_name_clone.clone();
                let handler = handler.clone();
                let ep = ep_clone.clone();
                tokio::spawn(async move {
                    let Ok(connecting) = incoming.accept() else {
                        return;
                    };
                    let Ok(conn) = connecting.await else {
                        return;
                    };
                    let alpn = conn.alpn().to_vec();
                    if alpn.as_slice() == PAIR_ALPN {
                        handle_pair_connection(conn, ep, paths, machine_name, devices, pairing)
                            .await;
                    } else if alpn.as_slice() == RPC_ALPN {
                        handle_rpc_connection(conn, paths, devices, handler).await;
                    } else {
                        conn.close(400u32.into(), b"unknown alpn");
                    }
                });
            }
        });

        Ok(Self {
            endpoint,
            paths: config.paths,
            machine_name: config.machine_name,
            devices,
            active_pairing,
            accept_task,
        })
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn relay_url(&self) -> Option<String> {
        self.endpoint
            .addr()
            .relay_urls()
            .next()
            .map(ToString::to_string)
    }

    pub fn direct_addrs(&self) -> Vec<SocketAddr> {
        self.endpoint.addr().ip_addrs().copied().collect()
    }

    /// Wait briefly for the endpoint to learn its home relay (when using N0 network).
    pub async fn wait_online(&self, timeout: Duration) {
        let _ = tokio::time::timeout(timeout, self.endpoint.online()).await;
    }

    /// Mint a fresh single-use pairing ticket valid for `ttl`.
    pub async fn start_pairing(
        &self,
        ttl: Duration,
    ) -> (PairingTicket, oneshot::Receiver<PairingEvent>) {
        let ticket = PairingTicket::generate(
            self.endpoint.id(),
            self.machine_name.clone(),
            self.relay_url(),
            self.direct_addrs(),
        );
        let (slot, rx) = ActivePairing::new(ticket.clone(), ttl);
        *self.active_pairing.lock().await = Some(slot);
        (ticket, rx)
    }

    pub async fn cancel_pairing(&self) {
        *self.active_pairing.lock().await = None;
    }

    pub fn list_devices(&self) -> Vec<TrustedDevice> {
        self.devices
            .lock()
            .map(|b| b.devices.clone())
            .unwrap_or_default()
    }

    pub fn revoke_device(&self, query: &str) -> Result<TrustedDevice> {
        let mut book = self
            .devices
            .lock()
            .map_err(|_| anyhow::anyhow!("device book lock poisoned"))?;
        let removed = book.revoke(query)?;
        book.save(&self.paths)?;
        Ok(removed)
    }

    /// Reload devices from disk (e.g., if `bob devices revoke` modified `devices.json`).
    pub fn reload_devices(&self) -> Result<()> {
        let fresh = DeviceBook::load(&self.paths)?;
        let mut book = self
            .devices
            .lock()
            .map_err(|_| anyhow::anyhow!("device book lock poisoned"))?;
        *book = fresh;
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.endpoint.close().await;
        self.accept_task.abort();
    }
}

async fn handle_pair_connection(
    conn: Connection,
    endpoint: Endpoint,
    paths: RemotePaths,
    machine_name: String,
    devices: Arc<StdMutex<DeviceBook>>,
    active_pairing: Arc<Mutex<Option<ActivePairing>>>,
) {
    let remote_id = conn.remote_id();
    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return;
    };
    let req: PairRequest = match read_frame(&mut recv).await {
        Ok(Some(r)) => r,
        _ => return,
    };

    let relay_url = endpoint.addr().relay_urls().next().map(ToString::to_string);
    let mut slot_guard = active_pairing.lock().await;
    let response = match slot_guard.as_ref() {
        Some(slot) if slot.verify_token(&req.token) => {
            let mut slot = slot_guard.take().expect("checked Some");
            let saved = {
                let mut book = match devices.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                let dev = book.add_or_update(remote_id, req.device_name);
                if let Err(err) = book.save(&paths) {
                    Err(err)
                } else {
                    Ok(dev)
                }
            };
            match saved {
                Ok(dev) => {
                    if let Some(tx) = slot.notify.take() {
                        let _ = tx.send(PairingEvent { device: dev });
                    }
                    PairResponse {
                        accepted: true,
                        machine_id: endpoint.id().to_string(),
                        machine_name,
                        relay_url,
                        reason: None,
                    }
                }
                Err(err) => PairResponse {
                    accepted: false,
                    machine_id: endpoint.id().to_string(),
                    machine_name,
                    relay_url,
                    reason: Some(format!("failed to save device trust: {err}")),
                },
            }
        }
        Some(slot) if slot.is_expired() => {
            *slot_guard = None;
            PairResponse {
                accepted: false,
                machine_id: endpoint.id().to_string(),
                machine_name,
                relay_url,
                reason: Some("pairing code expired; run `bob pair` again".into()),
            }
        }
        Some(_) => PairResponse {
            accepted: false,
            machine_id: endpoint.id().to_string(),
            machine_name,
            relay_url,
            reason: Some("invalid pairing token".into()),
        },
        None => PairResponse {
            accepted: false,
            machine_id: endpoint.id().to_string(),
            machine_name,
            relay_url,
            reason: Some("host is not currently accepting pairing; run `bob pair` first".into()),
        },
    };
    drop(slot_guard);

    let _ = write_frame(&mut send, &response).await;
    let _ = send.finish();
    // Wait briefly for the client to read the response before closing.
    let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
}

async fn handle_rpc_connection<H: RpcHandler>(
    conn: Connection,
    paths: RemotePaths,
    devices: Arc<StdMutex<DeviceBook>>,
    handler: Arc<H>,
) {
    let remote_id = conn.remote_id();
    let trusted_device = {
        let mut book = match devices.lock() {
            Ok(g) => g,
            Err(_) => {
                conn.close(500u32.into(), b"internal error");
                return;
            }
        };
        let Some(dev) = book.get(&remote_id).cloned() else {
            conn.close(403u32.into(), b"untrusted device");
            return;
        };
        book.touch(&remote_id);
        let _ = book.save(&paths);
        dev
    };

    let peer_ctx = PeerContext {
        endpoint_id: remote_id,
        device: trusted_device,
    };

    // Dedicated ordered server -> client push stream for live events.
    let event_conn = conn.clone();
    let mut events_rx = handler.subscribe_events();
    let event_task = tokio::spawn(async move {
        let Ok(mut send) = event_conn.open_uni().await else {
            return;
        };
        loop {
            match events_rx.recv().await {
                Ok(ev) => {
                    if write_frame(&mut send, &ev).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
        let _ = send.finish();
    });

    // Accept concurrent bi-directional RPC streams until the connection closes.
    loop {
        let (mut send, mut recv) = match conn.accept_bi().await {
            Ok(pair) => pair,
            Err(_) => break,
        };
        // Re-check trust on every request so `bob devices revoke` takes effect immediately.
        let still_trusted = devices
            .lock()
            .map(|b| b.is_trusted(&remote_id))
            .unwrap_or(false);
        if !still_trusted {
            conn.close(403u32.into(), b"device revoked");
            break;
        }
        let handler = handler.clone();
        let peer = peer_ctx.clone();
        tokio::spawn(async move {
            let req: RpcRequest = match read_frame(&mut recv).await {
                Ok(Some(r)) => r,
                Ok(None) => return,
                Err(err) => {
                    let _ = write_frame(&mut send, &RpcResponse::err(err.to_string())).await;
                    let _ = send.finish();
                    return;
                }
            };
            let resp = handler.handle(peer, req).await;
            let _ = write_frame(&mut send, &resp).await;
            let _ = send.finish();
        });
    }

    event_task.abort();
}
