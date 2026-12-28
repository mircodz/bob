use crate::core::customizations::{Agent, Catalog};
use crate::kernel::model::*;
use crate::kernel::store::*;
use anyhow::{ensure, Context};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) const SCHEMA:&str="
CREATE TABLE agents(thread TEXT PRIMARY KEY REFERENCES threads(id), role TEXT NOT NULL, blocking INTEGER NOT NULL, operation TEXT REFERENCES operations(id), outcome TEXT REFERENCES artifacts(id), state TEXT NOT NULL DEFAULT 'queued', output_schema TEXT, reported INTEGER NOT NULL DEFAULT 0, subagent_type TEXT);
CREATE INDEX agents_operation ON agents(operation);
CREATE TABLE task_groups(operation TEXT PRIMARY KEY REFERENCES operations(id), job TEXT REFERENCES jobs(id), state TEXT NOT NULL DEFAULT 'running');
CREATE TABLE coordination(id TEXT PRIMARY KEY, source TEXT NOT NULL REFERENCES threads(id), destination TEXT NOT NULL REFERENCES threads(id), submission TEXT REFERENCES submissions(id), operation TEXT REFERENCES operations(id), kind TEXT NOT NULL, text TEXT NOT NULL);
";

pub(crate) struct Scope {
    pub role: String,
    tools: Option<BTreeSet<String>>,
}

impl Scope {
    pub fn load(db: &Connection, thread: &ThreadId) -> anyhow::Result<Self> {
        let (role, tools): (String, Option<String>) = db
            .query_row(
                "SELECT role,allowed_tools FROM agents WHERE thread=?1",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_else(|| ("root".into(), None));
        Ok(Self {
            role,
            tools: tools.map(decode).transpose()?,
        })
    }

    pub fn allows(&self, name: &str) -> bool {
        allowed(&self.role, name) && self.tools.as_ref().is_none_or(|tools| tools.contains(name))
    }
}

// NULL inherits the parent's ceiling, while [] explicitly disables all tools.
fn child_tools(
    parent: Option<BTreeSet<String>>,
    requested: Option<&[String]>,
) -> Option<BTreeSet<String>> {
    let Some(requested) = requested else {
        return parent;
    };
    let mut tools = BTreeSet::new();
    for tool in requested {
        let tool = tool.trim();
        let aliases: &[&str] = match tool.to_ascii_lowercase().as_str() {
            "*" => return parent,
            "read" | "notebookread" => &[
                "read_file",
                "list_dir",
                "project_instructions",
                "load_skill",
            ],
            "search" | "grep" | "glob" if tool != "grep" && tool != "glob" => {
                &["grep", "glob", "lsp"]
            }
            "edit" | "multiedit" | "write" | "notebookedit" => &[
                "create_file",
                "edit_file",
                "multi_edit",
                "write_file",
                "rename_symbol",
                "code_action",
            ],
            "execute" | "shell" | "bash" | "powershell" => &["bash"],
            "agent" | "custom-agent" | "task" if tool != "task" => &[
                "spawn_agent",
                "task",
                "explore",
                "list_agents",
                "read_agent",
                "stop_agent",
                "wait_message",
                "send_message",
            ],
            "web" | "webfetch" | "websearch" => &["web_fetch", "web_search"],
            "todo" | "todowrite" => &["todo_write"],
            _ => &[tool],
        };
        tools.extend(aliases.iter().map(|id| (*id).to_owned()));
    }
    if let Some(parent) = parent {
        tools.retain(|name| parent.contains(name));
    }
    Some(tools)
}

#[test]
fn custom_agent_tools_accept_aliases_and_never_expand_the_parent_set() {
    let tools = |names: &[&str]| {
        child_tools(
            None,
            Some(&names.iter().map(|name| (*name).into()).collect::<Vec<_>>()),
        )
    };
    for (alias, id) in [
        ("read", "read_file"),
        ("NotebookRead", "load_skill"),
        ("Search", "grep"),
        ("Glob", "lsp"),
        ("Grep", "glob"),
        ("NOTEBOOKEDIT", "multi_edit"),
        ("Write", "create_file"),
        ("MultiEdit", "edit_file"),
        ("PowerShell", "bash"),
        ("custom-agent", "spawn_agent"),
        ("Task", "explore"),
        ("WebSearch", "web_search"),
        ("webfetch", "web_fetch"),
        ("TodoWrite", "todo_write"),
    ] {
        assert!(tools(&[alias]).unwrap().contains(id), "{alias}");
    }
    let exact = tools(&["task", "grep", "glob", "edit_file"]);
    assert_eq!(exact.as_ref().unwrap().len(), 4);
    assert_eq!(child_tools(exact.clone(), None), exact);
    assert_eq!(child_tools(exact.clone(), Some(&["*".into()])), exact);
    assert_eq!(
        child_tools(exact.clone(), Some(&["Edit".into(), "execute".into()])),
        tools(&["edit_file"])
    );
    assert_eq!(
        child_tools(exact, Some(&["unknown".into()])),
        Some(BTreeSet::new())
    );
    assert_eq!(tools(&[]), Some(BTreeSet::new()));
    assert_eq!(tools(&["*"]), None);
}

pub(crate) fn allowed(role: &str, name: &str) -> bool {
    !(role != "root" && matches!(name, "enter_plan" | "exit_plan" | "open_browser")
        || matches!(role, "task" | "explore" | "workflow")
            && matches!(
                name,
                "task" | "explore" | "spawn_agent" | "launch_agent" | "read_agent" | "ask_user"
            )
        || role == "explore"
            && matches!(
                name,
                "send_message"
                    | "wait_message"
                    | "stop_agent"
                    | "ask_user"
                    | "enter_plan"
                    | "exit_plan"
                    | "todo_write"
                    | "bash"
                    | "write_file"
                    | "create_file"
                    | "edit_file"
                    | "multi_edit"
                    | "rename_symbol"
                    | "code_action"
                    | "memory"
                    | "job_status"
                    | "job_output"
            ))
}
pub(crate) fn stop_run(tx: &Transaction<'_>, run: &RunId) -> anyhow::Result<()> {
    let thread =
        ThreadId(tx.query_row("SELECT thread FROM runs WHERE id=?1", [run], |r| r.get(0))?);
    crate::kernel::lifecycle::stop_tree(tx, &thread, true)
}
pub(crate) fn stop_child(
    tx: &Transaction<'_>,
    source: &ThreadId,
    target: &ThreadId,
) -> anyhow::Result<()> {
    ensure!(
        crate::kernel::coordination::is_descendant(tx, source, target)?,
        "can only stop descendants"
    );
    crate::kernel::lifecycle::stop_tree(tx, target, false)?;
    change(tx, Some(target), "agent_stopping", &target.0)?;
    Ok(())
}
pub(crate) const SCHEMA_REPAIR_PREFIX: &str = "Structured output repair requested:";
const MAX_OUTPUT_SCHEMA_BYTES: usize = 32 * 1024;

pub(crate) fn is_read_only_subtype(subtype: Option<&str>) -> bool {
    subtype
        .and_then(crate::kernel::child_prompts::specialty)
        .is_some_and(|spec| spec.read_only)
}

pub(crate) fn parse_reasoning(
    value: &Value,
) -> anyhow::Result<Option<crate::types::ReasoningEffort>> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => crate::types::ReasoningEffort::parse(text)
            .map(Some)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "invalid reasoning effort '{text}'; expected off, low, medium, high, or max"
                )
            }),
        _ => anyhow::bail!("reasoning must be a string"),
    }
}

