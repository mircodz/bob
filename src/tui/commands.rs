use super::{
    completion::Item,
    state::{Action, Outcome},
};
use anyhow::{bail, Context, Result};
use bob::core::commands::CustomCommand;
use bob::kernel::{Command, CommandId, Handle, SessionPolicy, ThreadSummary};
use bob::types::ReasoningEffort;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug)]
pub(super) enum Request {
    New,
    Fork,
    Rename(String),
    Clear,
    Unwind,
    Copy,
    Usage,
    Context,
    Diagnose,
    Compact,
    Model(Option<String>),
    Models,
    Reasoning(Option<ReasoningEffort>),
    Theme(Option<String>),
    Voice(Option<String>),
    Jobs,
    JobOutput(bob::kernel::JobId),
    StopJob(bob::kernel::JobId),
    Background,
    Recall {
        input: bob::kernel::QueuedInput,
        entry: Option<i64>,
    },
    Memory(usize),
    Mcp {
        reload: Option<Option<String>>,
    },
    Lsp {
        reload: Option<Option<String>>,
    },
    TogglePlan,
    SetMode(bob::kernel::PermissionMode),
    CycleMode,
}

pub(super) struct Picker {
    pub title: String,
    pub items: Vec<Item>,
    pub selected: usize,
    pub searchable: bool,
    pub query: String,
    pub(super) command: &'static str,
}
impl Picker {
    pub fn theme(current: &str) -> Self {
        Self {
            title: "Theme (↑↓ to preview, Enter to keep)".into(),
            items: bob::ui::theme::Theme::NAMES
                .iter()
                .map(|name| Item {
                    label: (*name).into(),
                    description: String::new(),
                })
                .collect(),
            selected: bob::ui::theme::Theme::NAMES
                .iter()
                .position(|name| *name == current)
                .unwrap_or(0),
            searchable: false,
            query: String::new(),
            command: "/theme",
        }
    }
    pub fn is_theme(&self) -> bool {
        self.command == "/theme"
    }
    pub fn single_provider_prefix(&self) -> Option<&str> {
        if self.command != "/model" || self.items.is_empty() {
            return None;
        }
        let mut iter = self.items.iter().map(|item| item.label.split_once(':'));
        let (provider, _) = iter.next()??;
        if provider.is_empty() {
            return None;
        }
        iter.all(|pair| matches!(pair, Some((p, _)) if p == provider))
            .then_some(provider)
    }
    pub fn display_label<'a>(&self, item: &'a Item) -> &'a str {
        if let Some(provider) = self.single_provider_prefix() {
            item.label
                .strip_prefix(provider)
                .and_then(|rest| rest.strip_prefix(':'))
                .unwrap_or(&item.label)
        } else {
            &item.label
        }
    }
    pub fn filtered_items(&self) -> Vec<(usize, &Item)> {
        let query = self.query.trim().to_lowercase();
        if !self.searchable || query.is_empty() {
            return self.items.iter().enumerate().collect();
        }
        let terms: Vec<&str> = query.split_whitespace().collect();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let label = self.display_label(item).to_lowercase();
                let desc = item.description.to_lowercase();
                terms
                    .iter()
                    .all(|term| label.contains(term) || desc.contains(term))
            })
            .collect()
    }
    pub fn move_selection(&mut self, delta: isize) {
        let filtered = self.filtered_items();
        if filtered.is_empty() {
            return;
        }
        let pos = filtered
            .iter()
            .position(|(idx, _)| *idx == self.selected)
            .unwrap_or(0);
        let next = pos.saturating_add_signed(delta).min(filtered.len() - 1);
        self.selected = filtered[next].0;
    }
    pub fn update_query(&mut self) {
        let filtered = self.filtered_items();
        if !filtered.iter().any(|(idx, _)| *idx == self.selected) {
            self.selected = filtered.first().map_or(0, |(idx, _)| *idx);
        }
    }
    pub fn command(&self) -> Option<String> {
        if self.searchable
            && !self.query.trim().is_empty()
            && !self
                .filtered_items()
                .iter()
                .any(|(idx, _)| *idx == self.selected)
        {
            return None;
        }
        self.items
            .get(self.selected)
            .map(|item| format!("{} {}", self.command, item.label))
    }
}

fn mcp_transport_label(kind: bob::services::McpTransportKind) -> &'static str {
    match kind {
        bob::services::McpTransportKind::Stdio => "stdio",
        bob::services::McpTransportKind::Http => "http",
    }
}

fn mcp_state_label(state: bob::services::McpState) -> &'static str {
    match state {
        bob::services::McpState::Ready => "ready",
        bob::services::McpState::Failed => "failed",
        bob::services::McpState::Disconnected => "disconnected",
    }
}

fn format_context_window(tokens: usize) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M ctx", tokens / 1_000_000)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M ctx", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{}k ctx", tokens / 1_000)
    } else {
        format!("{tokens} ctx")
    }
}

