use crate::application::{self, Application, LaunchOptions, SessionSelection};
use crate::kernel::{
    ArtifactId, Command, CommandId, ContentSearchPage, ContentSearchQuery, Handle, ImageAttachment,
    JobId, LiveAttempt, LiveSnapshot, MetadataSnapshot, ModelActivity, ModelInfo, OperationId,
    PermissionGrant, PermissionMode, SessionCatalog, SessionId, SessionPage, SessionQuery,
    SessionSnapshot, Stats, ThreadId, ThreadState, View,
};
use crate::provider::ProviderService;
use crate::types::ReasoningEffort;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use bob_p2p::{PeerContext, RpcHandler};
use bob_rpc::{
    ImageAttachmentInput, MachineInfo, RpcEvent, RpcRequest, RpcResponse, PROTOCOL_VERSION,
};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Mutex};
use tokio::task::JoinHandle;

const PAGE_LIMIT: usize = 80;
const MAX_FULL_TEXT_BYTES: usize = 512 * 1024;
const FULL_TEXT_CHUNK: usize = 64 * 1024;
const MAX_GIT_DIFF_BYTES: usize = 256 * 1024;
const IDLE_EVICT_SECS: u64 = 30 * 60;

#[derive(Clone, Debug, Serialize)]
struct WorkspaceGroupDto {
    group_key: String,
    group_name: String,
    workspace_label: Option<String>,
    branch: Option<String>,
    is_worktree: bool,
}

#[derive(Clone, Debug, Serialize)]
struct BootstrapDto {
    database: String,
    database_exists: bool,
    default_workspace: String,
    sessions: SessionPage,
    active_session_ids: Vec<String>,
    workspaces: Vec<String>,
    workspace_groups: HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize)]
struct SessionListDto {
    page: SessionPage,
    active_session_ids: Vec<String>,
    workspace_groups: HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize)]
struct PreviewSessionDto {
    session: SessionSnapshot,
    view: View,
    in_use: bool,
}

#[derive(Clone, Debug, Serialize)]
struct OpenedSessionDto {
    mode: String,
    session: SessionSnapshot,
    view: View,
    metadata: Option<MetadataSnapshot>,
    models: Vec<ModelInfo>,
    warning: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct ReasoningPreviewDto {
    block_id: String,
    text: String,
}

#[derive(Clone, Debug, Serialize)]
struct LiveAttemptDto {
    thread: String,
    run: String,
    operation: String,
    revision: u64,
    activity: String,
    text: String,
    reasoning: Vec<ReasoningPreviewDto>,
    truncated: bool,
    elapsed_ms: u64,
    compacting: bool,
    stopping: bool,
    settled_sequence: Option<i64>,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct LiveSnapshotDto {
    session_id: String,
    instance: String,
    revision: u64,
    sequence: i64,
    attempts: Vec<LiveAttemptDto>,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct SessionStatusEventDto {
    session_id: String,
    status: String,
    waiting_count: usize,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct ReadonlyTickDto {
    session_id: String,
    sequence: i64,
}

#[derive(Clone, Debug, Serialize)]
struct GitFileDto {
    path: String,
    status: String,
    staged: bool,
    unstaged: bool,
    untracked: bool,
}

#[derive(Clone, Debug, Serialize)]
struct GitStatusDto {
    is_repo: bool,
    branch: String,
    ahead: u32,
    behind: u32,
    files: Vec<GitFileDto>,
}

impl From<&LiveAttempt> for LiveAttemptDto {
    fn from(attempt: &LiveAttempt) -> Self {
        let activity = match attempt.activity {
            ModelActivity::Waiting => "waiting",
            ModelActivity::Thinking => "thinking",
            ModelActivity::Answering => "answering",
            ModelActivity::ToolCall => "tool_call",
        };
        Self {
            thread: attempt.thread.0.clone(),
            run: attempt.run.0.clone(),
            operation: attempt.operation.0.clone(),
            revision: attempt.revision,
            activity: activity.into(),
            text: attempt.text.clone(),
            reasoning: attempt
                .reasoning
                .iter()
                .map(|r| ReasoningPreviewDto {
                    block_id: r.block_id.clone(),
                    text: r.text.clone(),
                })
                .collect(),
            truncated: attempt.truncated,
            elapsed_ms: attempt.started_at.elapsed().as_millis() as u64,
            compacting: attempt.compacting,
            stopping: attempt.stopping,
            settled_sequence: attempt.settled_sequence,
            error: attempt.error.clone(),
        }
    }
}

impl LiveSnapshotDto {
    fn from_snapshot(session_id: String, snapshot: &LiveSnapshot) -> Self {
        Self {
            session_id,
            instance: snapshot.instance.clone(),
            revision: snapshot.revision,
            sequence: snapshot.sequence,
            attempts: snapshot
                .attempts
                .iter()
                .map(|a| LiveAttemptDto::from(a.as_ref()))
                .collect(),
            error: snapshot.error.clone(),
        }
    }
}

enum ActiveSession {
    Live {
        app: Box<Application>,
        watcher: JoinHandle<()>,
        last_touched: Instant,
    },
    ReadOnly {
        session: Box<SessionSnapshot>,
        warning: Option<String>,
        watcher: JoinHandle<()>,
        last_touched: Instant,
    },
}

impl ActiveSession {
    fn touch(&mut self) {
        match self {
            Self::Live { last_touched, .. } | Self::ReadOnly { last_touched, .. } => {
                *last_touched = Instant::now();
            }
        }
    }

    fn last_touched(&self) -> Instant {
        match self {
            Self::Live { last_touched, .. } | Self::ReadOnly { last_touched, .. } => *last_touched,
        }
    }
}

pub struct DaemonHost {
    pub database: PathBuf,
    pub default_workspace: PathBuf,
    machine_id: String,
    machine_name: String,
    catalog: Arc<StdMutex<Option<SessionCatalog>>>,
    sessions: Mutex<HashMap<String, ActiveSession>>,
    open_gens: Mutex<HashMap<String, u64>>,
    next_gen: AtomicU64,
    shutting_down: AtomicBool,
    events_tx: broadcast::Sender<RpcEvent>,
}

impl DaemonHost {
    pub fn new(
        database: PathBuf,
        default_workspace: PathBuf,
        machine_id: String,
        machine_name: String,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            database,
            default_workspace,
            machine_id,
            machine_name,
            catalog: Arc::new(StdMutex::new(None)),
            sessions: Mutex::new(HashMap::new()),
            open_gens: Mutex::new(HashMap::new()),
            next_gen: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
            events_tx,
        }
    }

    pub async fn active_session_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    pub fn spawn_idle_reaper(self: &Arc<Self>) -> JoinHandle<()> {
        let host = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                interval.tick().await;
                if host.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                host.evict_idle_sessions(Duration::from_secs(IDLE_EVICT_SECS))
                    .await;
            }
        })
    }

