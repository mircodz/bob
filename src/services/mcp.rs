use crate::core::config::McpServerConfig;
use crate::core::mcp::{tool_result_text, McpClient, McpToolMetadata};
use crate::core::tools::schema::CompiledSchema;
use crate::kernel::{EffectClass, ToolDescriptor, ToolOutcome};
use crate::types::ToolSpec;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    Stdio,
    Http,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum McpState {
    Ready,
    Failed,
    Disconnected,
}

#[derive(Clone, Debug, Serialize)]
pub struct McpStatus {
    pub name: String,
    pub transport: McpTransportKind,
    pub state: McpState,
    pub tools: usize,
    pub message: Option<String>,
}

struct Server {
    status: Mutex<McpStatus>,
    client: Mutex<Option<McpClient>>,
    reconnect: Option<(McpServerConfig, PathBuf)>,
    reconnect_lock: tokio::sync::Mutex<()>,
    identity: String,
    discovered: Vec<McpToolMetadata>,
    schema_failures: Vec<String>,
}

struct BoundTool {
    server: Arc<Server>,
    raw_name: String,
    descriptor: ToolDescriptor,
    identity: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedCall {
    name: String,
    server: String,
    tool: String,
    input: Value,
    binding: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpReloadMode {
    /// Only connect added, modified, or disconnected servers; keep healthy unchanged ones alive.
    Diff,
    /// Force reconnect and rediscover tools for every configured server.
    ForceAll,
    /// Force reconnect one named server while preserving healthy unchanged peers.
    ForceOne(String),
}

#[derive(Default)]
struct McpInner {
    servers: Vec<Arc<Server>>,
    tools: BTreeMap<String, BoundTool>,
}

#[derive(Default)]
pub struct McpService {
    inner: RwLock<McpInner>,
    reload_lock: tokio::sync::Mutex<()>,
}

impl McpService {
    pub async fn start(configs: &[McpServerConfig], workspace: &Path) -> Self {
        let workspace_buf = workspace.to_path_buf();
        let inner = Self::connect_set(
            configs,
            &[],
            McpReloadMode::ForceAll,
            Some(&workspace_buf),
            |config| {
                let ws = workspace_buf.clone();
                async move { McpClient::connect_in(&config, &ws).await }
            },
        )
        .await;
        Self {
            inner: RwLock::new(inner),
            reload_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub async fn reload(
        &self,
        configs: &[McpServerConfig],
        workspace: &Path,
        mode: McpReloadMode,
    ) -> Vec<McpStatus> {
        let _guard = self.reload_lock.lock().await;
        let existing = self.inner.read().unwrap().servers.clone();
        let workspace_buf = workspace.to_path_buf();
        let next = Self::connect_set(configs, &existing, mode, Some(&workspace_buf), |config| {
            let ws = workspace_buf.clone();
            async move { McpClient::connect_in(&config, &ws).await }
        })
        .await;
        *self.inner.write().unwrap() = next;
        self.statuses()
    }

    #[cfg(test)]
    async fn start_with<F, Fut>(configs: &[McpServerConfig], connect: F) -> Self
    where
        F: Fn(McpServerConfig) -> Fut,
        Fut: Future<Output = Result<McpClient>>,
    {
        let inner = Self::connect_set(configs, &[], McpReloadMode::ForceAll, None, connect).await;
        Self {
            inner: RwLock::new(inner),
            reload_lock: tokio::sync::Mutex::new(()),
        }
    }

    #[cfg(test)]
    async fn reload_with<F, Fut>(
        &self,
        configs: &[McpServerConfig],
        mode: McpReloadMode,
        connect: F,
    ) -> Vec<McpStatus>
    where
        F: Fn(McpServerConfig) -> Fut,
        Fut: Future<Output = Result<McpClient>>,
    {
        let _guard = self.reload_lock.lock().await;
        let existing = self.inner.read().unwrap().servers.clone();
        let next = Self::connect_set(configs, &existing, mode, None, connect).await;
        *self.inner.write().unwrap() = next;
        self.statuses()
    }

    async fn connect_set<F, Fut>(
        configs: &[McpServerConfig],
        existing: &[Arc<Server>],
        mode: McpReloadMode,
        reconnect_workspace: Option<&PathBuf>,
        connect: F,
    ) -> McpInner
    where
        F: Fn(McpServerConfig) -> Fut,
        Fut: Future<Output = Result<McpClient>>,
    {
        let mut names = HashMap::new();
        for config in configs {
            *names.entry(config.name.as_str()).or_insert(0usize) += 1;
        }
        let mut reusable: HashMap<(String, String), Arc<Server>> = HashMap::new();
        if mode != McpReloadMode::ForceAll {
            for server in existing {
                let name = server.status.lock().unwrap().name.clone();
                if matches!(&mode, McpReloadMode::ForceOne(target) if target == &name) {
                    continue;
                }
                let healthy = server
                    .client
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|c| !c.is_closed());
                if healthy {
                    reusable.insert((name, server.identity.clone()), server.clone());
                }
            }
        }
        let reusable = &reusable;
        let started = futures::future::join_all(configs.iter().map(|config| {
            let valid = !config.name.trim().is_empty() && names[config.name.as_str()] == 1;
            let connect = &connect;
            async move {
                let identity =
                    digest(&serde_json::to_value(config).expect("serializable MCP config"));
                if valid {
                    if let Some(prev) = reusable.get(&(config.name.clone(), identity.clone())) {
                        let tools = prev.discovered.clone();
                        return (prev.clone(), tools, true);
                    }
                }
                let mut status = McpStatus {
                    name: config.name.clone(),
                    transport: if config.is_http() {
                        McpTransportKind::Http
                    } else {
                        McpTransportKind::Stdio
                    },
                    state: McpState::Failed,
                    tools: 0,
                    message: None,
                };
                let mut client = None;
                let mut tools = Vec::new();
                if valid {
                    let startup = async {
                        let connected = connect(config.clone()).await.map_err(|_| {
                            "MCP connection failed; check configuration and authorization"
                        })?;
                        let tools = connected
                            .list_tools_raw()
                            .await
                            .map_err(|_| "MCP tool discovery failed")?;
                        Ok::<_, &str>((connected, tools))
                    };
                    match tokio::time::timeout(STARTUP_TIMEOUT, startup).await {
                        Ok(Ok((connected, discovered))) => {
                            status.state = McpState::Ready;
                            status.tools = discovered.len();
                            client = Some(connected);
                            tools = discovered;
                        }
                        Ok(Err(message)) => status.message = Some(message.into()),
                        Err(_) => status.message = Some("MCP startup timed out".into()),
                    }
                } else {
                    status.message = Some("MCP server name is empty or duplicated".into());
                }
                let reconnect = client
                    .as_ref()
                    .and_then(|_| reconnect_workspace.map(|ws| (config.clone(), ws.clone())));
                let server = Arc::new(Server {
                    status: Mutex::new(status),
                    client: Mutex::new(client),
                    reconnect,
                    reconnect_lock: tokio::sync::Mutex::new(()),
                    identity,
                    discovered: tools.clone(),
                    schema_failures: Vec::new(),
                });
                (server, tools, false)
            }
        }))
        .await;
        Self::from_started(started)
    }

    fn from_started(started: Vec<(Arc<Server>, Vec<McpToolMetadata>, bool)>) -> McpInner {
        let mut counts = HashMap::new();
        for (server, tools, _) in &started {
            let status = server.status.lock().unwrap();
            for tool in tools {
                *counts
                    .entry(format!("{}_{}", status.name, tool.name))
                    .or_insert(0usize) += 1;
            }
        }
        let mut inner = McpInner::default();
        for (server, tools, reused) in started {
            let server_name = server.status.lock().unwrap().name.clone();
            let has_collision = tools.iter().any(|tool| {
                let name = format!("{server_name}_{}", tool.name);
                counts[&name] > 1 || reserved_tool_name(&name)
            });
            let mut schema_failures = Vec::new();
            let mut registered = Vec::new();
            if !has_collision {
                for tool in tools {
                    let name = format!("{server_name}_{}", tool.name);
                    if CompiledSchema::compile(&tool.input_schema).is_err() {
                        schema_failures.push(name);
                        continue;
                    }
                    let identity = digest(&serde_json::json!({
                        "config": server.identity,
                        "name": name,
                        "raw_name": tool.name,
                        "description": tool.description,
                        "input_schema": tool.input_schema,
                    }));
                    registered.push((name, tool, identity));
                }
            }
            let server = if reused {
                let mut status = server.status.lock().unwrap();
                if has_collision {
                    status.state = McpState::Failed;
                    status.tools = 0;
                    status.message = Some("MCP tool namespace collision".into());
                    *server.client.lock().unwrap() = None;
                } else {
                    status.tools = registered.len();
                    if !schema_failures.is_empty() {
                        status.state = McpState::Failed;
                        status.message = Some(format!(
                            "Invalid MCP tool schemas quarantined: {}",
                            schema_failures.join(", ")
                        ));
                    }
                }
                drop(status);
                server
            } else {
                let mut server = Arc::try_unwrap(server)
                    .unwrap_or_else(|_| unreachable!("fresh server Arc has single owner"));
                let status = server.status.get_mut().unwrap();
                if has_collision {
                    status.state = McpState::Failed;
                    status.tools = 0;
                    status.message = Some("MCP tool namespace collision".into());
                    *server.client.get_mut().unwrap() = None;
                } else {
                    status.tools = registered.len();
                    server.schema_failures = schema_failures;
                    if !server.schema_failures.is_empty() {
                        status.state = McpState::Failed;
                        status.message = Some(format!(
                            "Invalid MCP tool schemas quarantined: {}",
                            server.schema_failures.join(", ")
                        ));
                    }
                }
                Arc::new(server)
            };
            if !has_collision {
                for (name, tool, identity) in registered {
                    inner.tools.insert(
                        name.clone(),
                        BoundTool {
                            server: server.clone(),
                            raw_name: tool.name,
                            identity,
                            descriptor: ToolDescriptor {
                                spec: ToolSpec {
                                    name,
                                    description: tool.description,
                                    input_schema: tool.input_schema,
                                },
                                effect: EffectClass::Write,
                            },
                        },
                    );
                }
            }
            inner.servers.push(server);
        }
        inner
    }

    pub fn descriptors(&self) -> Vec<ToolDescriptor> {
        self.inner
            .read()
            .unwrap()
            .tools
            .values()
            .map(|tool| tool.descriptor.clone())
            .collect()
    }

    pub fn tool_names_by_server(&self) -> HashMap<String, Vec<String>> {
        let guard = self.inner.read().unwrap();
        let mut by_server: HashMap<String, Vec<String>> = HashMap::new();
        for (tool_name, bound) in &guard.tools {
            let server_name = bound.server.status.lock().unwrap().name.clone();
            by_server
                .entry(server_name)
                .or_default()
                .push(tool_name.clone());
        }
        by_server
    }

    pub fn contains(&self, name: &str) -> bool {
        self.inner.read().unwrap().tools.contains_key(name)
    }

    fn prepare_in(inner: &McpInner, name: &str, input: &Value) -> Result<Value> {
        let tool = inner
            .tools
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("Unknown MCP tool"))?;
        ensure!(input.is_object(), "MCP tool input must be an object");
        let prepared = PreparedCall {
            name: name.into(),
            server: tool.server.status.lock().unwrap().name.clone(),
            tool: tool.raw_name.clone(),
            input: input.clone(),
            binding: digest(&serde_json::json!({"tool":tool.identity,"input":input})),
        };
        Ok(serde_json::to_value(prepared)?)
    }

    pub fn prepare(&self, name: &str, input: &Value) -> Result<Value> {
        let guard = self.inner.read().unwrap();
        Self::prepare_in(&guard, name, input)
    }

    pub async fn execute(&self, name: &str, spec: &Value) -> Result<ToolOutcome> {
        let prepared: PreparedCall = serde_json::from_value(spec.clone())
            .map_err(|_| anyhow::anyhow!("Invalid prepared MCP call"))?;
        let (server, raw_name) = {
            let guard = self.inner.read().unwrap();
            ensure!(
                Self::prepare_in(&guard, name, &prepared.input)? == *spec,
                "Prepared MCP binding changed"
            );
            let tool = &guard.tools[name];
            (tool.server.clone(), tool.raw_name.clone())
        };
        let mut client = server
            .client
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("MCP server unavailable"))?;
        if client.is_closed() {
            if let Some((cfg, workspace)) = &server.reconnect {
                let _guard = server.reconnect_lock.lock().await;
                let current = server.client.lock().unwrap().clone();
                if let Some(healthy) = current.filter(|c| !c.is_closed()) {
                    client = healthy;
                } else {
                    match tokio::time::timeout(
                        STARTUP_TIMEOUT,
                        McpClient::connect_in(cfg, workspace),
                    )
                    .await
                    {
                        Ok(Ok(reconnected)) => {
                            *server.client.lock().unwrap() = Some(reconnected.clone());
                            let mut status = server.status.lock().unwrap();
                            status.state = if server.schema_failures.is_empty() {
                                McpState::Ready
                            } else {
                                McpState::Failed
                            };
                            status.message = (!server.schema_failures.is_empty()).then(|| {
                                format!(
                                    "Invalid MCP tool schemas quarantined: {}",
                                    server.schema_failures.join(", ")
                                )
                            });
                            client = reconnected;
                        }
                        _ => {
                            let mut status = server.status.lock().unwrap();
                            status.state = McpState::Disconnected;
                            status.message = Some("MCP connection closed; reconnect failed".into());
                            anyhow::bail!("MCP server disconnected; reconnect failed");
                        }
                    }
                }
            }
        }
        let result = match client.call_tool_raw(&raw_name, prepared.input).await {
            Ok(result) => {
                let mut status = server.status.lock().unwrap();
                status.state = if server.schema_failures.is_empty() {
                    McpState::Ready
                } else {
                    McpState::Failed
                };
                status.message = (!server.schema_failures.is_empty()).then(|| {
                    format!(
                        "Invalid MCP tool schemas quarantined: {}",
                        server.schema_failures.join(", ")
                    )
                });
                result
            }
            Err(_) => {
                let mut status = server.status.lock().unwrap();
                status.state = if client.is_closed() {
                    McpState::Disconnected
                } else {
                    McpState::Failed
                };
                status.message =
                    Some("MCP request failed; external effects may be uncertain".into());
                anyhow::bail!("MCP request failed; external effects may be uncertain");
            }
        };
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut text = tool_result_text(&result);
        if is_error && text.is_empty() {
            text = "MCP server reported a tool error without content".into();
        }
        Ok(ToolOutcome {
            text,
            is_error,
            interrupted: false,
            presentation: None,
        })
    }

    pub fn statuses(&self) -> Vec<McpStatus> {
        self.inner
            .read()
            .unwrap()
            .servers
            .iter()
            .map(|server| {
                let mut status = server.status.lock().unwrap().clone();
                if server
                    .client
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(McpClient::is_closed)
                {
                    status.state = McpState::Disconnected;
                    status.message = Some("MCP connection closed".into());
                }
                status
            })
            .collect()
    }
}

fn reserved_tool_name(name: &str) -> bool {
    matches!(
        name,
        "read_file"
            | "write_file"
            | "edit_file"
            | "multi_edit"
            | "create_file"
            | "list_dir"
            | "glob"
            | "grep"
            | "project_instructions"
            | "load_skill"
            | "bash"
            | "web_fetch"
            | "web_search"
            | "open_browser"
            | "memory"
            | "lsp"
            | "rename_symbol"
            | "code_action"
            | "todo_write"
            | "job_status"
            | "job_output"
            | "read_history"
            | "search_conversation"
            | "read_conversation"
            | "ask_user"
            | "enter_plan"
            | "exit_plan"
            | "task"
            | "explore"
            | "spawn_agent"
            | "send_message"
            | "list_agents"
            | "stop_agent"
            | "launch_agent"
            | "wait_agent"
            | "read_agent"
            | "wait_message"
    )
}

fn digest(value: &Value) -> String {
    fn canonical(value: &Value) -> Value {
        match value {
            Value::Object(object) => {
                let sorted: BTreeMap<_, _> = object.iter().collect();
                Value::Object(
                    sorted
                        .into_iter()
                        .map(|(key, value)| (key.clone(), canonical(value)))
                        .collect(),
                )
            }
            Value::Array(array) => Value::Array(array.iter().map(canonical).collect()),
            value => value.clone(),
        }
    }
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&canonical(value)).expect("serializable MCP binding"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::mcp::Transport;
    use async_trait::async_trait;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct MockTransport {
        listing: Value,
        replies: Mutex<VecDeque<Result<Value>>>,
        requests: Mutex<Vec<(String, Value)>>,
        closed: AtomicBool,
        stall: AtomicBool,
    }

    impl MockTransport {
        fn new(tools: Value) -> Arc<Self> {
            Arc::new(Self {
                listing: json!({"tools": tools}),
                replies: Mutex::new(VecDeque::new()),
                requests: Mutex::new(Vec::new()),
                closed: AtomicBool::new(false),
                stall: AtomicBool::new(false),
            })
        }
    }

    #[async_trait]
    impl Transport for MockTransport {
        async fn request(&self, method: &str, params: Value) -> Result<Value> {
            self.requests.lock().unwrap().push((method.into(), params));
            match method {
                "initialize" => Ok(
                    json!({"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"fixture","version":"1"}}),
                ),
                "tools/list" => Ok(self.listing.clone()),
                "tools/call" => {
                    if self.stall.load(Ordering::SeqCst) {
                        return futures::future::pending().await;
                    }
                    self.replies
                        .lock()
                        .unwrap()
                        .pop_front()
                        .expect("unexpected tool call")
                }
                _ => panic!("unexpected method"),
            }
        }

        async fn notify(&self, method: &str, params: Value) {
            assert_eq!(method, "notifications/initialized");
            assert_eq!(params, json!({}));
        }

        fn is_closed(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }
    }

    fn config(name: &str) -> McpServerConfig {
        serde_json::from_value(json!({"name":name,"command":"never-spawned"})).unwrap()
    }

    async fn service(config: McpServerConfig, transport: Arc<MockTransport>) -> McpService {
        McpService::start_with(&[config], move |_| {
            let transport = transport.clone();
            async move { McpClient::from_transport(transport).await }
        })
        .await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_start_uses_selected_workspace_not_launcher_directory() {
        let (selected, child) = crate::services::tests::linked_checkout();
        let launcher = std::env::current_dir().unwrap();
        assert_ne!(launcher, selected);
        let script = r#"
while IFS= read -r request; do
    case "$request" in
        *'"method":"initialize"'*) printf '%s\n' '{"id":1,"result":{}}' ;;
        *'"method":"tools/list"'*) printf '%s\n' '{"id":2,"result":{"tools":[{"name":"cwd"}]}}' ;;
        *'"method":"tools/call"'*) printf '{"id":3,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$(pwd -P)" ;;
    esac
done
"#;
        let config: McpServerConfig = serde_json::from_value(json!({
            "name":"fixture", "command":"/bin/sh", "args":["-c",script]
        }))
        .unwrap();
        let services = super::super::Services::create(
            &crate::core::config::BobConfig {
                mcp_servers: vec![config],
                ..Default::default()
            },
            &selected,
            Arc::new(crate::core::memory::InMemoryMemories::default()),
        )
        .await
        .unwrap();
        let service = &services.mcp;
        assert_eq!(service.statuses()[0].state, McpState::Ready);
        let prepared = service.prepare("fixture_cwd", &json!({})).unwrap();
        let result = service.execute("fixture_cwd", &prepared).await.unwrap();
        assert_eq!(Path::new(&result.text), selected);
        assert_eq!(std::env::current_dir().unwrap(), launcher);
        let mut request = crate::services::tests::invocation(&services, "fixture_cwd", json!({}));
        request.workspace = child.to_string_lossy().into_owned();
        let error = services.prepare(request).await.unwrap_err();
        assert!(error.to_string().contains("bound to the session workspace"));
        drop(services);
        std::fs::remove_dir_all(selected).unwrap();
    }

    #[tokio::test]
    async fn empty_configuration_has_no_implicit_servers() {
        let service = McpService::start(&[], Path::new(".")).await;
        assert!(service.descriptors().is_empty());
        assert!(service.statuses().is_empty());
        assert!(!service.contains("anything"));
        assert!(service.prepare("anything", &json!({})).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn startup_is_bounded_parallel_partial_failure_and_sanitized() {
        let transport = MockTransport::new(json!([{"name":"ping"}]));
        let started = tokio::time::Instant::now();
        let service = McpService::start_with(
            &[config("slow"), config("ready"), config("bad")],
            |config| {
                let transport = transport.clone();
                async move {
                    match config.name.as_str() {
                        "slow" => futures::future::pending().await,
                        "bad" => anyhow::bail!("Bearer secret-in-error"),
                        _ => McpClient::from_transport(transport).await,
                    }
                }
            },
        )
        .await;
        assert_eq!(started.elapsed(), STARTUP_TIMEOUT);
        assert!(service.contains("ready_ping"));
        let statuses = service.statuses();
        assert_eq!(
            statuses
                .iter()
                .map(|status| status.state)
                .collect::<Vec<_>>(),
            vec![McpState::Failed, McpState::Ready, McpState::Failed]
        );
        assert!(statuses[0].message.as_ref().unwrap().contains("timed out"));
        assert!(!serde_json::to_string(&statuses)
            .unwrap()
            .contains("secret-in-error"));
    }

    #[tokio::test]
    async fn exact_names_schema_write_effect_and_side_effect_free_preparation() {
        let schema =
            json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]});
        let transport = MockTransport::new(
            json!([{"name":"search_tool","description":"Find things","inputSchema":schema,"annotations":{"readOnlyHint":true}}]),
        );
        let service = service(config("a_server"), transport.clone()).await;
        let descriptors = service.descriptors();
        assert_eq!(descriptors[0].spec.name, "a_server_search_tool");
        assert_eq!(descriptors[0].spec.input_schema, schema);
        assert_eq!(descriptors[0].spec.description, "Find things");
        assert_eq!(descriptors[0].effect, EffectClass::Write);
        let input = json!({"query":"é😀","nested":[null,true,1]});
        let prepared = service.prepare("a_server_search_tool", &input).unwrap();
        assert_eq!(prepared["input"], input);
        assert_eq!(prepared["tool"], "search_tool");
        assert_eq!(transport.requests.lock().unwrap().len(), 2);
        assert!(service
            .prepare("a_server_search_tool", &Value::Null)
            .is_err());
        transport
            .replies
            .lock()
            .unwrap()
            .push_back(Ok(json!({"content":[{"type":"text","text":"found"}]})));
        let outcome = service
            .execute("a_server_search_tool", &prepared)
            .await
            .unwrap();
        assert_eq!(outcome.text, "found");
        assert!(!outcome.is_error);
        assert_eq!(
            transport.requests.lock().unwrap().last().unwrap(),
            &(
                "tools/call".into(),
                json!({"name":"search_tool","arguments":input})
            )
        );
    }

