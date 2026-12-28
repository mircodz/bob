use super::*;
use crate::core::memory::InMemoryMemories;
use crate::kernel::{OperationId, RunId, ThreadId};
use serde_json::json;

async fn fixture() -> Services {
    Services::create(
        &BobConfig::default(),
        &std::env::current_dir().unwrap(),
        Arc::new(InMemoryMemories::default()),
    )
    .await
    .unwrap()
}

pub(super) fn invocation(services: &Services, name: &str, input: Value) -> Invocation {
    Invocation {
        operation_id: OperationId("fixture-operation".into()),
        run_id: RunId("fixture-run".into()),
        thread_id: ThreadId("fixture-thread".into()),
        workspace: services.workspace.to_string_lossy().into(),
        name: name.into(),
        input,
    }
}

#[tokio::test]
async fn integration_catalog_is_explicit_and_memory_is_not_a_workspace_edit() {
    let services = fixture().await;
    let descriptors = services.descriptors();
    let names: Vec<_> = descriptors
        .iter()
        .map(|descriptor| descriptor.spec.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "web_fetch",
            "web_search",
            "memory",
            "lsp",
            "rename_symbol",
            "code_action"
        ]
    );
    assert!(services.mcp_statuses().is_empty());
    assert!(services.lsp_statuses().is_empty());
    let capabilities = services.tool_capabilities("memory");
    assert!(capabilities.plan_safe && !capabilities.requires_approval);
    assert!(!capabilities.mutates_workspace && !capabilities.executes_process);
    let list = services
        .prepare(invocation(&services, "memory", json!({"action":"list"})))
        .await
        .unwrap();
    assert!(
        !services
            .prepared_capabilities(&list)
            .unwrap()
            .requires_approval
    );
    let action = services
        .prepare(invocation(
            &services,
            "code_action",
            json!({"filePath":"fixture.rs","line":1,"character":1}),
        ))
        .await
        .unwrap();
    assert!(services.prepared_capabilities(&action).unwrap().plan_safe);
    assert!(
        !services
            .prepared_capabilities(&action)
            .unwrap()
            .mutates_workspace
    );
}

#[tokio::test]
async fn open_browser_is_bound_to_one_desktop_activation_and_root_thread() {
    let services = fixture().await;
    let url = "http://localhost:3000/scene?q=a%20b#view";
    let call = invocation(&services, "open_browser", json!({"url":url}));
    assert!(!services.contains("open_browser"));
    assert!(services.prepare(call.clone()).await.is_err());
    let (tx, rx) = std::sync::mpsc::channel();
    let enable = |generation: &str| {
        let tx = tx.clone();
        services.enable_browser(call.thread_id.clone(), generation.into(), move |id, url| {
            tx.send((id, url)).unwrap();
            Ok(())
        });
    };
    enable("first-token");
    assert!(services.contains("open_browser"));
    assert!(services.descriptors().iter().any(|tool| {
        tool.spec.name == "open_browser" && tool.effect == crate::kernel::EffectClass::Write
    }));
    let mut child = call.clone();
    child.thread_id = ThreadId::new();
    assert!(services.prepare(child).await.is_err());
    let prepared = services.prepare(call.clone()).await.unwrap();
    assert!(!prepared.specification.to_string().contains("first-token"));
    assert!(prepared.preview.contains(url));
    let caps = services.prepared_capabilities(&prepared).unwrap();
    assert!(caps.requires_approval && caps.external_access && !caps.plan_safe);
    let (_sender, cancel) = watch::channel(false);
    enable("second-token");
    assert!(!services.disable_browser(Some("first-token")));
    assert!(services.execute(prepared, cancel.clone()).await.is_err());
    let current = services.prepare(call.clone()).await.unwrap();
    let mut changed = current.clone();
    changed.invocation.input["url"] = json!("http://localhost:4444");
    assert!(services.execute(changed, cancel.clone()).await.is_err());
    let (_sender, cancelled) = watch::channel(true);
    assert!(
        services
            .execute(current.clone(), cancelled)
            .await
            .unwrap()
            .is_error
    );
    assert!(rx.try_recv().is_err());
    let outcome = services.execute(current, cancel).await.unwrap();
    assert!(!outcome.is_error && outcome.text.contains("Requested"));
    assert_eq!(
        rx.try_recv().unwrap(),
        (call.operation_id.0, url.to_owned())
    );
    assert!(rx.try_recv().is_err());
    assert!(services.disable_browser(Some("second-token")));
    assert!(!services.contains("open_browser"));
}

