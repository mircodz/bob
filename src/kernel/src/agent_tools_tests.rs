use super::*;

fn tool_result(request: &Request, call: &str) -> String {
    request
        .spec
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                ..
            } if tool_use_id == call => Some(content.model_text().into_owned()),
            _ => None,
        })
        .next_back()
        .unwrap_or_else(|| panic!("no result for {call}"))
}

fn thread_named(db: &rusqlite::Connection, name: &str) -> ThreadId {
    ThreadId(
        db.query_row("SELECT id FROM threads WHERE name=?1", [name], |r| r.get(0))
            .unwrap(),
    )
}

async fn all_completed(handle: &Handle, root: &ThreadId) {
    wait_view(handle, root, |view| {
        view.threads
            .iter()
            .all(|thread| thread.state == ThreadState::Completed)
    })
    .await;
}

#[tokio::test]
async fn read_agent_pages_a_report_from_an_earlier_turn() {
    let (dir, store, root, models) = fixture();
    drop(store);
    let path = dir.0.join("lab.db");
    let (handle, mut requests) = gated(models, &path).await;
    begin(&handle, &root).await;
    let first = requests.next("root-owned-fixture").await;
    let tools: Vec<_> = first.spec.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(tools.contains(&"read_agent"));
    assert!(!tools.contains(&"wait_agent") && !tools.contains(&"launch_agent"));
    first.finish(launch("helper", "paged-helper-fixture"));
    let report = format!("{}REPORT-TAIL", "x".repeat(20 * 1024));
    requests
        .next("paged-helper-fixture")
        .await
        .finish(answer(&report));
    // The report arrives in whichever root request follows the helper's end.
    let mut delivered = requests.next("root-owned-fixture").await;
    while !delivered.contains("offset=16384") {
        delivered.finish(answer("waiting for the helper"));
        delivered = requests.next("root-owned-fixture").await;
    }
    delivered.finish(answer("first turn done"));
    all_completed(&handle, &root.thread).await;

    handle
        .command(Command::Submit {
            id: CommandId::new(),
            thread: root.thread.clone(),
            text: "read the helper again".into(),
        })
        .await
        .unwrap();
    requests
        .next("root-owned-fixture")
        .await
        .finish(tool_call("read_agent", json!({"agent":"helper"})));
    let page = requests.next("root-owned-fixture").await;
    let first_page = tool_result(&page, "call-read_agent");
    assert!(first_page.contains("completed"), "{first_page}");
    assert!(!first_page.contains("REPORT-TAIL"));
    assert!(first_page.contains("offset=16384"), "{first_page}");
    page.finish(tool_call(
        "read_agent",
        json!({"agent":"helper","offset":16384}),
    ));
    let rest = requests.next("root-owned-fixture").await;
    let second_page = tool_result(&rest, "call-read_agent");
    assert!(second_page.contains("REPORT-TAIL"), "{second_page}");
    assert!(!second_page.contains("report continues"));
    rest.finish(answer("read it"));
    all_completed(&handle, &root.thread).await;
    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn read_agent_without_waiting_returns_the_latest_progress() {
    let (dir, store, root, models) = fixture();
    drop(store);
    let path = dir.0.join("lab.db");
    let (handle, mut requests) = gated(models, &path).await;
    begin(&handle, &root).await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(launch("helper", "progress-helper-fixture"));
    requests
        .next("progress-helper-fixture")
        .await
        .finish(say_and_call(
            "halfway: the parser handles quoted keys",
            "list_agents",
            json!({}),
        ));
    let helper = requests.next("progress-helper-fixture").await;
    requests.next("root-owned-fixture").await.finish(tool_call(
        "read_agent",
        json!({"agent":"helper","timeout":0}),
    ));
    let snapshot = requests.next("root-owned-fixture").await;
    let result = tool_result(&snapshot, "call-read_agent");
    assert!(result.contains("still working"), "{result}");
    assert!(
        result.contains("halfway: the parser handles quoted keys"),
        "{result}"
    );
    snapshot.finish(answer("the helper is still going"));
    helper.finish(answer("helper final report"));
    let collected = requests.next("root-owned-fixture").await;
    assert!(collected.contains("helper final report"));
    collected.finish(answer("done"));
    all_completed(&handle, &root.thread).await;
    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn read_agent_waits_for_the_report_and_collects_it_once() {
    let (dir, store, root, models) = fixture();
    drop(store);
    let path = dir.0.join("lab.db");
    let (handle, mut requests) = gated(models, &path).await;
    begin(&handle, &root).await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(launch("helper", "awaited-helper-fixture"));
    let helper = requests.next("awaited-helper-fixture").await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(tool_call("read_agent", json!({"agent":"helper"})));
    wait_view(&handle, &root.thread, |view| {
        view.operations
            .iter()
            .any(|o| o.name == "read_agent" && o.state == OperationState::Waiting)
    })
    .await;
    helper.finish(answer("helper final report text"));
    let collected = requests.next("root-owned-fixture").await;
    assert!(tool_result(&collected, "call-read_agent").contains("helper final report text"));
    collected.finish(answer("done"));
    all_completed(&handle, &root.thread).await;
    handle.shutdown().await.unwrap();
    let db = readonly_db(&path);
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM coordination WHERE kind='completion'",
            [],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        0,
        "the waiting read collected the report, so it is not delivered again"
    );
}

#[tokio::test]
async fn a_message_resumes_a_child_its_parent_stopped() {
    let (dir, store, root, models) = fixture();
    drop(store);
    let path = dir.0.join("lab.db");
    let (handle, mut requests) = gated(models, &path).await;
    begin(&handle, &root).await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(launch("helper", "resumable-helper-fixture"));
    let _interrupted = requests.next("resumable-helper-fixture").await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(tool_call("stop_agent", json!({"name":"helper"})));
    let stopped = requests.next("root-owned-fixture").await;
    reach_state(&handle, &root.thread, "helper", ThreadState::Cancelled).await;
    stopped.finish(tool_call(
        "send_message",
        json!({"to":"helper","message":"continue with step two"}),
    ));
    let resumed = requests.next("resumable-helper-fixture").await;
    assert!(resumed.contains("continue with step two"));
    let acknowledged = requests.next("root-owned-fixture").await;
    let result = tool_result(&acknowledged, "call-send_message");
    assert!(result.starts_with("Resumed"), "{result}");
    acknowledged.finish(answer("waiting for the helper"));
    resumed.finish(answer("step two done"));
    let collected = requests.next("root-owned-fixture").await;
    assert!(collected.contains("step two done"));
    collected.finish(answer("done"));
    all_completed(&handle, &root.thread).await;
    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_child_the_user_stopped_stays_stopped_until_the_user_resumes_it() {
    let (dir, store, root, models) = fixture();
    drop(store);
    let path = dir.0.join("lab.db");
    let (handle, mut requests) = gated(models, &path).await;
    let db = readonly_db(&path);
    begin(&handle, &root).await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(launch("helper", "user-stopped-helper-fixture"));
    let _interrupted = requests.next("user-stopped-helper-fixture").await;
    let parent = requests.next("root-owned-fixture").await;
    let helper = thread_named(&db, "helper");
    stop(&handle, &helper).await;
    parent.finish(tool_call(
        "send_message",
        json!({"to":"helper","message":"keep going anyway"}),
    ));
    let refused = requests.next("root-owned-fixture").await;
    assert!(tool_result(&refused, "call-send_message").contains("recipient_stopped_by_user"));
    assert!(refused.contains("Stopped by the user"));
    refused.finish(answer("asked the user"));
    wait_view(&handle, &root.thread, |view| {
        view.threads
            .iter()
            .any(|t| t.id == root.thread && t.state == ThreadState::Completed)
    })
    .await;
    handle
        .command(Command::Submit {
            id: CommandId::new(),
            thread: helper.clone(),
            text: "the user says continue".into(),
        })
        .await
        .unwrap();
    let resumed = requests.next("user-stopped-helper-fixture").await;
    assert!(resumed.contains("the user says continue"));
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM coordination WHERE kind='user_stop'",
            [],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        0
    );
    resumed.finish(answer("resumed by the user"));
    reach_state(&handle, &root.thread, "helper", ThreadState::Completed).await;
    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn wait_message_gives_up_after_its_timeout() {
    let (dir, store, root, models) = fixture();
    drop(store);
    let path = dir.0.join("lab.db");
    let (handle, mut requests) = gated(models, &path).await;
    begin(&handle, &root).await;
    requests
        .next("root-owned-fixture")
        .await
        .finish(launch("child", "timeout-child-fixture"));
    let child = requests.next("timeout-child-fixture").await;
    let parent = requests.next("root-owned-fixture").await;
    let started = Instant::now();
    child.finish(tool_call(
        "wait_message",
        json!({"from":root.thread,"timeout":1}),
    ));
    let timed_out = requests.next("timeout-child-fixture").await;
    assert!(started.elapsed() >= Duration::from_secs(1));
    let output: Value =
        serde_json::from_str(&tool_result(&timed_out, "call-wait_message")).unwrap();
    assert_eq!(output["status"], "timeout");
    handle
        .command(Command::StopThread {
            id: CommandId::new(),
            thread: root.thread.clone(),
        })
        .await
        .unwrap();
    drop(timed_out);
    drop(parent);
    handle.shutdown().await.unwrap();
}
