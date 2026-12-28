use crate::kernel::model::{
    OperationId, PreparedAuthorizationRequirement, PreparedTool, SessionId,
};
use anyhow::{ensure, Context};
use rusqlite::{params, Connection, Transaction};
use std::path::{Path, PathBuf};

pub(crate) const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS effect_claims(operation TEXT NOT NULL REFERENCES operations(id), resource TEXT NOT NULL, session TEXT NOT NULL REFERENCES sessions(id), generation TEXT NOT NULL, writer INTEGER NOT NULL, PRIMARY KEY(operation,resource));
CREATE INDEX IF NOT EXISTS effect_claim_session ON effect_claims(session);
INSERT OR IGNORE INTO effect_claims(operation,resource,session,generation,writer)
SELECT o.id,s.workspace,s.id,'legacy',o.effect_write FROM operations o JOIN threads t ON t.id=o.thread JOIN sessions s ON s.id=t.session
WHERE o.kind='tool' AND (o.state IN ('started','unknown') OR EXISTS(SELECT 1 FROM jobs j WHERE j.operation=o.id AND j.kind='shell' AND j.state IN ('queued','running','stopping','unknown')));
INSERT OR IGNORE INTO effect_claims(operation,resource,session,generation,writer)
SELECT o.id,json_extract(a.value,'$.path'),t.session,'legacy',o.effect_write FROM operations o JOIN threads t ON t.id=o.thread,json_each(o.authorizations) a
WHERE json_type(a.value,'$.path')='text' AND o.kind='tool' AND (o.state IN ('started','unknown') OR EXISTS(SELECT 1 FROM jobs j WHERE j.operation=o.id AND j.kind='shell' AND j.state IN ('queued','running','stopping','unknown')));
";

pub(crate) fn canonical_resource(path: &Path) -> anyhow::Result<PathBuf> {
    ensure!(path.is_absolute(), "effect resource must be absolute");
    let mut existing = path.to_owned();
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(
            existing
                .file_name()
                .context("resource has no existing ancestor")?
                .to_os_string(),
        );
        ensure!(existing.pop(), "resource has no existing ancestor");
    }
    let mut canonical = std::fs::canonicalize(existing)?;
    for component in missing.into_iter().rev() {
        canonical.push(component);
    }
    Ok(canonical)
}

pub(crate) fn resources(
    tool: &PreparedTool,
    requirements: &[PreparedAuthorizationRequirement],
    writer: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    resources_for(
        &tool.invocation.name,
        Path::new(&tool.invocation.workspace),
        requirements,
        writer,
    )
}

fn resources_for(
    name: &str,
    workspace: &Path,
    requirements: &[PreparedAuthorizationRequirement],
    writer: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    // Requesting a desktop preview is a UI effect, not a workspace write.
    if requirements.is_empty()
        && (name == "open_browser" || (!writer && matches!(name, "web_search" | "web_fetch")))
    {
        return Ok(Vec::new());
    }
    let mut resources = Vec::new();
    // Only the executor's verified primary path can narrow the claim. In particular,
    // a shell command or an LSP edit list is not a complete description of its IO.
    if let Some(path) = file_target(name, requirements) {
        let target = canonical_resource(path)?;
        let root = canonical_resource(workspace)?;
        if !target.starts_with(&root) {
            resources.push(root.clone());
        }
        if matches!(name, "create_file" | "write_file") {
            let mut parent = target.parent();
            while let Some(dir) = parent {
                if dir.try_exists()? {
                    break;
                }
                resources.push(dir.to_owned());
                parent = dir.parent();
            }
        } else if name == "read_file" {
            // Reads attach conventions from the file's ancestors. Do not lock
            // the entire directory just to protect its instruction sources.
            for dir in target.ancestors().skip(1) {
                for filename in ["AGENTS.md", "CLAUDE.md", ".bob/AGENTS.md"] {
                    resources.push(dir.join(filename));
                }
                if dir == root || !target.starts_with(&root) {
                    break;
                }
            }
        }
        resources.push(target);
    } else {
        resources.push(canonical_resource(workspace)?);
        for requirement in requirements {
            let path = match requirement {
                PreparedAuthorizationRequirement::EditFile { path }
                | PreparedAuthorizationRequirement::ToolPath { path } => path,
            };
            resources.push(canonical_resource(&workspace.join(path))?);
        }
    }
    resources.sort();
    resources.dedup();
    Ok(resources)
}

