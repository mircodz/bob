use crate::kernel::model::{
    ArtifactId, CompactRequestManifest, RequestSpec, COMPACT_MANIFEST_FORMAT,
};
use crate::kernel::store::{artifact, encode, full_artifact, full_artifact_bytes, store_blob};
use crate::types::{ContentBlock, Message};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::Value;
use std::collections::HashSet;

const MANIFEST_BATCH: usize = 200;
const MIGRATE_BATCH: usize = 250;
const DELETE_BATCH: usize = 500;

/// One-time transparent schema v16 migration executed by `Store::open_once` while
/// holding the exclusive database compatibility lock:
/// 1. Rewrites legacy full `RequestSpec` manifests into `CompactRequestManifest` v2.
/// 2. Clears settled `operations.prepared` payloads (preserving live/pending ops).
/// 3. Prunes unreferenced orphan artifacts.
/// 4. Migrates remaining live legacy `chunks` into deduplicated deflate `blobs`.
/// 5. Prunes any orphan `blobs`.
/// 6. Enables `auto_vacuum=INCREMENTAL` and runs `VACUUM` to reclaim disk space.
pub(crate) fn migrate_to_compact_storage(db: &mut Connection) -> anyhow::Result<()> {
    // Checkpoint WAL and temporarily switch to DELETE journal so pruning multi-GB
    // legacy chunks does not create a multi-GB WAL file during the one-time upgrade.
    let _ = db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    db.execute_batch("PRAGMA journal_mode=DELETE;")?;

    let result = migrate_locked(db);

    // Always restore WAL mode before releasing the exclusive lock.
    let restore = db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_checkpoint(TRUNCATE);");

    result?;
    restore?;
    Ok(())
}

