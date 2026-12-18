use crate::client::{P2pClient, P2pSession, RemotePtyHandle};
use crate::identity::{PairedMachine, RemotePaths};
use crate::pairing::PairingTicket;
use anyhow::{anyhow, bail, Context, Result};
use bob_rpc::{MachineInfo, PtyServerFrame, RpcEvent, RpcRequest};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, Mutex, OnceCell};
use tokio::task::JoinHandle;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RPC_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MachineStatusDto {
    pub id: String,
    pub name: String,
    pub state: String,
    pub os: Option<String>,
    pub version: Option<String>,
    pub relay_url: Option<String>,
    pub paired_at: u64,
    pub last_connected_at: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum PoolEvent {
    MachineState(MachineStatusDto),
    Rpc { host_id: String, event: RpcEvent },
}

struct LiveMachine {
    machine: PairedMachine,
    machine_info: Option<MachineInfo>,
    session: Arc<P2pSession>,
    event_task: JoinHandle<()>,
    close_task: JoinHandle<()>,
}

impl LiveMachine {
    fn shutdown(self) {
        self.event_task.abort();
        self.close_task.abort();
        self.session.close();
    }

    fn status(&self) -> MachineStatusDto {
        MachineStatusDto {
            id: self.machine.endpoint_id.clone(),
            name: self
                .machine_info
                .as_ref()
                .map(|m| m.machine_name.clone())
                .unwrap_or_else(|| self.machine.name.clone()),
            state: "connected".into(),
            os: self.machine_info.as_ref().map(|m| m.os.clone()),
            version: self.machine_info.as_ref().map(|m| m.version.clone()),
            relay_url: self.machine.relay_url.clone(),
            paired_at: self.machine.paired_at,
            last_connected_at: self.machine.last_connected_at,
            error: None,
        }
    }
}

/// Concurrent multi-machine P2P client pool shared by Desktop and CLI clients.
pub struct MachinePool {
    paths: RemotePaths,
    use_n0_network: bool,
    client: OnceCell<Arc<P2pClient>>,
    live: Arc<Mutex<HashMap<String, LiveMachine>>>,
    errors: Arc<Mutex<HashMap<String, String>>>,
    events_tx: broadcast::Sender<PoolEvent>,
}

impl MachinePool {
    pub fn new(paths: RemotePaths, use_n0_network: bool) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            paths,
            use_n0_network,
            client: OnceCell::new(),
            live: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashMap::new())),
            events_tx,
        }
    }

    pub fn default_client() -> Result<Self> {
        let paths = RemotePaths::default_client_dir()?;
        let use_n0 = std::env::var("BOB_P2P_LOCAL_ONLY").as_deref() != Ok("1");
        Ok(Self::new(paths, use_n0))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PoolEvent> {
        self.events_tx.subscribe()
    }

    pub async fn client(&self) -> Result<Arc<P2pClient>> {
        let client = self
            .client
            .get_or_try_init(|| async {
                let c = P2pClient::bind(self.paths.clone(), self.use_n0_network).await?;
                Ok::<_, anyhow::Error>(Arc::new(c))
            })
            .await?;
        Ok(Arc::clone(client))
    }

    pub async fn list_machines(&self) -> Result<Vec<MachineStatusDto>> {
        let saved = crate::identity::PairedMachines::load(&self.paths)?.machines;
        let live_guard = self.live.lock().await;
        let err_guard = self.errors.lock().await;
        let mut out = Vec::with_capacity(saved.len());
        for m in saved {
            if let Some(conn) = live_guard.get(&m.endpoint_id) {
                if !conn.session.is_closed() {
                    out.push(conn.status());
                    continue;
                }
            }
            let err = err_guard.get(&m.endpoint_id).cloned();
            let state = if err.is_some() {
                "error"
            } else {
                "disconnected"
            };
            out.push(MachineStatusDto {
                id: m.endpoint_id,
                name: m.name,
                state: state.into(),
                os: None,
                version: None,
                relay_url: m.relay_url,
                paired_at: m.paired_at,
                last_connected_at: m.last_connected_at,
                error: err,
            });
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.last_connected_at));
        Ok(out)
    }

    pub async fn pair_machine(
        &self,
        ticket_uri: &str,
        device_name: Option<String>,
    ) -> Result<MachineStatusDto> {
        let ticket = PairingTicket::from_url(ticket_uri)
            .context("Invalid pairing code. Expected a bobpair://v2 link from `bob pair`.")?;
        let name = device_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_client_name);
        let client = self.client().await?;
        let paired = tokio::time::timeout(CONNECT_TIMEOUT, client.pair(&ticket, name))
            .await
            .map_err(|_| {
                anyhow!("Timed out reaching host while pairing. Make sure `bob daemon` is running.")
            })??;
        self.connect_saved_machine(paired).await
    }

    pub async fn connect_machine(&self, endpoint_id: &str) -> Result<MachineStatusDto> {
        let store = crate::identity::PairedMachines::load(&self.paths)?;
        let machine = store
            .find_by_query(endpoint_id)
            .cloned()
            .context("Machine is not paired")?;
        self.connect_saved_machine(machine).await
    }

    async fn connect_saved_machine(&self, machine: PairedMachine) -> Result<MachineStatusDto> {
        let host_id = machine.endpoint_id.clone();

        // Reuse an already-open healthy connection.
        {
            let guard = self.live.lock().await;
            if let Some(existing) = guard.get(&host_id) {
                if !existing.session.is_closed() {
                    return Ok(existing.status());
                }
            }
        }

        self.errors.lock().await.remove(&host_id);
        let connecting_dto = MachineStatusDto {
            id: host_id.clone(),
            name: machine.name.clone(),
            state: "connecting".into(),
            os: None,
            version: None,
            relay_url: machine.relay_url.clone(),
            paired_at: machine.paired_at,
            last_connected_at: machine.last_connected_at,
            error: None,
        };
        let _ = self.events_tx.send(PoolEvent::MachineState(connecting_dto));

        let client = self.client().await?;
        let session =
            match tokio::time::timeout(CONNECT_TIMEOUT, client.connect_machine(&machine)).await {
                Ok(Ok(s)) => Arc::new(s),
                Ok(Err(err)) => {
                    let msg = format!("Could not connect to {}: {err}", machine.name);
                    self.record_error(&machine, msg.clone()).await;
                    bail!("{msg}");
                }
                Err(_) => {
                    let msg = format!(
                        "Timed out connecting to {}. Make sure `bob daemon` is running.",
                        machine.name
                    );
                    self.record_error(&machine, msg.clone()).await;
                    bail!("{msg}");
                }
            };

        let machine_info: Option<MachineInfo> =
            match tokio::time::timeout(RPC_TIMEOUT, session.call(RpcRequest::GetMachineInfo)).await
            {
                Ok(Ok(val)) => serde_json::from_value(val).ok(),
                Ok(Err(err)) => {
                    session.close();
                    let msg = format!("Host rejected session ({err}). Try pairing again.");
                    self.record_error(&machine, msg.clone()).await;
                    bail!("{msg}");
                }
                Err(_) => {
                    session.close();
                    let msg = format!("Timed out handshaking with {}.", machine.name);
                    self.record_error(&machine, msg.clone()).await;
                    bail!("{msg}");
                }
            };

        // Persist updated connection timestamp and machine name if changed.
        if let Ok(mut store) = crate::identity::PairedMachines::load(&self.paths) {
            let name = machine_info
                .as_ref()
                .map(|m| m.machine_name.clone())
                .unwrap_or_else(|| machine.name.clone());
            store.upsert(
                machine.endpoint_id.clone(),
                name,
                machine.relay_url.clone(),
                machine.direct_addrs.clone(),
            );
            let _ = store.save(&self.paths);
        }

        let mut events_rx = session.subscribe_events();
        let tx_ev = self.events_tx.clone();
        let ev_host_id = host_id.clone();
        let event_task = tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(ev) => {
                        let _ = tx_ev.send(PoolEvent::Rpc {
                            host_id: ev_host_id.clone(),
                            event: ev,
                        });
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let live_ref = Arc::clone(&self.live);
        let errors_ref = Arc::clone(&self.errors);
        let watched_session = Arc::clone(&session);
        let closed_machine = machine.clone();
        let closed_host_id = host_id.clone();
        let tx_close = self.events_tx.clone();
        let close_task = tokio::spawn(async move {
            watched_session.closed().await;
            let mut guard = live_ref.lock().await;
            let is_same = guard
                .get(&closed_host_id)
                .is_some_and(|c| Arc::ptr_eq(&c.session, &watched_session));
            if is_same {
                guard.remove(&closed_host_id);
                drop(guard);
                let msg = "Connection closed".to_string();
                errors_ref
                    .lock()
                    .await
                    .insert(closed_host_id.clone(), msg.clone());
                let _ = tx_close.send(PoolEvent::MachineState(MachineStatusDto {
                    id: closed_host_id,
                    name: closed_machine.name,
                    state: "disconnected".into(),
                    os: None,
                    version: None,
                    relay_url: closed_machine.relay_url,
                    paired_at: closed_machine.paired_at,
                    last_connected_at: closed_machine.last_connected_at,
                    error: Some(msg),
                }));
            }
        });

        let live_entry = LiveMachine {
            machine,
            machine_info,
            session,
            event_task,
            close_task,
        };
        let status = live_entry.status();

        let previous = self.live.lock().await.insert(host_id, live_entry);
        if let Some(prev) = previous {
            prev.shutdown();
        }
        let _ = self.events_tx.send(PoolEvent::MachineState(status.clone()));
        Ok(status)
    }

    async fn record_error(&self, machine: &PairedMachine, msg: String) {
        self.errors
            .lock()
            .await
            .insert(machine.endpoint_id.clone(), msg.clone());
        let _ = self
            .events_tx
            .send(PoolEvent::MachineState(MachineStatusDto {
                id: machine.endpoint_id.clone(),
                name: machine.name.clone(),
                state: "error".into(),
                os: None,
                version: None,
                relay_url: machine.relay_url.clone(),
                paired_at: machine.paired_at,
                last_connected_at: machine.last_connected_at,
                error: Some(msg),
            }));
    }

    pub async fn disconnect_machine(&self, endpoint_id: &str) {
        self.errors.lock().await.remove(endpoint_id);
        let removed = self.live.lock().await.remove(endpoint_id);
        if let Some(conn) = removed {
            let m = conn.machine.clone();
            conn.shutdown();
            let _ = self
                .events_tx
                .send(PoolEvent::MachineState(MachineStatusDto {
                    id: m.endpoint_id,
                    name: m.name,
                    state: "disconnected".into(),
                    os: None,
                    version: None,
                    relay_url: m.relay_url,
                    paired_at: m.paired_at,
                    last_connected_at: m.last_connected_at,
                    error: None,
                }));
        }
    }

    pub async fn remove_machine(&self, endpoint_id: &str) -> Result<bool> {
        self.disconnect_machine(endpoint_id).await;
        let mut store = crate::identity::PairedMachines::load(&self.paths)?;
        let removed = store.remove(endpoint_id);
        store.save(&self.paths)?;
        Ok(removed)
    }

    pub async fn session(&self, endpoint_id: &str) -> Result<Arc<P2pSession>> {
        {
            let guard = self.live.lock().await;
            if let Some(conn) = guard.get(endpoint_id) {
                if !conn.session.is_closed() {
                    return Ok(Arc::clone(&conn.session));
                }
            }
        }
        // Auto-connect if the machine is paired.
        self.connect_machine(endpoint_id).await?;
        let guard = self.live.lock().await;
        guard
            .get(endpoint_id)
            .filter(|c| !c.session.is_closed())
            .map(|c| Arc::clone(&c.session))
            .ok_or_else(|| anyhow!("Not connected to machine {endpoint_id}"))
    }

    pub async fn rpc(&self, endpoint_id: &str, req: RpcRequest) -> Result<serde_json::Value> {
        let session = self.session(endpoint_id).await?;
        tokio::time::timeout(RPC_TIMEOUT, session.call(req))
            .await
            .map_err(|_| anyhow!("Request timed out waiting for remote bob host"))?
    }

    pub async fn open_pty(
        &self,
        endpoint_id: &str,
        id: String,
        workspace: String,
        cols: u16,
        rows: u16,
    ) -> Result<(RemotePtyHandle, mpsc::Receiver<PtyServerFrame>)> {
        let session = self.session(endpoint_id).await?;
        tokio::time::timeout(CONNECT_TIMEOUT, session.open_pty(id, workspace, cols, rows))
            .await
            .map_err(|_| anyhow!("Timed out opening remote terminal stream"))?
    }

    pub async fn shutdown(&self) {
        let all: Vec<LiveMachine> = self.live.lock().await.drain().map(|(_, v)| v).collect();
        for conn in all {
            conn.shutdown();
        }
    }
}

fn default_client_name() -> String {
    let host = std::env::var("BOB_MACHINE_NAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .filter(|s| !s.is_empty())
        });
    match host {
        Some(h) => format!("{h} (client)"),
        None => "bob client".into(),
    }
}
