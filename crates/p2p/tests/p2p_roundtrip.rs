use async_trait::async_trait;
use bob_p2p::{
    MachinePool, P2pClient, P2pServer, PairingTicket, PeerContext, RemotePaths, RpcHandler,
    ServerConfig,
};
use bob_rpc::{
    read_pty_client_frame, write_frame, write_pty_server_frame, MachineInfo, PtyClientFrame,
    PtyServerFrame, RpcEvent, RpcRequest, RpcResponse, StreamOpenRequest, StreamOpenResponse,
    PROTOCOL_VERSION,
};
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

    async fn handle_stream(
        &self,
        _peer: PeerContext,
        req: StreamOpenRequest,
        mut send: iroh::endpoint::SendStream,
        mut recv: iroh::endpoint::RecvStream,
    ) {
        let StreamOpenRequest::PtyAttach { id, .. } = req;
        let _ = write_frame(
            &mut send,
            &StreamOpenResponse::Ok {
                id,
                shell: "echo-sh".into(),
            },
        )
        .await;
        while let Ok(Some(frame)) = read_pty_client_frame(&mut recv).await {
            match frame {
                PtyClientFrame::Data(bytes) => {
                    let _ = write_pty_server_frame(&mut send, &PtyServerFrame::Data(bytes)).await;
                }
                PtyClientFrame::Resize { cols, rows } => {
                    let msg = format!("resized:{cols}x{rows}").into_bytes();
                    let _ = write_pty_server_frame(&mut send, &PtyServerFrame::Data(msg)).await;
                }
                PtyClientFrame::Kill => {
                    let _ = write_pty_server_frame(&mut send, &PtyServerFrame::Exit(Some(0))).await;
                    break;
                }
            }
        }
        let _ = send.finish();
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

    // 4b. Open a raw binary PTY stream over bob/stream/v1 and verify echo + resize + kill.
    let (pty, mut pty_rx) = session
        .open_pty("term-1".into(), "/tmp".into(), 80, 24)
        .await
        .unwrap();
    assert_eq!(pty.shell, "echo-sh");
    pty.write(b"hello-pty".to_vec()).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), pty_rx.recv())
            .await
            .unwrap(),
        Some(PtyServerFrame::Data(b"hello-pty".to_vec()))
    );
    pty.resize(120, 40).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), pty_rx.recv())
            .await
            .unwrap(),
        Some(PtyServerFrame::Data(b"resized:120x40".to_vec()))
    );
    pty.kill().await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), pty_rx.recv())
            .await
            .unwrap(),
        Some(PtyServerFrame::Exit(Some(0)))
    );
    drop(pty);

    // 5. Revoke device on host -> idle session is proactively closed immediately.
    server.revoke_device("Test iPhone").unwrap();
    tokio::time::timeout(Duration::from_secs(5), session.closed())
        .await
        .expect("revoked idle connection must close immediately");
    assert!(session.call(RpcRequest::Ping).await.is_err());
    session.close();

    // 6. MachinePool pairs, connects, calls RPC, and removes cleanly.
    let pool_paths = temp_paths("pool");
    let pool = MachinePool::new(pool_paths.clone(), false);
    let (ticket2, _rx2) = server.start_pairing(Duration::from_secs(30)).await;
    let status = pool
        .pair_machine(&ticket2.to_url(), Some("Desktop Client".into()))
        .await
        .unwrap();
    assert_eq!(status.state, "connected");
    let pong = pool.rpc(&status.id, RpcRequest::Ping).await.unwrap();
    assert_eq!(pong["pong"], true);
    assert_eq!(pong["device"], "Desktop Client");
    assert!(pool.remove_machine(&status.id).await.unwrap());
    pool.shutdown().await;

    client.close().await;
    server.shutdown().await;
    let _ = std::fs::remove_dir_all(&host_paths.dir);
    let _ = std::fs::remove_dir_all(&client_paths.dir);
    let _ = std::fs::remove_dir_all(&pool_paths.dir);
}
