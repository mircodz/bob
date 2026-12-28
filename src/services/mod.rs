mod browser;
mod lsp;
mod mcp;
mod memory;
mod web;

pub use mcp::{McpReloadMode, McpState, McpStatus, McpTransportKind};

use crate::core::config::{BobConfig, LspServerConfig};
use crate::core::memory::{same_repository_worktree, MemoryEntry, MemoryRepository, MemoryScope};
use crate::core::tools::web::{WebClient, WebRequest};
use crate::kernel::{
    Invocation, PreparedTool, ToolBody, ToolCapabilities, ToolDescriptor, ToolOutcome,
    ToolPresentation, ToolResultPresentation,
};
use anyhow::{ensure, Context, Result};
use memory::MemoryRequest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const INPUT_LIMIT: usize = 1024 * 1024;
const RESULT_LIMIT: usize = 16 * 1024 * 1024;

pub struct Services {
    workspace: PathBuf,
    repo_scope: MemoryScope,
    memories: Arc<dyn MemoryRepository>,
    web: WebClient,
    browser: Mutex<Option<browser::Target>>,
    mcp: mcp::McpService,
    lsp: Arc<lsp::LspService>,
    worktrees: Mutex<WorktreeLsp>,
}

struct WorktreeLsp {
    configs: Vec<LspServerConfig>,
    active: HashMap<PathBuf, Arc<lsp::LspService>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoundService {
    version: u32,
    invocation_sha256: String,
    action_sha256: String,
    action: ServiceAction,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "service",
    content = "request",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum ServiceAction {
    Web(WebRequest),
    OpenBrowser(browser::Request),
    Memory(MemoryRequest),
    Mcp(Value),
    Lsp(Value),
}

impl Services {
    pub async fn create(
        config: &BobConfig,
        workspace: &Path,
        memories: Arc<dyn MemoryRepository>,
    ) -> Result<Self> {
        let workspace = std::fs::canonicalize(workspace).context("resolve services workspace")?;
        let repo_scope = MemoryScope::repo(&workspace)?;
        let web = WebClient::new()?;
        let lsp = lsp::LspService::start(&config.lsp_servers, &workspace);
        let mcp = mcp::McpService::start(&config.mcp_servers, &workspace).await;
        Ok(Self {
            workspace,
            repo_scope,
            memories,
            web,
            browser: Mutex::new(None),
            mcp,
            lsp: Arc::new(lsp),
            worktrees: Mutex::new(WorktreeLsp {
                configs: config.lsp_servers.clone(),
                active: HashMap::new(),
            }),
        })
    }

    pub fn has_lsp_servers(&self) -> bool {
        !self.lsp.statuses().is_empty()
    }

    pub fn descriptors(&self) -> Vec<ToolDescriptor> {
        let mut descriptors = web::descriptors();
        if self.browser.lock().unwrap().is_some() {
            descriptors.push(browser::descriptor());
        }
        descriptors.push(memory::descriptor());
        descriptors.extend(self.lsp.descriptors());
        descriptors.extend(self.mcp.descriptors());
        descriptors
    }

    pub fn contains(&self, name: &str) -> bool {
        if name == "open_browser" {
            return self.browser.lock().unwrap().is_some();
        }
        matches!(
            name,
            "web_fetch" | "web_search" | "memory" | "lsp" | "rename_symbol" | "code_action"
        ) || self.mcp.contains(name)
    }

    pub fn tool_capabilities(&self, name: &str) -> ToolCapabilities {
        match name {
            "open_browser" => ToolCapabilities {
                mutates_state: true,
                external_access: true,
                requires_approval: true,
                ..Default::default()
            },
            "memory" => ToolCapabilities {
                plan_safe: true,
                ..Default::default()
            },
            "web_fetch" | "web_search" => ToolCapabilities {
                external_access: true,
                plan_safe: true,
                ..Default::default()
            },
            "lsp" => ToolCapabilities {
                plan_safe: true,
                ..Default::default()
            },
            "rename_symbol" | "code_action" => ToolCapabilities {
                mutates_workspace: true,
                ..Default::default()
            },
            _ => ToolCapabilities {
                external_access: true,
                mutates_workspace: true,
                executes_process: true,
                ..Default::default()
            },
        }
    }

    pub fn prepared_capabilities(&self, tool: &PreparedTool) -> Result<ToolCapabilities> {
        self.check_workspace(&tool.invocation.workspace)?;
        let bound: BoundService = serde_json::from_value(tool.specification.clone())?;
        bound.validate(&tool.invocation)?;
        Ok(
            if (tool.invocation.name == "memory" && tool.invocation.input["action"] == "list")
                || (tool.invocation.name == "code_action"
                    && tool.invocation.input.get("apply").is_none())
            {
                ToolCapabilities {
                    plan_safe: true,
                    ..Default::default()
                }
            } else {
                self.tool_capabilities(&tool.invocation.name)
            },
        )
    }

    pub fn prepared_authorization_requirements(
        &self,
        tool: &PreparedTool,
    ) -> Result<Vec<crate::kernel::PreparedAuthorizationRequirement>> {
        let workspace = self.check_workspace(&tool.invocation.workspace)?;
        let bound: BoundService = serde_json::from_value(tool.specification.clone())?;
        bound.validate(&tool.invocation)?;
        match &bound.action {
            ServiceAction::Lsp(spec) => Ok(lsp::LspService::prepared_targets(
                &tool.invocation.name,
                &tool.invocation.input,
                spec,
                &workspace,
            )?
            .into_iter()
            .map(|path| crate::kernel::PreparedAuthorizationRequirement::EditFile { path })
            .collect()),
            _ => Ok(Vec::new()),
        }
    }

    pub async fn system_context(&self, workspace: &str, base: &str) -> Result<String> {
        self.check_workspace(workspace)?;
        crate::core::memory::with_memory_context(
            base.to_owned(),
            self.workspace.to_string_lossy().into_owned(),
            Some(self.memories.clone()),
        )
        .await
    }

    pub fn repo_scope(&self) -> MemoryScope {
        self.repo_scope.clone()
    }

    pub fn memory_entries(&self, scope: &MemoryScope, offset: usize) -> Result<Vec<MemoryEntry>> {
        ensure!(
            *scope == MemoryScope::Global || *scope == self.repo_scope,
            "memory scope is outside this service workspace"
        );
        self.memories.list_page(scope, offset, 50)
    }

    pub fn mcp_statuses(&self) -> Vec<McpStatus> {
        self.mcp.statuses()
    }

    pub fn mcp_tool_names(&self) -> std::collections::HashMap<String, Vec<String>> {
        self.mcp.tool_names_by_server()
    }

    pub async fn reload_mcp(
        &self,
        configs: &[crate::core::config::McpServerConfig],
        mode: McpReloadMode,
    ) -> Vec<McpStatus> {
        self.mcp.reload(configs, &self.workspace, mode).await
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn lsp_statuses(&self) -> Vec<(String, crate::core::lsp::Health)> {
        self.lsp.statuses()
    }

    pub fn reload_lsp(
        &self,
        configs: &[LspServerConfig],
        force_target: Option<&str>,
    ) -> Vec<(String, crate::core::lsp::Health)> {
        let mut worktrees = self.worktrees.lock().unwrap();
        worktrees.configs = configs.to_vec();
        worktrees.active.clear();
        self.lsp.reload(configs, force_target)
    }

    fn lsp_for(&self, workspace: &Path) -> Arc<lsp::LspService> {
        if workspace == self.workspace {
            return self.lsp.clone();
        }
        let mut worktrees = self.worktrees.lock().unwrap();
        let WorktreeLsp { configs, active } = &mut *worktrees;
        active
            .entry(workspace.to_owned())
            .or_insert_with(|| {
                let configs = worktree_lsp_configs(configs, &self.workspace, workspace);
                Arc::new(lsp::LspService::start(&configs, workspace))
            })
            .clone()
    }

    pub fn notify_changed(&self, workspace: &Path, path: &Path) {
        if workspace == self.workspace {
            self.lsp.notify_changed(path);
        } else if let Some(lsp) = self.worktrees.lock().unwrap().active.get(workspace) {
            lsp.notify_changed(path);
        }
    }

    pub async fn prepare(&self, invocation: Invocation) -> Result<PreparedTool> {
        let (_sender, cancel) = watch::channel(false);
        self.prepare_with_cancel(invocation, cancel).await
    }

    pub async fn prepare_with_cancel(
        &self,
        invocation: Invocation,
        cancel: watch::Receiver<bool>,
    ) -> Result<PreparedTool> {
        ensure!(
            !*cancel.borrow() && cancel.has_changed().is_ok(),
            "service preparation cancelled"
        );
        let workspace = self.check_workspace(&invocation.workspace)?;
        ensure!(
            serde_json::to_vec(&invocation.input)?.len() <= INPUT_LIMIT,
            "service input exceeds {INPUT_LIMIT} bytes"
        );
        let name = invocation.name.as_str();
        let action = match name {
            "open_browser" => ServiceAction::OpenBrowser(self.prepare_browser(&invocation)?),
            "web_fetch" | "web_search" => {
                ServiceAction::Web(WebRequest::prepare(name, &invocation.input)?)
            }
            "memory" => {
                ServiceAction::Memory(MemoryRequest::prepare(&invocation.input, &self.repo_scope)?)
            }
            "lsp" | "rename_symbol" | "code_action" => ServiceAction::Lsp(
                self.lsp_for(&workspace)
                    .prepare_with_cancel(name, &invocation.input, cancel)
                    .await?,
            ),
            _ if self.mcp.contains(name) => {
                ServiceAction::Mcp(self.prepare_mcp(&workspace, &invocation)?)
            }
            _ => anyhow::bail!("unknown integration tool: {name}"),
        };
        let preview = match &action {
            ServiceAction::OpenBrowser(request) => {
                format!("Request sidebar preview: {}", request.url)
            }
            ServiceAction::Web(WebRequest::Fetch { url, .. }) => format!("Fetch {url}"),
            ServiceAction::Web(WebRequest::Search { query, .. }) => format!("Search web: {query}"),
            ServiceAction::Memory(request) => request.summary(),
            ServiceAction::Lsp(spec) => lsp::LspService::prepared_preview(spec)?,
            ServiceAction::Mcp(_) => format!("MCP {name}: {}", invocation.input),
        };
        let preview = text_preview(&preview, 4096);
        let presentation = Some(ToolPresentation {
            title: name.into(),
            target: None,
            body: ToolBody::Text {
                text: preview.clone(),
            },
            details: vec![format!(
                "Workspace: {}",
                dunce::simplified(&workspace).display()
            )],
        });
        let bound = BoundService {
            version: 1,
            invocation_sha256: invocation_digest(&invocation)?,
            action_sha256: action_digest(&invocation, &action)?,
            action,
        };
        Ok(PreparedTool {
            invocation,
            specification: serde_json::to_value(bound)?,
            preview,
            presentation,
        })
    }

    pub async fn execute(
        &self,
        tool: PreparedTool,
        cancel: watch::Receiver<bool>,
    ) -> Result<ToolOutcome> {
        let workspace = self.check_workspace(&tool.invocation.workspace)?;
        let bound: BoundService = serde_json::from_value(tool.specification)?;
        bound.validate(&tool.invocation)?;
        if *cancel.borrow() || cancel.has_changed().is_err() {
            return Ok(cancelled_before_dispatch());
        }
        let name = tool.invocation.name.as_str();
        match &bound.action {
            ServiceAction::Lsp(spec) => {
                lsp::LspService::validate_prepared(name, &tool.invocation.input, spec)?
            }
            ServiceAction::Mcp(spec) => ensure!(
                *spec == self.prepare_mcp(&workspace, &tool.invocation)?,
                "prepared MCP request changed"
            ),
            _ => {}
        }
        let mut result = match bound.action {
            ServiceAction::Memory(request) => {
                ensure!(
                    name == "memory"
                        && request
                            == MemoryRequest::prepare(&tool.invocation.input, &self.repo_scope)?,
                    "prepared memory request changed"
                );
                memory::execute(self.memories.clone(), request, cancel).await?
            }
            ServiceAction::Lsp(spec) => {
                self.lsp_for(&workspace)
                    .execute(name, &spec, &cancel)
                    .await?
            }
            action => {
                let work = async {
                    match action {
                        ServiceAction::OpenBrowser(request) => {
                            self.request_browser(&tool.invocation, request)
                        }
                        ServiceAction::Web(request) => {
                            ensure!(
                                request == WebRequest::prepare(name, &tool.invocation.input)?,
                                "prepared web request changed"
                            );
                            web::execute(&self.web, &request).await
                        }
                        ServiceAction::Mcp(spec) => self.mcp.execute(name, &spec).await,
                        ServiceAction::Memory(_) | ServiceAction::Lsp(_) => unreachable!(),
                    }
                };
                let mut cancellation = cancel.clone();
                tokio::select! {
                    biased;
                    _ = crate::kernel::cancelled(&mut cancellation) => return Ok(interrupted()),
                    result = tokio::time::timeout(REQUEST_TIMEOUT, work) => result.context("integration request timed out; external effect may be uncertain")??,
                }
            }
        };
        ensure!(
            result.text.len() <= RESULT_LIMIT,
            "integration result exceeds {RESULT_LIMIT} bytes"
        );
        if result.presentation.is_none() {
            result.presentation = Some(ToolResultPresentation {
                body_preview: Some(text_preview(&result.text, 4096)),
                ..Default::default()
            });
        }
        Ok(result)
    }

    fn prepare_mcp(&self, workspace: &Path, invocation: &Invocation) -> Result<Value> {
        ensure!(
            workspace == self.workspace,
            "MCP servers are bound to the session workspace and unavailable in other worktrees"
        );
        self.mcp.prepare(&invocation.name, &invocation.input)
    }

    fn check_workspace(&self, workspace: &str) -> Result<PathBuf> {
        let workspace = std::fs::canonicalize(workspace)?;
        ensure!(
            workspace == self.workspace || same_repository_worktree(&self.workspace, &workspace),
            "service workspace does not match invocation"
        );
        Ok(workspace)
    }
}

fn worktree_lsp_configs(
    configs: &[LspServerConfig],
    session: &Path,
    workspace: &Path,
) -> Vec<LspServerConfig> {
    // Project config resolves roots to absolute paths. Rebase only the server's
    // working directory, never its trusted command or arguments.
    configs
        .iter()
        .filter_map(|config| {
            let root = session.join(&config.root).canonicalize().ok()?;
            let relative = root.strip_prefix(session).ok()?;
            let target = workspace.join(relative).canonicalize().ok()?;
            let mut config = config.clone();
            config.root = target.strip_prefix(workspace).ok()?.to_str()?.to_owned();
            Some(config)
        })
        .collect()
}

impl BoundService {
    fn validate(&self, invocation: &Invocation) -> Result<()> {
        ensure!(
            self.version == 1 && self.invocation_sha256 == invocation_digest(invocation)?,
            "prepared service invocation changed"
        );
        ensure!(
            self.action_sha256 == action_digest(invocation, &self.action)?,
            "prepared service action changed"
        );
        Ok(())
    }
}

fn action_digest(invocation: &Invocation, action: &ServiceAction) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&serde_json::to_value((
            invocation, action
        ))?)?)
    ))
}

fn invocation_digest(invocation: &Invocation) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(invocation)?)
    ))
}

async fn cancelled(mut cancel: watch::Receiver<bool>) {
    crate::kernel::cancelled(&mut cancel).await;
}

fn text_preview(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.into();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n…[preview truncated; full result retained]",
        &text[..end]
    )
}

fn outcome(text: String) -> ToolOutcome {
    ToolOutcome {
        presentation: Some(ToolResultPresentation {
            body_preview: Some(text_preview(&text, 4096)),
            ..Default::default()
        }),
        text,
        is_error: false,
        interrupted: false,
    }
}

#[cfg(test)]
mod tests;

fn cancelled_before_dispatch() -> ToolOutcome {
    ToolOutcome {
        text: "Integration request cancelled before dispatch; nothing changed.".into(),
        is_error: true,
        interrupted: false,
        presentation: None,
    }
}

fn interrupted() -> ToolOutcome {
    ToolOutcome {
        text:
            "Integration request cancelled; an already dispatched external effect may be uncertain."
                .into(),
        is_error: true,
        interrupted: true,
        presentation: None,
    }
}
