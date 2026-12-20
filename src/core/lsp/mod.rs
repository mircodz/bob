//! LSP over stdio uses Content-Length framing, unlike MCP's newline-delimited stdio.

mod command;
mod positions;
pub(crate) mod transport;
pub mod workspace_edit;
pub use command::is_command_available;
pub use positions::PositionEncoding;

use crate::core::config::LspServerConfig;
use crate::core::process::ManagedProcess;
use command::resolve_command;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use transport::RpcConnection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    /// Process spawned, initialize handshake in flight.
    Starting,
    /// Initialized; indexing progress from `$/progress`.
    Indexing(Option<u8>),
    Ready,
    Failed(String),
}

impl Health {
    pub fn label(&self) -> String {
        match self {
            Health::Starting => "starting".to_string(),
            Health::Indexing(Some(pct)) => format!("indexing {pct}%"),
            Health::Indexing(None) => "indexing".to_string(),
            Health::Ready => "ready".to_string(),
            Health::Failed(reason) => format!("failed: {reason}"),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LspPreset {
    pub name: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub extensions: Vec<String>,
    pub root: String,
    pub installed: bool,
    pub detected_in_workspace: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn workspace_root_entries(workspace: &Path) -> Vec<String> {
    let Ok(read_dir) = std::fs::read_dir(workspace) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read_dir
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names
}

fn marker_matches(workspace: &Path, root_entries: &[String], marker: &str) -> bool {
    if let Some(suffix) = marker.strip_prefix('*') {
        let suffix_lower = suffix.to_ascii_lowercase();
        root_entries
            .iter()
            .any(|name| name.to_ascii_lowercase().ends_with(&suffix_lower))
    } else {
        workspace.join(marker).exists()
    }
}

pub fn detect_presets(workspace: &Path) -> Vec<LspPreset> {
    struct Spec {
        name: &'static str,
        label: &'static str,
        command: &'static str,
        args: &'static [&'static str],
        extensions: &'static [&'static str],
        markers: &'static [&'static str],
        csharp_solution_flag: bool,
    }
    const SPECS: &[Spec] = &[
        Spec {
            name: "rust",
            label: "Rust (rust-analyzer)",
            command: "rust-analyzer",
            args: &[],
            extensions: &["rs"],
            markers: &["Cargo.toml"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "ts",
            label: "TypeScript / JavaScript",
            command: "typescript-language-server",
            args: &["--stdio"],
            extensions: &["ts", "tsx", "js", "jsx", "mjs", "cjs"],
            markers: &["tsconfig.json", "package.json", "jsconfig.json"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "vtsls",
            label: "TypeScript (vtsls)",
            command: "vtsls",
            args: &["--stdio"],
            extensions: &["ts", "tsx", "js", "jsx", "mjs", "cjs"],
            markers: &["tsconfig.json", "package.json", "jsconfig.json"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "python",
            label: "Python (pyright)",
            command: "pyright-langserver",
            args: &["--stdio"],
            extensions: &["py", "pyi"],
            markers: &[
                "pyproject.toml",
                "requirements.txt",
                "setup.py",
                "pyrightconfig.json",
            ],
            csharp_solution_flag: false,
        },
        Spec {
            name: "basedpyright",
            label: "Python (basedpyright)",
            command: "basedpyright-langserver",
            args: &["--stdio"],
            extensions: &["py", "pyi"],
            markers: &[
                "pyproject.toml",
                "requirements.txt",
                "setup.py",
                "pyrightconfig.json",
            ],
            csharp_solution_flag: false,
        },
        Spec {
            name: "csharp",
            label: "C# (csharp-ls)",
            command: "csharp-ls",
            args: &[],
            extensions: &["cs", "csx"],
            markers: &["*.sln", "*.slnx", "*.csproj"],
            csharp_solution_flag: true,
        },
        Spec {
            name: "omnisharp",
            label: "C# (OmniSharp)",
            command: "OmniSharp",
            args: &["--languageserver"],
            extensions: &["cs", "csx"],
            markers: &["*.sln", "*.slnx", "*.csproj"],
            csharp_solution_flag: true,
        },
        Spec {
            name: "go",
            label: "Go (gopls)",
            command: "gopls",
            args: &[],
            extensions: &["go"],
            markers: &["go.mod"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "cpp",
            label: "C / C++ (clangd)",
            command: "clangd",
            args: &[],
            extensions: &["c", "cc", "cpp", "cxx", "h", "hpp"],
            markers: &["compile_commands.json", "CMakeLists.txt", ".clangd"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "swift",
            label: "Swift (sourcekit-lsp)",
            command: "sourcekit-lsp",
            args: &[],
            extensions: &["swift"],
            markers: &["Package.swift", "*.xcodeproj", "*.xcworkspace"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "java",
            label: "Java (jdtls)",
            command: "jdtls",
            args: &[],
            extensions: &["java"],
            markers: &["pom.xml", "build.gradle", "build.gradle.kts"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "ruby",
            label: "Ruby (ruby-lsp)",
            command: "ruby-lsp",
            args: &[],
            extensions: &["rb"],
            markers: &["Gemfile", "*.gemspec"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "zig",
            label: "Zig (zls)",
            command: "zls",
            args: &[],
            extensions: &["zig"],
            markers: &["build.zig"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "lua",
            label: "Lua (lua-language-server)",
            command: "lua-language-server",
            args: &[],
            extensions: &["lua"],
            markers: &[".luarc.json", ".luarc.jsonc"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "bash",
            label: "Shell (bash-language-server)",
            command: "bash-language-server",
            args: &["start"],
            extensions: &["sh", "bash", "zsh"],
            markers: &["*.sh"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "toml",
            label: "TOML (taplo)",
            command: "taplo",
            args: &["lsp", "stdio"],
            extensions: &["toml"],
            markers: &["Cargo.toml", "pyproject.toml", "taplo.toml"],
            csharp_solution_flag: false,
        },
        Spec {
            name: "terraform",
            label: "Terraform (terraform-ls)",
            command: "terraform-ls",
            args: &["serve"],
            extensions: &["tf", "tfvars"],
            markers: &["*.tf"],
            csharp_solution_flag: false,
        },
    ];

    let root_entries = workspace_root_entries(workspace);
    let solutions: Vec<&String> = root_entries
        .iter()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".sln") || lower.ends_with(".slnx")
        })
        .collect();

    SPECS
        .iter()
        .map(|spec| {
            let mut args: Vec<String> = spec.args.iter().map(|s| (*s).to_string()).collect();
            let mut note = None;
            if spec.csharp_solution_flag {
                if solutions.len() == 1 {
                    args.push("-s".to_string());
                    args.push(solutions[0].clone());
                } else if solutions.len() > 1 {
                    note = Some(format!(
                        "{} solutions found — pass -s <Solution.sln> in Arguments",
                        solutions.len()
                    ));
                }
            }
            LspPreset {
                name: spec.name.to_string(),
                label: spec.label.to_string(),
                command: spec.command.to_string(),
                args,
                extensions: spec.extensions.iter().map(|s| (*s).to_string()).collect(),
                root: ".".to_string(),
                installed: command::is_command_available(spec.command),
                detected_in_workspace: spec
                    .markers
                    .iter()
                    .any(|m| marker_matches(workspace, &root_entries, m)),
                note,
            }
        })
        .collect()
}

#[derive(Clone, Default)]
struct FileDiagnostics {
    diagnostics: Vec<Value>,
    generation: u64,
    version: Option<i64>,
}

#[derive(Clone)]
pub struct DocumentSnapshot {
    pub version: i64,
    pub text: String,
}

#[derive(Debug)]
pub struct DiagnosticPublication {
    pub diagnostics: Vec<Value>,
    pub version_confirmed: bool,
}

#[derive(Clone, Copy)]
pub struct SyncStamp {
    pub version: i64,
    pub generation: u64,
}

#[derive(Clone)]
pub struct LspClient {
    inner: Arc<LspInner>,
}

struct LspInner {
    connection: Arc<RpcConnection>,
    diagnostics: Mutex<HashMap<String, FileDiagnostics>>,
    generation: AtomicU64,
    documents: Mutex<HashMap<String, DocumentSnapshot>>,
    sync_lock: tokio::sync::Mutex<()>,
    pending_sync: Mutex<PendingSync>,
    encoding: Mutex<PositionEncoding>,
    health: Mutex<Health>,
    stderr: Mutex<String>,
    code_action_kinds: Mutex<Vec<String>>,
}

#[derive(Default)]
struct PendingSync {
    queue: VecDeque<SyncWork>,
    running: bool,
}

enum SyncWork {
    Deferred(PathBuf),
    Explicit {
        path: PathBuf,
        text: String,
        completion: tokio::sync::oneshot::Sender<anyhow::Result<SyncStamp>>,
    },
    Barrier(tokio::sync::oneshot::Sender<()>),
}

impl LspClient {
    pub fn is_closed(&self) -> bool {
        self.inner.connection.is_closed()
    }

    pub fn health(&self) -> Health {
        let health = self.inner.health.lock().unwrap().clone();
        if self.inner.connection.is_closed() {
            return match health {
                Health::Failed(_) => health,
                _ => Health::Failed("connection closed".into()),
            };
        }
        health
    }

    /// Returns after initialization; indexing continues in the background.
    pub async fn start(cfg: &LspServerConfig, repo_root: &Path) -> anyhow::Result<LspClient> {
        let server_root = repo_root.join(&cfg.root);
        let root_uri = path_to_uri(&server_root);

        let mut command = tokio::process::Command::new(resolve_command(&cfg.command));
        command
            .args(&cfg.args)
            .current_dir(&server_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = ManagedProcess::spawn(&mut command).map_err(|e| {
            anyhow::anyhow!(
                "failed to start LSP '{}' (command '{}'): {}. \
                 Ensure it's installed and its executable directory is on PATH.",
                cfg.name,
                cfg.command,
                e
            )
        })?;
        let stdin = child
            .take_stdin()
            .ok_or_else(|| anyhow::anyhow!("no stdin"))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
        let stderr = child.take_stderr();

        let inner = Arc::new(LspInner {
            connection: RpcConnection::new(
                stdin,
                Some(child),
                true,
                std::time::Duration::from_secs(15),
            ),
            diagnostics: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            documents: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            pending_sync: Mutex::new(PendingSync::default()),
            encoding: Mutex::new(PositionEncoding::Utf16),
            health: Mutex::new(Health::Starting),
            stderr: Mutex::new(String::new()),
            code_action_kinds: Mutex::new(Vec::new()),
        });

        if let Some(stderr) = stderr {
            spawn_stderr(&inner, stderr);
        }
        spawn_reader(&inner, stdout);

        let client = LspClient { inner };

        let folder_name = server_root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("workspace");
        #[allow(clippy::disallowed_names)]
        let init = json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": folder_name }],
            "capabilities": {
                "general": { "positionEncodings": ["utf-8", "utf-16", "utf-32"] },
                "textDocument": {
                    "publishDiagnostics": { "relatedInformation": true, "versionSupport": true },
                    "hover": { "contentFormat": ["plaintext", "markdown"] },
                    "definition": {},
                    "references": {},
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": { "valueSet": [
                                "quickfix", "refactor", "refactor.extract",
                                "refactor.inline", "refactor.rewrite", "source",
                                "source.organizeImports", "source.fixAll"
                            ]}
                        }
                    },
                    "rename": { "prepareSupport": true }
                },
                "window": { "workDoneProgress": true }
            }
        });
        let init_result = client.request("initialize", init).await.map_err(|error| {
            let detail = client.inner.stderr.lock().unwrap().trim().to_owned();
            if detail.is_empty() {
                error
            } else {
                anyhow::anyhow!("{error}: {detail}")
            }
        })?;
        if let Some(kinds) =
            init_result["capabilities"]["codeActionProvider"]["codeActionKinds"].as_array()
        {
            let kinds: Vec<String> = kinds
                .iter()
                .filter_map(|k| k.as_str().map(|s| s.to_string()))
                .collect();
            *client.inner.code_action_kinds.lock().unwrap() = kinds;
        }
        *client.inner.encoding.lock().unwrap() =
            PositionEncoding::negotiate(init_result["capabilities"]["positionEncoding"].as_str())?;
        client
            .inner
            .connection
            .notify("initialized", json!({}))
            .await?;
        *client.inner.health.lock().unwrap() = Health::Indexing(None);
        Ok(client)
    }

    /// Advertised kinds; an empty list does not rule out dynamic actions.
    pub fn code_action_kinds(&self) -> Vec<String> {
        self.inner.code_action_kinds.lock().unwrap().clone()
    }

    /// Call before document requests so the server sees the latest text and version.
    pub async fn sync_file(&self, path: &Path, text: &str) -> anyhow::Result<SyncStamp> {
        let (completion, result) = tokio::sync::oneshot::channel();
        self.enqueue_sync(SyncWork::Explicit {
            path: path.to_path_buf(),
            text: text.to_string(),
            completion,
        });
        tokio::time::timeout(std::time::Duration::from_secs(15), result)
            .await
            .map_err(|_| anyhow::anyhow!("document synchronization timed out"))?
            .map_err(|_| anyhow::anyhow!("document synchronization stopped"))?
    }

    pub fn defer_sync_file(&self, path: &Path) {
        self.enqueue_sync(SyncWork::Deferred(path.to_path_buf()));
    }

    async fn sync_barrier(&self) -> anyhow::Result<()> {
        let (completion, result) = tokio::sync::oneshot::channel();
        self.enqueue_sync(SyncWork::Barrier(completion));
        tokio::time::timeout(std::time::Duration::from_secs(15), result)
            .await
            .map_err(|_| anyhow::anyhow!("document synchronization timed out"))?
            .map_err(|_| anyhow::anyhow!("document synchronization stopped"))
    }

    fn enqueue_sync(&self, sync: SyncWork) {
        let mut pending = self.inner.pending_sync.lock().unwrap();
        if let SyncWork::Deferred(path) | SyncWork::Explicit { path, .. } = &sync {
            let start = pending
                .queue
                .iter()
                .rposition(|queued| !matches!(queued, SyncWork::Deferred(_)))
                .map_or(0, |index| index + 1);
            let mut index = 0;
            pending.queue.retain(|queued| {
                let keep = index < start
                    || !matches!(queued, SyncWork::Deferred(queued_path) if queued_path == path);
                index += 1;
                keep
            });
        }
        pending.queue.push_back(sync);
        if pending.running {
            return;
        }
        pending.running = true;
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            while let Some(inner) = weak.upgrade() {
                let client = LspClient { inner };
                let sync = {
                    let mut pending = client.inner.pending_sync.lock().unwrap();
                    let Some(sync) = pending.queue.pop_front() else {
                        pending.running = false;
                        return;
                    };
                    sync
                };
                match sync {
                    SyncWork::Deferred(path) => {
                        let _ = client.send_document_sync(&path, None).await;
                    }
                    SyncWork::Explicit {
                        path,
                        text,
                        completion,
                    } => {
                        let result = client.send_document_sync(&path, Some(&text)).await;
                        let _ = completion.send(result);
                    }
                    SyncWork::Barrier(completion) => {
                        let _ = completion.send(());
                    }
                }
            }
        });
    }

    async fn send_document_sync(
        &self,
        path: &Path,
        text: Option<&str>,
    ) -> anyhow::Result<SyncStamp> {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let _sync = self.inner.sync_lock.lock().await;
            let disk_text;
            let text = match text {
                Some(text) => text,
                None => {
                    disk_text = crate::core::file_update::read_regular_limited(
                        path,
                        crate::core::file_update::MAX_READ_BYTES,
                    )?;
                    &disk_text
                }
            };
            let uri = path_to_uri(path);
            let version = self.document_snapshot(path).map_or(1, |doc| doc.version + 1);
            let generation = self.inner.generation.load(Ordering::Acquire);
            let (method, params) = if version == 1 {
                ("textDocument/didOpen", json!({"textDocument": {
                    "uri": uri, "languageId": language_id_for(path), "version": version, "text": text
                }}))
            } else {
                ("textDocument/didChange", json!({
                    "textDocument": {"uri":uri,"version":version},
                    "contentChanges":[{"text":text}]
                }))
            };
            self.inner.connection.notify(method, params).await?;
            self.inner.documents.lock().unwrap().insert(uri, DocumentSnapshot {
                version, text: text.to_string(),
            });
            Ok(SyncStamp { version, generation })
        }).await.map_err(|_| anyhow::anyhow!("document synchronization timed out"))?
    }