fn resolve_child_model(
    requested: &str,
    parent_model: &str,
    models: &[ModelInfo],
) -> anyhow::Result<String> {
    let trimmed = requested.trim();
    ensure!(!trimmed.is_empty(), "model cannot be empty");
    if models.iter().any(|m| m.id == trimmed) {
        return Ok(trimmed.to_owned());
    }
    if !trimmed.contains(':') {
        if let Some((provider, _)) = parent_model.split_once(':') {
            let qualified = format!("{provider}:{trimmed}");
            if models.iter().any(|m| m.id == qualified) {
                return Ok(qualified);
            }
        }
    }
    let sample: Vec<&str> = models.iter().take(12).map(|m| m.id.as_str()).collect();
    if sample.is_empty() {
        anyhow::bail!("unsupported model {trimmed}; no advertised models available");
    }
    anyhow::bail!(
        "unsupported model {trimmed}; select an advertised model (e.g. {})",
        sample.join(", ")
    );
}

fn strip_outer_markdown_fence(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("```")?;
    let newline = rest.find('\n')?;
    let lang = rest[..newline].trim();
    if !lang.is_empty() && !lang.eq_ignore_ascii_case("json") {
        return None;
    }
    let body = &rest[newline + 1..];
    let inner = body.trim_end().strip_suffix("```")?;
    Some(inner.trim())
}

fn extract_last_fenced_json_block(text: &str) -> Option<&str> {
    let mut best = None;
    let mut cursor = text;
    while let Some(start) = cursor.find("```") {
        let after_open = &cursor[start + 3..];
        let Some(nl) = after_open.find('\n') else {
            break;
        };
        let lang = after_open[..nl].trim();
        let body = &after_open[nl + 1..];
        let Some(close) = body.find("```") else {
            break;
        };
        if lang.is_empty() || lang.eq_ignore_ascii_case("json") {
            let candidate = body[..close].trim();
            if !candidate.is_empty() {
                best = Some(candidate);
            }
        }
        cursor = &body[close + 3..];
    }
    best
}

fn extract_outer_json_slice(text: &str) -> Option<&str> {
    let obj = text.find('{').zip(text.rfind('}')).filter(|(a, b)| a < b);
    let arr = text.find('[').zip(text.rfind(']')).filter(|(a, b)| a < b);
    let (start, end) = match (obj, arr) {
        (Some(o), Some(a)) => {
            if o.0 <= a.0 {
                o
            } else {
                a
            }
        }
        (Some(o), None) => o,
        (None, Some(a)) => a,
        (None, None) => return None,
    };
    Some(text[start..=end].trim())
}

