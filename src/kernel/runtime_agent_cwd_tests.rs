use super::*;

fn git(cwd: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(cwd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", cwd.join("no-config"))
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

#[tokio::test]
async fn spawn_agent_scopes_prompts_and_tools_to_registered_worktrees() {
    let (dir, mut store, initial, models) = fixture();
    let base = dunce::canonicalize(&dir.0).unwrap();
    let main = base.join("main");
    git(&base, &["init", "main"]);
    git(&main, &["commit", "--allow-empty", "-m", "initial"]);
    git(&main, &["worktree", "add", "--detach", "../left"]);
    git(&main, &["worktree", "add", "--detach", "../right"]);
    git(&base, &["init", "unrelated"]);
    for checkout in ["main", "left", "right"] {
        let agents = base.join(checkout).join(".github/agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("scoped.agent.md"),
            format!("---\ndescription: workspace-specific probe\n---\nPersona for {checkout}"),
        )
        .unwrap();
    }

    let profile = crate::kernel::sessions::session(&store.db, &initial.session)
        .unwrap()
        .profile;
    let root = store
        .command(
            &Command::CreateSession {
                id: CommandId::new(),
                workspace: main.to_string_lossy().into_owned(),
                profile,
                policy: Policy {
                    yolo: true,
                    ..Default::default()
                },
            },
            &models,
        )
        .unwrap();
    drop(store);

    let paths = base.clone();
    let executor = Arc::new(LifecycleExecutor::new(models, move |request| {
        let task = request.messages[0].text();
        let called =
            |tool: &str| {
                request.messages.iter().flat_map(|m| &m.content).any(
                    |block| matches!(block, ContentBlock::ToolUse { name, .. } if name == tool),
                )
            };
        if called("edit_file") {
            return Ok(answer("finished"));
        }
        if !called("spawn_agent") {
            if task.contains("probe-main") {
                let mut launch = tool_call("spawn_agent", json!({}));
                launch.message.content = ["left", "right", "unrelated"]
                    .into_iter()
                    .map(|name| ContentBlock::ToolUse {
                        id: name.into(),
                        name: "spawn_agent".into(),
                        input: json!({"name":name, "task":format!("probe-{name}"), "cwd":paths.join(name), "subagent_type":"scoped"}),
                    })
                    .collect();
                return Ok(launch);
            }
            if task.contains("probe-left") {
                return Ok(tool_call(
                    "spawn_agent",
                    json!({"name":"nested", "task":"probe-nested"}),
                ));
            }
        }
        let prompt = request
            .system
            .lines()
            .find_map(|line| line.strip_prefix("Workspace: "));
        Ok(tool_call(
            "edit_file",
            json!({"workspace":request.workspace, "prompt":prompt, "persona":request.system.lines().find(|line| line.contains("Persona for "))}),
        ))
    }));
    let handle = Runtime::open_paused(&base.join("lab.db"), executor.clone())
        .await
        .unwrap();
    handle
        .activate_session(
            root.session.clone(),
            vec![Command::Submit {
                id: CommandId::new(),
                thread: root.thread.clone(),
                text: "probe-main".into(),
            }],
        )
        .await
        .unwrap();
    let view = wait_view(&handle, &root.thread, |v| {
        v.threads.iter().all(|t| t.state == ThreadState::Completed)
    })
    .await;
    assert_eq!(view.threads.len(), 4);
    assert!(view
        .operations
        .iter()
        .any(|op| op.name == "spawn_agent" && op.state == OperationState::Failed));
    let session = handle.session(root.session).await.unwrap();
    assert_eq!(dunce::simplified(Path::new(&session.workspace)), main);
    handle.shutdown().await.unwrap();

    let executed = executor.executed.lock().unwrap();
    assert_eq!(executed.len(), 4);
    for (task, checkout) in [
        ("root", "main"),
        ("left", "left"),
        ("right", "right"),
        ("nested", "left"),
    ] {
        let thread = view.threads.iter().find(|t| t.name == task).unwrap();
        let call = executed
            .iter()
            .find(|call| call.thread_id == thread.id)
            .unwrap();
        let expected = base.join(checkout);
        if matches!(task, "left" | "right") {
            assert!(call.input["persona"]
                .as_str()
                .unwrap()
                .contains(&format!("Persona for {checkout}")));
        } else {
            assert!(call.input["persona"].is_null(), "{task}");
        }
        assert_eq!(call.input["prompt"], call.workspace, "{task}");
        assert_eq!(call.input["workspace"], call.workspace, "{task}");
        assert_eq!(
            dunce::simplified(Path::new(&call.workspace)),
            expected,
            "{task}"
        );
    }
}