    async fn evict_idle_sessions(&self, max_idle: Duration) {
        let now = Instant::now();
        let mut stale = Vec::new();
        {
            let mut guard = self.sessions.lock().await;
            let keys: Vec<String> = guard
                .iter()
                .filter_map(|(k, session)| {
                    if now.duration_since(session.last_touched()) < max_idle {
                        return None;
                    }
                    match session {
                        ActiveSession::Live { app, .. } => {
                            let snap = app.handle.subscribe().borrow().clone();
                            let busy = snap.attempts.iter().any(|a| a.settled_sequence.is_none());
                            (!busy).then(|| k.clone())
                        }
                        ActiveSession::ReadOnly { .. } => Some(k.clone()),
                    }
                })
                .collect();
            for key in keys {
                if let Some(removed) = guard.remove(&key) {
                    stale.push(removed);
                }
            }
        }
        for session in stale {
            shutdown_session(Some(session)).await;
        }
    }

    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.open_gens.lock().await.clear();
        let all: Vec<ActiveSession> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().map(|(_, s)| s).collect()
        };
        let mut set = tokio::task::JoinSet::new();
        for session in all {
            set.spawn(shutdown_session(Some(session)));
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), async move {
            while set.join_next().await.is_some() {}
        })
        .await;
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

    async fn owned_session_ids(&self) -> HashSet<String> {
        self.sessions.lock().await.keys().cloned().collect()
    }

    async fn is_current_gen(&self, session_id: &str, expected: u64) -> bool {
        if self.shutting_down.load(Ordering::SeqCst) {
            return false;
        }
        self.open_gens.lock().await.get(session_id) == Some(&expected)
    }

    async fn try_live_handle(&self, session_id: Option<&str>) -> Option<Handle> {
        let mut guard = self.sessions.lock().await;
        if let Some(id) = session_id {
            if let Some(entry) = guard.get_mut(id) {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Some(app.handle.clone());
                }
            }
            return None;
        }
        for entry in guard.values_mut() {
            if let ActiveSession::Live { app, .. } = entry {
                let h = app.handle.clone();
                entry.touch();
                return Some(h);
            }
        }
        None
    }

    async fn live_handle(&self, session_id: Option<&str>) -> Result<Handle> {
        self.try_live_handle(session_id)
            .await
            .ok_or_else(|| anyhow!("session is not open in live mode"))
    }

    async fn try_live_session(&self, session_id: Option<&str>) -> Option<(Handle, SessionId)> {
        let mut guard = self.sessions.lock().await;
        if let Some(id) = session_id {
            if let Some(entry) = guard.get_mut(id) {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Some((app.handle.clone(), app.session.id.clone()));
                }
            }
            return None;
        }
        for entry in guard.values_mut() {
            if let ActiveSession::Live { app, .. } = entry {
                let pair = (app.handle.clone(), app.session.id.clone());
                entry.touch();
                return Some(pair);
            }
        }
        None
    }

    async fn live_session(&self, session_id: Option<&str>) -> Result<(Handle, SessionId)> {
        self.try_live_session(session_id)
            .await
            .ok_or_else(|| anyhow!("session is not open in live mode"))
    }

    async fn live_session_with_provider(
        &self,
        session_id: Option<&str>,
    ) -> Result<(Handle, ProviderService, SessionId)> {
        let mut guard = self.sessions.lock().await;
        if let Some(id) = session_id {
            if let Some(entry) = guard.get_mut(id) {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Ok((
                        app.handle.clone(),
                        app.provider.clone(),
                        app.session.id.clone(),
                    ));
                }
            }
            bail!("session is not open in live mode");
        }
        for entry in guard.values_mut() {
            if let ActiveSession::Live { app, .. } = entry {
                let triple = (
                    app.handle.clone(),
                    app.provider.clone(),
                    app.session.id.clone(),
                );
                entry.touch();
                return Ok(triple);
            }
        }
        bail!("session is not open in live mode")
    }

    fn machine_info(&self) -> MachineInfo {
        MachineInfo {
            machine_id: self.machine_id.clone(),
            machine_name: self.machine_name.clone(),
            os: std::env::consts::OS.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }
    }

    async fn bootstrap(&self) -> Result<BootstrapDto> {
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
                workspace_groups: HashMap::new(),
            });
        }
        let db = self.database.clone();
        let owned = self.owned_session_ids().await;
        let (sessions, active_session_ids, workspaces, workspace_groups) = self
            .with_catalog(move |catalog| {
                let page = catalog.sessions(SessionQuery {
                    limit: 60,
                    exclude_empty: true,
                    ..Default::default()
                })?;
                let active_ids = external_active_ids_for(&db, &page, &owned);
                let mut seen = BTreeSet::new();
                let mut workspaces = Vec::new();
                for s in &page.sessions {
                    if !s.workspace.is_empty() && seen.insert(s.workspace.clone()) {
                        workspaces.push(s.workspace.clone());
                    }
                }
                let groups = resolve_workspace_groups(&page);
                Ok((page, active_ids, workspaces, groups))
            })
            .await?;
        Ok(BootstrapDto {
            database: self.database.to_string_lossy().into_owned(),
            database_exists: true,
            default_workspace,
            sessions,
            active_session_ids,
            workspaces,
            workspace_groups,
        })
    }

    async fn list_sessions(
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
                workspace_groups: HashMap::new(),
            });
        }
        let db = self.database.clone();
        let owned = self.owned_session_ids().await;
        let limit = limit.unwrap_or(50).clamp(1, 200);
        self.with_catalog(move |catalog| {
            let page = catalog.sessions(SessionQuery {
                search: search.filter(|s| !s.trim().is_empty()),
                workspace: workspace.filter(|s| !s.trim().is_empty()),
                before,
                limit,
                exclude_empty: true,
            })?;
            let active_session_ids = external_active_ids_for(&db, &page, &owned);
            let workspace_groups = resolve_workspace_groups(&page);
            Ok(SessionListDto {
                page,
                active_session_ids,
                workspace_groups,
            })
        })
        .await
    }

    async fn preview_session(&self, session_id: String) -> Result<PreviewSessionDto> {
        let db = self.database.clone();
        let owned = self.sessions.lock().await.contains_key(&session_id);
        let sid = SessionId(session_id);
        self.with_catalog(move |catalog| {
            let session = catalog.session(sid.clone())?;
            let view = catalog.transcript(Some(session.thread.clone()), None, PAGE_LIMIT)?;
            let in_use = if owned {
                false
            } else {
                crate::kernel::session_in_use(&db, &sid).unwrap_or(false)
            };
            Ok(PreviewSessionDto {
                session,
                view,
                in_use,
            })
        })
        .await
    }

    async fn close_session(&self, session_id: String) -> Result<()> {
        let next = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.open_gens.lock().await.insert(session_id.clone(), next);
        let removed = self.sessions.lock().await.remove(&session_id);
        shutdown_session(removed).await;
        let db = self.database.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = crate::kernel::delete_if_empty(&db, &SessionId(session_id));
        })
        .await;
        Ok(())
    }

    async fn open_session(&self, session_id: String) -> Result<Option<OpenedSessionDto>> {
        let existing_live = {
            let mut guard = self.sessions.lock().await;
            match guard.get_mut(&session_id) {
                Some(entry) => {
                    entry.touch();
                    match entry {
                        ActiveSession::Live { app, .. } => Some((
                            app.handle.clone(),
                            app.session.clone(),
                            app.provider.models(),
                        )),
                        ActiveSession::ReadOnly { .. } => None,
                    }
                }
                None => None,
            }
        };
        if let Some((handle, cached_session, models)) = existing_live {
            let session = handle
                .session(cached_session.id.clone())
                .await
                .unwrap_or(cached_session);
            let thread = session.thread.clone();
            let (view, metadata) = tokio::join!(
                handle.transcript(Some(thread.clone()), None, PAGE_LIMIT),
                handle.metadata_snapshot(session.id.clone(), thread, Vec::new())
            );
            let rx = handle.subscribe();
            let snap = LiveSnapshotDto::from_snapshot(session.id.0.clone(), rx.borrow().as_ref());
            if let Ok(val) = serde_json::to_value(&snap) {
                let _ = self.events_tx.send(RpcEvent::Live(val));
            }
            return Ok(Some(OpenedSessionDto {
                mode: "live".into(),
                session,
                view: view?,
                metadata: metadata.ok(),
                models,
                warning: None,
            }));
        }

        let existing_ro = {
            let guard = self.sessions.lock().await;
            match guard.get(&session_id) {
                Some(ActiveSession::ReadOnly {
                    session, warning, ..
                }) => Some((session.as_ref().clone(), warning.clone())),
                _ => None,
            }
        };
        if let Some((session, warning)) = existing_ro {
            let db = self.database.clone();
            let sid = session.id.clone();
            let still_in_use = tokio::task::spawn_blocking(move || {
                crate::kernel::session_in_use(&db, &sid).unwrap_or(false)
            })
            .await
            .unwrap_or(true);
            let workspace_ok = PathBuf::from(&session.workspace).is_dir();
            if still_in_use || !workspace_ok {
                let thread = session.thread.clone();
                let view = self
                    .with_catalog(move |c| c.transcript(Some(thread), None, PAGE_LIMIT))
                    .await?;
                return Ok(Some(OpenedSessionDto {
                    mode: "read_only".into(),
                    session,
                    view,
                    metadata: None,
                    models: Vec::new(),
                    warning,
                }));
            }
            let removed = self.sessions.lock().await.remove(&session_id);
            shutdown_session(removed).await;
        }

        let my_gen = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.open_gens
            .lock()
            .await
            .insert(session_id.clone(), my_gen);

        let db = self.database.clone();
        let sid = SessionId(session_id.clone());
        let (session_snap, in_use) = self
            .with_catalog({
                let db = db.clone();
                let sid = sid.clone();
                move |catalog| {
                    let snap = catalog.session(sid.clone())?;
                    let in_use = crate::kernel::session_in_use(&db, &sid).unwrap_or(false);
                    Ok((snap, in_use))
                }
            })
            .await?;

        if !self.is_current_gen(&session_id, my_gen).await {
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
                .attach_read_only(session_snap, Some(reason), my_gen)
                .await;
        }

        let options = LaunchOptions {
            database: db,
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
                if !self.is_current_gen(&session_id, my_gen).await {
                    tokio::spawn(async move {
                        let _ = app.handle.shutdown().await;
                    });
                    return Ok(None);
                }
                self.attach_live(app, my_gen).await
            }
            Err(error) => {
                if !self.is_current_gen(&session_id, my_gen).await {
                    return Ok(None);
                }
                let warning = format!("Opened in read-only inspect mode ({error:#})");
                self.attach_read_only(session_snap, Some(warning), my_gen)
                    .await
            }
        }
    }

    async fn create_session(
        &self,
        workspace: String,
        model: Option<String>,
        reasoning: Option<String>,
    ) -> Result<OpenedSessionDto> {
        let trimmed = workspace.trim();
        let workspace_path = if trimmed.is_empty() {
            self.default_workspace.clone()
        } else {
            PathBuf::from(trimmed)
        };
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
        let sid = app.session.id.0.clone();
        let my_gen = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.open_gens.lock().await.insert(sid, my_gen);
        self.attach_live(app, my_gen)
            .await?
            .ok_or_else(|| anyhow!("session creation superseded"))
    }

    async fn attach_live(&self, app: Application, my_gen: u64) -> Result<Option<OpenedSessionDto>> {
        let session = app.session.clone();
        let sid = session.id.0.clone();
        let thread = session.thread.clone();
        let (view, metadata) = tokio::join!(
            app.handle
                .transcript(Some(thread.clone()), None, PAGE_LIMIT),
            app.handle
                .metadata_snapshot(session.id.clone(), thread.clone(), Vec::new())
        );
        let view = view?;
        let metadata = metadata.ok();
        let models = app.provider.models();

        if !self.is_current_gen(&sid, my_gen).await {
            tokio::spawn(async move {
                let _ = app.handle.shutdown().await;
            });
            return Ok(None);
        }

        let mut rx = app.handle.subscribe();
        let events_tx = self.events_tx.clone();
        let watch_sid = sid.clone();
        let watch_session_id = session.id.clone();
        let watch_thread = thread.clone();
        let watch_handle = app.handle.clone();
        let watcher = tokio::spawn(async move {
            let mut last_checked_seq: Option<i64> = None;
            let mut last_status: Option<(String, usize, Option<String>)> = None;
            loop {
                let snap = rx.borrow_and_update().clone();
                let dto = LiveSnapshotDto::from_snapshot(watch_sid.clone(), &snap);
                if let Ok(val) = serde_json::to_value(&dto) {
                    let _ = events_tx.send(RpcEvent::Live(val));
                }

                let has_active_attempt = snap
                    .attempts
                    .iter()
                    .any(|attempt| attempt.settled_sequence.is_none());

                let next_state = if let Some(err_text) = snap.error.clone() {
                    Some(("failed".to_string(), 0usize, Some(err_text)))
                } else if last_checked_seq != Some(snap.sequence) {
                    last_checked_seq = Some(snap.sequence);
                    let (v, m) = tokio::join!(
                        watch_handle.transcript(Some(watch_thread.clone()), None, 1),
                        watch_handle.metadata_snapshot(
                            watch_session_id.clone(),
                            watch_thread.clone(),
                            Vec::new()
                        )
                    );
                    let (
                        mut root_waiting,
                        mut child_waiting,
                        mut any_working,
                        mut root_failed,
                        mut view_err,
                    ) = (0usize, 0usize, has_active_attempt, false, None);
                    if let Ok(v) = v {
                        root_waiting += v.decisions.len();
                        child_waiting = v
                            .threads
                            .iter()
                            .filter(|t| t.id != watch_thread && t.needs_approval)
                            .count();
                        any_working |= v.threads.iter().any(|t| {
                            matches!(t.state, ThreadState::Active | ThreadState::Stopping)
                        });
                        root_failed = v
                            .threads
                            .iter()
                            .any(|t| t.id == watch_thread && t.state == ThreadState::Failed)
                            || v.error.is_some();
                        view_err = v.error;
                    }
                    if let Ok(m) = m {
                        root_waiting += m.controls.questions.len() + m.controls.plans.len();
                    }
                    let total_waiting = root_waiting + child_waiting;
                    if total_waiting > 0 {
                        Some(("waiting".to_string(), total_waiting, None))
                    } else if any_working {
                        Some(("working".to_string(), 0, None))
                    } else if root_failed {
                        Some(("failed".to_string(), 0, view_err))
                    } else {
                        Some(("idle".to_string(), 0, None))
                    }
                } else if has_active_attempt {
                    if last_status.as_ref().is_some_and(|s| s.0 == "waiting") {
                        None
                    } else {
                        Some(("working".to_string(), 0usize, None))
                    }
                } else {
                    None
                };

                if let Some(state_tuple) = next_state {
                    if last_status.as_ref() != Some(&state_tuple) {
                        last_status = Some(state_tuple.clone());
                        if let Ok(val) = serde_json::to_value(SessionStatusEventDto {
                            session_id: watch_sid.clone(),
                            status: state_tuple.0,
                            waiting_count: state_tuple.1,
                            error: state_tuple.2,
                        }) {
                            let _ = events_tx.send(RpcEvent::SessionStatus(val));
                        }
                    }
                }

                if rx.changed().await.is_err() {
                    break;
                }
            }
        });

        let previous = {
            let mut guard = self.sessions.lock().await;
            if !self.is_current_gen(&sid, my_gen).await {
                watcher.abort();
                tokio::spawn(async move {
                    let _ = app.handle.shutdown().await;
                });
                return Ok(None);
            }
            guard.insert(
                sid,
                ActiveSession::Live {
                    app: Box::new(app),
                    watcher,
                    last_touched: Instant::now(),
                },
            )
        };
        if previous.is_some() {
            tokio::spawn(shutdown_session(previous));
        }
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
        session: SessionSnapshot,
        warning: Option<String>,
        my_gen: u64,
    ) -> Result<Option<OpenedSessionDto>> {
        let sid = session.id.0.clone();
        let thread = session.thread.clone();
        let view = self
            .with_catalog({
                let thread = thread.clone();
                move |catalog| catalog.transcript(Some(thread), None, PAGE_LIMIT)
            })
            .await?;

        if !self.is_current_gen(&sid, my_gen).await {
            return Ok(None);
        }

        let initial_seq = view.sequence;
        let events_tx = self.events_tx.clone();
        let session_id = sid.clone();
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
                        if let Ok(val) = serde_json::to_value(ReadonlyTickDto {
                            session_id: session_id.clone(),
                            sequence: seq,
                        }) {
                            let _ = events_tx.send(RpcEvent::ReadonlyTick(val));
                        }
                    }
                }
            }
        });

        let previous = {
            let mut guard = self.sessions.lock().await;
            if !self.is_current_gen(&sid, my_gen).await {
                watcher.abort();
                return Ok(None);
            }
            guard.insert(
                sid,
                ActiveSession::ReadOnly {
                    session: Box::new(session.clone()),
                    warning: warning.clone(),
                    watcher,
                    last_touched: Instant::now(),
                },
            )
        };
        if previous.is_some() {
            tokio::spawn(shutdown_session(previous));
        }
        Ok(Some(OpenedSessionDto {
            mode: "read_only".into(),
            session,
            view,
            metadata: None,
            models: Vec::new(),
            warning,
        }))
    }

    async fn get_view(
        &self,
        session_id: Option<String>,
        thread_id: String,
        before: Option<i64>,
        after: Option<i64>,
        around: Option<i64>,
        limit: Option<usize>,
    ) -> Result<View> {
        let limit = limit.unwrap_or(PAGE_LIMIT).clamp(1, 100);
        let thread = ThreadId(thread_id);
        let handle = self.try_live_handle(session_id.as_deref()).await;
        if let Some(target) = around {
            let half = (limit / 2).clamp(10, 60);
            if let Some(handle) = handle {
                if let Ok(view) = handle
                    .transcript_around(Some(thread.clone()), target, half, half)
                    .await
                {
                    return Ok(view);
                }
            }
            return self
                .with_catalog(move |catalog| {
                    catalog.transcript_around(Some(thread), target, half, half)
                })
                .await;
        }
        if let Some(after_seq) = after {
            if let Some(handle) = handle {
                if let Ok(view) = handle
                    .transcript_after(Some(thread.clone()), after_seq, limit)
                    .await
                {
                    return Ok(view);
                }
            }
            return self
                .with_catalog(move |catalog| {
                    catalog.transcript_after(Some(thread), after_seq, limit)
                })
                .await;
        }
        if let Some(handle) = handle {
            if let Ok(view) = handle.transcript(Some(thread.clone()), before, limit).await {
                return Ok(view);
            }
        }
        self.with_catalog(move |catalog| catalog.transcript(Some(thread), before, limit))
            .await
    }

    async fn dispatch(&self, peer: PeerContext, req: RpcRequest) -> Result<serde_json::Value> {
        match req {
            RpcRequest::Ping => Ok(serde_json::json!({
                "pong": true,
                "machine_id": self.machine_id,
                "device": peer.device.name,
            })),
            RpcRequest::GetMachineInfo => Ok(serde_json::to_value(self.machine_info())?),
            RpcRequest::GetBootstrap => Ok(serde_json::to_value(self.bootstrap().await?)?),
            RpcRequest::ListSessions {
                search,
                workspace,
                before,
                limit,
            } => Ok(serde_json::to_value(
                self.list_sessions(search, workspace, before, limit).await?,
            )?),
            RpcRequest::SearchContent {
                query,
                workspace,
                session_id,
                thread_id,
                before_sequence,
                limit,
            } => {
                let trimmed = query.trim().to_owned();
                if trimmed.is_empty() {
                    return Ok(serde_json::to_value(ContentSearchPage {
                        query: trimmed,
                        matches: Vec::new(),
                        next_before_sequence: None,
                        has_more: false,
                    })?);
                }
                let q = ContentSearchQuery {
                    query: trimmed,
                    workspace: workspace
                        .map(|w| w.trim().to_owned())
                        .filter(|w| !w.is_empty()),
                    session: session_id
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .map(SessionId),
                    thread: thread_id
                        .map(|t| t.trim().to_owned())
                        .filter(|t| !t.is_empty())
                        .map(ThreadId),
                    before_sequence,
                    limit: limit.unwrap_or(30).clamp(1, 100),
                };
                let page = self.with_catalog(move |c| c.search_content(q)).await?;
                Ok(serde_json::to_value(page)?)
            }
            RpcRequest::PreviewSession { session_id } => Ok(serde_json::to_value(
                self.preview_session(session_id).await?,
            )?),
            RpcRequest::OpenSession { session_id } => {
                Ok(serde_json::to_value(self.open_session(session_id).await?)?)
            }
            RpcRequest::CloseSession { session_id } => {
                self.close_session(session_id).await?;
                Ok(serde_json::Value::Null)
            }
            RpcRequest::CreateSession {
                workspace,
                model,
                reasoning,
            } => Ok(serde_json::to_value(
                self.create_session(workspace, model, reasoning).await?,
            )?),
            RpcRequest::GetView {
                session_id,
                thread_id,
                before,
                after,
                around,
                limit,
            } => Ok(serde_json::to_value(
                self.get_view(session_id, thread_id, before, after, around, limit)
                    .await?,
            )?),
            RpcRequest::GetMetadata {
                session_id,
                thread_id,
            } => {
                let Some((handle, sid)) = self.try_live_session(session_id.as_deref()).await else {
                    return Ok(serde_json::Value::Null);
                };
                let snap = handle
                    .metadata_snapshot(sid, ThreadId(thread_id), Vec::new())
                    .await?;
                Ok(serde_json::to_value(snap)?)
            }
            RpcRequest::GetThreadTurns { thread_id } => {
                let thread = ThreadId(thread_id);
                let turns = self.with_catalog(move |c| c.thread_turns(thread)).await?;
                Ok(serde_json::to_value(turns)?)
            }
            RpcRequest::GetEntryText {
                thread_id,
                sequence,
            } => {
                let thread = ThreadId(thread_id);
                let text = self
                    .with_catalog(move |c| {
                        let mut out = String::new();
                        let mut offset = 0usize;
                        while out.len() < MAX_FULL_TEXT_BYTES {
                            let page =
                                c.entry_text(thread.clone(), sequence, offset, FULL_TEXT_CHUNK)?;
                            out.push_str(&page.text);
                            match page.next_offset {
                                Some(next) if next > offset => offset = next,
                                _ => break,
                            }
                        }
                        Ok(out)
                    })
                    .await?;
                Ok(serde_json::to_value(text)?)
            }
            RpcRequest::GetToolOutput { operation_id } => {
                let op = OperationId(operation_id);
                let text = self
                    .with_catalog(move |c| {
                        let mut out = String::new();
                        let mut offset = 0usize;
                        while out.len() < MAX_FULL_TEXT_BYTES {
                            let page = c.tool_output(op.clone(), offset, FULL_TEXT_CHUNK)?;
                            out.push_str(&page.text);
                            match page.next_offset {
                                Some(next) if next > offset => offset = next,
                                _ => break,
                            }
                        }
                        Ok(out)
                    })
                    .await?;
                Ok(serde_json::to_value(text)?)
            }
            RpcRequest::GetAttachment {
                session_id,
                attachment_id,
            } => {
                let id = ArtifactId(attachment_id);
                if let Some(handle) = self.try_live_handle(session_id.as_deref()).await {
                    if let Ok(data) = handle.attachment(id.clone()).await {
                        return Ok(serde_json::to_value(data)?);
                    }
                }
                let data = self.with_catalog(move |c| c.attachment(id)).await?;
                Ok(serde_json::to_value(data)?)
            }
            RpcRequest::GetApprovalOptions {
                session_id,
                operation_id,
                revision,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let opts = handle
                    .approval_options(OperationId(operation_id), revision)
                    .await?;
                Ok(serde_json::to_value(opts)?)
            }
            RpcRequest::SubmitMessage {
                session_id,
                thread_id,
                text,
                steer,
                attachments,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let images: Vec<ImageAttachment> = attachments
                    .unwrap_or_default()
                    .into_iter()
                    .map(|a: ImageAttachmentInput| ImageAttachment {
                        media_type: a.media_type,
                        filename: a.filename,
                        data_base64: a.data_base64,
                    })
                    .collect();
                let cmd = if !images.is_empty() {
                    if steer {
                        Command::SteerWithAttachments {
                            id: CommandId::new(),
                            thread: ThreadId(thread_id),
                            text,
                            attachments: images,
                        }
                    } else {
                        Command::SubmitWithAttachments {
                            id: CommandId::new(),
                            thread: ThreadId(thread_id),
                            text,
                            attachments: images,
                        }
                    }
                } else if steer {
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
                Ok(serde_json::to_value(handle.command(cmd).await?)?)
            }
            RpcRequest::SteerSubmission {
                session_id,
                thread_id: _,
                submission_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::SteerSubmission {
                        id: CommandId::new(),
                        submission: CommandId(submission_id),
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::RecallSubmission {
                session_id,
                thread_id: _,
                submission_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::RecallSubmission {
                        id: CommandId::new(),
                        submission: CommandId(submission_id),
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::StopThread {
                session_id,
                thread_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::StopThread {
                        id: CommandId::new(),
                        thread: ThreadId(thread_id),
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::ResumeThread {
                session_id,
                thread_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::Resume {
                        id: CommandId::new(),
                        thread: ThreadId(thread_id),
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::CompactThread {
                session_id,
                thread_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let ctx = handle.context(ThreadId(thread_id.clone())).await?;
                let receipt = handle
                    .command(Command::Compact {
                        id: CommandId::new(),
                        thread: ThreadId(thread_id),
                        expected_revision: ctx.revision,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::ClearThread {
                session_id,
                thread_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let ctx = handle.context(ThreadId(thread_id.clone())).await?;
                let receipt = handle
                    .command(Command::ClearContext {
                        id: CommandId::new(),
                        thread: ThreadId(thread_id),
                        expected_epoch: ctx.epoch,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::UnwindThread {
                session_id,
                thread_id,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::Unwind {
                        id: CommandId::new(),
                        thread: ThreadId(thread_id),
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::GetJobOutput { session_id, job_id } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let job = JobId(job_id);
                let mut out = String::new();
                let mut offset = 0usize;
                while out.len() < MAX_FULL_TEXT_BYTES {
                    let page = handle
                        .job_output(job.clone(), offset, FULL_TEXT_CHUNK)
                        .await?;
                    out.push_str(&page.text);
                    match page.next_offset {
                        Some(next) if next > offset => offset = next,
                        _ => break,
                    }
                }
                Ok(serde_json::to_value(out)?)
            }
            RpcRequest::StopJob { session_id, job_id } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::StopJob {
                        id: CommandId::new(),
                        job: JobId(job_id),
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::DecideApproval {
                session_id,
                operation_id,
                revision,
                approve,
                grant,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let parsed_grant: Option<PermissionGrant> = grant
                    .map(serde_json::from_value)
                    .transpose()
                    .context("invalid permission grant payload")?;
                let receipt = handle
                    .command(Command::DecideWithGrant {
                        id: CommandId::new(),
                        operation: OperationId(operation_id),
                        revision,
                        approve,
                        grant: parsed_grant,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::AnswerQuestion {
                session_id,
                operation_id,
                revision,
                answer,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::AnswerQuestion {
                        id: CommandId::new(),
                        operation: OperationId(operation_id),
                        revision,
                        answer,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::DecidePlan {
                session_id,
                operation_id,
                revision,
                approve,
                feedback,
            } => {
                let handle = self.live_handle(session_id.as_deref()).await?;
                let receipt = handle
                    .command(Command::DecidePlan {
                        id: CommandId::new(),
                        operation: OperationId(operation_id),
                        revision,
                        approve,
                        feedback,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::SetPermissionMode { session_id, mode } => {
                let parsed: PermissionMode =
                    serde_json::from_value(serde_json::Value::String(mode))
                        .context("invalid permission mode")?;
                let (handle, sid) = self.live_session(session_id.as_deref()).await?;
                let session = handle.session(sid.clone()).await?;
                let mut permissions = session.permissions;
                permissions.mode = parsed;
                let receipt = handle
                    .command(Command::SetPermissions {
                        id: CommandId::new(),
                        session: sid,
                        permissions,
                        expected_revision: session.policy_revision,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::SetYolo {
                session_id,
                enabled,
            } => {
                if enabled && !peer.device.allow_yolo {
                    bail!(
                        "YOLO mode is disabled for paired device '{}'",
                        peer.device.name
                    );
                }
                let (handle, sid) = self.live_session(session_id.as_deref()).await?;
                let session = handle.session(sid.clone()).await?;
                let mut policy = session.policy;
                policy.yolo = enabled;
                let receipt = handle
                    .command(Command::SetPolicy {
                        id: CommandId::new(),
                        session: sid,
                        policy,
                        expected_revision: session.policy_revision,
                    })
                    .await?;
                Ok(serde_json::to_value(receipt)?)
            }
            RpcRequest::SetModel {
                session_id,
                thread_id,
                model,
                reasoning,
            } => {
                let (handle, provider, sid) = self
                    .live_session_with_provider(session_id.as_deref())
                    .await?;
                let thread = ThreadId(thread_id);
                let ctx = handle.context(thread.clone()).await?;
                let mut profile = ctx.profile;
                if !model.trim().is_empty() && model != profile.model {
                    let qualified = crate::provider::qualify_model_id(&model, &profile.model)?;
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
                Ok(serde_json::to_value(handle.session(sid).await?)?)
            }
            RpcRequest::GetStats { days } => {
                if !self.database.exists() {
                    return Ok(serde_json::to_value(Stats::default())?);
                }
                let stats = self.with_catalog(move |c| c.stats(days)).await?;
                Ok(serde_json::to_value(stats)?)
            }
            RpcRequest::GetDiagnose { session_id } => {
                let (handle, sid) = self.live_session(session_id.as_deref()).await?;
                Ok(serde_json::to_value(handle.diagnose(sid).await?)?)
            }
            RpcRequest::GetSessionTrace {
                session_id,
                thread_id,
            } => {
                if !self.database.exists() {
                    bail!("session database does not exist yet");
                }
                let sid = SessionId(session_id);
                let tid = thread_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .map(ThreadId);
                let db_path = self.database.clone();
                let mut trace = self
                    .with_catalog(move |c| c.session_trace(&sid, tid.as_ref()))
                    .await?;
                let mut bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
                let mut wal = db_path.into_os_string();
                wal.push("-wal");
                bytes += std::fs::metadata(PathBuf::from(wal))
                    .map(|m| m.len())
                    .unwrap_or(0);
                trace.database_bytes = bytes;
                Ok(serde_json::to_value(trace)?)
            }
            RpcRequest::GetTraceManifest { artifact_id } => {
                let aid = ArtifactId(artifact_id.clone());
                let raw = self
                    .with_catalog(move |c| c.artifact(aid, 0, 2 * 1024 * 1024))
                    .await?;
                let mut model = None;
                let mut workspace = None;
                let mut reasoning = None;
                let mut max_tokens = None;
                let mut system_bytes = 0usize;
                let mut messages_count = 0usize;
                let mut tools_count = 0usize;
                let mut tool_names: Vec<String> = Vec::new();
                let mut truncated = raw.len() >= 2 * 1024 * 1024;
                let preview_json = if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                {
                    model = val
                        .get("model")
                        .and_then(|v| {
                            v.as_str()
                                .or_else(|| v.get("id").and_then(|id| id.as_str()))
                        })
                        .map(str::to_string);
                    workspace = val
                        .get("workspace")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    reasoning = val
                        .get("reasoning")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    max_tokens = val.get("max_tokens").and_then(|v| v.as_u64());
                    system_bytes = val
                        .get("system")
                        .and_then(|v| v.as_str())
                        .map(str::len)
                        .unwrap_or(0);
                    if let Some(msgs) = val.get("messages").and_then(|v| v.as_array()) {
                        messages_count = msgs.len();
                    }
                    if let Some(tools) = val.get("tools").and_then(|v| v.as_array()) {
                        tools_count = tools.len();
                        tool_names = tools
                            .iter()
                            .filter_map(|t| {
                                t.get("name").and_then(|n| n.as_str()).map(str::to_string)
                            })
                            .collect();
                    }
                    let summary = serde_json::json!({
                        "model": model,
                        "workspace": workspace,
                        "reasoning": reasoning,
                        "max_tokens": max_tokens,
                        "system_bytes": system_bytes,
                        "messages_count": messages_count,
                        "tools_count": tools_count,
                        "tool_names": tool_names,
                        "system_preview": val
                            .get("system")
                            .and_then(|v| v.as_str())
                            .map(|s| s.chars().take(600).collect::<String>()),
                    });
                    serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".to_string())
                } else {
                    truncated = true;
                    raw.chars().take(8000).collect()
                };
                Ok(serde_json::json!({
                    "artifact_id": artifact_id,
                    "model": model,
                    "workspace": workspace,
                    "reasoning": reasoning,
                    "max_tokens": max_tokens,
                    "system_bytes": system_bytes,
                    "messages_count": messages_count,
                    "tools_count": tools_count,
                    "tool_names": tool_names,
                    "preview_json": preview_json,
                    "truncated": truncated,
                }))
            }
            RpcRequest::GetGitStatus { workspace } => {
                Ok(serde_json::to_value(git_status_for(&workspace).await)?)
            }
            RpcRequest::GetGitDiff { workspace, path } => Ok(serde_json::to_value(
                git_diff_for(&workspace, path.as_deref()).await,
            )?),
            RpcRequest::ListWorkspaceFiles { workspace, query } => Ok(serde_json::to_value(
                list_files_for(&workspace, &query).await,
            )?),
            RpcRequest::ListMemories { workspace } => {
                let database = self.database.clone();
                let items = tokio::task::spawn_blocking(move || -> Result<serde_json::Value> {
                    use crate::core::memory::MemoryRepository;
                    let repo = crate::storage::open_memories_store(&database)?;
                    let all = repo.list_all()?;
                    Ok(serde_json::json!({
                        "active_workspace": workspace,
                        "items": all,
                    }))
                })
                .await
                .context("list memories task panicked")??;
                Ok(items)
            }
        }
    }
}

#[async_trait]
impl RpcHandler for DaemonHost {
    async fn handle(&self, peer: PeerContext, req: RpcRequest) -> RpcResponse {
        match self.dispatch(peer, req).await {
            Ok(data) => RpcResponse::Ok { data },
            Err(err) => RpcResponse::err(format!("{err:#}")),
        }
    }

    fn subscribe_events(&self) -> broadcast::Receiver<RpcEvent> {
        self.events_tx.subscribe()
    }
}

fn resolve_workspace_groups(page: &SessionPage) -> HashMap<String, WorkspaceGroupDto> {
    let mut groups = HashMap::new();
    for s in &page.sessions {
        if s.workspace.is_empty() || groups.contains_key(&s.workspace) {
            continue;
        }
        let meta = crate::core::memory::resolve_workspace_meta(Path::new(&s.workspace));
        groups.insert(
            s.workspace.clone(),
            WorkspaceGroupDto {
                group_key: meta.group_key,
                group_name: meta.group_name,
                workspace_label: meta.workspace_label,
                branch: meta.branch,
                is_worktree: meta.is_worktree,
            },
        );
    }
    groups
}

async fn shutdown_session(session: Option<ActiveSession>) {
    match session {
        Some(ActiveSession::Live { app, watcher, .. }) => {
            watcher.abort();
            let _ = tokio::time::timeout(Duration::from_secs(3), app.handle.shutdown()).await;
        }
        Some(ActiveSession::ReadOnly { watcher, .. }) => {
            watcher.abort();
        }
        None => {}
    }
}

fn external_active_ids_for(db: &Path, page: &SessionPage, owned: &HashSet<String>) -> Vec<String> {
    page.sessions
        .iter()
        .filter(|s| {
            !owned.contains(&s.id.0) && crate::kernel::session_in_use(db, &s.id).unwrap_or(false)
        })
        .map(|s| s.id.0.clone())
        .collect()
}

async fn run_git(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.current_dir(root)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .ok()
        .and_then(Result::ok)
}

async fn git_status_for(workspace: &str) -> GitStatusDto {
    let empty = GitStatusDto {
        is_repo: false,
        branch: String::new(),
        ahead: 0,
        behind: 0,
        files: Vec::new(),
    };
    let root = PathBuf::from(workspace);
    if !root.is_dir() {
        return empty;
    }
    let Some(out) = run_git(
        &root,
        &[
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-b",
        ],
    )
    .await
    else {
        return empty;
    };
    if !out.status.success() {
        return empty;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut branch = String::new();
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut files = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let main_part = rest.split("...").next().unwrap_or(rest);
            branch = main_part
                .strip_prefix("No commits yet on ")
                .unwrap_or(main_part)
                .trim()
                .to_owned();
            if let Some(bracket) = rest.find('[').and_then(|i| rest[i + 1..].split(']').next()) {
                for seg in bracket.split(',') {
                    let seg = seg.trim();
                    if let Some(n) = seg.strip_prefix("ahead ") {
                        ahead = n.trim().parse().unwrap_or(0);
                    } else if let Some(n) = seg.strip_prefix("behind ") {
                        behind = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let path = line[3..].trim().to_owned();
        files.push(GitFileDto {
            path,
            status: format!("{x}{y}").trim().to_owned(),
            staged: x != ' ' && x != '?',
            unstaged: y != ' ' && y != '?',
            untracked: x == '?' && y == '?',
        });
    }
    GitStatusDto {
        is_repo: true,
        branch,
        ahead,
        behind,
        files,
    }
}

async fn git_diff_for(workspace: &str, path: Option<&str>) -> String {
    let root = PathBuf::from(workspace);
    if !root.is_dir() {
        return String::new();
    }
    let mut args = vec!["-c", "core.quotepath=false", "diff", "HEAD"];
    if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--");
        args.push(p);
    }
    let Some(out) = run_git(&root, &args).await.filter(|o| o.status.success()) else {
        return String::new();
    };
    let slice = &out.stdout[..out.stdout.len().min(MAX_GIT_DIFF_BYTES)];
    String::from_utf8_lossy(slice).into_owned()
}

async fn list_files_for(workspace: &str, query: &str) -> Vec<String> {
    let root = PathBuf::from(workspace);
    if !root.is_dir() {
        return Vec::new();
    }
    let Some(out) = run_git(
        &root,
        &[
            "-c",
            "core.quotepath=false",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .await
    .filter(|o| o.status.success()) else {
        return Vec::new();
    };
    let q = query.trim().to_lowercase();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && (q.is_empty() || line.to_lowercase().contains(&q)))
        .take(40)
        .map(ToOwned::to_owned)
        .collect()
}
