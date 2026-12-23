use crate::kernel::contracts::*;
use crate::kernel::jobs::{JobSummary, ProgressUpdate, QueueSnapshot, QueuedInput, ToolProgress};
use crate::kernel::live::{LiveProjection, LiveSnapshot};
use crate::kernel::model::*;
use crate::kernel::store::*;
use crate::types::{Completion, ContentBlock, Message, Role, StopReason, ToolSpec};
use anyhow::{ensure, Context};
use futures::FutureExt;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

#[path = "runtime_activation.rs"]
mod activation;
#[path = "runtime_policy.rs"]
mod authorization;
#[cfg(test)]
#[path = "runtime_checkpoint_tests.rs"]
mod checkpoint_tests;
#[cfg(test)]
#[path = "runtime_contention_settlement_tests.rs"]
mod contention_settlement_tests;
#[cfg(test)]
#[path = "conversation_runtime_tests.rs"]
mod conversation_tests;
#[path = "runtime_model.rs"]
mod model_runtime;
pub(crate) use model_runtime::context_snapshot_from;
#[path = "runtime_scheduling.rs"]
mod scheduling;
#[cfg(test)]
#[path = "runtime_shell_handoff_tests.rs"]
mod shell_handoff_tests;
#[path = "runtime_titles.rs"]
mod title_runtime;
#[cfg(test)]
#[path = "runtime_unwind_tests.rs"]
mod unwind_tests;

#[derive(Clone, Copy, Debug, Default)]
pub struct RuntimeOptions {
    pub auto_titles: bool,
}

const WAIT_NOTICE_AFTER: Duration = Duration::from_secs(5);
pub(super) const MAX_ACTIVE_WORKERS: usize = 512;

/// Checked on every scheduler tick. The CROSS JOIN makes SQLite start from the
/// small partial index of running task groups; joining from `threads` instead
/// walks every operation the session ever ran.
pub(crate) const RUNNABLE_SQL: &str = "SELECT EXISTS(SELECT 1 FROM runs r JOIN threads t ON t.id=r.thread WHERE t.session=?1 AND r.state IN ('active','stopping')) OR EXISTS(SELECT 1 FROM submissions s JOIN threads t ON t.id=s.thread WHERE t.session=?1 AND t.held=0 AND s.state='queued') OR EXISTS(SELECT 1 FROM task_groups g CROSS JOIN operations o ON o.id=g.operation CROSS JOIN threads t ON t.id=o.thread WHERE t.session=?1 AND g.state='running')";

pub struct Runtime;
#[derive(Clone)]
pub struct Handle {
    database: std::path::PathBuf,
    tx: mpsc::Sender<Input>,
    live: watch::Receiver<Arc<LiveSnapshot>>,
    reader: crate::kernel::read_worker::Reader,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<anyhow::Result<()>>>>>,
}

enum Input {
    Activate(
        SessionId,
        Vec<Command>,
        oneshot::Sender<anyhow::Result<Vec<Receipt>>>,
    ),
    Command(Command, oneshot::Sender<anyhow::Result<Receipt>>),
    Catalog(oneshot::Sender<anyhow::Result<Vec<ModelCatalogEntry>>>),
    RefreshModels(oneshot::Sender<anyhow::Result<Vec<ModelCatalogEntry>>>),
    RefreshTools(oneshot::Sender<anyhow::Result<usize>>),
    Diagnosis(SessionId, oneshot::Sender<anyhow::Result<Diagnosis>>),
    Shutdown(oneshot::Sender<anyhow::Result<()>>),
}

impl Runtime {
    pub async fn open(path: &Path, executor: Arc<dyn Executor>) -> anyhow::Result<Handle> {
        Self::open_with_options(path, executor, RuntimeOptions::default()).await
    }
    pub async fn open_paused(path: &Path, executor: Arc<dyn Executor>) -> anyhow::Result<Handle> {
        Self::open_paused_with_options(path, executor, RuntimeOptions::default()).await
    }
    pub async fn open_with_options(
        path: &Path,
        executor: Arc<dyn Executor>,
        options: RuntimeOptions,
    ) -> anyhow::Result<Handle> {
        Self::open_mode(path, executor, false, options, None).await
    }
    pub async fn open_paused_with_options(
        path: &Path,
        executor: Arc<dyn Executor>,
        options: RuntimeOptions,
    ) -> anyhow::Result<Handle> {
        Self::open_mode(path, executor, true, options, None).await
    }
    pub async fn open_claimed_with_options(
        path: &Path,
        executor: Arc<dyn Executor>,
        options: RuntimeOptions,
        claim: crate::kernel::SessionClaim,
    ) -> anyhow::Result<Handle> {
        ensure!(
            crate::kernel::canonical_database_path(path)? == claim.database_path(),
            "session claim belongs to another database"
        );
        Self::open_mode(path, executor, true, options, Some(claim)).await
    }

    async fn open_mode(
        path: &Path,
        executor: Arc<dyn Executor>,
        paused: bool,
        options: RuntimeOptions,
        claim: Option<crate::kernel::SessionClaim>,
    ) -> anyhow::Result<Handle> {
        let reader_path = path.to_owned();
        let path = path.to_owned();
        let (tx, rx) = mpsc::channel(512);
        let (ready_tx, ready_rx) = oneshot::channel();
        let shared_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let actor_error = shared_error.clone();
        let thread = std::thread::Builder::new()
            .name("bob-kernel".into())
            .spawn(move || {
                let mut store = match Store::open(&path) {
                    Ok(store) => store,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return Ok(());
                    }
                };
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let worker_threads = std::thread::available_parallelism()
                    .map(|count| count.get().clamp(2, 8))
                    .unwrap_or(4);
                let worker_pool = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(worker_threads)
                    .thread_name("bob-worker")
                    .enable_all()
                    .build()?;
                store.db.busy_timeout(Duration::ZERO)?;
                if let Some(claim) = claim {
                    let read_check_tools: HashMap<String, ToolDescriptor> = executor
                        .tools()
                        .into_iter()
                        .map(|t| (t.spec.name.clone(), t))
                        .collect();
                    let adoption = runtime.block_on(async {
                        let start = Instant::now();
                        loop {
                            match store.adopt_claim_ref_with_read_check(&claim, true, |name| {
                                scheduling::is_independent_read_tool(
                                    executor.as_ref(),
                                    &read_check_tools,
                                    name,
                                )
                            }) {
                                Err(error)
                                    if crate::kernel::ownership::busy(&error)
                                        && start.elapsed() < Duration::from_secs(2) =>
                                {
                                    tokio::time::sleep(Duration::from_millis(25)).await;
                                }
                                result => break result,
                            }
                        }
                    });
                    if let Err(error) = adoption {
                        let _ = ready_tx.send(Err(error));
                        return Ok(());
                    }
                    store.claim = Some(claim);
                }
                let mut actor = Actor::new(store, executor)?;
                actor.worker_handle = Some(worker_pool.handle().clone());
                actor.shared_error = actor_error;
                actor.paused = paused;
                actor.options = options;
                let reader_context = crate::kernel::read_worker::ReaderContext {
                    executor: actor.executor.clone(),
                    catalog: actor.shared_catalog.clone(),
                    tools: actor.shared_tools.clone(),
                };
                let _ = ready_tx.send(Ok((actor.live.subscribe(), reader_context)));
                let run_result = runtime.block_on(actor.run(rx));
                drop(runtime);
                worker_pool.shutdown_timeout(Duration::from_secs(2));
                run_result
            })?;
        let (live, reader_context) = ready_rx.await.context("kernel initialization stopped")??;
        let reader = crate::kernel::read_worker::Reader::open(
            &reader_path,
            shared_error,
            Some(reader_context),
        )
        .await?;
        Ok(Handle {
            database: reader_path,
            tx,
            live,
            reader,
            thread: Arc::new(Mutex::new(Some(thread))),
        })
    }
}

// A background catalog timer must not keep a session or its database claim alive.
pub(crate) struct CatalogPublisher(mpsc::WeakSender<Input>);

impl CatalogPublisher {
    pub(crate) async fn publish(&self) -> bool {
        let Some(sender) = self.0.upgrade() else {
            return false;
        };
        let (tx, rx) = oneshot::channel();
        sender.send(Input::RefreshModels(tx)).await.is_ok() && rx.await.is_ok()
    }
}

impl Handle {
    pub(crate) fn catalog_publisher(&self) -> CatalogPublisher {
        CatalogPublisher(self.tx.downgrade())
    }

    pub fn database_path(&self) -> &Path {
        &self.database
    }

    pub async fn activate_session(
        &self,
        session: SessionId,
        bootstrap: Vec<Command>,
    ) -> anyhow::Result<Vec<Receipt>> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::Activate(session, bootstrap, tx))
            .await?;
        rx.await?
    }

    pub async fn jobs(&self, session: SessionId) -> anyhow::Result<Vec<JobSummary>> {
        self.reader.jobs(session).await
    }
    pub async fn queue(&self, thread: ThreadId) -> anyhow::Result<Vec<QueuedInput>> {
        self.reader.queue(thread).await
    }
    pub async fn queue_snapshot(
        &self,
        thread: ThreadId,
        tracked: Vec<CommandId>,
    ) -> anyhow::Result<QueueSnapshot> {
        ensure!(tracked.len() <= 1024, "too many tracked submissions");
        self.reader.queue_snapshot(thread, tracked).await
    }
    pub async fn tool_input(&self, operation: OperationId) -> anyhow::Result<Value> {
        self.reader.tool_input(operation).await
    }
    pub async fn job_output(
        &self,
        job: JobId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        self.reader.job_output(job, offset, limit).await
    }
    pub async fn attachment(&self, id: ArtifactId) -> anyhow::Result<AttachmentData> {
        self.reader.attachment(id).await
    }
    pub fn subscribe(&self) -> watch::Receiver<Arc<LiveSnapshot>> {
        self.live.clone()
    }

    pub async fn command(&self, command: Command) -> anyhow::Result<Receipt> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Command(command, tx)).await?;
        rx.await?
    }
    pub async fn view(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> anyhow::Result<View> {
        self.reader.view(thread, before, limit).await
    }
    pub async fn transcript(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> anyhow::Result<View> {
        self.reader.transcript(thread, before, limit).await
    }
    pub async fn approval_options(
        &self,
        operation: OperationId,
        revision: i64,
    ) -> anyhow::Result<ApprovalOptions> {
        self.reader.approval_options(operation, revision).await
    }
    pub async fn transcript_after(
        &self,
        thread: Option<ThreadId>,
        after: i64,
        limit: usize,
    ) -> anyhow::Result<View> {
        self.reader.transcript_after(thread, after, limit).await
    }
    pub async fn transcript_around(
        &self,
        thread: Option<ThreadId>,
        around: i64,
        before_limit: usize,
        after_limit: usize,
    ) -> anyhow::Result<View> {
        self.reader
            .transcript_around(thread, around, before_limit, after_limit)
            .await
    }
    pub async fn entry_text(
        &self,
        thread: ThreadId,
        sequence: i64,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        self.reader
            .entry_text(thread, sequence, offset, limit)
            .await
    }
    pub async fn artifact(
        &self,
        id: ArtifactId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<String> {
        self.reader.artifact(id, offset, limit).await
    }
    pub async fn request_manifest(&self, id: ArtifactId) -> anyhow::Result<RequestSpec> {
        self.reader.request_manifest(id).await
    }
    pub async fn tool_output(
        &self,
        operation: OperationId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        self.reader.tool_output(operation, offset, limit).await
    }
    pub async fn refresh_models(&self) -> anyhow::Result<Vec<ModelCatalogEntry>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::RefreshModels(tx)).await?;
        rx.await?
    }
    pub async fn refresh_tools(&self) -> anyhow::Result<usize> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::RefreshTools(tx)).await?;
        rx.await?
    }
    pub async fn catalog(&self) -> anyhow::Result<Vec<ModelCatalogEntry>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Catalog(tx)).await?;
        rx.await?
    }
    pub async fn sessions(&self, query: SessionQuery) -> anyhow::Result<SessionPage> {
        self.reader.sessions(query).await
    }
    pub async fn session(&self, session: SessionId) -> anyhow::Result<SessionSnapshot> {
        self.reader.session(session).await
    }
    pub async fn context(&self, thread: ThreadId) -> anyhow::Result<ContextSnapshot> {
        self.reader.context(thread).await
    }
    pub async fn metadata_snapshot(
        &self,
        session: SessionId,
        thread: ThreadId,
        tracked: Vec<CommandId>,
    ) -> anyhow::Result<MetadataSnapshot> {
        ensure!(tracked.len() <= 1024, "too many tracked submissions");
        self.reader
            .metadata_snapshot(session, thread, tracked)
            .await
    }
    pub async fn usage(&self, session: SessionId) -> anyhow::Result<UsageSnapshot> {
        self.reader.usage(Some(session)).await
    }
    pub async fn usage_all(&self) -> anyhow::Result<UsageSnapshot> {
        self.reader.usage(None).await
    }
    pub async fn diagnose(&self, session: SessionId) -> anyhow::Result<Diagnosis> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Diagnosis(session, tx)).await?;
        rx.await?
    }
    pub async fn controls(&self, thread: ThreadId) -> anyhow::Result<ControlSnapshot> {
        self.reader.controls(thread).await
    }
    pub async fn shutdown(&self) -> anyhow::Result<()> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Input::Shutdown(tx)).await.is_ok() {
            rx.await.unwrap_or(Ok(()))?;
        }
        self.reader.close().await?;
        let thread = self.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            tokio::task::spawn_blocking(move || {
                thread
                    .join()
                    .map_err(|_| anyhow::anyhow!("kernel thread panicked"))?
            })
            .await??;
        }
        Ok(())
    }
}

