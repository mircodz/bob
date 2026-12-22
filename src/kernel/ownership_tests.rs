use crate::kernel::store::tests::fixture;
use crate::kernel::store::Store;
use crate::kernel::{canonical_database_path, SessionClaim};
use rusqlite::Connection;
use std::sync::{Arc, Barrier};

#[test]
fn canonical_missing_parent_identity_does_not_create_directories() {
    let (dir, store, _, _) = fixture();
    let missing = dir.0.join("not-created/nested/sessions.sqlite");
    let resolved = canonical_database_path(&missing).unwrap();
    assert_eq!(
        resolved,
        std::fs::canonicalize(&dir.0)
            .unwrap()
            .join("not-created/nested/sessions.sqlite")
    );
    assert!(!dir.0.join("not-created").exists());
    drop(store);
}

#[test]
fn schema_upgrade_requires_exclusive_compatibility_guard() {
    let (dir, store, root, _) = fixture();
    let path = dir.0.join("lab.db");
    let claim = SessionClaim::acquire(&path, root.session).unwrap();
    store.db.pragma_update(None, "user_version", 9).unwrap();
    let error = Store::open(&path).err().unwrap();
    assert!(
        error.to_string().contains("exclusive compatibility"),
        "{error:#}"
    );
    let version: i64 = store
        .db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 9);
    drop(claim);
    drop(store);
    let reopened = Store::open(&path).unwrap();
    let version: i64 = reopened
        .db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, crate::kernel::store::SCHEMA);
}

#[test]
fn v18_preserves_v17_agents_without_custom_settings() {
    let (dir, store, root, _) = fixture();
    store
        .db
        .execute_batch(
            "ALTER TABLE agents DROP COLUMN custom_agent;
        ALTER TABLE agents DROP COLUMN allowed_tools;
        PRAGMA user_version=17;",
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO agents(thread,role,blocking,subagent_type) VALUES(?1,'task',0,'reviewer')",
            [&root.thread],
        )
        .unwrap();
    drop(store);
    let upgraded = Store::open(&dir.0.join("lab.db")).unwrap();
    let unchanged: bool = upgraded.db.query_row(
        "SELECT subagent_type='reviewer' AND custom_agent IS NULL AND allowed_tools IS NULL FROM agents WHERE thread=?1",
        [&root.thread], |r| r.get(0),
    ).unwrap();
    assert!(unchanged);
}