pub(super) fn route(
    text: &str,
    thread: &ThreadSummary,
    policy: Option<&SessionPolicy>,
    custom: &[CustomCommand],
) -> Result<Action> {
    let (verb, arg) = text
        .trim()
        .split_once(char::is_whitespace)
        .map_or((text.trim(), ""), |(verb, arg)| (verb, arg.trim()));
    let request = match verb {
        "/new" => Request::New,
        "/fork" => Request::Fork,
        "/rename" => {
            anyhow::ensure!(!arg.is_empty(), "Usage: /rename <new session title>");
            Request::Rename(arg.to_owned())
        }
        "/clear" => Request::Clear,
        "/unwind" => Request::Unwind,
        "/copy" => Request::Copy,
        "/usage" => Request::Usage,
        "/context" => Request::Context,
        "/diagnose" => Request::Diagnose,
        "/compact" => Request::Compact,
        "/model" => Request::Model((!arg.is_empty()).then(|| arg.to_owned())),
        "/models" if arg.is_empty() => Request::Models,
        "/models" => Request::Model(Some(arg.to_owned())),
        "/reasoning" => Request::Reasoning(if arg.is_empty() {
            None
        } else {
            Some(ReasoningEffort::parse(arg).context("Reasoning must be off/low/medium/high/max")?)
        }),
        "/theme" => Request::Theme((!arg.is_empty()).then(|| arg.to_owned())),
        "/voice" => Request::Voice((!arg.is_empty()).then(|| arg.to_owned())),
        "/jobs" => match arg.split_whitespace().collect::<Vec<_>>().as_slice() {
            [] => Request::Jobs,
            ["stop", id] => Request::StopJob(bob::kernel::JobId((*id).into())),
            [id] => Request::JobOutput(bob::kernel::JobId((*id).into())),
            _ => bail!("Usage: /jobs [job-id] or /jobs stop <job-id>"),
        },
        "/memory" => Request::Memory(if arg.is_empty() {
            0
        } else {
            arg.parse()
                .context("Memory offset must be a nonnegative integer")?
        }),
        "/mcp" => {
            let mut parts = arg.split_whitespace();
            match parts.next() {
                None => Request::Mcp { reload: None },
                Some("reload") => {
                    let target = parts.next().map(str::to_owned);
                    if parts.next().is_some() {
                        bail!("Usage: /mcp [reload [server-name]]");
                    }
                    Request::Mcp {
                        reload: Some(target),
                    }
                }
                _ => bail!("Usage: /mcp [reload [server-name]]"),
            }
        }
        "/lsp" => {
            let mut parts = arg.split_whitespace();
            match parts.next() {
                None => Request::Lsp { reload: None },
                Some("reload") => {
                    let target = parts.next().map(str::to_owned);
                    if parts.next().is_some() {
                        bail!("Usage: /lsp [reload [server-name]]");
                    }
                    Request::Lsp {
                        reload: Some(target),
                    }
                }
                _ => bail!("Usage: /lsp [reload [server-name]]"),
            }
        }
        "/plan" if arg.is_empty() => Request::TogglePlan,
        "/plan" => match arg.to_ascii_lowercase().as_str() {
            "normal" | "ask" | "default" => Request::SetMode(bob::kernel::PermissionMode::Normal),
            "auto" | "auto-accept" | "auto_accept" => {
                Request::SetMode(bob::kernel::PermissionMode::AutoAccept)
            }
            "plan" => Request::SetMode(bob::kernel::PermissionMode::Plan),
            _ => bail!("Usage: /plan [normal|auto|plan]"),
        },
        "/init" => {
            return Ok(Action::Command(Command::Submit {
                id: CommandId::new(),
                thread: thread.id.clone(),
                text: INIT_PROMPT.into(),
            }))
        }
        _ => {
            if !COMMANDS.iter().any(|(name, _)| *name == verb) {
                if let Some(command) = custom
                    .iter()
                    .find(|command| Some(command.name.as_str()) == verb.strip_prefix('/'))
                {
                    let expanded = command.expand(arg);
                    anyhow::ensure!(
                        expanded.len() <= super::composer::INPUT_LIMIT,
                        "Expanded command exceeds 64 KiB; draft preserved"
                    );
                    return Ok(Action::Command(Command::Submit {
                        id: CommandId::new(),
                        thread: thread.id.clone(),
                        text: expanded,
                    }));
                }
            }
            return super::route(text, thread, policy);
        }
    };
    Ok(Action::Application(request))
}

