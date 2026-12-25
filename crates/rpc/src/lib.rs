//! Transport-agnostic RPC protocol and framing shared by `bob daemon`, `bob-p2p`,
//! and thin clients (`apps/mobile`, future daemon-backed Desktop/TUI).
//!
//! Deliberately stays free of `bob::kernel` and `rusqlite` so mobile clients stay
//! small while speaking the exact JSON DTO shapes consumed by `packages/ui`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Protocol version advertised during pairing and machine handshake.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum serialized frame payload size (16 MiB, ample for image attachments).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum binary PTY stream frame payload size (1 MiB).
pub const MAX_PTY_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    pub machine_id: String,
    pub machine_name: String,
    pub os: String,
    pub version: String,
    pub protocol_version: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachmentInput {
    pub media_type: String,
    pub filename: Option<String>,
    pub data_base64: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRequest {
    pub token: String,
    pub device_name: String,
    #[serde(default = "default_protocol_version")]
    pub protocol_version: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairResponse {
    pub accepted: bool,
    pub machine_id: String,
    pub machine_name: String,
    #[serde(default)]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

fn default_protocol_version() -> u32 {
    PROTOCOL_VERSION
}

/// RPC requests matching `apps/desktop/src-tauri/src/bridge.rs`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum RpcRequest {
    Ping,
    GetMachineInfo,
    GetBootstrap,
    ListSessions {
        #[serde(default)]
        search: Option<String>,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        before: Option<i64>,
        #[serde(default)]
        limit: Option<usize>,
    },
    SearchContent {
        query: String,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        thread_id: Option<String>,
        #[serde(default)]
        before_sequence: Option<i64>,
        #[serde(default)]
        limit: Option<usize>,
    },
    PreviewSession {
        session_id: String,
    },
    OpenSession {
        session_id: String,
    },
    CloseSession {
        session_id: String,
    },
    ForkSession {
        session_id: String,
    },
    RenameSession {
        session_id: String,
        title: String,
    },
    DeleteSession {
        session_id: String,
    },
    CreateSession {
        workspace: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        reasoning: Option<String>,
    },
    GetView {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
        #[serde(default)]
        before: Option<i64>,
        #[serde(default)]
        after: Option<i64>,
        #[serde(default)]
        around: Option<i64>,
        #[serde(default)]
        limit: Option<usize>,
    },
    GetMetadata {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
        #[serde(default)]
        tracked: Option<Vec<String>>,
    },
    GetThreadTurns {
        thread_id: String,
    },
    GetEntryText {
        thread_id: String,
        sequence: i64,
    },
    GetToolInput {
        operation_id: String,
    },
    GetToolOutput {
        operation_id: String,
    },
    GetArtifact {
        artifact_id: String,
        #[serde(default)]
        offset: Option<usize>,
        #[serde(default)]
        limit: Option<usize>,
    },
    GetUsage {
        #[serde(default)]
        session_id: Option<String>,
    },
    ListModels {
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        refresh: bool,
    },
    GetAttachment {
        #[serde(default)]
        session_id: Option<String>,
        attachment_id: String,
    },
    GetApprovalOptions {
        #[serde(default)]
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
    },
    SubmitMessage {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
        text: String,
        #[serde(default)]
        steer: bool,
        #[serde(default)]
        attachments: Option<Vec<ImageAttachmentInput>>,
    },
    SteerSubmission {
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        thread_id: Option<String>,
        submission_id: String,
    },
    RecallSubmission {
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        thread_id: Option<String>,
        submission_id: String,
    },
    StopThread {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
    },
    ResumeThread {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
    },
    CompactThread {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
    },
    ClearThread {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
    },
    UnwindThread {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
    },
    GetJobOutput {
        #[serde(default)]
        session_id: Option<String>,
        job_id: String,
    },
    StopJob {
        #[serde(default)]
        session_id: Option<String>,
        job_id: String,
    },
    BackgroundThread {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
    },
    DecideApproval {
        #[serde(default)]
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        #[serde(default)]
        grant: Option<serde_json::Value>,
    },
    AnswerQuestion {
        #[serde(default)]
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        answer: String,
    },
    DecidePlan {
        #[serde(default)]
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        #[serde(default)]
        feedback: Option<String>,
    },
    SetPermissionMode {
        #[serde(default)]
        session_id: Option<String>,
        mode: String,
    },
    SetYolo {
        #[serde(default)]
        session_id: Option<String>,
        enabled: bool,
    },
    SetModel {
        #[serde(default)]
        session_id: Option<String>,
        thread_id: String,
        model: String,
        #[serde(default)]
        reasoning: Option<String>,
    },
    GetStorageStats,
    GetStats {
        #[serde(default)]
        days: Option<u32>,
    },
    GetDiagnose {
        #[serde(default)]
        session_id: Option<String>,
    },
    GetSessionTrace {
        session_id: String,
        #[serde(default)]
        thread_id: Option<String>,
    },
    GetTraceManifest {
        artifact_id: String,
    },
    GetGitStatus {
        workspace: String,
    },
    GetGitDiff {
        workspace: String,
        #[serde(default)]
        path: Option<String>,
    },
    ListWorkspaceFiles {
        workspace: String,
        query: String,
    },
    ListWorkspaceDir {
        workspace: String,
        #[serde(default)]
        rel_path: Option<String>,
    },
    ReadWorkspaceFile {
        workspace: String,
        rel_path: String,
    },
    ListHostDirectories {
        #[serde(default)]
        path: Option<String>,
    },
    ListMemories {
        #[serde(default)]
        workspace: Option<String>,
    },
    CreateMemory {
        scope: String,
        #[serde(default)]
        directory: Option<String>,
        content: String,
        #[serde(default)]
        pinned: Option<bool>,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        active_workspace: Option<String>,
    },
    UpdateMemory {
        id: i64,
        content: String,
        #[serde(default)]
        active_workspace: Option<String>,
    },
    SetMemoryPinned {
        id: i64,
        pinned: bool,
        #[serde(default)]
        active_workspace: Option<String>,
    },
    SetMemoryEnabled {
        id: i64,
        enabled: bool,
        #[serde(default)]
        active_workspace: Option<String>,
    },
    MoveMemoryScope {
        id: i64,
        scope: String,
        #[serde(default)]
        directory: Option<String>,
        #[serde(default)]
        active_workspace: Option<String>,
    },
    DeleteMemory {
        id: i64,
        #[serde(default)]
        active_workspace: Option<String>,
    },
    ListMcpServers {
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    SaveMcpServer {
        input: serde_json::Value,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    RemoveMcpServer {
        name: String,
        scope: String,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    ReloadMcpServers {
        #[serde(default)]
        server_name: Option<String>,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    ListLspServers {
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    SaveLspServer {
        input: serde_json::Value,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    RemoveLspServer {
        name: String,
        scope: String,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    ReloadLspServers {
        #[serde(default)]
        server_name: Option<String>,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    ReadConfigFile {
        path: String,
        #[serde(default)]
        workspace: Option<String>,
    },
    WriteConfigFile {
        path: String,
        content: String,
        #[serde(default)]
        workspace: Option<String>,
        #[serde(default)]
        reload_server: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    ProviderAuthStatus,
    ProviderStartLogin {
        provider: String,
    },
    ProviderCancelLogin,
    ProviderSetApiKey {
        provider: String,
        api_key: String,
        #[serde(default)]
        base_url: Option<String>,
    },
    ProviderLogout {
        provider: String,
    },
    ProviderSetDefault {
        provider: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RpcResponse {
    Ok { data: serde_json::Value },
    Err { message: String },
}

impl RpcResponse {
    pub fn ok<T: Serialize>(value: &T) -> Self {
        match serde_json::to_value(value) {
            Ok(data) => Self::Ok { data },
            Err(err) => Self::Err {
                message: format!("serialize response: {err}"),
            },
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self::Err {
            message: message.into(),
        }
    }

    pub fn into_result(self) -> Result<serde_json::Value> {
        match self {
            Self::Ok { data } => Ok(data),
            Self::Err { message } => bail!("{message}"),
        }
    }
}

/// Server-pushed events emitted over the dedicated push stream.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum RpcEvent {
    Live(serde_json::Value),
    SessionStatus(serde_json::Value),
    ReadonlyTick(serde_json::Value),
    LspStatus(serde_json::Value),
    ProviderAuth(serde_json::Value),
    MachineInfo(MachineInfo),
}

/// Handshake header sent on a dedicated `bob/stream/v1` bidirectional QUIC stream.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamOpenRequest {
    PtyAttach {
        id: String,
        workspace: String,
        cols: u16,
        rows: u16,
    },
}

/// Handshake reply for `StreamOpenRequest`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StreamOpenResponse {
    Ok { id: String, shell: String },
    Err { message: String },
}

const PTY_TAG_DATA: u8 = 0x01;
const PTY_TAG_RESIZE: u8 = 0x02;
const PTY_TAG_KILL: u8 = 0x03;
const PTY_TAG_EXIT: u8 = 0x04;

/// Binary client -> server frame on an attached PTY stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyClientFrame {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Kill,
}

/// Binary server -> client frame on an attached PTY stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyServerFrame {
    Data(Vec<u8>),
    Exit(Option<u32>),
}

async fn write_tagged_binary<W: AsyncWrite + Unpin>(
    writer: &mut W,
    tag: u8,
    payload: &[u8],
) -> Result<()> {
    if payload.len() > MAX_PTY_CHUNK_BYTES {
        bail!(
            "pty stream frame exceeds limit ({} > {MAX_PTY_CHUNK_BYTES} bytes)",
            payload.len()
        );
    }
    let len = u32::try_from(payload.len()).context("pty frame length overflow")?;
    let mut header = [0u8; 5];
    header[0] = tag;
    header[1..5].copy_from_slice(&len.to_be_bytes());
    writer
        .write_all(&header)
        .await
        .context("write pty frame header")?;
    if !payload.is_empty() {
        writer
            .write_all(payload)
            .await
            .context("write pty frame payload")?;
    }
    writer.flush().await.context("flush pty frame")?;
    Ok(())
}

async fn read_tagged_binary<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 5];
    let mut read = 0;
    while read < 5 {
        let n = reader
            .read(&mut header[read..])
            .await
            .context("read pty frame header")?;
        if n == 0 {
            if read == 0 {
                return Ok(None);
            }
            bail!("unexpected eof mid-pty frame header");
        }
        read += n;
    }
    let tag = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_PTY_CHUNK_BYTES {
        bail!("pty stream frame too large ({len} > {MAX_PTY_CHUNK_BYTES} bytes)");
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader
            .read_exact(&mut payload)
            .await
            .context("read pty frame payload")?;
    }
    Ok(Some((tag, payload)))
}

pub async fn write_pty_client_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &PtyClientFrame,
) -> Result<()> {
    match frame {
        PtyClientFrame::Data(bytes) => write_tagged_binary(writer, PTY_TAG_DATA, bytes).await,
        PtyClientFrame::Resize { cols, rows } => {
            let mut payload = [0u8; 4];
            payload[0..2].copy_from_slice(&cols.to_be_bytes());
            payload[2..4].copy_from_slice(&rows.to_be_bytes());
            write_tagged_binary(writer, PTY_TAG_RESIZE, &payload).await
        }
        PtyClientFrame::Kill => write_tagged_binary(writer, PTY_TAG_KILL, &[]).await,
    }
}

pub async fn read_pty_client_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<PtyClientFrame>> {
    let Some((tag, payload)) = read_tagged_binary(reader).await? else {
        return Ok(None);
    };
    match tag {
        PTY_TAG_DATA => Ok(Some(PtyClientFrame::Data(payload))),
        PTY_TAG_RESIZE => {
            if payload.len() != 4 {
                bail!("invalid pty resize payload length: {}", payload.len());
            }
            let cols = u16::from_be_bytes([payload[0], payload[1]]);
            let rows = u16::from_be_bytes([payload[2], payload[3]]);
            Ok(Some(PtyClientFrame::Resize { cols, rows }))
        }
        PTY_TAG_KILL => Ok(Some(PtyClientFrame::Kill)),
        other => bail!("unknown pty client frame tag: 0x{other:02x}"),
    }
}

pub async fn write_pty_server_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &PtyServerFrame,
) -> Result<()> {
    match frame {
        PtyServerFrame::Data(bytes) => write_tagged_binary(writer, PTY_TAG_DATA, bytes).await,
        PtyServerFrame::Exit(None) => write_tagged_binary(writer, PTY_TAG_EXIT, &[]).await,
        PtyServerFrame::Exit(Some(code)) => {
            write_tagged_binary(writer, PTY_TAG_EXIT, &code.to_be_bytes()).await
        }
    }
}

pub async fn read_pty_server_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<PtyServerFrame>> {
    let Some((tag, payload)) = read_tagged_binary(reader).await? else {
        return Ok(None);
    };
    match tag {
        PTY_TAG_DATA => Ok(Some(PtyServerFrame::Data(payload))),
        PTY_TAG_EXIT => match payload.len() {
            0 => Ok(Some(PtyServerFrame::Exit(None))),
            4 => Ok(Some(PtyServerFrame::Exit(Some(u32::from_be_bytes([
                payload[0], payload[1], payload[2], payload[3],
            ]))))),
            n => bail!("invalid pty exit payload length: {n}"),
        },
        other => bail!("unknown pty server frame tag: 0x{other:02x}"),
    }
}

/// Write a 4-byte big-endian length-prefixed JSON frame.
pub async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(value).context("encode rpc frame")?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!(
            "rpc frame exceeds limit ({} > {MAX_FRAME_BYTES} bytes)",
            payload.len()
        );
    }
    let len = u32::try_from(payload.len()).context("frame length overflow")?;
    writer
        .write_all(&len.to_be_bytes())
        .await
        .context("write frame length")?;
    writer
        .write_all(&payload)
        .await
        .context("write frame payload")?;
    writer.flush().await.context("flush frame")?;
    Ok(())
}

/// Read a 4-byte big-endian length-prefixed JSON frame.
/// Returns `Ok(None)` on a clean EOF before any header byte is read.
pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: for<'de> Deserialize<'de>,
{
    let mut header = [0u8; 4];
    let mut read = 0;
    while read < 4 {
        let n = reader
            .read(&mut header[read..])
            .await
            .context("read frame length")?;
        if n == 0 {
            if read == 0 {
                return Ok(None);
            }
            bail!("unexpected eof mid-frame header");
        }
        read += n;
    }
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        bail!("empty rpc frame");
    }
    if len > MAX_FRAME_BYTES {
        bail!("rpc frame too large ({len} > {MAX_FRAME_BYTES} bytes)");
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .await
        .context("read frame payload")?;
    let value = serde_json::from_slice(&payload).context("decode rpc frame")?;
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_roundtrip_and_eof() {
        let (mut tx, mut rx) = tokio::io::duplex(4096);
        let req = RpcRequest::SubmitMessage {
            session_id: Some("sess-1".into()),
            thread_id: "thr-1".into(),
            text: "hello from phone".into(),
            steer: false,
            attachments: None,
        };
        write_frame(&mut tx, &req).await.unwrap();
        drop(tx);

        let decoded: Option<RpcRequest> = read_frame(&mut rx).await.unwrap();
        match decoded {
            Some(RpcRequest::SubmitMessage {
                session_id,
                thread_id,
                text,
                steer,
                attachments,
            }) => {
                assert_eq!(session_id.as_deref(), Some("sess-1"));
                assert_eq!(thread_id, "thr-1");
                assert_eq!(text, "hello from phone");
                assert!(!steer);
                assert!(attachments.is_none());
            }
            other => panic!("unexpected frame: {other:?}"),
        }
        let eof: Option<RpcRequest> = read_frame(&mut rx).await.unwrap();
        assert!(eof.is_none());
    }

    #[tokio::test]
    async fn rejects_oversized_frame_header() {
        let (mut tx, mut rx) = tokio::io::duplex(64);
        let bogus_len = (MAX_FRAME_BYTES as u32) + 1;
        tx.write_all(&bogus_len.to_be_bytes()).await.unwrap();
        drop(tx);

        let err = read_frame::<_, RpcRequest>(&mut rx).await.unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
    }

    #[tokio::test]
    async fn rejects_truncated_header() {
        let (mut tx, mut rx) = tokio::io::duplex(64);
        tx.write_all(&[0, 1]).await.unwrap();
        drop(tx);

        let err = read_frame::<_, RpcRequest>(&mut rx).await.unwrap_err();
        assert!(err.to_string().contains("mid-frame header"), "{err}");
    }

    #[tokio::test]
    async fn pty_binary_frames_roundtrip() {
        let (mut tx, mut rx) = tokio::io::duplex(4096);
        write_pty_client_frame(&mut tx, &PtyClientFrame::Data(b"ls -la\n".to_vec()))
            .await
            .unwrap();
        write_pty_client_frame(
            &mut tx,
            &PtyClientFrame::Resize {
                cols: 120,
                rows: 40,
            },
        )
        .await
        .unwrap();
        write_pty_client_frame(&mut tx, &PtyClientFrame::Kill)
            .await
            .unwrap();
        drop(tx);

        assert_eq!(
            read_pty_client_frame(&mut rx).await.unwrap(),
            Some(PtyClientFrame::Data(b"ls -la\n".to_vec()))
        );
        assert_eq!(
            read_pty_client_frame(&mut rx).await.unwrap(),
            Some(PtyClientFrame::Resize {
                cols: 120,
                rows: 40,
            })
        );
        assert_eq!(
            read_pty_client_frame(&mut rx).await.unwrap(),
            Some(PtyClientFrame::Kill)
        );
        assert_eq!(read_pty_client_frame(&mut rx).await.unwrap(), None);

        let (mut stx, mut srx) = tokio::io::duplex(4096);
        write_pty_server_frame(
            &mut stx,
            &PtyServerFrame::Data(b"\x1b[32mok\x1b[0m".to_vec()),
        )
        .await
        .unwrap();
        write_pty_server_frame(&mut stx, &PtyServerFrame::Exit(Some(0)))
            .await
            .unwrap();
        write_pty_server_frame(&mut stx, &PtyServerFrame::Exit(None))
            .await
            .unwrap();
        drop(stx);

        assert_eq!(
            read_pty_server_frame(&mut srx).await.unwrap(),
            Some(PtyServerFrame::Data(b"\x1b[32mok\x1b[0m".to_vec()))
        );
        assert_eq!(
            read_pty_server_frame(&mut srx).await.unwrap(),
            Some(PtyServerFrame::Exit(Some(0)))
        );
        assert_eq!(
            read_pty_server_frame(&mut srx).await.unwrap(),
            Some(PtyServerFrame::Exit(None))
        );
        assert_eq!(read_pty_server_frame(&mut srx).await.unwrap(), None);
    }
}
