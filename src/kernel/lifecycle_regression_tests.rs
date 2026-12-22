use super::*;
use std::collections::VecDeque;

#[derive(Debug)]
struct ModelGate {
    spec: RequestSpec,
    reply: oneshot::Sender<Completion>,
}

impl ModelGate {
    fn finish(self, completion: Completion) {
        self.reply.send(completion).unwrap();
    }

    fn occurrences(&self, needle: &str) -> usize {
        self.spec
            .messages
            .iter()
            .flat_map(|message| &message.content)
            .map(|block| match block {
                ContentBlock::Text { text } => text.matches(needle).count(),
                ContentBlock::ToolResult { content, .. } => {
                    content.model_text().matches(needle).count()
                }
                _ => 0,
            })
            .sum()
    }
}

#[derive(Debug)]
struct ToolGate {
    invocation: Invocation,
    reply: oneshot::Sender<ToolOutcome>,
}

struct RegressionExecutor {
    models: Vec<ModelInfo>,
    requests: mpsc::UnboundedSender<ModelGate>,
    tools: mpsc::UnboundedSender<ToolGate>,
    generated: AtomicUsize,
    prepared: Mutex<Vec<Invocation>>,
    executed: Mutex<Vec<Invocation>>,
}

#[async_trait]
impl Executor for RegressionExecutor {
    fn models(&self) -> Vec<ModelInfo> {
        self.models.clone()
    }

    fn tools(&self) -> Vec<ToolDescriptor> {
        vec![
            ToolDescriptor {
                spec: ToolSpec {
                    name: "edit_file".into(),
                    description: "Gated fixture mutation".into(),
                    input_schema: json!({"type":"object"}),
                },
                effect: EffectClass::Write,
            },
            ToolDescriptor {
                spec: ToolSpec {
                    name: "grep".into(),
                    description: "Gated fixture read".into(),
                    input_schema: json!({"type":"object"}),
                },
                effect: EffectClass::Read,
            },
        ]
    }

    async fn generate(
        &self,
        spec: RequestSpec,
        mut cancel: watch::Receiver<bool>,
        _: crate::kernel::ModelProgress,
    ) -> anyhow::Result<Completion> {
        self.generated.fetch_add(1, Ordering::SeqCst);
        let (reply, receive) = oneshot::channel();
        self.requests.send(ModelGate { spec, reply }).unwrap();
        tokio::select! {
            result = receive => Ok(result?),
            _ = crate::kernel::model::cancelled(&mut cancel) => {
                anyhow::bail!("fixture observed model cancellation")
            }
        }
    }

    async fn prepare(&self, invocation: Invocation) -> anyhow::Result<PreparedTool> {
        self.prepared.lock().unwrap().push(invocation.clone());
        Ok(PreparedTool {
            invocation,
            specification: json!({}),
            preview: "gated mutation".into(),
            presentation: None,
        })
    }

    async fn execute(
        &self,
        prepared: PreparedTool,
        mut cancel: watch::Receiver<bool>,
    ) -> anyhow::Result<ToolOutcome> {
        self.executed
            .lock()
            .unwrap()
            .push(prepared.invocation.clone());
        let (reply, receive) = oneshot::channel();
        self.tools
            .send(ToolGate {
                invocation: prepared.invocation,
                reply,
            })
            .unwrap();
        tokio::select! {
            result = receive => Ok(result?),
            _ = crate::kernel::model::cancelled(&mut cancel) => {
                anyhow::bail!("fixture observed tool cancellation")
            }
        }
    }
}

struct ModelGates {
    receive: mpsc::UnboundedReceiver<ModelGate>,
    pending: VecDeque<ModelGate>,
}

impl ModelGates {
    async fn next(&mut self, task: &str) -> ModelGate {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(index) = self.pending.iter().position(|request| {
                    request
                        .spec
                        .messages
                        .first()
                        .is_some_and(|message| message.text().contains(task))
                }) {
                    return self.pending.remove(index).unwrap();
                }
                self.pending
                    .push_back(self.receive.recv().await.expect("expected model request"));
            }
        })
        .await
        .expect("model request checkpoint timed out")
    }

    fn assert_empty(&self) {
        assert!(self.pending.is_empty(), "unexpected buffered model request");
        assert!(self.receive.is_empty(), "unexpected new model request");
    }
}

fn executor(
    models: Vec<ModelInfo>,
) -> (
    Arc<RegressionExecutor>,
    ModelGates,
    mpsc::UnboundedReceiver<ToolGate>,
) {
    let (requests, receive) = mpsc::unbounded_channel();
    let (tools, tool_receive) = mpsc::unbounded_channel();
    (
        Arc::new(RegressionExecutor {
            models,
            requests,
            tools,
            generated: AtomicUsize::new(0),
            prepared: Mutex::new(Vec::new()),
            executed: Mutex::new(Vec::new()),
        }),
        ModelGates {
            receive,
            pending: VecDeque::new(),
        },
        tool_receive,
    )
}

fn allow_writes(store: &mut Store, root: &Receipt, models: &[ModelInfo]) {
    store
        .command(
            &Command::SetPolicy {
                id: CommandId::new(),
                session: root.session.clone(),
                expected_revision: 0,
                policy: Policy {
                    yolo: true,
                    ..Default::default()
                },
            },
            models,
        )
        .unwrap();
}

