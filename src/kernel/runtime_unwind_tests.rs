use super::*;
use crate::kernel::store::tests::fixture;
use crate::kernel::ThreadState;
use async_trait::async_trait;

/// Answers every request with "reply to <last message>" and records the
/// message texts the model was sent.
struct Echo {
    requests: Mutex<Vec<Vec<String>>>,
}

#[async_trait]
impl Executor for Echo {
    fn models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "test".into(),
            context_window: 10_000_000,
        }]
    }
    fn tools(&self) -> Vec<ToolDescriptor> {
        Vec::new()
    }
    async fn generate(
        &self,
        request: RequestSpec,
        _: watch::Receiver<bool>,
        _: crate::kernel::ModelProgress,
    ) -> anyhow::Result<Completion> {
        let texts: Vec<String> = request.messages.iter().map(Message::text).collect();
        let last = texts.last().cloned().unwrap_or_default();
        self.requests.lock().unwrap().push(texts);
        Ok(Completion {
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: format!("reply to {last}"),
                }],
            },
            stop_reason: StopReason::EndTurn,
            usage: Default::default(),
        })
    }
    async fn prepare(&self, _: Invocation) -> anyhow::Result<PreparedTool> {
        unreachable!()
    }
    async fn execute(
        &self,
        _: PreparedTool,
        _: watch::Receiver<bool>,
    ) -> anyhow::Result<ToolOutcome> {
        unreachable!()
    }
}

async fn turn(handle: &Handle, thread: &ThreadId, text: &str) {
    let mut updates = handle.subscribe();
    handle
        .command(Command::Submit {
            id: CommandId::new(),
            thread: thread.clone(),
            text: text.into(),
        })
        .await
        .unwrap();
    let reply = format!("reply to {text}");
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            updates.borrow_and_update();
            let view = handle.view(Some(thread.clone()), None, 200).await.unwrap();
            if view.entries.iter().any(|entry| entry.text == reply)
                && view
                    .threads
                    .iter()
                    .any(|item| &item.id == thread && item.state == ThreadState::Completed)
            {
                return;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .expect("turn did not finish");
}

async fn unwind(handle: &Handle, thread: &ThreadId) -> anyhow::Result<String> {
    handle
        .command(Command::Unwind {
            id: CommandId::new(),
            thread: thread.clone(),
        })
        .await
        .map(|receipt| receipt.detail)
}

async fn transcript(handle: &Handle, thread: &ThreadId) -> Vec<String> {
    let view = handle.view(Some(thread.clone()), None, 200).await.unwrap();
    view.entries.into_iter().map(|entry| entry.text).collect()
}

#[tokio::test]
async fn unwind_pops_the_last_turn_from_transcript_and_model_context() {
    let (dir, store, receipt, _) = fixture();
    drop(store);
    let executor = Arc::new(Echo {
        requests: Mutex::new(Vec::new()),
    });
    let handle = Runtime::open(&dir.0.join("lab.db"), executor.clone())
        .await
        .unwrap();
    handle
        .activate_session(receipt.session.clone(), Vec::new())
        .await
        .unwrap();
    let thread = &receipt.thread;
    let empty = unwind(&handle, thread).await.unwrap_err();
    assert!(format!("{empty:#}").contains("no message to unwind"));

    turn(&handle, thread, "first").await;
    turn(&handle, thread, "second").await;
    let before = handle.context(thread.clone()).await.unwrap();
    assert_eq!(unwind(&handle, thread).await.unwrap(), "second");
    let after = handle.context(thread.clone()).await.unwrap();
    assert_eq!(after.message_count, 2);
    assert!(after.revision > before.revision);
    let entries = transcript(&handle, thread).await;
    assert!(entries.contains(&"first".to_string()));
    assert!(entries.contains(&"reply to first".to_string()));
    assert!(!entries.iter().any(|text| text.contains("second")));

    turn(&handle, thread, "third").await;
    let requests = executor.requests.lock().unwrap().clone();
    let last = requests.last().unwrap();
    assert!(last.iter().any(|text| text == "first"));
    assert!(last.iter().any(|text| text == "reply to first"));
    assert!(!last.iter().any(|text| text.contains("second")));
    assert_eq!(last.last().unwrap(), "third");

    assert_eq!(unwind(&handle, thread).await.unwrap(), "third");
    assert_eq!(unwind(&handle, thread).await.unwrap(), "first");
    assert!(transcript(&handle, thread)
        .await
        .iter()
        .all(|text| !text.contains("first") && !text.contains("third")));
    assert_eq!(
        handle.context(thread.clone()).await.unwrap().message_count,
        0
    );

    turn(&handle, thread, "fourth").await;
    let context = handle.context(thread.clone()).await.unwrap();
    handle
        .command(Command::ClearContext {
            id: CommandId::new(),
            thread: thread.clone(),
            expected_epoch: context.epoch,
        })
        .await
        .unwrap();
    let cleared = unwind(&handle, thread).await.unwrap_err();
    assert!(format!("{cleared:#}").contains("compacted or cleared"));
    assert!(transcript(&handle, thread)
        .await
        .contains(&"fourth".to_string()));
    handle.shutdown().await.unwrap();
}

#[test]
fn unwind_refuses_while_a_turn_runs() {
    let (_dir, mut store, receipt, models) = fixture();
    store
        .db
        .execute(
            "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'active')",
            params![RunId::new(), receipt.thread],
        )
        .unwrap();
    let error = store
        .command(
            &Command::Unwind {
                id: CommandId::new(),
                thread: receipt.thread.clone(),
            },
            &models,
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("finish or stop"));
}