    #[cfg(test)]
    async fn lock_documents(&self) -> anyhow::Result<tokio::sync::MutexGuard<'_, ()>> {
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            self.inner.sync_lock.lock(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("document lock timed out"))
    }

    pub fn document_snapshot(&self, path: &Path) -> Option<DocumentSnapshot> {
        self.inner
            .documents
            .lock()
            .unwrap()
            .get(&path_to_uri(path))
            .cloned()
    }

    pub fn document_snapshots_bounded(
        &self,
        max_files: usize,
        max_bytes: usize,
    ) -> anyhow::Result<HashMap<String, DocumentSnapshot>> {
        let documents = self.inner.documents.lock().unwrap();
        anyhow::ensure!(
            documents.len() <= max_files,
            "LSP snapshot cache exceeds {max_files} files"
        );
        let mut bytes = 0usize;
        for document in documents.values() {
            bytes = bytes.saturating_add(document.text.len());
            anyhow::ensure!(
                bytes <= max_bytes,
                "LSP snapshot cache exceeds {max_bytes} bytes"
            );
        }
        Ok(documents.clone())
    }

    pub fn position_encoding(&self) -> PositionEncoding {
        *self.inner.encoding.lock().unwrap()
    }

    pub async fn fresh_diagnostics(
        &self,
        path: &Path,
        stamp: SyncStamp,
        timeout: std::time::Duration,
    ) -> anyhow::Result<DiagnosticPublication> {
        let uri = path_to_uri(path);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            anyhow::ensure!(
                !self.inner.connection.is_closed(),
                "language server disconnected before fresh diagnostics"
            );
            anyhow::ensure!(
                self.document_snapshot(path)
                    .is_some_and(|doc| doc.version == stamp.version),
                "document changed while waiting for diagnostics"
            );
            if let Some(publication) = self.inner.diagnostics.lock().unwrap().get(&uri) {
                if publication.generation > stamp.generation
                    && publication
                        .version
                        .is_none_or(|version| version == stamp.version)
                {
                    return Ok(DiagnosticPublication {
                        diagnostics: publication.diagnostics.clone(),
                        version_confirmed: publication.version.is_some(),
                    });
                }
            }
            if tokio::time::Instant::now() >= deadline {
                anyhow::bail!("timed out waiting for fresh diagnostics; cached diagnostics may be stale (document version {})", stamp.version);
            }
            tokio::time::sleep_until(
                (tokio::time::Instant::now() + std::time::Duration::from_millis(20)).min(deadline),
            )
            .await;
        }
    }

    pub fn diagnostics_for(&self, path: &Path) -> Vec<Value> {
        let uri = path_to_uri(path);
        self.inner
            .diagnostics
            .lock()
            .unwrap()
            .get(&uri)
            .map(|d| d.diagnostics.clone())
            .unwrap_or_default()
    }

    pub async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.sync_barrier().await?;
        self.inner.connection.request(method, params).await
    }
}

