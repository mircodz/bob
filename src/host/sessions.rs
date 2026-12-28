use crate::application::{self, Application, LaunchOptions, SessionSelection};
use crate::core::memory::{
    resolve_workspace_meta, select_prompt_memories, MemoryRepository, MemoryScope,
    SqliteMemoryRepository, CONTEXT_CHARS, MAX_MEMORY_CHARS,
};
use crate::host::dto::{
    BootstrapDto, ImageAttachmentInput, LiveSnapshotDto, LspServerHealthDto, LspStatusEventDto,
    MemoryItemDto, MemorySnapshotDto, OpenedSessionDto, PreviewSessionDto, ProviderAuthEventDto,
    ReadonlyTickDto, SessionListDto, SessionStatusEventDto, StorageStatsDto, TraceManifestDto,
    WorkspaceGroupDto,
};
use crate::kernel::{
    ApprovalOptions, ArtifactId, AttachmentData, Command, CommandId, ContentSearchPage,
    ContentSearchQuery, Diagnosis, Handle, ImageAttachment, JobId, MetadataSnapshot, OperationId,
    PermissionGrant, PermissionMode, Receipt, SessionCatalog, SessionId, SessionPage, SessionQuery,
    SessionSnapshot, SessionTrace, Stats, ThreadId, ThreadState, ThreadTurn, View,
};
use crate::provider::ProviderService;
use crate::services::Services;
use crate::types::ReasoningEffort;
use anyhow::{anyhow, Context, Result};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Mutex};
use tokio::task::JoinHandle;

pub const PAGE_LIMIT: usize = 80;
const MAX_FULL_TEXT_BYTES: usize = 512 * 1024;
const FULL_TEXT_CHUNK: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub enum HostEvent {
    Live(LiveSnapshotDto),
    SessionStatus(SessionStatusEventDto),
    ReadonlyTick(ReadonlyTickDto),
    LspStatus(LspStatusEventDto),
    ProviderAuth(ProviderAuthEventDto),
    OpenBrowser {
        session_id: String,
        url: String,
        generation: String,
        operation_id: String,
    },
}

pub struct LiveSessionInfo {
    pub session_id: SessionId,
    pub session_workspace: String,
    pub workspace: PathBuf,
    pub services: Arc<Services>,
    pub handle: Handle,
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

pub struct SessionHost {
    pub database: PathBuf,
    pub default_workspace: PathBuf,
    catalog: Arc<StdMutex<Option<SessionCatalog>>>,
    sessions: Mutex<HashMap<String, ActiveSession>>,
    open_gens: Mutex<HashMap<String, u64>>,
    next_gen: AtomicU64,
    shutting_down: AtomicBool,
    fallback_first_live: bool,
    events_tx: broadcast::Sender<HostEvent>,
    auth_watcher: Mutex<Option<JoinHandle<()>>>,
}

impl SessionHost {
    pub fn new(database: PathBuf, default_workspace: PathBuf, fallback_first_live: bool) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            database,
            default_workspace,
            catalog: Arc::new(StdMutex::new(None)),
            sessions: Mutex::new(HashMap::new()),
            open_gens: Mutex::new(HashMap::new()),
            next_gen: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
            fallback_first_live,
            events_tx,
            auth_watcher: Mutex::new(None),
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<HostEvent> {
        self.events_tx.subscribe()
    }

