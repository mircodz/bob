use crate::kernel::contracts::*;
use crate::kernel::model::*;
use crate::kernel::store::*;
use crate::types::{ContentBlock, Message, Role, ToolSpec};
use anyhow::ensure;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn estimate_json<T: Serialize + ?Sized>(value: &T) -> anyhow::Result<usize> {
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.0.div_ceil(4))
}

pub(crate) fn estimate_overhead_tokens(system: &str, tools: &[&ToolSpec]) -> anyhow::Result<usize> {
    Ok(estimate_text(system) + estimate_json(tools)? + 16)
}

pub fn estimate_input_tokens(request: &RequestSpec) -> anyhow::Result<usize> {
    Ok(estimate_text(&request.system)
        + estimate_json(&request.tools)?
        + request.messages.iter().map(estimate_message).sum::<usize>()
        + 16)
}
pub fn request_budget(model: &ModelInfo, capabilities: &ModelCapabilities) -> ContextBudget {
    let output = capabilities
        .preferred_output_tokens
        .min(capabilities.max_output_tokens)
        .min((model.context_window / 4).max(1).min(u32::MAX as usize) as u32)
        .max(1);
    let input = input_limit(model, capabilities, output);
    ContextBudget {
        context_window: model.context_window,
        input_limit: input,
        output_reserve: output,
        ..Default::default()
    }
}
pub(crate) fn input_limit(model: &ModelInfo, caps: &ModelCapabilities, output: u32) -> usize {
    model
        .context_window
        .saturating_sub(output as usize + (model.context_window / 20).max(32))
        .min(caps.max_input_tokens.unwrap_or(usize::MAX))
}

fn last_measurement(db: &Connection, thread: &ThreadId) -> anyhow::Result<Option<(u64, usize)>> {
    Ok(db.query_row(
        "SELECT json_extract(o.input,'$.measured_input_tokens'),json_extract(o.input,'$.estimated_input_tokens') FROM operations o JOIN contexts c ON c.thread=o.thread JOIN threads t ON t.id=o.thread WHERE o.thread=?1 AND o.name='model' AND o.state='done' AND o.epoch=c.epoch AND json_extract(o.input,'$.model') IS json_extract(t.profile,'$.model') AND json_extract(o.input,'$.checkpoint') IS c.checkpoint AND json_extract(o.input,'$.measured_input_tokens') IS NOT NULL AND json_extract(o.input,'$.estimated_input_tokens') IS NOT NULL ORDER BY o.rowid DESC LIMIT 1",
        [thread],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
}

pub(crate) fn measured_input(
    db: &Connection,
    thread: &ThreadId,
    estimated: usize,
) -> anyhow::Result<Option<u64>> {
    // The context can shrink after the measurement when /unwind drops a turn.
    Ok(last_measurement(db, thread)?.map(|(measured, previous)| {
        if estimated >= previous {
            measured.saturating_add((estimated - previous) as u64)
        } else {
            measured.saturating_sub((previous - estimated) as u64)
        }
    }))
}

pub(crate) fn estimate_text(text: &str) -> usize {
    text.len().div_ceil(4)
}
pub(crate) fn estimate_message(message: &Message) -> usize {
    message
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => estimate_text(text),
            ContentBlock::Image { .. } => crate::kernel::attachments::IMAGE_TOKEN_ESTIMATE,
            ContentBlock::ToolUse { id, name, input } => {
                estimate_text(id) + estimate_text(name) + estimate_json(input).unwrap_or(0)
            }
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                ..
            } => estimate_text(tool_use_id) + estimate_text(&content.model_text()),
            ContentBlock::Thinking {
                thinking,
                signature,
            } => estimate_text(thinking) + estimate_text(signature),
            ContentBlock::RedactedThinking { data } => estimate_text(data),
            ContentBlock::ReasoningItem { item } => estimate_json(item).unwrap_or(0),
        })
        .sum::<usize>()
        + 4
}
#[cfg(test)]
pub(crate) fn working_ids(db: &Connection, thread: &ThreadId) -> anyhow::Result<Vec<ArtifactId>> {
    let mut stmt = db.prepare("SELECT model FROM working WHERE thread=?1 ORDER BY ordinal")?;
    let ids = stmt
        .query_map([thread], |r| Ok(ArtifactId(r.get(0)?)))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}