/// Drain server stderr so a chatty server never blocks on a full pipe, while
/// keeping a bounded prefix for startup/crash diagnostics.
fn spawn_stderr(inner: &Arc<LspInner>, mut stderr: impl AsyncRead + Send + Unpin + 'static) {
    let weak = Arc::downgrade(inner);
    tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if let Some(inner) = weak.upgrade() {
                let mut text = inner.stderr.lock().unwrap();
                if text.len() < 1024 {
                    let keep = (1024 - text.len()).min(n);
                    text.push_str(&String::from_utf8_lossy(&buf[..keep]));
                }
            } else {
                break;
            }
        }
    });
}

/// Correlate replies and update diagnostic/progress state without owning the client.
fn spawn_reader(inner: &Arc<LspInner>, stdout: impl AsyncRead + Send + Unpin + 'static) {
    let weak = Arc::downgrade(inner);
    tokio::spawn(async move {
        let mut reader = BufReader::new(stdout);
        loop {
            let msg = match read_frame(&mut reader).await {
                Ok(m) => m,
                Err(_) => {
                    if let Some(inner) = weak.upgrade() {
                        inner.connection.disconnect();
                        let detail = inner.stderr.lock().unwrap().trim().to_owned();
                        let reason = if detail.is_empty() {
                            "server exited".into()
                        } else {
                            format!("server exited: {detail}")
                        };
                        *inner.health.lock().unwrap() = Health::Failed(reason);
                    }
                    break;
                }
            };

            let Some(inner) = weak.upgrade() else { break };
            if msg.get("method").is_none() {
                inner.connection.receive(msg);
                continue;
            }

            match msg.get("method").and_then(|v| v.as_str()) {
                Some("textDocument/publishDiagnostics") => {
                    let params = &msg["params"];
                    if let Some(uri) = params["uri"].as_str() {
                        let Some(diags) = params["diagnostics"].as_array().cloned() else {
                            continue;
                        };
                        if params
                            .get("version")
                            .is_some_and(|version| !version.is_null() && version.as_i64().is_none())
                        {
                            continue;
                        }
                        let generation = inner.generation.fetch_add(1, Ordering::AcqRel) + 1;
                        inner.diagnostics.lock().unwrap().insert(
                            uri.to_string(),
                            FileDiagnostics {
                                diagnostics: diags,
                                generation,
                                version: params["version"].as_i64(),
                            },
                        );
                    }
                    // First diagnostics push implies the server is answering.
                    let mut h = inner.health.lock().unwrap();
                    if matches!(*h, Health::Indexing(_)) {
                        *h = Health::Ready;
                    }
                }
                Some("$/progress") => {
                    update_progress(&inner, &msg["params"]);
                }
                _ => {}
            }
        }
    });
}

