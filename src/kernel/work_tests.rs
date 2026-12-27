use crate::kernel::delegation::{self, Child};
use crate::kernel::jobs;
use crate::kernel::model::*;
use crate::kernel::store::{self, *};
use crate::kernel::{JobKind, JobState};
use rusqlite::params;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

fn operation(
    store: &Store,
    root: &Receipt,
    name: &str,
    input: Value,
) -> (RunId, OperationId, PreparedTool) {
    let run = RunId::new();
    let id = OperationId::new();
    store
        .db
        .execute(
            "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'active')",
            params![run, root.thread],
        )
        .unwrap();
    store.db.execute("INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,?4,'tool','call',?5,'ready')",params![id,run,root.thread,name,encode(&input).unwrap()]).unwrap();
    let tool = PreparedTool {
        invocation: Invocation {
            operation_id: id.clone(),
            run_id: run.clone(),
            thread_id: root.thread.clone(),
            workspace: store
                .db
                .query_row(
                    "SELECT workspace FROM sessions WHERE id=?1",
                    [&root.session],
                    |r| r.get(0),
                )
                .unwrap(),
            name: name.into(),
            input,
        },
        specification: json!({"private":"prepared binding"}),
        preview: "preview".into(),
        presentation: None,
    };
    store
        .db
        .execute(
            "UPDATE operations SET prepared=?2 WHERE id=?1",
            params![id, encode(&tool).unwrap()],
        )
        .unwrap();
    (run, id, tool)
}
fn profile(store: &Store, root: &Receipt) -> Profile {
    decode(
        store
            .db
            .query_row(
                "SELECT profile FROM threads WHERE id=?1",
                [&root.thread],
                |r| r.get(0),
            )
            .unwrap(),
    )
    .unwrap()
}
fn children(store: &Store, op: &OperationId) -> Vec<ThreadId> {
    let mut stmt = store
        .db
        .prepare("SELECT thread FROM agents WHERE operation=?1 ORDER BY rowid")
        .unwrap();
    let rows = stmt.query_map([op], |r| Ok(ThreadId(r.get(0)?))).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}
fn result(text: &str) -> ToolOutcome {
    ToolOutcome {
        text: text.into(),
        is_error: false,
        interrupted: false,
        presentation: None,
    }
}
fn child_done(store: &mut Store, child: &ThreadId, state: &str, text: &str) {
    let tx = store.db.transaction().unwrap();
    delegation::settle(&tx, child, state, text).unwrap();
    tx.execute(
        "UPDATE submissions SET state='settled' WHERE thread=?1",
        [child],
    )
    .unwrap();
    tx.commit().unwrap();
}

#[tokio::test]
async fn stopping_shell_retains_queued_progress_but_unknown_shell_does_not() {
    let (_dir, mut store, root, _) = store::tests::fixture();
    let (_, op, tool) = operation(&store, &root, "bash", json!({"run_in_background": true}));
    let tx = store.db.transaction().unwrap();
    let job = jobs::start_shell(&tx, &tool).unwrap();
    jobs::stop(&tx, &job).unwrap();
    tx.commit().unwrap();
    let (reply, ack) = oneshot::channel();
    jobs::append(
        &mut store.db,
        jobs::ProgressUpdate {
            operation: op.clone(),
            text: "queued before stop λ".into(),
            reply,
        },
    )
    .unwrap();
    ack.await.unwrap().unwrap();
    assert_eq!(
        jobs::page(&store.db, &job, 0, 24000).unwrap().text,
        "queued before stop λ"
    );
    store
        .db
        .execute("UPDATE jobs SET state='unknown' WHERE id=?1", [&job])
        .unwrap();
    let (reply, ack) = oneshot::channel();
    jobs::append(
        &mut store.db,
        jobs::ProgressUpdate {
            operation: op,
            text: "late unknown".into(),
            reply,
        },
    )
    .unwrap();
    ack.await.unwrap().unwrap();
    assert_eq!(
        jobs::page(&store.db, &job, 0, 24000).unwrap().text,
        "queued before stop λ"
    );
}

