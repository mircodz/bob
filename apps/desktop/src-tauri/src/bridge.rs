use crate::dto::{
    BootstrapDto, ClipboardImageDto, ClipboardReadDto, ConfigFileDto, ConfigFileWriteResultDto,
    GitFileDto, GitStatusDto, ImageAttachmentInput, LiveSnapshotDto, McpServerViewDto,
    McpSnapshotDto, MemoryItemDto, MemorySnapshotDto, OpenedSessionDto, PreviewSessionDto,
    ProviderAuthEntryDto, ProviderAuthStatusDto, ProviderLoginStartDto, ReadonlyTickDto,
    SaveMcpServerInput, SessionListDto, SessionStatusEventDto, TraceManifestDto, VoiceStatusDto,
    WorkspaceDirEntryDto, WorkspaceFileDto, WorkspaceGroupDto,
};
#[cfg(any(target_os = "macos", windows))]
use crate::dto::{VoiceEventDto, VoiceInstallProgressDto, VoiceModelDto};
use anyhow::{anyhow, Context, Result};
use bob::application::{self, Application, LaunchOptions, SessionSelection};
use bob::kernel::{
    ApprovalOptions, ArtifactId, AttachmentData, Command, CommandId, ContentSearchPage,
    ContentSearchQuery, Diagnosis, ImageAttachment, JobId, MetadataSnapshot, OperationId,
    PermissionGrant, PermissionMode, Receipt, SessionCatalog, SessionId, SessionPage, SessionQuery,
    SessionSnapshot, SessionTrace, Stats, ThreadId, ThreadState, ThreadTurn, View,
};
use bob::types::ReasoningEffort;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const PAGE_LIMIT: usize = 80;
const MAX_FULL_TEXT_BYTES: usize = 512 * 1024;
const FULL_TEXT_CHUNK: usize = 64 * 1024;

pub struct DesktopState {
    pub database: PathBuf,
    pub default_workspace: PathBuf,
    catalog: Arc<StdMutex<Option<SessionCatalog>>>,
    sessions: Mutex<HashMap<String, ActiveSession>>,
    open_gens: Mutex<HashMap<String, u64>>,
    next_gen: AtomicU64,
    shutting_down: AtomicBool,
    #[cfg(any(target_os = "macos", windows))]
    voice_recorder: StdMutex<Option<(String, bob::voice::Recorder)>>,
    voice_installing: Arc<StdMutex<Option<String>>>,
    embedded_daemon: Mutex<Option<bob::daemon::EmbeddedDaemonHandle>>,
    pair_watcher: Mutex<Option<JoinHandle<()>>>,
    auth_watcher: Mutex<Option<JoinHandle<()>>>,
}

enum ActiveSession {
    Live {
        app: Box<Application>,
        watcher: JoinHandle<()>,
    },
    ReadOnly {
        session: Box<SessionSnapshot>,
        warning: Option<String>,
        watcher: JoinHandle<()>,
    },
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
            sessions: Mutex::new(HashMap::new()),
            open_gens: Mutex::new(HashMap::new()),
            next_gen: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
            #[cfg(any(target_os = "macos", windows))]
            voice_recorder: StdMutex::new(None),
            voice_installing: Arc::new(StdMutex::new(None)),
            embedded_daemon: Mutex::new(None),
            pair_watcher: Mutex::new(None),
            auth_watcher: Mutex::new(None),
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

    async fn owned_session_ids(&self) -> HashSet<String> {
        self.sessions.lock().await.keys().cloned().collect()
    }