fn update_progress(inner: &Arc<LspInner>, params: &Value) {
    let value = &params["value"];
    match value["kind"].as_str() {
        Some("begin") | Some("report") => {
            let pct = value["percentage"].as_u64().map(|p| p as u8);
            let mut h = inner.health.lock().unwrap();
            *h = Health::Indexing(pct);
        }
        Some("end") => {
            *inner.health.lock().unwrap() = Health::Ready;
        }
        _ => {}
    }
}

async fn read_frame<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> anyhow::Result<Value> {
    let mut content_length: Option<usize> = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        loop {
            let buf = reader.fill_buf().await?;
            if buf.is_empty() {
                anyhow::bail!("server closed stdout");
            }
            let take = buf
                .iter()
                .position(|&b| b == b'\n')
                .map_or(buf.len(), |pos| pos + 1);
            let capped = take.min(8193usize.saturating_sub(line.len()));
            line.extend_from_slice(&buf[..capped]);
            reader.consume(capped);
            anyhow::ensure!(line.len() <= 8192, "LSP header too large");
            if line.ends_with(b"\r\n") {
                break;
            }
        }
        let text = std::str::from_utf8(&line)?.trim_end();
        if text.is_empty() {
            break;
        }
        if let Some(v) = text.strip_prefix("Content-Length:") {
            content_length = Some(v.trim().parse()?);
        }
    }
    let len = content_length.ok_or_else(|| anyhow::anyhow!("no Content-Length"))?;
    anyhow::ensure!(len <= 16 * 1024 * 1024, "LSP frame too large");
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).await?;
    Ok(serde_json::from_slice(&body)?)
}

/// Requires an absolute path; URI escaping is handled by `Url`.
pub fn path_to_uri(path: &Path) -> String {
    reqwest::Url::from_file_path(path)
        .expect("LSP paths must be absolute")
        .to_string()
}