#[tokio::test]
async fn background_shell_publication_progress_final_and_late_fences() {
    let (_dir, mut store, root, _models) = store::tests::fixture();
    let (_run, op, tool) = operation(
        &store,
        &root,
        "bash",
        json!({"command":"printf λ","run_in_background":true}),
    );
    let frozen = encode(&tool).unwrap();
    let tx = store.db.transaction().unwrap();
    let resources = crate::kernel::effect_claims::resources(&tool, &[], true).unwrap();
    assert!(crate::kernel::effect_claims::claim(
        &tx,
        &op,
        &root.session,
        "fixture",
        &resources,
        true
    )
    .unwrap()
    .is_none());
    let job = jobs::start_shell(&tx, &tool).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM effect_claims WHERE operation=?1",
                [&op],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        1
    );
    let listed = jobs::list(&store.db, &root.session).unwrap();
    assert_eq!(listed[0].kind, JobKind::Shell);
    assert_eq!(listed[0].state, JobState::Running);
    assert_eq!(
        jobs::tool_input(&store.db, &op).unwrap(),
        tool.invocation.input
    );
    assert_eq!(
        store
            .db
            .query_row("SELECT prepared FROM operations WHERE id=?1", [&op], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        frozen
    );
    let (tx, mut rx) = mpsc::channel(2);
    let progress = crate::kernel::ToolProgress {
        operation: op.clone(),
        tx,
    };
    let append = progress.append("first λ\n".into());
    let drain = async {
        jobs::append(&mut store.db, rx.recv().await.unwrap()).unwrap();
    };
    let (sent, ()) = tokio::join!(append, drain);
    sent.unwrap();
    assert_eq!(
        jobs::page(&store.db, &job, 0, 24000).unwrap().text,
        "first λ\n"
    );
    assert!(progress.append("x".repeat(16385)).await.is_err());
    let tx = store.db.transaction().unwrap();
    jobs::finish_shell(&tx, &op, Ok((result("authoritative\n"), None))).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM effect_claims WHERE operation=?1",
                [&op],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        jobs::page(&store.db, &job, 0, 24000).unwrap().text,
        "authoritative\n"
    );
    let (reply, ack) = oneshot::channel();
    jobs::append(
        &mut store.db,
        jobs::ProgressUpdate {
            operation: op.clone(),
            text: "late".into(),
            reply,
        },
    )
    .unwrap();
    ack.await.unwrap().unwrap();
    assert_eq!(
        jobs::page(&store.db, &job, 0, 24000).unwrap().text,
        "authoritative\n"
    );
    let tx = store.db.transaction().unwrap();
    jobs::finish_shell(&tx, &op, Ok((result("duplicate"), None))).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM entries WHERE operation=?1 AND kind='tool_result'",
                [&op],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM submissions WHERE text LIKE 'Shell job %'",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn background_shell_full_output_shows_readable_text_not_model_json() {
    let (_dir, mut store, root, _models) = store::tests::fixture();
    let (_run, op, tool) = operation(
        &store,
        &root,
        "bash",
        json!({"command":"cargo test","run_in_background":true}),
    );
    let tx = store.db.transaction().unwrap();
    jobs::start_shell(&tx, &tool).unwrap();
    tx.commit().unwrap();
    let model_json = r#"{"containment_limitation":"...","stdout":{"text":"ok\n"}}"#;
    let tx = store.db.transaction().unwrap();
    jobs::finish_shell(
        &tx,
        &op,
        Ok((result(model_json), Some("test result: ok\n".into()))),
    )
    .unwrap();
    tx.commit().unwrap();
    let page = store.tool_output(&op, 0, 4096).unwrap();
    assert_eq!(page.text, "test result: ok\n");
}