#[derive(Clone)]
enum Output {
    Context(String),
    Prepared(Box<PreparedTool>),
    Model(Completion),
    Tool(ToolOutcome, Option<String>),
}
struct Finished {
    id: OperationId,
    result: anyhow::Result<Output>,
}
struct Worker {
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    cancelled_at: Option<Instant>,
}
struct Actor {
    store: Store,
    executor: Arc<dyn Executor>,
    models: Vec<ModelInfo>,
    model_catalog: Vec<ModelCatalogEntry>,
    shared_catalog: Arc<Mutex<Vec<ModelCatalogEntry>>>,
    tools: Arc<HashMap<String, ToolDescriptor>>,
    shared_tools: Arc<Mutex<Arc<HashMap<String, ToolDescriptor>>>>,
    validators: HashMap<String, jsonschema::Validator>,
    workers: HashMap<OperationId, Worker>,
    waiting: HashMap<OperationId, (Instant, bool)>,
    /// When each waiting `read_agent` or `wait_message` call gives up.
    deadlines: HashMap<OperationId, Instant>,
    options: RuntimeOptions,
    title_worker: Option<title_runtime::TitleWorker>,
    title_tx: mpsc::Sender<title_runtime::TitleFinished>,
    title_rx: mpsc::Receiver<title_runtime::TitleFinished>,
    progress_tx: mpsc::Sender<ProgressUpdate>,
    progress_rx: mpsc::Receiver<ProgressUpdate>,
    live: LiveProjection,
    archive_token: String,
    run_cursor: i64,
    paused: bool,
    selected_session: Option<SessionId>,
    published_session_sequence: i64,
    worker_handle: Option<tokio::runtime::Handle>,
    shared_error: Arc<Mutex<Option<String>>>,
    workers_dirty: bool,
    cancel_checked_version: i64,
    cancel_checked_seq: i64,
    title_checked_version: i64,
    title_checked_seq: i64,
    error: Option<String>,
}
struct Op {
    id: OperationId,
    run: RunId,
    thread: ThreadId,
    name: String,
    kind: String,
    input: Value,
    state: String,
    prepared: Option<String>,
    revision: i64,
}

impl Actor {
    fn refresh_models(&mut self) -> anyhow::Result<Vec<ModelCatalogEntry>> {
        let models = self.executor.models();
        ensure!(models.len() <= 4096, "model catalog exceeds 4096 entries");
        let mut ids = std::collections::HashSet::new();
        let mut catalog = Vec::with_capacity(models.len());
        for model in &models {
            ensure!(
                !model.id.trim().is_empty()
                    && model.id.len() <= 1024
                    && model.context_window > 0
                    && ids.insert(model.id.clone()),
                "invalid or duplicate model catalog entry"
            );
            let capabilities = self.executor.model_capabilities(&model.id);
            ensure!(
                capabilities.max_output_tokens > 0
                    && capabilities.preferred_output_tokens > 0
                    && capabilities.preferred_output_tokens <= capabilities.max_output_tokens
                    && capabilities.max_input_tokens != Some(0),
                "invalid model output capability"
            );
            catalog.push(ModelCatalogEntry {
                model: model.clone(),
                capabilities,
            });
        }
        self.models = models;
        self.model_catalog = catalog.clone();
        if let Ok(mut shared) = self.shared_catalog.lock() {
            *shared = catalog.clone();
        }
        Ok(catalog)
    }
    fn build_tool_registry(
        executor: &dyn Executor,
    ) -> anyhow::Result<(
        HashMap<String, ToolDescriptor>,
        HashMap<String, jsonschema::Validator>,
    )> {
        let mut tools = HashMap::new();
        let mut validators = HashMap::new();
        for tool in executor
            .tools()
            .into_iter()
            .chain(control_tools())
            .chain(crate::kernel::controls::tools())
            .chain(crate::kernel::jobs::tools())
            .chain(crate::kernel::delegation::tools())
            .chain(crate::kernel::coordination::tools())
            .chain(crate::kernel::history::tools())
            .chain(crate::kernel::conversations::tools())
        {
            let name = tool.spec.name.clone();
            ensure!(
                !tools.contains_key(&name),
                "duplicate tool registration {name}"
            );
            validators.insert(
                name.clone(),
                jsonschema::validator_for(&tool.spec.input_schema)
                    .map_err(|e| anyhow::anyhow!("invalid tool schema: {e}"))?,
            );
            tools.insert(name, tool);
        }
        Ok((tools, validators))
    }
    fn refresh_tools(&mut self) -> anyhow::Result<usize> {
        let (tools, validators) = Self::build_tool_registry(self.executor.as_ref())?;
        let lsp_changed = self.tools.contains_key("lsp") != tools.contains_key("lsp");
        let count = tools.len();
        let tools = Arc::new(tools);
        self.tools = tools.clone();
        self.validators = validators;
        if let Ok(mut shared) = self.shared_tools.lock() {
            *shared = tools;
        }
        if lsp_changed {
            if let Some(session) = &self.selected_session {
                self.store.db.execute(
                    "DELETE FROM model_context WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
                    [session],
                )?;
            } else {
                self.store.db.execute("DELETE FROM model_context", [])?;
            }
        }
        Ok(count)
    }
    fn model_capabilities(&self, model: &str) -> ModelCapabilities {
        self.model_catalog
            .iter()
            .find(|entry| entry.model.id == model)
            .map(|entry| entry.capabilities.clone())
            .unwrap_or_default()
    }
    fn diagnosis(&self, session: &SessionId) -> anyhow::Result<Diagnosis> {
        let mut diagnosis = crate::kernel::sessions::diagnosis(&self.store.db, session)?;
        if let Some(path) = &self.store.path {
            diagnosis.database = Some(path.display().to_string());
            diagnosis.database_bytes = ["", "-wal"]
                .iter()
                .filter_map(|suffix| {
                    let mut name = path.clone().into_os_string();
                    name.push(suffix);
                    std::fs::metadata(name).ok()
                })
                .map(|metadata| metadata.len())
                .sum();
        }
        Ok(diagnosis)
    }
    #[cfg(test)]
    fn new_owned(mut store: Store, executor: Arc<dyn Executor>) -> anyhow::Result<Self> {
        if store.claim.is_none() {
            let session = SessionId(store.db.query_row(
                "SELECT id FROM sessions ORDER BY rowid LIMIT 1",
                [],
                |r| r.get(0),
            )?);
            let path = store
                .path
                .as_deref()
                .context("test store has no filesystem identity")?;
            let claim = crate::kernel::SessionClaim::acquire(path, session)?;
            store.adopt_claim(claim, false)?;
        }
        Self::new(store, executor)
    }

    fn new(store: Store, executor: Arc<dyn Executor>) -> anyhow::Result<Self> {
        let models = Vec::new();
        let (tools, validators) = Self::build_tool_registry(executor.as_ref())?;
        let tools = Arc::new(tools);
        let shared_tools = Arc::new(Mutex::new(tools.clone()));
        let selected_session = store.claim.as_ref().map(|claim| claim.session().clone());
        let sequence = durable_sequence(&store.db)?;
        let (progress_tx, progress_rx) = mpsc::channel(512);
        let (title_tx, title_rx) = mpsc::channel(1);
        let mut actor = Self {
            live: LiveProjection::new(sequence),
            archive_token: uuid::Uuid::new_v4().to_string(),
            store,
            executor,
            models,
            model_catalog: Vec::new(),
            shared_catalog: Arc::new(Mutex::new(Vec::new())),
            tools,
            shared_tools,
            validators,
            workers: HashMap::new(),
            waiting: HashMap::new(),
            deadlines: HashMap::new(),
            options: RuntimeOptions::default(),
            title_worker: None,
            title_tx,
            title_rx,
            progress_tx,
            progress_rx,
            run_cursor: 0,
            paused: false,
            selected_session,
            published_session_sequence: -1,
            worker_handle: None,
            shared_error: Arc::new(Mutex::new(None)),
            workers_dirty: false,
            cancel_checked_version: -1,
            cancel_checked_seq: -1,
            title_checked_version: -1,
            title_checked_seq: -1,
            error: None,
        };
        actor.refresh_models()?;
        Ok(actor)
    }

