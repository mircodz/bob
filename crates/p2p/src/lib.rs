//! Persistent peer-to-peer QUIC transport for bob remote control built on `iroh`.
//!
//! Each host machine holds a long-term Ed25519 identity (`~/.bob/remote/identity.key`)
//! and an explicit trust list of paired client endpoints (`~/.bob/remote/devices.json`).
//! Pairing happens once via a short-lived `bobpair://v2` ticket; afterwards, paired
//! phones dial the host's `EndpointId` directly over LAN, NAT hole-punching, or
//! automatic encrypted relay fallback without passwords or third-party accounts.

pub mod client;
pub mod identity;
pub mod pairing;
pub mod pool;
pub mod server;

pub use client::{P2pClient, P2pSession, RemotePtyHandle};
pub use identity::{DeviceBook, PairedMachine, PairedMachines, RemotePaths, TrustedDevice};
pub use iroh::endpoint::{RecvStream, SendStream};
pub use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey};
pub use pairing::{ActivePairing, PairingEvent, PairingTicket};
pub use pool::{MachinePool, MachineStatusDto, PoolEvent};
pub use server::{P2pServer, PeerContext, RpcHandler, ServerConfig};

/// ALPN for one-time device pairing (`PairRequest` -> `PairResponse`).
pub const PAIR_ALPN: &[u8] = b"bob/pair/v1";

/// ALPN for authenticated RPC + live event streams (`RpcRequest` / `RpcResponse` / `RpcEvent`).
pub const RPC_ALPN: &[u8] = b"bob/rpc/v1";

/// ALPN for authenticated raw binary streaming (remote PTY sessions).
pub const STREAM_ALPN: &[u8] = b"bob/stream/v1";
