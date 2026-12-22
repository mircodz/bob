use crate::kernel::model::*;
use crate::kernel::store::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

pub(crate) fn owner_open(db: &Connection, run: &RunId) -> anyhow::Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM runs r JOIN contexts c ON c.thread=r.thread WHERE r.id=?1 AND r.state IN ('active','interrupted') AND r.epoch=c.epoch)", [run], |r| r.get(0))?)
}

pub(crate) fn pending(db: &Connection, run: &RunId) -> anyhow::Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM threads t LEFT JOIN agents a ON a.thread=t.id WHERE t.parent_run=?1 AND (a.state IN ('queued','running') OR EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state IN ('active','interrupted','stopping')))) OR EXISTS(SELECT 1 FROM jobs WHERE run=?1 AND kind='task' AND state IN ('queued','running','stopping'))", [run], |r| r.get(0))?)
}

pub(crate) fn blocked(db: &Connection, run: &RunId) -> anyhow::Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM threads t JOIN agents a ON a.thread=t.id WHERE t.parent_run=?1 AND NOT EXISTS(SELECT 1 FROM runs stopping WHERE stopping.thread=t.id AND stopping.state='stopping') AND ((a.state='unknown' AND a.reported=0) OR (t.held=1 AND (a.state IN ('queued','running') OR EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state='interrupted'))))) OR EXISTS(SELECT 1 FROM jobs WHERE run=?1 AND kind='task' AND state='unknown' AND delivered=0)", [run], |r| r.get(0))?)
}

/// Alerts an active joining parent once when owned children are interrupted and
/// recoverable by the parent via `send_message`, so the parent can inspect and
/// resume or stop them itself instead of freezing in `hold_join`. Returns true
/// when at least one recovery notice was queued for the parent's current run.
pub(crate) fn notify_interrupted_children(
    tx: &Transaction<'_>,
    run: &RunId,
    parent: &ThreadId,
) -> anyhow::Result<bool> {
    let role = crate::kernel::delegation::role(tx, parent)?;
    if !crate::kernel::delegation::allowed(&role, "send_message") {
        return Ok(false);
    }
    let (workspace, policy, profile): (String, String, String) = tx.query_row(
        "SELECT COALESCE(t.cwd,s.workspace),s.policy,t.profile FROM threads t JOIN sessions s ON s.id=t.session WHERE t.id=?1",
        [parent],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let policy: Policy = decode(policy)?;
    let profile: Profile = decode(profile)?;
    let permissions = crate::kernel::policy::permissions(tx, parent)?;
    let decision = crate::kernel::policy::evaluate_in_workspace(
        &policy,
        &permissions,
        &profile,
        "send_message",
        &serde_json::json!({}),
        &crate::kernel::policy::internal_capabilities("send_message")
            .expect("send_message capability"),
        &workspace,
    );
    if decision == crate::kernel::contracts::RuleDecision::Deny {
        return Ok(false);
    }
    let children: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT t.id,t.name FROM threads t JOIN agents a ON a.thread=t.id \
             WHERE t.parent_run=?1 \
             AND NOT EXISTS(SELECT 1 FROM runs stopping WHERE stopping.thread=t.id AND stopping.state='stopping') \
             AND NOT EXISTS(SELECT 1 FROM coordination us WHERE us.destination=t.id AND us.kind='user_stop') \
             AND ((a.state='unknown' AND a.reported=0) OR (t.held=1 AND (a.state IN ('queued','running') OR EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id AND r.state='interrupted')))) \
             AND NOT EXISTS(SELECT 1 FROM coordination n WHERE n.source=t.id AND n.destination=?2 AND n.kind='interrupted_notice' AND n.text=?1) \
             ORDER BY t.rowid",
        )?;
        let rows = stmt.query_map(params![run, parent], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    if children.is_empty() {
        return Ok(false);
    }
    for (child_id, child_name) in children {
        let child = ThreadId(child_id);
        let text = format!(
            "Agent {child_name} ({child}) was interrupted and held for recovery. Inspect its progress with read_history if needed, resume it with send_message, or stop it with stop_agent before finishing."
        );
        let submission = CommandId::new();
        submit(tx, &submission, parent, "coordination", Some(&child), &text)?;
        tx.execute(
            "INSERT INTO coordination(id,source,destination,submission,kind,text) VALUES(?1,?2,?3,?1,'interrupted_notice',?4)",
            params![submission, child, parent, run.0],
        )?;
    }
    Ok(true)
}

