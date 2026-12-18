use crate::identity::{PairedMachine, PairedMachines, RemotePaths};
use crate::pairing::PairingTicket;
use crate::{PAIR_ALPN, RPC_ALPN, STREAM_ALPN};
use anyhow::{anyhow, bail, Context, Result};
use bob_rpc::{
    read_frame, read_pty_server_frame, write_frame, write_pty_client_frame, PairRequest,
    PairResponse, PtyClientFrame, PtyServerFrame, RpcEvent, RpcRequest, RpcResponse,
    StreamOpenRequest, StreamOpenResponse,
};
use iroh::endpoint::{presets, Connection};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio::task::JoinHandle;

/// Client-side P2P endpoint held by a phone app (or CLI test client).
pub struct P2pClient {
    endpoint: Endpoint,
    paths: RemotePaths,
}

impl P2pClient {
    pub async fn bind(paths: RemotePaths, use_n0_network: bool) -> Result<Self> {
        let secret: SecretKey = paths.load_or_create_identity()?;
        let endpoint = if use_n0_network {
            Endpoint::builder(presets::N0)
                .secret_key(secret)
                .bind()
                .await
                .context("bind iroh client endpoint")?
        } else {
            Endpoint::builder(presets::Minimal)
                .secret_key(secret)
                .relay_mode(RelayMode::Disabled)
                .bind()
                .await
                .context("bind local-only iroh client endpoint")?
        };
        Ok(Self { endpoint, paths })
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn paths(&self) -> &RemotePaths {
        &self.paths
    }

    /// Pair once with a host using a `bobpair://v2` ticket, persisting the host in `machines.json`.
    pub async fn pair(
        &self,
        ticket: &PairingTicket,
        device_name: impl Into<String>,
    ) -> Result<PairedMachine> {
        let addr = ticket.to_endpoint_addr()?;
        let conn = self
            .endpoint
            .connect(addr, PAIR_ALPN)
            .await
            .context("connect to host for pairing")?;
        let (mut send, mut recv) = conn.open_bi().await.context("open pairing stream")?;
        let req = PairRequest {
            token: ticket.token.clone(),
            device_name: device_name.into(),
            protocol_version: bob_rpc::PROTOCOL_VERSION,
        };
        write_frame(&mut send, &req).await?;
        send.finish().context("finish pairing request stream")?;

        let resp: PairResponse = read_frame(&mut recv)
            .await?
            .context("host closed pairing stream without response")?;
        conn.close(0u32.into(), b"paired");

        if !resp.accepted {
            bail!(
                "{}",
                resp.reason
                    .unwrap_or_else(|| "host rejected pairing request".into())
            );
        }

        let mut store = PairedMachines::load(&self.paths)?;
        let direct_addrs = ticket
            .direct_addrs
            .iter()
            .map(ToString::to_string)
            .collect();
        let saved = store.upsert(
            resp.machine_id,
            resp.machine_name,
            resp.relay_url.or_else(|| ticket.relay_url.clone()),
            direct_addrs,
        );
        store.save(&self.paths)?;
        Ok(saved)
    }

    /// Connect to a previously paired machine by its persisted `PairedMachine` record.
    pub async fn connect_machine(&self, machine: &PairedMachine) -> Result<P2pSession> {
        let id =
            EndpointId::from_str(&machine.endpoint_id).context("invalid machine endpoint id")?;
        let mut addr = EndpointAddr::new(id);
        if let Some(relay) = &machine.relay_url {
            if let Ok(url) = RelayUrl::from_str(relay) {
                addr = addr.with_relay_url(url);
            }
        }
        for raw in &machine.direct_addrs {
            if let Ok(sock) = raw.parse::<std::net::SocketAddr>() {
                addr = addr.with_ip_addr(sock);
            }
        }
        self.connect_addr(addr).await
    }

    /// Connect directly to a known `EndpointAddr` (also used in tests & LAN fast-path).
    pub async fn connect_addr(&self, addr: EndpointAddr) -> Result<P2pSession> {
        let conn = self
            .endpoint
            .connect(addr.clone(), RPC_ALPN)
            .await
            .context("connect to bob host")?;
        Ok(P2pSession::new(self.endpoint.clone(), addr, conn))
    }

    pub fn list_machines(&self) -> Result<Vec<PairedMachine>> {
        Ok(PairedMachines::load(&self.paths)?.machines)
    }

    pub fn remove_machine(&self, endpoint_id: &str) -> Result<bool> {
        let mut store = PairedMachines::load(&self.paths)?;
        let removed = store.remove(endpoint_id);
        store.save(&self.paths)?;
        Ok(removed)
    }

    pub async fn close(self) {
        self.endpoint.close().await;
    }
}

/// Handle to an attached remote PTY stream over `bob/stream/v1`.
pub struct RemotePtyHandle {
    pub id: String,
    pub shell: String,
    tx_in: mpsc::Sender<PtyClientFrame>,
    writer_task: JoinHandle<()>,
    reader_task: JoinHandle<()>,
}

impl RemotePtyHandle {
    pub async fn write(&self, data: Vec<u8>) -> Result<()> {
        self.tx_in
            .send(PtyClientFrame::Data(data))
            .await
            .map_err(|_| anyhow!("remote terminal stream closed"))
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.tx_in
            .send(PtyClientFrame::Resize { cols, rows })
            .await
            .map_err(|_| anyhow!("remote terminal stream closed"))
    }

