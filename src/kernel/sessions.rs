use crate::kernel::contracts::*;
use crate::kernel::model::*;
use crate::kernel::store::*;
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
        crate::kernel::conversations::execute(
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
        crate::kernel::conversations::execute(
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
    pub fn transcript_around(
        &self,
        thread: Option<ThreadId>,
        around: i64,
        before_limit: usize,
        after_limit: usize,
    ) -> anyhow::Result<View> {
        self.store
            .transcript_around(thread, around, before_limit, after_limit, None)
    }
    pub fn search_content(&self, query: ContentSearchQuery) -> anyhow::Result<ContentSearchPage> {
        search_content(&self.store.db, query)
    }
    pub fn artifact(&self, id: ArtifactId, offset: usize, limit: usize) -> anyhow::Result<String> {
        self.store.artifact_page(&id, offset, limit)
    }
    pub fn request_manifest(&self, id: ArtifactId) -> anyhow::Result<RequestSpec> {
        crate::kernel::store::load_request_manifest(&self.store.db, &id)
    }
    pub fn attachment(&self, id: ArtifactId) -> anyhow::Result<AttachmentData> {
        crate::kernel::attachments::load_attachment(&self.store.db, &id)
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
    pub fn thread_turns(&self, thread: ThreadId) -> anyhow::Result<Vec<ThreadTurn>> {
        self.store.thread_turns(&thread)
    }
    pub fn tool_input(&self, operation: OperationId) -> anyhow::Result<serde_json::Value> {
        crate::kernel::jobs::tool_input(&self.store.db, &operation)
    }
    pub fn tool_output(
        &self,
        operation: OperationId,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<TextPage> {
        self.store.tool_output(&operation, offset, limit)
    }
    pub fn job_output(&self, job: JobId, offset: usize, limit: usize) -> anyhow::Result<TextPage> {
        crate::kernel::jobs::page(&self.store.db, &job, offset, limit)
    }
    pub fn usage(&self, session: Option<SessionId>) -> anyhow::Result<UsageSnapshot> {
        usage(&self.store.db, session.as_ref())
    }
    pub fn session(&self, id: SessionId) -> anyhow::Result<SessionSnapshot> {
        session(&self.store.db, &id)
    }
    /// All sessions and root-thread messages, matching SessionSummary::message_count.
    pub fn storage_counts(&self) -> anyhow::Result<(u64, u64)> {
        Ok(self.store.db.query_row(
            "SELECT (SELECT COUNT(*) FROM sessions),
                    (SELECT COUNT(*) FROM entries e JOIN threads t ON t.id=e.thread
                     WHERE t.parent_run IS NULL AND e.kind IN ('submission','assistant'))",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }
    /// Usage history for /stats over the last `days` local days, or all time.
    pub fn stats(&self, days: Option<u32>) -> anyhow::Result<Stats> {
        stats(&self.store.db, days)
    }
    /// Per-session conversation debug trace (turns, timing waterfall, per-request latency & cache).
    pub fn session_trace(
        &self,
        session: &SessionId,
        thread: Option<&ThreadId>,
    ) -> anyhow::Result<SessionTrace> {
        session_trace(&self.store.db, session, thread)
    }
}

pub(crate) fn sessions(db: &Connection, query: SessionQuery) -> anyhow::Result<SessionPage> {
    let limit = if query.limit == 0 {
        50
    } else {
        query.limit.clamp(1, 200)
    };
    let title_search = if crate::kernel::titles::has_schema(db)? {
        " OR EXISTS(SELECT 1 FROM session_titles st WHERE st.session=s.id AND instr(lower(st.title),lower(?3))>0)"
    } else {
        ""
    };
    let empty_filter = if query.exclude_empty {
        " AND EXISTS(SELECT 1 FROM entries e WHERE e.thread=t.id AND e.kind IN ('submission','assistant'))"
    } else {
        ""
    };
    let mut stmt = db.prepare(&format!("SELECT s.updated,s.id,t.id,s.workspace,json_extract(t.profile,'$.model'),COALESCE((SELECT e.text FROM entries e WHERE e.thread=t.id AND e.kind='submission' ORDER BY e.seq DESC LIMIT 1),''),s.updated_at,(SELECT COUNT(*) FROM entries e WHERE e.thread=t.id AND e.kind IN ('submission','assistant')) FROM sessions s JOIN threads t ON t.session=s.id AND t.parent_run IS NULL WHERE s.updated<?1 AND (?2 IS NULL OR s.workspace=?2){empty_filter} AND (?3 IS NULL OR instr(lower(s.workspace),lower(?3))>0 OR EXISTS(SELECT 1 FROM entries e WHERE e.thread=t.id AND instr(lower(e.text),lower(?3))>0){title_search}) ORDER BY s.updated DESC LIMIT ?4"))?;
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
        session.title = crate::kernel::titles::effective(db, &session.id, &session.thread)?.0;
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

pub(crate) fn search_content(
    db: &Connection,
    query: ContentSearchQuery,
) -> anyhow::Result<ContentSearchPage> {
    use crate::kernel::history::{boundary, Content};
    use crate::kernel::history_projection as projection;
    use std::collections::{HashMap, HashSet};

    let raw_query = query.query.trim().to_owned();
    if raw_query.is_empty() {
        return Ok(ContentSearchPage {
            query: raw_query,
            matches: Vec::new(),
            next_before_sequence: None,
            has_more: false,
        });
    }
    let terms: Vec<String> = raw_query
        .split_whitespace()
        .take(16)
        .map(str::to_lowercase)
        .collect();
    if terms.is_empty() {
        return Ok(ContentSearchPage {
            query: raw_query,
            matches: Vec::new(),
            next_before_sequence: None,
            has_more: false,
        });
    }
    let phrase = terms.join(" ");
    let limit = if query.limit == 0 {
        30
    } else {
        query.limit.clamp(1, 100)
    };
    let in_session = query.session.is_some() || query.thread.is_some();

    let mut matches: Vec<ContentSearchMatch> = Vec::new();
    let mut title_cache: HashMap<String, String> = HashMap::new();
    let has_titles = crate::kernel::titles::has_schema(db)?;

    // Phase 1: Stored session title matches (only on first page of cross-session searches;
    // untitled sessions derive fallback titles from their first prompt, which Phase 2 covers).
    if !in_session && query.before_sequence.is_none() && has_titles {
        let mut stmt = db.prepare(
            "SELECT s.id,t.id,t.name,s.workspace,s.updated_at,st.title
             FROM sessions s
             JOIN threads t ON t.session=s.id AND t.parent_run IS NULL
             JOIN session_titles st ON st.session=s.id
             WHERE (?1 IS NULL OR s.workspace=?1) AND trim(st.title)!=''
             ORDER BY s.updated_at DESC LIMIT 500",
        )?;
        let rows = stmt.query_map([query.workspace.as_deref()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let title_cap = (limit / 3).max(5).min(limit);
        for row in rows {
            if matches.len() >= title_cap {
                break;
            }
            let (sid, tid, tname, workspace, updated_at, title) = row?;
            title_cache.insert(sid.clone(), title.clone());
            if let Some(snippet) = extract_search_snippet(&title, &terms, &phrase) {
                matches.push(ContentSearchMatch {
                    session_id: SessionId(sid),
                    thread_id: ThreadId(tid),
                    thread_name: tname,
                    is_root_thread: true,
                    sequence: None,
                    kind: "title".to_owned(),
                    title,
                    workspace,
                    updated_at,
                    snippet,
                });
            }
        }
    }

    // Phase 2: Message / entry scan in newest-first order with fast SQLite pre-filtering.
    let first_ascii = terms
        .iter()
        .filter(|t| t.is_ascii() && !t.is_empty())
        .max_by_key(|t| t.len())
        .cloned();
    let kind_filter = if in_session {
        "e.kind IN ('submission','assistant','coordination','tool_call','tool_result','tool_error','notice','recovery')"
    } else {
        "e.kind IN ('submission','assistant','coordination')"
    };
    let ascii_prefilter = if first_ascii.is_some() {
        if in_session {
            " AND (instr(lower(e.text),?5)>0 OR instr(lower(COALESCE(o.name,'')),?5)>0 OR instr(lower(substr(COALESCE(o.input,''),1,4096)),?5)>0 OR (e.kind IN ('submission','assistant','coordination') AND length(e.text)>=2048))"
        } else {
            " AND (instr(lower(e.text),?5)>0 OR length(e.text)>=2048)"
        }
    } else {
        ""
    };
    let sql = format!(
        "SELECT e.seq,e.thread,e.kind,e.text,e.submission,COALESCE(sub.state,''),
                t.session,t.name,t.parent_run IS NULL,s.workspace,s.updated_at,
                e.operation,o.name,CASE WHEN o.input IS NOT NULL THEN substr(o.input,1,4096) END
         FROM entries e
         JOIN threads t ON t.id=e.thread
         JOIN sessions s ON s.id=t.session
         LEFT JOIN submissions sub ON sub.id=e.submission
         LEFT JOIN operations o ON o.id=e.operation
         WHERE e.seq<?1
           AND (?2 IS NULL OR s.workspace=?2)
           AND (?3 IS NULL OR s.id=?3)
           AND (?4 IS NULL OR e.thread=?4)
           AND {kind_filter}
           AND COALESCE(sub.state,'') NOT IN ('recalled','cancelled')
           AND COALESCE(o.name,'') NOT IN ('job_status','job_output','todo_write')
           {ascii_prefilter}
         ORDER BY e.seq DESC
         LIMIT 4001"
    );

    const MAX_FULL_READ_BYTES: usize = 4 * 1024 * 1024;
    let mut read_budget = MAX_FULL_READ_BYTES;
    let mut seen_submissions: HashSet<(String, String)> = HashSet::new();
    let mut seen_operations: HashSet<(String, String)> = HashSet::new();
    let mut last_scanned_seq: Option<i64> = None;
    let mut hit_row_cap = false;

    let mut stmt = db.prepare(&sql)?;
    let before_seq = query.before_sequence.unwrap_or(i64::MAX);
    let mut scanned = 0usize;

    let mut rows = if let Some(ref needle) = first_ascii {
        stmt.query(params![
            before_seq,
            query.workspace.as_deref(),
            query.session.as_ref().map(|s| s.0.as_str()),
            query.thread.as_ref().map(|t| t.0.as_str()),
            needle.as_str()
        ])?
    } else {
        stmt.query(params![
            before_seq,
            query.workspace.as_deref(),
            query.session.as_ref().map(|s| s.0.as_str()),
            query.thread.as_ref().map(|t| t.0.as_str()),
        ])?
    };

    while let Some(r) = rows.next()? {
        scanned += 1;
        if scanned > 4000 {
            hit_row_cap = true;
            break;
        }
        let seq: i64 = r.get(0)?;
        let thread_str: String = r.get(1)?;
        let kind: String = r.get(2)?;
        let preview_text: String = r.get(3)?;
        let submission_id: Option<String> = r.get(4)?;
        let _sub_state: String = r.get(5)?;
        let session_str: String = r.get(6)?;
        let thread_name: String = r.get(7)?;
        let is_root_thread: bool = r.get(8)?;
        let workspace: String = r.get(9)?;
        let updated_at: i64 = r.get(10)?;
        let op_id: Option<String> = r.get(11)?;
        let op_name: Option<String> = r.get(12)?;
        let op_input: Option<String> = r.get(13)?;

        if matches.len() >= limit {
            hit_row_cap = true;
            if last_scanned_seq.is_none() {
                last_scanned_seq = Some(seq.saturating_add(1));
            }
            break;
        }
        last_scanned_seq = Some(seq);

        // Deduplicate multiple rows for the same submission (e.g. pending + consumed).
        if let Some(ref sub_id) = submission_id {
            if !seen_submissions.insert((thread_str.clone(), sub_id.clone())) {
                continue;
            }
        }
        // Skip internal notices and hidden polling tools that never render in UI/TUI transcripts.
        if kind == "notice"
            && (preview_text.starts_with("Shell continues in background")
                || preview_text.contains(" is waiting for a running ")
                || preview_text.contains(" is waiting for an earlier tool call to finish."))
        {
            continue;
        }
        if matches!(
            op_name.as_deref(),
            Some("job_status" | "job_output" | "todo_write")
        ) {
            continue;
        }

        // Deduplicate paired tool_call / tool_result rows in in-session search.
        if matches!(kind.as_str(), "tool_call" | "tool_result" | "tool_error") {
            if let Some(ref oid) = op_id {
                if !seen_operations.insert((thread_str.clone(), oid.clone())) {
                    continue;
                }
            }
        }

        let thread_id = ThreadId(thread_str.clone());
        if kind == "coordination"
            && !projection::canonical(db, &thread_id, submission_id.as_deref())?
        {
            continue;
        }

        let mut snippet = extract_search_snippet(&preview_text, &terms, &phrase);
        if snippet.is_none() && (op_name.is_some() || op_input.is_some()) {
            let combined = format!(
                "{} {}",
                op_name.as_deref().unwrap_or(""),
                op_input.as_deref().unwrap_or("")
            );
            snippet = extract_search_snippet(&combined, &terms, &phrase);
        }
        if snippet.is_none()
            && matches!(kind.as_str(), "submission" | "assistant" | "coordination")
            && preview_text.len() >= 2048
            && read_budget > 16 * 1024
        {
            if let Some(projected) = projection::project(db, &thread_id, seq, &mut read_budget)? {
                if let Content::Text(full_text) = &projected.source.content {
                    snippet = extract_search_snippet(full_text, &terms, &phrase);
                }
            }
        }

        let Some(snippet) = snippet else {
            continue;
        };

        let title = if let Some(cached) = title_cache.get(&session_str) {
            cached.clone()
        } else {
            let sid = SessionId(session_str.clone());
            let root_tid: Option<String> = db
                .query_row(
                    "SELECT id FROM threads WHERE session=?1 AND parent_run IS NULL LIMIT 1",
                    [&session_str],
                    |row| row.get(0),
                )
                .optional()?;
            let resolved = match root_tid {
                Some(rt) => crate::kernel::titles::effective(db, &sid, &ThreadId(rt))?.0,
                None => String::new(),
            };
            title_cache.insert(session_str.clone(), resolved.clone());
            resolved
        };

        matches.push(ContentSearchMatch {
            session_id: SessionId(session_str),
            thread_id,
            thread_name,
            is_root_thread,
            sequence: Some(seq),
            kind,
            title,
            workspace,
            updated_at,
            snippet,
        });
    }

    let has_more = hit_row_cap && last_scanned_seq.is_some();
    let next_before_sequence = has_more.then_some(last_scanned_seq).flatten();

    fn extract_search_snippet(text: &str, terms: &[String], phrase: &str) -> Option<String> {
        let lower = text.to_lowercase();
        if !terms.iter().all(|term| lower.contains(term)) {
            return None;
        }
        let folded_at = lower
            .find(phrase)
            .or_else(|| terms.iter().filter_map(|t| lower.find(t)).min())
            .unwrap_or(0);
        let mut folded_pos = 0usize;
        let mut match_at = 0usize;
        for (orig, ch) in text.char_indices() {
            if folded_pos >= folded_at {
                match_at = orig;
                break;
            }
            folded_pos += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        }
        let start = boundary(text, match_at.saturating_sub(70));
        let end = boundary(text, (start + 220).min(text.len()));
        let core = text[start..end]
            .replace(['\r', '\n', '\t'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut out = String::new();
        if start > 0 {
            out.push('…');
        }
        out.push_str(&core);
        if end < text.len() {
            out.push('…');
        }
        Some(out)
    }

    Ok(ContentSearchPage {
        query: raw_query,
        matches,
        next_before_sequence,
        has_more,
    })
}

pub(crate) fn session(db: &Connection, id: &SessionId) -> anyhow::Result<SessionSnapshot> {
    let (thread,workspace,profile,profile_revision,epoch,policy,permissions,revision): (String,String,String,i64,i64,String,String,i64) = db.query_row("SELECT t.id,s.workspace,t.profile,t.profile_revision,c.epoch,s.policy,s.permissions,s.revision FROM sessions s JOIN threads t ON t.session=s.id AND t.parent_run IS NULL JOIN contexts c ON c.thread=t.id WHERE s.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?)))?;
    let thread = ThreadId(thread);
    let (title, title_revision) = crate::kernel::titles::effective(db, id, &thread)?;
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
    let mut snapshot = db.query_row("SELECT COUNT(*),COALESCE(SUM(u.compact),0),COALESCE(SUM(u.input),0),COALESCE(SUM(u.output),0),COALESCE(SUM(u.cache_write),0),COALESCE(SUM(u.cache_read),0) FROM usage u JOIN threads t ON t.id=u.thread WHERE (?1 IS NULL OR t.session=?1)",[session],|r|Ok(UsageSnapshot {requests:r.get(0)?,compaction_requests:r.get(1)?,usage:crate::types::Usage{input_tokens:r.get(2)?,output_tokens:r.get(3)?,cache_creation_input_tokens:r.get(4)?,cache_read_input_tokens:r.get(5)?}}))?;
    if crate::kernel::titles::has_schema(db)? {
        let extra = db.query_row(
            "SELECT COALESCE(SUM(dispatched),0),COALESCE(SUM(input_tokens),0),COALESCE(SUM(output_tokens),0),COALESCE(SUM(cache_write),0),COALESCE(SUM(cache_read),0) FROM session_titles WHERE (?1 IS NULL OR session=?1)",
            [session],
            |r| Ok(UsageSnapshot {
                requests: r.get(0)?,
                compaction_requests: 0,
                usage: crate::types::Usage {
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
        "SELECT COUNT(*) FROM entries e JOIN threads t ON t.id=e.thread WHERE t.session=?1 AND e.kind='recovery' AND (e.text LIKE 'Model request interrupted%' OR e.text LIKE 'Model rejected earlier thinking%')",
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

fn usage_at(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<crate::types::Usage> {
    Ok(crate::types::Usage {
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
                ..Default::default()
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
                ..Default::default()
            }),
        }
    }
    // Per-model & overall timing (avg TTFT, avg duration, P95, output tok/s)
    {
        #[derive(Default)]
        struct ModelTimingAcc {
            ttft_sum: u128,
            ttft_count: u64,
            dur_sum: u128,
            dur_count: u64,
            durations: Vec<u64>,
            stream_ms_sum: u128,
            stream_out_sum: u128,
        }
        let mut by_model: std::collections::HashMap<String, ModelTimingAcc> =
            std::collections::HashMap::new();
        let mut all_ttft_sum: u128 = 0;
        let mut all_ttft_count: u64 = 0;
        let mut all_dur_sum: u128 = 0;
        let mut all_dur_count: u64 = 0;
        let mut stmt = db.prepare(
            "SELECT u.model,
                    o.first_output_at - o.started_at,
                    o.finished_at - o.started_at,
                    o.finished_at - o.first_output_at,
                    u.output
             FROM usage u
             JOIN operations o ON o.id = u.operation
             WHERE (?1 IS NULL OR o.created_at >= ?1)
               AND o.state = 'done'
               AND o.started_at IS NOT NULL
               AND o.finished_at IS NOT NULL
               AND o.finished_at >= o.started_at",
        )?;
        for row in stmt.query_map([since], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, u64>(4)?,
            ))
        })? {
            let (model, ttft, dur, stream_ms, out_tokens) = row?;
            let dur_u = dur.max(0) as u64;
            let acc = by_model.entry(model).or_default();
            acc.dur_sum += u128::from(dur_u);
            acc.dur_count += 1;
            acc.durations.push(dur_u);
            all_dur_sum += u128::from(dur_u);
            all_dur_count += 1;
            if let Some(t) = ttft.filter(|&v| v >= 0) {
                let tu = t as u64;
                acc.ttft_sum += u128::from(tu);
                acc.ttft_count += 1;
                all_ttft_sum += u128::from(tu);
                all_ttft_count += 1;
            }
            if let Some(sm) = stream_ms.filter(|&v| v > 0) {
                if out_tokens > 0 {
                    acc.stream_ms_sum += sm as u128;
                    acc.stream_out_sum += u128::from(out_tokens);
                }
            }
        }
        if all_ttft_count > 0 {
            stats.avg_first_output_ms = Some((all_ttft_sum / u128::from(all_ttft_count)) as u64);
        }
        if all_dur_count > 0 {
            stats.avg_request_ms = Some((all_dur_sum / u128::from(all_dur_count)) as u64);
        }
        for entry in &mut stats.models {
            if let Some(acc) = by_model.get_mut(&entry.model) {
                if acc.ttft_count > 0 {
                    entry.avg_first_output_ms =
                        Some((acc.ttft_sum / u128::from(acc.ttft_count)) as u64);
                }
                if acc.dur_count > 0 {
                    entry.avg_duration_ms = Some((acc.dur_sum / u128::from(acc.dur_count)) as u64);
                    acc.durations.sort_unstable();
                    entry.p95_duration_ms = percentile_sorted(&acc.durations, 0.95);
                }
                if acc.stream_ms_sum >= 100 && acc.stream_out_sum > 0 {
                    entry.output_tokens_per_sec =
                        Some((acc.stream_out_sum as f64) / (acc.stream_ms_sum as f64 / 1000.0));
                }
            }
        }
    }
    let mut stmt = db.prepare(
        "SELECT name,
                COUNT(*),
                COALESCE(SUM(state IN ('failed','unknown')),0),
                COALESCE(SUM(CASE WHEN started_at IS NOT NULL AND finished_at IS NOT NULL AND finished_at >= started_at AND state != 'waiting' THEN finished_at - started_at ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN started_at IS NOT NULL AND finished_at IS NOT NULL AND finished_at >= started_at AND state != 'waiting' THEN 1 ELSE 0 END), 0)
         FROM operations
         WHERE kind='tool' AND name NOT IN ('job_status','job_output') AND (?1 IS NULL OR created_at>=?1)
         GROUP BY name ORDER BY 2 DESC",
    )?;
    stats.tools = stmt
        .query_map([since], |r| {
            let total_ms: i64 = r.get(3)?;
            let timed: u64 = r.get(4)?;
            let total_duration_ms = total_ms.max(0) as u64;
            Ok(ToolStats {
                name: r.get(0)?,
                calls: r.get(1)?,
                failed: r.get(2)?,
                avg_duration_ms: (timed > 0).then(|| total_duration_ms / timed),
                total_duration_ms,
                timed_calls: timed,
            })
        })?
        .collect::<Result<_, _>>()?;
    stats.tool_calls = stats.tools.iter().map(|tool| tool.calls).sum();
    {
        let total_tool_ms: u128 = stats
            .tools
            .iter()
            .map(|t| u128::from(t.total_duration_ms))
            .sum();
        let total_tool_timed: u64 = stats.tools.iter().map(|t| t.timed_calls).sum();
        if total_tool_timed > 0 {
            stats.avg_tool_ms = Some((total_tool_ms / u128::from(total_tool_timed)) as u64);
        }
    }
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
                avg_request_ms: None,
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut stmt = db.prepare(
        "SELECT s.workspace,
                COUNT(*),
                COALESCE(SUM(u.input+u.cache_read+u.cache_write),0),
                AVG(CASE WHEN o.state='done' AND o.started_at IS NOT NULL AND o.finished_at IS NOT NULL AND o.finished_at >= o.started_at THEN o.finished_at - o.started_at END)
         FROM usage u
         JOIN threads t ON t.id=u.thread JOIN sessions s ON s.id=t.session LEFT JOIN operations o ON o.id=u.operation
         WHERE ?1 IS NULL OR o.created_at>=?1 GROUP BY s.workspace",
    )?;
    for row in stmt.query_map([since], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, u64>(1)?,
            r.get::<_, u64>(2)?,
            r.get::<_, Option<f64>>(3)?,
        ))
    })? {
        let (workspace, requests, tokens, avg_ms) = row?;
        if let Some(project) = stats
            .projects
            .iter_mut()
            .find(|project| project.workspace == workspace)
        {
            project.requests = requests;
            project.tokens = tokens;
            project.avg_request_ms = avg_ms.filter(|v| *v >= 0.0).map(|v| v.round() as u64);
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
        session.title = crate::kernel::titles::effective(db, &session.id, &thread)?.0;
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
    let mut stmt = db.prepare(&format!(
        "SELECT {}/86400 AS day,
                u.model,
                COUNT(*) AS requests,
                COALESCE(SUM(u.input + u.output + u.cache_write + u.cache_read), 0) AS tokens
         FROM usage u
         JOIN operations o ON o.id = u.operation
         WHERE o.created_at IS NOT NULL
           AND (?1 IS NULL OR o.created_at >= ?1)
         GROUP BY day, u.model
         ORDER BY day ASC, requests DESC",
        local("o.created_at/1000")
    ))?;
    stats.model_activity = stmt
        .query_map([since], |r| {
            Ok(DailyModelActivity {
                day: r.get(0)?,
                model: r.get(1)?,
                requests: r.get(2)?,
                tokens: r.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(stats)
}

fn percentile_sorted(sorted: &[u64], p: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted.get(idx.min(sorted.len() - 1)).copied()
}

fn short_line(s: &str, max_chars: usize) -> String {
    let first = s
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut out: String = first.chars().take(max_chars).collect();
    if first.chars().count() > max_chars {
        out.push('…');
    }
    out
}

pub(crate) fn session_trace(
    db: &Connection,
    session: &SessionId,
    thread_override: Option<&ThreadId>,
) -> anyhow::Result<SessionTrace> {
    // Gather all threads belonging to this session with lightweight counts.
    let mut stmt = db.prepare(
        "SELECT t.id,
                t.name,
                t.parent_run IS NULL AS is_root,
                COALESCE(json_extract(t.profile, '$.model'), ''),
                (SELECT COUNT(*) FROM operations o WHERE o.thread = t.id AND o.kind = 'model' AND o.name IN ('model','compact')),
                (SELECT COUNT(*) FROM operations o WHERE o.thread = t.id AND o.kind = 'tool' AND o.name NOT IN ('job_status','job_output'))
         FROM threads t
         WHERE t.session = ?1
         ORDER BY is_root DESC, t.rowid ASC",
    )?;
    let threads: Vec<TraceThreadSummary> = stmt
        .query_map([session], |r| {
            Ok(TraceThreadSummary {
                id: ThreadId(r.get(0)?),
                name: r.get(1)?,
                is_root: r.get::<_, i64>(2)? != 0,
                model: r.get(3)?,
                requests: r.get(4)?,
                tool_calls: r.get(5)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let target = thread_override
        .and_then(|tid| threads.iter().find(|t| &t.id == tid))
        .or_else(|| threads.iter().find(|t| t.is_root))
        .or_else(|| threads.first())
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("session has no threads"))?;

    // Map runs -> submission prompt preview.
    let mut run_prompts: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    {
        let mut stmt = db.prepare(
            "SELECT COALESCE(run, owner_run), source, text
             FROM submissions
             WHERE thread = ?1 AND COALESCE(run, owner_run) IS NOT NULL
             ORDER BY rowid ASC",
        )?;
        for row in stmt.query_map([&target.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (run_id, source, text) = row?;
            let preview = short_line(&text, 120);
            if preview.is_empty() {
                continue;
            }
            // Prefer human/steering prompt over coordination if multiple exist for a run.
            if !run_prompts.contains_key(&run_id) || matches!(source.as_str(), "human" | "steering")
            {
                run_prompts.insert(run_id, preview);
            }
        }
    }

    // Map operation -> recovery / tool_error text for diagnostics.
    let mut op_errors: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut thread_retries: u64 = 0;
    {
        let mut stmt = db.prepare(
            "SELECT operation, kind, text
             FROM entries
             WHERE thread = ?1 AND kind IN ('recovery', 'tool_error') AND operation IS NOT NULL
             ORDER BY seq ASC",
        )?;
        for row in stmt.query_map([&target.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (op_id, kind, text) = row?;
            if kind == "recovery" {
                if text.starts_with("Model request interrupted")
                    || text.starts_with("Model rejected earlier thinking")
                {
                    thread_retries += 1;
                }
                op_errors.entry(op_id).or_insert(text);
            } else {
                op_errors
                    .entry(op_id)
                    .or_insert_with(|| short_line(&text, 200));
            }
        }
    }

    // Load runs ordered chronologically.
    struct RawRun {
        id: String,
        state: String,
        compact_only: bool,
        failure: Option<String>,
    }
    let runs: Vec<RawRun> = {
        let mut stmt = db.prepare(
            "SELECT id, state, compact_only, failure
             FROM runs
             WHERE thread = ?1
             ORDER BY ordinal ASC
             LIMIT 500",
        )?;
        let collected = stmt
            .query_map([&target.id], |r| {
                Ok(RawRun {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    compact_only: r.get::<_, i64>(2)? != 0,
                    failure: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        collected
    };

    // Load all model/compact/tool operations on this thread with optional usage.
    struct RawOp {
        id: String,
        run: String,
        name: String,
        kind: String,
        state: String,
        created_at: Option<i64>,
        started_at: Option<i64>,
        first_output_at: Option<i64>,
        finished_at: Option<i64>,
        input_json: String,
        presentation_json: Option<String>,
        usage_model: Option<String>,
        usage_compact: bool,
        input_tokens: u64,
        output_tokens: u64,
        cache_write_tokens: u64,
        cache_read_tokens: u64,
    }
    let mut ops_by_run: std::collections::HashMap<String, Vec<RawOp>> =
        std::collections::HashMap::new();
    {
        let mut stmt = db.prepare(
            "SELECT o.id, o.run, o.name, o.kind, o.state,
                    o.created_at, o.started_at, o.first_output_at, o.finished_at,
                    o.input, o.presentation,
                    u.model, COALESCE(u.compact, 0),
                    COALESCE(u.input, 0), COALESCE(u.output, 0),
                    COALESCE(u.cache_write, 0), COALESCE(u.cache_read, 0)
             FROM operations o
             LEFT JOIN usage u ON u.operation = o.id
             WHERE o.thread = ?1
               AND NOT (o.kind = 'tool' AND o.name IN ('job_status', 'job_output'))
               AND NOT (o.kind = 'model' AND o.name = 'context')
             ORDER BY COALESCE(o.created_at, o.started_at, 0) ASC, o.rowid ASC",
        )?;
        for row in stmt.query_map([&target.id], |r| {
            Ok(RawOp {
                id: r.get(0)?,
                run: r.get(1)?,
                name: r.get(2)?,
                kind: r.get(3)?,
                state: r.get(4)?,
                created_at: r.get(5)?,
                started_at: r.get(6)?,
                first_output_at: r.get(7)?,
                finished_at: r.get(8)?,
                input_json: r.get(9)?,
                presentation_json: r.get(10)?,
                usage_model: r.get(11)?,
                usage_compact: r.get::<_, i64>(12)? != 0,
                input_tokens: r.get(13)?,
                output_tokens: r.get(14)?,
                cache_write_tokens: r.get(15)?,
                cache_read_tokens: r.get(16)?,
            })
        })? {
            let op = row?;
            ops_by_run.entry(op.run.clone()).or_default().push(op);
        }
    }

    let mut trace = SessionTrace {
        session_id: session.clone(),
        thread_id: target.id.clone(),
        thread_name: target.name.clone(),
        is_root_thread: target.is_root,
        model: target.model.clone(),
        threads,
        retries: thread_retries,
        ..SessionTrace::default()
    };

    let mut ttft_samples: Vec<u64> = Vec::new();
    let mut req_samples: Vec<u64> = Vec::new();
    let mut req_seq: u32 = 0;

    for run in runs {
        let ops = ops_by_run.remove(&run.id).unwrap_or_default();
        let prompt = run_prompts.remove(&run.id).unwrap_or_else(|| {
            if run.compact_only {
                "Compaction".to_string()
            } else {
                String::new()
            }
        });
        if ops.is_empty() && prompt.is_empty() {
            continue;
        }
        let turn_index = (trace.turns.len() + 1) as u32;
        let turn_start = ops
            .iter()
            .filter_map(|o| o.created_at.or(o.started_at))
            .min()
            .unwrap_or(0);
        let turn_end = ops
            .iter()
            .filter_map(|o| o.finished_at.or(o.started_at).or(o.created_at))
            .max()
            .unwrap_or(turn_start);
        let mut turn_total_ms = (turn_end - turn_start).max(0) as u64;

        let mut turn_reqs: u64 = 0;
        let mut turn_tools: u64 = 0;
        let mut turn_retries: u64 = 0;
        let mut turn_errors: u64 = 0;
        let mut turn_input_total: u64 = 0;
        let mut turn_cache_read: u64 = 0;
        let mut turn_tokens: u64 = 0;
        let mut spans: Vec<TraceSpan> = Vec::with_capacity(ops.len());

        for op in ops {
            let input_val: serde_json::Value =
                serde_json::from_str(&op.input_json).unwrap_or(serde_json::Value::Null);
            let pres_val: serde_json::Value = op
                .presentation_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(serde_json::Value::Null);

            let op_start = op.created_at.or(op.started_at).unwrap_or(turn_start);
            let exec_start = op.started_at.unwrap_or(op_start);
            let op_end = op.finished_at.unwrap_or(exec_start);
            let offset_ms = (op_start - turn_start).max(0) as u64;
            let wait_ms = (exec_start - op_start).max(0) as u64;
            let exec_ms = (op_end - exec_start).max(0) as u64;
            let duration_ms = (op_end - op_start).max(exec_ms as i64).max(0) as u64;
            if offset_ms + duration_ms > turn_total_ms {
                turn_total_ms = offset_ms + duration_ms;
            }

            let is_model = op.kind == "model";
            let is_compact = is_model && (op.name == "compact" || op.usage_compact);
            let failed = matches!(op.state.as_str(), "failed" | "interrupted" | "unknown");
            let mut error = op_errors.get(&op.id).cloned();
            if error.is_none() && failed {
                error = pres_val
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .map(|s| short_line(s, 180))
                    .filter(|s| !s.is_empty())
                    .or_else(|| run.failure.as_deref().map(|s| short_line(s, 180)));
            }

            if is_model {
                req_seq += 1;
                turn_reqs += 1;
                trace.total_requests += 1;
                if is_compact {
                    trace.compactions += 1;
                }
                if failed {
                    trace.failed_requests += 1;
                    turn_errors += 1;
                    if error.as_deref().is_some_and(|e| {
                        e.starts_with("Model request interrupted")
                            || e.starts_with("Model rejected earlier thinking")
                    }) {
                        turn_retries += 1;
                    }
                }
                let model = op
                    .usage_model
                    .clone()
                    .or_else(|| {
                        input_val
                            .get("model")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| target.model.clone());
                if trace.model.is_empty() && !model.is_empty() {
                    trace.model = model.clone();
                }

                let ttft_ms = op
                    .started_at
                    .zip(op.first_output_at)
                    .map(|(s, f)| (f - s).max(0) as u64);
                let stream_ms = match (op.first_output_at, op.finished_at, op.started_at) {
                    (Some(f), Some(e), _) => (e - f).max(0) as u64,
                    (None, Some(e), Some(s)) => (e - s).max(0) as u64,
                    _ => 0,
                };
                if !failed && op.started_at.is_some() && op.finished_at.is_some() {
                    if let Some(t) = ttft_ms {
                        ttft_samples.push(t);
                        trace.ttft_ms_total += t;
                    }
                    trace.stream_ms_total += stream_ms;
                    req_samples.push(exec_ms);
                }
                trace.wait_ms_total += wait_ms;

                let total_in = op.input_tokens + op.cache_read_tokens + op.cache_write_tokens;
                let cache_hit_pct = if total_in > 0 {
                    Some((op.cache_read_tokens as f64 / total_in as f64) * 100.0)
                } else {
                    None
                };
                let tok_per_sec = if stream_ms >= 80 && op.output_tokens > 0 {
                    Some(op.output_tokens as f64 / (stream_ms as f64 / 1000.0))
                } else {
                    None
                };
                trace.usage.input_tokens += op.input_tokens;
                trace.usage.output_tokens += op.output_tokens;
                trace.usage.cache_creation_input_tokens += op.cache_write_tokens;
                trace.usage.cache_read_input_tokens += op.cache_read_tokens;

                turn_input_total += total_in;
                turn_cache_read += op.cache_read_tokens;
                turn_tokens += total_in + op.output_tokens;

                let est_in = input_val
                    .get("estimated_input_tokens")
                    .and_then(|v| v.as_u64());
                let meas_in = input_val
                    .get("measured_input_tokens")
                    .and_then(|v| v.as_u64());
                let manifest = input_val
                    .get("manifest")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| ArtifactId(s.to_string()));

                trace.requests.push(TraceRequestPoint {
                    index: req_seq,
                    turn_index,
                    operation_id: OperationId(op.id.clone()),
                    model: model.clone(),
                    is_compact,
                    failed,
                    ttft_ms: ttft_ms.unwrap_or(0),
                    stream_ms,
                    total_ms: exec_ms.max(duration_ms),
                    cache_hit_pct,
                    input_tokens: op.input_tokens,
                    cache_read_tokens: op.cache_read_tokens,
                    cache_write_tokens: op.cache_write_tokens,
                    output_tokens: op.output_tokens,
                    error: error.as_deref().map(|text| short_line(text, 200)),
                });

                spans.push(TraceSpan {
                    operation_id: OperationId(op.id),
                    kind: if is_compact { "compact" } else { "model" }.to_string(),
                    name: if is_compact { "compact" } else { "model" }.to_string(),
                    detail: model.clone(),
                    state: op.state,
                    failed,
                    offset_ms,
                    duration_ms: duration_ms.max(1),
                    ttft_ms,
                    wait_ms,
                    model: Some(model),
                    input_tokens: op.input_tokens,
                    cache_read_tokens: op.cache_read_tokens,
                    cache_write_tokens: op.cache_write_tokens,
                    output_tokens: op.output_tokens,
                    cache_hit_pct,
                    output_tokens_per_sec: tok_per_sec,
                    estimated_input_tokens: est_in,
                    measured_input_tokens: meas_in,
                    exit_code: None,
                    error,
                    manifest_artifact: manifest,
                });
            } else {
                turn_tools += 1;
                trace.total_tool_calls += 1;
                if failed {
                    trace.failed_tool_calls += 1;
                    turn_errors += 1;
                }
                if op.state != "waiting" {
                    trace.tool_exec_ms_total += exec_ms;
                }
                trace.wait_ms_total += wait_ms;

                let detail = [
                    "description",
                    "path",
                    "filePath",
                    "command",
                    "pattern",
                    "query",
                    "url",
                    "name",
                ]
                .iter()
                .find_map(|k| input_val.get(*k).and_then(|v| v.as_str()))
                .map(|s| short_line(s, 72))
                .unwrap_or_default();
                let exit_code = pres_val.get("exit_code").and_then(|v| v.as_i64());

                spans.push(TraceSpan {
                    operation_id: OperationId(op.id),
                    kind: "tool".to_string(),
                    name: op.name,
                    detail,
                    state: op.state,
                    failed,
                    offset_ms,
                    duration_ms: duration_ms.max(1),
                    ttft_ms: None,
                    wait_ms,
                    model: None,
                    input_tokens: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    output_tokens: 0,
                    cache_hit_pct: None,
                    output_tokens_per_sec: None,
                    estimated_input_tokens: None,
                    measured_input_tokens: None,
                    exit_code,
                    error,
                    manifest_artifact: None,
                });
            }
        }

        trace.total_wall_ms += turn_total_ms;
        let turn_cache_pct = if turn_input_total > 0 {
            Some((turn_cache_read as f64 / turn_input_total as f64) * 100.0)
        } else {
            None
        };

        trace.turns.push(TraceTurn {
            index: turn_index,
            run_id: run.id,
            prompt,
            state: run.state,
            started_at_ms: turn_start,
            total_ms: turn_total_ms,
            requests: turn_reqs,
            tool_calls: turn_tools,
            retries: turn_retries,
            errors: turn_errors,
            cache_hit_pct: turn_cache_pct,
            tokens: turn_tokens,
            spans,
        });
    }

    ttft_samples.sort_unstable();
    req_samples.sort_unstable();
    trace.p50_first_output_ms = percentile_sorted(&ttft_samples, 0.50);
    trace.p95_request_ms = percentile_sorted(&req_samples, 0.95);

    Ok(trace)
}

pub(crate) fn thread_details(
    db: &Connection,
    session: &SessionId,
) -> anyhow::Result<Vec<ThreadDetails>> {
    let mut stmt=db.prepare("WITH RECURSIVE family(id,depth) AS (SELECT id,0 FROM threads WHERE session=?1 AND parent_run IS NULL UNION ALL SELECT t.id,f.depth+1 FROM threads t JOIN runs r ON r.id=t.parent_run JOIN family f ON f.id=r.thread WHERE t.session=?1) SELECT t.id,t.rowid,f.depth FROM threads t JOIN family f ON f.id=t.id ORDER BY t.rowid DESC LIMIT 1000")?;
    let details = stmt
        .query_map([session], |r| {
            Ok(ThreadDetails {
                thread: ThreadId(r.get(0)?),
                launch_sequence: r.get(1)?,
                depth: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(details)
}

fn empty_session_predicate(session_expr: &str) -> String {
    format!(
        "NOT EXISTS(SELECT 1 FROM entries e JOIN threads t ON t.id=e.thread WHERE t.session={session_expr} AND e.kind IN ('submission','assistant')) \
         AND NOT EXISTS(SELECT 1 FROM submissions sub JOIN threads t ON t.id=sub.thread WHERE t.session={session_expr}) \
         AND NOT EXISTS(SELECT 1 FROM runs r JOIN threads t ON t.id=r.thread WHERE t.session={session_expr}) \
         AND NOT EXISTS(SELECT 1 FROM operations o JOIN threads t ON t.id=o.thread WHERE t.session={session_expr}) \
         AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.session={session_expr}) \
         AND NOT EXISTS(SELECT 1 FROM threads t WHERE t.session={session_expr} AND t.parent_run IS NOT NULL)"
    )
}

fn delete_empty_session_in_store(store: &mut Store, session: &SessionId) -> anyhow::Result<bool> {
    let tx = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let exists_and_empty: bool = tx.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM sessions s WHERE s.id=?1 AND {})",
            empty_session_predicate("s.id")
        ),
        [session],
        |r| r.get(0),
    )?;
    if !exists_and_empty {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM entries WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM working WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM model_context WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM compactions WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM todos WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM coordination WHERE source IN (SELECT id FROM threads WHERE session=?1) OR destination IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM agents WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM contexts WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute("DELETE FROM session_titles WHERE session=?1", [session])?;
    tx.execute(
        "DELETE FROM changes WHERE reference=?1 OR thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute("DELETE FROM session_owners WHERE session=?1", [session])?;
    tx.execute("DELETE FROM session_changes WHERE session=?1", [session])?;
    tx.execute("DELETE FROM threads WHERE session=?1", [session])?;
    let deleted = tx.execute("DELETE FROM sessions WHERE id=?1", [session])? > 0;
    tx.commit()?;
    Ok(deleted)
}

/// Deletes `session` from `database` if it has no messages, runs, submissions, operations,
/// jobs, or child threads and is not currently claimed by any live process.
pub fn delete_if_empty(database: &Path, session: &SessionId) -> anyhow::Result<bool> {
    if !database.is_file() {
        return Ok(false);
    }
    let path = crate::kernel::ownership::canonical_database_path(database)?;
    let Ok(claim) = crate::kernel::SessionClaim::acquire(&path, session.clone()) else {
        return Ok(false);
    };
    let mut store = Store::open(&path)?;
    let deleted = delete_empty_session_in_store(&mut store, session)?;
    drop(store);
    drop(claim);
    if deleted {
        let _ = std::fs::remove_file(crate::kernel::ownership::session_lock_path(&path, session));
    }
    Ok(deleted)
}

/// Deletes abandoned 0-message sessions from `database`, skipping any session in `exclude`
/// or currently claimed by a live process.
pub fn prune_empty_sessions(
    database: &Path,
    exclude: &std::collections::HashSet<String>,
) -> anyhow::Result<usize> {
    if !database.is_file() {
        return Ok(0);
    }
    let catalog = SessionCatalog::open(database)?;
    let candidates: Vec<SessionId> = {
        let mut stmt = catalog.store.db.prepare(&format!(
            "SELECT s.id FROM sessions s WHERE {}",
            empty_session_predicate("s.id")
        ))?;
        let rows = stmt.query_map([], |r| Ok(SessionId(r.get(0)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    drop(catalog);
    let mut pruned = 0usize;
    for session in candidates {
        if exclude.contains(&session.0) {
            continue;
        }
        if delete_if_empty(database, &session).unwrap_or(false) {
            pruned += 1;
        }
    }
    Ok(pruned)
}

fn collect_session_candidate_artifacts(
    db: &Connection,
    session: &SessionId,
) -> anyhow::Result<std::collections::HashSet<String>> {
    use crate::types::{ContentBlock, Message};
    use serde_json::Value;
    use std::collections::HashSet;

    let mut candidates = HashSet::new();
    let mut message_candidates = Vec::new();
    let mut manifest_candidates = Vec::new();
    let mut checkpoint_candidates = Vec::new();

    let queries: [(&str, bool, bool); 10] = [
        (
            "SELECT e.model FROM entries e JOIN threads t ON t.id=e.thread WHERE t.session=?1 AND e.model IS NOT NULL",
            true,
            false,
        ),
        (
            "SELECT e.result FROM entries e JOIN threads t ON t.id=e.thread WHERE t.session=?1 AND e.result IS NOT NULL",
            false,
            false,
        ),
        (
            "SELECT o.result FROM operations o JOIN threads t ON t.id=o.thread WHERE t.session=?1 AND o.result IS NOT NULL",
            false,
            false,
        ),
        (
            "SELECT o.display_result FROM operations o JOIN threads t ON t.id=o.thread WHERE t.session=?1 AND o.display_result IS NOT NULL",
            false,
            false,
        ),
        (
            "SELECT w.model FROM working w JOIN threads t ON t.id=w.thread WHERE t.session=?1 AND w.model IS NOT NULL",
            true,
            false,
        ),
        (
            "SELECT r.outcome FROM runs r JOIN threads t ON t.id=r.thread WHERE t.session=?1 AND r.outcome IS NOT NULL",
            false,
            false,
        ),
        (
            "SELECT a.outcome FROM agents a JOIN threads t ON t.id=a.thread WHERE t.session=?1 AND a.outcome IS NOT NULL",
            false,
            false,
        ),
        (
            "SELECT j.result FROM jobs j WHERE (j.session=?1 OR j.thread IN (SELECT id FROM threads WHERE session=?1)) AND j.result IS NOT NULL",
            false,
            false,
        ),
        (
            "SELECT c.manifest FROM checkpoints c JOIN threads t ON t.id=c.thread WHERE t.session=?1 AND c.manifest IS NOT NULL",
            false,
            true,
        ),
        (
            "SELECT CASE WHEN json_valid(o.input) THEN json_extract(o.input,'$.manifest') END FROM operations o JOIN threads t ON t.id=o.thread WHERE t.session=?1",
            false,
            false,
        ),
    ];
    for (idx, (sql, is_message, is_checkpoint)) in queries.iter().enumerate() {
        let mut stmt = db.prepare(sql)?;
        let rows = stmt.query_map([session], |r| r.get::<_, Option<String>>(0))?;
        for row in rows {
            if let Some(id) = row? {
                if id.is_empty() {
                    continue;
                }
                candidates.insert(id.clone());
                if *is_message {
                    message_candidates.push(id.clone());
                }
                if *is_checkpoint {
                    checkpoint_candidates.push(id.clone());
                }
                if idx == 9 {
                    manifest_candidates.push(id);
                }
            }
        }
    }

    {
        let mut stmt = db.prepare(
            "SELECT CASE WHEN o.prepared IS NOT NULL AND json_valid(o.prepared) THEN json_extract(o.prepared,'$.manifest') END
             FROM operations o JOIN threads t ON t.id=o.thread WHERE t.session=?1",
        )?;
        let rows = stmt.query_map([session], |r| r.get::<_, Option<String>>(0))?;
        for row in rows {
            if let Some(id) = row? {
                if !id.is_empty() {
                    candidates.insert(id.clone());
                    manifest_candidates.push(id);
                }
            }
        }
    }

    if crate::kernel::attachments::has_table(db)? {
        let mut stmt = db.prepare(
            "SELECT sa.artifact FROM submission_attachments sa
             JOIN submissions s ON s.id=sa.submission
             JOIN threads t ON t.id=s.thread
             WHERE t.session=?1",
        )?;
        let rows = stmt.query_map([session], |r| r.get::<_, String>(0))?;
        for row in rows {
            candidates.insert(row?);
        }
    }

    for id in checkpoint_candidates {
        if let Ok(raw) = full_artifact(db, &ArtifactId(id)) {
            if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) {
                for msg_id in ids {
                    candidates.insert(msg_id.clone());
                    message_candidates.push(msg_id);
                }
            }
        }
    }

    for id in manifest_candidates {
        if let Ok(raw) = full_artifact(db, &ArtifactId(id)) {
            if let Ok(compact) = serde_json::from_str::<CompactRequestManifest>(&raw) {
                if compact.format == COMPACT_MANIFEST_FORMAT {
                    candidates.insert(compact.system_artifact.0);
                    candidates.insert(compact.tools_artifact.0);
                    for msg_id in compact.message_artifacts {
                        candidates.insert(msg_id.0.clone());
                        message_candidates.push(msg_id.0);
                    }
                }
            }
        }
    }

    let mut visited = HashSet::new();
    while let Some(id) = message_candidates.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        let Ok(raw) = full_artifact(db, &ArtifactId(id)) else {
            continue;
        };
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(output) = val.get("output").and_then(|v| v.as_str()) {
                candidates.insert(output.to_owned());
            }
        }
        if let Ok(message) = serde_json::from_str::<Message>(&raw) {
            for block in message.content {
                if let ContentBlock::Image {
                    artifact: Some(art_id),
                    ..
                } = block
                {
                    candidates.insert(art_id);
                }
            }
        }
    }

    Ok(candidates)
}

fn delete_session_in_store(store: &mut Store, session: &SessionId) -> anyhow::Result<bool> {
    let tx = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
        [session],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(false);
    }

    let candidate_artifacts = collect_session_candidate_artifacts(&tx, session)?;
    let has_blobs = has_blobs_schema(&tx)?;

    tx.execute(
        "DELETE FROM job_spool WHERE job IN (SELECT id FROM jobs WHERE session=?1 OR thread IN (SELECT id FROM threads WHERE session=?1))",
        [session],
    )?;
    tx.execute(
        "DELETE FROM task_groups WHERE operation IN (SELECT id FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1)) OR job IN (SELECT id FROM jobs WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM jobs WHERE session=?1 OR thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM coordination WHERE source IN (SELECT id FROM threads WHERE session=?1) OR destination IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM agents WHERE thread IN (SELECT id FROM threads WHERE session=?1) OR operation IN (SELECT id FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1))",
        [session],
    )?;
    if crate::kernel::attachments::has_table(&tx)? {
        tx.execute(
            "DELETE FROM submission_attachments WHERE submission IN (SELECT id FROM submissions WHERE thread IN (SELECT id FROM threads WHERE session=?1))",
            [session],
        )?;
    }
    tx.execute(
        "DELETE FROM effect_claims WHERE session=?1 OR operation IN (SELECT id FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1))",
        [session],
    )?;
    tx.execute(
        "DELETE FROM decisions WHERE operation IN (SELECT id FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1))",
        [session],
    )?;
    tx.execute(
        "DELETE FROM human_controls WHERE operation IN (SELECT id FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1))",
        [session],
    )?;
    tx.execute(
        "DELETE FROM usage WHERE operation IN (SELECT id FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1)) OR thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM checkpoints WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM entries WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM working WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM operations WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM submissions WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM runs WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM model_context WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM compactions WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM todos WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute(
        "DELETE FROM contexts WHERE thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    if crate::kernel::titles::has_schema(&tx)? {
        tx.execute("DELETE FROM session_titles WHERE session=?1", [session])?;
    }
    tx.execute(
        "DELETE FROM changes WHERE reference=?1 OR thread IN (SELECT id FROM threads WHERE session=?1)",
        [session],
    )?;
    tx.execute("DELETE FROM session_owners WHERE session=?1", [session])?;
    tx.execute("DELETE FROM session_changes WHERE session=?1", [session])?;
    tx.execute("DELETE FROM threads WHERE session=?1", [session])?;
    let deleted = tx.execute("DELETE FROM sessions WHERE id=?1", [session])? > 0;

    if deleted && !candidate_artifacts.is_empty() {
        let live = crate::kernel::maintenance::collect_live_artifacts(&tx)?;
        let mut candidate_blobs = std::collections::HashSet::new();
        for id in candidate_artifacts {
            if live.contains(&id) {
                continue;
            }
            if has_blobs {
                if let Ok(Some(Some(hash))) = tx
                    .query_row("SELECT blob FROM artifacts WHERE id=?1", [&id], |r| {
                        r.get::<_, Option<String>>(0)
                    })
                    .optional()
                {
                    candidate_blobs.insert(hash);
                }
            }
            tx.execute("DELETE FROM chunks WHERE artifact=?1", [&id])?;
            tx.execute("DELETE FROM artifacts WHERE id=?1", [&id])?;
        }
        if has_blobs {
            for hash in candidate_blobs {
                let referenced: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifacts WHERE blob=?1)",
                    [&hash],
                    |r| r.get(0),
                )?;
                if !referenced {
                    tx.execute("DELETE FROM blob_chunks WHERE hash=?1", [&hash])?;
                    tx.execute("DELETE FROM blobs WHERE hash=?1", [&hash])?;
                }
            }
        }
    }

    tx.commit()?;
    Ok(deleted)
}

/// Permanently deletes `session` and all of its threads, runs, operations, jobs, and
/// unshared artifacts/blobs from `database`. Refuses to delete a session that is
/// currently claimed by a live process.
pub fn delete_session(database: &Path, session: &SessionId) -> anyhow::Result<bool> {
    if !database.is_file() {
        return Ok(false);
    }
    let path = crate::kernel::ownership::canonical_database_path(database)?;
    let claim = crate::kernel::SessionClaim::acquire(&path, session.clone()).map_err(|_| {
        anyhow::anyhow!(
            "session {} is currently open in another bob process; close it there before deleting",
            session.0
        )
    })?;
    let mut store = Store::open(&path)?;
    let deleted = delete_session_in_store(&mut store, session)?;
    drop(store);
    drop(claim);
    if deleted {
        let _ = std::fs::remove_file(crate::kernel::ownership::session_lock_path(&path, session));
    }
    Ok(deleted)
}

fn forked_title(base: &str) -> String {
    let trimmed = base.trim();
    if trimmed.is_empty() {
        "Untitled session (fork)".into()
    } else if trimmed.ends_with(" (fork)") {
        trimmed.to_owned()
    } else {
        format!("{trimmed} (fork)")
    }
}

fn remap_thread_ids(text: &str, thread_map: &std::collections::HashMap<String, String>) -> String {
    if thread_map.is_empty() || text.len() < 36 {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    for (old_id, new_id) in thread_map {
        if out.contains(old_id.as_str()) {
            out = out.replace(old_id.as_str(), new_id.as_str());
        }
    }
    out
}

fn fork_session_in_store(store: &mut Store, source: &SessionId) -> anyhow::Result<SessionSnapshot> {
    use std::collections::HashMap;

    let tx = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (workspace, policy, permissions): (String, String, String) = tx
        .query_row(
            "SELECT workspace,policy,permissions FROM sessions WHERE id=?1",
            [source],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("session {} not found", source.0))?;

    // Load the entire thread tree (root + all subagents and nested descendants) in creation order.
    let src_threads: Vec<(String, Option<String>)> = {
        let mut stmt =
            tx.prepare("SELECT id,parent_run FROM threads WHERE session=?1 ORDER BY rowid")?;
        let rows = stmt.query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let src_root = src_threads
        .iter()
        .find(|(_, parent_run)| parent_run.is_none())
        .map(|(id, _)| ThreadId(id.clone()))
        .ok_or_else(|| anyhow::anyhow!("root thread missing for session {}", source.0))?;

    let (src_title, _) = crate::kernel::titles::effective(&tx, source, &src_root)?;
    let new_title = forked_title(&src_title);

    let root_epoch: i64 = tx
        .query_row(
            "SELECT epoch FROM contexts WHERE thread=?1",
            [&src_root],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);

    // Pre-allocate fresh IDs for every thread and every run so `threads.parent_run`
    // and cross-thread coordination references remap cleanly.
    let mut thread_map: HashMap<String, String> = HashMap::with_capacity(src_threads.len());
    for (old_tid, _) in &src_threads {
        thread_map.insert(old_tid.clone(), ThreadId::new().0);
    }

    let src_runs: Vec<_> = {
        let mut stmt = tx.prepare(
            "SELECT r.id,r.thread,r.state,r.requests,r.retry_count,r.output_override,r.compact_only,r.epoch,r.failure,r.outcome
             FROM runs r JOIN threads t ON t.id=r.thread
             WHERE t.session=?1
             ORDER BY r.ordinal",
        )?;
        let rows = stmt.query_map([source], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let mut run_map: HashMap<String, String> = HashMap::with_capacity(src_runs.len());
    for (old_run_id, ..) in &src_runs {
        run_map.insert(old_run_id.clone(), RunId::new().0);
    }

    let new_session = SessionId::new();
    let new_root = ThreadId(thread_map[&src_root.0].clone());

    tx.execute(
        "INSERT INTO sessions(id,workspace,policy,revision,permissions) VALUES(?1,?2,?3,0,?4)",
        params![new_session, workspace, policy, permissions],
    )?;

    // Insert threads with parent_run = NULL first, then insert runs, then wire parent_run
    // so arbitrary nesting order never violates run foreign-key ordering.
    for (old_tid, _) in &src_threads {
        let new_tid = &thread_map[old_tid];
        tx.execute(
            "INSERT INTO threads(id,session,name,profile,cwd)
             SELECT ?1,?2,name,profile,cwd FROM threads WHERE id=?3",
            params![new_tid, new_session, old_tid],
        )?;
    }

    if crate::kernel::titles::has_schema(&tx)? {
        tx.execute(
            "INSERT INTO session_titles(session,thread,title,state,input,model,epoch,profile_revision,dispatched)
             VALUES(?1,?2,?3,'generated','','',?4,0,1)",
            params![new_session, new_root, new_title, root_epoch],
        )?;
    }

    // Clone runs across all threads (coercing any in-flight run to completed so the fork starts idle).
    for (
        old_id,
        old_thread,
        state,
        requests,
        retry_count,
        output_override,
        compact_only,
        epoch,
        failure,
        outcome,
    ) in src_runs
    {
        let Some(new_tid) = thread_map.get(&old_thread) else {
            continue;
        };
        let new_id = &run_map[&old_id];
        let clean_state = match state.as_str() {
            "completed" | "failed" | "cancelled" => state.as_str(),
            _ => "completed",
        };
        tx.execute(
            "INSERT INTO runs(id,thread,state,requests,retry_count,retry_at,output_override,compact_only,epoch,failure,outcome)
             VALUES(?1,?2,?3,?4,?5,0,?6,?7,?8,?9,?10)",
            params![
                new_id,
                new_tid,
                clean_state,
                requests,
                retry_count,
                output_override,
                compact_only,
                epoch,
                failure,
                outcome
            ],
        )?;
        tx.execute(
            "UPDATE runs SET epoch=?1 WHERE id=?2",
            params![epoch, new_id],
        )?;
    }

    for (old_tid, old_parent_run) in &src_threads {
        if let Some(new_parent_run) = old_parent_run
            .as_deref()
            .and_then(|run_id| run_map.get(run_id))
        {
            let new_tid = &thread_map[old_tid];
            tx.execute(
                "UPDATE threads SET parent_run=?1 WHERE id=?2",
                params![new_parent_run, new_tid],
            )?;
        }
    }

    // Clone submissions across all threads (terminal or referenced by entries/coordination).
    let mut sub_map: HashMap<String, String> = HashMap::new();
    let has_attachments = crate::kernel::attachments::has_table(&tx)?;
    {
        let mut stmt = tx.prepare(
            "SELECT s.id,s.thread,s.source,s.sender,s.text,s.state,s.run,s.owner_run
             FROM submissions s JOIN threads t ON t.id=s.thread
             WHERE t.session=?1
               AND (s.state IN ('settled','cancelled','recalled')
                    OR s.id IN (SELECT e.submission FROM entries e JOIN threads et ON et.id=e.thread WHERE et.session=?1 AND e.submission IS NOT NULL)
                    OR s.id IN (SELECT c.submission FROM coordination c JOIN threads ct ON ct.id=c.destination WHERE ct.session=?1 AND c.submission IS NOT NULL))
             ORDER BY s.rowid",
        )?;
        let rows: Vec<_> = stmt
            .query_map([source], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (old_id, old_thread, source_kind, sender, text, state, run, owner_run) in rows {
            let Some(new_tid) = thread_map.get(&old_thread) else {
                continue;
            };
            let new_id = CommandId::new().0;
            let clean_state = match state.as_str() {
                "settled" | "cancelled" | "recalled" => state.as_str(),
                _ => "settled",
            };
            let new_sender = sender.and_then(|s| thread_map.get(&s).cloned());
            let new_run = run.and_then(|r| run_map.get(&r).cloned());
            let new_owner_run = owner_run.and_then(|r| run_map.get(&r).cloned());
            let new_text = remap_thread_ids(&text, &thread_map);
            tx.execute(
                "INSERT INTO submissions(id,thread,source,sender,text,state,run,owner_run)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    new_id,
                    new_tid,
                    source_kind,
                    new_sender,
                    new_text,
                    clean_state,
                    new_run,
                    new_owner_run
                ],
            )?;
            if has_attachments {
                let mut att_stmt = tx.prepare(
                    "SELECT ordinal,artifact,media_type,filename,byte_length
                     FROM submission_attachments WHERE submission=?1 ORDER BY ordinal",
                )?;
                let atts: Vec<_> = att_stmt
                    .query_map([&old_id], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, i64>(4)?,
                        ))
                    })?
                    .collect::<Result<_, _>>()?;
                for (ordinal, artifact_id, media_type, filename, byte_length) in atts {
                    tx.execute(
                        "INSERT INTO submission_attachments(submission,ordinal,artifact,media_type,filename,byte_length)
                         VALUES(?1,?2,?3,?4,?5,?6)",
                        params![new_id, ordinal, artifact_id, media_type, filename, byte_length],
                    )?;
                }
            }
            sub_map.insert(old_id, new_id);
        }
    }

    // Clone operations across all threads (stripping prepared/live approvals and coercing
    // any non-terminal state to cancelled).
    let mut op_map: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT o.id,o.run,o.thread,o.name,o.kind,o.call_id,o.input,o.state,o.result,o.display_result,o.presentation,o.effect_write,o.epoch,o.profile_revision,o.created_at,o.started_at,o.first_output_at,o.finished_at
             FROM operations o JOIN threads t ON t.id=o.thread
             WHERE t.session=?1
             ORDER BY o.rowid",
        )?;
        let rows: Vec<_> = stmt
            .query_map([source], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, Option<i64>>(14)?,
                    r.get::<_, Option<i64>>(15)?,
                    r.get::<_, Option<i64>>(16)?,
                    r.get::<_, Option<i64>>(17)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (
            old_id,
            old_run,
            old_thread,
            name,
            kind,
            call_id,
            input,
            state,
            result,
            display_result,
            presentation,
            effect_write,
            epoch,
            profile_revision,
            created_at,
            started_at,
            first_output_at,
            finished_at,
        ) in rows
        {
            let (Some(new_run), Some(new_tid)) =
                (run_map.get(&old_run), thread_map.get(&old_thread))
            else {
                continue;
            };
            let new_id = OperationId::new().0;
            let clean_state = match state.as_str() {
                "done" | "failed" | "cancelled" | "interrupted" | "unknown" => state.as_str(),
                _ => "cancelled",
            };
            let remapped_input = remap_thread_ids(&input, &thread_map);
            tx.execute(
                "INSERT INTO operations(id,run,thread,name,kind,call_id,input,state,prepared,authorizations,policy_revision,result,display_result,presentation,effect_write,epoch,profile_revision)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,NULL,'[]',0,?9,?10,?11,?12,?13,?14)",
                params![
                    new_id,
                    new_run,
                    new_tid,
                    name,
                    kind,
                    call_id,
                    remapped_input,
                    clean_state,
                    result,
                    display_result,
                    presentation,
                    effect_write,
                    epoch,
                    profile_revision
                ],
            )?;
            tx.execute(
                "UPDATE operations SET epoch=?1,profile_revision=?2,created_at=?3,started_at=?4,first_output_at=?5,finished_at=?6 WHERE id=?7",
                params![
                    epoch,
                    profile_revision,
                    created_at,
                    started_at,
                    first_output_at,
                    finished_at,
                    new_id
                ],
            )?;
            op_map.insert(old_id, new_id);
        }
    }

    // Clone subagent metadata rows so every child thread appears in the Agents sidebar
    // with its role, outcome, and terminal state intact (never re-triggering active runs).
    {
        let mut stmt = tx.prepare(
            "SELECT a.thread,a.role,a.blocking,a.operation,a.outcome,a.state,a.output_schema,a.subagent_type,a.custom_agent,a.allowed_tools
             FROM agents a JOIN threads t ON t.id=a.thread
             WHERE t.session=?1",
        )?;
        let rows: Vec<_> = stmt
            .query_map([source], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (
            old_tid,
            role,
            blocking,
            operation,
            outcome,
            state,
            output_schema,
            subagent_type,
            custom_agent,
            allowed_tools,
        ) in rows
        {
            let Some(new_tid) = thread_map.get(&old_tid) else {
                continue;
            };
            let new_op = operation.and_then(|o| op_map.get(&o).cloned());
            let clean_state = match state.as_str() {
                "completed" | "failed" | "cancelled" | "unknown" => state.as_str(),
                _ => "cancelled",
            };
            tx.execute(
                "INSERT INTO agents(thread,role,blocking,operation,outcome,state,output_schema,reported,subagent_type,custom_agent,allowed_tools)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8,?9,?10)",
                params![
                    new_tid,
                    role,
                    blocking,
                    new_op,
                    outcome,
                    clean_state,
                    output_schema,
                    subagent_type,
                    custom_agent,
                    allowed_tools
                ],
            )?;
        }
    }

    // Clone inter-agent coordination rows (preserving coordination.id == submissions.id join).
    {
        let mut stmt = tx.prepare(
            "SELECT c.id,c.source,c.destination,c.submission,c.operation,c.kind,c.text
             FROM coordination c
             JOIN threads src ON src.id=c.source
             JOIN threads dst ON dst.id=c.destination
             WHERE src.session=?1 AND dst.session=?1
             ORDER BY c.rowid",
        )?;
        let rows: Vec<_> = stmt
            .query_map([source], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (old_id, old_src, old_dst, old_sub, old_op, kind, text) in rows {
            let (Some(new_src), Some(new_dst)) =
                (thread_map.get(&old_src), thread_map.get(&old_dst))
            else {
                continue;
            };
            let new_sub = old_sub.as_deref().and_then(|s| sub_map.get(s)).cloned();
            let new_op = old_op.as_deref().and_then(|o| op_map.get(o)).cloned();
            let new_id = sub_map
                .get(&old_id)
                .cloned()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let new_text = remap_thread_ids(&text, &thread_map);
            tx.execute(
                "INSERT INTO coordination(id,source,destination,submission,operation,kind,text)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![new_id, new_src, new_dst, new_sub, new_op, kind, new_text],
            )?;
        }
    }

    // Clone entries across all threads in sequence order, remapping embedded thread UUIDs
    // (such as "Started agent Foo (<uuid>)") so transcript links open the forked subagent.
    {
        let mut stmt = tx.prepare(
            "SELECT e.thread,e.kind,e.text,e.model,e.operation,e.submission,e.result,e.model_order,e.created_at
             FROM entries e JOIN threads t ON t.id=e.thread
             WHERE t.session=?1
             ORDER BY e.seq",
        )?;
        let rows: Vec<_> = stmt
            .query_map([source], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (
            old_thread,
            kind,
            text,
            model,
            operation,
            submission,
            result,
            model_order,
            created_at,
        ) in rows
        {
            let Some(new_tid) = thread_map.get(&old_thread) else {
                continue;
            };
            let new_op = operation.and_then(|o| op_map.get(&o).cloned());
            let new_sub = submission.and_then(|s| sub_map.get(&s).cloned());
            let new_text = remap_thread_ids(&text, &thread_map);
            tx.execute(
                "INSERT INTO entries(thread,kind,text,model,operation,submission,result,model_order)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    new_tid,
                    kind,
                    new_text,
                    model,
                    new_op,
                    new_sub,
                    result,
                    model_order
                ],
            )?;
            if let Some(ts) = created_at {
                let seq = tx.last_insert_rowid();
                tx.execute(
                    "UPDATE entries SET created_at=?1 WHERE seq=?2",
                    params![ts, seq],
                )?;
            }
        }
    }

    // Restore exact safe working context, contexts metadata, model_context, and todos per thread.
    for (old_tid, _) in &src_threads {
        let new_tid = &thread_map[old_tid];
        tx.execute("DELETE FROM working WHERE thread=?1", [new_tid])?;
        {
            let mut stmt =
                tx.prepare("SELECT model,tokens FROM working WHERE thread=?1 ORDER BY ordinal")?;
            let working_rows: Vec<(String, i64)> = stmt
                .query_map([old_tid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let mut decoded_messages = Vec::with_capacity(working_rows.len());
            for (model_id, _) in &working_rows {
                if let Ok(message) = load_message(&tx, &ArtifactId(model_id.clone())) {
                    decoded_messages.push(message);
                } else {
                    break;
                }
            }
            let keep_count = if decoded_messages.len() == working_rows.len() {
                crate::kernel::context::safe_boundaries(&decoded_messages)
                    .ok()
                    .and_then(|boundaries| boundaries.iter().rposition(|&safe| safe))
                    .unwrap_or(working_rows.len())
            } else {
                working_rows.len()
            };
            for (model_id, tokens) in working_rows.into_iter().take(keep_count) {
                tx.execute(
                    "INSERT INTO working(thread,model,tokens) VALUES(?1,?2,?3)",
                    params![new_tid, model_id, tokens],
                )?;
            }
        }

        let (src_epoch, src_revision, src_checkpoint): (i64, i64, Option<String>) = tx
            .query_row(
                "SELECT epoch,revision,checkpoint FROM contexts WHERE thread=?1",
                [old_tid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .unwrap_or((0, 0, None));
        let new_checkpoint = src_checkpoint.and_then(|op| op_map.get(&op).cloned());
        tx.execute(
            "UPDATE contexts SET epoch=?1,revision=?2,checkpoint=?3,compact_pending=0,newest_request='' WHERE thread=?4",
            params![src_epoch, src_revision, new_checkpoint, new_tid],
        )?;

        if let Some((system, epoch)) = tx
            .query_row(
                "SELECT system,epoch FROM model_context WHERE thread=?1",
                [old_tid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
        {
            tx.execute(
                "INSERT INTO model_context(thread,system,epoch,profile_revision) VALUES(?1,?2,?3,0)",
                params![new_tid, system, epoch],
            )?;
        }

        if let Some(items) = tx
            .query_row("SELECT items FROM todos WHERE thread=?1", [old_tid], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            tx.execute(
                "INSERT INTO todos(thread,items) VALUES(?1,?2)",
                params![new_tid, items],
            )?;
        }
    }

    tx.execute(
        "INSERT INTO changes(thread,kind,reference) VALUES(?1,'session_created',?2)",
        params![new_root, new_session],
    )?;

    tx.commit()?;
    session(&store.db, &new_session)
}

/// Forks `source` into a brand-new independent session containing the root thread's
/// transcript, working model context, profile, permissions, and todos. Safe to call even
/// while `source` is open in another process.
pub fn fork_session(database: &Path, source: &SessionId) -> anyhow::Result<SessionSnapshot> {
    let path = crate::kernel::ownership::canonical_database_path(database)?;
    ensure!(path.is_file(), "database does not exist");
    let mut store = Store::open(&path)?;
    fork_session_in_store(&mut store, source)
}

fn rename_session_in_store(
    store: &mut Store,
    session: &SessionId,
    title: &str,
) -> anyhow::Result<String> {
    let clean = crate::kernel::titles::sanitize_user_title(title)?;
    let tx = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let root: String = tx
        .query_row(
            "SELECT id FROM threads WHERE session=?1 AND parent_run IS NULL",
            [session],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("session {} not found", session.0))?;
    ensure!(
        crate::kernel::titles::has_schema(&tx)?,
        "database schema does not support session titles"
    );
    tx.execute(
        "INSERT INTO session_titles(session,thread,title,state,input,model,epoch,profile_revision,dispatched)
         VALUES(?1,?2,?3,'generated','','',0,0,1)
         ON CONFLICT(session) DO UPDATE SET title=excluded.title,state='generated',input='',dispatched=1",
        params![session, root, clean],
    )?;
    change(&tx, None, "session_metadata", &session.0)?;
    tx.commit()?;
    Ok(clean)
}

/// Renames `session` to `title` and marks its title as finalized so background auto-title
/// generation does not overwrite the user's choice. Safe while open in another process.
pub fn rename_session(database: &Path, session: &SessionId, title: &str) -> anyhow::Result<String> {
    let path = crate::kernel::ownership::canonical_database_path(database)?;
    ensure!(path.is_file(), "database does not exist");
    let mut store = Store::open(&path)?;
    rename_session_in_store(&mut store, session, title)
}

pub(crate) fn record_usage(
    db: &Connection,
    operation: &OperationId,
    usage: crate::types::Usage,
) -> anyhow::Result<()> {
    db.execute("INSERT INTO usage(operation,thread,model,compact,input,output,cache_write,cache_read) SELECT id,thread,COALESCE(json_extract(input,'$.model'),name),name='compact',?2,?3,?4,?5 FROM operations WHERE id=?1",params![operation,usage.input_tokens,usage.output_tokens,usage.cache_creation_input_tokens,usage.cache_read_input_tokens])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_content_and_transcript_around_cover_cross_session_and_window_jumps() {
        let (dir, mut store, s1, models) = crate::kernel::store::tests::fixture();
        let ws_alpha = dir.0.join("alpha");
        let ws_beta = dir.0.join("beta");
        std::fs::create_dir_all(&ws_alpha).unwrap();
        std::fs::create_dir_all(&ws_beta).unwrap();
        let ws_alpha_str = ws_alpha.to_string_lossy().into_owned();
        let ws_beta_str = ws_beta.to_string_lossy().into_owned();
        store
            .db
            .execute(
                "UPDATE sessions SET workspace=?1 WHERE id=?2",
                params![ws_alpha_str, s1.session],
            )
            .unwrap();
        let s2 = store
            .command(
                &Command::CreateSession {
                    id: CommandId::new(),
                    workspace: ws_beta_str.clone(),
                    profile: Profile {
                        model: models[0].id.clone(),
                        instructions: String::new(),
                        read_only: false,
                        max_requests: 32,
                        reasoning: crate::types::ReasoningEffort::Off,
                    },
                    policy: Policy::default(),
                },
                &models,
            )
            .unwrap();

        for i in 0..8 {
            store
                .command(
                    &Command::Submit {
                        id: CommandId::new(),
                        thread: s1.thread.clone(),
                        text: format!(
                            "alpha turn {i} {}",
                            if i == 3 { "needle_token_xyz" } else { "filler" }
                        ),
                    },
                    &models,
                )
                .unwrap();
        }
        store
            .command(
                &Command::Submit {
                    id: CommandId::new(),
                    thread: s2.thread.clone(),
                    text: "beta mentions needle_token_xyz and second_word".into(),
                },
                &models,
            )
            .unwrap();
        drop(store);

        let catalog = SessionCatalog::open(&dir.0.join("lab.db")).unwrap();
        let all = catalog
            .search_content(ContentSearchQuery {
                query: "needle_token_xyz".into(),
                limit: 20,
                ..Default::default()
            })
            .unwrap();
        let msg_hits: Vec<_> = all
            .matches
            .iter()
            .filter(|m| m.sequence.is_some())
            .collect();
        assert_eq!(msg_hits.len(), 2);
        // Newest-first: s2 comes before s1
        assert_eq!(msg_hits[0].session_id, s2.session);
        assert_eq!(msg_hits[1].session_id, s1.session);

        // Multi-term AND narrows to s2 only
        let and_res = catalog
            .search_content(ContentSearchQuery {
                query: "needle_token_xyz second_word".into(),
                limit: 20,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(and_res.matches.len(), 1);
        assert_eq!(and_res.matches[0].session_id, s2.session);

        // Workspace filter narrows to alpha only
        let ws_res = catalog
            .search_content(ContentSearchQuery {
                query: "needle_token_xyz".into(),
                workspace: Some(ws_alpha_str),
                limit: 20,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(ws_res.matches.len(), 1);
        let target_seq = ws_res.matches[0].sequence.unwrap();

        // transcript_around returns contiguous entries before, at, and after target_seq
        let around = catalog
            .transcript_around(Some(s1.thread.clone()), target_seq, 2, 2)
            .unwrap();
        let seqs: Vec<i64> = around.entries.iter().map(|e| e.sequence).collect();
        assert!(seqs.contains(&target_seq));
        assert!(seqs.iter().any(|&s| s < target_seq));
        assert!(seqs.iter().any(|&s| s > target_seq));
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn empty_sessions_can_be_excluded_deleted_and_pruned() {
        let (dir, mut store, s_with_msg, models) = crate::kernel::store::tests::fixture();
        let path = dir.0.join("lab.db");
        let empty1 = store
            .command(
                &Command::CreateSession {
                    id: CommandId::new(),
                    workspace: dir.0.to_string_lossy().into_owned(),
                    profile: Profile {
                        model: models[0].id.clone(),
                        instructions: String::new(),
                        read_only: false,
                        max_requests: 32,
                        reasoning: crate::types::ReasoningEffort::Off,
                    },
                    policy: Policy::default(),
                },
                &models,
            )
            .unwrap();
        let empty2 = store
            .command(
                &Command::CreateSession {
                    id: CommandId::new(),
                    workspace: dir.0.to_string_lossy().into_owned(),
                    profile: Profile {
                        model: models[0].id.clone(),
                        instructions: String::new(),
                        read_only: false,
                        max_requests: 32,
                        reasoning: crate::types::ReasoningEffort::Off,
                    },
                    policy: Policy::default(),
                },
                &models,
            )
            .unwrap();
        {
            let tx = store.db.transaction().unwrap();
            entry(
                &tx,
                &s_with_msg.thread,
                "submission",
                "hello world",
                EntryData::default(),
            )
            .unwrap();
            tx.commit().unwrap();
        }
        drop(store);

        let catalog = SessionCatalog::open(&path).unwrap();
        let all = catalog.sessions(SessionQuery::default()).unwrap();
        assert_eq!(all.sessions.len(), 3);
        let non_empty = catalog
            .sessions(SessionQuery {
                exclude_empty: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(non_empty.sessions.len(), 1);
        assert_eq!(non_empty.sessions[0].id, s_with_msg.session);
        drop(catalog);

        // Non-empty session is never deleted.
        assert!(!delete_if_empty(&path, &s_with_msg.session).unwrap());
        // A claimed empty session is skipped.
        let claim = crate::kernel::SessionClaim::acquire(&path, empty1.session.clone()).unwrap();
        assert!(!delete_if_empty(&path, &empty1.session).unwrap());
        // Pruning deletes only unclaimed, non-excluded empty sessions.
        let pruned = prune_empty_sessions(&path, &std::collections::HashSet::new()).unwrap();
        assert_eq!(pruned, 1);
        drop(claim);
        // Once released, empty1 can be deleted cleanly.
        assert!(delete_if_empty(&path, &empty1.session).unwrap());

        let catalog = SessionCatalog::open(&path).unwrap();
        let remaining = catalog.sessions(SessionQuery::default()).unwrap();
        assert_eq!(remaining.sessions.len(), 1);
        assert_eq!(remaining.sessions[0].id, s_with_msg.session);
        assert!(!remaining.sessions.iter().any(|s| s.id == empty2.session));
    }

    #[test]
    fn stats_durations_model_activity_and_session_trace() {
        let (_dir, store, snap, _models) = crate::kernel::store::tests::fixture();
        let db = &store.db;
        let tid = &snap.thread;
        let sid = &snap.session;

        // Insert a run, submission, model op with usage & timing, and a tool op with timing.
        db.execute(
            "INSERT INTO runs(ordinal,id,thread,state,requests) VALUES(1,'run-1',?1,'completed',1)",
            [tid],
        )
        .unwrap();
        db.execute(
            "INSERT INTO submissions(id,thread,source,text,state,run) VALUES('sub-1',?1,'human','Inspect stats telemetry','done','run-1')",
            [tid],
        )
        .unwrap();
        let now_ms: i64 = db
            .query_row("SELECT unixepoch()*1000", [], |r| r.get(0))
            .unwrap();
        db.execute(
            "INSERT INTO operations(id,run,thread,name,kind,input,state,created_at,started_at,first_output_at,finished_at)
             VALUES('op-m1','run-1',?1,'model','model','{\"model\":\"copilot:claude-opus-4.6\",\"estimated_input_tokens\":900,\"measured_input_tokens\":1000}','done',?2,?3,?4,?5)",
            params![tid, now_ms - 5000, now_ms - 4900, now_ms - 3900, now_ms - 1900],
        )
        .unwrap();
        db.execute(
            "INSERT INTO usage(operation,thread,model,compact,input,output,cache_write,cache_read)
             VALUES('op-m1',?1,'copilot:claude-opus-4.6',0,100,200,100,800)",
            [tid],
        )
        .unwrap();
        db.execute(
            "INSERT INTO operations(id,run,thread,name,kind,input,state,created_at,started_at,finished_at)
             VALUES('op-t1','run-1',?1,'read_file','tool','{\"path\":\"src/lib.rs\"}','done',?2,?3,?4)",
            params![tid, now_ms - 1800, now_ms - 1750, now_ms - 1500],
        )
        .unwrap();

        let st = stats(db, Some(30)).unwrap();
        assert_eq!(st.avg_first_output_ms, Some(1000));
        assert_eq!(st.avg_request_ms, Some(3000));
        assert_eq!(st.avg_tool_ms, Some(250));
        assert_eq!(st.model_activity.len(), 1);
        assert_eq!(st.model_activity[0].model, "copilot:claude-opus-4.6");
        assert_eq!(st.model_activity[0].requests, 1);
        assert_eq!(st.model_activity[0].tokens, 1200);
        let m = st
            .models
            .iter()
            .find(|m| m.model == "copilot:claude-opus-4.6")
            .unwrap();
        assert_eq!(m.avg_first_output_ms, Some(1000));
        assert_eq!(m.avg_duration_ms, Some(3000));
        assert_eq!(m.p95_duration_ms, Some(3000));
        assert!((m.output_tokens_per_sec.unwrap() - 100.0).abs() < 0.5);
        let t = st.tools.iter().find(|t| t.name == "read_file").unwrap();
        assert_eq!(t.avg_duration_ms, Some(250));
        assert_eq!(t.timed_calls, 1);

        let tr = session_trace(db, sid, None).unwrap();
        assert_eq!(tr.total_requests, 1);
        assert_eq!(tr.total_tool_calls, 1);
        assert_eq!(tr.p50_first_output_ms, Some(1000));
        assert_eq!(tr.p95_request_ms, Some(3000));
        assert_eq!(tr.ttft_ms_total, 1000);
        assert_eq!(tr.stream_ms_total, 2000);
        assert_eq!(tr.tool_exec_ms_total, 250);
        assert_eq!(tr.wait_ms_total, 150);
        assert_eq!(tr.requests.len(), 1);
        assert!((tr.requests[0].cache_hit_pct.unwrap() - 80.0).abs() < 0.1);
        assert_eq!(tr.turns.len(), 1);
        assert_eq!(tr.turns[0].prompt, "Inspect stats telemetry");
        assert_eq!(tr.turns[0].spans.len(), 2);
        assert_eq!(tr.turns[0].spans[0].kind, "model");
        assert_eq!(tr.turns[0].spans[0].measured_input_tokens, Some(1000));
        assert_eq!(tr.turns[0].spans[1].name, "read_file");
        assert_eq!(tr.turns[0].spans[1].detail, "src/lib.rs");
    }

    #[test]
    fn fork_session_and_delete_session_preserve_isolation_and_reclaim_orphans() {
        let (_dir, store, snap, _models) = crate::kernel::store::tests::fixture();
        let path = store.path.clone().unwrap();

        // Populate source session with a completed run, submission + image attachment, tool op,
        // entries, working context (including a trailing open ToolUse to verify boundary trimming),
        // todos, and title.
        let user_msg = crate::types::Message {
            role: crate::types::Role::User,
            content: vec![crate::types::ContentBlock::Text {
                text: "Design the 0.3.0 mission loop".into(),
            }],
        };
        let asst_msg = crate::types::Message {
            role: crate::types::Role::Assistant,
            content: vec![crate::types::ContentBlock::Text {
                text: "Here is the 5-stage deterministic mission loop.".into(),
            }],
        };
        let dangling_tool_use = crate::types::Message {
            role: crate::types::Role::Assistant,
            content: vec![crate::types::ContentBlock::ToolUse {
                id: "call_open_1".into(),
                name: "read_file".into(),
                input: serde_json::json!({"path": "README.md"}),
            }],
        };
        let user_art =
            artifact(&store.db, &encode(&ModelRecord::Message(user_msg)).unwrap()).unwrap();
        let asst_art =
            artifact(&store.db, &encode(&ModelRecord::Message(asst_msg)).unwrap()).unwrap();
        let dangling_art = artifact(
            &store.db,
            &encode(&ModelRecord::Message(dangling_tool_use)).unwrap(),
        )
        .unwrap();
        let tool_out_art = artifact(&store.db, "tool output body").unwrap();
        let att_art = artifact_bytes(&store.db, &[0x89, b'P', b'N', b'G']).unwrap();

        store
            .db
            .execute(
                "INSERT INTO session_titles(session,thread,title,state,input,model,epoch,profile_revision,dispatched)
                 VALUES(?1,?2,'Mission Loop Design','generated','','',0,0,1)",
                params![snap.session, snap.thread],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO runs(ordinal,id,thread,state,requests) VALUES(1,'run-src',?1,'active',1)",
                [&snap.thread],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO submissions(id,thread,source,text,state,run) VALUES('sub-src',?1,'human','Design the 0.3.0 mission loop','settled','run-src')",
                [&snap.thread],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO submission_attachments(submission,ordinal,artifact,media_type,filename,byte_length)
                 VALUES('sub-src',0,?1,'image/png','mockup.png',4)",
                [&att_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO operations(id,run,thread,name,kind,call_id,input,state,result)
                 VALUES('op-src','run-src',?1,'read_file','tool','c1','{\"path\":\"README.md\"}','done',?2)",
                params![snap.thread, tool_out_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO entries(thread,kind,text,model,submission) VALUES(?1,'submission','Design the 0.3.0 mission loop',?2,'sub-src')",
                params![snap.thread, user_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO entries(thread,kind,text,operation,result) VALUES(?1,'tool_result','read README.md','op-src',?2)",
                params![snap.thread, tool_out_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO entries(thread,kind,text,model) VALUES(?1,'assistant','Here is the 5-stage deterministic mission loop.',?2)",
                params![snap.thread, asst_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO working(thread,model,tokens) VALUES(?1,?2,25)",
                params![snap.thread, dangling_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO todos(thread,items) VALUES(?1,'[{\"content\":\"Ship 0.2.0\",\"status\":\"in_progress\"}]')",
                [&snap.thread],
            )
            .unwrap();

        // Add a child subagent thread with its own run, coordination, entries, and agent record.
        let child_tid = ThreadId::new();
        let child_outcome_art = artifact(&store.db, "Explorer report: architecture clean").unwrap();
        let child_profile: String = store
            .db
            .query_row(
                "SELECT profile FROM threads WHERE id=?1",
                [&snap.thread],
                |r| r.get(0),
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO threads(id,session,parent_run,name,profile,cwd) VALUES(?1,?2,'run-src','Audit auth flow',?3,'/work/audit')",
                params![child_tid, snap.session, child_profile],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO runs(ordinal,id,thread,state,requests) VALUES(2,'run-child',?1,'completed',1)",
                [&child_tid],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO agents(thread,role,blocking,operation,outcome,state,reported,subagent_type)
                 VALUES(?1,'explore',1,'op-src',?2,'completed',1,'explorer')",
                params![child_tid, child_outcome_art],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO submissions(id,thread,source,sender,text,state,run)
                 VALUES('sub-child',?1,'coordination',?2,'Inspect auth flow','settled','run-child')",
                params![child_tid, snap.thread],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO coordination(id,source,destination,submission,operation,kind,text)
                 VALUES('sub-child',?1,?2,'sub-child','op-src','message','Inspect auth flow')",
                params![snap.thread, child_tid],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO entries(thread,kind,text,submission) VALUES(?1,'coordination','Inspect auth flow','sub-child')",
                [&child_tid],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO entries(thread,kind,text) VALUES(?1,'agent_started',?2)",
                params![
                    snap.thread,
                    format!("Started agent Audit auth flow ({})", child_tid.0)
                ],
            )
            .unwrap();
        drop(store);

        // Fork works even while source is claimed by a live process!
        let src_claim = crate::kernel::SessionClaim::acquire(&path, snap.session.clone()).unwrap();
        let forked = fork_session(&path, &snap.session).unwrap();
        assert_ne!(forked.id, snap.session);
        assert_ne!(forked.thread, snap.thread);

        // Rename works on unclaimed & claimed sessions, sanitizes whitespace, and rejects blank titles.
        assert!(rename_session(&path, &forked.id, "   \n\t  ").is_err());
        let renamed = rename_session(&path, &forked.id, "  0.3.0   Missions\tPrototype ").unwrap();
        assert_eq!(renamed, "0.3.0 Missions Prototype");
        {
            let catalog = SessionCatalog::open(&path).unwrap();
            assert_eq!(
                catalog.session(forked.id.clone()).unwrap().title,
                "0.3.0 Missions Prototype"
            );
        }
        rename_session(&path, &forked.id, "Mission Loop Design (fork)").unwrap();
        let src_snap = {
            let catalog = SessionCatalog::open(&path).unwrap();
            catalog.session(snap.session.clone()).unwrap()
        };
        assert_eq!(forked.workspace, src_snap.workspace);

        // Refuses to delete a claimed session.
        assert!(delete_session(&path, &snap.session).is_err());

        // Inspect forked session: title has " (fork)", transcript has all 3 entries,
        // working context trimmed the dangling ToolUse down to the 2 safe messages,
        // and no active runs remain.
        {
            let catalog = SessionCatalog::open(&path).unwrap();
            let list = catalog.sessions(SessionQuery::default()).unwrap();
            assert_eq!(list.sessions.len(), 2);
            let fork_summary = list.sessions.iter().find(|s| s.id == forked.id).unwrap();
            assert_eq!(fork_summary.title, "Mission Loop Design (fork)");

            let view = catalog
                .transcript(Some(forked.thread.clone()), None, 50)
                .unwrap();
            assert_eq!(view.entries.len(), 4);
            assert_eq!(view.threads.len(), 2);
            let cloned_child = view
                .threads
                .iter()
                .find(|t| t.id != forked.thread)
                .expect("fork must include child subagent");
            assert_ne!(cloned_child.id, child_tid);
            assert_eq!(cloned_child.name, "Audit auth flow");
            assert_eq!(cloned_child.parent_thread.as_ref(), Some(&forked.thread));
            for (id, expected) in [
                (&forked.thread, None),
                (&cloned_child.id, Some("/work/audit")),
            ] {
                let cwd: Option<String> = catalog
                    .store
                    .db
                    .query_row("SELECT cwd FROM threads WHERE id=?1", [id], |r| r.get(0))
                    .unwrap();
                assert_eq!(cwd.as_deref(), expected);
            }
            // Root's agent_started notice must reference the cloned child UUID, not the original.
            assert!(
                view.entries[3].text.contains(&cloned_child.id.0),
                "expected remapped child UUID in {:?}",
                view.entries[3].text
            );
            let child_view = catalog
                .transcript(Some(cloned_child.id.clone()), None, 50)
                .unwrap();
            assert_eq!(child_view.entries.len(), 1);
            assert!(child_view.entries[0].parent_guidance);
            assert_eq!(
                child_view.entries[0].sender.as_ref().map(|s| &s.thread),
                Some(&forked.thread)
            );
            assert_eq!(view.entries[0].attachments.len(), 1);
            assert_eq!(
                view.entries[0].attachments[0].filename.as_deref(),
                Some("mockup.png")
            );
            let todos = crate::kernel::controls::snapshot(&catalog.store.db, &forked.thread)
                .unwrap()
                .todos;
            assert_eq!(todos.len(), 1);
            assert_eq!(todos[0].content, "Ship 0.2.0");

            let working_count: i64 = catalog
                .store
                .db
                .query_row(
                    "SELECT COUNT(*) FROM working WHERE thread=?1",
                    [&forked.thread],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(working_count, 2);

            let active_runs: i64 = catalog
                .store
                .db
                .query_row(
                    "SELECT COUNT(*) FROM runs WHERE thread=?1 AND state NOT IN ('completed','failed','cancelled')",
                    [&forked.thread],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(active_runs, 0);
        }

        // Release claim and delete the ORIGINAL session; the fork must remain 100% readable!
        drop(src_claim);
        assert!(delete_session(&path, &snap.session).unwrap());
        {
            let catalog = SessionCatalog::open(&path).unwrap();
            let list = catalog.sessions(SessionQuery::default()).unwrap();
            assert_eq!(list.sessions.len(), 1);
            assert_eq!(list.sessions[0].id, forked.id);

            let view = catalog
                .transcript(Some(forked.thread.clone()), None, 50)
                .unwrap();
            assert_eq!(view.entries.len(), 4);
            assert_eq!(view.threads.len(), 2);
            let cloned_child = view
                .threads
                .iter()
                .find(|t| t.id != forked.thread)
                .expect("cloned child must survive original deletion");
            let child_view = catalog
                .transcript(Some(cloned_child.id.clone()), None, 50)
                .unwrap();
            assert_eq!(child_view.entries.len(), 1);
            let tool_op = view.entries[1].operation.clone().unwrap();
            let out = catalog.tool_output(tool_op, 0, 1024).unwrap();
            assert_eq!(out.text, "tool output body");
            let att = catalog
                .attachment(view.entries[0].attachments[0].artifact.clone())
                .unwrap();
            assert_eq!(att.media_type, "image/png");

            // The dangling artifact only belonged to the deleted source, so it was pruned!
            let dangling_exists: bool = catalog
                .store
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifacts WHERE id=?1)",
                    [&dangling_art],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(!dangling_exists);
        }

        // Deleting the fork cleans up the remaining session and all its artifacts/blobs.
        assert!(delete_session(&path, &forked.id).unwrap());
        assert!(!delete_session(&path, &forked.id).unwrap());
        {
            let catalog = SessionCatalog::open(&path).unwrap();
            assert!(catalog
                .sessions(SessionQuery::default())
                .unwrap()
                .sessions
                .is_empty());
            let remaining_artifacts: i64 = catalog
                .store
                .db
                .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))
                .unwrap();
            assert_eq!(remaining_artifacts, 0);
        }
    }
}