fn language_id_for(path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => "rust",
        Some("ts") => "typescript",
        Some("tsx") => "typescriptreact",
        Some("js") => "javascript",
        Some("jsx") => "javascriptreact",
        Some("py") => "python",
        Some("go") => "go",
        Some("c") => "c",
        Some("cpp") | Some("cc") | Some("cxx") => "cpp",
        Some("h") | Some("hpp") => "cpp",
        Some(other) => return other.to_string(),
        None => "plaintext",
    }
    .to_string()
}

pub struct LspManager {
    servers: Vec<Arc<ServerSlot>>,
    repo_root: std::path::PathBuf,
    startup: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Drop for LspManager {
    fn drop(&mut self) {
        for task in self.startup.get_mut().unwrap().drain(..) {
            task.abort();
        }
    }
}

struct ServerSlot {
    cfg: LspServerConfig,
    client: Mutex<Option<LspClient>>,
    /// Health mirror for servers that failed before a client existed.
    health: Mutex<Health>,
    restart_lock: tokio::sync::Mutex<()>,
    last_restart_failure: Mutex<Option<std::time::Instant>>,
}

const LSP_RESTART_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);

impl LspManager {
    /// Returns immediately; servers initialize concurrently.
    pub fn start(configs: &[LspServerConfig], repo_root: &Path) -> Arc<LspManager> {
        let servers: Vec<Arc<ServerSlot>> = configs
            .iter()
            .map(|cfg| {
                Arc::new(ServerSlot {
                    cfg: cfg.clone(),
                    client: Mutex::new(None),
                    health: Mutex::new(Health::Starting),
                    restart_lock: tokio::sync::Mutex::new(()),
                    last_restart_failure: Mutex::new(None),
                })
            })
            .collect();
        let mgr = Arc::new(LspManager {
            servers,
            repo_root: repo_root.to_path_buf(),
            startup: Mutex::new(Vec::new()),
        });

        for i in 0..mgr.servers.len() {
            Self::spawn_slot_startup(&mgr, i);
        }
        mgr
    }

    /// Diff-aware hot reload: keeps healthy unchanged servers running and starts/restarts
    /// new, modified, failed, or explicitly targeted servers concurrently.
    /// Pass `force_target = Some("*")` to force-restart all configured servers.
    pub fn reload(
        &self,
        configs: &[LspServerConfig],
        force_target: Option<&str>,
    ) -> Arc<LspManager> {
        let mut servers = Vec::with_capacity(configs.len());
        let mut to_start = Vec::new();
        for (i, cfg) in configs.iter().enumerate() {
            let forced = force_target.is_some_and(|name| name == "*" || name == cfg.name);
            let reusable = if forced {
                None
            } else {
                self.servers
                    .iter()
                    .find(|slot| {
                        slot.cfg == *cfg
                            && slot
                                .client
                                .lock()
                                .unwrap()
                                .as_ref()
                                .is_some_and(|c| !c.is_closed())
                    })
                    .cloned()
            };
            if let Some(existing) = reusable {
                servers.push(existing);
            } else {
                servers.push(Arc::new(ServerSlot {
                    cfg: cfg.clone(),
                    client: Mutex::new(None),
                    health: Mutex::new(Health::Starting),
                    restart_lock: tokio::sync::Mutex::new(()),
                    last_restart_failure: Mutex::new(None),
                }));
                to_start.push(i);
            }
        }
        let mgr = Arc::new(LspManager {
            servers,
            repo_root: self.repo_root.clone(),
            startup: Mutex::new(Vec::new()),
        });
        for i in to_start {
            Self::spawn_slot_startup(&mgr, i);
        }
        mgr
    }

    fn spawn_slot_startup(mgr: &Arc<LspManager>, index: usize) {
        let weak = Arc::downgrade(mgr);
        let cfg = mgr.servers[index].cfg.clone();
        let repo_root = mgr.repo_root.clone();
        let task = tokio::spawn(async move {
            let result = LspClient::start(&cfg, &repo_root).await;
            let Some(mgr) = weak.upgrade() else { return };
            let slot = &mgr.servers[index];
            match result {
                Ok(client) => {
                    *slot.client.lock().unwrap() = Some(client);
                }
                Err(e) => {
                    *slot.health.lock().unwrap() = Health::Failed(e.to_string());
                }
            }
        });
        mgr.startup.lock().unwrap().push(task);
    }

    /// Route by extension and deepest matching root among started clients.
    pub fn client_for(&self, path: &Path) -> Option<LspClient> {
        let ext = path.extension().and_then(|e| e.to_str())?;
        let mut best: Option<(usize, LspClient)> = None;
        for slot in &self.servers {
            if !slot.cfg.extensions.iter().any(|e| e == ext) {
                continue;
            }
            let root = self.repo_root.join(&slot.cfg.root);
            if !path.starts_with(&root) {
                continue;
            }
            let depth = root.components().count();
            let client = slot.client.lock().unwrap().clone();
            if let Some(client) = client {
                if best.as_ref().map(|(d, _)| depth > *d).unwrap_or(true) {
                    best = Some((depth, client));
                }
            }
        }
        best.map(|(_, c)| c)
    }

