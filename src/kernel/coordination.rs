use crate::kernel::contracts::RuleDecision;
use crate::kernel::model::*;
use crate::kernel::store::{decode, encode, entry, submit, thread_session, EntryData};
use anyhow::{ensure, Context};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::collections::HashSet;

const MAX_PAGE: u64 = 100;
const MAX_TEXT: usize = 16000;
/// How long `read_agent` and `wait_message` wait by default, in seconds.
pub(crate) const WAIT_TIMEOUT: u64 = 600;

pub(crate) fn resolve(
    db: &Connection,
    session: &SessionId,
    target: &str,
) -> anyhow::Result<ThreadId> {
    ensure!(
        !target.trim().is_empty() && target.chars().count() <= 160,
        "target must contain 1..160 characters"
    );
    if let Some((id, owner)) = db
        .query_row(
            "SELECT id,session FROM threads WHERE id=?1",
            [target],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        ensure!(owner == session.0, "thread is not in this session");
        return Ok(ThreadId(id));
    }
    let mut stmt =
        db.prepare("SELECT id FROM threads WHERE session=?1 AND name=?2 ORDER BY rowid LIMIT 2")?;
    let ids = stmt
        .query_map(params![session, target], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(!ids.is_empty(), "agent not found in this session");
    ensure!(
        ids.len() == 1,
        "agent name is ambiguous; use its exact thread ID"
    );
    Ok(ThreadId(ids[0].clone()))
}

pub(crate) fn subtree(db: &Connection, root: &ThreadId) -> anyhow::Result<Vec<ThreadId>> {
    let session = thread_session(db, root)?;
    let mut stmt = db.prepare(
        "WITH RECURSIVE tree(id) AS (
            SELECT id FROM threads WHERE id=?1 AND session=?2
            UNION SELECT t.id FROM threads t JOIN runs r ON r.id=t.parent_run
            JOIN tree ON tree.id=r.thread WHERE t.session=?2
        ) SELECT id FROM tree",
    )?;
    let rows = stmt.query_map(params![root, session], |r| Ok(ThreadId(r.get(0)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn ancestors(db: &Connection, target: &ThreadId) -> anyhow::Result<HashSet<ThreadId>> {
    let session = thread_session(db, target)?;
    let mut stmt = db.prepare(
        "WITH RECURSIVE tree(id,parent_run) AS (
            SELECT id,parent_run FROM threads WHERE id=?1 AND session=?2
            UNION SELECT t.id,t.parent_run FROM threads t JOIN runs r ON r.thread=t.id
            JOIN tree ON tree.parent_run=r.id WHERE t.session=?2
        ) SELECT id FROM tree WHERE id!=?1",
    )?;
    let rows = stmt.query_map(params![target, session], |r| Ok(ThreadId(r.get(0)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn is_descendant(
    db: &Connection,
    source: &ThreadId,
    target: &ThreadId,
) -> anyhow::Result<bool> {
    if source == target || thread_session(db, source)? != thread_session(db, target)? {
        return Ok(false);
    }
    Ok(ancestors(db, target)?.contains(source))
}

struct Caller {
    thread: ThreadId,
    session: SessionId,
    parent: Option<ThreadId>,
    send: RuleDecision,
    stop: RuleDecision,
    send_role: bool,
    stop_role: bool,
}

impl Caller {
    fn load(db: &Connection, thread: &ThreadId) -> anyhow::Result<Self> {
        let (session, profile, policy, workspace, parent): (String, String, String, String, Option<String>) = db.query_row(
            "SELECT t.session,t.profile,s.policy,COALESCE(t.cwd,s.workspace),p.thread FROM threads t JOIN sessions s ON s.id=t.session LEFT JOIN runs p ON p.id=t.parent_run WHERE t.id=?1",
            [thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let profile: Profile = decode(profile)?;
        let policy: Policy = decode(policy)?;
        let permissions = crate::kernel::policy::permissions(db, thread)?;
        let role = crate::kernel::delegation::role(db, thread)?;
        let decision = |name| {
            crate::kernel::policy::evaluate_in_workspace(
                &policy,
                &permissions,
                &profile,
                name,
                &json!({}),
                &crate::kernel::policy::internal_capabilities(name)
                    .expect("coordination capability"),
                &workspace,
            )
        };
        Ok(Self {
            thread: thread.clone(),
            session: SessionId(session),
            parent: parent.map(ThreadId),
            send: decision("send_message"),
            stop: decision("stop_agent"),
            send_role: crate::kernel::delegation::allowed(&role, "send_message"),
            stop_role: crate::kernel::delegation::allowed(&role, "stop_agent"),
        })
    }

    fn denial(&self, stop: bool) -> Option<&'static str> {
        let (role, decision) = if stop {
            (self.stop_role, self.stop)
        } else {
            (self.send_role, self.send)
        };
        if !role {
            Some("caller_role_denied")
        } else if decision == RuleDecision::Deny {
            Some("caller_policy_denied")
        } else {
            None
        }
    }
}

struct Agent {
    thread: ThreadId,
    name: String,
    role: String,
    agent_state: Option<String>,
    parent: Option<ThreadId>,
    run: Option<String>,
    run_state: Option<String>,
    held: bool,
    active: bool,
    stopping: bool,
    queued: bool,
    approval: bool,
    human_input: bool,
    waiting: bool,
    joining: bool,
    unknown: bool,
    task: Option<String>,
    outcome: Option<String>,
    user_stopped: bool,
    current_op: Option<String>,
}

const PROJECTION: &str = "SELECT t.id,substr(t.name,1,160),COALESCE(a.role,'root'),a.state,p.thread,
    r.id,r.state,t.held,
    EXISTS(SELECT 1 FROM runs WHERE thread=t.id AND state IN ('active','interrupted')),
    EXISTS(SELECT 1 FROM runs WHERE thread=t.id AND state='stopping'),
    EXISTS(SELECT 1 FROM submissions WHERE thread=t.id AND state='queued'),
    EXISTS(SELECT 1 FROM operations WHERE run=r.id AND state='approval'),
    EXISTS(SELECT 1 FROM human_controls h JOIN operations o ON o.id=h.operation JOIN contexts c ON c.thread=o.thread WHERE o.thread=t.id AND h.state='pending' AND o.state='waiting' AND r.state IN ('active','interrupted') AND h.epoch=c.epoch),
    EXISTS(SELECT 1 FROM operations WHERE run=r.id AND state='waiting' AND kind='tool'),
    EXISTS(SELECT 1 FROM operations WHERE run=r.id AND state='waiting' AND kind='model'),
    EXISTS(SELECT 1 FROM operations WHERE thread=t.id AND state='unknown'),
    CASE WHEN t.parent_run IS NOT NULL THEN
        (SELECT substr(text,1,240) FROM submissions WHERE thread=t.id AND source='coordination' ORDER BY rowid LIMIT 1) END,
    a.outcome,
    EXISTS(SELECT 1 FROM coordination WHERE destination=t.id AND kind='user_stop'),
    (SELECT CASE WHEN o.kind='model' THEN 'thinking' ELSE o.name END FROM operations o WHERE o.run=r.id AND r.state='active' AND o.state IN ('started','approval','waiting') ORDER BY o.rowid DESC LIMIT 1)
    FROM threads t LEFT JOIN agents a ON a.thread=t.id
    LEFT JOIN runs p ON p.id=t.parent_run
    LEFT JOIN runs r ON r.id=(SELECT id FROM runs WHERE thread=t.id ORDER BY ordinal DESC LIMIT 1)";

impl Agent {
    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread: ThreadId(r.get(0)?),
            name: r.get(1)?,
            role: r.get(2)?,
            agent_state: r.get(3)?,
            parent: r.get::<_, Option<String>>(4)?.map(ThreadId),
            run: r.get(5)?,
            run_state: r.get(6)?,
            held: r.get(7)?,
            active: r.get(8)?,
            stopping: r.get(9)?,
            queued: r.get(10)?,
            approval: r.get(11)?,
            human_input: r.get(12)?,
            waiting: r.get(13)?,
            joining: r.get(14)?,
            unknown: r.get(15)?,
            task: r.get(16)?,
            outcome: r.get(17)?,
            user_stopped: r.get(18)?,
            current_op: r.get(19)?,
        })
    }

    /// Whether the caller may message this agent, and whether the message
    /// resumes it: a child of the caller that stopped, finished or was
    /// interrupted continues with the message, unless the user stopped it.
    fn message(&self, caller: &Caller) -> Result<bool, &'static str> {
        if let Some(reason) = caller.denial(false) {
            return Err(reason);
        }
        let finished = !self.active && !self.queued;
        if self.thread == caller.thread {
            Err("cannot_message_self")
        } else if self.stopping {
            Err("recipient_stopping")
        } else if !finished && !self.held {
            Ok(false)
        } else if self.parent.as_ref() != Some(&caller.thread) {
            Err(if finished {
                "recipient_finished"
            } else {
                "recipient_held_requires_human_resume"
            })
        } else if self.user_stopped {
            Err("recipient_stopped_by_user_requires_user_resume")
        } else {
            Ok(true)
        }
    }

    fn terminal_state(&self) -> Option<&str> {
        if self.active || self.queued || self.stopping || self.unknown {
            return None;
        }
        self.run_state
            .as_deref()
            .or(self.agent_state.as_deref())
            .filter(|state| matches!(*state, "completed" | "failed" | "cancelled"))
    }

    fn state(&self) -> &str {
        if let Some(state) = self.terminal_state() {
            state
        } else if self.stopping {
            "stopping"
        } else if self.unknown {
            "recovery"
        } else if self.held {
            "held"
        } else if self.approval {
            "approval"
        } else if self.human_input {
            "human_input"
        } else if self.joining {
            "joining"
        } else if self.waiting {
            "waiting"
        } else if self.active {
            self.run_state.as_deref().unwrap_or("active")
        } else if self.queued {
            "queued"
        } else {
            self.run_state
                .as_deref()
                .or(self.agent_state.as_deref())
                .unwrap_or("idle")
        }
    }
}

fn approval(decision: RuleDecision) -> bool {
    matches!(decision, RuleDecision::Ask | RuleDecision::RequireApproval)
}

pub(crate) fn list(db: &Connection, source: &ThreadId, input: &Value) -> anyhow::Result<Value> {
    let caller = Caller::load(db, source)?;
    let limit = match input.get("limit") {
        Some(value) => crate::types::schema::json_u64(value).context("limit must be an integer")?,
        None => MAX_PAGE,
    };
    ensure!((1..=MAX_PAGE).contains(&limit), "limit must be in 1..100");
    let after = match input.get("cursor") {
        None => 0,
        Some(value) => {
            let cursor = value.as_str().context("cursor must be a thread ID")?;
            ensure!(cursor.len() <= 160, "invalid cursor");
            db.query_row(
                "SELECT rowid FROM threads WHERE session=?1 AND id=?2",
                params![caller.session, cursor],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .context("cursor is not in this session")?
        }
    };
    let state_filter = match input.get("state") {
        None => "all",
        Some(value) => {
            let filter = value.as_str().context("state must be a string")?;
            ensure!(
                matches!(
                    filter,
                    "all" | "active" | "completed" | "failed" | "attention"
                ),
                "state must be one of: all, active, completed, failed, attention"
            );
            filter
        }
    };
    let root: String = db.query_row(
        "SELECT id FROM threads WHERE session=?1 AND parent_run IS NULL ORDER BY rowid LIMIT 1",
        [&caller.session],
        |r| r.get(0),
    )?;
    let descendants: HashSet<_> = subtree(db, source)?
        .into_iter()
        .filter(|id| id != source)
        .collect();
    let ancestors = ancestors(db, source)?;
    let (agents, next) = if state_filter == "all" {
        let mut stmt = db.prepare(&format!(
            "{PROJECTION} WHERE t.session=?1 AND t.rowid>?2 ORDER BY t.rowid LIMIT ?3"
        ))?;
        let mut rows = stmt
            .query_map(params![caller.session, after, limit + 1], Agent::row)?
            .collect::<Result<Vec<_>, _>>()?;
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next = more.then(|| rows.last().unwrap().thread.0.clone());
        (rows, next)
    } else {
        let mut stmt = db.prepare(&format!(
            "{PROJECTION} WHERE t.session=?1 AND t.rowid>?2 ORDER BY t.rowid"
        ))?;
        let rows = stmt.query_map(params![caller.session, after], Agent::row)?;
        let mut matched = Vec::with_capacity(limit as usize + 1);
        for row in rows {
            let agent = row?;
            let include = match state_filter {
                "active" => {
                    agent.terminal_state().is_none()
                        && (agent.active
                            || agent.queued
                            || agent.stopping
                            || agent.waiting
                            || agent.joining)
                }
                "completed" => agent.terminal_state() == Some("completed"),
                "failed" => matches!(agent.terminal_state(), Some("failed" | "cancelled")),
                "attention" => {
                    agent.approval
                        || agent.human_input
                        || agent.unknown
                        || (agent.held && agent.terminal_state().is_none())
                        || agent.run_state.as_deref() == Some("interrupted")
                }
                _ => true,
            };
            if include {
                matched.push(agent);
                if matched.len() > limit as usize {
                    break;
                }
            }
        }
        let more = matched.len() > limit as usize;
        matched.truncate(limit as usize);
        let next = more.then(|| matched.last().unwrap().thread.0.clone());
        (matched, next)
    };
    let agents: Vec<_> = agents.into_iter().map(|agent| {
        let descendant = descendants.contains(&agent.thread);
        let relationship = if agent.thread == *source { "self" }
            else if agent.parent.as_ref() == Some(source) { "child" }
            else if descendant { "descendant" }
            else if caller.parent.as_ref() == Some(&agent.thread) { "parent" }
            else if ancestors.contains(&agent.thread) { "ancestor" }
            else if caller.parent.is_some() && caller.parent == agent.parent { "sibling" }
            else { "peer" };
        let message = agent.message(&caller);
        let stop_reason = caller.denial(true).or((!descendant).then_some("not_a_descendant"));
        json!({
            "thread_id":agent.thread,"name":crate::kernel::titles::prefix(&agent.name,160),"role":crate::kernel::titles::prefix(&agent.role,80),
            "task":agent.task.as_deref().map(|text| crate::kernel::titles::prefix(text,240)),"task_is_preview":agent.task.is_some(),
            "parent_thread_id":agent.parent,"root_thread_id":root,"is_root":agent.thread.0==root,
            "is_self":agent.thread==*source,"relationship":relationship,
            "state":agent.state(),"agent_state":agent.agent_state,"run_id":agent.run,"run_state":agent.run_state,
            "current_activity":agent.current_op,
            "held":agent.held,"queued":agent.queued,"approval_waiting":agent.approval,"human_input_waiting":agent.human_input,
            "waiting":agent.waiting,"joining":agent.joining,"recovery_required":(agent.held && agent.terminal_state().is_none())||agent.unknown||agent.run_state.as_deref()==Some("interrupted"),
            "result_artifact":agent.outcome,
            "can_message":message.is_ok(),"message_reason":message.err(),"message_resumes":message == Ok(true),
            "message_requires_approval":approval(caller.send),
            "can_stop":stop_reason.is_none(),"stop_reason":stop_reason,"stop_requires_approval":approval(caller.stop)
        })
    }).collect();
    Ok(json!({"agents":agents,"next_cursor":next,"root_thread_id":root,"self_thread_id":source}))
}

fn alias<'a>(input: &'a Value, first: &str, second: &str, max: usize) -> anyhow::Result<&'a str> {
    let read = |name: &str| -> anyhow::Result<Option<&'a str>> {
        input
            .get(name)
            .map(|value| {
                value
                    .as_str()
                    .with_context(|| format!("{name} must be a string"))
            })
            .transpose()
    };
    let a = read(first)?;
    let b = read(second)?;
    ensure!(
        a.is_none() || b.is_none() || a == b,
        "conflicting {first}/{second} aliases"
    );
    let text = a
        .or(b)
        .with_context(|| format!("{first} or {second} is required"))?;
    ensure!(
        !text.trim().is_empty() && text.chars().count() <= max,
        "{first} must contain 1..{max} characters"
    );
    Ok(text)
}

pub(crate) fn execute(
    tx: &Transaction<'_>,
    operation: &OperationId,
    source: &ThreadId,
    name: &str,
    input: &Value,
) -> anyhow::Result<String> {
    let (sender, tool): (String, String) = tx.query_row(
        "SELECT thread,name FROM operations WHERE id=?1",
        [operation],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        sender == source.0 && tool == name,
        "coordination operation identity mismatch"
    );
    if name == "list_agents" {
        return encode(&list(tx, source, input)?);
    }
    let caller = Caller::load(tx, &ThreadId(sender))?;
    ensure!(
        matches!(name, "send_message" | "stop_agent"),
        "unknown coordination tool"
    );
    if let Some(reason) = caller.denial(name == "stop_agent") {
        anyhow::bail!(reason);
    }
    if name == "stop_agent" {
        let target = input["name"].as_str().context("name is required")?;
        let target = resolve(tx, &caller.session, target)?;
        ensure!(
            is_descendant(tx, source, &target)?,
            "can only stop descendants"
        );
        crate::kernel::delegation::stop_child(tx, source, &target)?;
        return Ok(format!("Stop requested for {target}."));
    }
    let target = resolve(tx, &caller.session, alias(input, "to", "thread_id", 160)?)?;
    let text = alias(input, "message", "text", MAX_TEXT)?;
    let mut resumed = false;
    let previous: Option<(String, String)> = tx
        .query_row(
            "SELECT destination,text FROM coordination WHERE operation=?1 AND kind='message'",
            [operation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((destination, previous_text)) = previous {
        ensure!(
            destination == target.0 && previous_text == text,
            "message operation already committed with different input"
        );
    } else {
        let agent = tx.query_row(
            &format!("{PROJECTION} WHERE t.id=?1 AND t.session=?2"),
            params![target, caller.session],
            Agent::row,
        )?;
        // A message continues a child of the caller that stopped, finished or
        // was interrupted, instead of bouncing off it; a child the user
        // stopped stays stopped until the user resumes it.
        resumed = agent.message(&caller).map_err(anyhow::Error::msg)?;
        let submission = CommandId::new();
        submit(
            tx,
            &submission,
            &target,
            "coordination",
            Some(&caller.thread),
            text,
        )?;
        tx.execute("INSERT INTO coordination(id,source,destination,submission,operation,kind,text) VALUES(?1,?2,?3,?1,?4,'message',?5)",
            params![submission, caller.thread, target, operation, text])?;
        if resumed {
            let run = RunId(tx.query_row(
                "SELECT run FROM operations WHERE id=?1",
                [operation],
                |r| r.get(0),
            )?);
            crate::kernel::lifecycle::resume_agent(tx, &target, &run, &submission)?;
        }
        entry(
            tx,
            &caller.thread,
            "coordination",
            &format!("Sent to {target}: {text}"),
            EntryData {
                operation: Some(operation),
                submission: Some(&submission),
                ..Default::default()
            },
        )?;
    }
    if resumed {
        return Ok(format!(
            "Resumed {target} with your message; its next report returns to this turn."
        ));
    }
    Ok(format!("Message durably queued for {target}; this acknowledges enqueue, not that the recipient read it."))
}

/// `read_agent`: a descendant's report (or multiple descendants' reports) once settled,
/// or their state, activity, and latest progress when the wait times out, yields to
/// coordination, or an agent is interrupted and needs a message to continue.
pub(crate) fn read(
    tx: &Transaction<'_>,
    run: &RunId,
    source: &ThreadId,
    input: &Value,
    expired: bool,
) -> anyhow::Result<Option<String>> {
    let session = thread_session(tx, source)?;
    let single = input.get("agent");
    let multiple = input.get("agents");
    ensure!(
        !(single.is_some() && multiple.is_some()),
        "supply either agent or agents, not both"
    );
    if let Some(list) = multiple {
        ensure!(
            input.get("offset").is_none(),
            "offset is only supported when reading a single agent"
        );
        let names = list
            .as_array()
            .context("agents must be an array of agent IDs or names")?;
        ensure!(
            !names.is_empty() && names.len() <= 64,
            "agents must contain 1..=64 targets"
        );
        let mut resolved = Vec::with_capacity(names.len());
        let mut seen = HashSet::with_capacity(names.len());
        for item in names {
            let name = item
                .as_str()
                .context("each entry in agents must be a string")?;
            let target = resolve(tx, &session, name)?;
            ensure!(
                is_descendant(tx, source, &target)?,
                "can only read your own agents and their descendants"
            );
            if seen.insert(target.clone()) {
                resolved.push(target);
            }
        }
        let mut agents = Vec::with_capacity(resolved.len());
        let mut all_settled = true;
        let mut any_interrupted = false;
        for target in &resolved {
            let agent = tx.query_row(
                &format!("{PROJECTION} WHERE t.id=?1 AND t.session=?2"),
                params![target, session],
                Agent::row,
            )?;
            let settled = is_settled(&agent);
            all_settled &= settled;
            any_interrupted |= !settled && agent.held && !agent.stopping;
            agents.push((target.clone(), agent, settled));
        }
        if !all_settled
            && !expired
            && !any_interrupted
            && !crate::kernel::lifecycle::guidance(tx, run)?
        {
            return Ok(None);
        }
        let mut sections = Vec::with_capacity(agents.len());
        for (target, agent, settled) in agents {
            if settled {
                if agent.parent.as_ref() == Some(source) {
                    tx.execute("UPDATE agents SET reported=1 WHERE thread=?1", [&target])?;
                }
                let report = crate::kernel::lifecycle::report_page(tx, &target, 0)?
                    .unwrap_or_else(|| format!("Agent {target} ({}) settled.", agent.name));
                sections.push(format!("=== {} ({target}) ===\n{report}", agent.name));
            } else {
                sections.push(format_live_status(tx, source, &target, &agent, expired)?);
            }
        }
        return Ok(Some(sections.join("\n\n")));
    }
    let target = resolve(
        tx,
        &session,
        single
            .and_then(Value::as_str)
            .context("agent or agents is required")?,
    )?;
    ensure!(
        is_descendant(tx, source, &target)?,
        "can only read your own agents and their descendants"
    );
    let agent = tx.query_row(
        &format!("{PROJECTION} WHERE t.id=?1 AND t.session=?2"),
        params![target, session],
        Agent::row,
    )?;
    if is_settled(&agent) {
        // The owner collected the report, so it is not delivered again.
        if agent.parent.as_ref() == Some(source) {
            tx.execute("UPDATE agents SET reported=1 WHERE thread=?1", [&target])?;
        }
        let offset = crate::types::schema::json_usize(&input["offset"]).unwrap_or(0);
        return crate::kernel::lifecycle::report_page(tx, &target, offset);
    }
    let interrupted = agent.held && !agent.stopping;
    if !expired && !interrupted && !crate::kernel::lifecycle::guidance(tx, run)? {
        return Ok(None);
    }
    Ok(Some(format_live_status(
        tx, source, &target, &agent, expired,
    )?))
}

fn is_settled(agent: &Agent) -> bool {
    agent.outcome.is_some()
        && !agent.active
        && !agent.queued
        && !agent.stopping
        && !matches!(agent.agent_state.as_deref(), Some("queued" | "running"))
}

fn format_live_status(
    tx: &Transaction<'_>,
    source: &ThreadId,
    target: &ThreadId,
    agent: &Agent,
    expired: bool,
) -> anyhow::Result<String> {
    let interrupted = agent.held && !agent.stopping;
    let activity_detail = if agent.approval {
        " (waiting for tool approval)"
    } else if agent.human_input {
        " (waiting for human input)"
    } else {
        ""
    };
    let status = if interrupted && agent.parent.as_ref() == Some(source) {
        "is interrupted; send it a message to resume it"
    } else if interrupted {
        "is interrupted; its parent or the user can resume it"
    } else if expired {
        "is still working; read it again to keep waiting, message it, or stop it"
    } else {
        "is still working; the wait yielded to new coordination, so read it again after handling that"
    };
    let op_detail = match agent.current_op.as_deref() {
        Some(op) if !interrupted && activity_detail.is_empty() => format!(" [currently: {op}]"),
        _ => String::new(),
    };
    let progress = crate::kernel::delegation::latest_progress(tx, target)?
        .map(|text| format!("\n\nLatest progress:\n{text}"))
        .unwrap_or_default();
    Ok(format!(
        "Agent {target} ({}) {status}{activity_detail}{op_detail}.{progress}",
        agent.name
    ))
}

/// Detect whether `target` (directly or transitively) is already suspended in
/// `wait_message` waiting for `source`, which would deadlock both threads.
fn has_wait_cycle(
    tx: &Transaction<'_>,
    session: &SessionId,
    source: &ThreadId,
    target: &ThreadId,
) -> anyhow::Result<bool> {
    let mut visited = HashSet::new();
    let mut current = target.clone();
    for _ in 0..64 {
        if !visited.insert(current.clone()) {
            break;
        }
        let waited: Option<String> = tx
            .query_row(
                "SELECT json_extract(o.input,'$.from') FROM operations o JOIN runs r ON r.id=o.run WHERE o.thread=?1 AND r.state='active' AND o.name='wait_message' AND o.state='waiting' ORDER BY o.rowid DESC LIMIT 1",
                [&current],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let Some(next_raw) = waited else {
            return Ok(false);
        };
        let Ok(next) = resolve(tx, session, &next_raw) else {
            return Ok(false);
        };
        if next == *source {
            return Ok(true);
        }
        current = next;
    }
    Ok(false)
}

pub(crate) fn wait(
    tx: &Transaction<'_>,
    operation: &OperationId,
    run: &RunId,
    source: &ThreadId,
    input: &Value,
    expired: bool,
) -> anyhow::Result<Option<String>> {
    let owned: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM operations WHERE id=?1 AND run=?2 AND thread=?3 AND name='wait_message')",
        params![operation, run, source],
        |r| r.get(0),
    )?;
    ensure!(owned, "coordination operation identity mismatch");
    ensure!(
        crate::kernel::delegation::allowed(
            &crate::kernel::delegation::role(tx, source)?,
            "wait_message"
        ),
        "caller_role_denied"
    );
    let session = thread_session(tx, source)?;
    let target = resolve(
        tx,
        &session,
        input["from"].as_str().context("from is required")?,
    )?;
    ensure!(target != *source, "cannot wait for a message from self");
    let pending: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM coordination c JOIN submissions s ON s.id=c.submission WHERE c.source=?1 AND c.destination=?2 AND c.kind='message' AND s.thread=?2 AND s.state='queued' AND (s.owner_run IS NULL OR s.owner_run=?3))",
        params![target, source, run],
        |r| r.get(0),
    )?;
    if pending || crate::kernel::lifecycle::guidance(tx, run)? {
        return encode(&json!({
            "status":if pending {"message_pending"} else {"coordination_pending"},
            "from":target,
            "message":"Accepted coordination will enter your next model request. Inspect it; if the requested reply is still missing, wait again instead of finishing."
        })).map(Some);
    }
    let agent = tx.query_row(
        &format!("{PROJECTION} WHERE t.id=?1 AND t.session=?2"),
        params![target, session],
        Agent::row,
    )?;
    if agent.held || agent.stopping || agent.unknown || (!agent.active && !agent.queued) {
        return encode(&json!({
            "status":"unavailable","from":target,"state":agent.state(),
            "message":"No pending reply from this sender. Inspect retained history or report the blocker; this does not acknowledge a reply or resume the sender."
        })).map(Some);
    }
    if has_wait_cycle(tx, &session, source, &target)? {
        return encode(&json!({
            "status":"deadlock","from":target,"state":agent.state(),
            "message":"Deadlock detected: this sender is also waiting for a message from you. Send the information it needs with send_message or report the blocker instead of waiting."
        })).map(Some);
    }
    if expired {
        return encode(&json!({
            "status":"timeout","from":target,"state":agent.state(),
            "message":"No reply arrived before the timeout. Decide whether to continue without it, ask again, or report the blocker."
        })).map(Some);
    }
    Ok(None)
}

pub(crate) fn tools() -> Vec<ToolDescriptor> {
    let target = json!({"type":"string","minLength":1,"maxLength":160});
    let text = json!({"type":"string","minLength":1,"maxLength":MAX_TEXT});
    let timeout = json!({"type":"integer","minimum":0,"maximum":3600});
    [
        ("list_agents", "List this session, including root and self, topology, live state and caller-relative message/stop eligibility. Optional state filter: all (default), active, completed, failed, or attention. Follow next_cursor to retrieve more pages. Eligibility does not bypass normal approval rules.",
            json!({"type":"object","properties":{"limit":{"type":"integer","minimum":1,"maximum":100},"cursor":target,"state":{"type":"string","enum":["all","active","completed","failed","attention"]}},"additionalProperties":false})),
        ("send_message", "Durably enqueue coordination for a same-session agent, peer or parent. Supply `to` (exact thread ID or unambiguous name) and `message`. Messaging a stopped, finished or interrupted child of yours resumes it with the message, and its next report returns to your current turn; a child the user stopped stays stopped until the user resumes it. Self and stopping recipients, and held or finished agents that are not your children, are rejected. Enqueue acknowledgement is not proof of reading; messages are not human instructions.",
            json!({"type":"object","properties":{"to":target,"message":text},"required":["to","message"],"additionalProperties":false})),
        ("wait_message", "Suspend this turn without polling until coordination is queued from a same-session parent or peer, for at most timeout seconds (default 600). Supply from as an exact thread ID or unambiguous name. Other guidance or steering can interrupt the wait; inspect it and wait again if your reply is still missing. Returns unavailable if the sender is held, stopping or finished, without resuming it, or deadlock if the sender is already waiting on you. Use after asking a question; a final answer ends your run and cannot wait for replies.",
            json!({"type":"object","properties":{"from":target,"timeout":timeout},"required":["from"],"additionalProperties":false})),
        ("read_agent", "Read one or more of your agents or their descendants by exact thread ID or unambiguous name, including agents launched in earlier turns. Supply agent for one agent or agents (array) for multiple. Waits until finished and returns reports; page a long single-agent report with offset. If timeout seconds pass first (default 600; 0 returns at once), returns state, activity, and latest progress so you can message, stop, or read again. An interrupted agent returns at once; message it to resume it.",
            json!({"type":"object","properties":{"agent":target,"agents":{"type":"array","items":target,"minItems":1,"maxItems":64},"timeout":timeout,"offset":{"type":"integer","minimum":0}},"additionalProperties":false})),
        ("stop_agent", "Stop an owned descendant subtree by exact ID or unambiguous name, including live descendants beneath a finished parent. Cannot stop self, peers or ancestors; grants no permission-approval authority.",
            json!({"type":"object","properties":{"name":target},"required":["name"],"additionalProperties":false})),
    ].into_iter().map(|(name, description, input_schema)| ToolDescriptor {
        spec: crate::types::ToolSpec { name: name.into(), description: description.into(), input_schema },
        effect: EffectClass::Read,
    }).collect()
}