pub(crate) fn snapshot(
    db: &Connection,
    thread: &ThreadId,
    model: &ModelInfo,
    caps: &ModelCapabilities,
) -> anyhow::Result<ContextSnapshot> {
    snapshot_with_budget(db, thread, request_budget(model, caps))
}

pub(crate) fn snapshot_with_budget(
    db: &Connection,
    thread: &ThreadId,
    mut budget: ContextBudget,
) -> anyhow::Result<ContextSnapshot> {
    let (epoch,revision,profile_revision,checkpoint,pending):(i64,i64,i64,Option<String>,bool)=db.query_row("SELECT c.epoch,c.revision,t.profile_revision,c.checkpoint,c.compact_pending FROM contexts c JOIN threads t ON t.id=c.thread WHERE c.thread=?1",[thread],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    let (message_count, estimated): (usize, usize) = db.query_row(
        "SELECT COUNT(*),COALESCE(SUM(tokens),0) FROM working WHERE thread=?1",
        [thread],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    budget.estimated_input_tokens = estimated;
    budget.measured_input_tokens = last_measurement(db, thread)?.map(|(measured, _)| measured);
    let profile: Profile = decode(db.query_row(
        "SELECT profile FROM threads WHERE id=?1",
        [thread],
        |r| r.get(0),
    )?)?;
    Ok(ContextSnapshot {
        profile,
        thread: thread.clone(),
        epoch,
        revision,
        profile_revision,
        message_count,
        checkpoint: checkpoint.map(OperationId),
        compact_pending: pending,
        budget,
    })
}

pub(crate) fn thinking_prefix(spec: &RequestSpec) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &(&spec.system, &spec.tools))?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn bound_thinking(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::Thinking { signature, .. } => !signature.is_empty(),
        ContentBlock::RedactedThinking { .. } => true,
        _ => false,
    }
}

/// Only the uninterrupted same-model suffix is portable. Within it, signed
/// thinking also needs the original prefix and no intervening binding rejection.
/// Checkpoint copies have no matching operation result: their prefix changed.
#[derive(Default)]
pub(crate) struct HistoryProjection {
    compatible: HashMap<String, bool>,
    call_aliases: HashMap<String, String>,
}