    /// Only the desktop can opt a live session into sidebar preview requests.
    pub async fn set_browser_active(
        &self,
        session_id: String,
        generation: String,
        active: bool,
    ) -> Result<()> {
        uuid::Uuid::parse_str(&generation).context("invalid browser generation")?;
        let mut refresh = Vec::new();
        let (services, handle) = {
            let sessions = self.sessions.lock().await;
            let Some(ActiveSession::Live { app, .. }) = sessions.get(&session_id) else {
                if !active {
                    return Ok(());
                }
                return Err(anyhow!("desktop preview requires a live session"));
            };
            if active {
                anyhow::ensure!(!self.is_shutting_down(), "session host is shutting down");
                for (id, other) in sessions.iter() {
                    if let ActiveSession::Live { app, .. } = other {
                        if id != &session_id && app.services.disable_browser(None) {
                            refresh.push(app.handle.clone());
                        }
                    }
                }
                let tx = self.events_sender();
                let token = generation.clone();
                app.services.enable_browser(
                    app.session.thread.clone(),
                    generation.clone(),
                    move |operation_id, url| {
                        tx.send(HostEvent::OpenBrowser {
                            session_id: session_id.clone(),
                            url,
                            generation: token.clone(),
                            operation_id,
                        })
                        .map_err(|_| anyhow!("desktop preview unavailable"))?;
                        Ok(())
                    },
                );
            } else if !app.services.disable_browser(Some(&generation)) {
                return Ok(());
            }
            (app.services.clone(), app.handle.clone())
        };
        for previous in refresh {
            let _ = previous.refresh_tools().await;
        }
        if let Err(error) = handle.refresh_tools().await {
            services.disable_browser(Some(&generation));
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn emit_event(&self, event: HostEvent) {
        let _ = self.events_tx.send(event);
    }

    pub(crate) fn events_sender(&self) -> broadcast::Sender<HostEvent> {
        self.events_tx.clone()
    }

    pub(crate) async fn set_auth_watcher(&self, handle: JoinHandle<()>) {
        if let Some(prev) = self.auth_watcher.lock().await.replace(handle) {
            prev.abort();
        }
    }

    pub(crate) async fn cancel_auth_watcher(&self) {
        if let Some(prev) = self.auth_watcher.lock().await.take() {
            prev.abort();
        }
    }

    pub(crate) async fn matching_live_session(
        &self,
        session_id: Option<&str>,
        workspace: Option<&str>,
    ) -> Option<LiveSessionInfo> {
        let live = self.live_sessions().await;
        if let Some(sid) = session_id {
            if let Some(found) = live.iter().find(|s| s.session_id.0 == sid) {
                return Some(LiveSessionInfo {
                    session_id: found.session_id.clone(),
                    session_workspace: found.session_workspace.clone(),
                    workspace: found.workspace.clone(),
                    services: found.services.clone(),
                    handle: found.handle.clone(),
                });
            }
        }
        if let Some(ws) = workspace {
            let target = std::fs::canonicalize(ws).ok();
            if let Some(found) = live.iter().find(|s| {
                target.as_deref().is_some_and(|t| t == s.workspace) || s.session_workspace == ws
            }) {
                return Some(LiveSessionInfo {
                    session_id: found.session_id.clone(),
                    session_workspace: found.session_workspace.clone(),
                    workspace: found.workspace.clone(),
                    services: found.services.clone(),
                    handle: found.handle.clone(),
                });
            }
        }
        live.into_iter().next()
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub async fn active_session_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    pub async fn live_sessions(&self) -> Vec<LiveSessionInfo> {
        let guard = self.sessions.lock().await;
        guard
            .values()
            .filter_map(|active| match active {
                ActiveSession::Live { app, .. } => Some(LiveSessionInfo {
                    session_id: app.session.id.clone(),
                    session_workspace: app.session.workspace.clone(),
                    workspace: app.services.workspace().to_path_buf(),
                    services: app.services.clone(),
                    handle: app.handle.clone(),
                }),
                ActiveSession::ReadOnly { .. } => None,
            })
            .collect()
    }

    pub async fn with_catalog<T, F>(&self, f: F) -> Result<T>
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

    pub async fn evict_idle_sessions(&self, max_idle: Duration) {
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

    pub async fn shutdown(&self, delete_empty: bool) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.cancel_auth_watcher().await;
        self.open_gens.lock().await.clear();
        let all: Vec<(String, ActiveSession)> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().collect()
        };
        let mut closed_ids = Vec::with_capacity(all.len());
        let mut set = tokio::task::JoinSet::new();
        for (sid, session) in all {
            closed_ids.push(sid);
            set.spawn(shutdown_session(Some(session)));
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), async move {
            while set.join_next().await.is_some() {}
        })
        .await;
        if delete_empty && !closed_ids.is_empty() {
            let db = self.database.clone();
            let _ = tokio::task::spawn_blocking(move || {
                for sid in closed_ids {
                    let _ = crate::kernel::delete_if_empty(&db, &SessionId(sid));
                }
            })
            .await;
        }
    }

    pub async fn close_session(&self, session_id: String, delete_empty: bool) -> Result<()> {
        let next = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.open_gens.lock().await.insert(session_id.clone(), next);
        let removed = self.sessions.lock().await.remove(&session_id);
        shutdown_session(removed).await;
        if delete_empty {
            let db = self.database.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = crate::kernel::delete_if_empty(&db, &SessionId(session_id));
            })
            .await;
        }
        Ok(())
    }