#[tokio::test]
async fn open_browser_accepts_only_bounded_literal_loopback_http_urls() {
    let services = fixture().await;
    let call = |url: &str| invocation(&services, "open_browser", json!({"url":url}));
    services.enable_browser(call("").thread_id, "token".into(), |_, _| unreachable!());
    for url in [
        "http://localhost",
        "https://127.0.0.1:443",
        "http://[::1]:5173/",
    ] {
        services.prepare(call(url)).await.unwrap();
    }
    for url in [
        "file:///tmp/page",
        "https://example.invalid",
        "http://localhost.example.invalid",
        "http://localhost@127.0.0.1",
        "http://user:pass@localhost",
        "http://@localhost",
        "http:foo@localhost/path://localhost",
        "http://localhost:0",
        "http://localhost:65536",
        "http://localhost:",
        "http://127.1",
        "http://2130706433",
        "http://%6cocalhost",
        "http://[::]",
        "http:///localhost",
        "http://localhost\\a",
        "http://localhost/\n",
        "http://localhost/a b",
        &format!("http://localhost/{}", "a".repeat(2048)),
    ] {
        assert!(services.prepare(call(url)).await.is_err(), "{url}");
    }
    let mut extra = call("http://localhost");
    extra.input["session_id"] = json!("another");
    assert!(services.prepare(extra).await.is_err());
}

#[tokio::test]
async fn preparation_is_pure_and_mutated_inputs_fail_before_execution() {
    let services = fixture().await;
    let request = invocation(&services, "memory", json!({"content":"fixture preference"}));
    let prepared = services.prepare(request).await.unwrap();
    assert!(services
        .memory_entries(&services.repo_scope(), 0)
        .unwrap()
        .is_empty());
    let mut changed = prepared.clone();
    changed.invocation.input["content"] = json!("changed preference");
    assert!(services.prepared_capabilities(&changed).is_err());
    let (_sender, cancel) = watch::channel(false);
    assert!(services.execute(changed, cancel.clone()).await.is_err());
    let mut changed_plan = prepared.clone();
    changed_plan.specification["action"]["request"]["content"] = json!("changed preference");
    assert!(services
        .execute(changed_plan, cancel.clone())
        .await
        .is_err());
    assert!(services
        .memory_entries(&services.repo_scope(), 0)
        .unwrap()
        .is_empty());
    let result = services.execute(prepared, cancel).await.unwrap();
    assert!(result.text.contains("fixture preference"));
    assert_eq!(
        services.memory_entries(&services.repo_scope(), 0).unwrap()[0].content,
        "fixture preference"
    );
    assert!(services
        .memory_entries(&MemoryScope::Repo("another project".into()), 0)
        .is_err());
}

#[tokio::test]
async fn network_requests_are_validated_before_io_and_precancellation_is_immediate() {
    let services = fixture().await;
    assert!(services
        .prepare(invocation(
            &services,
            "web_fetch",
            json!({"url":"file:///private"})
        ))
        .await
        .is_err());
    assert!(services
        .prepare(invocation(&services, "web_search", json!({"query":" "})))
        .await
        .is_err());
    let prepared = services
        .prepare(invocation(
            &services,
            "web_fetch",
            json!({"url":"https://example.invalid"}),
        ))
        .await
        .unwrap();
    let (_sender, cancel) = watch::channel(true);
    let outcome = services.execute(prepared, cancel).await.unwrap();
    assert!(outcome.is_error && !outcome.interrupted);
    assert!(outcome.text.contains("cancelled before dispatch"));
}

#[tokio::test]
async fn lsp_query_spec_cannot_substitute_another_input() {
    let services = fixture().await;
    let mut prepared = services
        .prepare(invocation(
            &services,
            "lsp",
            json!({"operation":"workspace_symbols","query":"original"}),
        ))
        .await
        .unwrap();
    prepared.specification["action"]["request"]["input"]["query"] = json!("substituted");
    let (_sender, cancel) = watch::channel(false);
    let error = services.execute(prepared, cancel).await.unwrap_err();
    assert!(error.to_string().contains("changed"));
}

pub(super) fn linked_checkout() -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("bob-services-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let child = root.join("child");
    let admin = root.join(".git/worktrees/child");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::create_dir(&child).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(child.join(".git"), "gitdir: ../.git/worktrees/child\n").unwrap();
    std::fs::write(admin.join("HEAD"), "ref: refs/heads/child\n").unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(admin.join("gitdir"), "../../../child/.git\n").unwrap();
    (root, child)
}