    async fn is_current_gen(&self, session_id: &str, expected: u64) -> bool {
        if self.shutting_down.load(Ordering::SeqCst) {
            return false;
        }
        self.open_gens.lock().await.get(session_id) == Some(&expected)
    }

    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.open_gens.lock().await.clear();
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        if let Some(watcher) = self.auth_watcher.lock().await.take() {
            watcher.abort();
        }
        if let Some(daemon) = self.embedded_daemon.lock().await.take() {
            daemon.stop().await;
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
        }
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
        let db = self.database.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for sid in closed_ids {
                let _ = bob::kernel::delete_if_empty(&db, &SessionId(sid));
            }
        })
        .await;
    }

    pub async fn close_session(&self, session_id: String) -> Result<()> {
        let next = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.open_gens.lock().await.insert(session_id.clone(), next);
        let removed = self.sessions.lock().await.remove(&session_id);
        shutdown_session(removed).await;
        let db = self.database.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = bob::kernel::delete_if_empty(&db, &SessionId(session_id));
        })
        .await;
        Ok(())
    }

    pub async fn bootstrap(&self) -> Result<BootstrapDto> {
        let default_workspace = self.default_workspace.to_string_lossy().into_owned();
        let auth = self.provider_auth_status();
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
        {
            let prune_db = db.clone();
            let prune_owned = owned.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = bob::kernel::prune_empty_sessions(&prune_db, &prune_owned);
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

    /// Instant (~1-3ms) read-only preview from the warm SQLite catalog.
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
                bob::kernel::session_in_use(&db, &sid).unwrap_or(false)
            };
            Ok(PreviewSessionDto {
                session,
                view,
                in_use,
            })
        })
        .await
    }

    /// Attaches live runtime (or read-only Live Inspect fallback) for `session_id`
    /// without shutting down other open tabs.
    /// Returns `Ok(None)` if cancelled by a concurrent close or superseded open for the same ID.
    pub async fn open_session(
        &self,
        tauri_app: &AppHandle,
        session_id: String,
    ) -> Result<Option<OpenedSessionDto>> {
        // Fast path: already open in this Desktop process!
        let existing_live = {
            let guard = self.sessions.lock().await;
            match guard.get(&session_id) {
                Some(ActiveSession::Live { app, .. }) => Some((
                    app.handle.clone(),
                    app.session.clone(),
                    app.provider.models(),
                )),
                _ => None,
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
            let _ = tauri_app.emit("bob:live", &snap);
            return Ok(Some(OpenedSessionDto {
                mode: "live".into(),
                session,
                view: view?,
                metadata: metadata.ok(),
                models,
                warning: None,
            }));
        }

        // If already open in ReadOnly mode, check if we can upgrade to Live; otherwise refresh view.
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
                bob::kernel::session_in_use(&db, &sid).unwrap_or(false)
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
            // Lease freed! Remove the read-only watcher and upgrade below.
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
                    let in_use = bob::kernel::session_in_use(&db, &sid).unwrap_or(false);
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
                if !self.is_current_gen(&session_id, my_gen).await {
                    tokio::spawn(async move {
                        let _ = app.handle.shutdown().await;
                    });
                    return Ok(None);
                }
                self.attach_live(tauri_app, app, my_gen).await
            }
            Err(error) => {
                if !self.is_current_gen(&session_id, my_gen).await {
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
        let sid = app.session.id.0.clone();
        let my_gen = self.next_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.open_gens.lock().await.insert(sid, my_gen);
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
        let emitter = tauri_app.clone();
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
                let _ = emitter.emit("bob:live", &dto);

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
                    // Only report working if not already waiting on a pending child prompt.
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
                        let _ = emitter.emit(
                            "bob:session-status",
                            &SessionStatusEventDto {
                                session_id: watch_sid.clone(),
                                status: state_tuple.0,
                                waiting_count: state_tuple.1,
                                error: state_tuple.2,
                            },
                        );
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
        tauri_app: &AppHandle,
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
        let emitter = tauri_app.clone();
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

    pub async fn read_clipboard(&self) -> Result<ClipboardReadDto> {
        let content = tokio::task::spawn_blocking(bob::clipboard::read)
            .await
            .context("clipboard read task panicked")??;
        Ok(match content {
            bob::clipboard::ClipboardContent::Empty => ClipboardReadDto::Empty,
            bob::clipboard::ClipboardContent::Text(text) => ClipboardReadDto::Text { text },
            bob::clipboard::ClipboardContent::Images(images) => ClipboardReadDto::Images {
                images: images
                    .into_iter()
                    .map(|img| ClipboardImageDto {
                        bytes: img.bytes.len(),
                        data_base64: bob::clipboard::base64_encode(&img.bytes),
                        filename: img.filename,
                        media_type: img.media_type,
                    })
                    .collect(),
            },
        })
    }

    pub async fn read_image_files(&self, paths: Vec<String>) -> Result<Vec<ClipboardImageDto>> {
        let images = tokio::task::spawn_blocking(move || bob::clipboard::read_image_files(&paths))
            .await
            .context("image file read task panicked")??;
        Ok(images
            .into_iter()
            .map(|img| ClipboardImageDto {
                bytes: img.bytes.len(),
                data_base64: bob::clipboard::base64_encode(&img.bytes),
                filename: img.filename,
                media_type: img.media_type,
            })
            .collect())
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
    ) -> Result<Option<MetadataSnapshot>> {
        let Some((handle, sid)) = self.try_live_session(session_id.as_deref()).await else {
            return Ok(None);
        };
        let snapshot = handle
            .metadata_snapshot(sid, ThreadId(thread_id), Vec::new())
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
        Ok(out)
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
        handle.session(sid).await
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
        let db_path = self.database.clone();
        let mut trace = self
            .with_catalog(move |catalog| catalog.session_trace(&sid, tid.as_ref()))
            .await?;
        let mut bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
        let mut wal = db_path.into_os_string();
        wal.push("-wal");
        bytes += std::fs::metadata(PathBuf::from(wal))
            .map(|m| m.len())
            .unwrap_or(0);
        trace.database_bytes = bytes;
        Ok(trace)
    }

    pub async fn get_trace_manifest(&self, artifact_id: String) -> Result<TraceManifestDto> {
        let aid = ArtifactId(artifact_id.clone());
        // Read up to 2 MiB so we can parse full RequestSpec metadata cleanly.
        let raw = self
            .with_catalog(move |catalog| catalog.artifact(aid, 0, 2 * 1024 * 1024))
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

        let preview_json = if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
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
                    .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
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

        Ok(TraceManifestDto {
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
        })
    }

    pub async fn voice_status(&self, workspace: Option<String>) -> Result<VoiceStatusDto> {
        let installing_model = self.voice_installing.lock().ok().and_then(|g| g.clone());
        #[cfg(any(target_os = "macos", windows))]
        {
            let ws = workspace
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| self.default_workspace.clone());
            let status = tokio::task::spawn_blocking(move || bob::voice::inspect(&ws))
                .await
                .context("voice inspect panicked")??;
            Ok(VoiceStatusDto {
                supported: status.supported,
                installed_models: status.installed_models,
                available_models: status
                    .available_models
                    .into_iter()
                    .map(|m| VoiceModelDto {
                        name: m.name,
                        summary: m.summary,
                        bytes: m.bytes,
                        installed: m.installed,
                    })
                    .collect(),
                active_model: status.active_model,
                configured_model: status.configured_model,
                installing_model,
            })
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = workspace;
            Ok(VoiceStatusDto {
                supported: false,
                installed_models: Vec::new(),
                available_models: Vec::new(),
                active_model: None,
                configured_model: None,
                installing_model,
            })
        }
    }

    pub async fn voice_start(
        &self,
        tauri_app: &AppHandle,
        workspace: Option<String>,
    ) -> Result<()> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let ws = workspace
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| self.default_workspace.clone());
            let (model_info, _) = bob::voice::selected(&ws)?;
            let model_key = model_info.name.to_owned();
            let mut guard = self
                .voice_recorder
                .lock()
                .map_err(|_| anyhow!("voice mutex poisoned"))?;
            if let Some((loaded_key, recorder)) = guard.as_ref() {
                if loaded_key == &model_key && recorder.try_start() {
                    return Ok(());
                }
            }
            let emitter = tauri_app.clone();
            let recorder = bob::voice::Recorder::spawn_with_callback(&ws, move |update| {
                let dto = match update {
                    bob::voice::Update::Loading => VoiceEventDto::Loading,
                    bob::voice::Update::Listening => VoiceEventDto::Listening,
                    bob::voice::Update::Level(rms) => VoiceEventDto::Level { rms },
                    bob::voice::Update::Transcribing => VoiceEventDto::Transcribing,
                    bob::voice::Update::Text(text) => VoiceEventDto::Text { text },
                    bob::voice::Update::Idle => VoiceEventDto::Idle,
                    bob::voice::Update::Error(message) => VoiceEventDto::Error { message },
                };
                let _ = emitter.emit("bob:voice-event", &dto);
            })?;
            recorder.start();
            *guard = Some((model_key, recorder));
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (tauri_app, workspace);
            anyhow::bail!("local voice dictation is available on macOS and Windows")
        }
    }

    pub fn voice_stop(&self) -> Result<()> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let guard = self
                .voice_recorder
                .lock()
                .map_err(|_| anyhow!("voice mutex poisoned"))?;
            if let Some((_, recorder)) = guard.as_ref() {
                recorder.stop();
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Ok(())
        }
    }

    pub fn voice_cancel(&self) -> Result<()> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let guard = self
                .voice_recorder
                .lock()
                .map_err(|_| anyhow!("voice mutex poisoned"))?;
            if let Some((_, recorder)) = guard.as_ref() {
                recorder.cancel();
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Ok(())
        }
    }

    pub async fn voice_set_model(
        &self,
        model: String,
        workspace: Option<String>,
    ) -> Result<VoiceStatusDto> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let choice = model.clone();
            tokio::task::spawn_blocking(move || bob::voice::set_model(&choice))
                .await
                .context("set voice model panicked")??;
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
            self.voice_status(workspace).await
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (model, workspace);
            anyhow::bail!("local voice dictation is available on macOS and Windows")
        }
    }

    pub async fn voice_install_model(
        &self,
        tauri_app: &AppHandle,
        model: String,
        workspace: Option<String>,
    ) -> Result<VoiceStatusDto> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let turbo = match model.trim() {
                "base.en" => false,
                "large-v3-turbo" => true,
                other => anyhow::bail!("unknown voice model {other:?}"),
            };
            {
                let mut guard = self
                    .voice_installing
                    .lock()
                    .map_err(|_| anyhow!("voice install mutex poisoned"))?;
                if let Some(active) = guard.as_ref() {
                    anyhow::bail!("already downloading {active}");
                }
                *guard = Some(model.clone());
            }
            let emitter = tauri_app.clone();
            let model_name = model.clone();
            let result = bob::voice::install_with_progress(turbo, None, |phase, done, total| {
                let _ = emitter.emit(
                    "bob:voice-install-progress",
                    &VoiceInstallProgressDto {
                        model: model_name.clone(),
                        phase: phase.to_owned(),
                        done_bytes: done,
                        total_bytes: total,
                        message: None,
                    },
                );
            })
            .await;
            if let Ok(mut guard) = self.voice_installing.lock() {
                *guard = None;
            }
            if let Err(err) = result {
                let _ = tauri_app.emit(
                    "bob:voice-install-progress",
                    &VoiceInstallProgressDto {
                        model,
                        phase: "error".into(),
                        done_bytes: 0,
                        total_bytes: 0,
                        message: Some(format!("{err:#}")),
                    },
                );
                return Err(err);
            }
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
            self.voice_status(workspace).await
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (tauri_app, model, workspace);
            anyhow::bail!("local voice dictation is available on macOS and Windows")
        }
    }

    pub async fn get_git_status(&self, workspace: String) -> Result<GitStatusDto> {
        let root = PathBuf::from(&workspace);
        if !root.is_dir() {
            return Ok(empty_git_status());
        }
        let Some(output) = run_git(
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
            return Ok(empty_git_status());
        };
        if !output.status.success() {
            return Ok(empty_git_status());
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(parse_git_status(&text))
    }

    pub async fn get_git_diff(&self, workspace: String, path: Option<String>) -> Result<String> {
        let root = PathBuf::from(&workspace);
        if !root.is_dir() {
            return Ok(String::new());
        }
        let target = path.as_deref().map(str::trim).filter(|s| !s.is_empty());

        let mut args = vec!["-c", "core.quotepath=false", "diff", "HEAD"];
        if let Some(file) = target {
            args.push("--");
            args.push(file);
        }
        let diff_out = match run_git(&root, &args).await {
            Some(out) if out.status.success() => Some(out.stdout),
            _ => {
                // Repo with no HEAD commit yet: fall back to unstaged + cached diff.
                let mut fallback = vec!["-c", "core.quotepath=false", "diff"];
                if let Some(file) = target {
                    fallback.push("--");
                    fallback.push(file);
                }
                run_git(&root, &fallback)
                    .await
                    .filter(|out| out.status.success())
                    .map(|out| out.stdout)
            }
        };

        if let Some(bytes) = diff_out.filter(|b| !b.is_empty()) {
            return Ok(truncate_utf8_lossy(&bytes, MAX_GIT_DIFF_BYTES));
        }

        // Untracked file preview: read safely within workspace and format as all-added diff.
        if let Some(rel) = target {
            if let Some(preview) = read_untracked_diff(&root, rel) {
                return Ok(preview);
            }
        }
        Ok(String::new())
    }

    pub async fn list_workspace_files(
        &self,
        workspace: String,
        query: String,
    ) -> Result<Vec<String>> {
        let root = PathBuf::from(&workspace);
        if !root.is_dir() {
            return Ok(Vec::new());
        }
        let files = if let Some(out) = run_git(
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
        .filter(|o| o.status.success())
        {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .take(MAX_WORKSPACE_SCAN)
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        } else {
            let root_clone = root.clone();
            tokio::task::spawn_blocking(move || walk_workspace_files(&root_clone))
                .await
                .unwrap_or_default()
        };
        Ok(rank_workspace_files(files, &query, 40))
    }

    pub async fn list_workspace_dir(
        &self,
        workspace: String,
        rel_path: Option<String>,
    ) -> Result<Vec<WorkspaceDirEntryDto>> {
        tokio::task::spawn_blocking(move || {
            read_workspace_dir_entries(Path::new(&workspace), rel_path.as_deref())
        })
        .await
        .context("list workspace dir task failed")?
    }

    pub async fn read_workspace_file(
        &self,
        workspace: String,
        rel_path: String,
    ) -> Result<WorkspaceFileDto> {
        tokio::task::spawn_blocking(move || {
            read_workspace_file_content(Path::new(&workspace), &rel_path)
        })
        .await
        .context("read workspace file task failed")?
    }

    pub async fn list_memories(&self, workspace: Option<String>) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            let repo = bob::storage::open_memories_store(&database)?;
            build_memory_snapshot(&repo, workspace.as_deref())
        })
        .await
        .context("list memories task failed")?
    }

    pub async fn create_memory(
        &self,
        scope: String,
        directory: Option<String>,
        content: String,
        pinned: Option<bool>,
        enabled: Option<bool>,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let target = resolve_memory_scope(&scope, directory.as_deref())?;
            let entry = repo.remember(&target, &content)?;
            if let Some(p) = pinned {
                if p != entry.pinned {
                    repo.set_pinned(entry.id, p)?;
                }
            }
            if let Some(e) = enabled {
                if e != entry.enabled {
                    repo.set_enabled(entry.id, e)?;
                }
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("create memory task failed")?
    }

    pub async fn update_memory(
        &self,
        id: i64,
        content: String,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let updated = repo.update(id, &content)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("update memory task failed")?
    }

    pub async fn set_memory_pinned(
        &self,
        id: i64,
        pinned: bool,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let updated = repo.set_pinned(id, pinned)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("pin memory task failed")?
    }

    pub async fn set_memory_enabled(
        &self,
        id: i64,
        enabled: bool,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let updated = repo.set_enabled(id, enabled)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("toggle memory task failed")?
    }

    pub async fn move_memory_scope(
        &self,
        id: i64,
        scope: String,
        directory: Option<String>,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let target = resolve_memory_scope(&scope, directory.as_deref())?;
            let updated = repo.move_scope(id, &target)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("move memory scope task failed")?
    }

    pub async fn delete_memory(
        &self,
        id: i64,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            repo.delete_by_id(id)?;
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("delete memory task failed")?
    }

    async fn live_mcp_context(
        &self,
        session_id: Option<&str>,
        workspace: Option<&str>,
    ) -> Option<(
        Vec<bob::services::McpStatus>,
        HashMap<String, Vec<String>>,
        PathBuf,
    )> {
        let guard = self.sessions.lock().await;
        if let Some(sid) = session_id {
            if let Some(ActiveSession::Live { app, .. }) = guard.get(sid) {
                return Some((
                    app.services.mcp_statuses(),
                    app.services.mcp_tool_names(),
                    app.services.workspace().to_path_buf(),
                ));
            }
        }
        if let Some(ws) = workspace {
            let target = std::fs::canonicalize(ws).ok();
            for active in guard.values() {
                if let ActiveSession::Live { app, .. } = active {
                    if target
                        .as_deref()
                        .is_some_and(|t| t == app.services.workspace())
                        || app.session.workspace == ws
                    {
                        return Some((
                            app.services.mcp_statuses(),
                            app.services.mcp_tool_names(),
                            app.services.workspace().to_path_buf(),
                        ));
                    }
                }
            }
        }
        for active in guard.values() {
            if let ActiveSession::Live { app, .. } = active {
                return Some((
                    app.services.mcp_statuses(),
                    app.services.mcp_tool_names(),
                    app.services.workspace().to_path_buf(),
                ));
            }
        }
        None
    }

    async fn hot_reload_mcp_sessions(
        &self,
        only_workspace: Option<&str>,
        mode: bob::services::McpReloadMode,
    ) -> Result<()> {
        let target_ws = only_workspace.and_then(|w| std::fs::canonicalize(w).ok());
        let targets: Vec<(Arc<bob::services::Services>, bob::kernel::Handle, PathBuf)> = {
            let guard = self.sessions.lock().await;
            guard
                .values()
                .filter_map(|active| match active {
                    ActiveSession::Live { app, .. } => {
                        let ws = app.services.workspace().to_path_buf();
                        if let Some(filter) = &target_ws {
                            if filter != &ws {
                                return None;
                            }
                        }
                        Some((app.services.clone(), app.handle.clone(), ws))
                    }
                    ActiveSession::ReadOnly { .. } => None,
                })
                .collect()
        };
        for (services, handle, ws) in targets {
            let cfg = tokio::task::spawn_blocking(move || bob::core::config::load_config(&ws))
                .await
                .context("reload config task failed")??;
            services.reload_mcp(&cfg.mcp_servers, mode.clone()).await;
            let _ = handle.refresh_tools().await;
        }
        Ok(())
    }

    pub async fn list_mcp_servers(
        &self,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let live = self
            .live_mcp_context(session_id.as_deref(), workspace.as_deref())
            .await;
        let effective_ws = workspace
            .clone()
            .map(PathBuf::from)
            .or_else(|| live.as_ref().map(|(_, _, ws)| ws.clone()))
            .unwrap_or_else(|| self.default_workspace.clone());
        let has_live_session = live.is_some();
        let (live_statuses, live_tools) = live
            .map(|(s, t, _)| (s, t))
            .unwrap_or_else(|| (Vec::new(), HashMap::new()));

        tokio::task::spawn_blocking(move || {
            let global_path = bob::core::config::global_config_path()?;
            let project_path = if effective_ws.is_dir() {
                bob::core::config::project_config_file(&effective_ws).ok()
            } else {
                None
            };
            let global_servers = bob::core::config::list_mcp_servers().unwrap_or_default();
            let project_servers = if effective_ws.is_dir() {
                bob::core::config::list_project_mcp_servers(&effective_ws).unwrap_or_default()
            } else {
                Vec::new()
            };
            let merged = if effective_ws.is_dir() {
                bob::core::config::load_config(&effective_ws)?.mcp_servers
            } else {
                global_servers.clone()
            };

            let global_names: HashSet<String> =
                global_servers.iter().map(|s| s.name.clone()).collect();
            let project_names: HashSet<String> =
                project_servers.iter().map(|s| s.name.clone()).collect();
            let status_map: HashMap<String, bob::services::McpStatus> = live_statuses
                .into_iter()
                .map(|s| (s.name.clone(), s))
                .collect();

            let servers = merged
                .into_iter()
                .map(|cfg| {
                    let scope = if project_names.contains(&cfg.name) {
                        if global_names.contains(&cfg.name) {
                            "override"
                        } else {
                            "project"
                        }
                    } else {
                        "global"
                    };
                    let status = status_map.get(&cfg.name);
                    let state = match status.map(|s| s.state) {
                        Some(bob::services::McpState::Ready) => "ready",
                        Some(bob::services::McpState::Failed) => "failed",
                        Some(bob::services::McpState::Disconnected) => "disconnected",
                        None => "not_loaded",
                    };
                    let mut tool_names = live_tools.get(&cfg.name).cloned().unwrap_or_default();
                    tool_names.sort();
                    let has_auth = bob::core::auth::mcp::stored_token(&cfg.name).is_some();
                    McpServerViewDto {
                        transport: if cfg.is_http() { "http" } else { "stdio" }.into(),
                        name: cfg.name,
                        scope: scope.into(),
                        command: cfg.command,
                        args: cfg.args,
                        env: cfg.env.into_iter().collect(),
                        url: cfg.url,
                        oauth: cfg.oauth,
                        config_file: cfg.config_file,
                        has_auth,
                        state: state.into(),
                        tools: status.map_or(0, |s| s.tools),
                        tool_names,
                        message: status.and_then(|s| s.message.clone()),
                    }
                })
                .collect();

            Ok(McpSnapshotDto {
                global_config_path: global_path.display().to_string(),
                project_config_path: project_path.map(|p| p.display().to_string()),
                has_live_session,
                servers,
            })
        })
        .await
        .context("list MCP servers task failed")?
    }

    pub async fn save_mcp_server(
        &self,
        input: SaveMcpServerInput,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let name = input.name.trim().to_string();
        anyhow::ensure!(!name.is_empty(), "MCP server name cannot be empty");
        anyhow::ensure!(
            !name.chars().any(char::is_whitespace),
            "MCP server name cannot contain spaces"
        );
        let is_http = input.transport == "http";
        let url = if is_http {
            let u = input.url.as_deref().unwrap_or("").trim().to_string();
            anyhow::ensure!(!u.is_empty(), "HTTP MCP server requires a URL");
            Some(u)
        } else {
            None
        };
        let command = if is_http {
            String::new()
        } else {
            let c = input.command.trim().to_string();
            anyhow::ensure!(!c.is_empty(), "Stdio MCP server requires a command");
            c
        };
        let config_file = input
            .config_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let server = bob::core::config::McpServerConfig {
            name: name.clone(),
            command,
            args: if is_http { Vec::new() } else { input.args },
            env: if is_http { HashMap::new() } else { input.env },
            url,
            oauth: if is_http { input.oauth } else { None },
            config_file,
        };
        let scope = input.scope.clone();
        let prev_name = input
            .previous_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != name)
            .map(ToOwned::to_owned);
        let ws_for_save = workspace
            .clone()
            .unwrap_or_else(|| self.default_workspace.display().to_string());

        tokio::task::spawn_blocking(move || -> Result<()> {
            if scope == "project" || scope == "override" {
                let ws_path = PathBuf::from(&ws_for_save);
                anyhow::ensure!(ws_path.is_dir(), "workspace directory does not exist");
                if let Some(old) = prev_name {
                    let _ = bob::core::config::remove_mcp_server_in_project(&ws_path, &old);
                }
                bob::core::config::add_mcp_server_in_project(&ws_path, server)?;
            } else {
                if let Some(old) = prev_name {
                    let _ = bob::core::config::remove_mcp_server(&old);
                }
                bob::core::config::add_mcp_server(server)?;
            }
            Ok(())
        })
        .await
        .context("save MCP server task failed")??;

        if input.clear_auth {
            let _ = bob::core::auth::AuthStore::remove_credential(&format!("mcp:{name}")).await;
        } else if let Some(token) = input
            .bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            bob::core::auth::mcp::store_static_token(&name, token).await?;
        }

        let only_ws = if input.scope == "project" || input.scope == "override" {
            workspace.as_deref()
        } else {
            None
        };
        self.hot_reload_mcp_sessions(only_ws, bob::services::McpReloadMode::ForceOne(name))
            .await?;
        self.list_mcp_servers(workspace, session_id).await
    }

    pub async fn remove_mcp_server(
        &self,
        name: String,
        scope: String,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let name_clone = name.clone();
        let scope_clone = scope.clone();
        let ws_for_remove = workspace
            .clone()
            .unwrap_or_else(|| self.default_workspace.display().to_string());
        tokio::task::spawn_blocking(move || -> Result<()> {
            if scope_clone == "project" || scope_clone == "override" {
                let ws_path = PathBuf::from(&ws_for_remove);
                bob::core::config::remove_mcp_server_in_project(&ws_path, &name_clone)?;
            } else {
                bob::core::config::remove_mcp_server(&name_clone)?;
            }
            Ok(())
        })
        .await
        .context("remove MCP server task failed")??;

        if scope == "global" {
            let _ = bob::core::auth::AuthStore::remove_credential(&format!("mcp:{name}")).await;
        }
        let only_ws = if scope == "project" || scope == "override" {
            workspace.as_deref()
        } else {
            None
        };
        self.hot_reload_mcp_sessions(only_ws, bob::services::McpReloadMode::Diff)
            .await?;
        self.list_mcp_servers(workspace, session_id).await
    }

    pub async fn reload_mcp_servers(
        &self,
        server_name: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<McpSnapshotDto> {
        let mode = match server_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => bob::services::McpReloadMode::ForceOne(name.to_owned()),
            None => bob::services::McpReloadMode::ForceAll,
        };
        self.hot_reload_mcp_sessions(None, mode).await?;
        self.list_mcp_servers(workspace, session_id).await
    }

    pub async fn read_config_file(
        &self,
        path: String,
        workspace: Option<String>,
    ) -> Result<ConfigFileDto> {
        let ws = workspace
            .map(PathBuf::from)
            .unwrap_or_else(|| self.default_workspace.clone());
        let raw = path.clone();
        tokio::task::spawn_blocking(move || {
            let resolved = bob::core::config::resolve_user_config_path(&raw, Some(ws.as_path()))?;
            let (content, exists) = bob::core::config::read_editable_config_file(&resolved)?;
            Ok(ConfigFileDto {
                path: raw,
                resolved_path: resolved.display().to_string(),
                exists,
                content,
            })
        })
        .await
        .context("read config file task failed")?
    }

    pub async fn write_config_file(
        &self,
        path: String,
        content: String,
        workspace: Option<String>,
        reload_server: Option<String>,
        session_id: Option<String>,
    ) -> Result<ConfigFileWriteResultDto> {
        let ws = workspace
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.default_workspace.clone());
        let raw = path.clone();
        let saved_content = content.clone();
        let (resolved, is_bob_config) = tokio::task::spawn_blocking(move || -> Result<_> {
            let resolved = bob::core::config::resolve_user_config_path(&raw, Some(ws.as_path()))?;
            bob::core::config::write_editable_config_file(&resolved, &saved_content)?;
            let global_cfg = bob::core::config::global_config_path().ok();
            let project_cfg = bob::core::config::project_config_file(&ws).ok();
            let is_bob_cfg = global_cfg.as_deref() == Some(resolved.as_path())
                || project_cfg.as_deref() == Some(resolved.as_path())
                || resolved
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == ".bob.config.toml" || n == "config.toml");
            Ok((resolved, is_bob_cfg))
        })
        .await
        .context("write config file task failed")??;

        let mcp = if let Some(server) = reload_server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.hot_reload_mcp_sessions(
                None,
                bob::services::McpReloadMode::ForceOne(server.to_owned()),
            )
            .await?;
            Some(self.list_mcp_servers(workspace, session_id).await?)
        } else if is_bob_config {
            self.hot_reload_mcp_sessions(None, bob::services::McpReloadMode::Diff)
                .await?;
            Some(self.list_mcp_servers(workspace, session_id).await?)
        } else {
            None
        };

        Ok(ConfigFileWriteResultDto {
            file: ConfigFileDto {
                path,
                resolved_path: resolved.display().to_string(),
                exists: true,
                content,
            },
            mcp,
        })
    }

    async fn try_live_handle(&self, session_id: Option<&str>) -> Option<bob::kernel::Handle> {
        let guard = self.sessions.lock().await;
        if let Some(sid) = session_id {
            match guard.get(sid) {
                Some(ActiveSession::Live { app, .. }) => Some(app.handle.clone()),
                _ => None,
            }
        } else if guard.len() == 1 {
            match guard.values().next() {
                Some(ActiveSession::Live { app, .. }) => Some(app.handle.clone()),
                _ => None,
            }
        } else {
            None
        }
    }

    async fn try_live_session(
        &self,
        session_id: Option<&str>,
    ) -> Option<(bob::kernel::Handle, SessionId)> {
        let guard = self.sessions.lock().await;
        if let Some(sid) = session_id {
            match guard.get(sid) {
                Some(ActiveSession::Live { app, .. }) => {
                    Some((app.handle.clone(), app.session.id.clone()))
                }
                _ => None,
            }
        } else if guard.len() == 1 {
            match guard.values().next() {
                Some(ActiveSession::Live { app, .. }) => {
                    Some((app.handle.clone(), app.session.id.clone()))
                }
                _ => None,
            }
        } else {
            None
        }
    }

    async fn live_handle(&self, session_id: Option<&str>) -> Result<bob::kernel::Handle> {
        let guard = self.sessions.lock().await;
        let entry = match session_id {
            Some(sid) => guard.get(sid),
            None if guard.len() == 1 => guard.values().next(),
            None => None,
        };
        match entry {
            Some(ActiveSession::Live { app, .. }) => Ok(app.handle.clone()),
            Some(ActiveSession::ReadOnly { .. }) => {
                anyhow::bail!("session is open in read-only inspect mode")
            }
            None => anyhow::bail!("no active session"),
        }
    }

    async fn live_session(
        &self,
        session_id: Option<&str>,
    ) -> Result<(bob::kernel::Handle, SessionId)> {
        let guard = self.sessions.lock().await;
        let entry = match session_id {
            Some(sid) => guard.get(sid),
            None if guard.len() == 1 => guard.values().next(),
            None => None,
        };
        match entry {
            Some(ActiveSession::Live { app, .. }) => {
                Ok((app.handle.clone(), app.session.id.clone()))
            }
            Some(ActiveSession::ReadOnly { .. }) => {
                anyhow::bail!("session is open in read-only inspect mode")
            }
            None => anyhow::bail!("no interactive session is open"),
        }
    }

    async fn live_session_with_provider(
        &self,
        session_id: Option<&str>,
    ) -> Result<(
        bob::kernel::Handle,
        bob::provider::ProviderService,
        SessionId,
    )> {
        let guard = self.sessions.lock().await;
        let entry = match session_id {
            Some(sid) => guard.get(sid),
            None if guard.len() == 1 => guard.values().next(),
            None => None,
        };
        match entry {
            Some(ActiveSession::Live { app, .. }) => Ok((
                app.handle.clone(),
                app.provider.clone(),
                app.session.id.clone(),
            )),
            Some(ActiveSession::ReadOnly { .. }) => {
                anyhow::bail!("session is open in read-only inspect mode")
            }
            None => anyhow::bail!("no interactive session is open"),
        }
    }

    async fn has_live_embedded_daemon(&self) -> bool {
        let mut guard = self.embedded_daemon.lock().await;
        if let Some(handle) = guard.as_ref() {
            if handle.is_finished() {
                *guard = None;
                return false;
            }
            return true;
        }
        false
    }

    pub async fn remote_status(&self) -> Result<bob::daemon::RemoteStatusInfo> {
        let embedded = self.has_live_embedded_daemon().await;
        bob::daemon::query_status(embedded).await
    }

    pub async fn remote_start(&self) -> Result<bob::daemon::RemoteStatusInfo> {
        let status = self.remote_status().await?;
        if status.running {
            return Ok(status);
        }
        let handle = bob::daemon::start_embedded(
            self.database.clone(),
            self.default_workspace.clone(),
            None,
        )
        .await?;
        *self.embedded_daemon.lock().await = Some(handle);
        self.remote_status().await
    }

    pub async fn remote_stop(&self) -> Result<bob::daemon::RemoteStatusInfo> {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        if let Some(handle) = self.embedded_daemon.lock().await.take() {
            handle.stop().await;
        } else {
            let _ = bob::daemon::stop_daemon().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.remote_status().await
    }

    pub async fn remote_start_pair(
        &self,
        app: &AppHandle,
        timeout_secs: Option<u64>,
    ) -> Result<bob::daemon::PairTicketInfo> {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        let status = self.remote_status().await?;
        if !status.running {
            self.remote_start().await?;
        }
        let (ticket, rx) = bob::daemon::start_pair_session(timeout_secs.unwrap_or(180)).await?;
        let app_handle = app.clone();
        let watcher = tokio::spawn(async move {
            let payload = match rx.await {
                Ok(Ok(device)) => serde_json::json!({ "kind": "paired", "device": device }),
                Ok(Err(err)) => {
                    let msg = format!("{err:#}");
                    if msg.to_lowercase().contains("expired")
                        || msg.to_lowercase().contains("timed out")
                    {
                        serde_json::json!({ "kind": "timeout" })
                    } else {
                        serde_json::json!({ "kind": "error", "message": msg })
                    }
                }
                Err(_) => serde_json::json!({ "kind": "timeout" }),
            };
            let _ = app_handle.emit("bob:remote-pair-event", payload);
        });
        *self.pair_watcher.lock().await = Some(watcher);
        Ok(ticket)
    }

    pub async fn remote_cancel_pair(&self) -> Result<()> {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        let _ = bob::daemon::cancel_pair_session().await;
        Ok(())
    }

    pub async fn remote_revoke_device(
        &self,
        endpoint_id: String,
    ) -> Result<bob::daemon::RemoteStatusInfo> {
        let _ = bob::daemon::revoke_device(&endpoint_id).await?;
        self.remote_status().await
    }

    pub async fn remote_set_service(&self, enabled: bool) -> Result<bob::daemon::RemoteStatusInfo> {
        if enabled {
            let cli_exe = locate_bob_cli_binary().ok_or_else(|| {
                anyhow!("Could not locate the `bob` CLI binary. Build it (`cargo build -p bob`) or install it into PATH to enable the background service.")
            })?;
            // Stop embedded or existing standalone daemon first so the background service can bind cleanly.
            if let Some(handle) = self.embedded_daemon.lock().await.take() {
                handle.stop().await;
            }
            if bob::daemon::stop_daemon().await.is_ok() {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            bob::daemon::service::install_for_path(&cli_exe)?;
            // Give launchd / systemd a moment to bind daemon.sock.
            for _ in 0..20 {
                if self
                    .remote_status()
                    .await
                    .map(|s| s.running)
                    .unwrap_or(false)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        } else {
            bob::daemon::service::uninstall()?;
            let _ = bob::daemon::stop_daemon().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.remote_status().await
    }

    pub fn provider_auth_status(&self) -> ProviderAuthStatusDto {
        build_provider_auth_status(&self.default_workspace)
    }

    pub async fn provider_start_login(
        &self,
        app: &AppHandle,
        provider: String,
    ) -> Result<ProviderLoginStartDto> {
        if let Some(watcher) = self.auth_watcher.lock().await.take() {
            watcher.abort();
        }
        let provider_id = provider.trim().to_ascii_lowercase();
        let workspace = self.default_workspace.clone();
        let app_handle = app.clone();

        match provider_id.as_str() {
            "copilot" => {
                let device = bob::core::auth::copilot::begin_login().await?;
                let verification_uri = device.verification_uri.clone();
                let user_code = device.user_code.clone();
                let browser_opened = open_external_url(&verification_uri).is_ok();
                let watcher = tokio::spawn(async move {
                    let result = bob::core::auth::copilot::finish_login(&device, || {}).await;
                    emit_provider_auth_result(&app_handle, &workspace, "copilot", result);
                });
                *self.auth_watcher.lock().await = Some(watcher);
                Ok(ProviderLoginStartDto {
                    provider: "copilot".to_string(),
                    flow: "device_code".to_string(),
                    verification_uri,
                    user_code: Some(user_code),
                    browser_opened,
                })
            }
            "openai" => {
                let device = bob::core::auth::openai::begin_login().await?;
                let verification_uri = device.verification_uri.clone();
                let user_code = device.user_code.clone();
                let browser_opened = open_external_url(&verification_uri).is_ok();
                let watcher = tokio::spawn(async move {
                    let result = bob::core::auth::openai::finish_login(&device, || {}).await;
                    emit_provider_auth_result(&app_handle, &workspace, "openai", result);
                });
                *self.auth_watcher.lock().await = Some(watcher);
                Ok(ProviderLoginStartDto {
                    provider: "openai".to_string(),
                    flow: "device_code".to_string(),
                    verification_uri,
                    user_code: Some(user_code),
                    browser_opened,
                })
            }
            "anthropic" => {
                let handle = bob::core::auth::anthropic::begin_login();
                let verification_uri = handle.url.clone();
                let watcher = tokio::spawn(async move {
                    let result = bob::core::auth::anthropic::finish_login(handle).await;
                    emit_provider_auth_result(&app_handle, &workspace, "anthropic", result);
                });
                *self.auth_watcher.lock().await = Some(watcher);
                // Give the local OAuth callback listener a moment to bind before opening the browser.
                tokio::time::sleep(Duration::from_millis(60)).await;
                let browser_opened = open_external_url(&verification_uri).is_ok();
                Ok(ProviderLoginStartDto {
                    provider: "anthropic".to_string(),
                    flow: "oauth_browser".to_string(),
                    verification_uri,
                    user_code: None,
                    browser_opened,
                })
            }
            other => anyhow::bail!(
                "OAuth login is not supported for \"{other}\". Supported: copilot, anthropic, openai."
            ),
        }
    }

    pub async fn provider_cancel_login(&self) -> Result<()> {
        if let Some(watcher) = self.auth_watcher.lock().await.take() {
            watcher.abort();
        }
        Ok(())
    }

    pub async fn provider_set_api_key(
        &self,
        provider: String,
        api_key: String,
        base_url: Option<String>,
    ) -> Result<ProviderAuthStatusDto> {
        let provider_id = provider.trim().to_ascii_lowercase();
        if !matches!(provider_id.as_str(), "anthropic" | "openai" | "deepseek") {
            anyhow::bail!(
                "API keys are supported for anthropic, openai, and deepseek (got \"{provider_id}\")."
            );
        }
        let key = api_key.trim().to_string();
        if key.is_empty() {
            anyhow::bail!("API key cannot be empty.");
        }
        let base_url = base_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        if let Some(ref url) = base_url {
            if !url.starts_with("https://") && !url.starts_with("http://") {
                anyhow::bail!("Base URL must start with http:// or https://");
            }
        }
        let cred = bob::core::auth::Credential::api_key(key, base_url);
        bob::core::auth::AuthStore::set_credential(&provider_id, cred).await?;
        let _ = bob::core::config::set_default_provider_if_unset(&provider_id);
        Ok(self.provider_auth_status())
    }

    pub async fn provider_logout(&self, provider: String) -> Result<ProviderAuthStatusDto> {
        let provider_id = provider.trim().to_ascii_lowercase();
        if !matches!(
            provider_id.as_str(),
            "copilot" | "anthropic" | "openai" | "deepseek"
        ) {
            anyhow::bail!("Unknown provider \"{provider_id}\".");
        }
        bob::core::auth::AuthStore::remove_credential(&provider_id).await?;
        let status = self.provider_auth_status();
        // If we logged out of the currently configured default provider, switch default to another connected provider.
        let configured = bob::core::config::load_config(&self.default_workspace)
            .ok()
            .map(|c| c.provider);
        if configured.as_deref() == Some(provider_id.as_str()) {
            if let Some(next) = status.providers.iter().find(|p| p.connected) {
                let _ = bob::core::config::set_default_model(&next.id, "");
                return Ok(self.provider_auth_status());
            }
        }
        Ok(status)
    }

    pub async fn provider_set_default(&self, provider: String) -> Result<ProviderAuthStatusDto> {
        let provider_id = provider.trim().to_ascii_lowercase();
        if !matches!(
            provider_id.as_str(),
            "copilot" | "anthropic" | "openai" | "deepseek"
        ) {
            anyhow::bail!("Unknown provider \"{provider_id}\".");
        }
        bob::core::config::set_default_model(&provider_id, "")?;
        Ok(self.provider_auth_status())
    }
}

fn emit_provider_auth_result(
    app: &AppHandle,
    workspace: &Path,
    provider: &str,
    result: Result<()>,
) {
    let payload = match result {
        Ok(()) => {
            let _ = bob::core::config::set_default_provider_if_unset(provider);
            let status = build_provider_auth_status(workspace);
            serde_json::json!({
                "kind": "completed",
                "provider": provider,
                "status": status,
            })
        }
        Err(err) => serde_json::json!({
            "kind": "error",
            "provider": provider,
            "message": format!("{err:#}"),
        }),
    };
    let _ = app.emit("bob:provider-auth-event", payload);
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn build_provider_auth_status(default_workspace: &Path) -> ProviderAuthStatusDto {
    let store = bob::core::auth::AuthStore::load();
    let specs: &[(&str, &str, bool, bool, Option<&str>)] = &[
        ("copilot", "GitHub Copilot", true, false, None),
        (
            "anthropic",
            "Claude (Anthropic)",
            true,
            true,
            Some("ANTHROPIC_API_KEY"),
        ),
        (
            "openai",
            "OpenAI (ChatGPT)",
            true,
            true,
            Some("OPENAI_API_KEY"),
        ),
        (
            "deepseek",
            "DeepSeek",
            false,
            true,
            Some("DEEPSEEK_API_KEY"),
        ),
    ];

    let mut providers = Vec::with_capacity(specs.len());
    for &(id, label, supports_oauth, supports_api_key, env_var) in specs {
        let cred = store.get(id).filter(|c| !c.token.is_empty());
        let (connected, method, base_url) = if let Some(c) = cred {
            if c.is_api_key() {
                (
                    true,
                    Some("api_key".to_string()),
                    c.base_url().map(str::to_string),
                )
            } else {
                (true, Some("oauth".to_string()), None)
            }
        } else if env_var.and_then(non_empty_env).is_some() {
            let env_base = if id == "openai" {
                non_empty_env("OPENAI_BASE_URL")
            } else {
                None
            };
            (true, Some("env".to_string()), env_base)
        } else {
            (false, None, None)
        };
        providers.push(ProviderAuthEntryDto {
            id: id.to_string(),
            label: label.to_string(),
            connected,
            method,
            supports_oauth,
            supports_api_key,
            base_url,
        });
    }

    let has_any_auth = providers.iter().any(|p| p.connected);
    let default_provider = if has_any_auth {
        let configured = bob::core::config::load_config(default_workspace)
            .ok()
            .map(|c| c.provider);
        if let Some(ref prov) = configured {
            if providers.iter().any(|p| p.id == *prov && p.connected) {
                configured
            } else {
                providers.iter().find(|p| p.connected).map(|p| p.id.clone())
            }
        } else {
            providers.iter().find(|p| p.connected).map(|p| p.id.clone())
        }
    } else {
        None
    };

    let isolated_home = std::env::var_os("BOB_HOME").is_some_and(|v| !v.is_empty());
    ProviderAuthStatusDto {
        default_provider,
        has_any_auth,
        isolated_home,
        providers,
    }
}

pub fn open_external_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
        anyhow::bail!("Refusing to open non-HTTP URL");
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(trimmed)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to launch browser via open")?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(trimmed)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to launch browser via xdg-open")?;
    }
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to launch browser via rundll32")?;
    }
    Ok(())
}

