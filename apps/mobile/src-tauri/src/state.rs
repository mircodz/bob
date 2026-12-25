use anyhow::{anyhow, bail, Context, Result};
use bob_p2p::{P2pClient, P2pSession, PairedMachine, PairingTicket, RemotePaths};
use bob_rpc::{MachineInfo, RpcEvent, RpcRequest};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, OnceCell};
use tokio::task::JoinHandle;
use uuid::Uuid;

mod pty;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RPC_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Serialize)]
pub struct ConnectionStateEvent {
    pub state: &'static str,
    pub machine: Option<PairedMachine>,
    pub machine_info: Option<MachineInfo>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DeviceInfoDto {
    pub endpoint_id: String,
    pub default_device_name: String,
}

struct ActiveConn {
    machine: PairedMachine,
    machine_info: Option<MachineInfo>,
    session: Arc<P2pSession>,
    event_task: JoinHandle<()>,
    close_task: JoinHandle<()>,
    ptys: pty::Terminals,
}

impl Drop for ActiveConn {
    fn drop(&mut self) {
        self.event_task.abort();
        self.close_task.abort();
        self.session.close();
    }
}

#[derive(Default)]
struct Connections {
    current: Option<ActiveConn>,
    pending: Option<(String, Uuid)>,
}

impl Connections {
    fn clear(&mut self, app: &AppHandle) {
        self.pending = None;
        if let Some(mut conn) = self.current.take() {
            for event in conn.ptys.drain_exits() {
                let _ = app.emit("bob:pty-exit", event);
            }
        }
    }