/// Parses and validates a structured-output child response against `schema_raw`.
/// Accepts raw JSON, outer markdown code fences, or a fenced/delimited JSON payload
/// and returns clean, fence-free canonical JSON on success.
pub(crate) fn extract_and_validate_json(schema_raw: &str, text: &str) -> anyhow::Result<String> {
    let schema: Value = serde_json::from_str(schema_raw)?;
    let validator = crate::types::CompiledSchema::compile(&schema).map_err(anyhow::Error::msg)?;

    let trimmed = text.trim();
    let mut candidates: Vec<&str> = Vec::with_capacity(4);
    if !trimmed.is_empty() {
        candidates.push(trimmed);
    }
    if let Some(unwrapped) = strip_outer_markdown_fence(trimmed) {
        candidates.push(unwrapped);
    }
    if let Some(fenced) = extract_last_fenced_json_block(trimmed) {
        if !candidates.contains(&fenced) {
            candidates.push(fenced);
        }
    }
    if let Some(slice) = extract_outer_json_slice(trimmed) {
        if !candidates.contains(&slice) {
            candidates.push(slice);
        }
    }

    let mut last_validation_error: Option<anyhow::Error> = None;
    let mut last_parse_error: Option<anyhow::Error> = None;
    for candidate in candidates {
        match serde_json::from_str::<Value>(candidate) {
            Ok(value) => match validator.validate(&value) {
                Ok(()) => return Ok(candidate.to_owned()),
                Err(err) => last_validation_error = Some(anyhow::Error::msg(err)),
            },
            Err(err) => {
                if last_parse_error.is_none() {
                    last_parse_error =
                        Some(anyhow::Error::new(err).context("final answer is not JSON"));
                }
            }
        }
    }

    Err(last_validation_error
        .or(last_parse_error)
        .unwrap_or_else(|| anyhow::anyhow!("final answer is empty; expected JSON")))
}

/// Returns a 1-shot repair notice and user prompt when a structured-output child finishes
/// with non-conforming output, has remaining request budget, and has not yet retried in
/// this run.
pub(crate) fn schema_repair_prompt(
    tx: &Transaction<'_>,
    thread: &ThreadId,
    run: &RunId,
    text: &str,
) -> anyhow::Result<Option<(String, String)>> {
    let schema: Option<String> = tx
        .query_row(
            "SELECT output_schema FROM agents WHERE thread=?1",
            [thread],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(schema_raw) = schema else {
        return Ok(None);
    };
    let Err(error) = extract_and_validate_json(&schema_raw, text) else {
        return Ok(None);
    };

    let (requests, profile_raw): (i64, String) = tx.query_row(
        "SELECT r.requests, t.profile FROM runs r JOIN threads t ON t.id=r.thread WHERE r.id=?1",
        [run],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let profile: Profile = decode(profile_raw)?;
    if requests >= i64::from(profile.max_requests) {
        return Ok(None);
    }

    let repaired_before: bool = tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM entries e
            JOIN operations o ON o.id = e.operation
            WHERE e.thread=?1 AND o.run=?2 AND e.kind='recovery' AND e.text LIKE ?3
         )",
        params![thread, run, format!("{SCHEMA_REPAIR_PREFIX}%")],
        |r| r.get(0),
    )?;
    if repaired_before {
        return Ok(None);
    }

    let err_line = format!("{error:#}");
    let notice = format!("{SCHEMA_REPAIR_PREFIX} {err_line}");
    let prompt = format!(
        "Your previous response did not conform to the required output_schema ({err_line}). \
         Reply ONLY with a single valid JSON value conforming to this JSON Schema, with no markdown fences and no surrounding prose:\n{schema_raw}"
    );
    Ok(Some((notice, prompt)))
}

pub(crate) fn validate_worktree(workspace: &str, cwd: &str) -> anyhow::Result<()> {
    let path = std::path::Path::new(cwd);
    ensure!(
        dunce::canonicalize(path).is_ok_and(|root| root == path)
            && crate::core::memory::same_repository_worktree(workspace.as_ref(), path),
        "cwd must be an existing registered worktree root of the session repository: {cwd}"
    );
    Ok(())
}