fn locate_bob_cli_binary() -> Option<PathBuf> {
    let name = if cfg!(windows) { "bob.exe" } else { "bob" };
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo) = manifest
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    {
        candidates.push(repo.join("target/release").join(name));
        candidates.push(repo.join("target/debug").join(name));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".cargo/bin").join(name));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(name));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
}

fn resolve_workspace_groups(page: &SessionPage) -> HashMap<String, WorkspaceGroupDto> {
    let mut map = HashMap::new();
    for s in &page.sessions {
        if s.workspace.is_empty() || map.contains_key(&s.workspace) {
            continue;
        }
        let meta = bob::core::memory::resolve_workspace_meta(Path::new(&s.workspace));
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
            !owned.contains(&s.id.0) && bob::kernel::session_in_use(db, &s.id).unwrap_or(false)
        })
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

const MAX_GIT_DIFF_BYTES: usize = 256 * 1024;
const MAX_WORKSPACE_FILE_BYTES: usize = 512 * 1024;
const MAX_DIR_ENTRIES: usize = 2_000;
const MAX_WORKSPACE_SCAN: usize = 8_000;
const MAX_GIT_FILES: usize = 500;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

fn empty_git_status() -> GitStatusDto {
    GitStatusDto {
        is_repo: false,
        branch: String::new(),
        ahead: 0,
        behind: 0,
        dirty: 0,
        files: Vec::new(),
    }
}