pub(crate) fn hold_join(
    tx: &Transaction<'_>,
    run: &RunId,
    thread: &ThreadId,
) -> anyhow::Result<()> {
    tx.execute(
        "UPDATE runs SET state='interrupted' WHERE id=?1 AND state='active'",
        [run],
    )?;
    tx.execute("UPDATE threads SET held=1 WHERE id=?1", [thread])?;
    entry(tx, thread, "recovery", "Waiting for interrupted agents. Send a message or /resume to continue them; nothing was replayed.", EntryData::default())?;
    change(tx, Some(thread), "join_held", &run.0)?;
    Ok(())
}

pub(crate) fn actionable(db: &Connection, run: &RunId) -> anyhow::Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM submissions s JOIN runs r ON r.thread=s.thread WHERE r.id=?1 AND s.state='queued' AND ((s.source IN ('coordination','recovery','steering') AND (s.owner_run IS NULL OR s.owner_run=r.id)) OR (s.source='human' AND s.owner_run=r.id)))", [run], |r| r.get(0))?)
}

pub(crate) fn guidance(db: &Connection, run: &RunId) -> anyhow::Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM submissions s JOIN runs r ON r.thread=s.thread WHERE r.id=?1 AND s.state='queued' AND ((s.source IN ('coordination','recovery','steering') AND (s.owner_run IS NULL OR s.owner_run=r.id)) OR (s.source='human' AND s.owner_run=r.id)) AND NOT EXISTS(SELECT 1 FROM coordination c WHERE c.submission=s.id AND c.kind='completion'))", [run], |r| r.get(0))?)
}

pub(crate) fn queue_completion(
    tx: &Transaction<'_>,
    owner: &RunId,
    sender: Option<&ThreadId>,
    text: &str,
) -> anyhow::Result<Option<CommandId>> {
    if !owner_open(tx, owner)? {
        return Ok(None);
    }
    let parent =
        ThreadId(tx.query_row("SELECT thread FROM runs WHERE id=?1", [owner], |r| r.get(0))?);
    deliver_report(tx, &parent, sender, text).map(Some)
}

/// Queues a report for the parent's live run, or retains it for the parent's
/// next run when none is live.
fn deliver_report(
    tx: &Transaction<'_>,
    parent: &ThreadId,
    sender: Option<&ThreadId>,
    text: &str,
) -> anyhow::Result<CommandId> {
    let submission = CommandId::new();
    submit(tx, &submission, parent, "coordination", sender, text)?;
    tx.execute("INSERT INTO coordination(id,source,destination,submission,kind,text) VALUES(?1,?2,?3,?1,'completion',?4)", params![submission,sender.unwrap_or(parent),parent,text])?;
    Ok(submission)
}

/// A settled agent's state and the first page of its report.
pub(crate) fn report_text(db: &Connection, thread: &ThreadId) -> anyhow::Result<Option<String>> {
    report_page(db, thread, 0)
}

/// A settled agent's state and the page of its report starting at `offset`,
/// with the offset of the next page when the report continues.
pub(crate) fn report_page(
    db: &Connection,
    thread: &ThreadId,
    offset: usize,
) -> anyhow::Result<Option<String>> {
    let row: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT state,outcome FROM agents WHERE thread=?1",
            [thread],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((state, outcome)) = row else {
        return Ok(None);
    };
    let Some(outcome) = outcome.map(ArtifactId) else {
        return Ok(Some(format!("Agent {thread} {state}: No retained output.")));
    };
    let length: usize = db.query_row(
        "SELECT length FROM artifacts WHERE id=?1",
        [&outcome],
        |r| r.get(0),
    )?;
    let offset = offset.min(length);
    let page = artifact_page(db, &outcome, offset, 16 * 1024)?;
    let end = offset + page.len();
    let rest = if end < length {
        format!("\n[The report continues: read_agent with agent={thread} and offset={end} returns the next page of {length} bytes in total.]")
    } else {
        String::new()
    };
    Ok(Some(format!("Agent {thread} {state}: {page}{rest}")))
}