fn migrate_locked(db: &mut Connection) -> anyhow::Result<()> {
    let mut changed = false;

    // 1. Rewrite legacy full RequestSpec manifests into CompactRequestManifest v2.
    let model_ops: Vec<(String, String)> = {
        let mut stmt = db.prepare(
            "SELECT id, json_extract(input, '$.manifest')
             FROM operations
             WHERE kind = 'model'
               AND json_valid(input)
               AND json_extract(input, '$.manifest') IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };

    let mut pending_rewrites = Vec::new();
    for (op_id, manifest_id) in model_ops {
        let aid = ArtifactId(manifest_id);
        let Ok(raw) = full_artifact(db, &aid) else {
            continue;
        };
        if let Ok(existing) = serde_json::from_str::<CompactRequestManifest>(&raw) {
            if existing.format == COMPACT_MANIFEST_FORMAT {
                continue;
            }
        }
        let Ok(spec) = serde_json::from_str::<RequestSpec>(&raw) else {
            continue;
        };
        pending_rewrites.push((op_id, spec));
        if pending_rewrites.len() >= MANIFEST_BATCH {
            rewrite_manifest_batch(db, &mut pending_rewrites)?;
            changed = true;
        }
    }
    if !pending_rewrites.is_empty() {
        rewrite_manifest_batch(db, &mut pending_rewrites)?;
        changed = true;
    }

    // 2. Clear dead operations.prepared payloads on terminal operations.
    {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cleared = tx.execute(
            "UPDATE operations
             SET prepared = NULL
             WHERE prepared IS NOT NULL
               AND state IN ('done','failed','cancelled','resolved','interrupted','unknown')
               AND id NOT IN (SELECT operation FROM jobs WHERE operation IS NOT NULL AND state IN ('queued','running','stopping'))",
            [],
        )?;
        tx.commit()?;
        if cleared > 0 {
            changed = true;
        }
    }

    // 3. Garbage-collect unreferenced artifacts BEFORE migrating legacy chunks so we do not
    // waste time hashing/compressing deleted legacy request manifests.
    let live_artifacts = collect_live_artifacts(db)?;
    let orphan_artifacts: Vec<String> = {
        let mut stmt = db.prepare("SELECT id FROM artifacts")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let id = row?;
            if !live_artifacts.contains(&id) {
                out.push(id);
            }
        }
        out
    };
    if !orphan_artifacts.is_empty() {
        for batch in orphan_artifacts.chunks(DELETE_BATCH) {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for id in batch {
                tx.execute("DELETE FROM chunks WHERE artifact=?1", [id])?;
                tx.execute("DELETE FROM artifacts WHERE id=?1", [id])?;
            }
            tx.commit()?;
        }
        changed = true;
    }

    // 4. Migrate remaining live legacy chunks into deduplicated, deflate-compressed blobs.
    let legacy_ids: Vec<String> = {
        let mut stmt = db.prepare("SELECT id FROM artifacts WHERE blob IS NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };
    if !legacy_ids.is_empty() {
        for batch in legacy_ids.chunks(MIGRATE_BATCH) {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for id in batch {
                let aid = ArtifactId(id.clone());
                let bytes = full_artifact_bytes(&tx, &aid)?;
                let hash = store_blob(&tx, &bytes)?;
                tx.execute(
                    "UPDATE artifacts SET blob=?1 WHERE id=?2",
                    params![hash, id],
                )?;
                tx.execute("DELETE FROM chunks WHERE artifact=?1", [id])?;
            }
            tx.commit()?;
        }
        changed = true;
    }

    // 5. Prune any unreferenced blobs.
    let orphan_blobs: Vec<String> = {
        let mut stmt = db.prepare(
            "SELECT b.hash FROM blobs b
             WHERE NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.blob = b.hash)",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };
    if !orphan_blobs.is_empty() {
        for batch in orphan_blobs.chunks(DELETE_BATCH) {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for hash in batch {
                tx.execute("DELETE FROM blob_chunks WHERE hash=?1", [hash])?;
                tx.execute("DELETE FROM blobs WHERE hash=?1", [hash])?;
            }
            tx.commit()?;
        }
        changed = true;
    }

    // 6. Enable incremental auto_vacuum and run VACUUM when needed to reclaim freed pages.
    let auto_vacuum: i64 = db.query_row("PRAGMA auto_vacuum", [], |r| r.get(0))?;
    let freelist_count: i64 = db.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
    if changed || auto_vacuum != 2 || freelist_count > 0 {
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;")?;
    }
    Ok(())
}

fn rewrite_manifest_batch(
    db: &mut Connection,
    batch: &mut Vec<(String, RequestSpec)>,
) -> anyhow::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (op_id, spec) in batch.drain(..) {
        let system_artifact = artifact(&tx, &spec.system)?;
        let tools_artifact = artifact(&tx, &encode(&spec.tools)?)?;
        let compact = CompactRequestManifest {
            format: COMPACT_MANIFEST_FORMAT,
            model: spec.model.clone(),
            workspace: spec.workspace.clone(),
            system_artifact,
            system_bytes: spec.system.len(),
            tools_artifact,
            tools_count: spec.tools.len(),
            tool_names: spec.tools.iter().map(|t| t.name.clone()).collect(),
            message_artifacts: Vec::new(),
            messages_count: spec.messages.len(),
            reasoning: spec.reasoning,
            max_tokens: spec.max_tokens,
        };
        let encoded = encode(&compact)?;
        let new_manifest = artifact(&tx, &encoded)?;
        tx.execute(
            "UPDATE operations
             SET input = json_set(input, '$.manifest', ?1, '$.context_window', ?2, '$.max_tokens', ?3)
             WHERE id = ?4",
            params![
                new_manifest.0,
                spec.model.context_window as i64,
                spec.max_tokens as i64,
                op_id
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Computes the transitive closure of every live `artifacts.id` referenced by any
/// foreign-key column or JSON-embedded artifact pointer across the database.
pub(crate) fn collect_live_artifacts(db: &Connection) -> anyhow::Result<HashSet<String>> {
    let mut live = HashSet::new();
    let mut message_candidates = Vec::new();
    let mut manifest_candidates = Vec::new();
    let mut checkpoint_candidates = Vec::new();

    // Direct FK columns (all 12 artifact-referencing FK columns in schema v15).
    let fk_queries = [
        ("SELECT model FROM entries WHERE model IS NOT NULL", true),
        ("SELECT result FROM entries WHERE result IS NOT NULL", false),
        (
            "SELECT result FROM operations WHERE result IS NOT NULL",
            false,
        ),
        (
            "SELECT display_result FROM operations WHERE display_result IS NOT NULL",
            false,
        ),
        ("SELECT model FROM working WHERE model IS NOT NULL", true),
        ("SELECT outcome FROM runs WHERE outcome IS NOT NULL", false),
        (
            "SELECT outcome FROM agents WHERE outcome IS NOT NULL",
            false,
        ),
        ("SELECT result FROM jobs WHERE result IS NOT NULL", false),
        ("SELECT source FROM assistant_visible_text", false),
        ("SELECT artifact FROM assistant_visible_text", false),
        ("SELECT artifact FROM submission_attachments", false),
    ];
    for (sql, is_message) in fk_queries {
        let mut stmt = db.prepare(sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let id = row?;
            live.insert(id.clone());
            if is_message {
                message_candidates.push(id);
            }
        }
    }

    // Checkpoints manifest FK + nested list of checkpointed message artifact IDs.
    {
        let mut stmt = db.prepare("SELECT manifest FROM checkpoints WHERE manifest IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let id = row?;
            live.insert(id.clone());
            checkpoint_candidates.push(id);
        }
    }

    // JSON-embedded operation manifests (`input.manifest` and any non-null `prepared.manifest`).
    {
        let mut stmt = db.prepare(
            "SELECT CASE WHEN json_valid(input) THEN json_extract(input, '$.manifest') END,
                    CASE WHEN prepared IS NOT NULL AND json_valid(prepared) THEN json_extract(prepared, '$.manifest') END
             FROM operations",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })?;
        for row in rows {
            let (in_m, prep_m) = row?;
            for id in [in_m, prep_m].into_iter().flatten() {
                if !id.is_empty() {
                    live.insert(id.clone());
                    manifest_candidates.push(id);
                }
            }
        }
    }

    // Expand checkpoint manifests -> checkpointed message artifacts.
    for id in checkpoint_candidates {
        if let Ok(raw) = full_artifact(db, &ArtifactId(id)) {
            if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) {
                for msg_id in ids {
                    live.insert(msg_id.clone());
                    message_candidates.push(msg_id);
                }
            }
        }
    }

    // Expand compact request manifests -> system_artifact, tools_artifact, message_artifacts.
    for id in manifest_candidates {
        if let Ok(raw) = full_artifact(db, &ArtifactId(id)) {
            if let Ok(compact) = serde_json::from_str::<CompactRequestManifest>(&raw) {
                if compact.format == COMPACT_MANIFEST_FORMAT {
                    live.insert(compact.system_artifact.0);
                    live.insert(compact.tools_artifact.0);
                    for msg_id in compact.message_artifacts {
                        live.insert(msg_id.0.clone());
                        message_candidates.push(msg_id.0);
                    }
                }
            }
        }
    }

    // Expand message/ModelRecord artifacts -> ToolResult.output and Image.artifact references.
    let mut visited_messages = HashSet::new();
    while let Some(id) = message_candidates.pop() {
        if !visited_messages.insert(id.clone()) {
            continue;
        }
        let Ok(raw) = full_artifact(db, &ArtifactId(id)) else {
            continue;
        };
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(output) = val.get("output").and_then(|v| v.as_str()) {
                live.insert(output.to_owned());
            }
        }
        if let Ok(message) = serde_json::from_str::<Message>(&raw) {
            for block in message.content {
                if let ContentBlock::Image {
                    artifact: Some(art_id),
                    ..
                } = block
                {
                    live.insert(art_id);
                }
            }
        }
    }

    Ok(live)
}

#[cfg(test)]
#[path = "maintenance_tests.rs"]
mod tests;