pub(crate) struct Child<'a> {
    pub name: &'a str,
    pub cwd: Option<&'a str>,
    pub prompt: &'a str,
    pub role: &'a str,
    pub subagent_type: Option<&'a str>,
    pub model: Option<&'a str>,
    pub reasoning: Option<crate::types::ReasoningEffort>,
    pub read_only: bool,
    pub blocking: bool,
    pub schema: Option<&'a Value>,
}
pub(crate) fn launch(
    tx: &Transaction<'_>,
    operation: &OperationId,
    run: &RunId,
    parent: &ThreadId,
    base: &Profile,
    models: &[ModelInfo],
    child: Child<'_>,
) -> anyhow::Result<ThreadId> {
    let session = thread_session(tx, parent)?;
    let count:usize=tx.query_row("SELECT COUNT(*) FROM threads t WHERE t.session=?1 AND t.held=0 AND (EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state IN ('active','interrupted','stopping')) OR EXISTS(SELECT 1 FROM submissions s WHERE s.thread=t.id AND s.state='queued'))",[&session],|r|r.get(0))?;
    ensure!(count < 512, "active agent concurrency limit reached");
    let depth:usize=tx.query_row("WITH RECURSIVE ancestors(id,parent_run) AS (SELECT id,parent_run FROM threads WHERE id=?1 UNION ALL SELECT t.id,t.parent_run FROM threads t JOIN runs r ON r.thread=t.id JOIN ancestors a ON a.parent_run=r.id) SELECT COUNT(*) FROM ancestors",[parent],|r|r.get(0))?;
    ensure!(depth < 16, "agent nesting limit reached");
    ensure!(
        !child.prompt.trim().is_empty() && child.prompt.len() <= 256 * 1024,
        "child prompt must contain 1..262144 bytes"
    );
    ensure!(
        !child.name.trim().is_empty() && child.name.chars().count() <= MAX_NAME_CHARS,
        "child name must contain 1..{MAX_NAME_CHARS} characters"
    );
    let mut profile = base.clone();
    let encoded_schema = match child.schema {
        Some(schema) => {
            ensure!(
                schema.is_object(),
                "output_schema must be a JSON Schema object"
            );
            let encoded = encode(schema)?;
            ensure!(
                encoded.len() <= MAX_OUTPUT_SCHEMA_BYTES,
                "output_schema exceeds {MAX_OUTPUT_SCHEMA_BYTES} byte limit"
            );
            crate::types::CompiledSchema::compile(schema)
                .map_err(|err| anyhow::anyhow!("invalid output_schema: {err}"))?;
            Some(encoded)
        }
        None => None,
    };
    let (workspace, inherited): (String, Option<String>) = tx.query_row(
        "SELECT s.workspace,t.cwd FROM threads t JOIN sessions s ON s.id=t.session WHERE t.id=?1",
        [parent],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let cwd = match child.cwd {
        None => inherited,
        Some(path) => {
            let path = std::path::Path::new(path);
            ensure!(path.is_absolute(), "cwd must be an absolute worktree path");
            let root = dunce::canonicalize(path).context("resolve agent cwd")?;
            let root = root.to_str().context("agent cwd must be valid UTF-8")?;
            validate_worktree(&workspace, root)?;
            profile.instructions = crate::core::agent::prompt::worktree_instructions(
                &profile.instructions,
                root.as_ref(),
            );
            Some(root.to_owned())
        }
    };
    let custom: Option<Agent> = match child.subagent_type {
        Some(id) if crate::kernel::child_prompts::specialty(id).is_none() => {
            ensure!(child.role != "explore", "explore cannot select an agent");
            let root = cwd.as_deref().unwrap_or(&workspace);
            let agent = Catalog::discover(root.as_ref())
                .agents
                .remove(id)
                .with_context(|| format!("unknown subagent_type {id}"))?;
            ensure!(
                !agent.disable_model_invocation,
                "subagent_type {id} disables model invocation"
            );
            Some(agent)
        }
        _ => None,
    };
    let agent = custom.as_ref();
    let tools = child_tools(
        Scope::load(tx, parent)?.tools,
        agent.and_then(|a| a.tools.as_deref()),
    );
    if let Some(model) = child
        .model
        .or_else(|| agent.and_then(|a| a.model.as_deref()))
    {
        let resolved = resolve_child_model(model, &base.model, models)?;
        ensure!(
            child.role != "explore" || resolved == base.model,
            "explore must use the parent model"
        );
        profile.model = resolved;
    }
    if let Some(reasoning) = child.reasoning {
        profile.reasoning = reasoning;
    } else if let Some(reasoning) = agent.and_then(|a| a.reasoning.as_deref()) {
        profile.reasoning = crate::types::ReasoningEffort::parse(reasoning)
            .with_context(|| format!("invalid agent reasoning effort {reasoning}"))?;
    }
    profile.read_only |= child.read_only
        || child.role == "explore"
        || is_read_only_subtype(child.subagent_type)
        || agent.is_some_and(|a| a.read_only);
    validate_profile(&profile, models)?;
    let thread = ThreadId::new();
    tx.execute(
        "INSERT INTO threads(id,session,parent_run,name,profile,cwd) VALUES(?1,?2,?3,?4,?5,?6)",
        params![thread, session, run, child.name, encode(&profile)?, cwd],
    )?;
    tx.execute(
        "INSERT INTO agents(thread,role,blocking,operation,output_schema,subagent_type,custom_agent,allowed_tools) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            thread,
            child.role,
            child.blocking,
            operation,
            encoded_schema,
            child.subagent_type,
            agent.map(encode).transpose()?,
            tools.as_ref().map(encode).transpose()?
        ],
    )?;
    submit(
        tx,
        &CommandId::new(),
        &thread,
        "coordination",
        Some(parent),
        child.prompt,
    )?;
    entry(
        tx,
        parent,
        "agent_started",
        &format!(
            "Started agent {} ({thread}) using {}",
            child.name, profile.model
        ),
        EntryData {
            operation: Some(operation),
            ..Default::default()
        },
    )?;
    Ok(thread)
}
/// Returns the failure report if schema validation overturned a completion.
pub(crate) fn settle(
    tx: &Transaction<'_>,
    thread: &ThreadId,
    state: &str,
    text: &str,
) -> anyhow::Result<Option<String>> {
    let agent: Option<(Option<String>, String, Option<String>)> = tx
        .query_row(
            "SELECT output_schema,state,outcome FROM agents WHERE thread=?1",
            [thread],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((schema, previous, outcome)) = agent else {
        return Ok(None);
    };
    if !matches!(previous.as_str(), "queued" | "running") && outcome.is_some() {
        return Ok(None);
    }
    let uncertain: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM operations WHERE thread=?1 AND state='unknown')",
        [thread],
        |r| r.get(0),
    )?;
    let state = if uncertain { "unknown" } else { state };
    let progress;
    let text = if state == "completed" {
        text
    } else {
        progress = with_progress(tx, thread, text)?;
        progress.as_str()
    };
    let validation = if state == "completed" {
        schema
            .map(|schema| extract_and_validate_json(&schema, text))
            .transpose()
    } else {
        Ok(None)
    };
    let invalid = validation.is_err();
    let text = crate::kernel::jobs::bounded(match validation {
        Ok(Some(canonical_json)) => canonical_json,
        Ok(None) => text.to_owned(),
        Err(error) => {
            format!("Structured output validation failed: {error:#}\nActual output:\n{text}")
        }
    });
    let state = if invalid { "failed" } else { state };
    let output = artifact(tx, &text)?;
    tx.execute(
        "UPDATE agents SET state=?2,outcome=?3 WHERE thread=?1",
        params![thread, state, output],
    )?;
    Ok(invalid.then_some(text))
}
/// Why a stopped or failed agent ended, followed by the last thing it said,
/// so its parent keeps whatever it found.
fn with_progress(db: &Connection, thread: &ThreadId, text: &str) -> anyhow::Result<String> {
    Ok(match latest_progress(db, thread)? {
        Some(progress) => format!("{text}\n\nLatest progress before it ended:\n{progress}"),
        None => text.to_owned(),
    })
}