async fn run_git(workspace: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(workspace)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .ok()
        .and_then(Result::ok)
}

fn parse_git_status(porcelain: &str) -> GitStatusDto {
    let mut branch = String::new();
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut files = Vec::new();
    let mut dirty = 0usize;

    for line in porcelain.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            parse_branch_header(rest, &mut branch, &mut ahead, &mut behind);
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = line[3..].trim();
        let path = raw_path
            .rsplit_once(" -> ")
            .map(|(_, dst)| dst)
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();
        let untracked = x == '?' && y == '?';
        let staged = !untracked && x != ' ' && x != '!';
        let unstaged = !untracked && y != ' ' && y != '!';
        let status = if untracked {
            "untracked".to_string()
        } else if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
            "conflict".to_string()
        } else if x == 'R' || y == 'R' {
            "renamed".to_string()
        } else if x == 'A' || y == 'A' {
            "added".to_string()
        } else if x == 'D' || y == 'D' {
            "deleted".to_string()
        } else {
            "modified".to_string()
        };
        dirty += 1;
        if files.len() < MAX_GIT_FILES {
            files.push(GitFileDto {
                path,
                status,
                staged,
                unstaged,
                untracked,
            });
        }
    }

    GitStatusDto {
        is_repo: true,
        branch,
        ahead,
        behind,
        dirty,
        files,
    }
}