    pub(super) fn db_data_version(&self) -> anyhow::Result<i64> {
        Ok(self
            .store
            .db
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    fn set_error(&mut self, error: String) {
        if let Ok(mut guard) = self.shared_error.lock() {
            *guard = Some(error.clone());
        }
        self.error = Some(error);
    }

    pub(super) fn spawn_background<Fut>(&self, future: Fut) -> tokio::task::JoinHandle<()>
    where
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        if let Some(handle) = &self.worker_handle {
            handle.spawn(future)
        } else {
            tokio::spawn(future)
        }
    }

    fn handle_input(
        &mut self,
        input: Input,
        closing: &mut Option<Instant>,
        shutdown: &mut Vec<oneshot::Sender<anyhow::Result<()>>>,
        pending_commands: &mut std::collections::VecDeque<(Input, Instant)>,
    ) {
        match input {
            input @ Input::Activate(..) | input @ Input::Command(..) => {
                if closing.is_some() {
                    match input {
                        Input::Activate(_, _, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!("kernel is closing")));
                        }
                        Input::Command(_, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!("kernel is closing")));
                        }
                        _ => unreachable!(),
                    }
                } else if pending_commands.len() < 512 {
                    pending_commands.push_back((input, Instant::now()));
                } else {
                    match input {
                        Input::Activate(_, _, reply) => {
                            let _ =
                                reply.send(Err(anyhow::anyhow!("kernel command queue is full")));
                        }
                        Input::Command(_, reply) => {
                            let _ =
                                reply.send(Err(anyhow::anyhow!("kernel command queue is full")));
                        }
                        _ => unreachable!(),
                    }
                }
            }
            Input::RefreshModels(reply) => {
                let _ = reply.send(self.refresh_models());
            }
            Input::RefreshTools(reply) => {
                let _ = reply.send(self.refresh_tools());
            }
            Input::Catalog(reply) => {
                let _ = reply.send(Ok(self.model_catalog.clone()));
            }
            Input::Diagnosis(session, reply) => {
                let _ = reply.send(self.diagnosis(&session));
            }
            Input::Shutdown(reply) => {
                shutdown.retain(|reply| !reply.is_closed());
                let start = closing.get_or_insert_with(Instant::now);
                if start.elapsed() >= Duration::from_secs(5) {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        "kernel shutdown is still settling; session ownership retained"
                    )));
                } else if shutdown.len() < 128 {
                    shutdown.push(reply);
                } else {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        "kernel shutdown reply queue is full; shutdown continues"
                    )));
                }
            }
        }
    }

    async fn run(mut self, mut inputs: mpsc::Receiver<Input>) -> anyhow::Result<()> {
        let (done_tx, mut done_rx) = mpsc::channel::<Finished>(512);
        let mut tick = tokio::time::interval(Duration::from_millis(25));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_publish = Instant::now();
        let mut last_schedule = Instant::now();
        let mut schedule_needed = true;
        let mut schedule_data_version: i64 = 0;
        let mut closing: Option<Instant> = None;
        let mut shutdown: Vec<oneshot::Sender<anyhow::Result<()>>> = Vec::new();
        let mut inputs_open = true;
        let mut pending_commands = std::collections::VecDeque::new();
        let mut pending_results = std::collections::VecDeque::new();
        let mut pending_progress = std::collections::VecDeque::new();
        let mut pending_title = None;
        let mut next_retry = Instant::now();
        let mut command_replies = Vec::new();
        let mut activate_replies = Vec::new();
        loop {
            tokio::select! {
                input = inputs.recv(), if inputs_open => match input {
                    Some(input) => {
                        schedule_needed = true;
                        self.handle_input(input, &mut closing, &mut shutdown, &mut pending_commands);
                    }
                    None => {
                        inputs_open = false;
                        closing.get_or_insert_with(Instant::now);
                    }
                },
                Some(finished) = done_rx.recv() => {
                    if self.workers.contains_key(&finished.id) {
                        pending_results.push_back(finished);
                        schedule_needed = true;
                    }
                }
                Some(finished) = self.title_rx.recv() => {
                    pending_title = Some(finished);
                    schedule_needed = true;
                }
                Some(progress) = self.progress_rx.recv(), if pending_progress.len() < 512 => {
                    pending_progress.push_back(progress);
                }
                _ = tick.tick() => {}
            }
            if inputs_open {
                for _ in 0..64 {
                    match inputs.try_recv() {
                        Ok(input) => {
                            schedule_needed = true;
                            self.handle_input(
                                input,
                                &mut closing,
                                &mut shutdown,
                                &mut pending_commands,
                            );
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            inputs_open = false;
                            closing.get_or_insert_with(Instant::now);
                            break;
                        }
                    }
                }
            }
            for _ in 0..128 {
                let Ok(finished) = done_rx.try_recv() else {
                    break;
                };
                if self.workers.contains_key(&finished.id) {
                    pending_results.push_back(finished);
                    schedule_needed = true;
                }
            }
            if pending_title.is_none() {
                if let Ok(finished) = self.title_rx.try_recv() {
                    pending_title = Some(finished);
                }
            }
            while pending_progress.len() < 512 {
                let Ok(progress) = self.progress_rx.try_recv() else {
                    break;
                };
                pending_progress.push_back(progress);
            }
            if closing.is_some() {
                for (input, _) in pending_commands.drain(..) {
                    match input {
                        Input::Activate(_, _, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!("kernel is closing")));
                        }
                        Input::Command(_, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!("kernel is closing")));
                        }
                        _ => unreachable!(),
                    }
                }
            }
            if Instant::now() >= next_retry {
                let mut busy = false;
                while !busy {
                    let Some((input, since)) = pending_commands.pop_front() else {
                        break;
                    };
                    match input {
                        Input::Command(command, reply) => {
                            let result = if let Some(error) = &self.error {
                                Err(anyhow::anyhow!(
                                    "kernel halted after storage/runtime failure: {error}"
                                ))
                            } else {
                                self.accept_command(&command)
                            };
                            if result
                                .as_ref()
                                .err()
                                .is_some_and(crate::kernel::ownership::busy)
                                && since.elapsed() < Duration::from_secs(2)
                            {
                                pending_commands
                                    .push_front((Input::Command(command, reply), since));
                                busy = true;
                            } else if result.is_ok() {
                                command_replies.push((reply, result));
                            } else {
                                let _ = reply.send(result);
                            }
                        }
                        Input::Activate(session, bootstrap, reply) => {
                            let result = self.activate_session(session.clone(), bootstrap.clone());
                            if result
                                .as_ref()
                                .err()
                                .is_some_and(crate::kernel::ownership::busy)
                                && since.elapsed() < Duration::from_secs(2)
                            {
                                pending_commands.push_front((
                                    Input::Activate(session, bootstrap, reply),
                                    since,
                                ));
                                busy = true;
                            } else if result.is_ok() {
                                activate_replies.push((reply, result));
                            } else {
                                let _ = reply.send(result);
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                while let Some(finished) = pending_results.front() {
                    match self.finish_ref(finished) {
                        Ok(()) => {
                            let finished = pending_results.pop_front().unwrap();
                            if let Some(worker) = self.workers.remove(&finished.id) {
                                let _ = worker.task.await;
                            }
                        }
                        Err(error) if crate::kernel::ownership::busy(&error) => {
                            busy = true;
                            break;
                        }
                        Err(error) => {
                            self.set_error(format!("{error:#}"));
                            break;
                        }
                    }
                }
                if let Some(finished) = pending_title.as_ref() {
                    match self.finish_title_ref(finished) {
                        Ok(()) => {
                            pending_title = None;
                        }
                        Err(error) if crate::kernel::ownership::busy(&error) => busy = true,
                        Err(error) => {
                            self.set_error(format!("{error:#}"));
                        }
                    }
                }
                if !busy && !pending_progress.is_empty() {
                    let batch: Vec<&ProgressUpdate> = pending_progress.iter().collect();
                    let result = self.store.ensure_owner().and_then(|()| {
                        crate::kernel::jobs::append_data_batch(&mut self.store.db, &batch)
                    });
                    if result
                        .as_ref()
                        .err()
                        .is_some_and(crate::kernel::ownership::busy)
                    {
                        busy = true;
                    } else {
                        let error_text = result.err().map(|error| format!("{error:#}"));
                        if let Some(error) = &error_text {
                            self.set_error(error.clone());
                        }
                        for progress in pending_progress.drain(..) {
                            let reply = match &error_text {
                                Some(error) => Err(anyhow::anyhow!("{error}")),
                                None => Ok(()),
                            };
                            let _ = progress.reply.send(reply);
                        }
                    }
                }
                if busy {
                    next_retry = Instant::now() + Duration::from_millis(25);
                }
            }
            let mut cancellations_settled = true;
            if let Err(error) = self.cancel_stopped(closing.is_some() || self.error.is_some()) {
                cancellations_settled = false;
                if !crate::kernel::ownership::busy(&error) {
                    self.set_error(format!("{error:#}"));
                }
            }
            if let Err(error) = self.cancel_titles(closing.is_some() || self.error.is_some()) {
                cancellations_settled = false;
                if !crate::kernel::ownership::busy(&error) {
                    self.set_error(format!("{error:#}"));
                }
            }
            if let Some(error) = &self.error {
                self.live.fail(error);
            }
            if last_publish.elapsed() >= Duration::from_millis(50) {
                if self.live.has_active() {
                    self.live.collect();
                }
                last_publish = Instant::now();
            }
            if let Err(error) = self.publish_live() {
                if !crate::kernel::ownership::busy(&error) {
                    let msg = format!("{error:#}");
                    self.set_error(msg.clone());
                    self.live.fail(&msg);
                }
            }
            if let Some(start) = closing {
                if cancellations_settled
                    && self.workers.is_empty()
                    && self.title_worker.is_none()
                    && pending_results.is_empty()
                    && pending_progress.is_empty()
                    && pending_title.is_none()
                {
                    break;
                }
                if start.elapsed() >= Duration::from_secs(5) {
                    for reply in shutdown.drain(..) {
                        let _ = reply.send(Err(anyhow::anyhow!(
                            "kernel shutdown is still settling; session ownership retained"
                        )));
                    }
                }
            } else if !self.paused && self.error.is_none() {
                let now = Instant::now();
                let deadline_due = self.deadlines.values().any(|deadline| *deadline <= now)
                    || self
                        .waiting
                        .values()
                        .any(|(since, notified)| !notified && since.elapsed() >= WAIT_NOTICE_AFTER);
                let data_version = self.db_data_version().unwrap_or(schedule_data_version);
                if schedule_needed
                    || deadline_due
                    || data_version != schedule_data_version
                    || last_schedule.elapsed() >= Duration::from_millis(200)
                {
                    schedule_needed = false;
                    let mut failed_busy = false;
                    for _ in 0..4 {
                        let before_seq = self
                            .selected_session
                            .as_ref()
                            .and_then(|s| {
                                crate::kernel::ownership::sequence(&self.store.db, s).ok()
                            })
                            .unwrap_or(0);
                        let before_workers = self.workers.len();
                        match self.schedule(&done_tx) {
                            Ok(()) => {
                                let after_seq = self
                                    .selected_session
                                    .as_ref()
                                    .and_then(|s| {
                                        crate::kernel::ownership::sequence(&self.store.db, s).ok()
                                    })
                                    .unwrap_or(before_seq);
                                if after_seq == before_seq && self.workers.len() == before_workers {
                                    break;
                                }
                            }
                            Err(error) if crate::kernel::ownership::busy(&error) => {
                                failed_busy = true;
                                break;
                            }
                            Err(error) => {
                                self.set_error(format!("{error:#}"));
                                break;
                            }
                        }
                    }
                    if self.error.is_none() && !failed_busy {
                        if let Err(error) = self.schedule_title() {
                            if crate::kernel::ownership::busy(&error) {
                                failed_busy = true;
                            } else {
                                self.set_error(format!("{error:#}"));
                            }
                        }
                    }
                    if failed_busy {
                        schedule_needed = true;
                    }
                    schedule_data_version = self.db_data_version().unwrap_or(schedule_data_version);
                    last_schedule = Instant::now();
                }
                if !command_replies.is_empty() || !activate_replies.is_empty() {
                    if let Err(error) = self.publish_live() {
                        if !crate::kernel::ownership::busy(&error) {
                            let msg = format!("{error:#}");
                            self.set_error(msg.clone());
                            self.live.fail(&msg);
                        }
                    }
                }
            }
            for (reply, result) in command_replies.drain(..) {
                let _ = reply.send(result);
            }
            for (reply, result) in activate_replies.drain(..) {
                let _ = reply.send(result);
            }
        }
        for (reply, result) in command_replies.drain(..) {
            let _ = reply.send(result);
        }
        for (reply, result) in activate_replies.drain(..) {
            let _ = reply.send(result);
        }
        let mut publish_attempts = 0;
        loop {
            match self.publish_live() {
                Err(error) if crate::kernel::ownership::busy(&error) && publish_attempts < 20 => {
                    publish_attempts += 1;
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                result => {
                    result?;
                    break;
                }
            }
        }
        // Reopening distinguishes unfinished dispatch from committed outcomes.
        drop(self.store);
        for reply in shutdown {
            let _ = reply.send(Ok(()));
        }
        Ok(())
    }

    fn publish_live(&mut self) -> anyhow::Result<()> {
        let sequence = if let Some(session) = self.selected_session.as_ref() {
            let scoped = crate::kernel::ownership::sequence(&self.store.db, session)?;
            if scoped != self.published_session_sequence {
                self.published_session_sequence = scoped;
                durable_sequence(&self.store.db)?
            } else {
                self.live.subscribe().borrow().sequence
            }
        } else {
            self.live.subscribe().borrow().sequence
        };
        self.live.publish(sequence);
        Ok(())
    }

    fn cancel_stopped(&mut self, all: bool) -> anyhow::Result<()> {
        if all {
            for (id, worker) in &mut self.workers {
                self.live.stop(id);
                worker.cancelled_at.get_or_insert_with(Instant::now);
                let _ = worker.cancel.send(true);
            }
        }
        let Some(session) = self.selected_session.clone() else {
            return Ok(());
        };
        if !all && self.workers.is_empty() {
            return Ok(());
        }
        let data_version = self.db_data_version()?;
        let session_seq = crate::kernel::ownership::sequence(&self.store.db, &session)?;
        let need_db_check = all
            || self.workers_dirty
            || data_version != self.cancel_checked_version
            || session_seq != self.cancel_checked_seq;
        let mut expired = Vec::new();
        if need_db_check {
            self.store.ensure_owner()?;
            ensure!(
                self.store.claim.as_ref().map(|owner| owner.session()) == Some(&session),
                "selected session is not owned"
            );
            if all {
                // Agent groups and background turns resume after a restart; only
                // shell processes end with this process.
                self.store.db.execute(
                    "UPDATE jobs SET state='stopping' WHERE state IN ('queued','running') AND session=?1 AND kind='shell'",
                    [&session],
                )?;
            }
            if !self.workers.is_empty() {
                let worker_ids: Vec<&str> = self.workers.keys().map(|id| id.0.as_str()).collect();
                let placeholders = vec!["?"; worker_ids.len()].join(",");
                let mut op_active: HashMap<OperationId, bool> =
                    HashMap::with_capacity(worker_ids.len());
                {
                    let sql = format!(
                        "SELECT o.id, r.state='active' AND o.epoch=c.epoch AND (o.profile_revision=t.profile_revision OR o.name='compact') AND NOT (o.kind='model' AND o.name='model' AND EXISTS(SELECT 1 FROM submissions s WHERE s.thread=o.thread AND s.state='queued' AND s.source='steering' AND (s.owner_run IS NULL OR s.owner_run=o.run))) FROM operations o JOIN runs r ON r.id=o.run JOIN contexts c ON c.thread=o.thread JOIN threads t ON t.id=o.thread WHERE o.id IN ({placeholders})"
                    );
                    let mut stmt = self.store.db.prepare(&sql)?;
                    let rows = stmt
                        .query_map(rusqlite::params_from_iter(worker_ids.iter()), |r| {
                            Ok((OperationId(r.get(0)?), r.get::<_, bool>(1)?))
                        })?;
                    for row in rows {
                        let (id, active) = row?;
                        op_active.insert(id, active);
                    }
                }
                let mut job_active: HashMap<OperationId, bool> = HashMap::new();
                {
                    let sql = format!(
                        "SELECT j.operation, j.state='running' AND j.epoch=c.epoch FROM jobs j JOIN contexts c ON c.thread=j.thread WHERE j.operation IN ({placeholders}) AND j.kind='shell' AND j.background=1"
                    );
                    let mut stmt = self.store.db.prepare(&sql)?;
                    let rows = stmt
                        .query_map(rusqlite::params_from_iter(worker_ids.iter()), |r| {
                            Ok((OperationId(r.get(0)?), r.get::<_, bool>(1)?))
                        })?;
                    for row in rows {
                        let (id, active) = row?;
                        job_active.insert(id, active);
                    }
                }
                for (id, worker) in &mut self.workers {
                    let active = op_active.get(id).copied().unwrap_or(false);
                    if all || !job_active.get(id).copied().unwrap_or(active) {
                        self.live.stop(id);
                        worker.cancelled_at.get_or_insert_with(Instant::now);
                        let _ = worker.cancel.send(true);
                    }
                }
            }
            self.workers_dirty = false;
            self.cancel_checked_version = data_version;
            self.cancel_checked_seq = session_seq;
        }
        for (id, worker) in &self.workers {
            if worker.task.is_finished() {
                continue;
            }
            if worker
                .cancelled_at
                .is_some_and(|at| at.elapsed() > Duration::from_secs(5))
            {
                expired.push(id.clone());
            }
        }
        for id in expired {
            self.finish_ref(&Finished {
                id: id.clone(),
                result: Err(anyhow::anyhow!("worker did not settle after cancellation")),
            })?;
            if let Some(worker) = self.workers.remove(&id) {
                worker.task.abort();
            }
        }
        Ok(())
    }

    fn schedule(&mut self, done: &mpsc::Sender<Finished>) -> anyhow::Result<()> {
        if self.selected_session.is_none() {
            return Ok(());
        }
        self.store.ensure_owner()?;
        ensure!(
            self.store.claim.as_ref().map(|owner| owner.session())
                == self.selected_session.as_ref(),
            "selected session is not owned"
        );
        let Some(session) = self.selected_session.as_ref() else {
            return Ok(());
        };
        let runnable: bool = self
            .store
            .db
            .prepare_cached(RUNNABLE_SQL)?
            .query_row([session], |r| r.get(0))?;
        if !runnable {
            return Ok(());
        }
        let needs_housekeeping: bool = self.store.db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM task_groups g CROSS JOIN operations o ON o.id=g.operation CROSS JOIN threads t ON t.id=o.thread WHERE g.state='running' AND t.session=?1 AND (NOT EXISTS(SELECT 1 FROM agents a WHERE a.operation=g.operation AND a.state IN ('queued','running')) OR (g.job IS NOT NULL AND EXISTS(SELECT 1 FROM jobs j WHERE j.id=g.job AND j.state='stopping')))) OR EXISTS(SELECT 1 FROM submissions s JOIN threads t ON t.id=s.thread WHERE t.session=?1 AND t.held=0 AND s.state='queued' AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.thread=t.id AND o.state='unknown') AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state IN ('active','interrupted','stopping')))"
        )?.query_row([session], |r| r.get(0))?;
        if needs_housekeeping {
            let tx = self
                .store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            crate::kernel::delegation::advance_groups(&tx, session)?;
            let ready: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached("SELECT t.id,s.id FROM threads t JOIN submissions s ON s.rowid=(SELECT MIN(x.rowid) FROM submissions x WHERE x.thread=t.id AND x.state='queued') WHERE t.held=0 AND (?1 IS NOT NULL AND t.session=?1) AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.thread=t.id AND o.state='unknown') AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state IN ('active','interrupted','stopping')) ORDER BY s.rowid LIMIT 256")?;
                let rows = stmt.query_map([self.selected_session.as_ref()], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
                rows.collect::<Result<_, _>>()?
            };
            for (thread, submission) in ready {
                let run = RunId::new();
                let thread = ThreadId(thread);
                tx.execute(
                    "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'active')",
                    params![run, thread],
                )?;
                tx.execute("UPDATE submissions SET state='queued',owner_run=?1 WHERE thread=?2 AND state='retained' AND source='coordination' AND EXISTS(SELECT 1 FROM submissions WHERE id=?3 AND source='human')", params![run,thread,submission])?;
                consume(&tx, &CommandId(submission), &run)?;
                tx.execute(
                    "UPDATE agents SET state='running',reported=0,outcome=NULL WHERE thread=?1",
                    [&thread],
                )?;
                change(&tx, Some(&thread), "run_started", &run.0)?;
            }
            tx.commit()?;
        }
        let runs: Vec<(i64, String, String)> = {
            let mut stmt = self.store.db.prepare_cached("SELECT ordinal,id,thread FROM runs WHERE state IN ('active','stopping') AND ordinal>?1 AND (?2 IS NOT NULL AND thread IN (SELECT id FROM threads WHERE session=?2)) ORDER BY ordinal LIMIT 512")?;
            let rows = stmt.query_map(params![self.run_cursor, self.selected_session], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        if runs.is_empty() {
            self.run_cursor = 0;
        }
        for (ordinal, run, thread) in runs {
            self.run_cursor = ordinal;
            let run = RunId(run);
            let thread = ThreadId(thread);
            let state: String = self
                .store
                .db
                .prepare_cached("SELECT state FROM runs WHERE id=?1")?
                .query_row([&run], |row| row.get(0))?;
            if !matches!(state.as_str(), "active" | "stopping") {
                continue;
            }
            if state == "stopping" {
                let running:i64=self.store.db.query_row("SELECT COUNT(*) FROM operations WHERE run=?1 AND state IN ('started','preparing')",[&run],|r|r.get(0))?;
                if running == 0 && !crate::kernel::lifecycle::pending(&self.store.db, &run)? {
                    let tx = self
                        .store
                        .db
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    let pending: Vec<(String, String, String, String)> = {
                        let mut stmt=tx.prepare("SELECT id,name,state,input FROM operations WHERE run=?1 AND kind='tool' AND state IN ('pending','ready','approval','waiting')")?;
                        let rows = stmt.query_map([&run], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                        })?;
                        rows.collect::<Result<_, _>>()?
                    };
                    for (id, name, state, input) in pending {
                        let id = OperationId(id);
                        self.deadlines.remove(&id);
                        self.waiting.remove(&id);
                        let collected = if state == "waiting" {
                            let input: Value = serde_json::from_str(&input)?;
                            crate::kernel::delegation::result_on_stop(&tx, &id, &name, &input)?
                        } else {
                            None
                        };
                        if let Some(text) = collected {
                            finish_delegation(&tx, &id, &name, &text)?;
                        } else {
                            finish_tool_entry(&tx, &id, "Cancelled before execution.", true)?;
                            tx.execute(
                                "UPDATE operations SET state='cancelled',prepared=NULL WHERE id=?1",
                                [id],
                            )?;
                        }
                    }
                    tx.execute("UPDATE decisions SET state='cancelled' WHERE operation IN (SELECT id FROM operations WHERE run=?1)",[&run])?;
                    tx.execute("UPDATE operations SET state='cancelled',prepared=NULL WHERE run=?1 AND kind='model' AND state='waiting'", [&run])?;
                    let failure: Option<String> =
                        tx.query_row("SELECT failure FROM runs WHERE id=?1", [&run], |r| r.get(0))?;
                    let child: bool = tx.query_row(
                        "SELECT parent_run IS NOT NULL FROM threads WHERE id=?1",
                        [&thread],
                        |r| r.get(0),
                    )?;
                    let stopped = if !child {
                        "Stopped before finishing; its context is kept."
                    } else if crate::kernel::lifecycle::stopped_by_user(&tx, &thread)? {
                        "Stopped by the user before finishing; its context is kept. Only the user can resume it."
                    } else {
                        "Stopped before finishing; its context is kept. A message from its parent resumes it."
                    };
                    settle_run(
                        &tx,
                        &run,
                        if failure.is_some() {
                            "failed"
                        } else {
                            "cancelled"
                        },
                        failure.as_deref().unwrap_or(stopped),
                    )?;
                    tx.commit()?;
                }
                continue;
            }
            if self.workers.len() >= MAX_ACTIVE_WORKERS {
                break;
            }
            match self.scheduled_step(&run)? {
                Some(scheduling::ScheduledStep::Busy) => continue,
                Some(scheduling::ScheduledStep::Ready(op)) => {
                    let op = *op;
                    if op.kind == "model" && op.state == "waiting" {
                        let has_uncollected: bool = self.store.db.prepare_cached(
                            "SELECT EXISTS(SELECT 1 FROM agents a JOIN threads t ON t.id=a.thread WHERE t.parent_run=?1 AND a.reported=0 AND a.state NOT IN ('queued','running'))",
                        )?.query_row([&run], |r| r.get(0))?;
                        if !has_uncollected
                            && crate::kernel::lifecycle::pending(&self.store.db, &run)?
                            && !crate::kernel::lifecycle::guidance(&self.store.db, &run)?
                            && !crate::kernel::lifecycle::blocked(&self.store.db, &run)?
                        {
                            continue;
                        }
                        let tx = self
                            .store
                            .db
                            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                        crate::kernel::lifecycle::collect(&tx, &run)?;
                        if !crate::kernel::lifecycle::guidance(&tx, &run)?
                            && crate::kernel::lifecycle::blocked(&tx, &run)?
                        {
                            if crate::kernel::lifecycle::notify_interrupted_children(
                                &tx, &run, &thread,
                            )? {
                                tx.execute(
                                    "UPDATE operations SET state='done',prepared=NULL WHERE id=?1",
                                    [&op.id],
                                )?;
                                change(&tx, Some(&thread), "operation_updated", &op.id.0)?;
                                tx.commit()?;
                                continue;
                            }
                            crate::kernel::lifecycle::hold_join(&tx, &run, &thread)?;
                            tx.commit()?;
                            continue;
                        }
                        if crate::kernel::lifecycle::pending(&tx, &run)?
                            && !crate::kernel::lifecycle::guidance(&tx, &run)?
                        {
                            tx.commit()?;
                            continue;
                        }
                        tx.execute(
                            "UPDATE operations SET state='done',prepared=NULL WHERE id=?1",
                            [&op.id],
                        )?;
                        change(&tx, Some(&thread), "operation_updated", &op.id.0)?;
                        tx.commit()?;
                    } else if op.kind == "tool" {
                        let (operation, owner) = (op.id.clone(), op.thread.clone());
                        if let Err(error) = self.dispatch_tool(op, done) {
                            self.fail_dispatch(&operation, &owner, contained(error)?)?;
                        }
                    }
                }
                None => {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                        .min(i64::MAX as u128) as i64;
                    let retry_at: i64 = self
                        .store
                        .db
                        .prepare_cached("SELECT retry_at FROM runs WHERE id=?1")?
                        .query_row([&run], |r| r.get(0))?;
                    if retry_at > now {
                        continue;
                    }
                    let configured: String = self
                        .store
                        .db
                        .prepare_cached(
                            "SELECT json_extract(profile,'$.model') FROM threads WHERE id=?1",
                        )?
                        .query_row([&thread], |r| r.get(0))?;
                    if !self.models.iter().any(|model| model.id == configured) {
                        let tx = self
                            .store
                            .db
                            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                        tx.execute("UPDATE threads SET held=1 WHERE id=?1", [&thread])?;
                        crate::kernel::lifecycle::fail(&tx, &run, "Configured model is unavailable; load or select a model before resuming this thread.")?;
                        tx.commit()?;
                        continue;
                    }
                    if let Err(error) = self.request(&run, &thread, done) {
                        let text = format!("Turn stopped: {:#}", contained(error)?);
                        let tx = self
                            .store
                            .db
                            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                        model_runtime::fail_turn(&tx, &run, &thread, &text)?;
                        tx.commit()?;
                    }
                }
            }
        }
        Ok(())
    }

    fn fail_dispatch(
        &mut self,
        operation: &OperationId,
        thread: &ThreadId,
        error: anyhow::Error,
    ) -> anyhow::Result<()> {
        self.waiting.remove(operation);
        let text = format!("Tool dispatch failed; nothing executed: {error:#}");
        let tx = self
            .store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE operations SET state='failed',prepared=NULL WHERE id=?1 AND state IN ('pending','ready','approval','waiting')", [operation])? == 1 {
            finish_tool_entry(&tx, operation, &text, true)?;
            change(&tx, Some(thread), "tool_failed", &operation.0)?;
        }
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    fn next_operation(&self, run: &RunId) -> anyhow::Result<Option<Op>> {
        self.scheduled_operation(run)
    }

    fn dispatch_tool(&mut self, op: Op, done: &mpsc::Sender<Finished>) -> anyhow::Result<()> {
        let Some(_descriptor) = self.tools.get(&op.name) else {
            return self.fail_tool(&op, "Unknown tool; nothing executed.");
        };
        // A waiting call was validated when it first ran; checking it again
        // against a newer schema would fail work that is already under way.
        if op.state != "waiting" {
            if let Err(error) = self.validators[&op.name].validate(&op.input) {
                return self.fail_tool(&op, &format!("Invalid tool input: {error}"));
            }
        }
        let (profile, session_root, cwd): (String, String, Option<String>) = self.store.db.query_row(
            "SELECT t.profile,s.workspace,t.cwd FROM threads t JOIN sessions s ON s.id=t.session WHERE t.id=?1",
            [&op.thread],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if let Some(path) = &cwd {
            if let Err(error) = crate::kernel::delegation::validate_worktree(&session_root, path) {
                return self.fail_tool(&op, &error.to_string());
            }
        }
        let workspace = cwd.unwrap_or(session_root);
        let profile: Profile = decode(profile)?;
        if !crate::kernel::delegation::Scope::load(&self.store.db, &op.thread)?.allows(&op.name) {
            return self.fail_tool(
                &op,
                "Tool is unavailable to this agent role; nothing executed.",
            );
        }
        let (policy, revision) = policy_for(&self.store.db, &op.thread)?;
        let permissions = crate::kernel::policy::permissions(&self.store.db, &op.thread)?;
        let capabilities = crate::kernel::policy::internal_capabilities(&op.name)
            .unwrap_or_else(|| self.executor.tool_capabilities(&op.name));
        let decision = crate::kernel::policy::evaluate_with_fallback(
            &policy,
            &permissions,
            &profile,
            crate::kernel::policy::ToolRequest {
                name: &op.name,
                input: &op.input,
                workspace: &workspace,
            },
            &capabilities,
            Some(RuleDecision::Allow),
        );
        if decision == RuleDecision::Deny {
            return self.fail_tool(
                &op,
                "Explicit denial or capability restriction; no further work authorized.",
            );
        }
        if matches!(
            op.name.as_str(),
            "launch_agent"
                | "send_message"
                | "read_history"
                | "search_conversation"
                | "read_conversation"
                | "wait_agent"
                | "read_agent"
                | "wait_message"
                | "ask_user"
                | "enter_plan"
                | "exit_plan"
                | "todo_write"
                | "job_status"
                | "job_output"
                | "task"
                | "explore"
                | "spawn_agent"
                | "list_agents"
                | "stop_agent"
        ) {
            if !self.authorize_control(&op, &workspace, revision, decision)? {
                return Ok(());
            }
            return self.control(op, profile);
        }
        let invocation = Invocation {
            operation_id: op.id.clone(),
            run_id: op.run.clone(),
            thread_id: op.thread.clone(),
            workspace,
            name: op.name.clone(),
            input: op.input.clone(),
        };
        if op.state == "pending" {
            let tx = self
                .store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE operations SET state='preparing',policy_revision=?1,profile_revision=(SELECT profile_revision FROM threads WHERE id=operations.thread) WHERE id=?2",
                params![revision, op.id],
            )?;
            change(&tx, Some(&op.thread), "tool_preparing", &op.id.0)?;
            tx.commit()?;
            let executor = self.executor.clone();
            self.spawn(op.id, done.clone(), move |cancel| async move {
                let prepared = executor
                    .prepare_with_cancel(invocation.clone(), cancel)
                    .await?;
                ensure!(
                    encode(&prepared.invocation)? == encode(&invocation)?,
                    "adapter changed the invocation during preparation"
                );
                Ok(Output::Prepared(Box::new(prepared)))
            });
        } else if op.state == "ready" {
            if revision != op.revision {
                let tx = self
                    .store
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                tx.execute(
                    "UPDATE operations SET state='pending',prepared=NULL WHERE id=?1",
                    [&op.id],
                )?;
                change(&tx, Some(&op.thread), "operation_updated", &op.id.0)?;
                tx.commit()?;
                return Ok(());
            }
            let prepared: PreparedTool =
                decode(op.prepared.clone().context("prepared invocation missing")?)?;
            if prepared.invocation.workspace != invocation.workspace {
                return self.fail_tool(&op, "Prepared tool belongs to a different worktree.");
            }
            let capabilities = match self.executor.prepared_capabilities(&prepared) {
                Ok(caps) => caps,
                Err(error) => {
                    return self.fail_tool(
                        &op,
                        &format!("Prepared capability validation failed: {error:#}"),
                    )
                }
            };
            let (decision, requirements, _) = match self.prepared_authorization(
                &profile,
                &policy,
                &permissions,
                &prepared,
                &capabilities,
            ) {
                Ok(value) => value,
                Err(error) => {
                    return self
                        .fail_tool(&op, &format!("Prepared authorization failed: {error:#}"))
                }
            };
            if decision == RuleDecision::Deny {
                return self.fail_tool(&op, "Prepared capability is denied by the current policy.");
            }
            let retained: String = self.store.db.query_row(
                "SELECT authorizations FROM operations WHERE id=?1",
                [&op.id],
                |r| r.get(0),
            )?;
            if retained != encode(&requirements)? {
                return self.fail_tool(
                    &op,
                    "Prepared authorization targets changed; nothing executed.",
                );
            }
            let approved: bool = self.store.db.query_row("SELECT EXISTS(SELECT 1 FROM decisions WHERE operation=?1 AND revision=?2 AND state='approved')", params![op.id, revision], |r| r.get(0))?;
            if decision != RuleDecision::Allow && !approved {
                self.waiting.remove(&op.id);
                let tx = self
                    .store
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                tx.execute(
                    "UPDATE operations SET state='pending',prepared=NULL WHERE id=?1",
                    [&op.id],
                )?;
                change(&tx, Some(&op.thread), "authorization_changed", &op.id.0)?;
                tx.commit()?;
                return Ok(());
            }
            let writes = capabilities.mutates_workspace
                || capabilities.executes_process
                || requirements.iter().any(|requirement| {
                    matches!(
                        requirement,
                        PreparedAuthorizationRequirement::EditFile { .. }
                    )
                });
            let resources = crate::kernel::effect_claims::resources(&prepared, &requirements)?;
            let claim = self
                .store
                .claim
                .as_ref()
                .context("runtime has no claimed session")?;
            let tx = self
                .store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if scheduling::execution_blocked(
                &tx,
                &op.id,
                &prepared.invocation.workspace,
                writes,
                claim.session(),
            )? || !crate::kernel::effect_claims::claim(
                &tx,
                &op.id,
                claim.session(),
                &claim.generation,
                &resources,
                writes,
            )? {
                drop(tx);
                return self.note_waiting(&op);
            }
            if self
                .waiting
                .remove(&op.id)
                .is_some_and(|(_, noticed)| noticed)
            {
                tx.execute(
                    "DELETE FROM entries WHERE kind='notice' AND operation=?1",
                    [&op.id],
                )?;
            }
            let background =
                op.name == "bash" && op.input["run_in_background"].as_bool() == Some(true);
            if background {
                let result = crate::kernel::jobs::start_shell(&tx, &prepared);
                match result {
                    Ok(_) => tx.commit()?,
                    Err(error) => {
                        drop(tx);
                        return self.fail_tool(&op, &format!("{error:#}"));
                    }
                }
                let executor = self.executor.clone();
                let progress = ToolProgress {
                    operation: op.id.clone(),
                    tx: self.progress_tx.clone(),
                };
                self.spawn(op.id, done.clone(), move |cancel| async move {
                    let outcome = executor
                        .execute_with_progress(prepared.clone(), cancel, progress)
                        .await?;
                    let display = executor.display_text(&prepared, &outcome).unwrap_or(None);
                    Ok(Output::Tool(outcome, display))
                });
                return Ok(());
            }
            tx.execute(
                "UPDATE operations SET state='started' WHERE id=?1",
                [&op.id],
            )?;
            let shell = op.name == "bash";
            if shell {
                crate::kernel::jobs::track_foreground(&tx, &prepared)?;
            }
            change(&tx, Some(&op.thread), "tool_started", &op.id.0)?;
            tx.commit()?;
            let executor = self.executor.clone();
            let progress = ToolProgress {
                operation: op.id.clone(),
                tx: self.progress_tx.clone(),
            };
            self.spawn(op.id, done.clone(), move |cancel| async move {
                let outcome = if shell {
                    executor
                        .execute_with_progress(prepared.clone(), cancel, progress)
                        .await?
                } else {
                    executor.execute(prepared.clone(), cancel).await?
                };
                let display = executor.display_text(&prepared, &outcome).unwrap_or(None);
                Ok(Output::Tool(outcome, display))
            });
        }
        Ok(())
    }

    fn spawn<F, Fut>(&mut self, id: OperationId, done: mpsc::Sender<Finished>, f: F)
    where
        F: FnOnce(watch::Receiver<bool>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = anyhow::Result<Output>> + Send + 'static,
    {
        let (cancel, signal) = watch::channel(false);
        let worker_id = id.clone();
        let task = self.spawn_background(async move {
            let result = std::panic::AssertUnwindSafe(f(signal))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    Err(anyhow::anyhow!(
                        "executor panicked; external effects may be uncertain"
                    ))
                });
            let _ = done
                .send(Finished {
                    id: worker_id,
                    result,
                })
                .await;
        });
        self.workers_dirty = true;
        self.workers.insert(
            id,
            Worker {
                cancel,
                task,
                cancelled_at: None,
            },
        );
    }

    /// Blocked tool calls retry every tick; a lasting wait gets one notice so it never looks hung.
    fn note_waiting(&mut self, op: &Op) -> anyhow::Result<()> {
        let (since, noticed) = *self
            .waiting
            .entry(op.id.clone())
            .or_insert((Instant::now(), false));
        if noticed || since.elapsed() < WAIT_NOTICE_AFTER {
            return Ok(());
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let blocker: Option<String> = tx.query_row("SELECT o.name FROM operations o JOIN threads t ON t.id=o.thread JOIN sessions s ON s.id=t.session WHERE o.kind='tool' AND o.state='started' AND o.id!=?1 AND COALESCE(t.cwd,s.workspace)=(SELECT COALESCE(t2.cwd,s2.workspace) FROM threads t2 JOIN sessions s2 ON s2.id=t2.session WHERE t2.id=?2) ORDER BY o.rowid LIMIT 1", params![op.id, op.thread], |r| r.get(0)).optional()?;
        let text = match blocker {
            Some(name) => format!(
                "{} is waiting for a running {name} call in this workspace to finish.",
                op.name
            ),
            None => format!("{} is waiting for an earlier tool call to finish.", op.name),
        };
        entry(
            &tx,
            &op.thread,
            "notice",
            &text,
            EntryData {
                operation: Some(&op.id),
                ..Default::default()
            },
        )?;
        change(&tx, Some(&op.thread), "operation_updated", &op.id.0)?;
        tx.commit()?;
        self.waiting.insert(op.id.clone(), (since, true));
        Ok(())
    }

    fn fail_tool(&mut self, op: &Op, text: &str) -> anyhow::Result<()> {
        let had_notice = self
            .waiting
            .remove(&op.id)
            .is_some_and(|(_, noticed)| noticed);
        let tx = self
            .store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if had_notice {
            tx.execute(
                "DELETE FROM entries WHERE kind='notice' AND operation=?1",
                [&op.id],
            )?;
        }
        finish_tool_entry(&tx, &op.id, text, true)?;
        tx.execute(
            "UPDATE operations SET state='failed',prepared=NULL WHERE id=?1",
            [&op.id],
        )?;
        change(&tx, Some(&op.thread), "tool_failed", &op.id.0)?;
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    fn finish(&mut self, finished: Finished) -> anyhow::Result<()> {
        self.finish_ref(&finished)
    }

    fn finish_ref(&mut self, finished: &Finished) -> anyhow::Result<()> {
        self.store.ensure_owner()?;
        let session = self.store.db.query_row(
            "SELECT t.session FROM operations o JOIN threads t ON t.id=o.thread WHERE o.id=?1",
            [&finished.id],
            |r| r.get::<_, String>(0),
        )?;
        ensure!(
            self.store
                .claim
                .as_ref()
                .is_some_and(|owner| owner.session().0 == session),
            "completion targets an unowned session"
        );
        let original_failure = finished
            .result
            .as_ref()
            .err()
            .map(|error| self.executor.classify_error(error));
        let result = finished
            .result
            .as_ref()
            .map(Clone::clone)
            .map_err(|error| anyhow::anyhow!("{error:#}"));
        let shell: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE operation=?1 AND kind='shell' AND background=1)",
            [&finished.id],
            |r| r.get(0),
        )?;
        if shell {
            let tx = self
                .store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            crate::kernel::jobs::finish_shell(
                &tx,
                &finished.id,
                result.and_then(|output| match output {
                    Output::Tool(outcome, display) => Ok((outcome, display)),
                    _ => anyhow::bail!("invalid job completion"),
                }),
            )?;
            tx.commit()?;
            return Ok(());
        }
        let opid = &finished.id;
        let (run, thread, kind, state, name, revision): (
            String,
            String,
            String,
            String,
            String,
            i64,
        ) = self.store.db.query_row(
            "SELECT run,thread,kind,state,name,policy_revision FROM operations WHERE id=?1",
            [opid],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?;
        if !matches!(state.as_str(), "preparing" | "started") {
            return Ok(());
        }
        let run = RunId(run);
        let thread = ThreadId(thread);
        let active: bool = self.store.db.query_row(
            "SELECT r.state='active' AND o.epoch=c.epoch AND (o.profile_revision=t.profile_revision OR o.name='compact') AND NOT (o.kind='model' AND o.name='model' AND EXISTS(SELECT 1 FROM submissions s WHERE s.thread=o.thread AND s.state='queued' AND s.source='steering' AND (s.owner_run IS NULL OR s.owner_run=o.run))) FROM operations o JOIN runs r ON r.id=o.run JOIN contexts c ON c.thread=o.thread JOIN threads t ON t.id=o.thread WHERE o.id=?1",
            [opid],
            |r| r.get(0),
        )?;
        let active = active && self.error.is_none();
        let mut prepared_caps = None;
        let mut prepared_decision = None;
        let mut prepared_requirements = Vec::new();
        let mut prepared_target = None;
        let mut prepared_shell = None;
        let result = result.and_then(|output| {
            if let Output::Context(system) = &output {
                ensure!(
                    system.len() <= MAX_ARTIFACT / 2,
                    "system context exceeds bounded request retention"
                );
            }
            if let Output::Prepared(prepared) = &output {
                ensure!(
                    encode(prepared)?.len() <= 64 * 1024 * 1024,
                    "prepared tool exceeds 64 MiB retention"
                );
                let caps = self.executor.prepared_capabilities(prepared)?;
                let profile: Profile = decode(self.store.db.query_row(
                    "SELECT profile FROM threads WHERE id=?1",
                    [&thread],
                    |r| r.get(0),
                )?)?;
                let (policy, _) = policy_for(&self.store.db, &thread)?;
                let permissions = crate::kernel::policy::permissions(&self.store.db, &thread)?;
                let (decision, requirements, target) =
                    self.prepared_authorization(&profile, &policy, &permissions, prepared, &caps)?;
                prepared_decision = Some(decision);
                prepared_requirements = requirements;
                prepared_target = target;
                prepared_shell = self.executor.prepared_shell_command(prepared)?;
                prepared_caps = Some(caps);
            }
            if let Output::Model(completion) = &output {
                ensure!(
                    encode(&completion.message)?.len() <= MAX_ARTIFACT,
                    "provider response exceeds the retention limit"
                );
                let mut seen = std::collections::HashSet::new();
                for block in &completion.message.content {
                    if let ContentBlock::ToolUse { id, .. } = block {
                        ensure!(
                            !id.is_empty() && seen.insert(id),
                            "provider returned duplicate/empty tool IDs"
                        );
                        ensure!(seen.len() <= 32, "provider returned too many tool calls");
                    }
                }
            }
            Ok(output)
        });
        // Cancelling a turn that continues (stale fence, shutdown) is internal, not a failure;
        // a user stop still reports the interrupted request.
        let cancelled = self
            .workers
            .get(opid)
            .is_some_and(|worker| worker.cancelled_at.is_some())
            && self.store.db.query_row(
                "SELECT state='active' FROM runs WHERE id=?1",
                [&run],
                |r| r.get::<_, bool>(0),
            )?;
        let mut live_error = self.error.clone().or_else(|| match &result {
            Err(_) if cancelled => None,
            Err(error) => Some(format!("{error:#}")),
            Ok(Output::Model(completion))
                if matches!(completion.stop_reason, StopReason::MaxTokens)
                    || completion.message.role != Role::Assistant =>
            {
                Some("Incomplete provider answer".into())
            }
            _ => None,
        });
        let retry_kind = original_failure.or_else(|| {
            result
                .as_ref()
                .err()
                .map(|error| self.executor.classify_error(error))
        });
        let selected_model: String = self.store.db.query_row(
            "SELECT json_extract(profile,'$.model') FROM threads WHERE id=?1",
            [&thread],
            |r| r.get(0),
        )?;
        let max_output = self.model_capabilities(&selected_model).max_output_tokens;
        // A read-only tool that stopped midway changed nothing, so it simply failed.
        let read_only = kind == "tool" && self.independent_read(&name);
        let reasoning = match &result {
            Err(_) if kind == "model" && name == "model" => self.live.reasoning(opid),
            _ => None,
        };
        let first_output = if kind == "model" {
            self.live.first_output(opid)
        } else {
            None
        };
        let tx = self
            .store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        crate::kernel::jobs::clear_foreground(&tx, opid)?;
        if first_output.is_some() {
            tx.execute(
                "UPDATE operations SET first_output_at=?1 WHERE id=?2",
                params![first_output, opid],
            )?;
        }
        match result {
            Ok(Output::Context(system)) => {
                tx.execute(
                    "UPDATE operations SET state=?1,prepared=NULL WHERE id=?2",
                    params![if active { "done" } else { "cancelled" }, opid],
                )?;
                if active {
                    tx.execute("INSERT INTO model_context(thread,system,epoch,profile_revision) SELECT thread,?2,epoch,profile_revision FROM operations WHERE id=?1 ON CONFLICT(thread) DO UPDATE SET system=excluded.system,epoch=excluded.epoch,profile_revision=excluded.profile_revision",params![opid,system])?;
                }
            }
            Ok(Output::Prepared(prepared)) => {
                tx.execute(
                    "UPDATE operations SET effect_write=?2,authorizations=?3 WHERE id=?1",
                    params![
                        opid,
                        prepared_caps
                            .as_ref()
                            .is_some_and(|caps| caps.mutates_workspace || caps.executes_process)
                            || prepared_requirements.iter().any(|requirement| matches!(
                                requirement,
                                PreparedAuthorizationRequirement::EditFile { .. }
                            )),
                        encode(&prepared_requirements)?
                    ],
                )?;
                let (_policy, current) = policy_for(&tx, &thread)?;
                let steered: bool = active
                    && tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM submissions WHERE thread=?1 AND state='queued' AND source='steering' AND (owner_run IS NULL OR owner_run=?2))",
                        params![&thread, &run],
                        |r| r.get(0),
                    )?;
                if !active {
                    finish_tool_entry(&tx, opid, "Cancelled before execution.", true)?;
                    tx.execute(
                        "UPDATE operations SET state='cancelled',prepared=NULL WHERE id=?1",
                        [opid],
                    )?;
                } else if steered {
                    finish_tool_entry(
                        &tx,
                        opid,
                        "Not executed; new human input needs consideration before further tool calls.",
                        true,
                    )?;
                    tx.execute(
                        "UPDATE operations SET state='cancelled',prepared=NULL WHERE id=?1",
                        [opid],
                    )?;
                } else if revision != current {
                    tx.execute(
                        "UPDATE operations SET state='pending',prepared=NULL WHERE id=?1",
                        [opid],
                    )?;
                } else if prepared_decision == Some(RuleDecision::Deny) {
                    finish_tool_entry(
                        &tx,
                        opid,
                        "Prepared capability denied; nothing executed.",
                        true,
                    )?;
                    tx.execute(
                        "UPDATE operations SET state='failed',prepared=NULL WHERE id=?1",
                        [opid],
                    )?;
                } else {
                    let approval = prepared_decision != Some(RuleDecision::Allow);
                    tx.execute(
                        "UPDATE operations SET state=?1,prepared=?2 WHERE id=?3",
                        params![
                            if approval { "approval" } else { "ready" },
                            encode(&prepared)?,
                            opid
                        ],
                    )?;
                    if approval {
                        let ordinary = prepared_requirements.iter().all(|requirement| {
                            matches!(
                                requirement,
                                PreparedAuthorizationRequirement::ToolPath { .. }
                            )
                        }) && prepared_decision == Some(RuleDecision::Ask)
                            && prepared_caps.as_ref().is_some_and(|caps| {
                                !caps.external_access && !caps.requires_approval
                            });
                        let options = crate::kernel::approvals::choices_with_shell(
                            &prepared,
                            ordinary,
                            prepared_target.as_deref(),
                            prepared_shell.as_ref(),
                        );
                        tx.execute("INSERT INTO decisions(operation,revision,preview,state,options) VALUES(?1,?2,?3,'pending',?4) ON CONFLICT(operation) DO UPDATE SET revision=excluded.revision,preview=excluded.preview,state='pending',options=excluded.options",params![opid,revision,preview(&prepared.preview),encode(&options)?])?;
                    }
                }
            }
            Ok(Output::Tool(mut result, display)) => {
                if read_only && result.interrupted {
                    result.interrupted = false;
                    result.is_error = true;
                }
                if result.text.len() > MAX_ARTIFACT {
                    let suffix="\n[Output exceeded the retention budget; remaining output was omitted. The operation settled; do not blindly repeat mutations.]";
                    let mut end = MAX_ARTIFACT - suffix.len();
                    while !result.text.is_char_boundary(end) {
                        end -= 1;
                    }
                    result.text.truncate(end);
                    result.text.push_str(suffix);
                    result.is_error = true;
                }
                if let Some(presentation) = &mut result.presentation {
                    for text in [&mut presentation.summary, &mut presentation.body_preview]
                        .into_iter()
                        .flatten()
                    {
                        let mut end = text.len().min(2048);
                        while !text.is_char_boundary(end) {
                            end -= 1;
                        }
                        text.truncate(end);
                    }
                }
                if let Some(mut display) = display {
                    if display.len() > MAX_ARTIFACT {
                        let suffix = "\n[Display output truncated at retention limit.]";
                        let mut end = MAX_ARTIFACT - suffix.len();
                        while !display.is_char_boundary(end) {
                            end -= 1;
                        }
                        display.truncate(end);
                        display.push_str(suffix);
                    }
                    let display = artifact(&tx, &display)?;
                    tx.execute(
                        "UPDATE operations SET display_result=?1 WHERE id=?2",
                        params![display, opid],
                    )?;
                }
                let presentation = result.presentation.as_ref().map(encode).transpose()?;
                finish_tool_entry(
                    &tx,
                    opid,
                    &result.text,
                    result.is_error || result.interrupted,
                )?;
                tx.execute(
                    "UPDATE operations SET state=?1,presentation=?3,prepared=NULL WHERE id=?2",
                    params![
                        if result.interrupted {
                            "unknown"
                        } else if result.is_error {
                            "failed"
                        } else {
                            "done"
                        },
                        opid,
                        presentation
                    ],
                )?;
                if name == "memory" && !result.is_error && !result.interrupted {
                    tx.execute(
                        "DELETE FROM model_context WHERE thread IN (SELECT id FROM threads WHERE session=(SELECT session FROM threads WHERE id=?1))
                         AND (SELECT json_extract(input,'$.action') FROM operations WHERE id=?2) IS NOT 'list'",
                        params![thread, opid],
                    )?;
                }
                if result.interrupted {
                    if active {
                        tx.execute("UPDATE runs SET state='interrupted' WHERE id=?1", [&run])?;
                    }
                    tx.execute("UPDATE threads SET held=1 WHERE id=?1", [&thread])?;
                }
            }
            Ok(Output::Model(completion)) if name == "compact" => {
                model_runtime::finish_compact(&tx, opid, &thread, completion, active, max_output)?;
            }
            Ok(Output::Model(completion)) => {
                crate::kernel::sessions::record_usage(&tx, opid, completion.usage)?;
                if active && name == "model" {
                    if let Some(measured) = self
                        .executor
                        .measured_input_tokens(&selected_model, &completion.usage)
                        .filter(|value| *value > 0)
                    {
                        tx.execute("UPDATE operations SET input=json_set(input,'$.measured_input_tokens',?1) WHERE id=?2",params![measured.min(i64::MAX as u64),opid])?;
                    }
                }
                let valid = active
                    && !matches!(completion.stop_reason, StopReason::MaxTokens)
                    && completion.message.role == Role::Assistant;
                let truncated = completion.stop_reason == StopReason::MaxTokens;
                let retry = active
                    && truncated
                    && model_runtime::retry_model(
                        &tx,
                        opid,
                        ModelFailureKind::Fatal,
                        max_output,
                        true,
                    )?;
                let message = if valid {
                    completion.message
                } else {
                    let text = completion.message.text();
                    let mut content: Vec<_> = completion
                        .message
                        .content
                        .into_iter()
                        .filter(|block| matches!(block, ContentBlock::Thinking { .. }))
                        .collect();
                    content.push(ContentBlock::Text { text });
                    Message {
                        role: Role::Assistant,
                        content,
                    }
                };
                let result = artifact(&tx, &encode(&ModelRecord::Message(message.clone()))?)?;
                crate::kernel::visible_text::retain(&tx, &result, &message)?;
                tx.execute(
                    "UPDATE operations SET state=?1,result=?2,prepared=NULL WHERE id=?3",
                    params![if valid { "done" } else { "interrupted" }, result, opid],
                )?;
                entry(
                    &tx,
                    &thread,
                    "assistant",
                    &message.text(),
                    EntryData {
                        message: valid.then_some(&message),
                        operation: Some(opid),
                        result: Some(&result),
                        ..Default::default()
                    },
                )?;
                if valid {
                    tx.execute(
                        "UPDATE runs SET retry_count=0,retry_at=0,output_override=NULL WHERE id=?1",
                        [&run],
                    )?;
                    let mut calls = Vec::new();
                    for block in &message.content {
                        if let ContentBlock::ToolUse { id, name, input } = block {
                            calls.push((id, name, input));
                        }
                    }
                    for (id, name, input) in &calls {
                        let operation = OperationId::new();
                        tx.execute("INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,?4,'tool',?5,?6,'pending')",params![operation,run,thread,name,id,encode(input)?])?;
                        entry(
                            &tx,
                            &thread,
                            "tool_call",
                            &format!("{name} {}", preview(&encode(input)?)),
                            EntryData {
                                operation: Some(&operation),
                                ..Default::default()
                            },
                        )?;
                    }
                    if calls.is_empty() {
                        crate::kernel::lifecycle::collect(&tx, &run)?;
                        if crate::kernel::lifecycle::pending(&tx, &run)?
                            || crate::kernel::lifecycle::blocked(&tx, &run)?
                        {
                            tx.execute(
                                "UPDATE operations SET state='waiting' WHERE id=?1",
                                [opid],
                            )?;
                            change(&tx, Some(&thread), "joining_agents", &run.0)?;
                        } else if !crate::kernel::lifecycle::actionable(&tx, &run)? {
                            let answer_text = message.text();
                            if let Some((notice, repair_prompt)) =
                                crate::kernel::delegation::schema_repair_prompt(
                                    &tx,
                                    &thread,
                                    &run,
                                    &answer_text,
                                )?
                            {
                                let repair_message = Message::user_text(repair_prompt);
                                entry(
                                    &tx,
                                    &thread,
                                    "recovery",
                                    &notice,
                                    EntryData {
                                        message: Some(&repair_message),
                                        operation: Some(opid),
                                        ..Default::default()
                                    },
                                )?;
                                change(&tx, Some(&thread), "schema_repair", &run.0)?;
                            } else {
                                settle_run(&tx, &run, "completed", &answer_text)?;
                            }
                        }
                    }
                } else if active && !retry {
                    fail_model_run(
                        &tx,
                        &run,
                        &thread,
                        "Incomplete provider answer; tool calls were not executed.",
                    )?;
                    entry(&tx,&thread,"recovery","Incomplete provider answer; tool calls were not executed. Explicit resume required.",EntryData { operation: Some(opid), ..Default::default() })?;
                }
            }
            Err(error) => {
                let text = format!("{error:#}");
                let uncertain = kind == "tool" && state == "started" && !read_only;
                if kind == "model" && cancelled {
                    tx.execute(
                        "UPDATE operations SET state='failed',prepared=NULL WHERE id=?1",
                        [opid],
                    )?;
                } else {
                    if kind == "tool" {
                        finish_tool_entry(
                            &tx,
                            opid,
                            &format!(
                                "{}: {text}",
                                if uncertain {
                                    "Unknown operation outcome"
                                } else if state == "started" {
                                    "Read failed; nothing changed"
                                } else {
                                    "Preparation failed; nothing executed"
                                }
                            ),
                            true,
                        )?;
                    }
                    tx.execute(
                        "UPDATE operations SET state=?1,prepared=NULL WHERE id=?2",
                        params![if uncertain { "unknown" } else { "failed" }, opid],
                    )?;
                    let retry_after_ms = model_runtime::parse_retry_after_ms(&text);
                    let retry = active
                        && kind == "model"
                        && model_runtime::retry_model_with_hint(
                            &tx,
                            opid,
                            retry_kind.unwrap_or(ModelFailureKind::Fatal),
                            max_output,
                            false,
                            retry_after_ms,
                        )?;
                    if kind != "tool" && (name != "compact" || !active) {
                        // One line: what happened and what comes next; the full error follows it.
                        let summary = if !active {
                            "Model request cancelled".to_owned()
                        } else if !retry {
                            "Model request failed".to_owned()
                        } else if retry_kind == Some(ModelFailureKind::ThinkingBinding) {
                            // Keep the diagnostic in the trace, not the retired live attempt.
                            live_error = None;
                            "Model request interrupted · retrying without rejected thinking blocks"
                                .to_owned()
                        } else if retry_kind == Some(ModelFailureKind::ContextOverflow) {
                            "Model request interrupted · compacting the context before retrying"
                                .to_owned()
                        } else {
                            let retry_at: i64 = tx.query_row(
                                "SELECT retry_at FROM runs WHERE id=?1",
                                [&run],
                                |r| r.get(0),
                            )?;
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_millis()
                                .min(i64::MAX as u128) as i64;
                            format!(
                                "Model request interrupted · retrying in {}s",
                                (retry_at - now + 999).max(0) / 1000
                            )
                        };
                        // Reasoning streamed before the failure is kept for display only.
                        let reasoning = reasoning
                            .map(|thinking| {
                                let message = Message {
                                    role: Role::Assistant,
                                    content: vec![ContentBlock::Thinking {
                                        thinking,
                                        signature: String::new(),
                                    }],
                                };
                                artifact(&tx, &encode(&ModelRecord::Message(message))?)
                            })
                            .transpose()?;
                        entry(
                            &tx,
                            &thread,
                            "recovery",
                            &format!("{summary}\n{text}"),
                            EntryData {
                                operation: Some(opid),
                                result: reasoning.as_ref(),
                                ..Default::default()
                            },
                        )?;
                    }
                    if active && kind == "model" && !retry && name == "compact" {
                        model_runtime::fail_compaction(&tx, &run, &thread, &text)?;
                    } else if active && kind == "model" && !retry {
                        fail_model_run(
                            &tx,
                            &run,
                            &thread,
                            &format!("Model request failed: {text}"),
                        )?;
                    } else if uncertain {
                        if active {
                            tx.execute("UPDATE runs SET state='interrupted' WHERE id=?1", [&run])?;
                        }
                        tx.execute("UPDATE threads SET held=1 WHERE id=?1", [&thread])?;
                    }
                }
            }
        }
        crate::kernel::effect_claims::release_settled(&tx, opid)?;
        let sequence = change(&tx, Some(&thread), "operation_updated", &opid.0)?;
        tx.commit()?;
        if kind == "model" {
            self.live.settle(opid, sequence, live_error);
        }
        self.live.publish(sequence);
        Ok(())
    }

    fn control(&mut self, op: Op, profile: Profile) -> anyhow::Result<()> {
        if op.state == "waiting" && matches!(op.name.as_str(), "ask_user" | "exit_plan") {
            return Ok(());
        }
        let expired = matches!(op.name.as_str(), "read_agent" | "wait_message") && {
            let timeout = crate::types::schema::json_u64(&op.input["timeout"])
                .unwrap_or(crate::kernel::coordination::WAIT_TIMEOUT);
            let deadline = *self
                .deadlines
                .entry(op.id.clone())
                .or_insert_with(|| Instant::now() + Duration::from_secs(timeout));
            Instant::now() >= deadline
        };
        let tx = self
            .store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("SAVEPOINT control_effect")?;
        let result = (|| -> anyhow::Result<Option<String>> {
            match op.name.as_str() {
                "task" | "explore" => crate::kernel::delegation::launch_group(
                    &tx,
                    crate::kernel::delegation::GroupRequest {
                        operation: &op.id,
                        run: &op.run,
                        thread: &op.thread,
                        name: &op.name,
                        input: &op.input,
                    },
                    &profile,
                    &self.models,
                ),
                "list_agents" | "stop_agent" | "send_message" => {
                    crate::kernel::coordination::execute(
                        &tx, &op.id, &op.thread, &op.name, &op.input,
                    )
                    .map(Some)
                }
                "wait_message" => crate::kernel::coordination::wait(
                    &tx, &op.id, &op.run, &op.thread, &op.input, expired,
                ),
                "read_agent" => {
                    crate::kernel::coordination::read(&tx, &op.run, &op.thread, &op.input, expired)
                }
                "read_history" => {
                    crate::kernel::history::execute(&tx, &op.thread, &op.input).map(Some)
                }
                "search_conversation" | "read_conversation" => {
                    crate::kernel::conversations::execute(
                        &tx,
                        &op.thread,
                        &self.archive_token,
                        &op.name,
                        &op.input,
                    )
                    .map(Some)
                }
                "launch_agent" | "spawn_agent" => {
                    let name = op.input["name"].as_str().unwrap();
                    let prompt = op.input["task"]
                        .as_str()
                        .or(op.input["prompt"].as_str())
                        .context("task required")?;
                    let subagent_type = op.input["subagent_type"].as_str();
                    let reasoning =
                        crate::kernel::delegation::parse_reasoning(&op.input["reasoning"])?;
                    let child = crate::kernel::delegation::launch(
                        &tx,
                        &op.id,
                        &op.run,
                        &op.thread,
                        &profile,
                        &self.models,
                        crate::kernel::delegation::Child {
                            name,
                            cwd: op.input["cwd"].as_str(),
                            prompt,
                            role: "collaborator",
                            subagent_type,
                            model: op.input["model"].as_str(),
                            reasoning,
                            read_only: op.input["read_only"].as_bool().unwrap_or(false),
                            blocking: op.name == "launch_agent",
                            schema: None,
                        },
                    )?;
                    Ok(Some(format!("Started agent {child}. Its report arrives automatically when it finishes; read_agent reads it or waits for it, and send_message steers it.")))
                }
                "wait_agent" => {
                    let target = ThreadId(op.input["thread_id"].as_str().unwrap().into());
                    let owner: Option<String> = tx.query_row(
                        "SELECT parent_run FROM threads WHERE id=?1",
                        [&target],
                        |r| r.get(0),
                    )?;
                    ensure!(
                        owner.as_deref() == Some(&op.run.0),
                        "can only wait for children owned by this run"
                    );
                    let state: Option<String> = tx
                        .query_row("SELECT state FROM agents WHERE thread=?1", [&target], |r| {
                            r.get(0)
                        })
                        .optional()?;
                    let held_interrupted: bool = tx.query_row(
                        "SELECT t.held=1 AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state='stopping') FROM threads t WHERE t.id=?1",
                        [&target],
                        |r| r.get(0),
                    )?;
                    if matches!(
                        state.as_deref(),
                        Some("completed" | "failed" | "cancelled" | "unknown")
                    ) {
                        tx.execute("UPDATE agents SET reported=1 WHERE thread=?1", [&target])?;
                        crate::kernel::lifecycle::report_text(&tx, &target)
                    } else if held_interrupted {
                        Ok(Some(format!("Agent {target} was interrupted and held for recovery. Inspect progress with read_history if needed and resume it with send_message (unless the user stopped it) or stop it with stop_agent.")))
                    } else if crate::kernel::lifecycle::guidance(&tx, &op.run)? {
                        Ok(Some(format!("Agent {target} remains active. Wait yielded to accepted coordination; respond to guidance and wait again if needed.")))
                    } else {
                        Ok(None)
                    }
                }
                "job_status" | "job_output" => {
                    crate::kernel::jobs::execute(&tx, &op.thread, &op.name, &op.input).map(Some)
                }
                "ask_user" | "enter_plan" | "exit_plan" | "todo_write" => {
                    crate::kernel::controls::execute(&tx, &op.id, &op.thread, &op.name, &op.input)
                }
                _ => unreachable!(),
            }
        })();
        if result.is_err() {
            tx.execute_batch("ROLLBACK TO control_effect")?;
        }
        tx.execute_batch("RELEASE control_effect")?;
        if !matches!(result, Ok(None)) {
            self.deadlines.remove(&op.id);
        }
        match result {
            Ok(Some(text)) => finish_delegation(&tx, &op.id, &op.name, &text)?,
            Ok(None)
                if matches!(op.name.as_str(), "task" | "explore")
                    && crate::kernel::lifecycle::guidance(&tx, &op.run)? =>
            {
                let job = crate::kernel::delegation::yield_group(&tx, &op.id)?;
                finish_tool_entry(&tx, &op.id, &json!({"status":"running","job_id":job,"message":"Collection yielded to accepted coordination. Respond to guidance first. This run still owns the work: each report arrives in your context on its own when it is ready, so do not poll job_status or job_output; read_agent reads or waits for one agent."}).to_string(), false)?;
                tx.execute(
                    "UPDATE operations SET state='done',prepared=NULL WHERE id=?1",
                    [&op.id],
                )?;
            }
            Ok(None) if op.state == "waiting" => {
                tx.commit()?;
                return Ok(());
            }
            Ok(None) => {
                tx.execute(
                    "UPDATE operations SET state='waiting' WHERE id=?1",
                    [&op.id],
                )?;
            }
            Err(error) => {
                let text = format!("{error:#}");
                finish_tool_entry(&tx, &op.id, &text, true)?;
                tx.execute(
                    "UPDATE operations SET state='failed',prepared=NULL WHERE id=?1",
                    [&op.id],
                )?;
            }
        }
        change(&tx, Some(&op.thread), "control_updated", &op.id.0)?;
        tx.commit()?;
        Ok(())
    }
}

