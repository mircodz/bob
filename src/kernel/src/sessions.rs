use crate::contracts::*;
use crate::model::*;
use crate::store::*;
use anyhow::ensure;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;

pub struct SessionCatalog {
    store: Store,
    archive_token: String,
}
impl SessionCatalog {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_millis(500))?;
        let _ = db.execute_batch("PRAGMA cache_size=-16000; PRAGMA temp_store=MEMORY;");
        let application: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let schema: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            application == APPLICATION && matches!(schema, 8..=SCHEMA),
            "unsupported kernel database format; preserved without modification"
        );
        Ok(Self {
            store: Store::read_only(db),
            archive_token: uuid::Uuid::new_v4().to_string(),
        })
    }
    pub fn search_conversation(
        &self,
        caller: &ThreadId,
        input: &serde_json::Value,
    ) -> anyhow::Result<String> {
        crate::conversations::execute(
            &self.store.db,
            caller,
            &self.archive_token,
            "search_conversation",
            input,
        )
    }
    pub fn read_conversation(
        &self,
        caller: &ThreadId,
        input: &serde_json::Value,
    ) -> anyhow::Result<String> {
        crate::conversations::execute(
            &self.store.db,
            caller,
            &self.archive_token,
            "read_conversation",
            input,
        )
    }
    pub fn sessions(&self, query: SessionQuery) -> anyhow::Result<SessionPage> {
        sessions(&self.store.db, query)
    }
    pub fn view(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> anyhow::Result<View> {
        self.store.view(thread, before, limit, None)
    }
    pub fn transcript(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> anyhow::Result<View> {
        self.store.transcript(thread, before, limit, None)
    }
    pub fn transcript_after(
        &self,
        thread: Option<ThreadId>,
        after: i64,
        limit: usize,
    ) -> anyhow::Result<View> {
        self.store.transcript_after(thread, after, limit, None)
    }
    pub fn artifact(&self, id: ArtifactId, offset: usize, limit: usize) -> anyhow::Result<String> {
        self.store.artifact_page(&id, offset, limit)
    }
    pub fn attachment(&self, id: ArtifactId) -> anyhow::Result<AttachmentData> {
        crate::attachments::load_attachment(&self.store.db, &id)
    }
    pub fn entry_text(
        &self,
        thread: ThreadId,
        sequence: i64,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        self.store.entry_text(&thread, sequence, offset, limit)
    }
    pub fn tool_output(
        &self,
        operation: OperationId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        self.store.tool_output(&operation, offset, limit)
    }
    pub fn session(&self, id: SessionId) -> anyhow::Result<SessionSnapshot> {
        session(&self.store.db, &id)
    }
    /// Usage history for /stats over the last `days` local days, or all time.
    pub fn stats(&self, days: Option<u32>) -> anyhow::Result<Stats> {
        stats(&self.store.db, days)
    }
}

pub(crate) fn sessions(db: &Connection, query: SessionQuery) -> anyhow::Result<SessionPage> {
    let limit = if query.limit == 0 {
        50
    } else {
        query.limit.clamp(1, 200)
    };
    let title_search = if crate::titles::has_schema(db)? {
        " OR EXISTS(SELECT 1 FROM session_titles st WHERE st.session=s.id AND instr(lower(st.title),lower(?3))>0)"
    } else {
        ""
    };
    let mut stmt = db.prepare(&format!("SELECT s.updated,s.id,t.id,s.workspace,json_extract(t.profile,'$.model'),COALESCE((SELECT e.text FROM entries e WHERE e.thread=t.id AND e.kind='submission' ORDER BY e.seq DESC LIMIT 1),''),s.updated_at,(SELECT COUNT(*) FROM entries e WHERE e.thread=t.id AND e.kind IN ('submission','assistant')) FROM sessions s JOIN threads t ON t.session=s.id AND t.parent_run IS NULL WHERE s.updated<?1 AND (?2 IS NULL OR s.workspace=?2) AND (?3 IS NULL OR instr(lower(s.workspace),lower(?3))>0 OR EXISTS(SELECT 1 FROM entries e WHERE e.thread=t.id AND instr(lower(e.text),lower(?3))>0){title_search}) ORDER BY s.updated DESC LIMIT ?4"))?;
    let rows = stmt.query_map(
        params![
            query.before.unwrap_or(i64::MAX),
            query.workspace,
            query.search,
            limit + 1
        ],
        |r| {
            Ok(SessionSummary {
                ordinal: r.get(0)?,
                id: SessionId(r.get(1)?),
                thread: ThreadId(r.get(2)?),
                workspace: r.get(3)?,
                model: r.get(4)?,
                preview: r.get(5)?,
                updated_at: r.get(6)?,
                message_count: r.get(7)?,
                title: String::new(),
                human_previews: Vec::new(),
            })
        },
    )?;
    let mut sessions = rows.collect::<Result<Vec<_>, _>>()?;
    let more = sessions.len() > limit;
    sessions.truncate(limit);
    for session in &mut sessions {
        session.title = crate::titles::effective(db, &session.id, &session.thread)?.0;
        let mut stmt=db.prepare("SELECT kind,text FROM entries WHERE thread=?1 AND kind IN ('submission','assistant') AND trim(text)!='' ORDER BY seq DESC LIMIT 3")?;
        session.human_previews = stmt
            .query_map([&session.thread], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .map(|row| {
                let (kind, text) = row?;
                Ok(format!(
                    "{}: {}",
                    if kind == "submission" { "you" } else { "bob" },
                    one_line(&text, 80)
                ))
            })
            .collect::<Result<Vec<_>, rusqlite::Error>>()?;
        session.human_previews.reverse();
    }
    Ok(SessionPage {
        next_before: more.then(|| sessions.last().unwrap().ordinal),
        sessions,
    })
}

fn one_line(text: &str, limit: usize) -> String {
    let text = text.trim().replace(['\r', '\n'], " ");
    if text.chars().count() > limit {
        format!("{}…", text.chars().take(limit).collect::<String>())
    } else {
        text
    }
}

pub(crate) fn session(db: &Connection, id: &SessionId) -> anyhow::Result<SessionSnapshot> {
    let (thread,workspace,profile,profile_revision,epoch,policy,permissions,revision): (String,String,String,i64,i64,String,String,i64) = db.query_row("SELECT t.id,s.workspace,t.profile,t.profile_revision,c.epoch,s.policy,s.permissions,s.revision FROM sessions s JOIN threads t ON t.session=s.id AND t.parent_run IS NULL JOIN contexts c ON c.thread=t.id WHERE s.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?)))?;
    let thread = ThreadId(thread);
    let (title, title_revision) = crate::titles::effective(db, id, &thread)?;
    Ok(SessionSnapshot {
        id: id.clone(),
        title,
        title_revision,
        thread,
        workspace,
        profile: decode(profile)?,
        profile_revision,
        context_epoch: epoch,
        policy: decode(policy)?,
        permissions: decode(permissions)?,
        policy_revision: revision,
    })
}

pub(crate) fn usage(db: &Connection, session: Option<&SessionId>) -> anyhow::Result<UsageSnapshot> {
    let mut snapshot = db.query_row("SELECT COUNT(*),COALESCE(SUM(u.compact),0),COALESCE(SUM(u.input),0),COALESCE(SUM(u.output),0),COALESCE(SUM(u.cache_write),0),COALESCE(SUM(u.cache_read),0) FROM usage u JOIN threads t ON t.id=u.thread WHERE (?1 IS NULL OR t.session=?1)",[session],|r|Ok(UsageSnapshot {requests:r.get(0)?,compaction_requests:r.get(1)?,usage:bob_types::Usage{input_tokens:r.get(2)?,output_tokens:r.get(3)?,cache_creation_input_tokens:r.get(4)?,cache_read_input_tokens:r.get(5)?}}))?;
    if crate::titles::has_schema(db)? {
        let extra = db.query_row(
            "SELECT COALESCE(SUM(dispatched),0),COALESCE(SUM(input_tokens),0),COALESCE(SUM(output_tokens),0),COALESCE(SUM(cache_write),0),COALESCE(SUM(cache_read),0) FROM session_titles WHERE (?1 IS NULL OR session=?1)",
            [session],
            |r| Ok(UsageSnapshot {
                requests: r.get(0)?,
                compaction_requests: 0,
                usage: bob_types::Usage {
                    input_tokens: r.get(1)?,
                    output_tokens: r.get(2)?,
                    cache_creation_input_tokens: r.get(3)?,
                    cache_read_input_tokens: r.get(4)?,
                },
            }),
        )?;
        snapshot.requests += extra.requests;
        snapshot.usage.input_tokens += extra.usage.input_tokens;
        snapshot.usage.output_tokens += extra.usage.output_tokens;
        snapshot.usage.cache_creation_input_tokens += extra.usage.cache_creation_input_tokens;
        snapshot.usage.cache_read_input_tokens += extra.usage.cache_read_input_tokens;
    }
    Ok(snapshot)
}

pub(crate) fn diagnosis(db: &Connection, session: &SessionId) -> anyhow::Result<Diagnosis> {
    let mut diagnosis = Diagnosis::default();
    (diagnosis.threads, diagnosis.held_threads) = db.query_row(
        "SELECT COUNT(*),COALESCE(SUM(held),0) FROM threads WHERE session=?1",
        [session],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    (
        diagnosis.unknown_operations,
        diagnosis.pending_approvals,
        diagnosis.model_requests,
        diagnosis.failed_model_requests,
        diagnosis.tool_calls,
    ) = db.query_row(
        "SELECT COALESCE(SUM(o.state='unknown'),0),COALESCE(SUM(o.state='approval'),0),
            COALESCE(SUM(o.kind='model' AND o.name='model'),0),
            COALESCE(SUM(o.kind='model' AND o.name='model' AND o.state IN ('failed','interrupted')),0),
            COALESCE(SUM(o.kind='tool'),0)
         FROM operations o JOIN threads t ON t.id=o.thread WHERE t.session=?1",
        [session],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    diagnosis.retries = db.query_row(
        "SELECT COUNT(*) FROM entries e JOIN threads t ON t.id=e.thread WHERE t.session=?1 AND e.kind='recovery' AND e.text LIKE 'Model request interrupted%'",
        [session],
        |r| r.get(0),
    )?;
    let mut stmt = db.prepare(
        "SELECT o.first_output_at-o.started_at,o.finished_at-o.started_at FROM operations o JOIN threads t ON t.id=o.thread
         WHERE t.session=?1 AND o.kind='model' AND o.name='model' AND o.state='done' AND o.started_at IS NOT NULL AND o.finished_at IS NOT NULL
         ORDER BY o.started_at DESC LIMIT 500",
    )?;
    for row in stmt.query_map([session], |r| {
        Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (first, total) = row?;
        if let Some(first) = first {
            diagnosis.first_output_ms.push(first.max(0) as u64);
        }
        diagnosis.request_ms.push(total.max(0) as u64);
    }
    diagnosis.first_output_ms.sort_unstable();
    diagnosis.request_ms.sort_unstable();
    let mut stmt = db.prepare(
        "SELECT o.name,COALESCE(json_extract(o.input,'$.description'),json_extract(o.input,'$.command'),json_extract(o.input,'$.path'),json_extract(o.input,'$.url'),json_extract(o.input,'$.pattern'),''),o.finished_at-o.started_at AS took
         FROM operations o JOIN threads t ON t.id=o.thread
         WHERE t.session=?1 AND o.kind='tool' AND o.started_at IS NOT NULL AND o.finished_at IS NOT NULL
         ORDER BY took DESC LIMIT 5",
    )?;
    for row in stmt.query_map([session], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (name, detail, took) = row?;
        let detail = detail.lines().next().unwrap_or_default();
        let detail: String = detail.chars().take(60).collect();
        diagnosis
            .slow_tools
            .push((name, detail, took.max(0) as u64));
    }
    let mut stmt = db.prepare(
        "SELECT o.name,COUNT(*) FROM operations o JOIN threads t ON t.id=o.thread
         WHERE t.session=?1 AND o.kind='tool' AND o.state IN ('failed','unknown')
         GROUP BY o.name ORDER BY 2 DESC LIMIT 5",
    )?;
    for row in stmt.query_map([session], |r| Ok((r.get(0)?, r.get(1)?)))? {
        diagnosis.failing_tools.push(row?);
    }
    diagnosis.last_problem = db
        .query_row(
            "SELECT e.text FROM entries e JOIN threads t ON t.id=e.thread WHERE t.session=?1 AND e.kind='recovery' ORDER BY e.seq DESC LIMIT 1",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    Ok(diagnosis)
}

/// A Unix-seconds SQL expression as seconds since 1970-01-01 in local time.
fn local(seconds: &str) -> String {
    format!(
        "CAST(ROUND((julianday({seconds},'unixepoch','localtime')-2440587.5)*86400) AS INTEGER)"
    )
}

/// Sessions with at least one model request or prompt typed by the human.
const USED_SESSION: &str = "(EXISTS(SELECT 1 FROM threads t JOIN usage u ON u.thread=t.id WHERE t.session=s.id) OR EXISTS(SELECT 1 FROM threads t JOIN submissions x ON x.thread=t.id WHERE t.session=s.id AND x.source IN ('human','steering')))";

fn usage_at(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<bob_types::Usage> {
    Ok(bob_types::Usage {
        input_tokens: row.get(at)?,
        output_tokens: row.get(at + 1)?,
        cache_creation_input_tokens: row.get(at + 2)?,
        cache_read_input_tokens: row.get(at + 3)?,
    })
}

/// Usage history across every session for /stats, over the last `days` local days
/// (today included) or all time.
pub(crate) fn stats(db: &Connection, days: Option<u32>) -> anyhow::Result<Stats> {
    let schema: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        schema >= 11,
        "this database predates usage statistics; restart bob to upgrade it"
    );
    let mut stats = Stats {
        today: db.query_row(&format!("SELECT {}/86400", local("unixepoch()")), [], |r| {
            r.get(0)
        })?,
        ..Stats::default()
    };
    let since: Option<i64> = match days {
        Some(days) => Some(db.query_row(
            "SELECT unixepoch(?1,'unixepoch','utc')*1000",
            [(stats.today - i64::from(days.max(1)) + 1) * 86400],
            |r| r.get(0),
        )?),
        None => None,
    };
    stats.timed_since = db.query_row(
        &format!(
            "SELECT {}/86400 FROM operations WHERE kind='model' AND name='model' AND created_at IS NOT NULL",
            local("MIN(created_at)/1000")
        ),
        [],
        |r| r.get(0),
    )?;
    (stats.requests, stats.compactions, stats.usage) = db.query_row(
        "SELECT COUNT(*),COALESCE(SUM(u.compact),0),COALESCE(SUM(u.input),0),COALESCE(SUM(u.output),0),COALESCE(SUM(u.cache_write),0),COALESCE(SUM(u.cache_read),0)
         FROM usage u LEFT JOIN operations o ON o.id=u.operation WHERE ?1 IS NULL OR o.created_at>=?1",
        [since],
        |r| Ok((r.get(0)?, r.get(1)?, usage_at(r, 2)?)),
    )?;
    stats.prompts = db.query_row(
        "SELECT COUNT(DISTINCT s.id) FROM submissions s LEFT JOIN entries e ON e.submission=s.id AND e.kind='submission'
         WHERE s.source IN ('human','steering') AND (?1 IS NULL OR e.created_at>=?1)",
        [since],
        |r| r.get(0),
    )?;
    stats.agents = db.query_row(
        "SELECT COUNT(*) FROM threads t WHERE t.parent_run IS NOT NULL
         AND (?1 IS NULL OR (SELECT MIN(e.created_at) FROM entries e WHERE e.thread=t.id)>=?1)",
        [since],
        |r| r.get(0),
    )?;
    stats.sessions = db.query_row(
        &format!("SELECT COUNT(*) FROM sessions s WHERE (?1 IS NULL OR s.updated_at*1000>=?1) AND {USED_SESSION}"),
        [since],
        |r| r.get(0),
    )?;
    let mut stmt = db.prepare(
        "SELECT u.model,COUNT(*),COALESCE(SUM(u.input),0),COALESCE(SUM(u.output),0),COALESCE(SUM(u.cache_write),0),COALESCE(SUM(u.cache_read),0)
         FROM usage u LEFT JOIN operations o ON o.id=u.operation WHERE ?1 IS NULL OR o.created_at>=?1
         GROUP BY u.model ORDER BY 2 DESC",
    )?;
    stats.models = stmt
        .query_map([since], |r| {
            Ok(ModelStats {
                model: r.get(0)?,
                requests: r.get(1)?,
                failed: 0,
                usage: usage_at(r, 2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut stmt = db.prepare(
        "SELECT COALESCE(json_extract(input,'$.model'),'unknown'),COUNT(*) FROM operations
         WHERE kind='model' AND name='model' AND state IN ('failed','interrupted') AND (?1 IS NULL OR created_at>=?1)
         GROUP BY 1",
    )?;
    for row in stmt.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
        let (model, failed) = row?;
        match stats.models.iter_mut().find(|entry| entry.model == model) {
            Some(entry) => entry.failed = failed,
            None => stats.models.push(ModelStats {
                model,
                requests: 0,
                failed,
                usage: Default::default(),
            }),
        }
    }
    let mut stmt = db.prepare(
        "SELECT name,COUNT(*),COALESCE(SUM(state IN ('failed','unknown')),0) FROM operations
         WHERE kind='tool' AND name NOT IN ('job_status','job_output') AND (?1 IS NULL OR created_at>=?1)
         GROUP BY name ORDER BY 2 DESC",
    )?;
    stats.tools = stmt
        .query_map([since], |r| {
            Ok(ToolStats {
                name: r.get(0)?,
                calls: r.get(1)?,
                failed: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    stats.tool_calls = stats.tools.iter().map(|tool| tool.calls).sum();
    let mut stmt = db.prepare(&format!(
        "SELECT workspace,n,{} FROM (SELECT s.workspace,COUNT(*) AS n,MAX(s.updated_at) AS m FROM sessions s
         WHERE (?1 IS NULL OR s.updated_at*1000>=?1) AND {USED_SESSION} GROUP BY s.workspace)",
        local("m")
    ))?;
    stats.projects = stmt
        .query_map([since], |r| {
            Ok(ProjectStats {
                workspace: r.get(0)?,
                sessions: r.get(1)?,
                requests: 0,
                tokens: 0,
                last_active: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut stmt = db.prepare(
        "SELECT s.workspace,COUNT(*),COALESCE(SUM(u.input+u.cache_read+u.cache_write),0) FROM usage u
         JOIN threads t ON t.id=u.thread JOIN sessions s ON s.id=t.session LEFT JOIN operations o ON o.id=u.operation
         WHERE ?1 IS NULL OR o.created_at>=?1 GROUP BY s.workspace",
    )?;
    for row in stmt.query_map([since], |r| {
        Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?))
    })? {
        let (workspace, requests, tokens) = row?;
        if let Some(project) = stats
            .projects
            .iter_mut()
            .find(|project| project.workspace == workspace)
        {
            (project.requests, project.tokens) = (requests, tokens);
        }
    }
    stats
        .projects
        .sort_by_key(|project| std::cmp::Reverse((project.requests, project.last_active)));
    let mut stmt = db.prepare(&format!(
        "WITH req AS (SELECT t.session AS id,COUNT(*) AS n,SUM(u.input+u.cache_read+u.cache_write) AS k FROM usage u JOIN threads t ON t.id=u.thread GROUP BY t.session),
              ask AS (SELECT t.session AS id,COUNT(*) AS n FROM submissions x JOIN threads t ON t.id=x.thread WHERE x.source IN ('human','steering') GROUP BY t.session),
              kids AS (SELECT session AS id,COUNT(*) AS n FROM threads WHERE parent_run IS NOT NULL GROUP BY session)
         SELECT s.id,t.id,s.workspace,{},COALESCE(ask.n,0),COALESCE(req.n,0),COALESCE(req.k,0),COALESCE(kids.n,0)
         FROM sessions s JOIN threads t ON t.session=s.id AND t.parent_run IS NULL
         LEFT JOIN req ON req.id=s.id LEFT JOIN ask ON ask.id=s.id LEFT JOIN kids ON kids.id=s.id
         WHERE (?1 IS NULL OR s.updated_at*1000>=?1) AND (req.n>0 OR ask.n>0)
         ORDER BY s.updated_at DESC LIMIT 500",
        local("s.updated_at")
    ))?;
    let rows = stmt
        .query_map([since], |r| {
            Ok((
                ThreadId(r.get(1)?),
                SessionStats {
                    id: SessionId(r.get(0)?),
                    title: String::new(),
                    workspace: r.get(2)?,
                    last_active: r.get(3)?,
                    prompts: r.get(4)?,
                    requests: r.get(5)?,
                    tokens: r.get(6)?,
                    agents: r.get(7)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (thread, mut session) in rows {
        session.title = crate::titles::effective(db, &session.id, &thread)?.0;
        stats.session_list.push(session);
    }
    let mut stmt = db.prepare(&format!(
        "WITH timed AS (SELECT {} AS t FROM operations WHERE kind='model' AND name='model' AND created_at IS NOT NULL),
              older AS (SELECT {} AS t FROM jobs WHERE started_at IS NOT NULL UNION ALL SELECT {} FROM sessions)
         SELECT t/86400 AS day,t%86400/3600 AS hour,COUNT(*) FROM
           (SELECT t FROM timed UNION ALL SELECT t FROM older WHERE t/86400 NOT IN (SELECT t/86400 FROM timed))
         WHERE t IS NOT NULL GROUP BY day,hour ORDER BY day,hour",
        local("created_at/1000"),
        local("started_at"),
        local("updated_at")
    ))?;
    stats.activity = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    Ok(stats)
}

pub(crate) fn thread_details(
    db: &Connection,
    session: &SessionId,
) -> anyhow::Result<Vec<ThreadDetails>> {
    let mut stmt=db.prepare("WITH RECURSIVE family(id,depth) AS (SELECT id,0 FROM threads WHERE session=?1 AND parent_run IS NULL UNION ALL SELECT t.id,f.depth+1 FROM threads t JOIN runs r ON r.id=t.parent_run JOIN family f ON f.id=r.thread WHERE t.session=?1) SELECT t.id,t.rowid,f.depth,o.id FROM threads t JOIN family f ON f.id=t.id LEFT JOIN agents a ON a.thread=t.id LEFT JOIN operations o ON o.id=a.operation AND o.name='workflow' ORDER BY t.rowid DESC LIMIT 1000")?;
    let details = stmt
        .query_map([session], |r| {
            Ok(ThreadDetails {
                thread: ThreadId(r.get(0)?),
                launch_sequence: r.get(1)?,
                depth: r.get(2)?,
                workflow_operation: r.get::<_, Option<String>>(3)?.map(OperationId),
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(details)
}

pub(crate) fn record_usage(
    db: &Connection,
    operation: &OperationId,
    usage: bob_types::Usage,
) -> anyhow::Result<()> {
    db.execute("INSERT INTO usage(operation,thread,model,compact,input,output,cache_write,cache_read) SELECT id,thread,COALESCE(json_extract(input,'$.model'),name),name='compact',?2,?3,?4,?5 FROM operations WHERE id=?1",params![operation,usage.input_tokens,usage.output_tokens,usage.cache_creation_input_tokens,usage.cache_read_input_tokens])?;
    Ok(())
}