fn parse_branch_header(header: &str, branch: &mut String, ahead: &mut u32, behind: &mut u32) {
    let head = header.strip_prefix("No commits yet on ").unwrap_or(header);
    let (main_part, bracket) = match head.split_once(" [") {
        Some((left, right)) => (left, Some(right.trim_end_matches(']'))),
        None => (head, None),
    };
    let name = main_part
        .split_once("...")
        .map(|(local, _)| local)
        .unwrap_or(main_part)
        .trim();
    *branch = if name == "HEAD (no branch)" {
        "detached".to_string()
    } else {
        name.to_string()
    };
    if let Some(info) = bracket {
        for part in info.split(',') {
            let part = part.trim();
            if let Some(n) = part.strip_prefix("ahead ") {
                if let Ok(v) = n.trim().parse::<u32>() {
                    *ahead = v;
                }
            } else if let Some(n) = part.strip_prefix("behind ") {
                if let Ok(v) = n.trim().parse::<u32>() {
                    *behind = v;
                }
            }
        }
    }
}

fn truncate_utf8_lossy(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.len() <= max_bytes {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut out = String::from_utf8_lossy(&bytes[..max_bytes]).into_owned();
    out.push_str("\n\n… diff truncated at 256 KiB …\n");
    out
}

fn read_untracked_diff(workspace: &Path, rel: &str) -> Option<String> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let root = std::fs::canonicalize(workspace).ok()?;
    let target = std::fs::canonicalize(root.join(rel_path)).ok()?;
    if !target.starts_with(&root) || !target.is_file() {
        return None;
    }
    let file = std::fs::File::open(&target).ok()?;
    let total_len = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    let max_read = (MAX_GIT_DIFF_BYTES / 2) + 1;
    let mut data = Vec::with_capacity(max_read.min(total_len as usize));
    std::io::Read::read_to_end(&mut std::io::Read::take(file, max_read as u64), &mut data).ok()?;
    if data.iter().take(4096).any(|&b| b == 0) {
        return Some(format!("Binary file {rel} ({total_len} bytes)\n"));
    }
    let text = truncate_utf8_lossy(&data, MAX_GIT_DIFF_BYTES / 2);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = format!(
        "--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for line in lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

fn resolve_workspace_subpath(workspace: &Path, rel: Option<&str>) -> Result<(PathBuf, PathBuf)> {
    let root = std::fs::canonicalize(workspace).context("workspace directory not found")?;
    anyhow::ensure!(root.is_dir(), "workspace is not a directory");
    let trimmed = rel.map(str::trim).unwrap_or("");
    if trimmed.is_empty() || trimmed == "." {
        return Ok((root.clone(), root));
    }
    let rel_path = Path::new(trimmed);
    anyhow::ensure!(
        !rel_path.is_absolute()
            && !rel_path.components().any(|c| matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )),
        "path must stay within the workspace"
    );
    let target = std::fs::canonicalize(root.join(rel_path)).context("path not found")?;
    anyhow::ensure!(target.starts_with(&root), "path escapes workspace boundary");
    Ok((root, target))
}

fn is_dimmed_workspace_entry(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | ".turbo"
            | ".venv"
            | "__pycache__"
            | ".cache"
            | ".DS_Store"
    )
}