fn file_target<'a>(
    name: &str,
    requirements: &'a [PreparedAuthorizationRequirement],
) -> Option<&'a Path> {
    match (name, requirements) {
        (
            "read_file" | "edit_file" | "multi_edit" | "write_file" | "create_file" | "list_dir",
            [PreparedAuthorizationRequirement::ToolPath { path }],
        ) if path.is_absolute() => Some(path),
        _ => None,
    }
}

fn overlaps(resources: &[PathBuf], other: &Path) -> bool {
    resources
        .iter()
        .any(|path| path.starts_with(other) || other.starts_with(path))
}

pub(super) enum Blocker {
    Running(String),
    EarlierWriter,
    OtherSession,
}

pub(super) fn blocker(
    db: &Connection,
    operation: &OperationId,
    session: &SessionId,
    resources: &[PathBuf],
    writer: bool,
) -> anyhow::Result<Option<Blocker>> {
    if resources.is_empty() {
        return Ok(None);
    }
    // Only started calls own effects. Waiting writers have priority within their
    // active session, but a parked session must not reserve the workspace.
    let mut stmt = db.prepare_cached(
        "SELECT o.name, o.state, c.resource, t.session, COALESCE(t.cwd,s.workspace), o.authorizations, o.effect_write
         FROM operations o JOIN threads t ON t.id=o.thread JOIN sessions s ON s.id=t.session
         JOIN runs r ON r.id=o.run LEFT JOIN effect_claims c ON c.operation=o.id AND o.state='started'
         WHERE o.state IN ('started','ready') AND o.kind='tool' AND o.id!=?1 AND (
           (o.state='started' AND (?3 OR COALESCE(c.writer,o.effect_write)=1)
             AND (t.session=?2 OR c.resource IS NOT NULL)) OR
           (o.state='ready' AND t.session=?2 AND o.effect_write=1 AND r.state='active' AND t.held=0
             AND o.rowid<(SELECT rowid FROM operations WHERE id=?1)))")?;
    let mut rows = stmt.query(params![operation, session, writer])?;
    while let Some(row) = rows.next()? {
        let name = row.get_ref(0)?.as_str()?;
        let conflict = if let Some(path) = row.get_ref(2)?.as_str_or_null()? {
            overlaps(resources, Path::new(path))
        } else {
            // No claim yet (or a legacy started call): use retained verified
            // targets, never the path from the model's raw arguments.
            let workspace = Path::new(row.get_ref(4)?.as_str()?);
            let requirements = serde_json::from_str::<Vec<PreparedAuthorizationRequirement>>(
                row.get_ref(5)?.as_str()?,
            )
            .unwrap_or_default();
            let paths = resources_for(name, workspace, &requirements, row.get(6)?)
                .unwrap_or_else(|_| vec![workspace.to_owned()]);
            paths.iter().any(|path| overlaps(resources, path))
        };
        if !conflict {
            continue;
        }
        if row.get_ref(1)?.as_str()? == "ready" {
            return Ok(Some(Blocker::EarlierWriter));
        }
        let owner = row.get_ref(3)?.as_str()?;
        if owner == session.0 {
            return Ok(Some(Blocker::Running(name.to_owned())));
        }
        if owner_alive(db, owner.to_owned()) {
            return Ok(Some(Blocker::OtherSession));
        }
    }
    Ok(None)
}

pub(crate) fn release_settled(tx: &Transaction<'_>, operation: &OperationId) -> anyhow::Result<()> {
    tx.execute("DELETE FROM effect_claims WHERE operation=?1 AND EXISTS(SELECT 1 FROM operations o WHERE o.id=?1 AND o.state IN ('done','failed','cancelled','resolved')) AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.operation=?1 AND j.kind='shell' AND j.state IN ('queued','running','stopping','unknown'))", [operation])?;
    Ok(())
}

pub(crate) fn claim(
    tx: &Transaction<'_>,
    operation: &OperationId,
    session: &SessionId,
    generation: &str,
    resources: &[PathBuf],
    writer: bool,
) -> anyhow::Result<Option<Blocker>> {
    if let Some(conflict) = blocker(tx, operation, session, resources, writer)? {
        return Ok(Some(conflict));
    }
    for resource in resources {
        tx.execute("INSERT INTO effect_claims(operation,resource,session,generation,writer) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(operation,resource) DO UPDATE SET generation=excluded.generation,writer=excluded.writer", params![operation, resource.to_string_lossy(), session, generation, writer])?;
    }
    Ok(None)
}

/// A `started` claim from a session whose process died is not in flight: its worker was torn down.
fn owner_alive(tx: &Connection, session: String) -> bool {
    tx.path()
        .filter(|path| !path.is_empty())
        .and_then(|path| crate::kernel::session_in_use(Path::new(path), &SessionId(session)))
        .unwrap_or(true)
}
