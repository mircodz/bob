use crate::dto::{
    BootstrapDto, LiveSnapshotDto, OpenedSessionDto, PreviewSessionDto, ReadonlyTickDto,
    SessionListDto,
};
use anyhow::{anyhow, Context, Result};
use bob::application::{self, Application, LaunchOptions, SessionSelection};
use bob_kernel::{
    ApprovalOptions, Command, CommandId, Diagnosis, JobId, MetadataSnapshot, OperationId,
    PermissionGrant, PermissionMode, Receipt, SessionCatalog, SessionId, SessionPage, SessionQuery,
    SessionSnapshot, Stats, ThreadId, View,
};
use bob_types::ReasoningEffort;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const PAGE_LIMIT: usize = 40;
const MAX_FULL_TEXT_BYTES: usize = 512 * 1024;
const FULL_TEXT_CHUNK: usize = 64 * 1024;

pub struct DesktopState {
    pub database: PathBuf,
    pub default_workspace: PathBuf,
    catalog: Arc<StdMutex<Option<SessionCatalog>>>,
    active: Mutex<Option<ActiveSession>>,
    open_gen: AtomicU64,
}

enum ActiveSession {
    Live {
        session_id: String,
        app: Box<Application>,
        watcher: JoinHandle<()>,
    },
    ReadOnly {
        session_id: String,
        watcher: JoinHandle<()>,
    },
}

impl ActiveSession {
    fn session_id(&self) -> &str {
        match self {
            Self::Live { session_id, .. } | Self::ReadOnly { session_id, .. } => session_id,
        }
    }
}

