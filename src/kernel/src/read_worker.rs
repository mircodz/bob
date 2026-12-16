use crate::{
    ApprovalOptions, ArtifactId, AttachmentData, CommandId, ContextSnapshot, ControlSnapshot,
    Executor, JobId, JobSummary, MetadataSnapshot, ModelCatalogEntry, OperationId, QueueSnapshot,
    QueuedInput, SessionId, SessionPage, SessionQuery, SessionSnapshot, TextPage, ThreadDetails,
    ThreadId, ToolDescriptor, UsageSnapshot, View, WorkflowQuery, WorkflowQueryResult,
};
use anyhow::{ensure, Context};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub(crate) struct ReaderContext {
    pub executor: Arc<dyn Executor>,
    pub catalog: Arc<Mutex<Vec<ModelCatalogEntry>>>,
    pub tools: Arc<Mutex<Arc<HashMap<String, ToolDescriptor>>>>,
}

enum Input {
    Entry(
        ThreadId,
        i64,
        usize,
        usize,
        oneshot::Sender<anyhow::Result<TextPage>>,
    ),
    ToolOutput(
        OperationId,
        usize,
        usize,
        oneshot::Sender<anyhow::Result<TextPage>>,
    ),
    ToolArguments(OperationId, oneshot::Sender<anyhow::Result<Value>>),
    View(
        Option<ThreadId>,
        Option<i64>,
        usize,
        oneshot::Sender<anyhow::Result<View>>,
    ),
    Transcript(
        Option<ThreadId>,
        Option<i64>,
        usize,
        oneshot::Sender<anyhow::Result<View>>,
    ),
    TranscriptAfter(
        Option<ThreadId>,
        i64,
        usize,
        oneshot::Sender<anyhow::Result<View>>,
    ),
    TranscriptAround(
        Option<ThreadId>,
        i64,
        usize,
        usize,
        oneshot::Sender<anyhow::Result<View>>,
    ),
    Artifact(
        ArtifactId,
        usize,
        usize,
        oneshot::Sender<anyhow::Result<String>>,
    ),
    Attachment(ArtifactId, oneshot::Sender<anyhow::Result<AttachmentData>>),
    WorkflowQuery(
        SessionId,
        WorkflowQuery,
        oneshot::Sender<anyhow::Result<WorkflowQueryResult>>,
    ),
    Jobs(SessionId, oneshot::Sender<anyhow::Result<Vec<JobSummary>>>),
    Queue(ThreadId, oneshot::Sender<anyhow::Result<Vec<QueuedInput>>>),
    QueueSnapshot(
        ThreadId,
        Vec<CommandId>,
        oneshot::Sender<anyhow::Result<QueueSnapshot>>,
    ),
    JobOutput(
        JobId,
        usize,
        usize,
        oneshot::Sender<anyhow::Result<TextPage>>,
    ),
    ApprovalOptions(
        OperationId,
        i64,
        oneshot::Sender<anyhow::Result<ApprovalOptions>>,
    ),
    Sessions(SessionQuery, oneshot::Sender<anyhow::Result<SessionPage>>),
    Session(SessionId, oneshot::Sender<anyhow::Result<SessionSnapshot>>),
    Usage(
        Option<SessionId>,
        oneshot::Sender<anyhow::Result<UsageSnapshot>>,
    ),
    ThreadDetails(
        SessionId,
        oneshot::Sender<anyhow::Result<Vec<ThreadDetails>>>,
    ),
    Controls(ThreadId, oneshot::Sender<anyhow::Result<ControlSnapshot>>),
    Context(ThreadId, oneshot::Sender<anyhow::Result<ContextSnapshot>>),
    MetadataSnapshot(
        SessionId,
        ThreadId,
        Vec<CommandId>,
        oneshot::Sender<anyhow::Result<MetadataSnapshot>>,
    ),
    Close(oneshot::Sender<()>),
}

