use crate::kernel::model::{
    ArtifactId, CompactRequestManifest, ModelInfo, COMPACT_MANIFEST_FORMAT,
};
use crate::kernel::store::{
    decode_chunk, encode, encode_chunk, has_blobs_schema, sha256_hex, CHUNK,
};
use crate::types::{ReasoningEffort, ToolSpec};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

const MANIFEST_BATCH: usize = 2_000;
const MIGRATE_MAX_BATCH_ITEMS: usize = 1_000;
const MIGRATE_MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;

/// Lightweight header-only view of a legacy v1 `RequestSpec` JSON artifact.
/// `messages` uses `IgnoredAny` so serde skips multi-megabyte conversation histories
/// in streaming zero-allocation mode while still capturing the exact message count.
#[derive(Deserialize)]
struct LegacyRequestHeader {
    model: ModelInfo,
    workspace: String,
    system: String,
    messages: Vec<serde::de::IgnoredAny>,
    tools: Vec<ToolSpec>,
    #[serde(default, with = "crate::kernel::model::reasoning")]
    reasoning: ReasoningEffort,
    max_tokens: u32,
}

/// Lightweight single-pass extractor for artifact references embedded inside
/// `ModelRecord::ToolResult` (`output`) or `ModelRecord::Message` (`content[].artifact`).
#[derive(Deserialize)]
struct MessageArtifactRefs {
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    content: Vec<ContentBlockArtifactRef>,
}

#[derive(Deserialize)]
struct ContentBlockArtifactRef {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    artifact: Option<String>,
}

struct PreparedBlob {
    hash: String,
    length: usize,
    chunks: Vec<(i64, Vec<u8>)>,
}

/// One-time transparent schema v16 migration executed by `Store::open_once` while
/// holding the exclusive database compatibility lock:
/// 1. Rewrites legacy full `RequestSpec` manifests into `CompactRequestManifest` v2.
/// 2. Clears settled `operations.prepared` payloads (preserving live/pending ops).
/// 3. Prunes unreferenced orphan artifacts in bulk (with FK integrity check).
/// 4. Streams remaining live legacy `chunks` into deduplicated, parallel-deflated `blobs`.
/// 5. Prunes any orphan `blobs` in bulk.
/// 6. Enables `auto_vacuum=INCREMENTAL` and runs `VACUUM` to reclaim disk space.
pub(crate) fn migrate_to_compact_storage(db: &mut Connection) -> anyhow::Result<()> {
    // Checkpoint WAL, enlarge page cache to 128 MiB, and use TRUNCATE journal mode so
    // bulk rewrites neither bloat a multi-GB WAL file nor repeatedly unlink/recreate
    // rollback journals across batches.
    let _ = db.execute_batch("PRAGMA main.wal_checkpoint(TRUNCATE);");
    db.execute_batch("PRAGMA main.journal_mode=TRUNCATE; PRAGMA cache_size=-131072;")?;

    let result = migrate_locked(db);

    // Finalize cached statements before switching journal modes back to WAL.
    db.flush_prepared_statement_cache();

    // Always restore normal runtime pragmas before releasing the exclusive lock.
    let restore = db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA cache_size=-16000; PRAGMA main.journal_mode=WAL; PRAGMA main.wal_checkpoint(TRUNCATE);",
    );

    result?;
    restore?;
    Ok(())
}