fn read_workspace_dir_entries(
    workspace: &Path,
    rel: Option<&str>,
) -> Result<Vec<WorkspaceDirEntryDto>> {
    let (root, dir) = resolve_workspace_subpath(workspace, rel)?;
    anyhow::ensure!(dir.is_dir(), "path is not a directory");
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let (is_dir, size) = if ft.is_symlink() {
            let Ok(resolved) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !resolved.starts_with(&root) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&resolved) else {
                continue;
            };
            (meta.is_dir(), if meta.is_dir() { 0 } else { meta.len() })
        } else if ft.is_dir() {
            (true, 0)
        } else if ft.is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            (false, size)
        } else {
            continue;
        };
        let Ok(rel_entry) = path.strip_prefix(&root) else {
            continue;
        };
        let rel_str = rel_entry.to_string_lossy().replace('\\', "/");
        entries.push(WorkspaceDirEntryDto {
            ignored: is_dimmed_workspace_entry(&name),
            name,
            path: rel_str,
            is_dir,
            size,
        });
        if entries.len() >= MAX_DIR_ENTRIES {
            break;
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

fn read_workspace_file_content(workspace: &Path, rel: &str) -> Result<WorkspaceFileDto> {
    use std::io::Read;

    let (root, target) = resolve_workspace_subpath(workspace, Some(rel))?;
    anyhow::ensure!(target.is_file(), "path is not a file");
    let rel_str = target
        .strip_prefix(&root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| rel.to_owned());
    let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    let file = std::fs::File::open(&target).context("failed to open file")?;
    let mut buf = Vec::new();
    file.take((MAX_WORKSPACE_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .context("failed to read file")?;
    if buf.iter().take(8192).any(|&b| b == 0) {
        return Ok(WorkspaceFileDto {
            path: rel_str,
            content: String::new(),
            size,
            line_count: 0,
            truncated: false,
            is_binary: true,
        });
    }
    let truncated = buf.len() > MAX_WORKSPACE_FILE_BYTES;
    if truncated {
        buf.truncate(MAX_WORKSPACE_FILE_BYTES);
    }
    let content = String::from_utf8_lossy(&buf).into_owned();
    let line_count = if content.is_empty() {
        0
    } else {
        content.lines().count()
    };
    Ok(WorkspaceFileDto {
        path: rel_str,
        content,
        size,
        line_count,
        truncated,
        is_binary: false,
    })
}

fn walk_workspace_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(
                name_str.as_ref(),
                ".git" | "node_modules" | "target" | "dist" | ".next" | ".turbo" | ".venv"
            ) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                if let Ok(rel) = path.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                    if out.len() >= MAX_WORKSPACE_SCAN {
                        return out;
                    }
                }
            }
        }
    }
    out
}