#[derive(Clone)]
pub(crate) struct Reader {
    tx: mpsc::Sender<Input>,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl Reader {
    pub(crate) async fn open(
        path: &Path,
        shared_error: Arc<Mutex<Option<String>>>,
        context: Option<ReaderContext>,
    ) -> anyhow::Result<Self> {
        let path = path.to_owned();
        let (tx, mut rx) = mpsc::channel::<Input>(128);
        let (ready, initialized) = oneshot::channel();
        let thread = std::thread::Builder::new().name("bob-history-reader".into()).spawn(move || {
            let db = match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
                Ok(db) => db,
                Err(error) => { let _ = ready.send(Err(anyhow::Error::from(error))); return; }
            };
            let _ = db.busy_timeout(Duration::from_secs(2));
            let _ = db.execute_batch("PRAGMA cache_size=-16000; PRAGMA temp_store=MEMORY;");
            let store = crate::store::Store::read_only(db);
            let mut cache = crate::visible_text::Cache::default();
            let _ = ready.send(Ok(()));
            while let Some(input) = rx.blocking_recv() {
                let current_error = || shared_error.lock().ok().and_then(|guard| guard.clone());
                match input {
                    Input::Entry(thread, sequence, offset, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let result = (|| {
                            let source: Option<String> = store.db.query_row(
                                "SELECT CASE WHEN kind='assistant' THEN COALESCE(model,result) END FROM entries WHERE thread=?1 AND seq=?2",
                                params![thread, sequence], |r| r.get(0))?;
                            if let Some(source) = source {
                                cache.page(&store.db, &ArtifactId(source), offset, limit)
                            } else {
                                store.entry_text(&thread, sequence, offset, limit)
                            }
                        })();
                        let _ = reply.send(result);
                    }
                    Input::ToolOutput(operation, offset, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(store.tool_output(&operation, offset, limit));
                    }
                    Input::ToolArguments(operation, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::jobs::tool_input(&store.db, &operation));
                    }
                    Input::View(thread, before, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(store.view(thread, before, limit, current_error()));
                    }
                    Input::Transcript(thread, before, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(store.transcript(thread, before, limit, current_error()));
                    }
                    Input::TranscriptAfter(thread, after, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(store.transcript_after(thread, after, limit, current_error()));
                    }
                    Input::TranscriptAround(thread, around, before_limit, after_limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(store.transcript_around(
                            thread,
                            around,
                            before_limit,
                            after_limit,
                            current_error(),
                        ));
                    }
                    Input::Artifact(id, offset, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(store.artifact_page(&id, offset, limit));
                    }
                    Input::Attachment(id, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::attachments::load_attachment(&store.db, &id));
                    }
                    Input::WorkflowQuery(session, query, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::workflow_view::query(&store.db, &session, &query));
                    }
                    Input::Jobs(session, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::jobs::list(&store.db, &session));
                    }
                    Input::Queue(thread, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::jobs::queue(&store.db, &thread));
                    }
                    Input::QueueSnapshot(thread, tracked, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::jobs::queue_snapshot(&store.db, &thread, &tracked));
                    }
                    Input::JobOutput(job, offset, limit, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::jobs::page(&store.db, &job, offset, limit));
                    }
                    Input::ApprovalOptions(operation, revision, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::approvals::options(&store.db, &operation, revision));
                    }
                    Input::Sessions(query, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::sessions::sessions(&store.db, query));
                    }
                    Input::Session(id, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::sessions::session(&store.db, &id));
                    }
                    Input::Usage(id, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::sessions::usage(&store.db, id.as_ref()));
                    }
                    Input::ThreadDetails(id, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::sessions::thread_details(&store.db, &id));
                    }
                    Input::Controls(thread, reply) => {
                        if reply.is_closed() { continue; }
                        let _ = reply.send(crate::controls::snapshot(&store.db, &thread));
                    }
                    Input::Context(thread, reply) => {
                        if reply.is_closed() { continue; }
                        let result = match &context {
                            Some(ctx) => {
                                let catalog = ctx.catalog.lock().unwrap().clone();
                                let tools = ctx.tools.lock().unwrap().clone();
                                crate::runtime::context_snapshot_from(
                                    &store.db,
                                    ctx.executor.as_ref(),
                                    &catalog,
                                    &tools,
                                    &thread,
                                )
                            }
                            None => Err(anyhow::anyhow!("reader context unavailable")),
                        };
                        let _ = reply.send(result);
                    }
                    Input::MetadataSnapshot(session, thread, tracked, reply) => {
                        if reply.is_closed() { continue; }
                        let result = (|| {
                            ensure!(tracked.len() <= 1024, "too many tracked submissions");
                            let ctx = context.as_ref().context("reader context unavailable")?;
                            let catalog = ctx.catalog.lock().unwrap().clone();
                            let tools = ctx.tools.lock().unwrap().clone();
                            let _snapshot = store.db.unchecked_transaction()?;
                            let sequence = crate::runtime::durable_sequence(&store.db)?;
                            let context = crate::runtime::context_snapshot_from(
                                &store.db,
                                ctx.executor.as_ref(),
                                &catalog,
                                &tools,
                                &thread,
                            )?;
                            let controls = crate::controls::snapshot(&store.db, &thread)?;
                            let threads = crate::sessions::thread_details(&store.db, &session)?;
                            let jobs = crate::jobs::list(&store.db, &session)?;
                            let queue = crate::jobs::queue_snapshot_in_tx(
                                &store.db,
                                &thread,
                                &tracked,
                                sequence,
                            )?;
                            let session = crate::sessions::session(&store.db, &session)?;
                            Ok(MetadataSnapshot {
                                sequence,
                                context,
                                controls,
                                threads,
                                jobs,
                                queue,
                                session,
                            })
                        })();
                        let _ = reply.send(result);
                    }
                    Input::Close(reply) => { let _ = reply.send(()); break; }
                }
            }
        })?;
        initialized
            .await
            .context("history reader initialization stopped")??;
        Ok(Self {
            tx,
            thread: Arc::new(Mutex::new(Some(thread))),
        })
    }

    pub(crate) async fn entry_text(
        &self,
        thread: ThreadId,
        sequence: i64,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::Entry(
                thread,
                sequence,
                offset,
                limit.clamp(4, 65536),
                tx,
            ))
            .await?;
        rx.await?
    }

    pub(crate) async fn tool_output(
        &self,
        operation: OperationId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::ToolOutput(operation, offset, limit, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn tool_input(&self, operation: OperationId) -> anyhow::Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::ToolArguments(operation, tx)).await?;
        rx.await?
    }

    pub(crate) async fn view(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> anyhow::Result<View> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::View(thread, before, limit, tx)).await?;
        rx.await?
    }

    pub(crate) async fn transcript(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> anyhow::Result<View> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::Transcript(thread, before, limit, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn transcript_after(
        &self,
        thread: Option<ThreadId>,
        after: i64,
        limit: usize,
    ) -> anyhow::Result<View> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::TranscriptAfter(thread, after, limit, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn transcript_around(
        &self,
        thread: Option<ThreadId>,
        around: i64,
        before_limit: usize,
        after_limit: usize,
    ) -> anyhow::Result<View> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::TranscriptAround(
                thread,
                around,
                before_limit,
                after_limit,
                tx,
            ))
            .await?;
        rx.await?
    }

    pub(crate) async fn artifact(
        &self,
        id: ArtifactId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<String> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Artifact(id, offset, limit, tx)).await?;
        rx.await?
    }

    pub(crate) async fn attachment(&self, id: ArtifactId) -> anyhow::Result<AttachmentData> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Attachment(id, tx)).await?;
        rx.await?
    }

    pub(crate) async fn workflow_query(
        &self,
        session: SessionId,
        query: WorkflowQuery,
    ) -> anyhow::Result<WorkflowQueryResult> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::WorkflowQuery(session, query, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn jobs(&self, session: SessionId) -> anyhow::Result<Vec<JobSummary>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Jobs(session, tx)).await?;
        rx.await?
    }

    pub(crate) async fn queue(&self, thread: ThreadId) -> anyhow::Result<Vec<QueuedInput>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Queue(thread, tx)).await?;
        rx.await?
    }

    pub(crate) async fn queue_snapshot(
        &self,
        thread: ThreadId,
        tracked: Vec<CommandId>,
    ) -> anyhow::Result<QueueSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::QueueSnapshot(thread, tracked, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn job_output(
        &self,
        job: JobId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::JobOutput(job, offset, limit, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn approval_options(
        &self,
        operation: OperationId,
        revision: i64,
    ) -> anyhow::Result<ApprovalOptions> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::ApprovalOptions(operation, revision, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn sessions(&self, query: SessionQuery) -> anyhow::Result<SessionPage> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Sessions(query, tx)).await?;
        rx.await?
    }

    pub(crate) async fn session(&self, session: SessionId) -> anyhow::Result<SessionSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Session(session, tx)).await?;
        rx.await?
    }

    pub(crate) async fn usage(&self, session: Option<SessionId>) -> anyhow::Result<UsageSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Usage(session, tx)).await?;
        rx.await?
    }

    pub(crate) async fn thread_details(
        &self,
        session: SessionId,
    ) -> anyhow::Result<Vec<ThreadDetails>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::ThreadDetails(session, tx)).await?;
        rx.await?
    }

    pub(crate) async fn controls(&self, thread: ThreadId) -> anyhow::Result<ControlSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Controls(thread, tx)).await?;
        rx.await?
    }

    pub(crate) async fn context(&self, thread: ThreadId) -> anyhow::Result<ContextSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Input::Context(thread, tx)).await?;
        rx.await?
    }

    pub(crate) async fn metadata_snapshot(
        &self,
        session: SessionId,
        thread: ThreadId,
        tracked: Vec<CommandId>,
    ) -> anyhow::Result<MetadataSnapshot> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Input::MetadataSnapshot(session, thread, tracked, tx))
            .await?;
        rx.await?
    }

    pub(crate) async fn close(&self) -> anyhow::Result<()> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Input::Close(tx)).await.is_ok() {
            let _ = rx.await;
        }
        let thread = self
            .thread
            .lock()
            .map_err(|_| anyhow::anyhow!("history reader join lock poisoned"))?
            .take();
        if let Some(thread) = thread {
            tokio::task::spawn_blocking(move || {
                thread
                    .join()
                    .map_err(|_| anyhow::anyhow!("history reader panicked"))
            })
            .await??;
        }
        Ok(())
    }
}