fn read_artifact_bytes_fast(db: &Connection, id: &str, has_blobs: bool) -> anyhow::Result<Vec<u8>> {
    if has_blobs {
        let mut blob_stmt = db.prepare_cached("SELECT blob FROM artifacts WHERE id=?1")?;
        if let Some(hash) = blob_stmt
            .query_row([id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
        {
            let mut stmt = db.prepare_cached(
                "SELECT codec,data FROM blob_chunks WHERE hash=?1 ORDER BY ordinal",
            )?;
            let mut rows = stmt.query([&hash])?;
            let mut bytes = Vec::new();
            while let Some(row) = rows.next()? {
                let codec: i64 = row.get(0)?;
                let data: Vec<u8> = row.get(1)?;
                let decoded = decode_chunk(codec, &data, CHUNK)?;
                bytes.extend_from_slice(&decoded);
            }
            return Ok(bytes);
        }
    }
    let mut stmt =
        db.prepare_cached("SELECT data FROM chunks WHERE artifact=?1 ORDER BY ordinal")?;
    let mut rows = stmt.query([id])?;
    let mut bytes = Vec::new();
    while let Some(row) = rows.next()? {
        let chunk: Vec<u8> = row.get(0)?;
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn read_artifact_text_fast(db: &Connection, id: &str, has_blobs: bool) -> anyhow::Result<String> {
    Ok(String::from_utf8(read_artifact_bytes_fast(
        db, id, has_blobs,
    )?)?)
}

fn insert_blob_artifact_fast(
    tx: &Connection,
    bytes: &[u8],
    known_blobs: &mut HashSet<String>,
) -> anyhow::Result<ArtifactId> {
    let hash = sha256_hex(bytes);
    if known_blobs.insert(hash.clone()) {
        let mut ins_blob =
            tx.prepare_cached("INSERT OR IGNORE INTO blobs(hash,length) VALUES(?1,?2)")?;
        let inserted = ins_blob.execute(params![&hash, bytes.len()])?;
        if inserted == 1 {
            let mut ins_chunk = tx.prepare_cached(
                "INSERT INTO blob_chunks(hash,ordinal,codec,data) VALUES(?1,?2,?3,?4)",
            )?;
            for (ordinal, chunk) in bytes.chunks(CHUNK).enumerate() {
                let (codec, encoded) = encode_chunk(chunk);
                ins_chunk.execute(params![&hash, ordinal, codec, encoded.as_ref()])?;
            }
        }
    }
    let id = ArtifactId::new();
    let mut ins_art =
        tx.prepare_cached("INSERT INTO artifacts(id,length,blob) VALUES(?1,?2,?3)")?;
    ins_art.execute(params![&id, bytes.len(), &hash])?;
    Ok(id)
}

fn looks_like_compact_manifest(raw: &str) -> bool {
    // CompactRequestManifest always serializes `"format":2` near the start.
    let prefix_end = raw.len().min(256);
    let mut end = prefix_end;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let head = &raw[..end];
    head.contains("\"format\":2") || head.contains("\"format\": 2")
}

fn migrate_locked(db: &mut Connection) -> anyhow::Result<()> {
    let mut changed = false;

    // Pre-load existing blob hashes so Step 1 and Step 4 skip redundant compression & inserts.
    let mut known_blobs: HashSet<String> = {
        let mut stmt = db.prepare("SELECT hash FROM blobs")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };

    // 1. Rewrite legacy full RequestSpec manifests into CompactRequestManifest v2.
    // Reuse identical system-prompt and tool-list artifacts across turns to avoid thousands
    // of redundant hashes, compressions, and duplicate artifact rows.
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

    let mut system_cache: HashMap<String, ArtifactId> = HashMap::new();
    let mut tools_cache: HashMap<String, ArtifactId> = HashMap::new();
    let mut pending_rewrites = Vec::with_capacity(MANIFEST_BATCH.min(model_ops.len()));
    for (op_id, manifest_id) in model_ops {
        let Ok(raw) = read_artifact_text_fast(db, &manifest_id, true) else {
            continue;
        };
        if looks_like_compact_manifest(&raw) {
            if let Ok(existing) = serde_json::from_str::<CompactRequestManifest>(&raw) {
                if existing.format == COMPACT_MANIFEST_FORMAT {
                    continue;
                }
            }
        }
        let Ok(header) = serde_json::from_str::<LegacyRequestHeader>(&raw) else {
            continue;
        };
        pending_rewrites.push((op_id, header));
        if pending_rewrites.len() >= MANIFEST_BATCH {
            rewrite_manifest_batch(
                db,
                &mut pending_rewrites,
                &mut known_blobs,
                &mut system_cache,
                &mut tools_cache,
            )?;
            changed = true;
        }
    }
    if !pending_rewrites.is_empty() {
        rewrite_manifest_batch(
            db,
            &mut pending_rewrites,
            &mut known_blobs,
            &mut system_cache,
            &mut tools_cache,
        )?;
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
    // Deleting artifacts with foreign_keys=ON causes O(orphans * rows) full table scans across
    // unindexed artifact FK columns; temporarily disabling foreign_keys during this single
    // atomic bulk delete and running `PRAGMA foreign_key_check` before commit is O(rows) and
    // preserves strict referential integrity.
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
        db.execute_batch("PRAGMA foreign_keys=OFF;")?;
        let delete_res = (|| -> anyhow::Result<()> {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch("CREATE TEMP TABLE _orphan_artifacts(id TEXT PRIMARY KEY);")?;
            {
                let mut ins = tx.prepare("INSERT INTO _orphan_artifacts(id) VALUES(?1)")?;
                for id in &orphan_artifacts {
                    ins.execute([id])?;
                }
            }
            tx.execute(
                "DELETE FROM chunks WHERE artifact IN (SELECT id FROM _orphan_artifacts)",
                [],
            )?;
            tx.execute(
                "DELETE FROM artifacts WHERE id IN (SELECT id FROM _orphan_artifacts)",
                [],
            )?;
            tx.execute_batch("DROP TABLE _orphan_artifacts;")?;

            // Verify zero remaining rows reference any deleted artifact before committing.
            {
                let mut fk_stmt = db_fk_check(&tx)?;
                let mut rows = fk_stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let parent: String = row.get(2)?;
                    if parent == "artifacts" {
                        let table: String = row.get(0)?;
                        anyhow::bail!(
                            "orphan artifact pruning would break foreign key on table {table}"
                        );
                    }
                }
            }
            tx.commit()?;
            Ok(())
        })();
        let reenable = db.execute_batch("PRAGMA foreign_keys=ON;");
        delete_res?;
        reenable?;
        changed = true;
    }

    // 4. Migrate remaining live legacy chunks into deduplicated, parallel-deflated blobs.
    // `chunks` is a WITHOUT ROWID table clustered by `(artifact, ordinal)`, so scanning it
    // sequentially avoids random point lookups per artifact.
    if migrate_legacy_chunks_to_blobs(db, &mut known_blobs)? {
        changed = true;
    }

    // 5. Prune any unreferenced blobs in a single bulk pass.
    {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TEMP TABLE _orphan_blobs(hash TEXT PRIMARY KEY);
             INSERT INTO _orphan_blobs(hash)
             SELECT b.hash FROM blobs b
             WHERE NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.blob = b.hash);",
        )?;
        let removed_chunks = tx.execute(
            "DELETE FROM blob_chunks WHERE hash IN (SELECT hash FROM _orphan_blobs)",
            [],
        )?;
        let removed_blobs = tx.execute(
            "DELETE FROM blobs WHERE hash IN (SELECT hash FROM _orphan_blobs)",
            [],
        )?;
        tx.execute_batch("DROP TABLE _orphan_blobs;")?;
        tx.commit()?;
        if removed_chunks > 0 || removed_blobs > 0 {
            changed = true;
        }
    }

    // 6. Enable incremental auto_vacuum and run VACUUM when needed to reclaim freed pages.
    db.flush_prepared_statement_cache();
    let auto_vacuum: i64 = db.query_row("PRAGMA auto_vacuum", [], |r| r.get(0))?;
    let freelist_count: i64 = db.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
    if changed || auto_vacuum != 2 || freelist_count > 0 {
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;")?;
    }
    Ok(())
}

fn db_fk_check(tx: &Connection) -> rusqlite::Result<rusqlite::Statement<'_>> {
    tx.prepare("PRAGMA foreign_key_check")
}