#[test]
fn v17_adds_nullable_thread_cwd_without_repeating_v16_compaction() {
    for previous in [9, 16] {
        let (dir, store, root, _) = fixture();
        let path = dir.0.join("lab.db");
        let cwd = |db: &Connection| -> Option<String> {
            db.query_row("SELECT cwd FROM threads WHERE id=?1", [&root.thread], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(cwd(&store.db), None);
        // A second compact-storage pass would prune this unreferenced artifact.
        let orphan = crate::kernel::store::artifact(&store.db, "orphan").unwrap();
        store
            .db
            .execute_batch("ALTER TABLE threads DROP COLUMN cwd;")
            .unwrap();
        store
            .db
            .pragma_update(None, "user_version", previous)
            .unwrap();
        drop(store);

        let upgraded = Store::open(&path).unwrap();
        let version: i64 = upgraded
            .db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, crate::kernel::store::SCHEMA);
        assert_eq!(cwd(&upgraded.db), None);
        if previous == 16 {
            assert_eq!(
                crate::kernel::store::full_artifact(&upgraded.db, &orphan).unwrap(),
                "orphan"
            );
        }
        upgraded
            .db
            .execute(
                "UPDATE threads SET cwd='/work/tree' WHERE id=?1",
                [&root.thread],
            )
            .unwrap();
        drop(upgraded);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(cwd(&reopened.db).as_deref(), Some("/work/tree"));
    }
}

#[test]
fn simultaneous_old_schema_opens_recheck_migration_under_guard() {
    let (dir, store, _, _) = fixture();
    let path = dir.0.join("lab.db");
    store.db.pragma_update(None, "user_version", 9).unwrap();
    drop(store);
    let barrier = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let store = Store::open(&path).unwrap();
                let version: i64 = store
                    .db
                    .query_row("PRAGMA user_version", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(version, crate::kernel::store::SCHEMA);
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let db = Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn initialization_probe_preserves_orphans_and_ignores_compatibility_writers() {
    let (dir, store, _, _) = fixture();
    let path = dir.0.join("foreign.db");
    std::fs::write(&path, b"not a database").unwrap();
    let schema = crate::kernel::ownership::sidecar(&path, "schema.lock");
    let compat = crate::kernel::ownership::sidecar(&path, "lock");
    let old = crate::kernel::ownership::lock_file(&compat).unwrap();
    old.try_lock().unwrap();
    for existing_schema in [false, true] {
        if existing_schema {
            std::fs::write(&schema, b"orphan").unwrap();
        }
        let start = std::time::Instant::now();
        crate::kernel::wait_for_database_initialization(&path).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(schema.exists(), existing_schema);
        assert_eq!(std::fs::read(&path).unwrap(), b"not a database");
        if existing_schema {
            assert_eq!(std::fs::read(&schema).unwrap(), b"orphan");
        }
    }
    drop(store);
}

#[test]
fn initialization_probe_waits_for_actual_schema_owner() {
    let (dir, _store, _, _) = fixture();
    let path = dir.0.join("lab.db");
    let guard = crate::kernel::ownership::schema_guard(&path).unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        send.send(crate::kernel::wait_for_database_initialization(&path))
            .unwrap();
    });
    assert!(matches!(
        receive.recv_timeout(std::time::Duration::from_millis(100)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    drop(guard);
    receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap()
        .unwrap();
    worker.join().unwrap();
}

#[test]
fn old_database_wide_execution_lock_excludes_modern_owners_and_vice_versa() {
    let (dir, store, _, _) = fixture();
    let path = dir.0.join("lab.db");
    let old =
        crate::kernel::ownership::lock_file(&crate::kernel::ownership::sidecar(&path, "lock"))
            .unwrap();
    assert!(old.try_lock().is_err());
    drop(store);
    old.try_lock().unwrap();
    assert!(Store::open(&path)
        .err()
        .unwrap()
        .to_string()
        .contains("incompatible"));
    old.unlock().unwrap();
    assert!(Store::open(&path).is_ok());
}

#[test]
fn v13_to_v14_migration_drops_workflow_tables_and_jobs() {
    let (dir, store, root, _) = fixture();
    let path = dir.0.join("lab.db");
    // Simulate a pre-v14 database that still has workflow tables, indexes, and a workflow job.
    store
        .db
        .execute_batch(
            "CREATE TABLE workflows(operation TEXT PRIMARY KEY REFERENCES operations(id), job TEXT NOT NULL REFERENCES jobs(id), state TEXT NOT NULL, executions INTEGER NOT NULL DEFAULT 0, result TEXT REFERENCES artifacts(id));
             CREATE TABLE workflow_nodes(operation TEXT NOT NULL REFERENCES workflows(operation), path TEXT NOT NULL, state TEXT NOT NULL, specification TEXT NOT NULL, iteration INTEGER NOT NULL DEFAULT 0, child TEXT REFERENCES threads(id), result TEXT REFERENCES artifacts(id), error TEXT, PRIMARY KEY(operation,path));
             CREATE TABLE workflow_dependencies(operation TEXT NOT NULL REFERENCES workflows(operation), node TEXT NOT NULL, dependency TEXT NOT NULL, PRIMARY KEY(operation,node,dependency));
             CREATE TABLE workflow_iterations(operation TEXT NOT NULL REFERENCES workflows(operation), node TEXT NOT NULL, iteration INTEGER NOT NULL, result TEXT NOT NULL REFERENCES artifacts(id), PRIMARY KEY(operation,node,iteration));
             CREATE INDEX thread_workflows ON operations(thread,name) WHERE kind='tool' AND name='workflow';
             CREATE INDEX workflow_node_children ON workflow_nodes(operation,child) WHERE child IS NOT NULL;
             CREATE INDEX unsettled_workflows ON workflows(operation) WHERE result IS NULL;",
        )
        .unwrap();
    let run_id = crate::kernel::RunId::new();
    let op_id = crate::kernel::OperationId::new();
    let wf_job_id = crate::kernel::JobId::new();
    let shell_job_id = crate::kernel::JobId::new();
    store
        .db
        .execute(
            "INSERT INTO runs(id,thread,state) VALUES(?1,?2,'completed')",
            rusqlite::params![run_id, root.thread],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO operations(id,run,thread,name,kind,call_id,input,state) VALUES(?1,?2,?3,'workflow','tool','call','{}','done')",
            rusqlite::params![op_id, run_id, root.thread],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO jobs(id,session,thread,operation,run,kind,state,title,background,epoch) VALUES(?1,?2,?3,?4,?5,'workflow','completed','wf',1,0)",
            rusqlite::params![wf_job_id, root.session, root.thread, op_id, run_id],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO job_spool(job,ordinal,text) VALUES(?1,0,'wf output')",
            [&wf_job_id],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO workflows(operation,job,state) VALUES(?1,?2,'completed')",
            rusqlite::params![op_id, wf_job_id],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO jobs(id,session,thread,run,kind,state,title,background,epoch) VALUES(?1,?2,?3,?4,'shell','completed','sh',1,0)",
            rusqlite::params![shell_job_id, root.session, root.thread, run_id],
        )
        .unwrap();
    store.db.pragma_update(None, "user_version", 13).unwrap();
    drop(store);

    let upgraded = Store::open(&path).unwrap();
    let version: i64 = upgraded
        .db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, crate::kernel::store::SCHEMA);
    for table in [
        "workflows",
        "workflow_nodes",
        "workflow_dependencies",
        "workflow_iterations",
    ] {
        let present: bool = upgraded
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!present, "table {table} should be dropped in v14");
    }
    let wf_jobs: i64 = upgraded
        .db
        .query_row("SELECT COUNT(*) FROM jobs WHERE kind='workflow'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(wf_jobs, 0);
    let shell_jobs: i64 = upgraded
        .db
        .query_row(
            "SELECT COUNT(*) FROM jobs WHERE id=?1",
            [&shell_job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(shell_jobs, 1);
    assert_eq!(
        upgraded
            .db
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}