impl DesktopState {
    pub fn new() -> Result<Self> {
        let explicit = std::env::var_os("BOB_DATABASE").map(PathBuf::from);
        let database = bob::storage::resolve_database(explicit.as_deref(), dirs::home_dir)?;
        let default_workspace = std::env::current_dir()
            .ok()
            .filter(|dir| dir.parent().is_some())
            .map(|dir| {
                let mut cur = dir.as_path();
                while let Some(parent) = cur.parent() {
                    if cur.join(".git").exists() {
                        return cur.to_path_buf();
                    }
                    cur = parent;
                }
                dir
            })
            .or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.parent())
                    .filter(|p| p.is_dir())
                    .map(Path::to_path_buf)
            })
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        Ok(Self {
            database,
            default_workspace,
            catalog: Arc::new(StdMutex::new(None)),
            active: Mutex::new(None),
            open_gen: AtomicU64::new(0),
        })
    }

    async fn with_catalog<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&SessionCatalog) -> Result<T> + Send + 'static,
    {
        let db = self.database.clone();
        let slot = self.catalog.clone();
        tokio::task::spawn_blocking(move || -> Result<T> {
            let mut guard = slot.lock().map_err(|_| anyhow!("catalog mutex poisoned"))?;
            if guard.is_none() {
                *guard = Some(SessionCatalog::open(&db)?);
            }
            let result = f(guard.as_ref().expect("catalog initialized"));
            if result.is_err() {
                *guard = None;
            }
            result
        })
        .await
        .context("catalog read task panicked")?
    }

    pub async fn shutdown(&self) {
        self.open_gen.fetch_add(1, Ordering::SeqCst);
        let previous = self.active.lock().await.take();
        shutdown_session(previous).await;
    }

    pub async fn bootstrap(&self) -> Result<BootstrapDto> {
        let default_workspace = self.default_workspace.to_string_lossy().into_owned();
        if !self.database.exists() {
            return Ok(BootstrapDto {
                database: self.database.to_string_lossy().into_owned(),
                database_exists: false,
                default_workspace,
                sessions: SessionPage {
                    sessions: Vec::new(),
                    next_before: None,
                },
                active_session_ids: Vec::new(),
                workspaces: Vec::new(),
            });
        }
        let db = self.database.clone();
        let (sessions, active_session_ids, workspaces) = self
            .with_catalog(move |catalog| {
                let page = catalog.sessions(SessionQuery {
                    limit: 60,
                    ..Default::default()
                })?;
                let active_ids = active_ids_for(&db, &page);
                let mut seen = BTreeSet::new();
                let mut workspaces = Vec::new();
                for s in &page.sessions {
                    if !s.workspace.is_empty() && seen.insert(s.workspace.clone()) {
                        workspaces.push(s.workspace.clone());
                    }
                }
                Ok((page, active_ids, workspaces))
            })
            .await?;
        Ok(BootstrapDto {
            database: self.database.to_string_lossy().into_owned(),
            database_exists: true,
            default_workspace,
            sessions,
            active_session_ids,
            workspaces,
        })
    }

    pub async fn list_sessions(
        &self,
        search: Option<String>,
        workspace: Option<String>,
        before: Option<i64>,
        limit: Option<usize>,
    ) -> Result<SessionListDto> {
        if !self.database.exists() {
            return Ok(SessionListDto {
                page: SessionPage {
                    sessions: Vec::new(),
                    next_before: None,
                },
                active_session_ids: Vec::new(),
            });
        }
        let db = self.database.clone();
        let limit = limit.unwrap_or(50).clamp(1, 200);
        self.with_catalog(move |catalog| {
            let page = catalog.sessions(SessionQuery {
                search: search.filter(|s| !s.trim().is_empty()),
                workspace: workspace.filter(|s| !s.trim().is_empty()),
                before,
                limit,
            })?;
            let active_session_ids = active_ids_for(&db, &page);
            Ok(SessionListDto {
                page,
                active_session_ids,
            })
        })
        .await
    }

    /// Instant (~1-3ms) read-only preview from the warm SQLite catalog.
    pub async fn preview_session(&self, session_id: String) -> Result<PreviewSessionDto> {
        let db = self.database.clone();
        let sid = SessionId(session_id);
        let active_id = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|a| a.session_id().to_string());
        self.with_catalog(move |catalog| {
            let session = catalog.session(sid.clone())?;
            let view = catalog.transcript(Some(session.thread.clone()), None, PAGE_LIMIT)?;
            let in_use = if active_id.as_deref() == Some(sid.0.as_str()) {
                false
            } else {
                bob_kernel::session_in_use(&db, &sid).unwrap_or(false)
            };
            Ok(PreviewSessionDto {
                session,
                view,
                in_use,
            })
        })
        .await
    }

    /// Attaches live runtime (or read-only Live Inspect fallback).
    /// Returns `Ok(None)` if superseded by a newer session switch before finishing.
    pub async fn open_session(
        &self,
        tauri_app: &AppHandle,
        session_id: String,
    ) -> Result<Option<OpenedSessionDto>> {
        let my_gen = self.open_gen.fetch_add(1, Ordering::SeqCst) + 1;

        let previous = self.active.lock().await.take();
        if let Some(prev) = previous {
            if prev.session_id() == session_id {
                shutdown_session(Some(prev)).await;
            } else {
                tokio::spawn(shutdown_session(Some(prev)));
            }
        }

        if self.open_gen.load(Ordering::SeqCst) != my_gen {
            return Ok(None);
        }

        let db = self.database.clone();
        let sid = SessionId(session_id.clone());
        let (session_snap, in_use) = self
            .with_catalog({
                let db = db.clone();
                let sid = sid.clone();
                move |catalog| {
                    let snap = catalog.session(sid.clone())?;
                    let in_use = bob_kernel::session_in_use(&db, &sid).unwrap_or(false);
                    Ok((snap, in_use))
                }
            })
            .await?;

        if self.open_gen.load(Ordering::SeqCst) != my_gen {
            return Ok(None);
        }

        let workspace_path = PathBuf::from(&session_snap.workspace);
        if in_use || !workspace_path.is_dir() {
            let reason = if in_use {
                "Owned by another bob process (Live Inspect — read-only)".to_string()
            } else {
                format!(
                    "Workspace '{}' is not accessible on disk (read-only inspect)",
                    session_snap.workspace
                )
            };
            return self
                .attach_read_only(tauri_app, session_snap, Some(reason), my_gen)
                .await;
        }

        let options = LaunchOptions {
            database: db.clone(),
            workspace: workspace_path,
            provider: None,
            model: None,
            worker_model: None,
            reasoning: None,
            selection: SessionSelection::Id(sid),
            page_size: PAGE_LIMIT,
        };
        match application::open_with_titles(options, true).await {
            Ok(app) => {
                if self.open_gen.load(Ordering::SeqCst) != my_gen {
                    tokio::spawn(async move {
                        let _ = app.handle.shutdown().await;
                    });
                    return Ok(None);
                }
                self.attach_live(tauri_app, app, my_gen).await
            }
            Err(error) => {
                if self.open_gen.load(Ordering::SeqCst) != my_gen {
                    return Ok(None);
                }
                let warning = format!("Opened in read-only inspect mode ({error:#})");
                self.attach_read_only(tauri_app, session_snap, Some(warning), my_gen)
                    .await
            }
        }
    }

    pub async fn create_session(
        &self,
        tauri_app: &AppHandle,
        workspace: String,
        model: Option<String>,
        reasoning: Option<String>,
    ) -> Result<OpenedSessionDto> {
        let my_gen = self.open_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let previous = self.active.lock().await.take();
        if previous.is_some() {
            tokio::spawn(shutdown_session(previous));
        }

        let workspace_path = PathBuf::from(workspace.trim());
        anyhow::ensure!(
            workspace_path.is_dir(),
            "workspace directory does not exist: {}",
            workspace_path.display()
        );
        let parsed_reasoning = reasoning
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|r| {
                ReasoningEffort::parse(r).ok_or_else(|| anyhow!("unknown reasoning level: {r}"))
            })
            .transpose()?;
        let options = LaunchOptions {
            database: self.database.clone(),
            workspace: workspace_path,
            provider: None,
            model: model.filter(|s| !s.trim().is_empty()),
            worker_model: None,
            reasoning: parsed_reasoning,
            selection: SessionSelection::New,
            page_size: PAGE_LIMIT,
        };
        let app = application::open_with_titles(options, true).await?;
        self.attach_live(tauri_app, app, my_gen)
            .await?
            .ok_or_else(|| anyhow!("session creation superseded"))
    }

    async fn attach_live(
        &self,
        tauri_app: &AppHandle,
        app: Application,
        my_gen: u64,
    ) -> Result<Option<OpenedSessionDto>> {
        let session = app.session.clone();
        let thread = session.thread.clone();
        let (view, metadata) = tokio::join!(
            app.handle
                .transcript(Some(thread.clone()), None, PAGE_LIMIT),
            app.handle
                .metadata_snapshot(session.id.clone(), thread, Vec::new())
        );
        let view = view?;
        let metadata = metadata.ok();
        let models = app.provider.models();

        if self.open_gen.load(Ordering::SeqCst) != my_gen {
            tokio::spawn(async move {
                let _ = app.handle.shutdown().await;
            });
            return Ok(None);
        }

        let mut rx = app.handle.subscribe();
        let emitter = tauri_app.clone();
        let watcher = tokio::spawn(async move {
            let initial = LiveSnapshotDto::from(rx.borrow_and_update().as_ref());
            let _ = emitter.emit("bob:live", &initial);
            while rx.changed().await.is_ok() {
                let dto = LiveSnapshotDto::from(rx.borrow_and_update().as_ref());
                let _ = emitter.emit("bob:live", &dto);
            }
        });

        let sid = session.id.0.clone();
        let mut guard = self.active.lock().await;
        if self.open_gen.load(Ordering::SeqCst) != my_gen {
            watcher.abort();
            tokio::spawn(async move {
                let _ = app.handle.shutdown().await;
            });
            return Ok(None);
        }
        *guard = Some(ActiveSession::Live {
            session_id: sid,
            app: Box::new(app),
            watcher,
        });
        Ok(Some(OpenedSessionDto {
            mode: "live".into(),
            session,
            view,
            metadata,
            models,
            warning: None,
        }))
    }

    async fn attach_read_only(
        &self,
        tauri_app: &AppHandle,
        session: SessionSnapshot,
        warning: Option<String>,
        my_gen: u64,
    ) -> Result<Option<OpenedSessionDto>> {
        let thread = session.thread.clone();
        let view = self
            .with_catalog({
                let thread = thread.clone();
                move |catalog| catalog.transcript(Some(thread), None, PAGE_LIMIT)
            })
            .await?;

        if self.open_gen.load(Ordering::SeqCst) != my_gen {
            return Ok(None);
        }

        let initial_seq = view.sequence;
        let emitter = tauri_app.clone();
        let session_id = session.id.0.clone();
        let catalog_slot = self.catalog.clone();
        let db = self.database.clone();
        let watcher = tokio::spawn(async move {
            let mut last_seq = initial_seq;
            let mut interval = tokio::time::interval(Duration::from_millis(900));
            loop {
                interval.tick().await;
                let slot = catalog_slot.clone();
                let db_clone = db.clone();
                let thread_clone = thread.clone();
                let seq = tokio::task::spawn_blocking(move || {
                    let mut guard = slot.lock().ok()?;
                    if guard.is_none() {
                        *guard = SessionCatalog::open(&db_clone).ok();
                    }
                    guard
                        .as_ref()?
                        .transcript(Some(thread_clone), None, 1)
                        .map(|v| v.sequence)
                        .ok()
                })
                .await
                .ok()
                .flatten();
                if let Some(seq) = seq {
                    if seq != last_seq {
                        last_seq = seq;
                        let _ = emitter.emit(
                            "bob:readonly-tick",
                            &ReadonlyTickDto {
                                session_id: session_id.clone(),
                                sequence: seq,
                            },
                        );
                    }
                }
            }
        });

        let sid = session.id.0.clone();
        let mut guard = self.active.lock().await;
        if self.open_gen.load(Ordering::SeqCst) != my_gen {
            watcher.abort();
            return Ok(None);
        }
        *guard = Some(ActiveSession::ReadOnly {
            session_id: sid,
            watcher,
        });
        Ok(Some(OpenedSessionDto {
            mode: "read_only".into(),
            session,
            view,
            metadata: None,
            models: Vec::new(),
            warning,
        }))
    }

    pub async fn get_view(
        &self,
        thread_id: String,
        before: Option<i64>,
        limit: Option<usize>,
    ) -> Result<View> {
        let limit = limit.unwrap_or(PAGE_LIMIT).clamp(1, 200);
        let thread = ThreadId(thread_id);
        let handle = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(ActiveSession::Live { app, .. }) => Some(app.handle.clone()),
                _ => None,
            }
        };
        if let Some(handle) = handle {
            if let Ok(view) = handle.transcript(Some(thread.clone()), before, limit).await {
                return Ok(view);
            }
        }
        self.with_catalog(move |catalog| catalog.transcript(Some(thread), before, limit))
            .await
    }

    pub async fn get_metadata(&self, thread_id: String) -> Result<Option<MetadataSnapshot>> {
        let (handle, session_id) = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(ActiveSession::Live { app, .. }) => {
                    (app.handle.clone(), app.session.id.clone())
                }
                _ => return Ok(None),
            }
        };
        let snapshot = handle
            .metadata_snapshot(session_id, ThreadId(thread_id), Vec::new())
            .await?;
        Ok(Some(snapshot))
    }

    pub async fn get_entry_text(&self, thread_id: String, sequence: i64) -> Result<String> {
        let thread = ThreadId(thread_id);
        self.with_catalog(move |catalog| {
            let mut out = String::new();
            let mut offset = 0usize;
            while out.len() < MAX_FULL_TEXT_BYTES {
                let page = catalog.entry_text(thread.clone(), sequence, offset, FULL_TEXT_CHUNK)?;
                out.push_str(&page.text);
                match page.next_offset {
                    Some(next) if next > offset => offset = next,
                    _ => break,
                }
            }
            Ok(out)
        })
        .await
    }

    pub async fn get_tool_output(&self, operation_id: String) -> Result<String> {
        let op = OperationId(operation_id);
        self.with_catalog(move |catalog| {
            let mut out = String::new();
            let mut offset = 0usize;
            while out.len() < MAX_FULL_TEXT_BYTES {
                let page = catalog.tool_output(op.clone(), offset, FULL_TEXT_CHUNK)?;
                out.push_str(&page.text);
                match page.next_offset {
                    Some(next) if next > offset => offset = next,
                    _ => break,
                }
            }
            Ok(out)
        })
        .await
    }

    pub async fn get_approval_options(
        &self,
        operation_id: String,
        revision: i64,
    ) -> Result<ApprovalOptions> {
        let handle = self.live_handle().await?;
        handle
            .approval_options(OperationId(operation_id), revision)
            .await
    }

    pub async fn submit_message(
        &self,
        thread_id: String,
        text: String,
        steer: bool,
    ) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        let command = if steer {
            Command::Steer {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
                text,
            }
        } else {
            Command::Submit {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
                text,
            }
        };
        handle.command(command).await
    }

    pub async fn stop_thread(&self, thread_id: String) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        handle
            .command(Command::StopThread {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
            })
            .await
    }

    pub async fn resume_thread(&self, thread_id: String) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        handle
            .command(Command::Resume {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
            })
            .await
    }

    pub async fn compact_thread(&self, thread_id: String) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        let ctx = handle.context(ThreadId(thread_id.clone())).await?;
        handle
            .command(Command::Compact {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
                expected_revision: ctx.revision,
            })
            .await
    }

    pub async fn stop_job(&self, job_id: String) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        handle
            .command(Command::StopJob {
                id: CommandId::new(),
                job: JobId(job_id),
            })
            .await
    }

    pub async fn decide_approval(
        &self,
        operation_id: String,
        revision: i64,
        approve: bool,
        grant: Option<PermissionGrant>,
    ) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        handle
            .command(Command::DecideWithGrant {
                id: CommandId::new(),
                operation: OperationId(operation_id),
                revision,
                approve,
                grant,
            })
            .await
    }

    pub async fn answer_question(
        &self,
        operation_id: String,
        revision: i64,
        answer: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        handle
            .command(Command::AnswerQuestion {
                id: CommandId::new(),
                operation: OperationId(operation_id),
                revision,
                answer,
            })
            .await
    }

    pub async fn decide_plan(
        &self,
        operation_id: String,
        revision: i64,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<Receipt> {
        let handle = self.live_handle().await?;
        handle
            .command(Command::DecidePlan {
                id: CommandId::new(),
                operation: OperationId(operation_id),
                revision,
                approve,
                feedback,
            })
            .await
    }

    pub async fn set_permission_mode(&self, mode: PermissionMode) -> Result<Receipt> {
        let (handle, session_id) = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(ActiveSession::Live { app, .. }) => {
                    (app.handle.clone(), app.session.id.clone())
                }
                _ => anyhow::bail!("no interactive session is open"),
            }
        };
        let session = handle.session(session_id.clone()).await?;
        let mut permissions = session.permissions;
        permissions.mode = mode;
        handle
            .command(Command::SetPermissions {
                id: CommandId::new(),
                session: session_id,
                permissions,
                expected_revision: session.policy_revision,
            })
            .await
    }

    pub async fn set_yolo(&self, enabled: bool) -> Result<Receipt> {
        let (handle, session_id) = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(ActiveSession::Live { app, .. }) => {
                    (app.handle.clone(), app.session.id.clone())
                }
                _ => anyhow::bail!("no interactive session is open"),
            }
        };
        let session = handle.session(session_id.clone()).await?;
        let mut policy = session.policy;
        policy.yolo = enabled;
        handle
            .command(Command::SetPolicy {
                id: CommandId::new(),
                session: session_id,
                policy,
                expected_revision: session.policy_revision,
            })
            .await
    }

    pub async fn set_model(
        &self,
        thread_id: String,
        model: String,
        reasoning: Option<String>,
    ) -> Result<SessionSnapshot> {
        let (handle, provider, session_id) = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(ActiveSession::Live { app, .. }) => (
                    app.handle.clone(),
                    app.provider.clone(),
                    app.session.id.clone(),
                ),
                _ => anyhow::bail!("no interactive session is open"),
            }
        };
        let thread = ThreadId(thread_id);
        let ctx = handle.context(thread.clone()).await?;
        let mut profile = ctx.profile;
        if !model.trim().is_empty() && model != profile.model {
            let qualified = bob::provider::qualify_model_id(&model, &profile.model)?;
            let resolved = provider.ensure_model(&qualified).await?;
            handle.refresh_models().await?;
            profile.model = resolved;
        }
        if let Some(level) = reasoning.as_deref().filter(|s| !s.is_empty()) {
            profile.reasoning = ReasoningEffort::parse(level)
                .ok_or_else(|| anyhow!("unknown reasoning level: {level}"))?;
        }
        handle
            .command(Command::UpdateProfile {
                id: CommandId::new(),
                thread,
                profile,
                expected_revision: ctx.profile_revision,
            })
            .await?;
        handle.session(session_id).await
    }

    pub async fn get_stats(&self, days: Option<u32>) -> Result<Stats> {
        if !self.database.exists() {
            return Ok(Stats::default());
        }
        self.with_catalog(move |catalog| catalog.stats(days)).await
    }

    pub async fn get_diagnose(&self) -> Result<Diagnosis> {
        let (handle, session_id) = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(ActiveSession::Live { app, .. }) => {
                    (app.handle.clone(), app.session.id.clone())
                }
                _ => anyhow::bail!("open an interactive session to run /diagnose"),
            }
        };
        handle.diagnose(session_id).await
    }

    async fn live_handle(&self) -> Result<bob_kernel::Handle> {
        let guard = self.active.lock().await;
        match guard.as_ref() {
            Some(ActiveSession::Live { app, .. }) => Ok(app.handle.clone()),
            Some(ActiveSession::ReadOnly { .. }) => {
                anyhow::bail!("session is open in read-only inspect mode")
            }
            None => anyhow::bail!("no active session"),
        }
    }
}

fn active_ids_for(db: &Path, page: &SessionPage) -> Vec<String> {
    page.sessions
        .iter()
        .filter(|s| bob_kernel::session_in_use(db, &s.id).unwrap_or(false))
        .map(|s| s.id.0.clone())
        .collect()
}

async fn shutdown_session(session: Option<ActiveSession>) {
    match session {
        Some(ActiveSession::Live { app, watcher, .. }) => {
            watcher.abort();
            let _ = app.handle.shutdown().await;
        }
        Some(ActiveSession::ReadOnly { watcher, .. }) => {
            watcher.abort();
        }
        None => {}
    }
}