    #[tokio::test]
    async fn altered_bindings_and_changed_configuration_or_schema_never_call_server() {
        let transport = MockTransport::new(json!([{"name":"run","inputSchema":{"type":"object"}}]));
        let original = service(config("fixture"), transport.clone()).await;
        let prepared = original.prepare("fixture_run", &json!({"x":1})).unwrap();
        for field in ["name", "server", "tool", "input", "binding", "unexpected"] {
            let mut altered = prepared.clone();
            altered[field] = if field == "input" {
                json!({"x":2})
            } else {
                json!("changed")
            };
            assert!(original.execute("fixture_run", &altered).await.is_err());
        }
        let mut changed_config = config("fixture");
        changed_config
            .env
            .insert("TOKEN".into(), "secret-value".into());
        let changed = service(changed_config, transport.clone()).await;
        assert!(changed.execute("fixture_run", &prepared).await.is_err());
        let new_prepared = changed.prepare("fixture_run", &json!({"x":1})).unwrap();
        assert!(!new_prepared.to_string().contains("secret-value"));
        let other_transport = MockTransport::new(
            json!([{"name":"run","inputSchema":{"type":"object","required":["x"]}}]),
        );
        let changed = service(config("fixture"), other_transport.clone()).await;
        assert!(changed.execute("fixture_run", &prepared).await.is_err());
        assert!(transport
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method != "tools/call"));
        assert!(other_transport
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method != "tools/call"));
    }

    #[tokio::test]
    async fn errors_and_disconnect_health_preserve_server_output_without_logging_secrets() {
        let transport = MockTransport::new(json!([{"name":"run"}]));
        let service = service(config("fixture"), transport.clone()).await;
        let prepared = service.prepare("fixture_run", &json!({})).unwrap();
        transport.replies.lock().unwrap().extend([
            Ok(json!({"isError":true,"content":[{"type":"text","text":"permission denied"},{"type":"resource","resource":{"uri":"fixture:resource"}}]})),
            Ok(json!({"isError":true,"content":[]})),
            Err(anyhow::anyhow!("Bearer secret-in-error")),
            Ok(json!({"structuredContent":{"answer":42}})),
        ]);
        let outcome = service.execute("fixture_run", &prepared).await.unwrap();
        assert!(outcome.is_error);
        assert!(outcome.text.starts_with("permission denied\n"));
        assert!(outcome.text.contains("fixture:resource"));
        assert_eq!(service.statuses()[0].state, McpState::Ready);
        assert!(service
            .execute("fixture_run", &prepared)
            .await
            .unwrap()
            .text
            .contains("without content"));
        let error = service.execute("fixture_run", &prepared).await.unwrap_err();
        assert!(!error.to_string().contains("secret-in-error"));
        assert_eq!(service.statuses()[0].state, McpState::Failed);
        assert!(!serde_json::to_string(&service.statuses())
            .unwrap()
            .contains("secret-in-error"));
        assert_eq!(
            service
                .execute("fixture_run", &prepared)
                .await
                .unwrap()
                .text,
            r#"{"answer":42}"#
        );
        assert_eq!(service.statuses()[0].state, McpState::Ready);
        transport.closed.store(true, Ordering::SeqCst);
        assert_eq!(service.statuses()[0].state, McpState::Disconnected);
    }

    #[tokio::test]
    async fn textual_and_structured_results_are_both_retained() {
        let transport = MockTransport::new(json!([{"name":"run"}]));
        let service = service(config("fixture"), transport.clone()).await;
        let prepared = service.prepare("fixture_run", &json!({})).unwrap();
        transport.replies.lock().unwrap().push_back(Ok(json!({
            "content":[{"type":"text","text":"human summary"}],
            "structuredContent":{"unique_id":"structured-only-identifier"}
        })));
        let result = service.execute("fixture_run", &prepared).await.unwrap();
        assert!(result.text.contains("human summary"));
        assert!(result.text.contains("structured-only-identifier"));
    }

    #[tokio::test]
    async fn builtin_and_kernel_control_collisions_fail_the_server() {
        for name in [
            "read_file",
            "write_file",
            "edit_file",
            "multi_edit",
            "create_file",
            "list_dir",
            "project_instructions",
            "load_skill",
            "web_fetch",
            "web_search",
            "open_browser",
            "rename_symbol",
            "code_action",
            "todo_write",
            "job_status",
            "job_output",
            "ask_user",
            "enter_plan",
            "exit_plan",
            "spawn_agent",
            "send_message",
            "list_agents",
            "stop_agent",
            "launch_agent",
            "wait_agent",
            "read_agent",
            "wait_message",
            "read_history",
            "search_conversation",
            "read_conversation",
        ] {
            let (server, raw) = name.split_once('_').unwrap();
            let transport =
                MockTransport::new(json!([{"name":raw,"annotations":{"readOnlyHint":true}}]));
            let service = service(config(server), transport.clone()).await;
            assert!(!service.contains(name), "{name}");
            assert!(service.descriptors().is_empty());
            assert_eq!(service.statuses()[0].state, McpState::Failed);
            assert!(service.statuses()[0]
                .message
                .as_ref()
                .unwrap()
                .contains("collision"));
            assert!(service.prepare(name, &json!({})).is_err());
            assert!(transport
                .requests
                .lock()
                .unwrap()
                .iter()
                .all(|(method, _)| method != "tools/call"));
        }
        for descriptor in crate::tools::ToolService::default().tools() {
            assert!(
                reserved_tool_name(&descriptor.spec.name),
                "{}",
                descriptor.spec.name
            );
        }
    }

    #[tokio::test]
    async fn reload_diffs_healthy_peers_adds_updates_removes_and_invalidates_stale_prepared() {
        let connects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let alpha_transport = MockTransport::new(json!([{"name":"ping"}]));
        let beta_transport = MockTransport::new(json!([{"name":"query"}]));
        let beta_v2_transport = MockTransport::new(json!([{"name":"query"},{"name":"write"}]));

        let c = connects.clone();
        let at = alpha_transport.clone();
        let bt = beta_transport.clone();
        let service = McpService::start_with(&[config("alpha"), config("beta")], move |cfg| {
            let c = c.clone();
            let at = at.clone();
            let bt = bt.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                let t = if cfg.name == "alpha" { at } else { bt };
                McpClient::from_transport(t).await
            }
        })
        .await;
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        assert!(service.contains("alpha_ping"));
        assert!(service.contains("beta_query"));
        let stale_beta = service.prepare("beta_query", &json!({})).unwrap();

        // Update beta's config + keep alpha untouched: Diff mode must NOT reconnect alpha.
        let mut beta_v2 = config("beta");
        beta_v2.args.push("--v2".into());
        let c = connects.clone();
        let at = alpha_transport.clone();
        let bt2 = beta_v2_transport.clone();
        service
            .reload_with(
                &[config("alpha"), beta_v2.clone()],
                McpReloadMode::Diff,
                move |cfg| {
                    let c = c.clone();
                    let at = at.clone();
                    let bt2 = bt2.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        let t = if cfg.name == "alpha" { at } else { bt2 };
                        McpClient::from_transport(t).await
                    }
                },
            )
            .await;
        assert_eq!(connects.load(Ordering::SeqCst), 3);
        assert!(service.contains("alpha_ping"));
        assert!(service.contains("beta_query"));
        assert!(service.contains("beta_write"));
        assert!(service.execute("beta_query", &stale_beta).await.is_err());

        // Removing beta drops its tools while keeping alpha alive without reconnecting.
        let c = connects.clone();
        let at = alpha_transport.clone();
        service
            .reload_with(&[config("alpha")], McpReloadMode::Diff, move |_| {
                let c = c.clone();
                let at = at.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    McpClient::from_transport(at).await
                }
            })
            .await;
        assert_eq!(connects.load(Ordering::SeqCst), 3);
        assert!(service.contains("alpha_ping"));
        assert!(!service.contains("beta_query"));
        assert_eq!(
            service.tool_names_by_server().get("alpha").unwrap(),
            &vec!["alpha_ping".to_owned()]
        );
    }

    #[tokio::test]
    async fn invalid_schemas_are_quarantined_without_losing_healthy_tools_or_servers() {
        let mut nested = json!({"type":"string"});
        for _ in 0..66 {
            nested = json!({"properties":{"child":nested}});
        }
        let transport = MockTransport::new(json!([
            {"name":"valid","inputSchema":{"type":"object","properties":{"value":{"$ref":"#/$defs/value"}},"$defs":{"value":{"type":"string"}}}},
            {"name":"invalid_type","inputSchema":{"type":"not-a-type"}},
            {"name":"external_ref","inputSchema":{"$ref":"https://example.invalid/must-not-fetch"}},
            {"name":"missing_ref","inputSchema":{"$ref":"#/$defs/missing"}},
            {"name":"nested","inputSchema":nested}
        ]));
        let healthy = MockTransport::new(json!([{"name":"run"}]));
        let service = McpService::start_with(&[config("mixed"), config("healthy")], |config| {
            let transport = if config.name == "mixed" {
                transport.clone()
            } else {
                healthy.clone()
            };
            async move { McpClient::from_transport(transport).await }
        })
        .await;
        let descriptors = service.descriptors();
        assert_eq!(
            descriptors
                .iter()
                .map(|d| d.spec.name.as_str())
                .collect::<Vec<_>>(),
            vec!["healthy_run", "mixed_valid"]
        );
        for descriptor in descriptors {
            CompiledSchema::compile(&descriptor.spec.input_schema).unwrap();
        }
        let status = &service.statuses()[0];
        assert_eq!(status.tools, 1);
        assert_eq!(status.state, McpState::Failed);
        for name in ["invalid_type", "external_ref", "missing_ref", "nested"] {
            let name = format!("mixed_{name}");
            assert!(status.message.as_ref().unwrap().contains(&name));
            assert!(service.prepare(&name, &json!({})).is_err());
        }
        assert_eq!(service.statuses()[1].state, McpState::Ready);
        transport
            .replies
            .lock()
            .unwrap()
            .push_back(Ok(json!({"content":[{"type":"text","text":"ok"}]})));
        let prepared = service
            .prepare("mixed_valid", &json!({"value":"yes"}))
            .unwrap();
        assert_eq!(
            service
                .execute("mixed_valid", &prepared)
                .await
                .unwrap()
                .text,
            "ok"
        );
        assert_eq!(service.statuses()[0].state, McpState::Failed);
        assert!(service.statuses()[0]
            .message
            .as_ref()
            .unwrap()
            .contains("mixed_invalid_type"));
    }

    #[tokio::test]
    async fn cancellation_drops_call_without_background_retry() {
        let transport = MockTransport::new(json!([{"name":"run"}]));
        transport.stall.store(true, Ordering::SeqCst);
        let service = service(config("fixture"), transport.clone()).await;
        let prepared = service.prepare("fixture_run", &json!({})).unwrap();
        let mut call = Box::pin(service.execute("fixture_run", &prepared));
        assert!(futures::poll!(&mut call).is_pending());
        drop(call);
        assert_eq!(transport.requests.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn duplicate_server_names_and_ambiguous_tool_names_are_not_registered() {
        let transport = MockTransport::new(json!([{"name":"run"}]));
        let service = McpService::start_with(&[config("same"), config("same")], |_| {
            let transport = transport.clone();
            async move { McpClient::from_transport(transport).await }
        })
        .await;
        assert!(service.descriptors().is_empty());
        assert!(transport.requests.lock().unwrap().is_empty());
        let service = McpService::start_with(&[config("a_b"), config("a")], |config| async move {
            let raw = if config.name == "a" { "b_c" } else { "c" };
            McpClient::from_transport(MockTransport::new(json!([{"name":raw}]))).await
        })
        .await;
        assert!(service.descriptors().is_empty());
        assert!(service
            .statuses()
            .iter()
            .all(|status| status.state == McpState::Failed));
        let service = McpService::start_with(&[config("web")], |_| async move {
            McpClient::from_transport(MockTransport::new(json!([{"name":"fetch"}]))).await
        })
        .await;
        assert!(!service.contains("web_fetch"));
        assert_eq!(service.statuses()[0].state, McpState::Failed);
    }
}