#[test]
fn turn_tracking_keeps_queue_and_does_not_promote_shell() {
    let (_dir, mut store, root, models) = store::tests::fixture();
    let (run, _op, _tool) = operation(&store, &root, "bash", json!({"command":"work"}));
    let submission = CommandId::new();
    store
        .command(
            &Command::Submit {
                id: submission.clone(),
                thread: root.thread.clone(),
                text: "next input".into(),
            },
            &models,
        )
        .unwrap();
    let cmd = Command::Background {
        id: CommandId::new(),
        thread: root.thread.clone(),
    };
    store.command(&cmd, &models).unwrap();
    store.command(&cmd, &models).unwrap();
    let list = jobs::list(&store.db, &root.session).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, JobKind::Turn);
    assert_eq!(list[0].run, Some(run));
    assert_eq!(
        jobs::queue(&store.db, &root.thread).unwrap()[0].id,
        submission
    );
    store
        .command(
            &Command::RecallSubmission {
                id: CommandId::new(),
                submission,
            },
            &models,
        )
        .unwrap();
    assert!(jobs::queue(&store.db, &root.thread).unwrap().is_empty());
    assert_eq!(
        store
            .db
            .query_row("SELECT state FROM runs", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "active"
    );
}

#[test]
fn stopping_root_preserves_detached_shell_but_clear_cancels_it() {
    let (_dir, mut store, root, models) = store::tests::fixture();
    let (run, _, tool) = operation(
        &store,
        &root,
        "bash",
        json!({"command":"work","run_in_background":true}),
    );
    let tx = store.db.transaction().unwrap();
    jobs::start_shell(&tx, &tool).unwrap();
    tx.commit().unwrap();
    store
        .command(
            &Command::Stop {
                id: CommandId::new(),
                run,
            },
            &models,
        )
        .unwrap();
    assert_eq!(
        jobs::list(&store.db, &root.session).unwrap()[0].state,
        JobState::Running
    );
    store
        .command(
            &Command::ClearContext {
                id: CommandId::new(),
                thread: root.thread.clone(),
                expected_epoch: 0,
            },
            &models,
        )
        .unwrap();
    assert_eq!(
        jobs::list(&store.db, &root.session).unwrap()[0].state,
        JobState::Stopping
    );
}

