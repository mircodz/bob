use async_trait::async_trait;
use bob_p2p::{
    P2pClient, P2pServer, PairingTicket, PeerContext, RemotePaths, RpcHandler, ServerConfig,
};
use bob_rpc::{MachineInfo, RpcEvent, RpcRequest, RpcResponse, PROTOCOL_VERSION};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

struct EchoHandler {
    events: broadcast::Sender<RpcEvent>,
}

#[async_trait]
impl RpcHandler for EchoHandler {
    async fn handle(&self, peer: PeerContext, req: RpcRequest) -> RpcResponse {
        match req {
            RpcRequest::Ping => RpcResponse::ok(&serde_json::json!({
                "pong": true,
                "device": peer.device.name,
            })),
            RpcRequest::GetMachineInfo => {
                let info = MachineInfo {
                    machine_id: "host-test".into(),
                    machine_name: "Test MacBook".into(),
                    os: std::env::consts::OS.into(),
                    version: "0.1.0-test".into(),
                    protocol_version: PROTOCOL_VERSION,
                };
                let _ = self.events.send(RpcEvent::MachineInfo(info.clone()));
                RpcResponse::ok(&info)
            }
            other => RpcResponse::err(format!("unhandled test request: {other:?}")),
        }
    }

    fn subscribe_events(&self) -> broadcast::Receiver<RpcEvent> {
        self.events.subscribe()
    }
}

fn temp_paths(tag: &str) -> RemotePaths {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    RemotePaths::in_dir(
        std::env::temp_dir().join(format!("bob-p2p-{tag}-{}-{stamp}", std::process::id())),
    )
}

#[tokio::test]
async fn pair_once_persist_reconnect_rpc_push_and_revoke() {
    let host_paths = temp_paths("host");
    let client_paths = temp_paths("client");

    let (events_tx, _) = broadcast::channel(32);
    let handler = Arc::new(EchoHandler { events: events_tx });
    let server = P2pServer::bind(
        ServerConfig {
            paths: host_paths.clone(),
            machine_name: "Test MacBook".into(),
            use_n0_network: false,
        },
        handler,
    )
    .await
    .unwrap();

    let client = P2pClient::bind(client_paths.clone(), false).await.unwrap();

    // 1. Before pairing, RPC connection must be rejected.
    let untrusted = client.connect_addr(server.addr()).await;
    if let Ok(sess) = untrusted {
        assert!(sess.call(RpcRequest::Ping).await.is_err());
    }

    // 2. Host mints a one-time pairing ticket; client parses bobpair://v2 URL and pairs.
    let (ticket, paired_rx) = server.start_pairing(Duration::from_secs(30)).await;
    let parsed = PairingTicket::from_url(&ticket.to_url()).unwrap();
    let machine = client.pair(&parsed, "Test iPhone").await.unwrap();
    assert_eq!(machine.endpoint_id, server.endpoint_id().to_string());
    assert_eq!(machine.name, "Test MacBook");

    let event = tokio::time::timeout(Duration::from_secs(5), paired_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.device.name, "Test iPhone");

    // 3. Token is single-use: attempting to reuse it must fail.
    assert!(client.pair(&parsed, "Replay Phone").await.is_err());

    // 4. Reconnect without any token using persisted trust, call RPC, receive push event.
    let session = client.connect_addr(server.addr()).await.unwrap();
    let mut sub = session.subscribe_events();
    let pong = session.call(RpcRequest::Ping).await.unwrap();
    assert_eq!(pong["pong"], true);
    assert_eq!(pong["device"], "Test iPhone");

    let info = session.call(RpcRequest::GetMachineInfo).await.unwrap();
    assert_eq!(info["machine_name"], "Test MacBook");
    let pushed = tokio::time::timeout(Duration::from_secs(5), sub.recv())
        .await
        .unwrap()
        .unwrap();
    match pushed {
        RpcEvent::MachineInfo(mi) => assert_eq!(mi.machine_name, "Test MacBook"),
        other => panic!("expected MachineInfo push event, got {other:?}"),
    }

    // 5. Revoke device on host -> subsequent RPCs and new connections are rejected.
    server.revoke_device("Test iPhone").unwrap();
    assert!(session.call(RpcRequest::Ping).await.is_err());
    session.close();

    client.close().await;
    server.shutdown().await;
    let _ = std::fs::remove_dir_all(&host_paths.dir);
    let _ = std::fs::remove_dir_all(&client_paths.dir);
}