fn fail_model_run(
    tx: &rusqlite::Transaction<'_>,
    run: &RunId,
    _thread: &ThreadId,
    text: &str,
) -> anyhow::Result<()> {
    crate::kernel::lifecycle::fail(tx, run, text)
}

/// Records a control call's result; task and explore reports also get a
/// readable copy for the transcript.
fn finish_delegation(
    tx: &rusqlite::Transaction<'_>,
    id: &OperationId,
    name: &str,
    text: &str,
) -> anyhow::Result<()> {
    let failed = matches!(name, "task" | "explore")
        && serde_json::from_str::<Value>(text)
            .ok()
            .is_some_and(|value| value["status"] == "failed");
    finish_tool_entry(tx, id, text, failed)?;
    let mut presentation_json: Option<String> = None;
    if let Some(mut readable) = matches!(name, "task" | "explore")
        .then(|| crate::kernel::delegation::readable_reports(text))
        .flatten()
    {
        if readable.len() > MAX_ARTIFACT {
            let suffix = "\n[Display output truncated at retention limit.]";
            let mut end = MAX_ARTIFACT - suffix.len();
            while !readable.is_char_boundary(end) {
                end -= 1;
            }
            readable.truncate(end);
            readable.push_str(suffix);
        }
        let preview = crate::kernel::titles::prefix(&readable, 2048).to_owned();
        presentation_json = Some(encode(&crate::kernel::ToolResultPresentation {
            summary: None,
            body_preview: Some(preview),
            exit_code: None,
        })?);
        let readable = artifact(tx, &readable)?;
        tx.execute(
            "UPDATE operations SET display_result=?1 WHERE id=?2",
            params![readable, id],
        )?;
    }
    tx.execute(
        "UPDATE operations SET state=?2,presentation=COALESCE(?3,presentation),prepared=NULL WHERE id=?1",
        params![
            id,
            if failed { "failed" } else { "done" },
            presentation_json
        ],
    )?;
    Ok(())
}