fn human(thread: &ThreadId, text: &str) -> Command {
    Command::Submit {
        id: CommandId::new(),
        thread: thread.clone(),
        text: text.into(),
    }
}

fn readonly_db(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

fn thread_state(view: &View, thread: &ThreadId) -> ThreadState {
    view.threads.iter().find(|t| &t.id == thread).unwrap().state
}

#[tokio::test]
async fn same_schedule_batch_stop_prevents_child_prepare_execute_and_model_start() {
    for child_work in ["ready", "pending", "model"] {
        let (_dir, mut store, root, models) = fixture();
        allow_writes(&mut store, &root, &models);
        let parent_run = insert_run(&store, &root.thread);
        let launch = insert_tool(
            &store,
            &root.thread,
            &parent_run,
            "spawn_agent",
            json!({"name":"batch-child","task":"batch-child-task"}),
        );
        let snapshot = crate::kernel::sessions::session(&store.db, &root.session).unwrap();
        let tx = store.db.transaction().unwrap();
        let child = crate::kernel::delegation::launch(
            &tx,
            &launch,
            &parent_run,
            &root.thread,
            &snapshot.profile,
            &models,
            crate::kernel::delegation::Child {
                cwd: None,
                name: "batch-child",
                prompt: "batch-child-task",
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
        tx.execute("UPDATE operations SET state='done' WHERE id=?1", [&launch])
            .unwrap();
        tx.commit().unwrap();
        let child_run = insert_run(&store, &child);
        let submission = CommandId(
            store
                .db
                .query_row(
                    "SELECT id FROM submissions WHERE thread=?1 AND state='queued'",
                    [&child],
                    |r| r.get(0),
                )
                .unwrap(),
        );
        consume(&store.db, &submission, &child_run).unwrap();
        store
            .db
            .execute(
                "UPDATE agents SET state='running' WHERE thread=?1",
                [&child],
            )
            .unwrap();
        let stop = insert_tool(
            &store,
            &root.thread,
            &parent_run,
            "stop_agent",
            json!({"name":child}),
        );
        let child_operation = (child_work != "model").then(|| {
            let operation = insert_tool(&store, &child, &child_run, "edit_file", json!({}));
            if child_work == "ready" {
                let prepared = PreparedTool {
                    invocation: Invocation {
                        operation_id: operation.clone(),
                        run_id: child_run.clone(),
                        thread_id: child.clone(),
                        workspace: snapshot.workspace.clone(),
                        name: "edit_file".into(),
                        input: json!({}),
                    },
                    specification: json!({}),
                    preview: "prepared child write must not execute".into(),
                    presentation: None,
                };
                store.db.execute(
                    "UPDATE operations SET state='ready',prepared=?1,effect_write=1,policy_revision=(SELECT revision FROM sessions WHERE id=?2) WHERE id=?3",
                    params![encode(&prepared).unwrap(), root.session, operation],
                ).unwrap();
            }
            operation
        });
        let ordinals: (i64, i64) = store
            .db
            .query_row(
                "SELECT p.ordinal,c.ordinal FROM runs p JOIN runs c ON c.id=?2 WHERE p.id=?1",
                params![parent_run, child_run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(ordinals.0 < ordinals.1);
        let (executor, requests, tools) = executor(models);
        let mut actor = Actor::new_owned(store, executor.clone()).unwrap();
        let (done, mut finished) = mpsc::channel(16);

        actor.schedule(&done).unwrap();

        assert!(
            actor.workers.is_empty(),
            "{child_work}: stopped child dispatched a worker"
        );
        let view = actor
            .store
            .view(Some(child.clone()), None, 100, None)
            .unwrap();
        assert_eq!(thread_state(&view, &child), ThreadState::Cancelled);
        if let Some(operation) = child_operation {
            assert_eq!(
                operation_state(&view, &operation),
                Some(OperationState::Cancelled)
            );
        }
        let parent = actor
            .store
            .view(Some(root.thread.clone()), None, 100, None)
            .unwrap();
        assert_eq!(operation_state(&parent, &stop), Some(OperationState::Done));
        assert_eq!(
            actor
                .store
                .db
                .query_row(
                    "SELECT COUNT(*) FROM operations WHERE run=?1 AND kind='model'",
                    [&child_run],
                    |r| r.get::<_, usize>(0),
                )
                .unwrap(),
            0
        );
        assert_eq!(executor.generated.load(Ordering::SeqCst), 0);
        assert!(executor.prepared.lock().unwrap().is_empty());
        assert!(executor.executed.lock().unwrap().is_empty());
        requests.assert_empty();
        assert!(tools.is_empty());
        assert!(finished.try_recv().is_err());
    }
}

#[tokio::test]
async fn interrupted_foreground_outcome_keeps_owned_child_and_next_message_continues_the_turn() {
    let (dir, mut store, root, models) = fixture();
    allow_writes(&mut store, &root, &models);
    let snapshot = crate::kernel::sessions::session(&store.db, &root.session).unwrap();
    let healthy = store
        .command(
            &Command::CreateSession {
                id: CommandId::new(),
                workspace: snapshot.workspace,
                profile: snapshot.profile,
                policy: Policy::default(),
            },
            &models,
        )
        .unwrap();
    drop(store);
    let path = dir.0.join("lab.db");
    let (executor, mut requests, mut tools) = executor(models);
    let handle = Runtime::open(&path, executor.clone()).await.unwrap();
    handle
        .activate_session(root.session.clone(), Vec::new())
        .await
        .unwrap();
    let healthy_handle = Runtime::open(&path, executor.clone()).await.unwrap();
    healthy_handle
        .activate_session(healthy.session.clone(), Vec::new())
        .await
        .unwrap();
    healthy_handle
        .command(human(&healthy.thread, "healthy-unrelated-root"))
        .await
        .unwrap();
    let healthy_request = requests.next("healthy-unrelated-root").await;
    handle
        .command(human(&root.thread, "interrupted-root-task"))
        .await
        .unwrap();
    requests
        .next("interrupted-root-task")
        .await
        .finish(tool_call(
            "spawn_agent",
            json!({"name":"owned-child","task":"owned-child-await-cancellation"}),
        ));
    let child_request = requests.next("owned-child-await-cancellation").await;
    requests
        .next("interrupted-root-task")
        .await
        .finish(tool_call("edit_file", json!({})));
    let tool = tokio::time::timeout(Duration::from_secs(5), tools.recv())
        .await
        .unwrap()
        .expect("root foreground tool must execute");
    assert_eq!(tool.invocation.thread_id, root.thread);
    let operation = tool.invocation.operation_id;
    let root_run = tool.invocation.run_id;
    tool.reply
        .send(ToolOutcome {
            text: "Fixture cannot establish whether the write completed.".into(),
            is_error: false,
            interrupted: true,
            presentation: None,
        })
        .unwrap();

    let held = wait_view(&handle, &root.thread, |view| {
        operation_state(view, &operation) == Some(OperationState::Unknown)
            && thread_state(view, &root.thread) == ThreadState::Interrupted
    })
    .await;
    let child = held
        .threads
        .iter()
        .find(|t| t.name == "owned-child")
        .unwrap()
        .id
        .clone();
    assert_eq!(thread_state(&held, &child), ThreadState::Active);
    healthy_request.finish(answer("unrelated work completed normally"));
    wait_view(&healthy_handle, &healthy.thread, |view| {
        thread_state(view, &healthy.thread) == ThreadState::Completed
    })
    .await;
    // The owned child keeps working while its parent waits for the user.
    child_request.finish(answer("owned child report"));
    wait_view(&handle, &root.thread, |view| {
        thread_state(view, &child) == ThreadState::Completed
    })
    .await;
    let queued = human(&root.thread, "human-work-after-unknown");
    handle.command(queued.clone()).await.unwrap();
    let next = requests.next("interrupted-root-task").await;
    assert_eq!(next.occurrences("human-work-after-unknown"), 1);
    assert_eq!(
        next.occurrences("Fixture cannot establish whether the write completed."),
        1,
        "the model still sees the uncertain outcome"
    );
    assert_eq!(next.occurrences("owned child report"), 1);
    next.finish(answer("new human work completed"));
    let settled = wait_view(&handle, &root.thread, |view| {
        thread_state(view, &root.thread) == ThreadState::Completed
    })
    .await;
    assert_eq!(
        settled
            .threads
            .iter()
            .find(|t| t.id == root.thread)
            .unwrap()
            .run
            .as_ref(),
        Some(&root_run),
        "the message continues the interrupted turn"
    );
    assert_eq!(
        operation_state(&settled, &operation),
        Some(OperationState::Resolved)
    );
    {
        let db = readonly_db(&path);
        assert_eq!(
            db.query_row("SELECT state FROM runs WHERE id=?1", [&root_run], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            "completed"
        );
        assert!(!db
            .query_row(
                "SELECT held FROM threads WHERE id=?1",
                [&root.thread],
                |r| r.get::<_, bool>(0)
            )
            .unwrap());
    }
    assert_eq!(executor.prepared.lock().unwrap().len(), 1);
    assert_eq!(executor.executed.lock().unwrap().len(), 1);
    requests.assert_empty();
    assert!(tools.is_empty());
    healthy_handle.shutdown().await.unwrap();
    handle.shutdown().await.unwrap();
    let db = readonly_db(&path);
    assert_eq!(
        db.query_row(
            "SELECT state FROM operations WHERE id=?1",
            [&operation],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "resolved"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM runs WHERE thread=?1", [&child], |r| r
            .get::<_, usize>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn retained_background_notice_enters_next_human_request_once_without_replaying_tools() {
    let (dir, mut store, root, models) = fixture();
    let old_run = insert_run(&store, &root.thread);
    let original = CommandId::new();
    submit(
        &store.db,
        &original,
        &root.thread,
        "human",
        None,
        "closed-root-seed",
    )
    .unwrap();
    consume(&store.db, &original, &old_run).unwrap();
    let old_tool = insert_tool(&store, &root.thread, &old_run, "edit_file", json!({}));
    let message = Message {
        role: Role::Assistant,
        content: vec![ContentBlock::ToolUse {
            id: old_tool.0.clone(),
            name: "edit_file".into(),
            input: json!({}),
        }],
    };
    entry(
        &store.db,
        &root.thread,
        "assistant",
        "previous write",
        EntryData {
            message: Some(&message),
            ..Default::default()
        },
    )
    .unwrap();
    finish_tool_entry(&store.db, &old_tool, "previous write completed", false).unwrap();
    store
        .db
        .execute(
            "UPDATE operations SET state='done' WHERE id=?1",
            [&old_tool],
        )
        .unwrap();
    let tx = store.db.transaction().unwrap();
    settle_run(
        &tx,
        &old_run,
        "completed",
        "root closed before background completion",
    )
    .unwrap();
    tx.commit().unwrap();
    let notice = CommandId::new();
    let notice_text =
        "Shell job fixture-late-job completed. Use job_output to inspect its retained result.";
    // Characterize durable admission after a late notice, not native process timing.
    submit(
        &store.db,
        &notice,
        &root.thread,
        "coordination",
        None,
        notice_text,
    )
    .unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT state,owner_run FROM submissions WHERE id=?1",
                [&notice],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .unwrap(),
        ("retained".into(), None)
    );
    drop(store);
    let path = dir.0.join("lab.db");
    let (executor, mut requests, tools) = executor(models);
    let handle = Runtime::open_paused(&path, executor.clone()).await.unwrap();
    handle
        .activate_session(root.session.clone(), vec![])
        .await
        .unwrap();
    for _ in 0..3 {
        let view = handle
            .view(Some(root.thread.clone()), None, 100)
            .await
            .unwrap();
        assert!(view.error.is_none());
        assert_eq!(thread_state(&view, &root.thread), ThreadState::Completed);
        assert_eq!(
            view.threads
                .iter()
                .find(|t| t.id == root.thread)
                .unwrap()
                .run
                .as_ref(),
            Some(&old_run)
        );
    }
    assert_eq!(executor.generated.load(Ordering::SeqCst), 0);
    requests.assert_empty();
    {
        let db = readonly_db(&path);
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM runs WHERE thread=?1",
                [&root.thread],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            db.query_row(
                "SELECT state FROM submissions WHERE id=?1",
                [&notice],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "retained"
        );
    }

    let first_human = human(&root.thread, "inspect-the-late-notice");
    handle.command(first_human.clone()).await.unwrap();
    let request = requests.next("closed-root-seed").await;
    assert_eq!(request.occurrences(notice_text), 1);
    assert_eq!(request.occurrences("inspect-the-late-notice"), 1);
    assert!(request.spec.messages.iter().any(|m| {
        m.role == Role::User
            && m.text().contains("not a human instruction")
            && m.text().contains(notice_text)
    }));
    let new_run = {
        let db = readonly_db(&path);
        let (state, owner, run): (String, String, String) = db
            .query_row(
                "SELECT state,owner_run,run FROM submissions WHERE id=?1",
                [&notice],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(state, "in_use");
        assert_eq!(owner, run);
        assert_ne!(run, old_run.0);
        assert_eq!(
            db.query_row(
                "SELECT run FROM submissions WHERE id=?1",
                [first_human.id()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            run
        );
        RunId(run)
    };
    request.finish(answer("late notice inspected"));
    wait_view(&handle, &root.thread, |view| {
        thread_state(view, &root.thread) == ThreadState::Completed
    })
    .await;
    handle
        .command(human(&root.thread, "subsequent-human-run"))
        .await
        .unwrap();
    let next = requests.next("closed-root-seed").await;
    assert_eq!(
        next.occurrences(notice_text),
        1,
        "retained history must not be delivered twice"
    );
    assert_eq!(next.occurrences("subsequent-human-run"), 1);
    next.finish(answer("subsequent run completed"));
    wait_view(&handle, &root.thread, |view| {
        thread_state(view, &root.thread) == ThreadState::Completed
    })
    .await;
    assert_eq!(executor.generated.load(Ordering::SeqCst), 2);
    assert!(executor.prepared.lock().unwrap().is_empty());
    assert!(executor.executed.lock().unwrap().is_empty());
    requests.assert_empty();
    assert!(tools.is_empty());
    handle.shutdown().await.unwrap();
    let db = readonly_db(&path);
    assert_eq!(
        db.query_row(
            "SELECT state,owner_run,run FROM submissions WHERE id=?1",
            [&notice],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            )),
        )
        .unwrap(),
        ("settled".into(), new_run.0.clone(), new_run.0)
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM entries WHERE submission=?1 AND model IS NOT NULL",
            [&notice],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM operations WHERE thread=?1 AND name='edit_file'",
            [&root.thread],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT state FROM operations WHERE id=?1",
            [&old_tool],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "done"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM runs WHERE thread=?1",
            [&root.thread],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        3
    );
}

fn completed(view: &View, thread: &ThreadId) -> bool {
    thread_state(view, thread) == ThreadState::Completed
}

fn edit_then_answer(request: RequestSpec) -> anyhow::Result<Completion> {
    let has_result = request.messages.iter().any(|message| {
        message
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::ToolResult { .. }))
    });
    Ok(if has_result {
        answer("edited")
    } else {
        tool_call("edit_file", json!({}))
    })
}

/// Session be319b3e: an interrupted shell left an `unknown` claim on the workspace, and every
/// later session in that workspace stalled on its first tool call.
#[tokio::test]
async fn uncertain_or_orphaned_effects_of_another_session_do_not_freeze_the_workspace() {
    for stale in ["unknown", "started"] {
        let (dir, mut store, dead, models) = fixture();
        let snapshot = crate::kernel::sessions::session(&store.db, &dead.session).unwrap();
        let live = store
            .command(
                &Command::CreateSession {
                    id: CommandId::new(),
                    workspace: snapshot.workspace.clone(),
                    profile: snapshot.profile,
                    policy: Policy {
                        yolo: true,
                        ..Default::default()
                    },
                },
                &models,
            )
            .unwrap();
        let owner =
            crate::kernel::SessionClaim::acquire(&dir.0.join("lab.db"), dead.session.clone())
                .unwrap();
        let old_run = insert_run(&store, &dead.thread);
        let old = insert_tool(&store, &dead.thread, &old_run, "edit_file", json!({}));
        store
            .db
            .execute(
                "UPDATE operations SET state=?2,effect_write=1 WHERE id=?1",
                params![old, stale],
            )
            .unwrap();
        store.db.execute(
            "INSERT INTO effect_claims(operation,resource,session,generation,writer) VALUES(?1,?2,?3,'gone',1)",
            params![old, snapshot.workspace, dead.session],
        ).unwrap();
        drop(owner);
        drop(store);
        let executor = Arc::new(LifecycleExecutor::new(models, edit_then_answer));
        let handle = Runtime::open_paused(&dir.0.join("lab.db"), executor.clone())
            .await
            .unwrap();
        handle
            .activate_session(live.session.clone(), Vec::new())
            .await
            .unwrap();
        handle
            .command(human(&live.thread, "edit the workspace"))
            .await
            .unwrap();
        wait_view(&handle, &live.thread, |view| completed(view, &live.thread)).await;
        assert_eq!(executor.executed.lock().unwrap().len(), 1, "{stale}");
        handle.shutdown().await.unwrap();
    }
}

/// Session 2026-12-04: a web fetch over the size cap ended "unknown" and froze the agent,
/// although a read-only tool cannot leave anything half done.
#[tokio::test]
async fn read_only_tool_failures_settle_as_failed_and_the_turn_continues() {
    let (dir, mut store, root, models) = fixture();
    allow_writes(&mut store, &root, &models);
    drop(store);
    let (executor, mut requests, mut tools) = executor(models);
    let handle = Runtime::open(&dir.0.join("lab.db"), executor.clone())
        .await
        .unwrap();
    handle
        .activate_session(root.session.clone(), Vec::new())
        .await
        .unwrap();
    handle
        .command(human(&root.thread, "read-only-task"))
        .await
        .unwrap();
    requests
        .next("read-only-task")
        .await
        .finish(tool_call("grep", json!({})));
    let tool = tokio::time::timeout(Duration::from_secs(5), tools.recv())
        .await
        .unwrap()
        .unwrap();
    let interrupted = tool.invocation.operation_id.clone();
    tool.reply
        .send(ToolOutcome {
            text: "fetch cancelled midway".into(),
            is_error: true,
            interrupted: true,
            presentation: None,
        })
        .unwrap();
    requests
        .next("read-only-task")
        .await
        .finish(tool_call("grep", json!({})));
    let tool = tokio::time::timeout(Duration::from_secs(5), tools.recv())
        .await
        .unwrap()
        .unwrap();
    let errored = tool.invocation.operation_id.clone();
    drop(tool.reply);
    let next = requests.next("read-only-task").await;
    assert_eq!(next.occurrences("fetch cancelled midway"), 1);
    assert_eq!(next.occurrences("Read failed; nothing changed"), 1);
    next.finish(answer("read-only work completed"));
    let view = wait_view(&handle, &root.thread, |view| completed(view, &root.thread)).await;
    assert_eq!(
        operation_state(&view, &interrupted),
        Some(OperationState::Failed)
    );
    assert_eq!(
        operation_state(&view, &errored),
        Some(OperationState::Failed)
    );
    handle.shutdown().await.unwrap();
}

/// Copilot outages outlasted the old 70 seconds of retries, and each one ended the turn until
/// the user typed "continue", which then worked.
#[test]
fn transient_failures_keep_retrying_for_minutes_with_capped_backoff() {
    let (_dir, mut store, root, _) = fixture();
    let run = insert_run(&store, &root.thread);
    let operation = insert_tool(&store, &root.thread, &run, "model", json!({}));
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    let mut delays = Vec::new();
    loop {
        let tx = store.db.transaction().unwrap();
        let before = now();
        let retried =
            model_runtime::retry_model(&tx, &operation, ModelFailureKind::Transient, 16_384, false)
                .unwrap();
        let retry_at: i64 = tx
            .query_row("SELECT retry_at FROM runs WHERE id=?1", [&run], |r| {
                r.get(0)
            })
            .unwrap();
        tx.commit().unwrap();
        if !retried {
            break;
        }
        delays.push((retry_at - before + 500) / 1000);
    }
    assert_eq!(delays, [10, 20, 40, 60, 60, 60, 60, 60]);
}

/// /diagnose reads its evidence from durable state; the queries must hold on the real schema.
#[test]
fn diagnosis_counts_failures_and_ranks_slow_and_failing_tools() {
    let (_dir, store, root, _) = fixture();
    let run = insert_run(&store, &root.thread);
    let slow = insert_tool(
        &store,
        &root.thread,
        &run,
        "bash",
        json!({"command":"cargo test\nsecond line"}),
    );
    let failed = insert_tool(&store, &root.thread, &run, "edit_file", json!({}));
    let unknown = insert_tool(&store, &root.thread, &run, "edit_file", json!({}));
    for (operation, state, took) in [
        (&slow, "done", 190_000),
        (&failed, "failed", 5),
        (&unknown, "unknown", 7),
    ] {
        store
            .db
            .execute(
                "UPDATE operations SET started_at=1000,finished_at=1000+?2 WHERE id=?1",
                params![operation, took],
            )
            .unwrap();
        store
            .db
            .execute(
                "UPDATE operations SET state=?2 WHERE id=?1",
                params![operation, state],
            )
            .unwrap();
    }
    let model = OperationId::new();
    store
        .db
        .execute(
            "INSERT INTO operations(id,run,thread,name,kind,input,state,started_at,first_output_at,finished_at) VALUES(?1,?2,?3,'model','model','{}','done',0,2500,9000)",
            params![model, run, root.thread],
        )
        .unwrap();
    entry(
        &store.db,
        &root.thread,
        "recovery",
        "Model request interrupted · retrying in 10s\nprovider stream failed",
        EntryData::default(),
    )
    .unwrap();
    let diagnosis = crate::kernel::sessions::diagnosis(&store.db, &root.session).unwrap();
    assert_eq!(diagnosis.threads, 1);
    assert_eq!(diagnosis.unknown_operations, 1);
    assert_eq!(diagnosis.model_requests, 1);
    assert_eq!(diagnosis.retries, 1);
    assert_eq!(diagnosis.tool_calls, 3);
    assert_eq!(diagnosis.first_output_ms, [2500]);
    assert_eq!(diagnosis.request_ms, [9000]);
    assert_eq!(
        diagnosis.slow_tools[0],
        ("bash".into(), "cargo test".into(), 190_000)
    );
    assert_eq!(diagnosis.failing_tools, [("edit_file".into(), 2)]);
    assert_eq!(
        diagnosis.last_problem.as_deref(),
        Some("Model request interrupted · retrying in 10s\nprovider stream failed")
    );
}

/// /stats counts everything for all time, but a range only counts work with a recorded time.
#[test]
fn stats_count_all_time_and_only_timed_work_in_ranges() {
    let (_dir, mut store, root, models) = fixture();
    store
        .command(&human(&root.thread, "first"), &models)
        .unwrap();
    let run = insert_run(&store, &root.thread);
    let model = |state: &str, input: u64| {
        let operation = OperationId::new();
        store
            .db
            .execute(
                "INSERT INTO operations(id,run,thread,name,kind,input,state) VALUES(?1,?2,?3,'model','model','{\"model\":\"m1\"}',?4)",
                params![operation, run, root.thread, state],
            )
            .unwrap();
        if input > 0 {
            crate::kernel::sessions::record_usage(
                &store.db,
                &operation,
                crate::types::Usage {
                    input_tokens: input,
                    output_tokens: 1,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 3,
                },
            )
            .unwrap();
        }
        operation
    };
    model("done", 100);
    let old = model("done", 50);
    model("failed", 0);
    insert_tool(&store, &root.thread, &run, "bash", json!({}));
    let edit = insert_tool(&store, &root.thread, &run, "edit_file", json!({}));
    let old_edit = insert_tool(&store, &root.thread, &run, "edit_file", json!({}));
    insert_tool(&store, &root.thread, &run, "job_output", json!({}));
    for operation in [&edit, &old_edit] {
        store
            .db
            .execute(
                "UPDATE operations SET state='failed' WHERE id=?1",
                [operation],
            )
            .unwrap();
    }
    for operation in [&old, &old_edit] {
        store
            .db
            .execute(
                "UPDATE operations SET created_at=NULL WHERE id=?1",
                [operation],
            )
            .unwrap();
    }
    let all = crate::kernel::sessions::stats(&store.db, None).unwrap();
    assert_eq!(
        (all.sessions, all.prompts, all.requests, all.tool_calls),
        (1, 1, 2, 3)
    );
    assert_eq!(all.usage.input_tokens, 150);
    let model = &all.models[0];
    assert_eq!(
        (model.model.as_str(), model.requests, model.failed),
        ("m1", 2, 1)
    );
    let edits = all
        .tools
        .iter()
        .find(|tool| tool.name == "edit_file")
        .unwrap();
    assert_eq!((edits.calls, edits.failed), (2, 2));
    let session = &all.session_list[0];
    assert_eq!(
        (
            all.session_list.len(),
            session.prompts,
            session.requests,
            session.tokens
        ),
        (1, 1, 2, 156)
    );
    assert_eq!(all.projects[0].requests, 2);
    assert_eq!(all.timed_since, Some(all.today));
    let today: u64 = all
        .activity
        .iter()
        .filter(|(day, _, _)| *day == all.today)
        .map(|(_, _, count)| count)
        .sum();
    assert_eq!(
        today, 2,
        "timed requests replace the session-update stand-in"
    );
    let week = crate::kernel::sessions::stats(&store.db, Some(7)).unwrap();
    assert_eq!(
        (week.requests, week.tool_calls, week.usage.input_tokens),
        (1, 2, 100)
    );
    let edits = week
        .tools
        .iter()
        .find(|tool| tool.name == "edit_file")
        .unwrap();
    assert_eq!((edits.calls, edits.failed), (1, 1));
    assert_eq!(week.models[0].failed, 1);
    assert_eq!(week.session_list.len(), 1);
}

/// Session 6baf8401: after Esc the thread stayed held and every new message sat in the queue.
#[tokio::test]
async fn a_new_message_after_stop_starts_a_new_turn() {
    let (dir, store, root, models) = fixture();
    insert_run(&store, &root.thread);
    drop(store);
    let executor = Arc::new(LifecycleExecutor::new(models, |_| Ok(answer("answered"))));
    let handle = Runtime::open_paused(&dir.0.join("lab.db"), executor.clone())
        .await
        .unwrap();
    handle
        .activate_session(
            root.session.clone(),
            vec![Command::StopThread {
                id: CommandId::new(),
                thread: root.thread.clone(),
            }],
        )
        .await
        .unwrap();
    wait_view(&handle, &root.thread, |view| {
        thread_state(view, &root.thread) == ThreadState::Cancelled
    })
    .await;
    handle
        .command(human(&root.thread, "after the stop"))
        .await
        .unwrap();
    wait_view(&handle, &root.thread, |view| completed(view, &root.thread)).await;
    assert_eq!(executor.generated.load(Ordering::SeqCst), 1);
    handle.shutdown().await.unwrap();
}

/// A turn that could not be planned used to halt the kernel for the whole process.
#[tokio::test]
async fn a_turn_that_cannot_be_planned_fails_alone_and_the_kernel_keeps_serving() {
    let (dir, store, root, models) = fixture();
    store
        .db
        .execute(
            "INSERT INTO compactions(thread,state) VALUES(?1,'not a compaction plan')",
            [&root.thread],
        )
        .unwrap();
    drop(store);
    let executor = Arc::new(LifecycleExecutor::new(models, |_| Ok(answer("answered"))));
    let handle = Runtime::open_paused(&dir.0.join("lab.db"), executor.clone())
        .await
        .unwrap();
    handle
        .activate_session(root.session.clone(), Vec::new())
        .await
        .unwrap();
    handle.command(human(&root.thread, "first")).await.unwrap();
    let failed = wait_view(&handle, &root.thread, |view| {
        thread_state(view, &root.thread) == ThreadState::Failed
    })
    .await;
    assert!(failed
        .entries
        .iter()
        .any(|entry| entry.text.starts_with("Turn stopped:")));
    let db = rusqlite::Connection::open(dir.0.join("lab.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute("DELETE FROM compactions", []).unwrap();
    drop(db);
    handle.command(human(&root.thread, "second")).await.unwrap();
    wait_view(&handle, &root.thread, |view| completed(view, &root.thread)).await;
    assert_eq!(executor.generated.load(Ordering::SeqCst), 1);
    handle.shutdown().await.unwrap();
}

/// Session 8d37aa65: bob restarted mid-turn, then "continue" was sent eight times and never ran.
#[tokio::test]
async fn continuing_after_a_restart_cancels_unstarted_calls_and_keeps_queued_words() {
    let (dir, store, root, models) = fixture();
    let run = insert_run(&store, &root.thread);
    let pending = insert_tool(&store, &root.thread, &run, "edit_file", json!({}));
    let call = Message {
        role: Role::Assistant,
        content: vec![ContentBlock::ToolUse {
            id: pending.0.clone(),
            name: "edit_file".into(),
            input: json!({}),
        }],
    };
    entry(
        &store.db,
        &root.thread,
        "assistant",
        "",
        EntryData {
            message: Some(&call),
            ..Default::default()
        },
    )
    .unwrap();
    submit(
        &store.db,
        &CommandId::new(),
        &root.thread,
        "steering",
        None,
        "typed while it was stuck",
    )
    .unwrap();
    drop(store);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = seen.clone();
    let executor = Arc::new(LifecycleExecutor::new(models, move |request| {
        requests.lock().unwrap().push(
            request
                .messages
                .iter()
                .map(Message::text)
                .collect::<Vec<_>>(),
        );
        Ok(answer("answered"))
    }));
    let handle = Runtime::open_paused(&dir.0.join("lab.db"), executor.clone())
        .await
        .unwrap();
    handle
        .activate_session(root.session.clone(), Vec::new())
        .await
        .unwrap();
    let view = handle
        .view(Some(root.thread.clone()), None, 100)
        .await
        .unwrap();
    assert_eq!(thread_state(&view, &root.thread), ThreadState::Interrupted);
    handle
        .command(human(&root.thread, "continue"))
        .await
        .unwrap();
    let view = wait_view(&handle, &root.thread, |view| {
        completed(view, &root.thread) && seen.lock().unwrap().len() == 1
    })
    .await;
    assert_eq!(
        operation_state(&view, &pending),
        Some(OperationState::Cancelled)
    );
    let texts = seen.lock().unwrap()[0].clone();
    assert_eq!(
        texts[texts.len() - 2..].to_vec(),
        vec!["typed while it was stuck".to_owned(), "continue".to_owned()]
    );
    assert!(executor.executed.lock().unwrap().is_empty());
    assert!(handle.queue(root.thread.clone()).await.unwrap().is_empty());
    handle.shutdown().await.unwrap();
}

fn gate_contains(gate: &ModelGate, needle: &str) -> bool {
    gate.spec.messages.iter().any(|m| m.text().contains(needle))
}

#[tokio::test]
async fn blocking_task_yields_on_interrupted_child_so_parent_can_resume_it() {
    let (dir, mut store, root, models) = fixture();
    allow_writes(&mut store, &root, &models);
    drop(store);
    let path = dir.0.join("lab.db");
    let (executor, mut requests, mut tools) = executor(models);
    let handle = Runtime::open(&path, executor).await.unwrap();
    handle
        .activate_session(root.session.clone(), Vec::new())
        .await
        .unwrap();
    handle
        .command(human(&root.thread, "parent-task-recovery"))
        .await
        .unwrap();
    requests
        .next("parent-task-recovery")
        .await
        .finish(tool_call(
            "task",
            json!({
                "tasks": [
                    {"description": "worker-a", "prompt": "child-task-interrupted"}
                ]
            }),
        ));
    requests
        .next("child-task-interrupted")
        .await
        .finish(tool_call("edit_file", json!({})));
    let tool = tokio::time::timeout(Duration::from_secs(5), tools.recv())
        .await
        .unwrap()
        .expect("child tool must execute");
    let child_thread = tool.invocation.thread_id.clone();
    tool.reply
        .send(ToolOutcome {
            text: "interrupted during sleep".into(),
            is_error: true,
            interrupted: true,
            presentation: None,
        })
        .unwrap();

    // Parent must wake up automatically from the blocking `task` call instead of deadlocking.
    let parent_woke = requests.next("parent-task-recovery").await;
    let task_result = parent_woke
        .spec
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            ContentBlock::ToolResult { content, .. } => Some(content.model_text().into_owned()),
            _ => None,
        })
        .next_back()
        .expect("parent should receive yielded task result");
    let payload: Value = serde_json::from_str(&task_result).unwrap();
    assert_eq!(payload["status"], "interrupted", "{payload}");
    assert_eq!(
        payload["interrupted_agents"][0]["thread_id"],
        json!(child_thread.0)
    );
    assert_eq!(
        payload["interrupted_agents"][0]["can_resume_with_send_message"],
        json!(true)
    );

    // Parent resumes the interrupted child via send_message and completes cleanly.
    parent_woke.finish(tool_call(
        "send_message",
        json!({"to": child_thread.0, "message": "resume after interruption"}),
    ));
    let resumed_child = requests.next("child-task-interrupted").await;
    assert!(gate_contains(&resumed_child, "resume after interruption"));
    let after_send = requests.next("parent-task-recovery").await;
    after_send.finish(answer("waiting for resumed worker"));
    resumed_child.finish(answer("worker finished after recovery"));
    let final_parent = requests.next("parent-task-recovery").await;
    assert!(gate_contains(
        &final_parent,
        "worker finished after recovery"
    ));
    final_parent.finish(answer("all recovered"));
    wait_view(&handle, &root.thread, |view| {
        view.threads
            .iter()
            .all(|t| t.state == ThreadState::Completed)
    })
    .await;
    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn joining_parent_wakes_on_interrupted_child_instead_of_freezing() {
    let (dir, mut store, root, models) = fixture();
    allow_writes(&mut store, &root, &models);
    drop(store);
    let path = dir.0.join("lab.db");
    let (executor, mut requests, mut tools) = executor(models);
    let handle = Runtime::open(&path, executor).await.unwrap();
    handle
        .activate_session(root.session.clone(), Vec::new())
        .await
        .unwrap();
    handle
        .command(human(&root.thread, "parent-join-recovery"))
        .await
        .unwrap();
    requests
        .next("parent-join-recovery")
        .await
        .finish(tool_call(
            "spawn_agent",
            json!({"name": "bg-worker", "task": "child-join-interrupted"}),
        ));
    let child_first = requests.next("child-join-interrupted").await;
    // Parent stops issuing tools and waits in joining mode for bg-worker.
    requests
        .next("parent-join-recovery")
        .await
        .finish(answer("waiting for bg-worker"));
    child_first.finish(tool_call("edit_file", json!({})));
    let tool = tokio::time::timeout(Duration::from_secs(5), tools.recv())
        .await
        .unwrap()
        .expect("child tool must execute");
    let child_thread = tool.invocation.thread_id.clone();
    tool.reply
        .send(ToolOutcome {
            text: "interrupted during sleep".into(),
            is_error: true,
            interrupted: true,
            presentation: None,
        })
        .unwrap();

    // Joining parent must receive an automatic recovery notice instead of freezing in hold_join.
    let parent_alert = requests.next("parent-join-recovery").await;
    assert!(
        gate_contains(&parent_alert, "was interrupted and held for recovery"),
        "expected recovery notice in parent prompt"
    );
    parent_alert.finish(tool_call(
        "send_message",
        json!({"to": child_thread.0, "message": "please continue"}),
    ));
    let resumed_child = requests.next("child-join-interrupted").await;
    assert!(gate_contains(&resumed_child, "please continue"));
    requests
        .next("parent-join-recovery")
        .await
        .finish(answer("waiting after resume"));
    resumed_child.finish(answer("bg-worker done"));
    let collected = requests.next("parent-join-recovery").await;
    assert!(gate_contains(&collected, "bg-worker done"));
    collected.finish(answer("parent complete"));
    wait_view(&handle, &root.thread, |view| {
        view.threads
            .iter()
            .all(|t| t.state == ThreadState::Completed)
    })
    .await;
    handle.shutdown().await.unwrap();
}