impl HistoryProjection {
    pub(crate) fn new(
        db: &Connection,
        thread: &ThreadId,
        model: &str,
        prefix: &str,
    ) -> anyhow::Result<Self> {
        let mut stmt = db.prepare(
            "SELECT result, json_extract(input,'$.model') IS ?2,
                    json_extract(input,'$.thinking_prefix') IS ?3, state='failed',
                    json_extract(input,'$.replayed_thinking') IS 0
             FROM operations WHERE thread=?1 AND name='model' AND kind='model'
             AND (result IN (SELECT model FROM working WHERE thread=?1)
                  OR (state='failed' AND json_extract(input,'$.thinking_rejected')=1))
             ORDER BY rowid DESC",
        )?;
        let mut rows = stmt.query(params![thread, model, prefix])?;
        let mut history = Self::default();
        // Copilot Chat can immediately reject fresh signatures after a successful
        // retry. Limit suppression to that turn, not the whole conversation.
        let mut prefix_matches = !model.starts_with("copilot:claude-")
            || !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM operations o JOIN runs r ON r.id=o.run
                 WHERE o.thread=?1 AND o.name='model' AND o.kind='model' AND o.state='failed'
                 AND r.state='active' AND r.epoch=o.epoch
                 AND json_extract(o.input,'$.model')=?2 AND json_extract(o.input,'$.thinking_rejected')=1)",
                params![thread, model],
                |r| r.get::<_, bool>(0),
            )?;
        while let Some(row) = rows.next()? {
            if row.get::<_, bool>(3)? {
                prefix_matches = false;
                continue;
            }
            if !row.get::<_, bool>(1)? {
                break;
            }
            prefix_matches &= row.get::<_, bool>(2)?;
            history.compatible.insert(row.get(0)?, prefix_matches);
            // Never reinsert older blocks ahead of a response created without them.
            prefix_matches &= !row.get::<_, bool>(4)?;
        }
        Ok(history)
    }

    /// Returns whether the original artifact still exactly represents the request message.
    pub(crate) fn project(&mut self, source: &ArtifactId, message: &mut Message) -> bool {
        let same_model = self.compatible.get(&source.0).copied();
        let before = message.content.len();
        if message.role == Role::Assistant && same_model != Some(true) {
            message.content.retain(|block| match block {
                ContentBlock::Thinking { .. }
                | ContentBlock::RedactedThinking { .. }
                | ContentBlock::ReasoningItem { .. } => {
                    same_model.is_some() && !bound_thinking(block)
                }
                ContentBlock::Text { text } => !text.trim().is_empty(),
                _ => true,
            });
        }
        let mut unchanged = before == message.content.len();
        for block in &mut message.content {
            match block {
                // Only replace foreign IDs outside the portable wire format. Bind the
                // result to the same alias without changing the persisted exchange.
                ContentBlock::ToolUse { id, .. }
                    if same_model.is_none()
                        && (id.is_empty()
                            || id.len() > 64
                            || !id
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))) =>
                {
                    use sha2::{Digest, Sha256};
                    let hash = format!("{:x}", Sha256::digest(id.as_bytes()));
                    let alias = format!("call_{}", &hash[..32]);
                    self.call_aliases.insert(id.clone(), alias.clone());
                    *id = alias;
                    unchanged = false;
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    if let Some(alias) = self.call_aliases.remove(tool_use_id) {
                        *tool_use_id = alias;
                        unchanged = false;
                    }
                }
                _ => {}
            }
        }
        unchanged
    }
}

pub(crate) fn safe_boundaries(messages: &[Message]) -> anyhow::Result<Vec<bool>> {
    let mut open = HashSet::new();
    let mut boundaries = vec![true];
    for message in messages {
        for block in &message.content {
            match block {
                ContentBlock::ToolUse { id, .. } => {
                    ensure!(
                        open.insert(id.clone()),
                        "duplicate tool call in working context"
                    );
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    ensure!(
                        open.remove(tool_use_id),
                        "orphan tool result in working context"
                    );
                }
                _ => {}
            }
        }
        boundaries.push(open.is_empty());
    }
    Ok(boundaries)
}
pub(crate) fn checkpoint(
    db: &Connection,
    thread: &ThreadId,
    operation: &OperationId,
    epoch: i64,
    revision: i64,
    messages: &[Message],
) -> anyhow::Result<()> {
    ensure!(db.execute("UPDATE contexts SET revision=revision+1,checkpoint=?1,compact_pending=0 WHERE thread=?2 AND epoch=?3 AND revision=?4",params![operation,thread,epoch,revision])?==1,"compaction snapshot is stale");
    let mut ids = Vec::new();
    for message in messages {
        ids.push(artifact(
            db,
            &encode(&ModelRecord::Message(message.clone()))?,
        )?);
    }
    let manifest = artifact(db, &encode(&ids)?)?;
    db.execute(
        "INSERT INTO checkpoints(operation,thread,epoch,revision,manifest) VALUES(?1,?2,?3,?4,?5)",
        params![operation, thread, epoch, revision + 1, manifest],
    )?;
    db.execute("DELETE FROM working WHERE thread=?1", [thread])?;
    for (id, message) in ids.into_iter().zip(messages) {
        db.execute(
            "INSERT INTO working(thread,model,tokens) VALUES(?1,?2,?3)",
            params![thread, id, estimate_message(message)],
        )?;
    }
    Ok(())
}