    pub async fn bootstrap(&self, prune_empty: bool) -> Result<BootstrapDto> {
        let auth = self.provider_auth_status();
        let default_workspace = self.default_workspace.to_string_lossy().into_owned();
        if !self.database.exists() {
            return Ok(BootstrapDto {
                database: self.database.to_string_lossy().into_owned(),
                database_exists: false,
                default_workspace,
                auth,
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
        if prune_empty {
            let prune_db = db.clone();
            let prune_owned = owned.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = crate::kernel::prune_empty_sessions(&prune_db, &prune_owned);
            })
            .await;
        }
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
            auth,
            sessions,
            active_session_ids,
            workspaces,
            workspace_groups,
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

    pub async fn preview_session(&self, session_id: String) -> Result<PreviewSessionDto> {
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

    pub async fn open_session(&self, session_id: String) -> Result<Option<OpenedSessionDto>> {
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
                            app.services.clone(),
                        )),
                        _ => None,
                    }
                }
                None => None,
            }
        };
        if let Some((handle, cached_session, models, services)) = existing_live {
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
            self.emit_event(HostEvent::Live(snap));
            self.emit_event(HostEvent::LspStatus(lsp_status_event(
                &session.id.0,
                &services,
            )));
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
            let mut guard = self.sessions.lock().await;
            match guard.get_mut(&session_id) {
                Some(entry) => {
                    entry.touch();
                    match entry {
                        ActiveSession::ReadOnly {
                            session, warning, ..
                        } => Some((session.as_ref().clone(), warning.clone())),
                        _ => None,
                    }
                }
                None => None,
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

    pub async fn create_session(
        &self,
        workspace: String,
        model: Option<String>,
        reasoning: Option<String>,
        default_if_empty: bool,
    ) -> Result<OpenedSessionDto> {
        let workspace_path = if default_if_empty && workspace.trim().is_empty() {
            self.default_workspace.clone()
        } else {
            PathBuf::from(workspace.trim())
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

    pub async fn fork_session(&self, session_id: String) -> Result<OpenedSessionDto> {
        let db = self.database.clone();
        let sid = SessionId(session_id);
        let forked = tokio::task::spawn_blocking(move || crate::kernel::fork_session(&db, &sid))
            .await
            .context("fork session task failed")??;
        self.open_session(forked.id.0)
            .await?
            .ok_or_else(|| anyhow!("forked session open superseded"))
    }

    pub async fn rename_session(&self, session_id: String, title: String) -> Result<String> {
        let db = self.database.clone();
        let sid = SessionId(session_id.clone());
        let renamed =
            tokio::task::spawn_blocking(move || crate::kernel::rename_session(&db, &sid, &title))
                .await
                .context("rename session task failed")??;
        let mut guard = self.sessions.lock().await;
        if let Some(active) = guard.get_mut(&session_id) {
            match active {
                ActiveSession::Live { app, .. } => app.session.title = renamed.clone(),
                ActiveSession::ReadOnly { session, .. } => session.title = renamed.clone(),
            }
        }
        Ok(renamed)
    }

    pub async fn delete_session(&self, session_id: String) -> Result<bool> {
        let is_read_only = {
            let guard = self.sessions.lock().await;
            matches!(guard.get(&session_id), Some(ActiveSession::ReadOnly { .. }))
        };
        if is_read_only {
            let db = self.database.clone();
            let sid = SessionId(session_id.clone());
            let in_use = tokio::task::spawn_blocking(move || {
                crate::kernel::session_in_use(&db, &sid).unwrap_or(false)
            })
            .await
            .unwrap_or(false);
            if in_use {
                return Err(anyhow!(
                    "session {} is currently open in another bob process; close it there before deleting",
                    session_id
                ));
            }
        }
        self.close_session(session_id.clone(), false).await?;
        let db = self.database.clone();
        let sid = SessionId(session_id);
        tokio::task::spawn_blocking(move || crate::kernel::delete_session(&db, &sid))
            .await
            .context("delete session task failed")?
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
        let watch_sid = sid.clone();
        let watch_session_id = session.id.clone();
        let watch_thread = thread.clone();
        let watch_handle = app.handle.clone();
        let watch_services = app.services.clone();
        let events_tx = self.events_tx.clone();
        let watcher = tokio::spawn(async move {
            let mut last_checked_seq: Option<i64> = None;
            let mut last_status: Option<(String, usize, Option<String>)> = None;
            let mut last_lsp: Option<LspStatusEventDto> = None;
            let mut lsp_tick = tokio::time::interval(Duration::from_secs(1));
            lsp_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            let mut publish_lsp = |force: bool| {
                let ev = lsp_status_event(&watch_sid, &watch_services);
                if force || last_lsp.as_ref() != Some(&ev) {
                    last_lsp = Some(ev.clone());
                    let _ = events_tx.send(HostEvent::LspStatus(ev));
                }
            };

            let mut process_snapshot = true;
            loop {
                if process_snapshot {
                    let snap = rx.borrow_and_update().clone();
                    let dto = LiveSnapshotDto::from_snapshot(watch_sid.clone(), &snap);
                    let _ = events_tx.send(HostEvent::Live(dto));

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
                            root_failed =
                                v.threads.iter().any(|t| {
                                    t.id == watch_thread && t.state == ThreadState::Failed
                                }) || v.error.is_some();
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
                            let _ =
                                events_tx.send(HostEvent::SessionStatus(SessionStatusEventDto {
                                    session_id: watch_sid.clone(),
                                    status: state_tuple.0,
                                    waiting_count: state_tuple.1,
                                    error: state_tuple.2,
                                }));
                        }
                    }
                }

                publish_lsp(false);

                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        process_snapshot = true;
                    }
                    _ = lsp_tick.tick() => {
                        process_snapshot = false;
                    }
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
        let session_id = sid.clone();
        let catalog_slot = self.catalog.clone();
        let db = self.database.clone();
        let events_tx = self.events_tx.clone();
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
                        let _ = events_tx.send(HostEvent::ReadonlyTick(ReadonlyTickDto {
                            session_id: session_id.clone(),
                            sequence: seq,
                        }));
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

    async fn try_live_handle(&self, session_id: Option<&str>) -> Option<Handle> {
        let mut guard = self.sessions.lock().await;
        if let Some(sid) = session_id {
            if let Some(entry) = guard.get_mut(sid) {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Some(app.handle.clone());
                }
            }
            return None;
        }
        if self.fallback_first_live {
            for entry in guard.values_mut() {
                if let ActiveSession::Live { app, .. } = entry {
                    let h = app.handle.clone();
                    entry.touch();
                    return Some(h);
                }
            }
        } else if guard.len() == 1 {
            if let Some(entry) = guard.values_mut().next() {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Some(app.handle.clone());
                }
            }
        }
        None
    }

    async fn try_live_session(&self, session_id: Option<&str>) -> Option<(Handle, SessionId)> {
        let mut guard = self.sessions.lock().await;
        if let Some(sid) = session_id {
            if let Some(entry) = guard.get_mut(sid) {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Some((app.handle.clone(), app.session.id.clone()));
                }
            }
            return None;
        }
        if self.fallback_first_live {
            for entry in guard.values_mut() {
                if let ActiveSession::Live { app, .. } = entry {
                    let pair = (app.handle.clone(), app.session.id.clone());
                    entry.touch();
                    return Some(pair);
                }
            }
        } else if guard.len() == 1 {
            if let Some(entry) = guard.values_mut().next() {
                entry.touch();
                if let ActiveSession::Live { app, .. } = entry {
                    return Some((app.handle.clone(), app.session.id.clone()));
                }
            }
        }
        None
    }

    async fn live_handle(&self, session_id: Option<&str>) -> Result<Handle> {
        let mut guard = self.sessions.lock().await;
        let entry = match session_id {
            Some(sid) => guard.get_mut(sid),
            None if self.fallback_first_live => guard
                .values_mut()
                .find(|s| matches!(s, ActiveSession::Live { .. })),
            None if guard.len() == 1 => guard.values_mut().next(),
            None => None,
        };
        match entry {
            Some(entry) => {
                entry.touch();
                match entry {
                    ActiveSession::Live { app, .. } => Ok(app.handle.clone()),
                    ActiveSession::ReadOnly { .. } => {
                        anyhow::bail!("session is open in read-only inspect mode")
                    }
                }
            }
            None => anyhow::bail!("no active session"),
        }
    }

    async fn live_session(&self, session_id: Option<&str>) -> Result<(Handle, SessionId)> {
        let mut guard = self.sessions.lock().await;
        let entry = match session_id {
            Some(sid) => guard.get_mut(sid),
            None if self.fallback_first_live => guard
                .values_mut()
                .find(|s| matches!(s, ActiveSession::Live { .. })),
            None if guard.len() == 1 => guard.values_mut().next(),
            None => None,
        };
        match entry {
            Some(entry) => {
                entry.touch();
                match entry {
                    ActiveSession::Live { app, .. } => {
                        Ok((app.handle.clone(), app.session.id.clone()))
                    }
                    ActiveSession::ReadOnly { .. } => {
                        anyhow::bail!("session is open in read-only inspect mode")
                    }
                }
            }
            None => anyhow::bail!("no interactive session is open"),
        }
    }

    async fn live_session_with_provider(
        &self,
        session_id: Option<&str>,
    ) -> Result<(Handle, ProviderService, SessionId)> {
        let mut guard = self.sessions.lock().await;
        let entry = match session_id {
            Some(sid) => guard.get_mut(sid),
            None if self.fallback_first_live => guard
                .values_mut()
                .find(|s| matches!(s, ActiveSession::Live { .. })),
            None if guard.len() == 1 => guard.values_mut().next(),
            None => None,
        };
        match entry {
            Some(entry) => {
                entry.touch();
                match entry {
                    ActiveSession::Live { app, .. } => Ok((
                        app.handle.clone(),
                        app.provider.clone(),
                        app.session.id.clone(),
                    )),
                    ActiveSession::ReadOnly { .. } => {
                        anyhow::bail!("session is open in read-only inspect mode")
                    }
                }
            }
            None => anyhow::bail!("no interactive session is open"),
        }
    }

    pub async fn search_content(
        &self,
        query: String,
        workspace: Option<String>,
        session_id: Option<String>,
        thread_id: Option<String>,
        before_sequence: Option<i64>,
        limit: Option<usize>,
    ) -> Result<ContentSearchPage> {
        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            return Ok(ContentSearchPage {
                query: trimmed,
                matches: Vec::new(),
                next_before_sequence: None,
                has_more: false,
            });
        }
        let query = ContentSearchQuery {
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
        self.with_catalog(move |catalog| catalog.search_content(query))
            .await
    }

    pub async fn get_view(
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

    pub async fn get_metadata(
        &self,
        session_id: Option<String>,
        thread_id: String,
        tracked: Option<Vec<String>>,
    ) -> Result<Option<MetadataSnapshot>> {
        let Some((handle, sid)) = self.try_live_session(session_id.as_deref()).await else {
            return Ok(None);
        };
        let tracked_ids: Vec<CommandId> = tracked
            .unwrap_or_default()
            .into_iter()
            .map(CommandId)
            .collect();
        let snapshot = handle
            .metadata_snapshot(sid, ThreadId(thread_id), tracked_ids)
            .await?;
        Ok(Some(snapshot))
    }

    pub async fn get_thread_turns(&self, thread_id: String) -> Result<Vec<ThreadTurn>> {
        let thread = ThreadId(thread_id);
        self.with_catalog(move |catalog| catalog.thread_turns(thread))
            .await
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

    pub async fn get_tool_input(&self, operation_id: String) -> Result<serde_json::Value> {
        let op = OperationId(operation_id);
        self.with_catalog(move |catalog| catalog.tool_input(op))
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

    pub async fn get_artifact(
        &self,
        artifact_id: String,
        offset: usize,
        limit: usize,
    ) -> Result<String> {
        let id = ArtifactId(artifact_id);
        let bounded_limit = limit.clamp(1, 65536);
        self.with_catalog(move |catalog| catalog.artifact(id, offset, bounded_limit))
            .await
    }

    pub async fn get_usage(
        &self,
        session_id: Option<String>,
    ) -> Result<crate::kernel::UsageSnapshot> {
        let sid = session_id.map(SessionId);
        self.with_catalog(move |catalog| catalog.usage(sid)).await
    }

    pub async fn list_models(
        &self,
        session_id: Option<String>,
        refresh: bool,
    ) -> Result<Vec<crate::kernel::ModelInfo>> {
        let (handle, provider, _) = self
            .live_session_with_provider(session_id.as_deref())
            .await?;
        let entries = if refresh {
            // A partial discovery failure still leaves a usable last-known catalog.
            let _ = provider.refresh_catalog().await;
            handle.refresh_models().await?
        } else {
            handle.catalog().await?
        };
        Ok(entries.into_iter().map(|e| e.model).collect())
    }

    pub async fn get_attachment(
        &self,
        session_id: Option<String>,
        attachment_id: String,
    ) -> Result<AttachmentData> {
        let id = ArtifactId(attachment_id);
        if let Some(handle) = self.try_live_handle(session_id.as_deref()).await {
            if let Ok(data) = handle.attachment(id.clone()).await {
                return Ok(data);
            }
        }
        self.with_catalog(move |catalog| catalog.attachment(id))
            .await
    }

    pub async fn get_approval_options(
        &self,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
    ) -> Result<ApprovalOptions> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .approval_options(OperationId(operation_id), revision)
            .await
    }

    pub async fn submit_message(
        &self,
        session_id: Option<String>,
        thread_id: String,
        text: String,
        steer: bool,
        attachments: Option<Vec<ImageAttachmentInput>>,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        let images: Vec<ImageAttachment> = attachments
            .unwrap_or_default()
            .into_iter()
            .map(|a| ImageAttachment {
                media_type: a.media_type,
                filename: a.filename,
                data_base64: a.data_base64,
            })
            .collect();
        let command = if !images.is_empty() {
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
        handle.command(command).await
    }

    pub async fn steer_submission(
        &self,
        session_id: Option<String>,
        submission_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::SteerSubmission {
                id: CommandId::new(),
                submission: CommandId(submission_id),
            })
            .await
    }

    pub async fn recall_submission(
        &self,
        session_id: Option<String>,
        submission_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::RecallSubmission {
                id: CommandId::new(),
                submission: CommandId(submission_id),
            })
            .await
    }

    pub async fn stop_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::StopThread {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
            })
            .await
    }

    pub async fn resume_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::Resume {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
            })
            .await
    }

    pub async fn compact_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        let ctx = handle.context(ThreadId(thread_id.clone())).await?;
        handle
            .command(Command::Compact {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
                expected_revision: ctx.revision,
            })
            .await
    }

    pub async fn clear_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        let ctx = handle.context(ThreadId(thread_id.clone())).await?;
        handle
            .command(Command::ClearContext {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
                expected_epoch: ctx.epoch,
            })
            .await
    }

    pub async fn unwind_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::Unwind {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
            })
            .await
    }

    pub async fn get_job_output(
        &self,
        session_id: Option<String>,
        job_id: String,
    ) -> Result<String> {
        const JOB_OUTPUT_CHUNK: usize = 24_000;
        let job = JobId(job_id);
        if let Ok(handle) = self.live_handle(session_id.as_deref()).await {
            let mut out = String::new();
            let mut offset = 0usize;
            while out.len() < MAX_FULL_TEXT_BYTES {
                let page = handle
                    .job_output(job.clone(), offset, JOB_OUTPUT_CHUNK)
                    .await?;
                out.push_str(&page.text);
                match page.next_offset {
                    Some(next) if next > offset => offset = next,
                    _ => break,
                }
            }
            return Ok(out);
        }
        self.with_catalog(move |catalog| {
            let mut out = String::new();
            let mut offset = 0usize;
            while out.len() < MAX_FULL_TEXT_BYTES {
                let page = catalog.job_output(job.clone(), offset, JOB_OUTPUT_CHUNK)?;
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

    pub async fn stop_job(&self, session_id: Option<String>, job_id: String) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::StopJob {
                id: CommandId::new(),
                job: JobId(job_id),
            })
            .await
    }

    pub async fn background_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
        handle
            .command(Command::Background {
                id: CommandId::new(),
                thread: ThreadId(thread_id),
            })
            .await
    }

    pub async fn decide_approval(
        &self,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        grant: Option<PermissionGrant>,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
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
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        answer: String,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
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
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<Receipt> {
        let handle = self.live_handle(session_id.as_deref()).await?;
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

    pub async fn set_permission_mode(
        &self,
        session_id: Option<String>,
        mode: PermissionMode,
    ) -> Result<Receipt> {
        let (handle, sid) = self.live_session(session_id.as_deref()).await?;
        let session = handle.session(sid.clone()).await?;
        let mut permissions = session.permissions;
        permissions.mode = mode;
        handle
            .command(Command::SetPermissions {
                id: CommandId::new(),
                session: sid,
                permissions,
                expected_revision: session.policy_revision,
            })
            .await
    }

    pub async fn set_yolo(&self, session_id: Option<String>, enabled: bool) -> Result<Receipt> {
        let (handle, sid) = self.live_session(session_id.as_deref()).await?;
        let session = handle.session(sid.clone()).await?;
        let mut policy = session.policy;
        policy.yolo = enabled;
        handle
            .command(Command::SetPolicy {
                id: CommandId::new(),
                session: sid,
                policy,
                expected_revision: session.policy_revision,
            })
            .await
    }

    pub async fn set_model(
        &self,
        session_id: Option<String>,
        thread_id: String,
        model: String,
        reasoning: Option<String>,
    ) -> Result<SessionSnapshot> {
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
        handle.session(sid).await
    }

    fn database_bytes(&self) -> u64 {
        let mut wal = self.database.as_os_str().to_owned();
        wal.push("-wal");
        std::fs::metadata(&self.database).map_or(0, |m| m.len())
            + std::fs::metadata(wal).map_or(0, |m| m.len())
    }

    pub async fn get_storage_stats(&self) -> Result<StorageStatsDto> {
        if !self.database.try_exists()? {
            return Ok(StorageStatsDto::default());
        }
        let (sessions, messages) = self
            .with_catalog(|catalog| catalog.storage_counts())
            .await?;
        Ok(StorageStatsDto {
            database_bytes: self.database_bytes(),
            sessions,
            messages,
        })
    }

    pub async fn get_stats(&self, days: Option<u32>) -> Result<Stats> {
        if !self.database.exists() {
            return Ok(Stats::default());
        }
        self.with_catalog(move |catalog| catalog.stats(days)).await
    }

    pub async fn get_diagnose(&self, session_id: Option<String>) -> Result<Diagnosis> {
        let (handle, sid) = self.live_session(session_id.as_deref()).await?;
        handle.diagnose(sid).await
    }

    pub async fn get_session_trace(
        &self,
        session_id: String,
        thread_id: Option<String>,
    ) -> Result<SessionTrace> {
        if !self.database.exists() {
            anyhow::bail!("session database does not exist yet");
        }
        let sid = SessionId(session_id);
        let tid = thread_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(ThreadId);
        let mut trace = self
            .with_catalog(move |catalog| catalog.session_trace(&sid, tid.as_ref()))
            .await?;
        trace.database_bytes = self.database_bytes();
        Ok(trace)
    }

    pub async fn get_trace_manifest(&self, artifact_id: String) -> Result<TraceManifestDto> {
        let aid = ArtifactId(artifact_id.clone());
        let (raw, system_preview) = self
            .with_catalog(move |catalog| {
                let raw = catalog.artifact(aid, 0, 2 * 1024 * 1024)?;
                let system_preview = serde_json::from_str::<serde_json::Value>(&raw)
                    .ok()
                    .and_then(|val| {
                        let sys_id = val.get("system_artifact")?.as_str()?;
                        catalog
                            .artifact(ArtifactId(sys_id.to_owned()), 0, 2400)
                            .ok()
                            .map(|s| s.chars().take(600).collect::<String>())
                    });
                Ok((raw, system_preview))
            })
            .await?;
        Ok(parse_trace_manifest_with_preview(
            artifact_id,
            &raw,
            system_preview,
        ))
    }

    pub async fn list_memories(&self, workspace: Option<String>) -> Result<MemorySnapshotDto> {
        let db = self.database.clone();
        tokio::task::spawn_blocking(move || {
            let repo = crate::storage::open_memories_store(&db)?;
            build_memory_snapshot(&repo, workspace.as_deref())
        })
        .await
        .context("list memories task panicked")?
    }
}

pub fn lsp_status_event(session_id: &str, services: &Services) -> LspStatusEventDto {
    let servers = services
        .lsp_statuses()
        .into_iter()
        .map(|(name, health)| LspServerHealthDto::from_health(name, &health))
        .collect();
    LspStatusEventDto {
        session_id: session_id.to_owned(),
        servers,
    }
}

pub fn parse_trace_manifest(artifact_id: String, raw: &str) -> TraceManifestDto {
    parse_trace_manifest_with_preview(artifact_id, raw, None)
}

fn parse_trace_manifest_with_preview(
    artifact_id: String,
    raw: &str,
    fetched_system_preview: Option<String>,
) -> TraceManifestDto {
    let mut model = None;
    let mut workspace = None;
    let mut reasoning = None;
    let mut max_tokens = None;
    let mut system_bytes = 0usize;
    let mut messages_count = 0usize;
    let mut tools_count = 0usize;
    let mut tool_names: Vec<String> = Vec::new();
    let mut truncated = raw.len() >= 2 * 1024 * 1024;

    let preview_json = if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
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
            .get("system_bytes")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .or_else(|| val.get("system").and_then(|v| v.as_str()).map(str::len))
            .unwrap_or(0);
        messages_count = val
            .get("messages_count")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .or_else(|| val.get("messages").and_then(|v| v.as_array()).map(Vec::len))
            .unwrap_or(0);
        if let Some(names) = val.get("tool_names").and_then(|v| v.as_array()) {
            tool_names = names
                .iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect();
            tools_count = val
                .get("tools_count")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(tool_names.len());
        } else if let Some(tools) = val.get("tools").and_then(|v| v.as_array()) {
            tools_count = tools.len();
            tool_names = tools
                .iter()
                .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect();
        }
        let system_preview = fetched_system_preview.or_else(|| {
            val.get("system")
                .and_then(|v| v.as_str())
                .map(|s| s.chars().take(600).collect::<String>())
        });
        let summary = serde_json::json!({
            "model": model,
            "workspace": workspace,
            "reasoning": reasoning,
            "max_tokens": max_tokens,
            "system_bytes": system_bytes,
            "messages_count": messages_count,
            "tools_count": tools_count,
            "tool_names": tool_names,
            "system_preview": system_preview,
        });
        serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".to_string())
    } else {
        truncated = true;
        raw.chars().take(8000).collect()
    };

    TraceManifestDto {
        artifact_id,
        model,
        workspace,
        reasoning,
        max_tokens,
        system_bytes,
        messages_count,
        tools_count,
        tool_names,
        preview_json,
        truncated,
    }
}

pub fn build_memory_snapshot(
    repo: &SqliteMemoryRepository,
    workspace: Option<&str>,
) -> Result<MemorySnapshotDto> {
    let active_repo_scope = workspace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|dir| {
            let path = Path::new(dir);
            if path.is_dir() {
                MemoryScope::repo(path).ok()
            } else {
                Some(MemoryScope::Repo(dir.to_owned()))
            }
        });
    let active_repo = match &active_repo_scope {
        Some(MemoryScope::Repo(dir)) => Some(dir.clone()),
        _ => None,
    };

    let all = repo.list_all()?;
    let global_entries: Vec<_> = all
        .iter()
        .filter(|e| matches!(e.scope, MemoryScope::Global))
        .cloned()
        .collect();
    let repo_entries: Vec<_> = match &active_repo_scope {
        Some(scope) => all.iter().filter(|e| &e.scope == scope).cloned().collect(),
        None => Vec::new(),
    };
    let (selected, context_used_chars) = select_prompt_memories(&repo_entries, &global_entries);
    let active_ids: HashSet<i64> = selected.into_iter().map(|e| e.id).collect();

    let entries = all
        .into_iter()
        .map(|entry| {
            let (scope, directory) = match entry.scope {
                MemoryScope::Global => ("global".to_owned(), None),
                MemoryScope::Repo(dir) => ("repo".to_owned(), Some(dir)),
            };
            MemoryItemDto {
                id: entry.id,
                scope,
                directory,
                content: entry.content,
                pinned: entry.pinned,
                enabled: entry.enabled,
                created_at: entry.created_at,
                updated_at: entry.updated_at,
                in_prompt: active_ids.contains(&entry.id),
            }
        })
        .collect();

    Ok(MemorySnapshotDto {
        active_repo,
        context_limit_chars: CONTEXT_CHARS,
        context_used_chars,
        max_entry_chars: MAX_MEMORY_CHARS,
        entries,
    })
}

fn resolve_workspace_groups(page: &SessionPage) -> HashMap<String, WorkspaceGroupDto> {
    let mut map = HashMap::new();
    for s in &page.sessions {
        if s.workspace.is_empty() || map.contains_key(&s.workspace) {
            continue;
        }
        let meta = resolve_workspace_meta(Path::new(&s.workspace));
        map.insert(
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
    map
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

async fn shutdown_session(session: Option<ActiveSession>) {
    match session {
        Some(ActiveSession::Live { app, watcher, .. }) => {
            app.services.disable_browser(None);
            watcher.abort();
            let _ = tokio::time::timeout(Duration::from_secs(3), app.handle.shutdown()).await;
        }
        Some(ActiveSession::ReadOnly { watcher, .. }) => {
            watcher.abort();
        }
        None => {}
    }
}