    fn connected(&mut self, host_id: Option<&str>) -> Result<&mut ActiveConn> {
        let conn = self
            .current
            .as_mut()
            .filter(|c| !c.session.is_closed())
            .ok_or_else(|| anyhow!("Not connected to a bob host"))?;
        if host_id.is_some_and(|id| id != conn.machine.endpoint_id) {
            bail!("Connected to a different bob host");
        }
        Ok(conn)
    }
}

pub struct MobileState {
    data_dir: PathBuf,
    client: OnceCell<Arc<P2pClient>>,
    active: Arc<Mutex<Connections>>,
}

impl MobileState {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            client: OnceCell::new(),
            active: Arc::default(),
        }
    }

    pub async fn client(&self) -> Result<Arc<P2pClient>> {
        let client = self
            .client
            .get_or_try_init(|| async {
                let paths = RemotePaths::in_dir(self.data_dir.clone());
                let use_n0 = std::env::var("BOB_P2P_LOCAL_ONLY").as_deref() != Ok("1");
                let c = P2pClient::bind(paths, use_n0).await?;
                Ok::<_, anyhow::Error>(Arc::new(c))
            })
            .await?;
        Ok(Arc::clone(client))
    }

    pub async fn device_info(&self) -> Result<DeviceInfoDto> {
        let client = self.client().await?;
        Ok(DeviceInfoDto {
            endpoint_id: client.endpoint_id().to_string(),
            default_device_name: default_device_name(),
        })
    }

    pub async fn list_machines(&self) -> Result<Vec<PairedMachine>> {
        let client = self.client().await?;
        let mut machines = client.list_machines()?;
        machines.sort_by_key(|a| std::cmp::Reverse(a.last_connected_at));
        Ok(machines)
    }

    pub async fn connection_status(&self) -> ConnectionStateEvent {
        let guard = self.active.lock().await;
        match guard.current.as_ref() {
            Some(conn) if !conn.session.is_closed() => ConnectionStateEvent {
                state: "connected",
                machine: Some(conn.machine.clone()),
                machine_info: conn.machine_info.clone(),
                error: None,
            },
            _ => ConnectionStateEvent {
                state: "disconnected",
                machine: None,
                machine_info: None,
                error: None,
            },
        }
    }

    pub async fn pair_and_connect(
        &self,
        app: &AppHandle,
        ticket_uri: &str,
        device_name: Option<String>,
    ) -> Result<ConnectionStateEvent> {
        let ticket = PairingTicket::from_url(ticket_uri)
            .context("Invalid pairing code. Expected a bobpair://v2 link from `bob pair`.")?;
        let name = device_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_device_name);

        let client = self.client().await?;
        let paired = tokio::time::timeout(CONNECT_TIMEOUT, client.pair(&ticket, name))
            .await
            .map_err(|_| {
                anyhow!("Timed out reaching host while pairing. Make sure `bob daemon` is running.")
            })??;

        self.connect_machine(app, &paired.endpoint_id).await
    }

    pub async fn connect_machine(
        &self,
        app: &AppHandle,
        endpoint_id: &str,
    ) -> Result<ConnectionStateEvent> {
        let client = self.client().await?;
        let attempt = Uuid::new_v4();
        let machine = {
            let mut guard = self.active.lock().await;
            let machine = client
                .list_machines()?
                .into_iter()
                .find(|m| m.endpoint_id == endpoint_id)
                .ok_or_else(|| anyhow!("Machine is not paired anymore"))?;
            guard.clear(app);
            guard.pending = Some((machine.endpoint_id.clone(), attempt));
            let _ = app.emit(
                "bob:connection-state",
                ConnectionStateEvent {
                    state: "connecting",
                    machine: Some(machine.clone()),
                    machine_info: None,
                    error: None,
                },
            );
            machine
        };

        let result = async {
            let session = tokio::time::timeout(CONNECT_TIMEOUT, client.connect_machine(&machine))
                .await
                .map_err(|_| {
                    anyhow!(
                        "Timed out connecting to {}. Make sure `bob daemon` is running.",
                        machine.name
                    )
                })?
                .map_err(|err| anyhow!("Could not connect to {}: {err}", machine.name))?;
            let info = tokio::time::timeout(RPC_TIMEOUT, session.call(RpcRequest::GetMachineInfo))
                .await
                .map_err(|_| anyhow!("Timed out handshaking with {}.", machine.name))
                .and_then(|r| {
                    r.map_err(|err| anyhow!("Host rejected session ({err}). Try pairing again."))
                })
                .inspect_err(|_| session.close())?;
            Ok::<_, anyhow::Error>((
                Arc::new(session),
                serde_json::from_value::<MachineInfo>(info).ok(),
            ))
        }
        .await;

        // A late handshake must not replace a newer host or undo a disconnect.
        let mut guard = self.active.lock().await;
        if !guard
            .pending
            .as_ref()
            .is_some_and(|(_, token)| *token == attempt)
        {
            if let Ok((session, _)) = result {
                session.close();
            }
            bail!("Connection attempt cancelled");
        }
        guard.pending = None;
        let (session, machine_info) = result.inspect_err(|err| {
            let _ = app.emit(
                "bob:connection-state",
                ConnectionStateEvent {
                    state: "disconnected",
                    machine: Some(machine.clone()),
                    machine_info: None,
                    error: Some(err.to_string()),
                },
            );
        })?;

        let mut events_rx = session.subscribe_events();
        let app_ev = app.clone();
        let event_task = tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(RpcEvent::Live(v)) => {
                        let _ = app_ev.emit("bob:live", v);
                    }
                    Ok(RpcEvent::SessionStatus(v)) => {
                        let _ = app_ev.emit("bob:session-status", v);
                    }
                    Ok(RpcEvent::ReadonlyTick(v)) => {
                        let _ = app_ev.emit("bob:readonly-tick", v);
                    }
                    Ok(RpcEvent::LspStatus(v)) => {
                        let _ = app_ev.emit("bob:lsp-status", v);
                    }
                    Ok(RpcEvent::ProviderAuth(v)) => {
                        let _ = app_ev.emit("bob:provider-auth-event", v);
                    }
                    Ok(RpcEvent::MachineInfo(info)) => {
                        let _ = app_ev.emit("bob:machine-info", info);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let active_ref = Arc::clone(&self.active);
        let watched_session = Arc::clone(&session);
        let machine_closed = machine.clone();
        let app_close = app.clone();
        let close_task = tokio::spawn(async move {
            watched_session.closed().await;
            let mut guard = active_ref.lock().await;
            let is_same = guard
                .current
                .as_ref()
                .map(|c| Arc::ptr_eq(&c.session, &watched_session))
                .unwrap_or(false);
            if is_same {
                guard.clear(&app_close);
                let _ = app_close.emit(
                    "bob:connection-state",
                    ConnectionStateEvent {
                        state: "disconnected",
                        machine: Some(machine_closed),
                        machine_info: None,
                        error: Some("Connection closed".into()),
                    },
                );
            }
        });

        guard.current = Some(ActiveConn {
            ptys: pty::Terminals::default(),
            machine: machine.clone(),
            machine_info: machine_info.clone(),
            session,
            event_task,
            close_task,
        });

        let status = ConnectionStateEvent {
            state: "connected",
            machine: Some(machine),
            machine_info,
            error: None,
        };
        let _ = app.emit("bob:connection-state", status.clone());
        Ok(status)
    }

    pub async fn disconnect(&self, app: &AppHandle) {
        Self::clear_connection(&mut *self.active.lock().await, app);
    }

    fn clear_connection(guard: &mut Connections, app: &AppHandle) {
        guard.clear(app);
        let _ = app.emit(
            "bob:connection-state",
            ConnectionStateEvent {
                state: "disconnected",
                machine: None,
                machine_info: None,
                error: None,
            },
        );
    }

    pub async fn remove_machine(&self, app: &AppHandle, endpoint_id: &str) -> Result<bool> {
        let client = self.client().await?;
        let mut guard = self.active.lock().await;
        if guard
            .current
            .as_ref()
            .is_some_and(|c| c.machine.endpoint_id == endpoint_id)
            || guard
                .pending
                .as_ref()
                .is_some_and(|(id, _)| id == endpoint_id)
        {
            Self::clear_connection(&mut guard, app);
        }
        client.remove_machine(endpoint_id)
    }

    pub async fn rpc(&self, req: RpcRequest) -> Result<serde_json::Value> {
        self.rpc_on(None, req).await
    }

    pub async fn rpc_on(
        &self,
        host_id: Option<String>,
        req: RpcRequest,
    ) -> Result<serde_json::Value> {
        let session = {
            let mut guard = self.active.lock().await;
            Arc::clone(&guard.connected(host_id.as_deref())?.session)
        };
        let result = tokio::time::timeout(RPC_TIMEOUT, session.call(req))
            .await
            .map_err(|_| anyhow!("Request timed out waiting for bob host"))?;
        if !Arc::ptr_eq(&self.active.lock().await.connected(None)?.session, &session) {
            bail!("Connection changed while waiting for bob host");
        }
        result
    }
}

fn default_device_name() -> String {
    #[cfg(target_os = "ios")]
    {
        "iPhone".to_owned()
    }
    #[cfg(target_os = "android")]
    {
        "Android".to_owned()
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        std::env::var("HOSTNAME")
            .or_else(|_| std::env::var("COMPUTERNAME"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|h| format!("bob Remote ({h})"))
            .unwrap_or_else(|| "bob Remote".to_owned())
    }
}