fn migrate_legacy_chunks_to_blobs(
    db: &mut Connection,
    known_blobs: &mut HashSet<String>,
) -> anyhow::Result<bool> {
    let legacy_count: i64 = db.query_row(
        "SELECT COUNT(*) FROM artifacts WHERE blob IS NULL",
        [],
        |r| r.get(0),
    )?;
    if legacy_count == 0 {
        let leftover_chunks: i64 = db.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?;
        if leftover_chunks > 0 {
            db.execute("DELETE FROM chunks", [])?;
            return Ok(true);
        }
        return Ok(false);
    }

    // Track legacy artifact IDs so we skip chunks belonging to already-migrated rows if any.
    let legacy_ids: HashSet<String> = {
        let mut stmt = db.prepare("SELECT id FROM artifacts WHERE blob IS NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };

    // Stream `chunks` in primary-key `(artifact, ordinal)` order in bounded memory batches.
    // Because we open a write transaction per batch, paginate via keyset (`artifact > last_id`)
    // so the read cursor never conflicts with the write transaction on the same connection.
    let mut cursor: Option<String> = None;
    let mut migrated_any = false;

    loop {
        let mut batch: Vec<(String, Vec<u8>)> = Vec::new();
        let mut batch_bytes: usize = 0;

        {
            let mut stmt = if cursor.is_some() {
                db.prepare_cached(
                    "SELECT artifact, data FROM chunks WHERE artifact > ?1 ORDER BY artifact, ordinal",
                )?
            } else {
                db.prepare_cached("SELECT artifact, data FROM chunks ORDER BY artifact, ordinal")?
            };
            let mut rows = if let Some(ref last) = cursor {
                stmt.query([last.as_str()])?
            } else {
                stmt.query([])?
            };

            let mut current_id: Option<String> = None;
            let mut current_buf: Vec<u8> = Vec::new();

            while let Some(row) = rows.next()? {
                let art_id: String = row.get(0)?;
                let chunk: Vec<u8> = row.get(1)?;
                match current_id.as_deref() {
                    Some(prev) if prev == art_id => {
                        current_buf.extend_from_slice(&chunk);
                    }
                    Some(_) => {
                        let finished_id = current_id.take().unwrap();
                        let finished_buf = std::mem::take(&mut current_buf);
                        if legacy_ids.contains(&finished_id) {
                            batch_bytes = batch_bytes.saturating_add(finished_buf.len());
                            batch.push((finished_id, finished_buf));
                        }
                        if batch.len() >= MIGRATE_MAX_BATCH_ITEMS
                            || batch_bytes >= MIGRATE_MAX_BATCH_BYTES
                        {
                            break;
                        }
                        current_id = Some(art_id);
                        current_buf.extend_from_slice(&chunk);
                    }
                    None => {
                        current_id = Some(art_id);
                        current_buf.extend_from_slice(&chunk);
                    }
                }
            }
            if let Some(finished_id) = current_id {
                if legacy_ids.contains(&finished_id) {
                    batch.push((finished_id, current_buf));
                }
            }
        }

        if batch.is_empty() {
            break;
        }
        cursor = batch.last().map(|(id, _)| id.clone());
        flush_blob_migration_batch(db, batch, known_blobs)?;
        migrated_any = true;
    }

    // Migrate any remaining 0-byte legacy artifacts (which have 0 rows in `chunks`).
    let empty_legacy: Vec<String> = {
        let mut stmt = db.prepare("SELECT id FROM artifacts WHERE blob IS NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };
    if !empty_legacy.is_empty() {
        let empty_hash = sha256_hex(b"");
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if known_blobs.insert(empty_hash.clone()) {
            tx.execute(
                "INSERT OR IGNORE INTO blobs(hash,length) VALUES(?1,0)",
                params![&empty_hash],
            )?;
        }
        {
            let mut upd = tx.prepare_cached("UPDATE artifacts SET blob=?1 WHERE id=?2")?;
            for id in &empty_legacy {
                upd.execute(params![&empty_hash, id])?;
            }
        }
        tx.commit()?;
        migrated_any = true;
    }

    // Every live artifact now points to a blob; clear the legacy chunks table in one shot.
    let remaining: i64 = db.query_row(
        "SELECT COUNT(*) FROM artifacts WHERE blob IS NULL",
        [],
        |r| r.get(0),
    )?;
    anyhow::ensure!(
        remaining == 0,
        "legacy chunk migration left {remaining} artifacts without blobs"
    );
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let deleted = tx.execute("DELETE FROM chunks", [])?;
    tx.commit()?;

    Ok(migrated_any || deleted > 0)
}

fn flush_blob_migration_batch(
    db: &mut Connection,
    batch: Vec<(String, Vec<u8>)>,
    known_blobs: &mut HashSet<String>,
) -> anyhow::Result<()> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);

    // Phase A: Compute SHA-256 hashes in parallel across CPU cores.
    let hashed: Vec<(String, String, Vec<u8>)> = if threads > 1 && batch.len() >= 16 {
        let chunk_size = batch.len().div_ceil(threads);
        let mut slices: Vec<Vec<(String, Vec<u8>)>> = Vec::with_capacity(threads);
        let mut iter = batch.into_iter();
        loop {
            let part: Vec<_> = iter.by_ref().take(chunk_size).collect();
            if part.is_empty() {
                break;
            }
            slices.push(part);
        }
        std::thread::scope(|scope| {
            let handles: Vec<_> = slices
                .into_iter()
                .map(|part| {
                    scope.spawn(move || {
                        part.into_iter()
                            .map(|(id, bytes)| {
                                let hash = sha256_hex(&bytes);
                                (id, hash, bytes)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut out = Vec::new();
            for handle in handles {
                out.extend(handle.join().expect("hash worker thread panicked"));
            }
            out
        })
    } else {
        batch
            .into_iter()
            .map(|(id, bytes)| {
                let hash = sha256_hex(&bytes);
                (id, hash, bytes)
            })
            .collect()
    };

    // Phase B: Deduplicate by hash BEFORE deflate compression so identical artifacts
    // are only compressed once across the entire migration.
    let mut updates: Vec<(String, String)> = Vec::with_capacity(hashed.len());
    let mut to_compress: Vec<(String, Vec<u8>)> = Vec::new();
    for (id, hash, bytes) in hashed {
        updates.push((id, hash.clone()));
        if known_blobs.insert(hash.clone()) {
            to_compress.push((hash, bytes));
        }
    }

    // Phase C: Deflate-compress only brand-new unique blobs in parallel across CPU cores.
    let prepared: Vec<PreparedBlob> = if threads > 1 && to_compress.len() >= 8 {
        let chunk_size = to_compress.len().div_ceil(threads);
        let mut slices: Vec<Vec<(String, Vec<u8>)>> = Vec::with_capacity(threads);
        let mut iter = to_compress.into_iter();
        loop {
            let part: Vec<_> = iter.by_ref().take(chunk_size).collect();
            if part.is_empty() {
                break;
            }
            slices.push(part);
        }
        std::thread::scope(|scope| {
            let handles: Vec<_> = slices
                .into_iter()
                .map(|part| {
                    scope.spawn(move || {
                        part.into_iter()
                            .map(|(hash, bytes)| compress_blob_item(hash, &bytes))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut out = Vec::new();
            for handle in handles {
                out.extend(handle.join().expect("compress worker thread panicked"));
            }
            out
        })
    } else {
        to_compress
            .into_iter()
            .map(|(hash, bytes)| compress_blob_item(hash, &bytes))
            .collect()
    };

    // Phase D: Write all new blobs, blob_chunks, and artifact updates in one transaction.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut ins_blob =
            tx.prepare_cached("INSERT OR IGNORE INTO blobs(hash,length) VALUES(?1,?2)")?;
        let mut ins_chunk = tx.prepare_cached(
            "INSERT INTO blob_chunks(hash,ordinal,codec,data) VALUES(?1,?2,?3,?4)",
        )?;
        for blob in &prepared {
            if ins_blob.execute(params![&blob.hash, blob.length])? == 1 {
                for (ordinal, (codec, data)) in blob.chunks.iter().enumerate() {
                    ins_chunk.execute(params![&blob.hash, ordinal, codec, data.as_slice()])?;
                }
            }
        }
        let mut upd_art = tx.prepare_cached("UPDATE artifacts SET blob=?1 WHERE id=?2")?;
        for (id, hash) in &updates {
            upd_art.execute(params![hash, id])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn compress_blob_item(hash: String, bytes: &[u8]) -> PreparedBlob {
    let chunks = bytes
        .chunks(CHUNK)
        .map(|chunk| {
            let (codec, encoded) = encode_chunk(chunk);
            (codec, encoded.into_owned())
        })
        .collect();
    PreparedBlob {
        hash,
        length: bytes.len(),
        chunks,
    }
}

fn rewrite_manifest_batch(
    db: &mut Connection,
    batch: &mut Vec<(String, LegacyRequestHeader)>,
    known_blobs: &mut HashSet<String>,
    system_cache: &mut HashMap<String, ArtifactId>,
    tools_cache: &mut HashMap<String, ArtifactId>,
) -> anyhow::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (op_id, spec) in batch.drain(..) {
        let sys_hash = sha256_hex(spec.system.as_bytes());
        let system_artifact = if let Some(cached) = system_cache.get(&sys_hash) {
            cached.clone()
        } else {
            let id = insert_blob_artifact_fast(&tx, spec.system.as_bytes(), known_blobs)?;
            system_cache.insert(sys_hash, id.clone());
            id
        };

        let tools_encoded = encode(&spec.tools)?;
        let tools_hash = sha256_hex(tools_encoded.as_bytes());
        let tools_artifact = if let Some(cached) = tools_cache.get(&tools_hash) {
            cached.clone()
        } else {
            let id = insert_blob_artifact_fast(&tx, tools_encoded.as_bytes(), known_blobs)?;
            tools_cache.insert(tools_hash, id.clone());
            id
        };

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
        let new_manifest = insert_blob_artifact_fast(&tx, encoded.as_bytes(), known_blobs)?;
        let mut upd = tx.prepare_cached(
            "UPDATE operations
             SET input = json_set(input, '$.manifest', ?1, '$.context_window', ?2, '$.max_tokens', ?3)
             WHERE id = ?4",
        )?;
        upd.execute(params![
            new_manifest.0,
            spec.model.context_window as i64,
            spec.max_tokens as i64,
            op_id
        ])?;
    }
    tx.commit()?;
    Ok(())
}

/// Computes the transitive closure of every live `artifacts.id` referenced by any
/// foreign-key column or JSON-embedded artifact pointer across the database.
pub(crate) fn collect_live_artifacts(db: &Connection) -> anyhow::Result<HashSet<String>> {
    let has_blobs = has_blobs_schema(db)?;
    let mut live = HashSet::new();
    let mut message_candidates = Vec::new();
    let mut manifest_candidates = Vec::new();
    let mut checkpoint_candidates = Vec::new();

    // Direct FK columns (all 12 artifact-referencing FK columns in schema v15+).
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
        if let Ok(raw) = read_artifact_text_fast(db, &id, has_blobs) {
            if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) {
                for msg_id in ids {
                    live.insert(msg_id.clone());
                    message_candidates.push(msg_id);
                }
            }
        }
    }

    // Expand compact request manifests -> system_artifact, tools_artifact, message_artifacts.
    let mut visited_manifests = HashSet::new();
    for id in manifest_candidates {
        if !visited_manifests.insert(id.clone()) {
            continue;
        }
        if let Ok(raw) = read_artifact_text_fast(db, &id, has_blobs) {
            if looks_like_compact_manifest(&raw) {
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
    }

    // Expand message/ModelRecord artifacts -> ToolResult.output and Image.artifact references.
    let mut visited_messages = HashSet::new();
    while let Some(id) = message_candidates.pop() {
        if !visited_messages.insert(id.clone()) {
            continue;
        }
        let Ok(raw) = read_artifact_text_fast(db, &id, has_blobs) else {
            continue;
        };
        if !raw.contains("\"output\"") && !raw.contains("\"artifact\"") {
            continue;
        }
        if let Ok(refs) = serde_json::from_str::<MessageArtifactRefs>(&raw) {
            if let Some(output) = refs.output {
                live.insert(output);
            }
            for block in refs.content {
                if block.kind.as_deref() == Some("image") {
                    if let Some(art_id) = block.artifact {
                        live.insert(art_id);
                    }
                }
            }
        }
    }

    Ok(live)
}

#[cfg(test)]
#[path = "maintenance_tests.rs"]
mod tests;