    pub async fn kill(&self) {
        let _ = self.tx_in.send(PtyClientFrame::Kill).await;
    }

    pub fn abort(&self) {
        self.writer_task.abort();
        self.reader_task.abort();
    }
}

impl Drop for RemotePtyHandle {
    fn drop(&mut self) {
        let _ = self.tx_in.try_send(PtyClientFrame::Kill);
        self.writer_task.abort();
        self.reader_task.abort();
    }
}

/// Active authenticated QUIC session to one paired host machine.
pub struct P2pSession {
    endpoint: Endpoint,
    peer_addr: EndpointAddr,
    conn: Connection,
    stream_conn: Arc<Mutex<Option<Connection>>>,
    events_tx: broadcast::Sender<RpcEvent>,
    event_reader: JoinHandle<()>,
}

impl P2pSession {
    fn new(endpoint: Endpoint, peer_addr: EndpointAddr, conn: Connection) -> Self {
        let (events_tx, _) = broadcast::channel(256);
        let reader_conn = conn.clone();
        let tx = events_tx.clone();
        let event_reader = tokio::spawn(async move {
            let Ok(mut recv) = reader_conn.accept_uni().await else {
                return;
            };
            while let Ok(Some(ev)) = read_frame::<_, RpcEvent>(&mut recv).await {
                let _ = tx.send(ev);
            }
        });
        Self {
            endpoint,
            peer_addr,
            conn,
            stream_conn: Arc::new(Mutex::new(None)),
            events_tx,
            event_reader,
        }
    }

    pub fn remote_id(&self) -> EndpointId {
        self.conn.remote_id()
    }

    pub fn is_closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<RpcEvent> {
        self.events_tx.subscribe()
    }

    pub async fn call(&self, req: RpcRequest) -> Result<serde_json::Value> {
        let (mut send, mut recv) = self.conn.open_bi().await.context("open rpc stream")?;
        write_frame(&mut send, &req).await?;
        send.finish().context("finish rpc request stream")?;
        let resp: RpcResponse = read_frame(&mut recv)
            .await?
            .context("host closed rpc stream without response")?;
        resp.into_result()
    }

    async fn stream_connection(&self) -> Result<Connection> {
        let mut guard = self.stream_conn.lock().await;
        if let Some(existing) = guard.as_ref() {
            if existing.close_reason().is_none() {
                return Ok(existing.clone());
            }
        }
        let conn = self
            .endpoint
            .connect(self.peer_addr.clone(), STREAM_ALPN)
            .await
            .context("connect to bob host stream channel")?;
        *guard = Some(conn.clone());
        Ok(conn)
    }

    /// Open a dedicated raw binary PTY stream on `bob/stream/v1`.
    pub async fn open_pty(
        &self,
        id: String,
        workspace: String,
        cols: u16,
        rows: u16,
    ) -> Result<(RemotePtyHandle, mpsc::Receiver<PtyServerFrame>)> {
        let conn = self.stream_connection().await?;
        let (mut send, mut recv) = conn.open_bi().await.context("open remote pty stream")?;
        let open_req = StreamOpenRequest::PtyAttach {
            id,
            workspace,
            cols,
            rows,
        };
        write_frame(&mut send, &open_req).await?;
        let open_resp: StreamOpenResponse = read_frame(&mut recv)
            .await?
            .context("host closed pty stream during handshake")?;
        let (pty_id, shell) = match open_resp {
            StreamOpenResponse::Ok { id, shell } => (id, shell),
            StreamOpenResponse::Err { message } => bail!("{message}"),
        };

        let (tx_in, mut rx_in) = mpsc::channel::<PtyClientFrame>(64);
        let (tx_out, rx_out) = mpsc::channel::<PtyServerFrame>(64);

        let writer_task = tokio::spawn(async move {
            while let Some(frame) = rx_in.recv().await {
                let is_kill = matches!(frame, PtyClientFrame::Kill);
                if write_pty_client_frame(&mut send, &frame).await.is_err() {
                    break;
                }
                if is_kill {
                    break;
                }
            }
            let _ = send.finish();
        });

        let reader_task = tokio::spawn(async move {
            loop {
                match read_pty_server_frame(&mut recv).await {
                    Ok(Some(frame)) => {
                        let is_exit = matches!(frame, PtyServerFrame::Exit(_));
                        if tx_out.send(frame).await.is_err() || is_exit {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        let _ = tx_out.send(PtyServerFrame::Exit(None)).await;
                        break;
                    }
                }
            }
        });

        Ok((
            RemotePtyHandle {
                id: pty_id,
                shell,
                tx_in,
                writer_task,
                reader_task,
            },
            rx_out,
        ))
    }

    pub async fn closed(&self) {
        let _ = self.conn.closed().await;
    }

    pub fn close(&self) {
        self.event_reader.abort();
        if let Ok(mut guard) = self.stream_conn.try_lock() {
            if let Some(sc) = guard.take() {
                sc.close(0u32.into(), b"client disconnect");
            }
        }
        self.conn.close(0u32.into(), b"client disconnect");
    }
}

impl Drop for P2pSession {
    fn drop(&mut self) {
        self.event_reader.abort();
    }
}