    pub fn statuses(&self) -> Vec<(String, Health)> {
        self.servers
            .iter()
            .map(|slot| {
                let health = slot
                    .client
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|c| c.health())
                    .unwrap_or_else(|| slot.health.lock().unwrap().clone());
                (slot.cfg.name.clone(), health)
            })
            .collect()
    }

    /// Name-based routing for requests without a file, such as `workspace/symbol`.
    pub fn client_by_name(&self, name: &str) -> Option<LspClient> {
        self.servers
            .iter()
            .find(|s| s.cfg.name == name)
            .and_then(|s| s.client.lock().unwrap().clone())
    }

    async fn restart_slot_if_closed(&self, index: usize) -> Option<LspClient> {
        let slot = self.servers.get(index)?;
        let client = slot.client.lock().unwrap().clone()?;
        if !client.is_closed() {
            return Some(client);
        }
        let _guard = slot.restart_lock.lock().await;
        if let Some(client) = slot.client.lock().unwrap().clone() {
            if !client.is_closed() {
                return Some(client);
            }
        }
        if slot
            .last_restart_failure
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < LSP_RESTART_COOLDOWN)
        {
            return None;
        }
        *slot.health.lock().unwrap() = Health::Starting;
        match LspClient::start(&slot.cfg, &self.repo_root).await {
            Ok(client) => {
                *slot.client.lock().unwrap() = Some(client.clone());
                *slot.last_restart_failure.lock().unwrap() = None;
                Some(client)
            }
            Err(e) => {
                *slot.health.lock().unwrap() = Health::Failed(e.to_string());
                *slot.last_restart_failure.lock().unwrap() = Some(std::time::Instant::now());
                None
            }
        }
    }

    /// Like `client_for`, transparently restarting a server whose process exited.
    pub async fn ensure_client_for(&self, path: &Path) -> Option<LspClient> {
        let ext = path.extension().and_then(|e| e.to_str())?;
        let mut best: Option<(usize, usize)> = None;
        for (index, slot) in self.servers.iter().enumerate() {
            if !slot.cfg.extensions.iter().any(|e| e == ext) {
                continue;
            }
            let root = self.repo_root.join(&slot.cfg.root);
            if !path.starts_with(&root) {
                continue;
            }
            if slot.client.lock().unwrap().is_none() {
                continue;
            }
            let depth = root.components().count();
            if best.is_none_or(|(d, _)| depth > d) {
                best = Some((depth, index));
            }
        }
        let (_, index) = best?;
        self.restart_slot_if_closed(index).await
    }

    /// Like `client_by_name`, transparently restarting a server whose process exited.
    pub async fn ensure_client_by_name(&self, name: &str) -> Option<LspClient> {
        let index = self.servers.iter().position(|s| s.cfg.name == name)?;
        self.restart_slot_if_closed(index).await
    }
}

