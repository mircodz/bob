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
}

impl ActiveConn {
    fn shutdown(self) {
        self.event_task.abort();
        self.close_task.abort();
        self.session.close();
    }
}

pub struct MobileState {
    data_dir: PathBuf,
    client: OnceCell<Arc<P2pClient>>,
    active: Arc<Mutex<Option<ActiveConn>>>,
}

impl MobileState {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            client: OnceCell::new(),
            active: Arc::new(Mutex::new(None)),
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
        match guard.as_ref() {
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

        self.connect_saved_machine(app, paired).await
    }

    pub async fn connect_machine(
        &self,
        app: &AppHandle,
        endpoint_id: &str,
    ) -> Result<ConnectionStateEvent> {
        let client = self.client().await?;
        let machine = client
            .list_machines()?
            .into_iter()
            .find(|m| m.endpoint_id == endpoint_id)
            .ok_or_else(|| anyhow!("Machine is not paired anymore"))?;
        self.connect_saved_machine(app, machine).await
    }

    async fn connect_saved_machine(
        &self,
        app: &AppHandle,
        machine: PairedMachine,
    ) -> Result<ConnectionStateEvent> {
        // Close any previous connection first.
        if let Some(prev) = self.active.lock().await.take() {
            prev.shutdown();
        }

        let _ = app.emit(
            "bob:connection-state",
            ConnectionStateEvent {
                state: "connecting",
                machine: Some(machine.clone()),
                machine_info: None,
                error: None,
            },
        );

        let client = self.client().await?;
        let session =
            match tokio::time::timeout(CONNECT_TIMEOUT, client.connect_machine(&machine)).await {
                Ok(Ok(s)) => Arc::new(s),
                Ok(Err(err)) => {
                    let msg = format!("Could not connect to {}: {err}", machine.name);
                    let _ = app.emit(
                        "bob:connection-state",
                        ConnectionStateEvent {
                            state: "disconnected",
                            machine: Some(machine),
                            machine_info: None,
                            error: Some(msg.clone()),
                        },
                    );
                    bail!("{msg}");
                }
                Err(_) => {
                    let msg = format!(
                        "Timed out connecting to {}. Make sure `bob daemon` is running.",
                        machine.name
                    );
                    let _ = app.emit(
                        "bob:connection-state",
                        ConnectionStateEvent {
                            state: "disconnected",
                            machine: Some(machine),
                            machine_info: None,
                            error: Some(msg.clone()),
                        },
                    );
                    bail!("{msg}");
                }
            };

        // Fetch machine info to confirm the RPC channel is authenticated & alive.
        let machine_info: Option<MachineInfo> =
            match tokio::time::timeout(RPC_TIMEOUT, session.call(RpcRequest::GetMachineInfo)).await
            {
                Ok(Ok(val)) => serde_json::from_value(val).ok(),
                Ok(Err(err)) => {
                    session.close();
                    let msg = format!("Host rejected session ({err}). Try pairing again.");
                    let _ = app.emit(
                        "bob:connection-state",
                        ConnectionStateEvent {
                            state: "disconnected",
                            machine: Some(machine),
                            machine_info: None,
                            error: Some(msg.clone()),
                        },
                    );
                    bail!("{msg}");
                }
                Err(_) => {
                    session.close();
                    let msg = format!("Timed out handshaking with {}.", machine.name);
                    let _ = app.emit(
                        "bob:connection-state",
                        ConnectionStateEvent {
                            state: "disconnected",
                            machine: Some(machine),
                            machine_info: None,
                            error: Some(msg.clone()),
                        },
                    );
                    bail!("{msg}");
                }
            };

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
                .as_ref()
                .map(|c| Arc::ptr_eq(&c.session, &watched_session))
                .unwrap_or(false);
            if is_same {
                guard.take();
                drop(guard);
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

        *self.active.lock().await = Some(ActiveConn {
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
        if let Some(prev) = self.active.lock().await.take() {
            prev.shutdown();
        }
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
        let should_disconnect = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|c| c.machine.endpoint_id == endpoint_id)
            .unwrap_or(false);
        if should_disconnect {
            self.disconnect(app).await;
        }
        let client = self.client().await?;
        client.remove_machine(endpoint_id)
    }

    pub async fn rpc(&self, req: RpcRequest) -> Result<serde_json::Value> {
        let session = {
            let guard = self.active.lock().await;
            guard
                .as_ref()
                .filter(|c| !c.session.is_closed())
                .map(|c| Arc::clone(&c.session))
                .ok_or_else(|| anyhow!("Not connected to a bob host"))?
        };
        tokio::time::timeout(RPC_TIMEOUT, session.call(req))
            .await
            .map_err(|_| anyhow!("Request timed out waiting for bob host"))?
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