/// Only storage errors halt the kernel; other failures stay with the turn or tool that hit them.
fn contained(error: anyhow::Error) -> anyhow::Result<anyhow::Error> {
    if error.chain().any(|cause| cause.is::<rusqlite::Error>()) {
        Err(error)
    } else {
        Ok(error)
    }
}

pub(crate) fn durable_sequence(db: &rusqlite::Connection) -> anyhow::Result<i64> {
    Ok(db.query_row("SELECT COALESCE(MAX(seq),0) FROM changes", [], |r| r.get(0))?)
}

fn policy_for(db: &rusqlite::Connection, thread: &ThreadId) -> anyhow::Result<(Policy, i64)> {
    let (policy, revision): (String, i64) = db.query_row(
        "SELECT s.policy,s.revision FROM sessions s JOIN threads t ON t.session=s.id WHERE t.id=?1",
        [thread],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((decode(policy)?, revision))
}
fn control_tools() -> Vec<ToolDescriptor> {
    [
        ("launch_agent","Launch a child using this same runtime. Model omission inherits this thread's model.",json!({"name":{"type":"string","minLength":1,"maxLength":80},"prompt":{"type":"string","minLength":1,"maxLength":16000},"model":{"type":"string"},"read_only":{"type":"boolean"}}),vec!["name","prompt"]),
        ("wait_agent","Wait for a child owned by this run. Completed reports enter context automatically.",json!({"thread_id":{"type":"string"}}),vec!["thread_id"]),
    ].into_iter().map(|(name,description,properties,required)|ToolDescriptor{spec:ToolSpec{name:name.into(),description:description.into(),input_schema:json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})},effect:EffectClass::Read}).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::live::ModelProgress;
    use crate::kernel::presentation::{OperationState, ThreadState, ToolResultPresentation};
    use crate::kernel::store::tests::fixture;
    use async_trait::async_trait;

    pub(super) struct NoDispatch(pub(super) Vec<ModelInfo>);
    #[async_trait]
    impl Executor for NoDispatch {
        fn models(&self) -> Vec<ModelInfo> {
            self.0.clone()
        }
        fn tools(&self) -> Vec<ToolDescriptor> {
            Vec::new()
        }
        async fn generate(
            &self,
            _: RequestSpec,
            _: watch::Receiver<bool>,
            _: ModelProgress,
        ) -> anyhow::Result<Completion> {
            panic!("unexpected generation")
        }
        async fn prepare(&self, _: Invocation) -> anyhow::Result<PreparedTool> {
            panic!("unexpected preparation")
        }
        async fn execute(
            &self,
            _: PreparedTool,
            _: watch::Receiver<bool>,
        ) -> anyhow::Result<ToolOutcome> {
            panic!("unexpected effect")
        }
    }

    pub(super) fn start_run(actor: &Actor, thread: &ThreadId) -> RunId {
        let run = RunId::new();
        actor
            .store
            .db
            .execute(
                "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'active')",
                params![run, thread],
            )
            .unwrap();
        run
    }

    #[tokio::test]
    async fn restart_holds_a_committed_child_before_its_first_run() {
        let (dir, store, receipt, models) = fixture();
        let executor = Arc::new(NoDispatch(models));
        let mut actor = Actor::new_owned(store, executor.clone()).unwrap();
        let run = start_run(&actor, &receipt.thread);
        let operation = OperationId::new();
        let input = json!({"name":"queued child","prompt":"inspect only"});
        actor.store.db.execute("INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,'launch_agent','tool','launch',?4,'pending')", params![operation,run,receipt.thread,encode(&input).unwrap()]).unwrap();
        let (done, _) = mpsc::channel(64);
        let op = actor.next_operation(&run).unwrap().unwrap();
        actor.dispatch_tool(op, &done).unwrap();
        let child: String = actor
            .store
            .db
            .query_row("SELECT id FROM threads WHERE parent_run=?1", [&run], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            actor
                .store
                .db
                .query_row("SELECT COUNT(*) FROM runs WHERE thread=?1", [&child], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(actor);
        let mut store = Store::open(&dir.0.join("lab.db")).unwrap();
        let claim =
            crate::kernel::SessionClaim::acquire(&dir.0.join("lab.db"), receipt.session.clone())
                .unwrap();
        store.adopt_claim(claim, true).unwrap();
        let mut actor = Actor::new(store, executor).unwrap();
        actor.schedule(&done).unwrap();
        assert!(actor.workers.is_empty());
        let view = actor
            .store
            .view(Some(ThreadId(child.clone())), None, 100, None)
            .unwrap();
        assert_eq!(
            view.threads.iter().find(|t| t.id.0 == child).unwrap().state,
            ThreadState::Held
        );
        assert_eq!(view.entries.len(), 1);
        assert_eq!(
            actor
                .store
                .db
                .query_row(
                    "SELECT COUNT(*) FROM threads WHERE parent_run=?1",
                    [&run],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
    }

    #[test]
    fn launch_tools_require_a_short_sidebar_title() {
        let schemas: HashMap<String, jsonschema::Validator> = crate::kernel::delegation::tools()
            .into_iter()
            .map(|tool| {
                let schema = jsonschema::validator_for(&tool.spec.input_schema).unwrap();
                (tool.spec.name, schema)
            })
            .collect();
        let desc = "t".repeat(crate::kernel::delegation::MAX_DESCRIPTION_CHARS);
        let long_desc = "界".repeat(crate::kernel::delegation::MAX_DESCRIPTION_CHARS + 1);
        let name = "t".repeat(crate::kernel::delegation::MAX_NAME_CHARS);
        let long_name = "界".repeat(crate::kernel::delegation::MAX_NAME_CHARS + 1);
        let mid_sentence = "Map the TUI loop and everything that scales with history";
        for (tool, input, valid) in [
            (
                "task",
                json!({"tasks":[{"description":mid_sentence,"prompt":"p"}]}),
                true,
            ),
            (
                "task",
                json!({"tasks":[{"description":desc,"prompt":"p"}]}),
                true,
            ),
            (
                "task",
                json!({"tasks":[{"description":long_desc,"prompt":"p"}]}),
                false,
            ),
            (
                "explore",
                json!({"description":mid_sentence,"query":"q"}),
                true,
            ),
            ("explore", json!({"description":desc,"query":"q"}), true),
            (
                "explore",
                json!({"description":long_desc,"query":"q"}),
                false,
            ),
            ("explore", json!({"query":"q"}), false),
            ("spawn_agent", json!({"name":mid_sentence,"task":"t"}), true),
            ("spawn_agent", json!({"name":name,"task":"t"}), true),
            ("spawn_agent", json!({"name":long_name,"task":"t"}), false),
            (
                "spawn_agent",
                json!({"name":"n","task":"t","description":"unused"}),
                false,
            ),
        ] {
            assert_eq!(schemas[tool].is_valid(&input), valid, "{tool} {input}");
        }
    }

    #[tokio::test]
    async fn long_task_description_launches_and_normalizes_cleanly() {
        let (_dir, store, receipt, models) = fixture();
        let mut actor = Actor::new_owned(store, Arc::new(NoDispatch(models))).unwrap();
        let run = start_run(&actor, &receipt.thread);
        let (done, _) = mpsc::channel(64);
        let description = "Investigate why long descriptions failed tool schema validation in task batches and normalize them safely for sidebar display without losing readability or crashing on UTF-8 boundaries 界🦀 extra words at the end";
        assert!(description.chars().count() > crate::kernel::delegation::MAX_NAME_CHARS);
        assert!(description.chars().count() <= crate::kernel::delegation::MAX_DESCRIPTION_CHARS);
        let input = json!({"tasks":[{"description":description,"prompt":"inspect only"}]});
        let id = OperationId::new();
        actor
            .store
            .db
            .execute(
                "INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,'task','tool',?1,?4,'pending')",
                params![id, run, receipt.thread, encode(&input).unwrap()],
            )
            .unwrap();
        let op = Op {
            id: id.clone(),
            run: run.clone(),
            thread: receipt.thread.clone(),
            name: "task".into(),
            kind: "tool".into(),
            input,
            state: "pending".into(),
            prepared: None,
            revision: 0,
        };
        actor.dispatch_tool(op, &done).unwrap();
        let state: String = actor
            .store
            .db
            .query_row("SELECT state FROM operations WHERE id=?1", [&id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, "waiting");
        let child_name: String = actor
            .store
            .db
            .query_row(
                "SELECT t.name FROM agents a JOIN threads t ON t.id=a.thread WHERE a.operation=?1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(child_name.chars().count() <= crate::kernel::delegation::MAX_NAME_CHARS);
        assert!(child_name.ends_with('…'));
    }

    #[tokio::test]
    async fn a_collecting_call_is_not_rechecked_against_a_newer_schema() {
        let (_dir, store, receipt, models) = fixture();
        let mut actor = Actor::new_owned(store, Arc::new(NoDispatch(models))).unwrap();
        let run = start_run(&actor, &receipt.thread);
        let (done, _) = mpsc::channel(64);
        // Accepted before titles were capped, while its agent still works.
        let description = "x".repeat(crate::kernel::delegation::MAX_DESCRIPTION_CHARS + 1);
        let input = json!({"tasks":[{"description":description,"prompt":"inspect only"}]});
        let mut states = Vec::new();
        for state in ["waiting", "pending"] {
            let id = OperationId::new();
            actor.store.db.execute("INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,'task','tool',?1,?4,?5)", params![id, run, receipt.thread, encode(&input).unwrap(), state]).unwrap();
            let op = Op {
                id: id.clone(),
                run: run.clone(),
                thread: receipt.thread.clone(),
                name: "task".into(),
                kind: "tool".into(),
                input: input.clone(),
                state: state.into(),
                prepared: None,
                revision: 0,
            };
            actor.dispatch_tool(op, &done).unwrap();
            states.push(
                actor
                    .store
                    .db
                    .query_row("SELECT state FROM operations WHERE id=?1", [&id], |r| {
                        r.get::<_, String>(0)
                    })
                    .unwrap(),
            );
        }
        assert_eq!(states, ["waiting", "failed"]);
    }

    #[tokio::test]
    async fn late_completion_cannot_overwrite_an_unknown_outcome() {
        let (_dir, store, receipt, models) = fixture();
        let mut actor = Actor::new_owned(store, Arc::new(NoDispatch(models))).unwrap();
        let run = start_run(&actor, &receipt.thread);
        let id = OperationId::new();
        actor.store.db.execute("INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,'shell','tool','effect','{}','started')", params![id,run,receipt.thread]).unwrap();
        actor
            .finish(Finished {
                id: id.clone(),
                result: Err(anyhow::anyhow!("cancellation settlement expired")),
            })
            .unwrap();
        let before = actor
            .store
            .view(Some(receipt.thread.clone()), None, 100, None)
            .unwrap();
        actor
            .finish(Finished {
                id,
                result: Ok(Output::Tool(
                    ToolOutcome {
                        text: "late success".into(),
                        presentation: None,
                        is_error: false,
                        interrupted: false,
                    },
                    None,
                )),
            })
            .unwrap();
        let after = actor
            .store
            .view(Some(receipt.thread), None, 100, None)
            .unwrap();
        assert_eq!(before.sequence, after.sequence);
        assert_eq!(after.entries.len(), 1);
        assert_eq!(after.operations[0].state, OperationState::Unknown);
    }

    #[tokio::test]
    async fn failed_model_start_never_creates_a_live_attempt_or_worker() {
        let (_dir, store, receipt, models) = fixture();
        let mut actor = Actor::new_owned(store, Arc::new(NoDispatch(models))).unwrap();
        let run = start_run(&actor, &receipt.thread);
        actor.store.db.execute("INSERT INTO model_context(thread,system,epoch,profile_revision) VALUES(?1,'test',0,0)",[&receipt.thread]).unwrap();
        let sequence = durable_sequence(&actor.store.db).unwrap();
        actor.store.db.execute_batch("CREATE TRIGGER fail_start BEFORE INSERT ON changes WHEN NEW.kind='model_started' BEGIN SELECT RAISE(ABORT,'injected start failure'); END;").unwrap();
        let (done, _) = mpsc::channel(64);
        assert!(actor.request(&run, &receipt.thread, &done).is_err());
        assert!(actor.workers.is_empty());
        actor.publish_live().unwrap();
        let live = actor.live.subscribe();
        assert!(live.borrow().attempts.is_empty());
        assert_eq!(live.borrow().sequence, sequence);
        assert_eq!(
            actor
                .store
                .db
                .query_row("SELECT COUNT(*) FROM operations", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            actor
                .store
                .db
                .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn result_presentation_is_bounded_and_commits_with_the_output() {
        let (_dir, store, receipt, models) = fixture();
        let mut actor = Actor::new_owned(store, Arc::new(NoDispatch(models))).unwrap();
        let run = start_run(&actor, &receipt.thread);
        let id = OperationId::new();
        actor.store.db.execute("INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,'shell','tool','effect','{}','started')", params![id,run,receipt.thread]).unwrap();
        let result = ToolOutcome {
            text: "complete process output".into(),
            is_error: true,
            interrupted: false,
            presentation: Some(ToolResultPresentation {
                summary: Some("界".repeat(2048)),
                body_preview: Some("é".repeat(2048)),
                exit_code: Some(-1073741819),
            }),
        };
        actor.store.db.execute_batch("CREATE TRIGGER fail_result BEFORE INSERT ON changes WHEN NEW.kind='operation_updated' BEGIN SELECT RAISE(ABORT,'injected result failure'); END;").unwrap();
        assert!(actor
            .finish(Finished {
                id: id.clone(),
                result: Ok(Output::Tool(result.clone(), None))
            })
            .is_err());
        let pending: (String, Option<String>, Option<String>) = actor
            .store
            .db
            .query_row(
                "SELECT state,result,presentation FROM operations WHERE id=?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(pending, ("started".into(), None, None));
        assert_eq!(
            actor
                .store
                .db
                .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        actor
            .store
            .db
            .execute_batch("DROP TRIGGER fail_result")
            .unwrap();
        actor
            .finish(Finished {
                id: id.clone(),
                result: Ok(Output::Tool(result, None)),
            })
            .unwrap();
        let (artifact, presentation): (String, String) = actor
            .store
            .db
            .query_row(
                "SELECT result,presentation FROM operations WHERE id=?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            full_artifact(&actor.store.db, &ArtifactId(artifact)).unwrap(),
            "complete process output"
        );
        let presentation: ToolResultPresentation = decode(presentation).unwrap();
        assert_eq!(presentation.exit_code, Some(-1073741819));
        let body = presentation.body_preview.unwrap();
        assert_eq!(body.len(), 2048);
        assert!(body.chars().all(|c| c == 'é'));
        let summary = presentation.summary.unwrap();
        assert_eq!(summary.len(), 2046);
        assert!(summary.chars().all(|c| c == '界'));
        let view = actor
            .store
            .view(Some(receipt.thread), None, 100, None)
            .unwrap();
        assert_eq!(view.operations[0].state, OperationState::Failed);
        assert_eq!(actor.live.subscribe().borrow().sequence, view.sequence);
    }

    #[tokio::test]
    async fn manifest_overhead_pauses_only_its_thread() {
        let (_dir, store, receipt, models) = fixture();
        let mut actor = Actor::new_owned(store, Arc::new(NoDispatch(models))).unwrap();
        let run = start_run(&actor, &receipt.thread);
        let mut profile: Profile = decode(
            actor
                .store
                .db
                .query_row(
                    "SELECT profile FROM threads WHERE id=?1",
                    [&receipt.thread],
                    |r| r.get(0),
                )
                .unwrap(),
        )
        .unwrap();
        profile.instructions = "instructions ".repeat(400);
        actor
            .store
            .db
            .execute(
                "UPDATE threads SET profile=?1 WHERE id=?2",
                params![encode(&profile).unwrap(), receipt.thread],
            )
            .unwrap();
        let message = Message::user_text("x".repeat(MAX_ARTIFACT - 1000));
        entry(
            &actor.store.db,
            &receipt.thread,
            "submission",
            "large input",
            EntryData {
                message: Some(&message),
                ..Default::default()
            },
        )
        .unwrap();
        actor.models[0].context_window = 1000;
        actor
            .store
            .db
            .execute(
                "INSERT INTO model_context(thread,system,epoch,profile_revision) VALUES(?1,?2,0,0)",
                params![receipt.thread, profile.instructions],
            )
            .unwrap();
        let (done, _) = mpsc::channel(64);
        actor.request(&run, &receipt.thread, &done).unwrap();
        assert!(actor.workers.is_empty());
        let view = actor
            .store
            .view(Some(receipt.thread), None, 100, actor.error.clone())
            .unwrap();
        assert!(view.error.is_none());
        // The turn ends with a visible error; the thread is not held, so the next message runs.
        assert_ne!(view.threads[0].state, ThreadState::Interrupted);
        assert_ne!(view.threads[0].state, ThreadState::Held);
        assert!(view.entries.iter().any(|e| e
            .text
            .contains("System instructions and tool schemas exceed")));
    }
}

#[cfg(test)]
#[path = "runtime_lifecycle_tests.rs"]
mod lifecycle_tests;
