use super::*;
use crate::kernel::model::{
    Command, CommandId, ModelInfo, OperationId, Policy, Profile, RequestSpec, RunId,
};
use crate::kernel::store::{
    artifact, artifact_page, full_artifact, load_request_manifest, store_compact_request_manifest,
    ModelRecord, Store, CODEC_DEFLATE, CODEC_RAW, SCHEMA,
};
use crate::types::{ContentBlock, Message, ReasoningEffort, Role, ToolSpec};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn disk_bytes(path: &Path) -> u64 {
    let file = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut wal_os = path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let wal = std::fs::metadata(PathBuf::from(wal_os))
        .map(|m| m.len())
        .unwrap_or(0);
    file.saturating_add(wal)
}

fn temp_db(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("bob-maint-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("sessions.sqlite");
    (dir, db)
}

fn sample_spec() -> RequestSpec {
    RequestSpec {
        model: ModelInfo {
            id: "test:model-1".into(),
            context_window: 200_000,
        },
        workspace: "/tmp/workspace".into(),
        system: "System instructions for bob coding agent.\n".repeat(1_000),
        messages: vec![
            Message::user_text("Explain the architecture"),
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "Here is the detailed architecture explanation.\n".repeat(400),
                }],
            },
        ],
        tools: vec![
            ToolSpec {
                name: "read_file".into(),
                description: "Read UTF-8 file contents".into(),
                input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            },
            ToolSpec {
                name: "bash".into(),
                description: "Execute command".into(),
                input_schema: json!({"type": "object", "properties": {"command": {"type": "string"}}}),
            },
        ],
        reasoning: ReasoningEffort::High,
        max_tokens: 16_384,
    }
}