fn rank_workspace_files(files: Vec<String>, query: &str, limit: usize) -> Vec<String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let mut sorted = files;
        sorted.sort();
        sorted.truncate(limit);
        return sorted;
    }
    let mut scored: Vec<(i32, String)> = files
        .into_iter()
        .filter_map(|path| fuzzy_file_score(&path, &q).map(|score| (score, path)))
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.len().cmp(&b.1.len()))
            .then_with(|| a.1.cmp(&b.1))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, p)| p).collect()
}

fn fuzzy_file_score(path: &str, query_lower: &str) -> Option<i32> {
    let lower = path.to_lowercase();
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    if basename == query_lower {
        return Some(1000);
    }
    if basename.starts_with(query_lower) {
        return Some(800 - (basename.len() as i32).min(200));
    }
    if basename.contains(query_lower) {
        return Some(600 - (basename.len() as i32).min(200));
    }
    if lower.contains(query_lower) {
        return Some(400 - (lower.len() as i32).min(200));
    }
    // Subsequence match on path
    let mut chars = query_lower.chars().peekable();
    let mut gaps = 0i32;
    let mut started = false;
    for ch in lower.chars() {
        if chars.peek() == Some(&ch) {
            chars.next();
            started = true;
        } else if started {
            gaps += 1;
        }
    }
    if chars.peek().is_none() {
        Some(200 - gaps.min(180))
    } else {
        None
    }
}