/// The last thing an agent said in its transcript, if anything.
pub(crate) fn latest_progress(
    db: &Connection,
    thread: &ThreadId,
) -> anyhow::Result<Option<String>> {
    let sources: Vec<String> = {
        let mut stmt = db.prepare("SELECT COALESCE(model,result) FROM entries WHERE thread=?1 AND kind='assistant' AND COALESCE(model,result) IS NOT NULL ORDER BY seq DESC LIMIT 8")?;
        let rows = stmt.query_map([thread], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for source in sources {
        let progress = crate::kernel::visible_text::page(db, &ArtifactId(source), 0, 16 * 1024)?
            .map(|page| page.text)
            .unwrap_or_default();
        if !progress.trim().is_empty() {
            return Ok(Some(progress.trim_end().to_owned()));
        }
    }
    Ok(None)
}
/// The result a delegation call that is still waiting for its agents gets
/// when its run stops: what those agents produced, never "nothing ran".
pub(crate) fn result_on_stop(
    db: &Connection,
    operation: &OperationId,
    name: &str,
    input: &Value,
) -> anyhow::Result<Option<String>> {
    Ok(match name {
        "task" | "explore" => {
            let launched: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_groups WHERE operation=?1)",
                [operation],
                |r| r.get(0),
            )?;
            if launched {
                Some(encode(&reports(db, operation)?.1)?)
            } else {
                None
            }
        }
        "wait_agent" => input["thread_id"]
            .as_str()
            .map(|id| crate::kernel::lifecycle::report_text(db, &ThreadId(id.into())))
            .transpose()?
            .flatten(),
        "read_agent" => {
            let thread: String = db.query_row(
                "SELECT thread FROM operations WHERE id=?1",
                [operation],
                |r| r.get(0),
            )?;
            let session = thread_session(db, &ThreadId(thread))?;
            if let Some(single) = input["agent"].as_str() {
                crate::kernel::coordination::resolve(db, &session, single)
                    .ok()
                    .map(|target| crate::kernel::lifecycle::report_text(db, &target))
                    .transpose()?
                    .flatten()
            } else if let Some(list) = input["agents"].as_array() {
                let mut reports = Vec::new();
                for item in list {
                    let Some(name) = item.as_str() else { continue };
                    let Ok(target) = crate::kernel::coordination::resolve(db, &session, name)
                    else {
                        continue;
                    };
                    if let Some(text) = crate::kernel::lifecycle::report_text(db, &target)? {
                        reports.push(text);
                    }
                }
                (!reports.is_empty()).then(|| reports.join("\n\n"))
            } else {
                None
            }
        }
        _ => None,
    })
}
/// Renders an aggregate task or explore result as Markdown for people: each
/// agent's report under its own heading, without the model-facing JSON envelope.
pub(crate) fn readable_reports(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let agents = value["agents"].as_array()?;
    let mut out = String::new();
    for agent in agents {
        let name = agent["name"].as_str().unwrap_or("Agent");
        let status = agent["status"].as_str().unwrap_or("unknown");
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("## {name} · {status}\n\n"));
        match agent["output"].as_str() {
            Some(report) => out.push_str(report.trim_end()),
            None => out.push_str(
                agent["note"]
                    .as_str()
                    .unwrap_or("No report retained for this agent."),
            ),
        }
    }
    (!out.is_empty()).then_some(out)
}
pub(crate) fn has_pending(db: &Connection, operation: &OperationId) -> anyhow::Result<bool> {
    let mut stmt = db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM agents WHERE operation=?1 AND state IN ('queued','running'))",
    )?;
    Ok(stmt.query_row([operation], |r| r.get(0))?)
}