#[cfg(test)]
mod startup_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_support::TestDir;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    fn fixture_client() -> (LspClient, tokio::io::DuplexStream) {
        let (pipe, server) = tokio::io::duplex(64 * 1024);
        let (reader, writer) = tokio::io::split(pipe);
        let inner = Arc::new(LspInner {
            connection: RpcConnection::new(writer, None, true, Duration::from_secs(1)),
            diagnostics: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            documents: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            pending_sync: Mutex::new(PendingSync::default()),
            encoding: Mutex::new(PositionEncoding::Utf16),
            health: Mutex::new(Health::Ready),
            stderr: Mutex::new(String::new()),
            code_action_kinds: Mutex::new(Vec::new()),
        });
        spawn_reader(&inner, reader);
        (LspClient { inner }, server)
    }

    async fn send_frame(writer: &mut (impl tokio::io::AsyncWrite + Unpin), message: Value) {
        let body = message.to_string();
        writer
            .write_all(format!("Content-Length: {}\r\n\r\n{}", body.len(), body).as_bytes())
            .await
            .unwrap();
    }

    async fn receive_frame(reader: &mut BufReader<impl AsyncRead + Unpin>) -> Value {
        tokio::time::timeout(Duration::from_secs(2), read_frame(reader))
            .await
            .expect("expected a document notification")
            .unwrap()
    }

    #[tokio::test]
    async fn bounded_document_snapshots_reject_limits_before_cloning() {
        let (client, _server) = fixture_client();
        assert!(client.document_snapshots_bounded(0, 0).unwrap().is_empty());
        client.inner.documents.lock().unwrap().extend([
            (
                "file:///a.rs".into(),
                DocumentSnapshot {
                    version: 2,
                    text: "abc".into(),
                },
            ),
            (
                "file:///b.rs".into(),
                DocumentSnapshot {
                    version: 3,
                    text: "defg".into(),
                },
            ),
        ]);
        assert!(client
            .document_snapshots_bounded(1, 7)
            .err()
            .unwrap()
            .to_string()
            .contains("files"));
        assert!(client
            .document_snapshots_bounded(2, 6)
            .err()
            .unwrap()
            .to_string()
            .contains("bytes"));
        let snapshots = client.document_snapshots_bounded(2, 7).unwrap();
        assert_eq!(snapshots["file:///a.rs"].text, "abc");
        assert_eq!(snapshots["file:///b.rs"].version, 3);
        assert_eq!(client.inner.documents.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn reader_does_not_keep_client_alive() {
        let (client, _server) = fixture_client();
        let weak = Arc::downgrade(&client.inner);
        drop(client);
        assert!(weak.upgrade().is_none());
    }

    #[tokio::test]
    async fn eof_releases_lsp_request_and_marks_failed() {
        let (client, server) = fixture_client();
        let mut request = Box::pin(client.request("fixture", Value::Null));
        assert!(futures::poll!(&mut request).is_pending());
        drop(server);
        let result = tokio::time::timeout(Duration::from_millis(200), request)
            .await
            .unwrap();
        assert!(result.unwrap_err().to_string().contains("closed"));
        assert!(matches!(client.health(), Health::Failed(_)));
    }

    #[tokio::test]
    async fn diagnostic_freshness_uses_publication_and_document_version() {
        let (client, _server) = fixture_client();
        let directory = TestDir::new();
        let file = directory.join("fixture.rs");
        let uri = path_to_uri(&file);
        let stamp = client.sync_file(&file, "x").await.unwrap();
        for (generation, version) in [
            (stamp.generation, Some(stamp.version)),
            (stamp.generation + 1, Some(stamp.version - 1)),
            (stamp.generation + 2, Some(stamp.version + 1)),
        ] {
            client.inner.diagnostics.lock().unwrap().insert(
                uri.clone(),
                FileDiagnostics {
                    diagnostics: vec![json!({"message":"stale"})],
                    generation,
                    version,
                },
            );
            assert!(client
                .fresh_diagnostics(&file, stamp, Duration::ZERO)
                .await
                .unwrap_err()
                .to_string()
                .contains("stale"));
        }
        client.inner.diagnostics.lock().unwrap().insert(
            uri.clone(),
            FileDiagnostics {
                diagnostics: vec![json!({"message":"new same count"})],
                generation: stamp.generation + 3,
                version: Some(stamp.version),
            },
        );
        assert_eq!(
            client
                .fresh_diagnostics(&file, stamp, Duration::ZERO)
                .await
                .unwrap()
                .diagnostics[0]["message"],
            "new same count"
        );
        client.inner.diagnostics.lock().unwrap().insert(
            uri,
            FileDiagnostics {
                diagnostics: vec![],
                generation: stamp.generation + 4,
                version: Some(stamp.version),
            },
        );
        assert!(client
            .fresh_diagnostics(&file, stamp, Duration::ZERO)
            .await
            .unwrap()
            .diagnostics
            .is_empty());
        client.inner.connection.disconnect();
        assert!(client
            .fresh_diagnostics(&file, stamp, Duration::ZERO)
            .await
            .unwrap_err()
            .to_string()
            .contains("disconnected"));
    }

    #[tokio::test]
    async fn fresh_empty_publication_is_not_a_timeout() {
        let (client, mut server) = fixture_client();
        let directory = TestDir::new();
        let file = directory.join("fixture.rs");
        let stamp = client.sync_file(&file, "x").await.unwrap();
        send_frame(
            &mut server,
            json!({"method":"textDocument/publishDiagnostics","params":{
                "uri":path_to_uri(&file),"version":stamp.version,"diagnostics":[]
            }}),
        )
        .await;
        assert!(client
            .fresh_diagnostics(&file, stamp, Duration::from_secs(1))
            .await
            .unwrap()
            .diagnostics
            .is_empty());
    }

    #[tokio::test]
    async fn deferred_edits_coalesce_without_crossing_explicit_sync_order() {
        let (client, server) = fixture_client();
        let directory = TestDir::new();
        let file = directory.join("sample.rs");
        let lock = client.lock_documents().await.unwrap();
        directory.write("sample.rs", "in flight");
        client.defer_sync_file(&file);
        tokio::task::yield_now().await;
        assert!(client.inner.pending_sync.lock().unwrap().queue.is_empty());
        directory.write("sample.rs", "superseded edit");
        client.defer_sync_file(&file);
        let mut explicit = Box::pin(client.sync_file(&file, "explicit"));
        assert!(futures::poll!(&mut explicit).is_pending());
        directory.write("sample.rs", "later edit");
        client.defer_sync_file(&file);
        directory.write("sample.rs", "latest edit");
        client.defer_sync_file(&file);
        assert_eq!(client.inner.pending_sync.lock().unwrap().queue.len(), 2);
        drop(lock);
        let stamp = explicit.await.unwrap();
        client.sync_barrier().await.unwrap();
        let snapshot = client.document_snapshot(&file).unwrap();
        assert_eq!(snapshot.text, "latest edit");
        assert_eq!(snapshot.version, stamp.version + 1);
        let mut reader = BufReader::new(server);
        for (version, text) in [(1, "latest edit"), (2, "explicit"), (3, "latest edit")] {
            let message = receive_frame(&mut reader).await;
            assert_eq!(message["params"]["textDocument"]["version"], version);
            let actual = if version == 1 {
                &message["params"]["textDocument"]["text"]
            } else {
                &message["params"]["contentChanges"][0]["text"]
            };
            assert_eq!(actual, text);
        }
    }

    #[tokio::test]
    async fn requests_wait_for_pending_changes_even_with_later_enqueues() {
        let (client, server) = fixture_client();
        let directory = TestDir::new();
        let file = directory.write("a.rs", "old");
        directory.write("b.rs", "old");
        let mut reader = BufReader::new(server);
        client.sync_file(&file, "old").await.unwrap();
        assert_eq!(
            receive_frame(&mut reader).await["method"],
            "textDocument/didOpen"
        );
        let lock = client.lock_documents().await.unwrap();
        client.defer_sync_file(&directory.join("b.rs"));
        tokio::task::yield_now().await;
        assert!(client.inner.pending_sync.lock().unwrap().queue.is_empty());
        directory.write("a.rs", "new");
        client.defer_sync_file(&file);
        let mut query = Box::pin(client.request("workspace/symbol", json!({"query":"new"})));
        assert!(futures::poll!(&mut query).is_pending());
        client.defer_sync_file(&file);
        {
            let pending = client.inner.pending_sync.lock().unwrap();
            assert_eq!(pending.queue.len(), 3);
            assert!(matches!(&pending.queue[0], SyncWork::Deferred(path) if path == &file));
            assert!(matches!(&pending.queue[1], SyncWork::Barrier(_)));
            assert!(matches!(&pending.queue[2], SyncWork::Deferred(path) if path == &file));
        }
        drop(lock);
        let server = async {
            assert_eq!(
                receive_frame(&mut reader).await["method"],
                "textDocument/didOpen"
            );
            let changed = receive_frame(&mut reader).await;
            assert_eq!(changed["method"], "textDocument/didChange");
            assert_eq!(changed["params"]["textDocument"]["uri"], path_to_uri(&file));
            assert_eq!(changed["params"]["contentChanges"][0]["text"], "new");
            let mut request = receive_frame(&mut reader).await;
            if request["method"] == "textDocument/didChange" {
                assert_eq!(request["params"]["contentChanges"][0]["text"], "new");
                request = receive_frame(&mut reader).await;
            }
            assert_eq!(request["method"], "workspace/symbol");
            assert_eq!(request["params"]["query"], "new");
            send_frame(reader.get_mut(), json!({"id":request["id"],"result":[]})).await;
        };
        let (result, ()) = tokio::join!(query, server);
        assert_eq!(result.unwrap(), json!([]));
    }

    #[tokio::test]
    async fn cancelling_explicit_sync_does_not_interrupt_an_in_flight_notification() {
        let (client, server) = fixture_client();
        let directory = TestDir::new();
        let file = directory.join("sample.rs");
        let text = "x".repeat(128 * 1024);
        let mut explicit = Box::pin(client.sync_file(&file, &text));
        assert!(futures::poll!(&mut explicit).is_pending());
        tokio::task::yield_now().await;
        assert!(client.document_snapshot(&file).is_none());
        drop(explicit);
        let mut reader = BufReader::new(server);
        let message = receive_frame(&mut reader).await;
        assert_eq!(message["params"]["textDocument"]["text"], text);
        client
            .sync_file(&directory.join("barrier.rs"), "barrier")
            .await
            .unwrap();
        assert_eq!(client.document_snapshot(&file).unwrap().text, text);
        assert!(!client.inner.connection.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn explicit_sync_keeps_its_fifteen_second_deadline() {
        let (client, _server) = fixture_client();
        let directory = TestDir::new();
        let _lock = client.lock_documents().await.unwrap();
        let started = tokio::time::Instant::now();
        let error = client
            .sync_file(&directory.join("sample.rs"), "text")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("timed out"));
        assert_eq!(started.elapsed(), Duration::from_secs(15));
        assert!(!client.inner.connection.is_closed());
    }

    #[tokio::test]
    async fn unstarted_sync_worker_does_not_keep_a_dropped_client_alive() {
        let (client, _server) = fixture_client();
        let directory = TestDir::new();
        let weak = Arc::downgrade(&client.inner);
        client.defer_sync_file(&directory.join("sample.rs"));
        drop(client);
        assert!(weak.upgrade().is_none());
        tokio::task::yield_now().await;
    }

    #[tokio::test]
    async fn framed_parser_reads_unicode_and_back_to_back_messages_without_overread() {
        let first = json!({"id":1,"result":"é😀\ntext"});
        let second = json!({"id":2,"error":{"code":-32601,"message":"unknown"}});
        let body = first.to_string();
        let next = second.to_string();
        let bytes = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}Content-Length: {}\r\n\r\n{}",
            body.len(), body, next.len(), next
        );
        let mut reader = BufReader::with_capacity(1, bytes.as_bytes());
        assert_eq!(read_frame(&mut reader).await.unwrap(), first);
        assert_eq!(read_frame(&mut reader).await.unwrap(), second);
        assert_eq!(
            read_frame(&mut reader).await.unwrap_err().to_string(),
            "server closed stdout"
        );
    }

    #[tokio::test]
    async fn framed_parser_distinguishes_header_body_and_json_failures() {
        for (bytes, expected) in [
            (
                "Content-Type: application/json\r\n\r\n{}",
                "no Content-Length",
            ),
            ("Content-Length: 16777217\r\n\r\n", "LSP frame too large"),
            ("Content-Length: 2\r", "server closed stdout"),
        ] {
            let error = read_frame(&mut BufReader::new(bytes.as_bytes()))
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        let header = format!("{}\r\n", "x".repeat(8193));
        assert_eq!(
            read_frame(&mut BufReader::new(header.as_bytes()))
                .await
                .unwrap_err()
                .to_string(),
            "LSP header too large"
        );
        for length in ["-1", "two"] {
            let bytes = format!("Content-Length: {length}\r\n\r\n{{}}");
            let error = read_frame(&mut BufReader::new(bytes.as_bytes()))
                .await
                .unwrap_err();
            assert!(error.downcast_ref::<std::num::ParseIntError>().is_some());
        }
        let error = read_frame(&mut BufReader::new(
            b"Content-Length: 5\r\n\r\n{}".as_slice(),
        ))
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
        let error = read_frame(&mut BufReader::new(
            b"Content-Length: 1\r\n\r\n{".as_slice(),
        ))
        .await
        .unwrap_err();
        assert!(error.downcast_ref::<serde_json::Error>().is_some());
    }

    #[test]
    fn detect_presets_handles_wildcard_markers_and_csharp_solutions() {
        let single = TestDir::new();
        single.write("App.sln", "");
        let presets = detect_presets(single.path());
        let csharp = presets.iter().find(|p| p.name == "csharp").unwrap();
        assert!(csharp.detected_in_workspace);
        assert_eq!(csharp.args, vec!["-s", "App.sln"]);
        assert!(csharp.note.is_none());
        let omnisharp = presets.iter().find(|p| p.name == "omnisharp").unwrap();
        assert_eq!(omnisharp.args, vec!["--languageserver", "-s", "App.sln"]);

        let multi = TestDir::new();
        multi.write("Api.sln", "");
        multi.write("Tools.slnx", "");
        let presets = detect_presets(multi.path());
        let csharp = presets.iter().find(|p| p.name == "csharp").unwrap();
        assert!(csharp.detected_in_workspace);
        assert!(csharp.args.is_empty());
        assert!(csharp.note.as_deref().unwrap().contains("-s"));

        let swift = TestDir::new();
        std::fs::create_dir(swift.join("Demo.xcodeproj")).unwrap();
        let presets = detect_presets(swift.path());
        assert!(
            presets
                .iter()
                .find(|p| p.name == "swift")
                .unwrap()
                .detected_in_workspace
        );
    }

    #[tokio::test]
    async fn failed_sync_does_not_advance_the_document_snapshot() {
        let (client, _server) = fixture_client();
        let directory = TestDir::new();
        let path = directory.join("sample.rs");
        let stamp = client.sync_file(&path, "original").await.unwrap();
        client.inner.connection.disconnect();
        assert!(client.sync_file(&path, "replacement").await.is_err());
        let snapshot = client.document_snapshot(&path).unwrap();
        assert_eq!(snapshot.version, stamp.version);
        assert_eq!(snapshot.text, "original");
        assert!(client
            .sync_file(&directory.join("new.rs"), "new")
            .await
            .is_err());
        assert!(client
            .document_snapshot(&directory.join("new.rs"))
            .is_none());
    }

    #[tokio::test]
    async fn changed_document_invalidates_diagnostic_stamp_even_with_matching_publication() {
        let (client, _server) = fixture_client();
        let directory = TestDir::new();
        let path = directory.join("sample.rs");
        let stamp = client.sync_file(&path, "original").await.unwrap();
        client.inner.diagnostics.lock().unwrap().insert(
            path_to_uri(&path),
            FileDiagnostics {
                diagnostics: vec![],
                generation: stamp.generation + 1,
                version: Some(stamp.version),
            },
        );
        client.sync_file(&path, "changed").await.unwrap();
        assert_eq!(
            client
                .fresh_diagnostics(&path, stamp, Duration::ZERO)
                .await
                .unwrap_err()
                .to_string(),
            "document changed while waiting for diagnostics"
        );
    }
}