#[test]
fn shell_recovery_is_unknown_with_initial_result_not_replayed() {
    let (dir, mut store, root, _models) = store::tests::fixture();
    let (_, op, tool) = operation(
        &store,
        &root,
        "bash",
        json!({"command":"write effect","run_in_background":true}),
    );
    let tx = store.db.transaction().unwrap();
    jobs::start_shell(&tx, &tool).unwrap();
    tx.commit().unwrap();
    drop(store);
    let mut store = Store::open(&dir.0.join("lab.db")).unwrap();
    let claim =
        crate::kernel::SessionClaim::acquire(store.path.as_deref().unwrap(), root.session.clone())
            .unwrap();
    store.adopt_claim(claim, true).unwrap();
    assert_eq!(
        jobs::list(&store.db, &root.session).unwrap()[0].state,
        JobState::Unknown
    );
    let tx = store.db.transaction().unwrap();
    jobs::finish_shell(&tx, &op, Ok((result("stale worker"), None))).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        jobs::list(&store.db, &root.session).unwrap()[0].state,
        JobState::Unknown
    );
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM entries WHERE operation=?1 AND kind='tool_result'",
                [&op],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn job_queries_bound_input_and_preserve_exact_long_command() {
    let (_dir, store, root, _models) = store::tests::fixture();
    let (_, op, _) = operation(&store, &root, "bash", json!({"command":"λ".repeat(8192)}));
    assert_eq!(
        jobs::tool_input(&store.db, &op).unwrap()["command"],
        "λ".repeat(8192)
    );
    store
        .db
        .execute(
            "UPDATE operations SET input=?2 WHERE id=?1",
            params![op, encode(&json!({"content":"x".repeat(65536)})).unwrap()],
        )
        .unwrap();
    assert!(jobs::tool_input(&store.db, &op).is_err());
    let exact: String = store
        .db
        .query_row("SELECT input FROM operations WHERE id=?1", [&op], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(exact.len() > 65536);
}

#[test]
fn task_batch_rolls_back_every_launch_on_invalid_model() {
    let (_dir, mut store, root, models) = store::tests::fixture();
    let (run, op, _) = operation(&store, &root, "task", json!({}));
    let profile = profile(&store, &root);
    let tx = store.db.transaction().unwrap();
    assert!(delegation::launch_group(
        &tx,
        delegation::GroupRequest {
            operation: &op,
            run: &run,
            thread: &root.thread,
            name: "task",
            input: &json!({"tasks":[{"description":"valid","prompt":"work"},{"description":"bad","prompt":"work","model":"unavailable"}]}),
        },
        &profile,
        &models,
    )
    .is_err());
    drop(tx);
    assert!(children(&store, &op).is_empty());
}

#[test]
fn task_aggregation_retains_successful_siblings_and_restricts_roles() {
    let (_dir, mut store, root, models) = store::tests::fixture();
    let (run, op, _) = operation(&store, &root, "task", json!({}));
    let profile = profile(&store, &root);
    let input = json!({"tasks":[{"description":"one","prompt":"first"},{"description":"two","prompt":"second"}]});
    let tx = store.db.transaction().unwrap();
    assert!(delegation::launch_group(
        &tx,
        delegation::GroupRequest {
            operation: &op,
            run: &run,
            thread: &root.thread,
            name: "task",
            input: &input,
        },
        &profile,
        &models,
    )
    .unwrap()
    .is_none());
    tx.commit().unwrap();
    let ids = children(&store, &op);
    child_done(&mut store, &ids[0], "completed", "kept success");
    child_done(&mut store, &ids[1], "failed", "kept failure");
    let (pending, reports) = delegation::reports(&store.db, &op).unwrap();
    assert!(!pending);
    assert_eq!(reports["status"], "failed");
    assert_eq!(reports["agents"][0]["output"], "kept success");
    assert_eq!(reports["agents"][1]["output"], "kept failure");
    let readable = delegation::readable_reports(&reports.to_string()).unwrap();
    assert_eq!(
        readable,
        "## one · completed\n\nkept success\n\n## two · failed\n\nkept failure"
    );
    for name in ["task", "explore", "spawn_agent", "launch_agent"] {
        assert!(!delegation::allowed("task", name));
        assert!(!delegation::allowed("explore", name));
    }
    assert!(delegation::allowed("task", "read_file"));
}

#[test]
fn stop_authority_is_descendant_only() {
    let (_dir, mut store, root, models) = store::tests::fixture();
    let (run, op, _) = operation(&store, &root, "launch_agent", json!({}));
    let profile = profile(&store, &root);
    let tx = store.db.transaction().unwrap();
    let a = delegation::launch(
        &tx,
        &op,
        &run,
        &root.thread,
        &profile,
        &models,
        Child {
            cwd: None,
            name: "a",
            prompt: "work",
            role: "collaborator",
            subagent_type: None,
            model: None,
            reasoning: None,
            read_only: false,
            blocking: false,
            schema: None,
        },
    )
    .unwrap();
    let b = delegation::launch(
        &tx,
        &op,
        &run,
        &root.thread,
        &profile,
        &models,
        Child {
            cwd: None,
            name: "b",
            prompt: "work",
            role: "collaborator",
            subagent_type: None,
            model: None,
            reasoning: None,
            read_only: false,
            blocking: false,
            schema: None,
        },
    )
    .unwrap();
    assert!(delegation::stop_child(&tx, &a, &b).is_err());
    assert!(delegation::stop_child(&tx, &a, &root.thread).is_err());
    delegation::stop_child(&tx, &root.thread, &a).unwrap();
    assert_eq!(
        tx.query_row("SELECT state FROM agents WHERE thread=?1", [&a], |r| r
            .get::<_, String>(
            0
        ))
        .unwrap(),
        "cancelled"
    );
    tx.commit().unwrap();
}

#[test]
fn external_schemas_rejected() {
    assert!(crate::types::CompiledSchema::compile(
        &json!({"$ref":"https://example.invalid/schema"})
    )
    .is_err());
}

#[test]
fn tiny_progress_chunks_coalesce_into_bounded_spool_rows() {
    let (_dir, mut store, root, _) = store::tests::fixture();
    let (_, op, tool) = operation(
        &store,
        &root,
        "bash",
        json!({"command":"work","run_in_background":true}),
    );
    let tx = store.db.transaction().unwrap();
    let job = jobs::start_shell(&tx, &tool).unwrap();
    tx.commit().unwrap();
    for _ in 0..1024 {
        let (reply, _ack) = oneshot::channel();
        jobs::append(
            &mut store.db,
            jobs::ProgressUpdate {
                operation: op.clone(),
                text: "x".into(),
                reply,
            },
        )
        .unwrap();
    }
    assert_eq!(
        store
            .db
            .query_row("SELECT COUNT(*) FROM job_spool WHERE job=?1", [&job], |r| r
                .get::<_, usize>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        jobs::page(&store.db, &job, 0, 24_000).unwrap().text,
        "x".repeat(1024)
    );
}

#[test]
fn relative_permission_grant_is_workspace_anchored_and_rejects_traversal() {
    let (_dir, store, root, _models) = store::tests::fixture();
    let (_, _, tool) = operation(&store, &root, "write_file", json!({"path":"src/main.rs"}));
    let choices = crate::kernel::approvals::choices(&tool, true);
    let grant = choices.iter().find_map(|c| c.grant.clone()).unwrap();
    let expected = std::path::Path::new(&tool.invocation.workspace).join("src/main.rs");
    assert_eq!(grant.path_prefix.as_deref(), expected.to_str());
    let permissions = crate::kernel::PermissionPolicy {
        grants: vec![grant],
        ..Default::default()
    };
    let caps = crate::kernel::ToolCapabilities {
        mutates_workspace: true,
        plan_safe: false,
        ..Default::default()
    };
    let profile = profile(&store, &root);
    assert_eq!(
        crate::kernel::policy::evaluate_in_workspace(
            &Policy::default(),
            &permissions,
            &profile,
            "write_file",
            &tool.invocation.input,
            &caps,
            &tool.invocation.workspace
        ),
        crate::kernel::RuleDecision::Allow
    );
    assert!(crate::kernel::policy::grant_path(&tool.invocation.workspace, "../secret").is_none());
}

#[test]
fn steer_submission_promotes_queued_input_skips_unstarted_approval_and_allows_recall() {
    let (_dir, mut store, root, models) = store::tests::fixture();
    let (_run, op, _tool) = operation(&store, &root, "write_file", json!({"path":"a.rs"}));
    store
        .db
        .execute("UPDATE operations SET state='approval' WHERE id=?1", [&op])
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO decisions(operation,revision,preview,state,options) VALUES(?1,0,'write a.rs','pending','[]')",
            [&op],
        )
        .unwrap();

    let queued = CommandId::new();
    store
        .command(
            &Command::Submit {
                id: queued.clone(),
                thread: root.thread.clone(),
                text: "stop and do B instead".into(),
            },
            &models,
        )
        .unwrap();
    assert_eq!(jobs::queue(&store.db, &root.thread).unwrap().len(), 1);

    store
        .command(
            &Command::SteerSubmission {
                id: CommandId::new(),
                submission: queued.clone(),
            },
            &models,
        )
        .unwrap();

    let (source, state): (String, String) = store
        .db
        .query_row(
            "SELECT source,state FROM submissions WHERE id=?1",
            [&queued],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(source, "steering");
    assert_eq!(state, "queued");
    assert_eq!(
        store
            .db
            .query_row("SELECT state FROM operations WHERE id=?1", [&op], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "cancelled"
    );
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT state FROM decisions WHERE operation=?1",
                [&op],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "stale"
    );

    // Recalling a queued steering submission is also supported cleanly.
    store
        .command(
            &Command::RecallSubmission {
                id: CommandId::new(),
                submission: queued.clone(),
            },
            &models,
        )
        .unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT state FROM submissions WHERE id=?1",
                [&queued],
                |r| { r.get::<_, String>(0) }
            )
            .unwrap(),
        "recalled"
    );
}
