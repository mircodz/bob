use crate::identity::{PairedMachine, PairedMachines, RemotePaths};
use crate::pairing::PairingTicket;
use crate::{PAIR_ALPN, RPC_ALPN};
use anyhow::{bail, Context, Result};
use bob_rpc::{
    read_frame, write_frame, PairRequest, PairResponse, RpcEvent, RpcRequest, RpcResponse,
};
use iroh::endpoint::{presets, Connection};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use std::str::FromStr;
use tokio::sync::broadcast;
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
            .connect(addr, RPC_ALPN)
            .await
            .context("connect to bob host")?;
        Ok(P2pSession::new(conn))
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

/// Active authenticated QUIC session to one paired host machine.
pub struct P2pSession {
    conn: Connection,
    events_tx: broadcast::Sender<RpcEvent>,
    event_reader: JoinHandle<()>,
}

impl P2pSession {
    fn new(conn: Connection) -> Self {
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
            conn,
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

    pub async fn closed(&self) {
        let _ = self.conn.closed().await;
    }

    pub fn close(&self) {
        self.event_reader.abort();
        self.conn.close(0u32.into(), b"client disconnect");
    }
}

impl Drop for P2pSession {
    fn drop(&mut self) {
        self.event_reader.abort();
    }
}