pub(crate) fn has_interrupted_children(db: &Connection, operation: &str) -> anyhow::Result<bool> {
    let mut stmt = db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM agents a JOIN threads t ON t.id=a.thread WHERE a.operation=?1 AND a.state IN ('queued','running') AND t.held=1 AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state='stopping'))",
    )?;
    Ok(stmt.query_row([operation], |r| r.get(0))?)
}

pub(crate) fn interrupted_children(
    db: &Connection,
    operation: &OperationId,
) -> anyhow::Result<Vec<(String, String, bool)>> {
    let mut stmt = db.prepare_cached(
        "SELECT a.thread,t.name,EXISTS(SELECT 1 FROM coordination c WHERE c.destination=a.thread AND c.kind='user_stop') FROM agents a JOIN threads t ON t.id=a.thread WHERE a.operation=?1 AND a.state IN ('queued','running') AND t.held=1 AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state='stopping') ORDER BY t.rowid",
    )?;
    let rows = stmt
        .query_map([operation], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn reports(db: &Connection, operation: &OperationId) -> anyhow::Result<(bool, Value)> {
    let mut stmt = db.prepare_cached("SELECT a.thread,t.name,a.state,a.outcome,t.held,EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state='stopping') FROM agents a JOIN threads t ON t.id=a.thread WHERE a.operation=?1 ORDER BY t.rowid")?;
    let rows = stmt
        .query_map([operation], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut pending = false;
    let mut agents = Vec::new();
    let mut remaining = MAX_ARTIFACT / 8;
    let mut failed = false;
    let mut stopped = false;
    for (thread, name, state, outcome, held, stopping) in rows {
        let is_pending = matches!(state.as_str(), "queued" | "running");
        let is_interrupted = is_pending && held && !stopping;
        let display_state = if is_interrupted {
            "interrupted"
        } else {
            state.as_str()
        };
        pending |= is_pending;
        failed |= matches!(state.as_str(), "failed" | "unknown");
        stopped |= state == "cancelled";
        let output = if let Some(id) = &outcome {
            let size: usize =
                db.query_row("SELECT length FROM artifacts WHERE id=?1", [id], |r| {
                    r.get(0)
                })?;
            if size <= remaining {
                remaining -= size;
                Some(full_artifact(db, &ArtifactId(id.clone()))?)
            } else {
                None
            }
        } else {
            None
        };
        let omitted = outcome.is_some() && output.is_none();
        let note = if omitted {
            Some("Aggregate output budget exceeded; read_agent with agent=thread_id returns this agent's full report in pages.")
        } else if is_interrupted {
            Some("Interrupted and held for recovery; inspect progress with read_history if needed and resume with send_message (or stop with stop_agent).")
        } else {
            None
        };
        agents.push(json!({"thread_id":thread,"name":name,"status":display_state,"output":output,"result_artifact":outcome,"output_omitted":omitted,"note":note}));
    }
    Ok((
        pending,
        json!({"status":if pending {"running"}else if failed {"failed"}else if stopped {"stopped"}else{"success"},"agents":agents}),
    ))
}
pub(crate) struct GroupRequest<'a> {
    pub operation: &'a OperationId,
    pub run: &'a RunId,
    pub thread: &'a ThreadId,
    pub name: &'a str,
    pub input: &'a Value,
}

pub(crate) fn launch_group(
    tx: &Transaction<'_>,
    request: GroupRequest<'_>,
    profile: &Profile,
    models: &[ModelInfo],
) -> anyhow::Result<Option<String>> {
    let GroupRequest {
        operation,
        run,
        thread,
        name,
        input,
    } = request;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_groups WHERE operation=?1)",
        [operation],
        |r| r.get(0),
    )?;
    if exists {
        if has_pending(tx, operation)? {
            let interrupted = interrupted_children(tx, operation)?;
            if !interrupted.is_empty() {
                let job = yield_group(tx, operation)?;
                let (_, snapshot) = reports(tx, operation)?;
                let interrupted_agents: Vec<Value> = interrupted
                    .into_iter()
                    .map(|(thread_id, name, user_stopped)| {
                        json!({
                            "thread_id": thread_id,
                            "name": name,
                            "user_stopped": user_stopped,
                            "can_resume_with_send_message": !user_stopped,
                        })
                    })
                    .collect();
                return Ok(Some(encode(&json!({
                    "status": "interrupted",
                    "job_id": job,
                    "interrupted_agents": interrupted_agents,
                    "agents": snapshot["agents"],
                    "message": "One or more child agents were interrupted and held for recovery. Inspect progress with read_history if needed, resume resumable children with send_message (or stop them with stop_agent); remaining running siblings continue in the background and their reports arrive automatically."
                }))?));
            }
            return Ok(None);
        }
        let (_, reports) = reports(tx, operation)?;
        return Ok(Some(encode(&reports)?));
    }
    let background = name == "task" && input["background"].as_bool().unwrap_or(false);
    let tasks = if name == "explore" {
        vec![json!({"description":input["description"],"prompt":input["query"],"cwd":input["cwd"]})]
    } else {
        input["tasks"].as_array().context("tasks required")?.clone()
    };
    ensure!(
        !tasks.is_empty() && tasks.len() <= 32,
        "task batch must have 1..32 entries"
    );
    let batch_reasoning = parse_reasoning(&input["reasoning"])?;
    for task in &tasks {
        let subtype = task["subagent_type"].as_str().unwrap_or("general-purpose");
        let raw_description = task["description"]
            .as_str()
            .context("description required")?;
        let label = normalize_description(raw_description);
        let task_reasoning = parse_reasoning(&task["reasoning"])?.or(batch_reasoning);
        launch(
            tx,
            operation,
            run,
            thread,
            profile,
            models,
            Child {
                name: &label,
                cwd: task["cwd"].as_str(),
                prompt: task["prompt"].as_str().context("prompt required")?,
                role: if name == "explore" { "explore" } else { "task" },
                subagent_type: Some(subtype),
                model: task["model"].as_str().or(input["model"].as_str()),
                reasoning: task_reasoning,
                read_only: input["read_only"].as_bool().unwrap_or(false),
                blocking: false,
                schema: None,
            },
        )?;
    }
    let job = if background {
        let job = JobId::new();
        let session = thread_session(tx, thread)?;
        tx.execute("INSERT INTO jobs(id,session,thread,operation,run,kind,state,title,background,epoch) SELECT ?1,?2,?3,?4,?5,'task','running','Background tasks',1,epoch FROM contexts WHERE thread=?3",params![job,session,thread,operation,run])?;
        Some(job)
    } else {
        None
    };
    tx.execute(
        "INSERT INTO task_groups(operation,job) VALUES(?1,?2)",
        params![operation, job],
    )?;
    Ok(job.map(|id|json!({"job_id":id,"message":"Tasks launched; successful and failed results remain inspectable."}).to_string()))
}
pub(crate) fn yield_group(tx: &Transaction<'_>, operation: &OperationId) -> anyhow::Result<JobId> {
    let existing: Option<String> = tx.query_row(
        "SELECT job FROM task_groups WHERE operation=?1",
        [operation],
        |r| r.get(0),
    )?;
    if let Some(job) = existing {
        return Ok(JobId(job));
    }
    let job = JobId::new();
    tx.execute("INSERT INTO jobs(id,session,thread,operation,run,kind,state,title,background,epoch) SELECT ?1,t.session,o.thread,o.id,o.run,'task','running','Tasks collecting after guidance',1,o.epoch FROM operations o JOIN threads t ON t.id=o.thread WHERE o.id=?2", params![job,operation])?;
    tx.execute(
        "UPDATE task_groups SET job=?2 WHERE operation=?1",
        params![operation, job],
    )?;
    Ok(job)
}