#[test]
fn blobs_deduplicate_and_compress_large_artifacts_and_page_losslessly() {
    let (dir, path) = temp_db("dedup-compress");
    let store = Store::open(&path).unwrap();

    // 200 KiB multi-chunk UTF-8 text with multi-byte glyphs across 64 KiB boundaries.
    let payload = "fn main() { println!(\"hello λ world — こんにちは\"); }\n".repeat(3_500);
    assert!(payload.len() > 150_000);

    let a1 = artifact(&store.db, &payload).unwrap();
    let a2 = artifact(&store.db, &payload).unwrap();
    assert_ne!(a1, a2, "distinct artifact IDs must be preserved");

    // Only one deduplicated blob row should exist, compressed with deflate.
    let blob_count: i64 = store
        .db
        .query_row("SELECT COUNT(*) FROM blobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(blob_count, 1);

    let (stored_bytes, deflate_chunks): (i64, i64) = store
        .db
        .query_row(
            "SELECT SUM(LENGTH(data)), SUM(CASE WHEN codec=?1 THEN 1 ELSE 0 END) FROM blob_chunks",
            [CODEC_DEFLATE],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(
        (stored_bytes as usize) < payload.len() / 5,
        "expected >5x compression, got {} vs {}",
        stored_bytes,
        payload.len()
    );
    assert!(deflate_chunks >= 2);

    // Full read and cross-chunk random-access paging match byte-for-byte.
    assert_eq!(full_artifact(&store.db, &a1).unwrap(), payload);
    assert_eq!(full_artifact(&store.db, &a2).unwrap(), payload);

    let mut offset = 65_500;
    while !payload.is_char_boundary(offset) {
        offset += 1;
    }
    let page = artifact_page(&store.db, &a1, offset, 200).unwrap();
    assert!(payload[offset..].starts_with(&page));
    assert!(page.len() >= 190);

    // Small payload (<256 B) stays raw (CODEC_RAW) without expansion.
    let tiny = artifact(&store.db, "short text").unwrap();
    let tiny_codec: i64 = store
        .db
        .query_row(
            "SELECT bc.codec FROM artifacts a JOIN blob_chunks bc ON bc.hash=a.blob WHERE a.id=?1",
            [&tiny],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tiny_codec, CODEC_RAW);
    assert_eq!(full_artifact(&store.db, &tiny).unwrap(), "short text");

    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn compact_request_manifest_round_trips_and_deduplicates_system_and_tools() {
    let (dir, path) = temp_db("compact-manifest");
    let store = Store::open(&path).unwrap();
    let spec = sample_spec();

    // Seed message artifacts as working context would.
    let msg_ids: Vec<Option<ArtifactId>> = spec
        .messages
        .iter()
        .map(|m| {
            artifact(
                &store.db,
                &encode(&ModelRecord::Message(m.clone())).unwrap(),
            )
            .unwrap()
        })
        .map(Some)
        .collect();

    let mut manifests = Vec::new();
    for _ in 0..5 {
        manifests.push(store_compact_request_manifest(&store.db, &spec, Some(&msg_ids)).unwrap());
    }

    // Reconstruct full RequestSpec from compact manifest and verify exact parity.
    let loaded = load_request_manifest(&store.db, &manifests[0]).unwrap();
    assert_eq!(loaded.model.id, spec.model.id);
    assert_eq!(loaded.model.context_window, spec.model.context_window);
    assert_eq!(loaded.workspace, spec.workspace);
    assert_eq!(loaded.system, spec.system);
    assert_eq!(loaded.tools.len(), spec.tools.len());
    assert_eq!(loaded.messages.len(), spec.messages.len());
    assert_eq!(loaded.messages[0].text(), spec.messages[0].text());
    assert_eq!(loaded.messages[1].text(), spec.messages[1].text());
    assert_eq!(loaded.reasoning, spec.reasoning);
    assert_eq!(loaded.max_tokens, spec.max_tokens);

    // Diagnostics parser handles compact manifests identically.
    let raw_manifest = full_artifact(&store.db, &manifests[0]).unwrap();
    let dto = crate::host::parse_trace_manifest(manifests[0].0.clone(), &raw_manifest);
    assert_eq!(dto.model.as_deref(), Some("test:model-1"));
    assert_eq!(dto.workspace.as_deref(), Some("/tmp/workspace"));
    assert_eq!(dto.reasoning.as_deref(), Some("high"));
    assert_eq!(dto.max_tokens, Some(16_384));
    assert_eq!(dto.system_bytes, spec.system.len());
    assert_eq!(dto.messages_count, 2);
    assert_eq!(dto.tools_count, 2);
    assert_eq!(dto.tool_names, vec!["read_file", "bash"]);

    // Total stored blob bytes across all 5 requests should be tiny compared to 5x raw RequestSpec.
    let raw_5x = encode(&spec).unwrap().len() * 5;
    let stored: i64 = store
        .db
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(data)), 0) FROM blob_chunks",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        (stored as usize) * 20 < raw_5x,
        "expected >20x savings across 5 requests, got stored={stored} vs raw_5x={raw_5x}"
    );

    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn opening_legacy_database_automatically_migrates_manifests_chunks_prepared_and_preserves_live_refs(
) {
    let (dir, path) = temp_db("compact-e2e");
    let mut store = Store::open(&path).unwrap();

    let receipt = store
        .command(
            &Command::CreateSession {
                id: CommandId::new(),
                workspace: dir.to_string_lossy().into_owned(),
                policy: Policy::default(),
                profile: Profile {
                    model: "test:model-1".into(),
                    instructions: String::new(),
                    read_only: false,
                    max_requests: 10,
                    reasoning: ReasoningEffort::Medium,
                },
            },
            &[ModelInfo {
                id: "test:model-1".into(),
                context_window: 200_000,
            }],
        )
        .unwrap();
    let thread = receipt.thread;
    let run = RunId::new();
    store
        .db
        .execute(
            "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'completed')",
            params![&run, &thread],
        )
        .unwrap();

    // Helper to insert a legacy (blob = NULL) uncompressed chunked artifact.
    let insert_legacy = |db: &Connection, text: &str| -> ArtifactId {
        let id = ArtifactId::new();
        db.execute(
            "INSERT INTO artifacts(id,length,blob) VALUES(?1,?2,NULL)",
            params![&id, text.len()],
        )
        .unwrap();
        for (ord, chunk) in text.as_bytes().chunks(64 * 1024).enumerate() {
            db.execute(
                "INSERT INTO chunks(artifact,ordinal,data) VALUES(?1,?2,?3)",
                params![&id, ord, chunk],
            )
            .unwrap();
        }
        id
    };

    // 1. Live legacy tool-result output referenced ONLY inside entries.model JSON.
    let nested_output_text = "tool output line\n".repeat(4_000);
    let nested_output_id = insert_legacy(&store.db, &nested_output_text);
    let tool_record_json = encode(&ModelRecord::ToolResult {
        call: "call-1".into(),
        output: nested_output_id.clone(),
        error: false,
    })
    .unwrap();
    let entry_model_id = insert_legacy(&store.db, &tool_record_json);
    store
        .db
        .execute(
            "INSERT INTO entries(thread,kind,text,model) VALUES(?1,'tool_result','ok',?2)",
            params![&thread, &entry_model_id],
        )
        .unwrap();

    // 2. Live legacy image artifact referenced inside a Message ContentBlock::Image.
    let image_id = insert_legacy(&store.db, "fake-image-payload-bytes");
    let img_msg = Message {
        role: Role::User,
        content: vec![ContentBlock::Image {
            media_type: "image/png".into(),
            data: String::new(),
            artifact: Some(image_id.0.clone()),
            filename: None,
            bytes: Some(24),
        }],
    };
    let img_msg_id = insert_legacy(&store.db, &encode(&ModelRecord::Message(img_msg)).unwrap());
    store
        .db
        .execute(
            "INSERT INTO entries(thread,kind,text,model) VALUES(?1,'submission','img',?2)",
            params![&thread, &img_msg_id],
        )
        .unwrap();

    // 3. Live legacy checkpoint manifest referencing a checkpointed message artifact.
    let cp_msg = Message::user_text("checkpointed summary ".repeat(500));
    let cp_msg_id = insert_legacy(&store.db, &encode(&ModelRecord::Message(cp_msg)).unwrap());
    let cp_manifest_id = insert_legacy(&store.db, &encode(&vec![cp_msg_id.clone()]).unwrap());
    store
        .db
        .execute(
            "INSERT INTO checkpoints(operation,thread,epoch,revision,manifest) VALUES(?1,?2,0,1,?3)",
            params![OperationId::new(), &thread, &cp_manifest_id],
        )
        .unwrap();

    // 4. Giant legacy v1 full RequestSpec manifests on settled model ops (x8).
    let big_spec = sample_spec();
    let big_spec_json = encode(&big_spec).unwrap();
    let mut model_op_ids = Vec::new();
    for _ in 0..8 {
        let old_manifest = insert_legacy(&store.db, &big_spec_json);
        let op = OperationId::new();
        let input = encode(&json!({
            "manifest": old_manifest,
            "model": big_spec.model.id,
            "estimated_input_tokens": 5000,
        }))
        .unwrap();
        store
            .db
            .execute(
                "INSERT INTO operations(id,run,thread,name,kind,input,state,prepared) VALUES(?1,?2,?3,'model','model',?4,'done',?4)",
                params![&op, &run, &thread, &input],
            )
            .unwrap();
        model_op_ids.push(op);
    }

    // 5. Settled tool op with big `prepared` (should be cleared) + pending approval op (must be preserved!).
    let settled_tool = OperationId::new();
    let big_prepared = "P".repeat(50_000);
    store
        .db
        .execute(
            "INSERT INTO operations(id,run,thread,name,kind,input,state,prepared) VALUES(?1,?2,?3,'edit_file','tool','{}','done',?4)",
            params![&settled_tool, &run, &thread, &big_prepared],
        )
        .unwrap();

    let approval_op = OperationId::new();
    store
        .db
        .execute(
            "INSERT INTO operations(id,run,thread,name,kind,input,state,prepared) VALUES(?1,?2,?3,'bash','tool','{}','approval',?4)",
            params![&approval_op, &run, &thread, "keep-me-for-approval"],
        )
        .unwrap();

    // 6. Unreferenced orphan artifact (should be pruned).
    let orphan = insert_legacy(&store.db, &"orphan garbage ".repeat(10_000));

    // Downgrade user_version to 14 to simulate an existing v0.1.x database upgrading to v0.2.0.
    store.db.pragma_update(None, "user_version", 14).unwrap();
    let _ = store.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    drop(store);

    let before_bytes = disk_bytes(&path);

    // Simply opening the database automatically runs the one-time migration and VACUUM.
    let store = Store::open(&path).unwrap();
    let after_bytes = disk_bytes(&path);
    assert!(
        after_bytes < before_bytes,
        "expected automatic migration to shrink database: before={before_bytes} after={after_bytes}"
    );

    let schema: i64 = store
        .db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(schema, SCHEMA);

    let auto_vacuum: i64 = store
        .db
        .query_row("PRAGMA auto_vacuum", [], |r| r.get(0))
        .unwrap();
    assert_eq!(auto_vacuum, 2, "expected INCREMENTAL auto_vacuum");

    let legacy_artifacts: i64 = store
        .db
        .query_row(
            "SELECT COUNT(*) FROM artifacts WHERE blob IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(legacy_artifacts, 0);

    // Legacy chunks table is completely empty.
    let chunks_left: i64 = store
        .db
        .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(chunks_left, 0);

    // Orphan was pruned.
    let orphan_exists: bool = store
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM artifacts WHERE id=?1)",
            [&orphan],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!orphan_exists);

    // All live FK and JSON-embedded artifacts survived and read identically!
    assert_eq!(
        full_artifact(&store.db, &nested_output_id).unwrap(),
        nested_output_text
    );
    assert_eq!(
        full_artifact(&store.db, &image_id).unwrap(),
        "fake-image-payload-bytes"
    );
    assert!(full_artifact(&store.db, &cp_msg_id)
        .unwrap()
        .contains("checkpointed summary"));

    // Settled prepared cleared; pending approval prepared preserved.
    let settled_prep: Option<String> = store
        .db
        .query_row(
            "SELECT prepared FROM operations WHERE id=?1",
            [&settled_tool],
            |r| r.get(0),
        )
        .unwrap();
    assert!(settled_prep.is_none());

    let approval_prep: Option<String> = store
        .db
        .query_row(
            "SELECT prepared FROM operations WHERE id=?1",
            [&approval_op],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(approval_prep.as_deref(), Some("keep-me-for-approval"));

    // Migrated model operation manifests retain full Diagnostics metadata + inline scalars.
    let op_input: String = store
        .db
        .query_row(
            "SELECT input FROM operations WHERE id=?1",
            [&model_op_ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    let op_json: Value = serde_json::from_str(&op_input).unwrap();
    assert_eq!(op_json["context_window"].as_u64(), Some(200_000));
    assert_eq!(op_json["max_tokens"].as_u64(), Some(16_384));
    let new_manifest_id = op_json["manifest"].as_str().unwrap();
    let raw_new = full_artifact(&store.db, &ArtifactId(new_manifest_id.into())).unwrap();
    let dto = crate::host::parse_trace_manifest(new_manifest_id.into(), &raw_new);
    assert_eq!(dto.model.as_deref(), Some("test:model-1"));
    assert_eq!(dto.messages_count, 2);
    assert_eq!(dto.tools_count, 2);
    assert_eq!(dto.system_bytes, big_spec.system.len());

    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn large_legacy_database_migrates_rapidly_with_parallel_blobs_empty_artifacts_and_shared_prompts() {
    let (dir, path) = temp_db("compact-scale");
    let mut store = Store::open(&path).unwrap();

    let receipt = store
        .command(
            &Command::CreateSession {
                id: CommandId::new(),
                workspace: dir.to_string_lossy().into_owned(),
                policy: Policy::default(),
                profile: Profile {
                    model: "test:model-1".into(),
                    instructions: String::new(),
                    read_only: false,
                    max_requests: 10,
                    reasoning: ReasoningEffort::Medium,
                },
            },
            &[ModelInfo {
                id: "test:model-1".into(),
                context_window: 200_000,
            }],
        )
        .unwrap();
    let thread = receipt.thread;
    let run = RunId::new();
    store
        .db
        .execute(
            "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'completed')",
            params![&run, &thread],
        )
        .unwrap();

    let big_spec = sample_spec();
    let big_spec_json = encode(&big_spec).unwrap();

    let empty_id = ArtifactId::new();
    let mut live_ids = Vec::new();
    {
        let tx = store.db.transaction().unwrap();
        let mut ins_art = tx
            .prepare("INSERT INTO artifacts(id,length,blob) VALUES(?1,?2,NULL)")
            .unwrap();
        let mut ins_chunk = tx
            .prepare("INSERT INTO chunks(artifact,ordinal,data) VALUES(?1,?2,?3)")
            .unwrap();
        let mut ins_entry = tx
            .prepare("INSERT INTO entries(thread,kind,text,model) VALUES(?1,'assistant','msg',?2)")
            .unwrap();
        let mut ins_op = tx
            .prepare(
                "INSERT INTO operations(id,run,thread,name,kind,input,state) VALUES(?1,?2,?3,'model','model',?4,'done')",
            )
            .unwrap();

        // 0-byte legacy artifact (0 rows in `chunks`), referenced by an entry.
        ins_art.execute(params![&empty_id, 0_i64]).unwrap();
        ins_entry.execute(params![&thread, &empty_id]).unwrap();

        // 1,200 live legacy artifacts (triggers multi-batch sequential scan + parallel hash/deflate).
        for i in 0..1_200 {
            let id = ArtifactId::new();
            let payload = if i % 4 == 0 {
                // Identical repeated content to exercise pre-compression deduplication.
                "repeated live payload across turns\n".repeat(40)
            } else {
                format!("unique live message #{i} {}\n", "payload ".repeat(60))
            };
            ins_art.execute(params![&id, payload.len()]).unwrap();
            ins_chunk
                .execute(params![&id, 0_i64, payload.as_bytes()])
                .unwrap();
            ins_entry.execute(params![&thread, &id]).unwrap();
            if i < 5 {
                live_ids.push((id, payload));
            }
        }

        // 60 multi-KiB legacy RequestSpec manifests sharing identical system/tools.
        for _ in 0..60 {
            let old_manifest = ArtifactId::new();
            ins_art
                .execute(params![&old_manifest, big_spec_json.len()])
                .unwrap();
            for (ord, chunk) in big_spec_json.as_bytes().chunks(64 * 1024).enumerate() {
                ins_chunk
                    .execute(params![&old_manifest, ord, chunk])
                    .unwrap();
            }
            let op = OperationId::new();
            let input = encode(&json!({
                "manifest": old_manifest,
                "model": big_spec.model.id,
            }))
            .unwrap();
            ins_op.execute(params![&op, &run, &thread, &input]).unwrap();
        }

        // 2,500 orphan legacy artifacts (previously triggered O(orphans * rows) unindexed FK scans).
        for i in 0..2_500 {
            let id = ArtifactId::new();
            let payload = format!("orphan payload #{i}");
            ins_art.execute(params![&id, payload.len()]).unwrap();
            ins_chunk
                .execute(params![&id, 0_i64, payload.as_bytes()])
                .unwrap();
        }

        drop(ins_art);
        drop(ins_chunk);
        drop(ins_entry);
        drop(ins_op);
        tx.commit().unwrap();
    }

    store.db.pragma_update(None, "user_version", 14).unwrap();
    let _ = store.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    drop(store);

    let start = std::time::Instant::now();
    let store = Store::open(&path).unwrap();
    let elapsed = start.elapsed();

    // Even in unoptimized debug builds, migrating 3,760+ artifacts should finish in seconds.
    assert!(
        elapsed < std::time::Duration::from_secs(15),
        "compact migration took too long: {elapsed:?}"
    );

    let legacy_left: i64 = store
        .db
        .query_row(
            "SELECT COUNT(*) FROM artifacts WHERE blob IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(legacy_left, 0);

    let chunks_left: i64 = store
        .db
        .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(chunks_left, 0);

    // 0-byte legacy artifact survived and reads back empty.
    assert_eq!(full_artifact(&store.db, &empty_id).unwrap(), "");

    // Sample live artifacts match byte-for-byte.
    for (id, expected) in &live_ids {
        assert_eq!(&full_artifact(&store.db, id).unwrap(), expected);
    }

    // All 60 migrated model manifests share the exact same deduplicated system_artifact & tools_artifact.
    let distinct_sys_artifacts: HashSet<String> = {
        let mut stmt = store
            .db
            .prepare("SELECT json_extract(input, '$.manifest') FROM operations WHERE kind='model'")
            .unwrap();
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), 60);
        rows.into_iter()
            .map(|mid| {
                let raw = full_artifact(&store.db, &ArtifactId(mid)).unwrap();
                let compact: CompactRequestManifest = serde_json::from_str(&raw).unwrap();
                compact.system_artifact.0
            })
            .collect()
    };
    assert_eq!(distinct_sys_artifacts.len(), 1);

    // Zero FK violations across the entire database.
    let fk_violations: i64 = store
        .db
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_violations, 0);

    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}