#[tokio::test]
async fn worktree_services_share_memory_and_recheck_registration_before_dispatch() {
    let (root, child) = linked_checkout();
    let services = Services::create(
        &BobConfig::default(),
        &root,
        Arc::new(InMemoryMemories::default()),
    )
    .await
    .unwrap();
    let mut request = invocation(&services, "memory", json!({"content":"shared preference"}));
    request.workspace = child.to_string_lossy().into_owned();
    let prepared = services.prepare(request.clone()).await.unwrap();
    assert_eq!(
        prepared.presentation.as_ref().unwrap().details,
        [format!(
            "Workspace: {}",
            dunce::simplified(&child).display()
        )]
    );
    let (_sender, cancel) = watch::channel(false);
    services
        .execute(prepared.clone(), cancel.clone())
        .await
        .unwrap();
    for path in [&root, &child] {
        let context = services
            .system_context(path.to_str().unwrap(), "base")
            .await
            .unwrap();
        assert!(context.contains("shared preference"));
    }
    let subdir = child.join("src");
    std::fs::create_dir(&subdir).unwrap();
    assert!(services
        .system_context(subdir.to_str().unwrap(), "base")
        .await
        .is_err());
    assert!(services.worktrees.lock().unwrap().active.is_empty());
    std::fs::remove_file(root.join(".git/worktrees/child/gitdir")).unwrap();
    assert!(services.prepare(request).await.is_err());
    assert!(services.execute(prepared, cancel).await.is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn worktree_lsp_rebases_trusted_roots_and_excludes_external_servers() {
    let (root, child) = linked_checkout();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::create_dir(child.join("src")).unwrap();
    let config = LspServerConfig {
        name: "rust".into(),
        command: root.join("server").to_string_lossy().into_owned(),
        args: vec![],
        extensions: vec!["rs".into()],
        root: root.join("src").to_string_lossy().into_owned(),
    };
    let mut external = config.clone();
    external.root = "..".into();
    let configs = worktree_lsp_configs(&[config.clone(), external], &root, &child);
    assert_eq!(
        configs,
        [LspServerConfig {
            root: "src".into(),
            ..config
        }]
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn lsp_write_action_binding_rejects_content_and_identity_substitution() {
    let (root, directory) = linked_checkout();
    std::fs::write(root.join("a.rs"), "unchanged\n").unwrap();
    let path = directory.join("a.rs");
    std::fs::write(&path, "old\n").unwrap();
    let second = directory.join("b.rs");
    std::fs::write(&second, "before\n").unwrap();
    let services = Services::create(
        &BobConfig::default(),
        &root,
        Arc::new(InMemoryMemories::default()),
    )
    .await
    .unwrap();
    let mut request = invocation(
        &services,
        "rename_symbol",
        json!({"filePath":"a.rs","line":1,"character":1,"newName":"new"}),
    );
    request.workspace = directory.to_string_lossy().into_owned();
    let plan = crate::tools::PreparedWrites::prepare(
        &directory,
        vec![
            (path.clone(), "old\n".into(), "new\n".into()),
            (second.clone(), "before\n".into(), "after\n".into()),
        ],
    )
    .unwrap();
    let action = ServiceAction::Lsp(
        json!({"kind":"writes", "name":"rename_symbol", "input":request.input, "plan":plan, "paths":[path, second]}),
    );
    let bound = BoundService {
        version: 1,
        invocation_sha256: invocation_digest(&request).unwrap(),
        action_sha256: action_digest(&request, &action).unwrap(),
        action,
    };
    let original = PreparedTool {
        invocation: request,
        specification: serde_json::to_value(bound).unwrap(),
        preview: String::new(),
        presentation: None,
    };
    services.prepared_capabilities(&original).unwrap();
    let requirements = services
        .prepared_authorization_requirements(&original)
        .unwrap();
    let targets = requirements
        .into_iter()
        .map(|requirement| match requirement {
            crate::kernel::PreparedAuthorizationRequirement::EditFile { path } => path,
            crate::kernel::PreparedAuthorizationRequirement::ToolPath { .. } => {
                panic!("LSP mutations must retain explicit per-file edit authorization")
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(targets, vec![path.clone(), second.clone()]);
    let mut changed_invocation = original.clone();
    changed_invocation.invocation.operation_id = OperationId("other-operation".into());
    assert!(services
        .prepared_authorization_requirements(&changed_invocation)
        .is_err());
    let (_sender, cancel) = watch::channel(false);
    for pointer in [
        "/action/request/plan/files/0/after",
        "/action/request/plan/files/0/snapshot/sha256",
        "/action/request/plan/files/0/staged",
        "/action/request/plan/root",
        "/action/request/plan/root_identity",
        "/action/request/paths/0",
    ] {
        let mut tampered = original.clone();
        *tampered.specification.pointer_mut(pointer).expect(pointer) = json!("substituted");
        assert!(
            services.prepared_capabilities(&tampered).is_err(),
            "{pointer}"
        );
        assert!(
            services
                .prepared_authorization_requirements(&tampered)
                .is_err(),
            "{pointer}"
        );
        assert!(
            services.execute(tampered, cancel.clone()).await.is_err(),
            "{pointer}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "before\n");
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 3);
    }
    assert!(!services.execute(original, cancel).await.unwrap().is_error);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "after\n");
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "unchanged\n"
    );
    drop(services);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn retained_text_is_not_destroyed_by_preview_budget_and_cancel_wait_is_bounded() {
    let text = "界".repeat(5000);
    let result = outcome(text.clone());
    assert_eq!(result.text, text);
    assert!(result.presentation.unwrap().body_preview.unwrap().len() < 4200);
    let (sender, receiver) = watch::channel(false);
    let mut waiting = Box::pin(cancelled(receiver));
    assert!(futures::poll!(&mut waiting).is_pending());
    sender.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap();
}