/// Continues a stopped, finished or interrupted child with a new message
/// already submitted to it. Its next report returns to `run`, the turn that
/// resumed it, instead of the turn that originally launched it.
pub(crate) fn resume_agent(
    tx: &Transaction<'_>,
    child: &ThreadId,
    run: &RunId,
    message: &CommandId,
) -> anyhow::Result<()> {
    resume_tree(tx, child)?;
    tx.execute(
        "UPDATE threads SET parent_run=?2 WHERE id=?1",
        params![child, run],
    )?;
    let live: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE thread=?1 AND state IN ('active','interrupted','stopping'))",
        [child],
        |r| r.get(0),
    )?;
    if !live {
        tx.execute(
            "UPDATE agents SET state='queued',reported=0 WHERE thread=?1",
            [child],
        )?;
        tx.execute(
            "UPDATE submissions SET state='queued',owner_run=NULL WHERE id=?1 AND state='retained'",
            [message],
        )?;
    }
    Ok(())
}

/// Records that the user stopped this agent, so its parent cannot message it
/// back to work; only the user resumes it.
pub(crate) fn mark_user_stop(tx: &Transaction<'_>, thread: &ThreadId) -> anyhow::Result<()> {
    let child: bool = tx.query_row(
        "SELECT parent_run IS NOT NULL FROM threads WHERE id=?1",
        [thread],
        |r| r.get(0),
    )?;
    if child {
        tx.execute("INSERT INTO coordination(id,source,destination,kind,text) VALUES(?1,?2,?2,'user_stop','Stopped by the user')", params![CommandId::new(), thread])?;
    }
    Ok(())
}

pub(crate) fn stopped_by_user(db: &Connection, thread: &ThreadId) -> anyhow::Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM coordination WHERE destination=?1 AND kind='user_stop')",
        [thread],
        |r| r.get(0),
    )?)
}

/// Whether a waiting call will collect this agent's report as its result:
/// the task or explore call that launched it, or a `read_agent` or
/// `wait_agent` of its owner.
fn collected_by_call(db: &Connection, thread: &ThreadId, role: &str) -> anyhow::Result<bool> {
    let waited: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM operations o JOIN threads t ON t.parent_run=o.run WHERE t.id=?1 AND o.kind='tool' AND o.state IN ('pending','ready','approval','waiting') AND ((o.name='wait_agent' AND json_extract(o.input,'$.thread_id')=?1) OR (o.name='read_agent' AND (json_extract(o.input,'$.agent') IN (t.id,t.name) OR EXISTS(SELECT 1 FROM json_each(o.input,'$.agents') e WHERE e.value IN (t.id,t.name))))))", [thread], |r| r.get(0))?;
    let launcher = match role {
        "task" | "explore" => "SELECT EXISTS(SELECT 1 FROM agents a JOIN operations o ON o.id=a.operation WHERE a.thread=?1 AND (o.state IN ('pending','ready','approval','preparing','started','waiting') OR EXISTS(SELECT 1 FROM task_groups g WHERE g.operation=o.id AND g.state='running' AND g.job IS NOT NULL)))",
        _ => return Ok(waited),
    };
    Ok(waited || db.query_row(launcher, [thread], |r| r.get(0))?)
}