/// Runs on every scheduler tick; see `runtime::RUNNABLE_SQL` for the join order.
pub(crate) const RUNNING_GROUPS_SQL: &str = "SELECT g.operation,g.job FROM task_groups g CROSS JOIN operations o ON o.id=g.operation CROSS JOIN threads t ON t.id=o.thread WHERE g.state='running' AND t.session=?1 LIMIT 128";

pub(crate) fn advance_groups(tx: &Transaction<'_>, session: &SessionId) -> anyhow::Result<()> {
    let groups: Vec<(String, Option<String>)> = {
        let mut stmt = tx.prepare(RUNNING_GROUPS_SQL)?;
        let rows = stmt.query_map([session], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (operation, job) in groups {
        let operation = OperationId(operation);
        if let Some(job) = &job {
            let stopping: bool = tx.query_row(
                "SELECT state='stopping' FROM jobs WHERE id=?1",
                [job],
                |r| r.get(0),
            )?;
            if stopping {
                let children: Vec<String> = {
                    let mut stmt=tx.prepare("SELECT thread FROM agents WHERE operation=?1 AND state IN ('queued','running')")?;
                    let rows = stmt.query_map([&operation], |r| r.get(0))?;
                    rows.collect::<Result<_, _>>()?
                };
                let parent = ThreadId(tx.query_row(
                    "SELECT thread FROM operations WHERE id=?1",
                    [&operation],
                    |r| r.get(0),
                )?);
                for child in children {
                    stop_child(tx, &parent, &ThreadId(child))?;
                }
            }
        }
        if has_pending(tx, &operation)? {
            continue;
        }
        let (_, reports) = reports(tx, &operation)?;
        let failed = reports["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["status"] != "completed");
        let state = if reports["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["status"] == "unknown")
        {
            "unknown"
        } else if failed {
            "failed"
        } else {
            "completed"
        };
        tx.execute(
            "UPDATE task_groups SET state=?2 WHERE operation=?1",
            params![operation, state],
        )?;
        if let Some(job) = job {
            let output = artifact(tx, &crate::kernel::jobs::bounded(encode(&reports)?))?;
            let updated=tx.execute("UPDATE jobs SET result=?2,state=CASE WHEN state='unknown' OR ?3='unknown' THEN 'unknown' WHEN state='stopping' THEN 'cancelled' ELSE ?3 END,delivered=1 WHERE id=?1 AND state IN ('running','stopping','unknown')",params![job,output,state])?;
            let thread = ThreadId(tx.query_row(
                "SELECT thread FROM operations WHERE id=?1",
                [&operation],
                |r| r.get(0),
            )?);
            if updated > 0 {
                let owner =
                    RunId(tx.query_row("SELECT run FROM jobs WHERE id=?1", [&job], |r| r.get(0))?);
                let summary = artifact_page(tx, &output, 0, 16 * 1024)?;
                crate::kernel::lifecycle::queue_completion(tx, &owner, None, &format!("Task job {job} {state}: {summary}\nUse job_output with id={job} for the complete aggregate; read_agent returns each agent's full report."))?;
            }
            change(tx, Some(&thread), "task_settled", &job)?;
        }
    }
    Ok(())
}
/// Maximum stored agent name length, in characters (matches `coordination::resolve`).
pub(crate) const MAX_NAME_CHARS: usize = 160;
/// Lenient schema cap for `task` / `explore` descriptions so valid calls are not rejected.
pub(crate) const MAX_DESCRIPTION_CHARS: usize = 512;

fn normalize_description(raw: &str) -> String {
    let clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= MAX_NAME_CHARS {
        return clean;
    }
    let keep = MAX_NAME_CHARS.saturating_sub(1);
    let prefix: String = clean.chars().take(keep).collect();
    let trimmed = prefix
        .rsplit_once(' ')
        .filter(|(head, _)| head.chars().count() >= keep / 2)
        .map(|(head, _)| head)
        .unwrap_or(&prefix)
        .trim_end();
    format!("{trimmed}…")
}

pub(crate) fn tools() -> Vec<ToolDescriptor> {
    let text = json!({"type":"string","minLength":1,"maxLength":16000});
    let title = |max_len: usize, purpose: &str| {
        json!({
            "type": "string",
            "minLength": 1,
            "maxLength": max_len,
            "description": format!("A short 3-5 word title shown in the agents sidebar, like \"Trace auth flow\" or \"Review parser tests\". {purpose}")
        })
    };
    let reasoning = json!({
        "type": "string",
        "enum": ["off", "low", "medium", "high", "max"],
        "description": "Omit to inherit the parent's reasoning effort; set only when a task specifically needs lower or higher effort."
    });
    let subagent_type = json!({
        "type": "string",
        "minLength": 1,
        "description": format!("Built-in ({}) or a workspace custom agent ID from the target worktree. Omit for general-purpose.", crate::kernel::child_prompts::specialty_names().join(", "))
    });
    let cwd = json!({"type":"string","minLength":1,"description":"Absolute path of an existing Git worktree root in this repository. Omit to inherit the caller's working directory. Does not create or switch worktrees."});
    let task = json!({"type":"object","properties":{"cwd":cwd,"description":title(MAX_DESCRIPTION_CHARS, "The instructions go in prompt."),"prompt":text,"subagent_type":subagent_type,"model":{"type":"string"},"reasoning":reasoning},"required":["description","prompt"],"additionalProperties":false});
    [
        ("task","Run independent tasks with atomic admission, no delegation, and all sibling outcomes retained.",json!({"tasks":{"type":"array","minItems":1,"maxItems":32,"items":task},"background":{"type":"boolean"},"read_only":{"type":"boolean"},"model":{"type":"string"},"reasoning":reasoning}),vec!["tasks"]),
        ("explore","Investigate a self-contained repository question with same-model read-only tools; cannot execute shell, edit, or delegate.",json!({"cwd":cwd,"query":text,"description":title(MAX_DESCRIPTION_CHARS, "The question goes in query.")}),vec!["query","description"]),
        ("spawn_agent","Launch a named collaborator in the background. It receives a fresh task context. Its report arrives automatically when it finishes; read_agent reads it or waits for it, send_message steers it or resumes it after it stops, and stop_agent stops it.",json!({"cwd":cwd,"name":title(MAX_NAME_CHARS, "It also addresses the agent in send_message, read_agent and stop_agent; the instructions go in task."),"task":text,"subagent_type":subagent_type,"model":{"type":"string"},"reasoning":reasoning,"read_only":{"type":"boolean"}}),vec!["name","task"]),
    ].into_iter().map(|(name,description,properties,required)|ToolDescriptor{spec:crate::types::ToolSpec{name:name.into(),description:description.into(),input_schema:json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})},effect:EffectClass::Read}).collect()
}