#[cfg(test)]
pub(super) async fn execute(
    request: Request,
    handle: &Handle,
    thread: &ThreadSummary,
    workspace: Option<PathBuf>,
    services: Option<Arc<bob::services::Services>>,
    provider: Option<bob::provider::ProviderService>,
) -> Result<Outcome> {
    execute_with_defaults(
        request,
        handle,
        thread,
        workspace,
        services,
        provider,
        &DefaultsWriter::default(),
    )
    .await
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn execute_with_defaults(
    request: Request,
    handle: &Handle,
    thread: &ThreadSummary,
    workspace: Option<PathBuf>,
    services: Option<Arc<bob::services::Services>>,
    provider: Option<bob::provider::ProviderService>,
    defaults: &DefaultsWriter,
) -> Result<Outcome> {
    let tui_handle = super::handle::TuiHandle::Local(handle.clone());
    execute_with_defaults_tui(
        request,
        &tui_handle,
        thread,
        workspace,
        services,
        provider,
        defaults,
    )
    .await
}

pub(super) async fn execute_with_defaults_tui(
    request: Request,
    handle: &super::handle::TuiHandle,
    thread: &ThreadSummary,
    workspace: Option<PathBuf>,
    services: Option<Arc<bob::services::Services>>,
    provider: Option<bob::provider::ProviderService>,
    defaults: &DefaultsWriter,
) -> Result<Outcome> {
    let id = CommandId::new();
    let command = match request {
        Request::New => {
            let view = handle.view(Some(thread.id.clone()), None, 1).await?;
            anyhow::ensure!(
                view.error.is_none(),
                "Kernel state is unavailable; retry after recovery"
            );
            let threads: Vec<_> = view
                .threads
                .iter()
                .filter(|item| item.session == thread.session)
                .collect();
            let jobs = handle.jobs(thread.session.clone()).await?;
            ensure_session_idle(&threads, &jobs)?;
            for thread in threads {
                anyhow::ensure!(
                    handle.queue(thread.id.clone()).await?.is_empty(),
                    "finish or stop active agents and jobs first; queued input remains"
                );
            }
            let session = handle.session(thread.session.clone()).await?;
            let receipt = handle.create_new_session(&session).await?;
            return Ok(Outcome::Session(receipt));
        }
        Request::Fork => {
            let forked = handle.fork_session(&thread.session).await?;
            return Ok(Outcome::Notice(format!(
                "Forked session {} (\"{}\") — resume with `bob --resume {}` or open it in Desktop",
                forked.id.0, forked.title, forked.id.0
            )));
        }
        Request::Rename(title) => {
            let renamed = handle.rename_session(&thread.session, &title).await?;
            return Ok(Outcome::Notice(format!("Renamed session to \"{renamed}\"")));
        }
        Request::Clear => {
            let context = handle.context(thread.id.clone()).await?;
            Command::ClearContext {
                id,
                thread: thread.id.clone(),
                expected_epoch: context.epoch,
            }
        }
        Request::Unwind => {
            let receipt = handle
                .command(Command::Unwind {
                    id,
                    thread: thread.id.clone(),
                })
                .await?;
            return Ok(Outcome::Unwound(receipt));
        }
        Request::Compact => {
            let context = handle.context(thread.id.clone()).await?;
            Command::Compact {
                id,
                thread: thread.id.clone(),
                expected_revision: context.revision,
            }
        }
        Request::Context => {
            let context = handle.context(thread.id.clone()).await?;
            let budget = &context.budget;
            return Ok(Outcome::Notice(format!("Context · {} messages\n{} estimated input tokens · {} context window\n{} input limit · {} reserved output tokens{}", context.message_count, budget.estimated_input_tokens, budget.context_window, budget.input_limit, budget.output_reserve, if context.compact_pending { "\nCompaction pending" } else { "" })));
        }
        Request::Usage => {
            let session = handle.usage(thread.session.clone()).await?;
            let all = handle.usage_all().await?;
            let text = [("Session", session), ("All-time", all)].into_iter().map(|(label, usage)| format!("{label} usage · {} requests ({} compaction)\n{} input · {} output · {} cache read · {} cache write tokens", usage.requests, usage.compaction_requests, usage.usage.input_tokens, usage.usage.output_tokens, usage.usage.cache_read_input_tokens, usage.usage.cache_creation_input_tokens)).collect::<Vec<_>>().join("\n\n");
            return Ok(Outcome::Notice(text));
        }
        Request::Diagnose => {
            let diagnosis = handle.diagnose(thread.session.clone()).await?;
            let context = handle.context(thread.id.clone()).await.ok();
            let mut integrations = Vec::new();
            if let Some(services) = &services {
                for status in services.mcp_statuses() {
                    let state_label = mcp_state_label(status.state);
                    let failed = !matches!(status.state, bob::services::McpState::Ready);
                    integrations.push(super::diagnose::Integration {
                        line: format!(
                            "MCP       {} · {} · {} {}",
                            status.name,
                            state_label,
                            status.tools,
                            if status.tools == 1 { "tool" } else { "tools" }
                        ),
                        problem: failed.then(|| {
                            format!(
                                "MCP server {} is {}{}; /mcp shows details.",
                                status.name,
                                state_label,
                                status
                                    .message
                                    .as_deref()
                                    .map(|message| format!(": {message}"))
                                    .unwrap_or_default()
                            )
                        }),
                    });
                }
                for (name, health) in services.lsp_statuses() {
                    integrations.push(super::diagnose::Integration {
                        line: format!("LSP       {name} · {}", health.label()),
                        problem: match &health {
                            bob::core::lsp::Health::Failed(error) => {
                                Some(format!("Language server {name} failed: {error}"))
                            }
                            _ => None,
                        },
                    });
                }
            } else if handle.is_remote() {
                let ws = workspace.as_ref().map(|p| p.to_string_lossy().into_owned());
                if let Ok(mcp) = handle.remote_mcp(ws.clone(), None).await {
                    for server in mcp.servers {
                        let failed = server.state != "ready";
                        integrations.push(super::diagnose::Integration {
                            line: format!(
                                "MCP       {} · {} · {} {}",
                                server.name,
                                server.state,
                                server.tools,
                                if server.tools == 1 { "tool" } else { "tools" }
                            ),
                            problem: failed.then(|| {
                                format!(
                                    "MCP server {} is {}{}; /mcp shows details.",
                                    server.name,
                                    server.state,
                                    server
                                        .message
                                        .as_deref()
                                        .map(|m| format!(": {m}"))
                                        .unwrap_or_default()
                                )
                            }),
                        });
                    }
                }
                if let Ok(lsp) = handle.remote_lsp(ws, None).await {
                    for server in lsp.servers {
                        integrations.push(super::diagnose::Integration {
                            line: format!("LSP       {} · {}", server.name, server.state),
                            problem: (server.state == "failed").then(|| {
                                format!(
                                    "Language server {} failed{}",
                                    server.name,
                                    server
                                        .message
                                        .as_deref()
                                        .map(|m| format!(": {m}"))
                                        .unwrap_or_default()
                                )
                            }),
                        });
                    }
                }
            }
            return Ok(Outcome::Notice(super::diagnose::report(
                &diagnosis,
                context
                    .as_ref()
                    .map_or("unknown", |context| context.profile.model.as_str()),
                context.as_ref().map(|context| {
                    (
                        context.budget.estimated_input_tokens,
                        context.budget.context_window,
                    )
                }),
                &integrations,
            )));
        }
        Request::Model(Some(model)) => {
            if handle.is_remote() {
                let mut context = handle.context(thread.id.clone()).await?;
                let requested = bob::provider::qualify_model_id(&model, &context.profile.model)?;
                context.profile.model = requested;
                return commit_profile_tui(handle, context, None, defaults).await;
            }
            return update_model_tui(handle, thread, &model, defaults, |requested| async move {
                provider
                    .context("Provider service has not connected")?
                    .ensure_model(&requested)
                    .await
            })
            .await;
        }
        Request::Model(None) | Request::Models => {
            let current = handle.context(thread.id.clone()).await?.profile.model;
            let items: Vec<_> = handle
                .refresh_models()
                .await?
                .into_iter()
                .map(|entry| {
                    let window = format_context_window(entry.model.context_window);
                    let description = if entry.model.id == current {
                        format!("{window} · current")
                    } else {
                        window
                    };
                    Item {
                        label: entry.model.id,
                        description,
                    }
                })
                .collect();
            let selected = items
                .iter()
                .position(|item| item.label == current)
                .unwrap_or(0);
            let mut picker = Picker {
                title: String::new(),
                items,
                selected,
                searchable: true,
                query: String::new(),
                command: "/model",
            };
            let current_display = picker
                .single_provider_prefix()
                .and_then(|provider| current.strip_prefix(provider)?.strip_prefix(':'))
                .unwrap_or(current.as_str());
            picker.title = format!("Select a model (current: {current_display})");
            return Ok(Outcome::Picker(picker));
        }
        Request::Reasoning(effort) => {
            let session = handle.context(thread.id.clone()).await?;
            let Some(effort) = effort else {
                let values = [
                    ReasoningEffort::Off,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::Max,
                ];
                let selected = values
                    .iter()
                    .position(|value| *value == session.profile.reasoning)
                    .unwrap_or(0);
                return Ok(Outcome::Picker(Picker {
                    title: format!(
                        "Reasoning effort (current: {})",
                        session.profile.reasoning.label()
                    ),
                    items: values
                        .iter()
                        .map(|value| Item {
                            label: value.label().into(),
                            description: String::new(),
                        })
                        .collect(),
                    selected,
                    searchable: false,
                    query: String::new(),
                    command: "/reasoning",
                }));
            };
            let root = handle.session(thread.session.clone()).await?.thread == thread.id;
            let mut context = session;
            context.profile.reasoning = effort;
            let save_default =
                (!handle.is_remote() && root).then_some(DefaultChange::Reasoning(effort));
            return commit_profile_tui(handle, context, save_default, defaults).await;
        }
        Request::Theme(name) => {
            let Some(name) = name else {
                return Ok(Outcome::Picker(Picker::theme("dark")));
            };
            if bob::ui::theme::Theme::parse(&name).is_none() {
                bail!(
                    "Unknown theme '{name}'. Available themes: {}",
                    bob::ui::theme::Theme::NAMES.join(", ")
                );
            }
            if !handle.is_remote() {
                let workspace = workspace.context("Workspace metadata unavailable")?;
                let saved = name.clone();
                tokio::task::spawn_blocking(move || {
                    bob::core::config::set_theme_in_project(&workspace, &saved)
                })
                .await??;
            }
            return Ok(Outcome::Theme(name));
        }
        Request::Voice(name) => return voice_model(name, workspace).await,
        Request::Copy => {
            let mut before = None;
            loop {
                let view = handle
                    .transcript(Some(thread.id.clone()), before, 200)
                    .await?;
                if let Some(entry) = view.entries.iter().rev().find(|entry| {
                    entry.kind == bob::kernel::EntryKind::Assistant
                        && (!entry.text.trim().is_empty() || entry.is_preview)
                }) {
                    let mut text = String::new();
                    let mut offset = 0;
                    loop {
                        let page = handle
                            .entry_text(thread.id.clone(), entry.sequence, offset, 16384)
                            .await?;
                        text.push_str(&page.text);
                        if let Some(next) = page.next_offset {
                            offset = next;
                        } else {
                            break;
                        }
                    }
                    return Ok(Outcome::Copy(text));
                }
                let Some(first) = view.entries.first() else {
                    bail!("No assistant message to copy");
                };
                before = Some(first.sequence);
            }
        }
        Request::Memory(offset) => {
            if handle.is_remote() {
                let ws = workspace.as_ref().map(|p| p.to_string_lossy().into_owned());
                let snap = handle.remote_memories(ws).await?;
                let mut lines = Vec::new();
                for (label, scope_key) in [("Repo", "repo"), ("Global", "global")] {
                    let entries: Vec<_> = snap
                        .entries
                        .iter()
                        .filter(|e| e.scope == scope_key)
                        .skip(offset)
                        .take(50)
                        .collect();
                    lines.push(format!("{label} memories · offset {offset}"));
                    if entries.is_empty() {
                        lines.push("No saved memories.".into());
                    }
                    for entry in &entries {
                        lines.push(format!("#{} {}", entry.id, entry.content));
                    }
                    if entries.len() == 50 {
                        lines.push(format!("Next page: /memory {}", offset + 50));
                    }
                }
                return Ok(Outcome::Notice(lines.join("\n")));
            }
            let services = services.context("Memory service has not connected")?;
            let text = tokio::task::spawn_blocking(move || -> Result<String> {
                use bob::core::memory::MemoryScope;
                let mut lines = Vec::new();
                for (label, scope) in [
                    ("Repo", services.repo_scope()),
                    ("Global", MemoryScope::Global),
                ] {
                    let entries = services.memory_entries(&scope, offset)?;
                    lines.push(format!("{label} memories · offset {offset}"));
                    if entries.is_empty() {
                        lines.push("No saved memories.".into());
                    }
                    for entry in &entries {
                        lines.push(format!("#{} {}", entry.id, entry.content));
                    }
                    if entries.len() == 50 {
                        lines.push(format!("Next page: /memory {}", offset + 50));
                    }
                }
                Ok(lines.join("\n"))
            })
            .await??;
            return Ok(Outcome::Notice(text));
        }
        Request::Mcp { reload } => {
            if handle.is_remote() {
                let ws = workspace.as_ref().map(|p| p.to_string_lossy().into_owned());
                let snap = handle.remote_mcp(ws, reload).await?;
                let text = if snap.servers.is_empty() {
                    "No configured MCP servers.".into()
                } else {
                    snap.servers
                        .into_iter()
                        .map(|s| {
                            format!(
                                "{} · {} · {} · {} {}{}",
                                s.name,
                                s.transport,
                                s.state,
                                s.tools,
                                if s.tools == 1 { "tool" } else { "tools" },
                                s.message
                                    .map_or(String::new(), |message| format!(" · {message}"))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                return Ok(Outcome::Notice(text));
            }
            let services = services.context("MCP service has not connected")?;
            let statuses = if let Some(target) = reload {
                let ws = workspace.as_deref().unwrap_or_else(|| services.workspace());
                let cfg = bob::core::config::load_config(ws)?;
                let mode = match target {
                    Some(name) => bob::services::McpReloadMode::ForceOne(name),
                    None => bob::services::McpReloadMode::ForceAll,
                };
                let statuses = services.reload_mcp(&cfg.mcp_servers, mode).await;
                handle.refresh_tools().await?;
                statuses
            } else {
                services.mcp_statuses()
            };
            let text = if statuses.is_empty() {
                "No configured MCP servers.".into()
            } else {
                statuses
                    .into_iter()
                    .map(|status| {
                        format!(
                            "{} · {} · {} · {} {}{}",
                            status.name,
                            mcp_transport_label(status.transport),
                            mcp_state_label(status.state),
                            status.tools,
                            if status.tools == 1 { "tool" } else { "tools" },
                            status
                                .message
                                .map_or(String::new(), |message| format!(" · {message}"))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            return Ok(Outcome::Notice(text));
        }
        Request::Lsp { reload } => {
            if handle.is_remote() {
                let ws = workspace.as_ref().map(|p| p.to_string_lossy().into_owned());
                let snap = handle.remote_lsp(ws, reload).await?;
                let text = if snap.servers.is_empty() {
                    "No language servers configured on remote host.".into()
                } else {
                    snap.servers
                        .into_iter()
                        .map(|s| {
                            format!(
                                "{} · {}{}",
                                s.name,
                                s.state,
                                s.message
                                    .map_or(String::new(), |message| format!(" · {message}"))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                return Ok(Outcome::Notice(text));
            }
            let services = services.context("LSP service has not connected")?;
            let statuses = if let Some(target) = reload {
                let ws = workspace
                    .clone()
                    .unwrap_or_else(|| services.workspace().to_path_buf());
                let cfg = tokio::task::spawn_blocking(move || bob::core::config::load_config(&ws))
                    .await
                    .context("load LSP config task failed")??;
                let force = target.as_deref().or(Some("*"));
                let statuses = services.reload_lsp(&cfg.lsp_servers, force);
                handle.refresh_tools().await?;
                statuses
            } else {
                services.lsp_statuses()
            };
            let text = if statuses.is_empty() {
                "No language servers configured. Add [[lsp_servers]] to .bob.config.toml or run /lsp reload after editing.".into()
            } else {
                statuses
                    .into_iter()
                    .map(|(name, health)| format!("{name} · {}", health.label()))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            return Ok(Outcome::Notice(text));
        }
        Request::TogglePlan => {
            let session = handle.session(thread.session.clone()).await?;
            let mut permissions = session.permissions;
            let entering = permissions.mode != bob::kernel::PermissionMode::Plan;
            permissions.mode = if entering {
                bob::kernel::PermissionMode::Plan
            } else {
                bob::kernel::PermissionMode::Normal
            };
            let mut receipt = handle
                .command(Command::SetPermissions {
                    id,
                    session: thread.session.clone(),
                    permissions,
                    expected_revision: session.policy_revision,
                })
                .await?;
            receipt.detail = if entering {
                "Plan mode on — read-only exploration until you exit with /plan or Shift+Tab."
            } else {
                "Plan mode off — normal permissions restored."
            }
            .into();
            return Ok(Outcome::PermissionsUpdated(receipt));
        }
        Request::SetMode(mode) => {
            let session = handle.session(thread.session.clone()).await?;
            let mut permissions = session.permissions;
            permissions.mode = mode;
            let mut receipt = handle
                .command(Command::SetPermissions {
                    id,
                    session: thread.session.clone(),
                    permissions,
                    expected_revision: session.policy_revision,
                })
                .await?;
            receipt.detail = match mode {
                bob::kernel::PermissionMode::Normal => "Permission mode: ask.",
                bob::kernel::PermissionMode::AutoAccept => "Permission mode: auto-accept.",
                bob::kernel::PermissionMode::Plan => {
                    "Plan mode on — read-only exploration until you exit with /plan or Shift+Tab."
                }
            }
            .into();
            return Ok(Outcome::PermissionsUpdated(receipt));
        }
        Request::CycleMode => {
            let session = handle.session(thread.session.clone()).await?;
            let mut permissions = session.permissions;
            permissions.mode = match permissions.mode {
                bob::kernel::PermissionMode::Normal => bob::kernel::PermissionMode::AutoAccept,
                bob::kernel::PermissionMode::AutoAccept => bob::kernel::PermissionMode::Plan,
                bob::kernel::PermissionMode::Plan => bob::kernel::PermissionMode::Normal,
            };
            let receipt = handle
                .command(Command::SetPermissions {
                    id,
                    session: thread.session.clone(),
                    permissions,
                    expected_revision: session.policy_revision,
                })
                .await?;
            return Ok(Outcome::PermissionsUpdated(receipt));
        }
        Request::Jobs => {
            return Ok(Outcome::Notice(super::jobs::notice(
                &handle.jobs(thread.session.clone()).await?,
            )));
        }
        Request::JobOutput(job) => {
            anyhow::ensure!(
                handle
                    .jobs(thread.session.clone())
                    .await?
                    .iter()
                    .any(|item| item.id == job),
                "Job is not in this session"
            );
            let page = handle.job_output(job.clone(), 0, 16384).await?;
            return Ok(Outcome::JobOutput(job, page));
        }
        Request::StopJob(job) => {
            anyhow::ensure!(
                handle
                    .jobs(thread.session.clone())
                    .await?
                    .iter()
                    .any(|item| item.id == job),
                "Job is not in this session"
            );
            Command::StopJob { id, job }
        }
        Request::Background => Command::Background {
            id,
            thread: thread.id.clone(),
        },
        Request::Recall { mut input, entry } => {
            anyhow::ensure!(
                input.thread == thread.id,
                "Queued input belongs to another thread"
            );
            if let Some(sequence) = entry {
                input.text.clear();
                let mut offset = 0;
                loop {
                    let page = handle
                        .entry_text(thread.id.clone(), sequence, offset, 16384)
                        .await?;
                    anyhow::ensure!(
                        page.total_bytes <= super::composer::INPUT_LIMIT,
                        "Queued input exceeds 64 KiB; input remains queued"
                    );
                    input.text.push_str(&page.text);
                    if let Some(next) = page.next_offset {
                        offset = next;
                    } else {
                        break;
                    }
                }
            }
            anyhow::ensure!(
                input.text.len() <= super::composer::INPUT_LIMIT,
                "Queued input exceeds 64 KiB; input remains queued"
            );
            let receipt = handle
                .command(Command::RecallSubmission {
                    id,
                    submission: input.id.clone(),
                })
                .await?;
            return Ok(Outcome::Recalled(receipt, input));
        }
    };
    handle.command(command).await.map(Outcome::Receipt)
}

#[cfg(any(target_os = "macos", windows))]
async fn voice_model(name: Option<String>, workspace: Option<PathBuf>) -> Result<Outcome> {
    let workspace = workspace.context("Workspace metadata unavailable")?;
    let lookup = workspace.clone();
    let (installed, active) =
        tokio::task::spawn_blocking(move || crate::voice::choices(&lookup)).await??;
    let Some(name) = name else {
        anyhow::ensure!(
            !installed.is_empty(),
            "No voice model installed; run `bob voice install` or `bob voice install --turbo` in a shell"
        );
        let selected = installed
            .iter()
            .position(|model| Some(model.name) == active)
            .unwrap_or(0);
        return Ok(Outcome::Picker(Picker {
            title: format!("Voice model (current: {})", active.unwrap_or("none")),
            items: installed
                .iter()
                .map(|model| Item {
                    label: model.name.into(),
                    description: model.summary.into(),
                })
                .collect(),
            selected,
            searchable: false,
            query: String::new(),
            command: "/voice",
        }));
    };
    anyhow::ensure!(
        installed.iter().any(|model| model.name == name),
        "Voice model {name} is not installed; installed: {}",
        installed
            .iter()
            .map(|model| model.name)
            .collect::<Vec<_>>()
            .join(", ")
    );
    let saved = name.clone();
    let active = tokio::task::spawn_blocking(move || {
        bob::core::config::set_voice_model(&saved)?;
        crate::voice::choices(&workspace).map(|(_, active)| active)
    })
    .await??;
    anyhow::ensure!(
        active == Some(name.as_str()),
        "Saved {name} to ~/.bob/config.toml, but [voice] model in this project's .bob.config.toml overrides it"
    );
    Ok(Outcome::Voice(name))
}

#[cfg(not(any(target_os = "macos", windows)))]
async fn voice_model(_: Option<String>, _: Option<PathBuf>) -> Result<Outcome> {
    bail!("Voice dictation is only available on macOS and Windows.")
}

#[derive(Clone, Default)]
pub(super) struct DefaultsWriter {
    path: Option<PathBuf>,
}

impl DefaultsWriter {
    #[cfg(test)]
    pub(super) fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn save(&self, change: DefaultChange) -> Result<()> {
        use bob::core::config;
        match change {
            DefaultChange::Model(model) => {
                let (provider, model) = model
                    .split_once(':')
                    .context("resolved model has no provider identity")?;
                match &self.path {
                    Some(path) => config::set_default_model_at(path, provider, model),
                    None => config::set_default_model(provider, model),
                }
            }
            DefaultChange::Reasoning(effort) => match &self.path {
                Some(path) => config::set_default_reasoning_at(path, effort.label()),
                None => config::set_default_reasoning(effort.label()),
            },
        }
    }
}

enum DefaultChange {
    Model(String),
    Reasoning(ReasoningEffort),
}

async fn commit_profile_tui(
    handle: &super::handle::TuiHandle,
    context: bob::kernel::ContextSnapshot,
    change: Option<DefaultChange>,
    defaults: &DefaultsWriter,
) -> Result<Outcome> {
    static WRITES: std::sync::OnceLock<Arc<tokio::sync::Mutex<()>>> = std::sync::OnceLock::new();
    let guard = WRITES
        .get_or_init(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
        .lock_owned()
        .await;
    let receipt = handle
        .command(Command::UpdateProfile {
            id: CommandId::new(),
            thread: context.thread,
            profile: context.profile,
            expected_revision: context.profile_revision,
        })
        .await?;
    if let Some(change) = change {
        let setting = match &change {
            DefaultChange::Model(model) => format!("Model changed to {model}"),
            DefaultChange::Reasoning(effort) => format!("Reasoning changed to {}", effort.label()),
        };
        let defaults = defaults.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            defaults.save(change)
        })
        .await
        .context("defaults writer task failed")
        .and_then(|saved| saved);
        if let Err(error) = saved {
            return Ok(Outcome::Notice(format!(
                "{setting} for this session, but saving global defaults failed: {error:#}. The session change remains active."
            )));
        }
    }
    Ok(Outcome::Receipt(receipt))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn update_model<F, Fut>(
    handle: &Handle,
    thread: &ThreadSummary,
    model: &str,
    defaults: &DefaultsWriter,
    discover: F,
) -> Result<Outcome>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    let tui_handle = super::handle::TuiHandle::Local(handle.clone());
    update_model_tui(&tui_handle, thread, model, defaults, discover).await
}

async fn update_model_tui<F, Fut>(
    handle: &super::handle::TuiHandle,
    thread: &ThreadSummary,
    model: &str,
    defaults: &DefaultsWriter,
    discover: F,
) -> Result<Outcome>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    let mut context = handle.context(thread.id.clone()).await?;
    let root = handle.session(thread.session.clone()).await?.thread == thread.id;
    let requested = bob::provider::qualify_model_id(model, &context.profile.model)?;
    let model = discover(requested).await?;
    handle.refresh_models().await?;
    context.profile.model = model.clone();
    commit_profile_tui(
        handle,
        context,
        root.then_some(DefaultChange::Model(model)),
        defaults,
    )
    .await
}

pub(super) fn ensure_session_idle(
    threads: &[&ThreadSummary],
    jobs: &[bob::kernel::JobSummary],
) -> Result<()> {
    use bob::kernel::{JobState, ThreadState};
    anyhow::ensure!(
        threads.iter().all(|thread| !matches!(
            thread.state,
            ThreadState::Active
                | ThreadState::Stopping
                | ThreadState::Interrupted
                | ThreadState::Held
        )) && jobs.iter().all(|job| matches!(
            job.state,
            JobState::Completed | JobState::Failed | JobState::Cancelled
        )),
        "finish or stop active agents and jobs first"
    );
    Ok(())
}

pub(super) use bob::ui::commands::{COMMANDS, INIT_PROMPT};

#[cfg(test)]
mod tests {
    use super::*;

    fn model_picker(ids: &[&str], current: &str) -> Picker {
        let items: Vec<Item> = ids
            .iter()
            .map(|id| Item {
                label: (*id).into(),
                description: "200k ctx".into(),
            })
            .collect();
        let selected = items
            .iter()
            .position(|item| item.label == current)
            .unwrap_or(0);
        let mut picker = Picker {
            title: String::new(),
            items,
            selected,
            searchable: true,
            query: String::new(),
            command: "/model",
        };
        let current_display = picker
            .single_provider_prefix()
            .and_then(|provider| current.strip_prefix(provider)?.strip_prefix(':'))
            .unwrap_or(current);
        picker.title = format!("Select a model (current: {current_display})");
        picker
    }

    #[test]
    fn model_picker_hides_redundant_single_provider_prefix_but_submits_full_id() {
        let mut picker = model_picker(
            &["copilot:claude-opus-4-6", "copilot:gpt-5.4"],
            "copilot:claude-opus-4-6",
        );
        assert_eq!(picker.single_provider_prefix(), Some("copilot"));
        assert_eq!(picker.title, "Select a model (current: claude-opus-4-6)");
        assert_eq!(picker.display_label(&picker.items[0]), "claude-opus-4-6");
        assert_eq!(picker.display_label(&picker.items[1]), "gpt-5.4");
        assert_eq!(
            picker.command().as_deref(),
            Some("/model copilot:claude-opus-4-6")
        );

        picker.query = "co".into();
        assert!(picker.filtered_items().is_empty());

        picker.query = "gpt".into();
        let filtered = picker.filtered_items();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1.label, "copilot:gpt-5.4");
    }

    #[test]
    fn model_picker_keeps_provider_prefixes_when_multiple_providers_present() {
        let picker = model_picker(
            &["copilot:claude-opus-4-6", "anthropic:claude-opus-4-6"],
            "copilot:claude-opus-4-6",
        );
        assert_eq!(picker.single_provider_prefix(), None);
        assert_eq!(
            picker.title,
            "Select a model (current: copilot:claude-opus-4-6)"
        );
        assert_eq!(
            picker.display_label(&picker.items[0]),
            "copilot:claude-opus-4-6"
        );
        assert_eq!(
            picker.display_label(&picker.items[1]),
            "anthropic:claude-opus-4-6"
        );
    }
}