/// Hands a settled agent's report to whoever launched it: the waiting call
/// collects it, the parent's open run receives it, or the parent's next run
/// does. Only a cleared conversation (a new context epoch) drops it.
pub(crate) fn publish(tx: &Transaction<'_>, thread: &ThreadId) -> anyhow::Result<()> {
    let row: Option<(String, String, bool, String)> = tx.query_row(
        "SELECT t.parent_run,a.state,a.reported,a.role FROM agents a JOIN threads t ON t.id=a.thread WHERE a.thread=?1 AND a.outcome IS NOT NULL AND a.state NOT IN ('queued','running') AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=a.thread AND r.state IN ('active','interrupted','stopping'))",
        [thread], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).optional()?;
    let Some((owner, state, reported, role)) = row else {
        return Ok(());
    };
    if reported {
        return Ok(());
    }
    let owner = RunId(owner);
    tx.execute("UPDATE agents SET reported=1 WHERE thread=?1", [thread])?;
    if collected_by_call(tx, thread, &role)? {
        return Ok(());
    }
    let (parent, current): (String, bool) = tx.query_row(
        "SELECT r.thread,r.epoch=c.epoch FROM runs r JOIN contexts c ON c.thread=r.thread WHERE r.id=?1",
        [&owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if !current {
        return Ok(());
    }
    let parent = ThreadId(parent);
    let text = report_text(tx, thread)?.expect("agent row checked in this transaction");
    let submission = match queue_completion(tx, &owner, Some(thread), &text)? {
        Some(submission) => submission,
        None => deliver_report(tx, &parent, Some(thread), &text)?,
    };
    entry(
        tx,
        thread,
        "coordination",
        &format!("Report queued for {parent}: {state}"),
        EntryData {
            submission: Some(&submission),
            ..Default::default()
        },
    )?;
    Ok(())
}

pub(crate) fn collect(tx: &Transaction<'_>, run: &RunId) -> anyhow::Result<()> {
    let children: Vec<String> = {
        let mut stmt = tx.prepare("SELECT a.thread FROM agents a JOIN threads t ON t.id=a.thread WHERE t.parent_run=?1 AND a.reported=0 AND a.state NOT IN ('queued','running')")?;
        let rows = stmt.query_map([run], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for child in children {
        publish(tx, &ThreadId(child))?;
    }
    Ok(())
}

pub(crate) fn stop_tree(
    tx: &Transaction<'_>,
    root: &ThreadId,
    preserve_root_shell: bool,
) -> anyhow::Result<()> {
    let threads = crate::kernel::coordination::subtree(tx, root)?;
    for id in &threads {
        tx.execute("UPDATE threads SET held=1 WHERE id=?1", [id])?;
        tx.execute("UPDATE runs SET state='stopping' WHERE thread=?1 AND state IN ('active','interrupted')", [id])?;
        // Reports and messages already sent to this thread wait for its next run.
        tx.execute("UPDATE submissions SET state='retained',owner_run=NULL WHERE thread=?1 AND state='queued' AND source='coordination'", [id])?;
        tx.execute("UPDATE submissions SET state='cancelled' WHERE thread=?1 AND state='queued' AND source!='human'", [id])?;
        tx.execute("UPDATE jobs SET state='stopping' WHERE thread=?1 AND (kind!='shell' OR background=0 OR ?2=0) AND state IN ('queued','running')", params![id, preserve_root_shell && id == root])?;
        tx.execute("UPDATE human_controls SET state='cancelled' WHERE operation IN (SELECT id FROM operations WHERE thread=?1)", [id])?;
    }
    for thread in threads {
        let unstarted: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM agents a WHERE a.thread=?1 AND a.state IN ('queued','running','unknown') AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.thread=a.thread AND r.state IN ('active','interrupted','stopping')))", [&thread], |r| r.get(0))?;
        if unstarted {
            crate::kernel::delegation::settle(
                tx,
                &thread,
                "cancelled",
                "Stopped before execution; no work was replayed.",
            )?;
            publish(tx, &thread)?;
        }
        change(tx, Some(&thread), "agent_stopping", &thread.0)?;
    }
    Ok(())
}

/// A human message continues an interrupted thread together with the agents
/// it was waiting for; a held thread with no interrupted turn starts a new one.
pub(crate) fn continue_for_input(tx: &Transaction<'_>, thread: &ThreadId) -> anyhow::Result<()> {
    let (held, active, interrupted): (bool, bool, Option<String>) = tx.query_row(
        "SELECT held,EXISTS(SELECT 1 FROM runs WHERE thread=?1 AND state='active'),(SELECT id FROM runs WHERE thread=?1 AND state='interrupted') FROM threads WHERE id=?1",
        [thread],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if active {
        return Ok(());
    }
    let unknown: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM operations WHERE thread=?1 AND state='unknown')",
        [thread],
        |r| r.get(0),
    )?;
    if !held && interrupted.is_none() && !unknown {
        return Ok(());
    }
    // Stopping cancels queued steering; keep the user's words as ordinary queued input instead.
    tx.execute(
        "UPDATE submissions SET source='human' WHERE thread=?1 AND state='queued' AND source='steering'",
        [thread],
    )?;
    resume_tree(tx, thread)?;
    if let Some(run) = interrupted {
        let run = RunId(run);
        skip_unstarted(tx, &run, thread)?;
        tx.execute("UPDATE submissions SET owner_run=?2 WHERE thread=?1 AND state='queued' AND source='human' AND owner_run IS NULL", params![thread, run])?;
    }
    Ok(())
}

/// New human input is considered before the turn's remaining tool calls run.
pub(crate) fn skip_unstarted(
    tx: &Transaction<'_>,
    run: &RunId,
    thread: &ThreadId,
) -> anyhow::Result<()> {
    let unstarted: Vec<String> = {
        let mut stmt = tx.prepare("SELECT id FROM operations WHERE run=?1 AND kind='tool' AND state IN ('pending','ready','approval') ORDER BY rowid")?;
        let rows = stmt.query_map([run], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for pending in unstarted {
        let pending = OperationId(pending);
        finish_tool_entry(
            tx,
            &pending,
            "Not executed; new human input needs consideration before further tool calls.",
            true,
        )?;
        tx.execute(
            "UPDATE decisions SET state='stale' WHERE operation=?1",
            [&pending],
        )?;
        tx.execute(
            "UPDATE operations SET state='cancelled',prepared=NULL WHERE id=?1",
            [&pending],
        )?;
        change(tx, Some(thread), "operation_updated", &pending.0)?;
    }
    Ok(())
}

/// Continues a thread and every agent below it that still has work, where
/// each one left off. Tool calls whose outcome is unknown are settled as such;
/// their results already tell the model to check effects before repeating them.
pub(crate) fn resume_tree(tx: &Transaction<'_>, root: &ThreadId) -> anyhow::Result<()> {
    tx.execute(
        "DELETE FROM coordination WHERE destination=?1 AND kind='user_stop'",
        [root],
    )?;
    let threads: Vec<String> = {
        let mut stmt = tx.prepare(
            "WITH RECURSIVE tree(id) AS (
                SELECT ?1
                UNION SELECT t.id FROM threads t JOIN runs r ON r.id=t.parent_run
                JOIN tree ON tree.id=r.thread
            ) SELECT id FROM tree WHERE id=?1
                OR EXISTS(SELECT 1 FROM agents a WHERE a.thread=tree.id AND a.state IN ('queued','running','unknown') AND a.reported=0)
                OR EXISTS(SELECT 1 FROM runs r WHERE r.thread=tree.id AND r.state='interrupted')",
        )?;
        let rows = stmt.query_map([root], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for thread in threads {
        let thread = ThreadId(thread);
        let unknown: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT id FROM operations WHERE thread=?1 AND state='unknown'")?;
            let rows = stmt.query_map([&thread], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for operation in unknown {
            let operation = OperationId(operation);
            tx.execute(
                "UPDATE operations SET state='resolved' WHERE id=?1",
                [&operation],
            )?;
            tx.execute(
                "UPDATE jobs SET state='cancelled' WHERE operation=?1 AND state='unknown'",
                [&operation],
            )?;
            crate::kernel::effect_claims::release_settled(tx, &operation)?;
            change(tx, Some(&thread), "operation_updated", &operation.0)?;
        }
        // A blocked compaction never prevents resuming; the next step re-arms it.
        tx.execute("UPDATE compactions SET state=json_set(state,'$.run','') WHERE thread=?1 AND json_extract(state,'$.phase')='blocked'", [&thread])?;
        tx.execute(
            "UPDATE runs SET state='active',retry_at=0 WHERE thread=?1 AND state='interrupted'",
            [&thread],
        )?;
        tx.execute("UPDATE agents SET state='running' WHERE thread=?1 AND state='unknown' AND reported=0 AND EXISTS(SELECT 1 FROM runs WHERE thread=?1 AND state='active')", [&thread])?;
        tx.execute("UPDATE jobs SET state='running' WHERE thread=?1 AND kind='task' AND state='unknown' AND delivered=0", [&thread])?;
        tx.execute(
            "DELETE FROM coordination WHERE source=?1 AND kind='interrupted_notice'",
            [&thread],
        )?;
        tx.execute("UPDATE threads SET held=0 WHERE id=?1", [&thread])?;
        change(tx, Some(&thread), "thread_resumed", &thread.0)?;
    }
    Ok(())
}

pub(crate) fn fail(tx: &Transaction<'_>, run: &RunId, text: &str) -> anyhow::Result<()> {
    let thread =
        ThreadId(tx.query_row("SELECT thread FROM runs WHERE id=?1", [run], |r| r.get(0))?);
    let root: bool = tx.query_row(
        "SELECT parent_run IS NULL FROM threads WHERE id=?1",
        [&thread],
        |r| r.get(0),
    )?;
    // A root turn that fails while its agents work pauses instead of discarding
    // them; the next message or /resume continues the turn and its agents.
    if root && pending(tx, run)? {
        tx.execute(
            "UPDATE runs SET state='interrupted',retry_at=0 WHERE id=?1 AND state='active'",
            [run],
        )?;
        change(tx, Some(&thread), "run_interrupted", &run.0)?;
        return Ok(());
    }
    stop_tree(tx, &thread, root)?;
    tx.execute(
        "UPDATE runs SET failure=?2,retry_at=0 WHERE id=?1 AND state='stopping'",
        params![run, text],
    )?;
    Ok(())
}