fn resolve_memory_scope(
    scope: &str,
    directory: Option<&str>,
) -> Result<bob::core::memory::MemoryScope> {
    use bob::core::memory::MemoryScope;
    match scope {
        "global" => Ok(MemoryScope::Global),
        "repo" | "project" => {
            let dir = directory
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("repo scope requires a workspace directory"))?;
            let path = Path::new(dir);
            if path.is_dir() {
                MemoryScope::repo(path)
            } else {
                // Allow preserving/restoring memories for a historical directory key even if moved.
                Ok(MemoryScope::Repo(dir.to_owned()))
            }
        }
        other => anyhow::bail!("unknown memory scope: {other}"),
    }
}

fn build_memory_snapshot(
    repo: &bob::core::memory::SqliteMemoryRepository,
    workspace: Option<&str>,
) -> Result<MemorySnapshotDto> {
    use bob::core::memory::{
        select_prompt_memories, MemoryRepository, MemoryScope, CONTEXT_CHARS, MAX_MEMORY_CHARS,
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branch_ahead_behind_and_files() {
        let sample = "## main...origin/main [ahead 2, behind 1]\n M src/main.rs\nA  src/new.rs\n?? notes.txt\nR  old.rs -> moved.rs\n";
        let status = parse_git_status(sample);
        assert!(status.is_repo);
        assert_eq!(status.branch, "main");
        assert_eq!(status.ahead, 2);
        assert_eq!(status.behind, 1);
        assert_eq!(status.dirty, 4);
        assert_eq!(status.files[0].path, "src/main.rs");
        assert!(status.files[0].unstaged && !status.files[0].staged);
        assert_eq!(status.files[1].status, "added");
        assert!(status.files[1].staged);
        assert!(status.files[2].untracked);
        assert_eq!(status.files[3].path, "moved.rs");
        assert_eq!(status.files[3].status, "renamed");
    }

    #[test]
    fn ranks_basename_matches_ahead_of_subsequences() {
        let files = vec![
            "a/b/r/i/d/g/e.txt".to_string(),
            "apps/desktop/src-tauri/src/bridge.rs".to_string(),
            "src/bridge_helper.rs".to_string(),
        ];
        let ranked = rank_workspace_files(files, "bridge.rs", 10);
        assert_eq!(ranked[0], "apps/desktop/src-tauri/src/bridge.rs");
    }

    #[test]
    fn workspace_dir_and_file_reads_enforce_boundaries_and_handle_binary_and_truncation() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("bob-fs-explorer-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("README.md"), "hello\nworld\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("bin.dat"), b"\x00\x01\x02\x03").unwrap();
        std::fs::write(
            root.join("big.txt"),
            "a".repeat(MAX_WORKSPACE_FILE_BYTES + 128),
        )
        .unwrap();

        let entries = read_workspace_dir_entries(&root, None).unwrap();
        assert!(!entries.iter().any(|e| e.name == ".git"));
        // Directories sorted before files.
        let first_file = entries.iter().position(|e| !e.is_dir).unwrap();
        assert!(entries[..first_file].iter().all(|e| e.is_dir));
        assert!(entries.iter().any(|e| e.name == "target" && e.ignored));
        assert!(entries.iter().any(|e| e.name == "src" && !e.ignored));

        let nested = read_workspace_dir_entries(&root, Some("src")).unwrap();
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].path, "src/main.rs");

        let readme = read_workspace_file_content(&root, "README.md").unwrap();
        assert!(!readme.is_binary && !readme.truncated);
        assert_eq!(readme.line_count, 2);
        assert_eq!(readme.content, "hello\nworld\n");

        let bin = read_workspace_file_content(&root, "bin.dat").unwrap();
        assert!(bin.is_binary);
        assert!(bin.content.is_empty());

        let big = read_workspace_file_content(&root, "big.txt").unwrap();
        assert!(big.truncated);
        assert_eq!(big.content.len(), MAX_WORKSPACE_FILE_BYTES);

        assert!(read_workspace_dir_entries(&root, Some("../")).is_err());
        assert!(read_workspace_file_content(&root, "../etc/passwd").is_err());
        assert!(read_workspace_file_content(&root, "/etc/passwd").is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
