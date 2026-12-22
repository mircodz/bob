use anyhow::Context;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const MAX_MEMORY_CHARS: usize = 2048;
pub const CONTEXT_CHARS: usize = 8000;

fn default_enabled() -> bool {
    true
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", content = "directory", rename_all = "snake_case")]
pub enum MemoryScope {
    Global,
    #[serde(alias = "project")]
    Repo(String),
}

impl MemoryScope {
    /// The Git repository containing `directory`, keyed by its main checkout so
    /// subfolders and linked worktrees share it; outside Git, the directory itself.
    pub fn repo(directory: &Path) -> anyhow::Result<Self> {
        let path = std::fs::canonicalize(directory)
            .with_context(|| format!("resolve memory directory {}", directory.display()))?;
        anyhow::ensure!(path.is_dir(), "memory directory must be a directory");
        let root = match path.ancestors().find(|dir| dir.join(".git").exists()) {
            Some(worktree) => main_checkout(worktree).unwrap_or_else(|| worktree.to_path_buf()),
            None => path,
        };
        Ok(Self::Repo(root.to_string_lossy().into_owned()))
    }

    fn key(&self) -> (&str, &str) {
        match self {
            Self::Global => ("global", ""),
            // Stored as "project" so existing databases keep their rows.
            Self::Repo(directory) => ("project", directory),
        }
    }
}

pub(crate) fn same_repository_worktree(session: &Path, candidate: &Path) -> bool {
    fn repository(path: &Path) -> Option<PathBuf> {
        let root = path.canonicalize().ok()?;
        let dot_git = root.join(".git");
        let meta = dot_git.symlink_metadata().ok()?;
        if meta.is_dir() && dot_git.join("HEAD").is_file() {
            Some(dot_git)
        } else if meta.is_file() {
            linked_common_dir(&root)
        } else {
            None
        }
    }
    repository(session).is_some_and(|repo| repository(candidate).as_ref() == Some(&repo))
}

// A linked worktree's admin directory must live in the common directory's
// `worktrees/` and point back at this `.git` file, so copied or forged pointers
// cannot claim another repository's memories. Submodules keep their own key.
fn linked_common_dir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let admin = resolve(worktree, read_line(&dot_git)?.strip_prefix("gitdir: ")?)?;
    let common = resolve(&admin, &read_line(&admin.join("commondir"))?)?;
    let back = resolve(&admin, &read_line(&admin.join("gitdir"))?)?;
    if admin.parent()? != common.join("worktrees")
        || back != std::fs::canonicalize(&dot_git).ok()?
    {
        return None;
    }
    Some(common)
}

fn main_checkout(worktree: &Path) -> Option<PathBuf> {
    let common = linked_common_dir(worktree)?;
    if common.file_name()? == ".git" {
        common.parent().map(Path::to_path_buf)
    } else {
        Some(common)
    }
}

fn read_line(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(16 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    text.lines().next().map(str::to_owned)
}

fn resolve(base: &Path, pointer: &str) -> Option<PathBuf> {
    std::fs::canonicalize(base.join(pointer)).ok()
}

/// Pure-filesystem metadata grouping a session's workspace by canonical repository root
/// (sharing one group across linked Git worktrees and subfolders) plus lightweight branch info.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMeta {
    pub group_key: String,
    pub group_name: String,
    pub workspace_label: Option<String>,
    pub branch: Option<String>,
    pub is_worktree: bool,
}

fn path_basename(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            let s = path.to_string_lossy();
            let trimmed = s.trim_end_matches(['/', '\\']);
            trimmed
                .rsplit(['/', '\\'])
                .next()
                .filter(|p| !p.is_empty())
                .unwrap_or("workspace")
                .to_owned()
        })
}

fn read_git_branch(git_dir: &Path) -> Option<String> {
    let line = read_line(&git_dir.join("HEAD"))?;
    let trimmed = line.trim();
    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        let b = branch.trim();
        return (!b.is_empty()).then(|| b.to_owned());
    }
    if let Some(ref_name) = trimmed.strip_prefix("ref: ") {
        let r = ref_name.trim();
        return (!r.is_empty()).then(|| r.to_owned());
    }
    if trimmed.len() >= 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(trimmed[..7].to_owned());
    }
    None
}

fn git_admin_dir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    if dot_git.is_dir() {
        Some(dot_git)
    } else if dot_git.is_file() {
        let line = read_line(&dot_git)?;
        let ptr = line.strip_prefix("gitdir: ")?.trim();
        resolve(worktree, ptr)
    } else {
        None
    }
}

pub fn resolve_workspace_meta(directory: &Path) -> WorkspaceMeta {
    let raw = directory.to_string_lossy();
    let fallback = || {
        let key = raw.trim_end_matches(['/', '\\']).to_owned();
        WorkspaceMeta {
            group_key: if key.is_empty() {
                raw.clone().into_owned()
            } else {
                key
            },
            group_name: path_basename(directory),
            workspace_label: None,
            branch: None,
            is_worktree: false,
        }
    };
    let Ok(path) = std::fs::canonicalize(directory) else {
        return fallback();
    };
    if !path.is_dir() {
        return fallback();
    }
    if let Some(worktree) = path.ancestors().find(|dir| dir.join(".git").exists()) {
        let branch = git_admin_dir(worktree).and_then(|dir| read_git_branch(&dir));
        if let Some(main_root) = main_checkout(worktree) {
            if main_root != worktree {
                let wt_name = path_basename(worktree);
                let label = match path.strip_prefix(worktree) {
                    Ok(rel) if !rel.as_os_str().is_empty() => {
                        Some(format!("{wt_name}/{}", rel.to_string_lossy()))
                    }
                    _ => Some(wt_name),
                };
                return WorkspaceMeta {
                    group_key: main_root.to_string_lossy().into_owned(),
                    group_name: path_basename(&main_root),
                    workspace_label: label,
                    branch,
                    is_worktree: true,
                };
            }
        }
        let label = match path.strip_prefix(worktree) {
            Ok(rel) if !rel.as_os_str().is_empty() => Some(rel.to_string_lossy().into_owned()),
            _ => None,
        };
        return WorkspaceMeta {
            group_key: worktree.to_string_lossy().into_owned(),
            group_name: path_basename(worktree),
            workspace_label: label,
            branch,
            is_worktree: false,
        };
    }
    WorkspaceMeta {
        group_key: path.to_string_lossy().into_owned(),
        group_name: path_basename(&path),
        workspace_label: None,
        branch: None,
        is_worktree: false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: i64,
    #[serde(flatten)]
    pub scope: MemoryScope,
    pub content: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

pub trait MemoryRepository: Send + Sync {
    fn remember(&self, scope: &MemoryScope, content: &str) -> anyhow::Result<MemoryEntry>;
    fn list(&self, scope: &MemoryScope) -> anyhow::Result<Vec<MemoryEntry>>;
    fn list_page(
        &self,
        scope: &MemoryScope,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        Ok(self
            .list(scope)?
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect())
    }
    fn forget(&self, scope: &MemoryScope, id: i64) -> anyhow::Result<bool>;

    fn list_all(&self) -> anyhow::Result<Vec<MemoryEntry>> {
        anyhow::bail!("listing all memories is not supported by this repository")
    }
    fn update(&self, _id: i64, _content: &str) -> anyhow::Result<Option<MemoryEntry>> {
        anyhow::bail!("updating memories is not supported by this repository")
    }
    fn set_pinned(&self, _id: i64, _pinned: bool) -> anyhow::Result<Option<MemoryEntry>> {
        anyhow::bail!("pinning memories is not supported by this repository")
    }
    fn set_enabled(&self, _id: i64, _enabled: bool) -> anyhow::Result<Option<MemoryEntry>> {
        anyhow::bail!("toggling memories is not supported by this repository")
    }
    fn move_scope(&self, _id: i64, _target: &MemoryScope) -> anyhow::Result<Option<MemoryEntry>> {
        anyhow::bail!("moving memories is not supported by this repository")
    }
    fn delete_by_id(&self, _id: i64) -> anyhow::Result<bool> {
        anyhow::bail!("deleting memories by id is not supported by this repository")
    }
}

fn content(value: &str) -> anyhow::Result<&str> {
    let value = value.trim();
    anyhow::ensure!(!value.is_empty(), "memory content must not be blank");
    anyhow::ensure!(
        value.chars().count() <= MAX_MEMORY_CHARS,
        "memory content exceeds {MAX_MEMORY_CHARS} characters"
    );
    Ok(value)
}

#[derive(Default)]
struct Entries {
    next_id: i64,
    items: BTreeMap<i64, MemoryEntry>,
}

#[derive(Default)]
pub struct InMemoryMemories {
    entries: Mutex<Entries>,
}

impl MemoryRepository for InMemoryMemories {
    fn remember(&self, scope: &MemoryScope, value: &str) -> anyhow::Result<MemoryEntry> {
        let value = content(value)?;
        let mut entries = self.entries.lock().unwrap();
        if let Some(entry) = entries
            .items
            .values()
            .find(|entry| &entry.scope == scope && entry.content == value)
        {
            return Ok(entry.clone());
        }
        let now = now_millis();
        entries.next_id += 1;
        let entry = MemoryEntry {
            id: entries.next_id,
            scope: scope.clone(),
            content: value.into(),
            pinned: false,
            enabled: true,
            created_at: now,
            updated_at: now,
        };
        entries.items.insert(entry.id, entry.clone());
        Ok(entry)
    }

    fn list(&self, scope: &MemoryScope) -> anyhow::Result<Vec<MemoryEntry>> {
        self.list_page(scope, 0, usize::MAX)
    }

    fn list_page(
        &self,
        scope: &MemoryScope,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        let mut matched: Vec<_> = self
            .entries
            .lock()
            .unwrap()
            .items
            .values()
            .filter(|entry| &entry.scope == scope)
            .cloned()
            .collect();
        matched.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.id.cmp(&a.id)));
        Ok(matched.into_iter().skip(offset).take(limit).collect())
    }

    fn forget(&self, scope: &MemoryScope, id: i64) -> anyhow::Result<bool> {
        let mut entries = self.entries.lock().unwrap();
        if entries
            .items
            .get(&id)
            .is_some_and(|entry| &entry.scope == scope)
        {
            entries.items.remove(&id);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn list_all(&self) -> anyhow::Result<Vec<MemoryEntry>> {
        let mut all: Vec<_> = self
            .entries
            .lock()
            .unwrap()
            .items
            .values()
            .cloned()
            .collect();
        all.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.id.cmp(&a.id)));
        Ok(all)
    }

    fn update(&self, id: i64, value: &str) -> anyhow::Result<Option<MemoryEntry>> {
        let value = content(value)?;
        let mut entries = self.entries.lock().unwrap();
        let Some(existing_scope) = entries.items.get(&id).map(|e| e.scope.clone()) else {
            return Ok(None);
        };
        anyhow::ensure!(
            !entries
                .items
                .values()
                .any(|e| e.id != id && e.scope == existing_scope && e.content == value),
            "an identical memory already exists in this scope"
        );
        let entry = entries.items.get_mut(&id).unwrap();
        entry.content = value.into();
        entry.updated_at = now_millis();
        Ok(Some(entry.clone()))
    }

    fn set_pinned(&self, id: i64, pinned: bool) -> anyhow::Result<Option<MemoryEntry>> {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.items.get_mut(&id) else {
            return Ok(None);
        };
        entry.pinned = pinned;
        entry.updated_at = now_millis();
        Ok(Some(entry.clone()))
    }

    fn set_enabled(&self, id: i64, enabled: bool) -> anyhow::Result<Option<MemoryEntry>> {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.items.get_mut(&id) else {
            return Ok(None);
        };
        entry.enabled = enabled;
        entry.updated_at = now_millis();
        Ok(Some(entry.clone()))
    }

    fn move_scope(&self, id: i64, target: &MemoryScope) -> anyhow::Result<Option<MemoryEntry>> {
        let mut entries = self.entries.lock().unwrap();
        let Some(existing_content) = entries.items.get(&id).map(|e| e.content.clone()) else {
            return Ok(None);
        };
        anyhow::ensure!(
            !entries
                .items
                .values()
                .any(|e| e.id != id && &e.scope == target && e.content == existing_content),
            "an identical memory already exists in the target scope"
        );
        let entry = entries.items.get_mut(&id).unwrap();
        entry.scope = target.clone();
        entry.updated_at = now_millis();
        Ok(Some(entry.clone()))
    }

    fn delete_by_id(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self.entries.lock().unwrap().items.remove(&id).is_some())
    }
}

pub struct SqliteMemoryRepository {
    connection: Mutex<rusqlite::Connection>,
}

fn scope_from_columns(kind: &str, key: String) -> MemoryScope {
    if kind == "global" {
        MemoryScope::Global
    } else {
        MemoryScope::Repo(key)
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let id: i64 = row.get(0)?;
    let kind: String = row.get(1)?;
    let key: String = row.get(2)?;
    let content: String = row.get(3)?;
    let pinned: i64 = row.get(4)?;
    let enabled: i64 = row.get(5)?;
    let created_at: i64 = row.get(6)?;
    let updated_at: i64 = row.get(7)?;
    Ok(MemoryEntry {
        id,
        scope: scope_from_columns(&kind, key),
        content,
        pinned: pinned != 0,
        enabled: enabled != 0,
        created_at,
        updated_at,
    })
}

impl SqliteMemoryRepository {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let connection = rusqlite::Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS memories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT NOT NULL,
                scope_key TEXT NOT NULL,
                content TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0,
                UNIQUE(scope, scope_key, content)
            );",
        )?;
        // Idempotent column migration for existing databases created before v2 columns.
        let existing_cols: std::collections::HashSet<String> = {
            let mut stmt = connection.prepare("PRAGMA table_info(memories)")?;
            let names = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?;
            names.into_iter().collect()
        };
        for (col, ddl) in [
            (
                "pinned",
                "ALTER TABLE memories ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "enabled",
                "ALTER TABLE memories ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1",
            ),
            (
                "created_at",
                "ALTER TABLE memories ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "updated_at",
                "ALTER TABLE memories ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
            ),
        ] {
            if !existing_cols.contains(col) {
                connection.execute(ddl, [])?;
            }
        }
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }
}

impl MemoryRepository for SqliteMemoryRepository {
    fn remember(&self, scope: &MemoryScope, value: &str) -> anyhow::Result<MemoryEntry> {
        let value = content(value)?;
        let (kind, key) = scope.key();
        let now = now_millis();
        let mut connection = self.connection.lock().unwrap();
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT INTO memories (scope, scope_key, content, pinned, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0, 1, ?4, ?4)
             ON CONFLICT(scope, scope_key, content) DO NOTHING",
            params![kind, key, value, now],
        )?;
        let entry = transaction.query_row(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories WHERE scope = ?1 AND scope_key = ?2 AND content = ?3",
            params![kind, key, value],
            row_to_entry,
        )?;
        transaction.commit()?;
        Ok(entry)
    }

    fn list(&self, scope: &MemoryScope) -> anyhow::Result<Vec<MemoryEntry>> {
        self.list_page(scope, 0, i64::MAX as usize)
    }

    fn list_page(
        &self,
        scope: &MemoryScope,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        let (kind, key) = scope.key();
        let connection = self.connection.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories WHERE scope = ?1 AND scope_key = ?2
             ORDER BY pinned DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let rows = statement.query_map(
            params![
                kind,
                key,
                i64::try_from(limit).unwrap_or(i64::MAX),
                i64::try_from(offset).unwrap_or(i64::MAX)
            ],
            row_to_entry,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    fn forget(&self, scope: &MemoryScope, id: i64) -> anyhow::Result<bool> {
        let (kind, key) = scope.key();
        let connection = self.connection.lock().unwrap();
        Ok(connection.execute(
            "DELETE FROM memories WHERE id = ?1 AND scope = ?2 AND scope_key = ?3",
            params![id, kind, key],
        )? != 0)
    }

    fn list_all(&self) -> anyhow::Result<Vec<MemoryEntry>> {
        let connection = self.connection.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories ORDER BY pinned DESC, id DESC",
        )?;
        let rows = statement.query_map([], row_to_entry)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    fn update(&self, id: i64, value: &str) -> anyhow::Result<Option<MemoryEntry>> {
        let value = content(value)?;
        let now = now_millis();
        let mut connection = self.connection.lock().unwrap();
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let updated = tx
            .execute(
                "UPDATE memories SET content = ?1, updated_at = ?2 WHERE id = ?3",
                params![value, now, id],
            )
            .map_err(|err| {
                if let rusqlite::Error::SqliteFailure(code, _) = &err {
                    if code.code == rusqlite::ErrorCode::ConstraintViolation {
                        return anyhow::anyhow!("an identical memory already exists in this scope");
                    }
                }
                anyhow::Error::from(err)
            })?;
        if updated == 0 {
            return Ok(None);
        }
        let entry = tx.query_row(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories WHERE id = ?1",
            params![id],
            row_to_entry,
        )?;
        tx.commit()?;
        Ok(Some(entry))
    }

    fn set_pinned(&self, id: i64, pinned: bool) -> anyhow::Result<Option<MemoryEntry>> {
        let now = now_millis();
        let mut connection = self.connection.lock().unwrap();
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE memories SET pinned = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(pinned), now, id],
        )?;
        if updated == 0 {
            return Ok(None);
        }
        let entry = tx.query_row(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories WHERE id = ?1",
            params![id],
            row_to_entry,
        )?;
        tx.commit()?;
        Ok(Some(entry))
    }

    fn set_enabled(&self, id: i64, enabled: bool) -> anyhow::Result<Option<MemoryEntry>> {
        let now = now_millis();
        let mut connection = self.connection.lock().unwrap();
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE memories SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(enabled), now, id],
        )?;
        if updated == 0 {
            return Ok(None);
        }
        let entry = tx.query_row(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories WHERE id = ?1",
            params![id],
            row_to_entry,
        )?;
        tx.commit()?;
        Ok(Some(entry))
    }

    fn move_scope(&self, id: i64, target: &MemoryScope) -> anyhow::Result<Option<MemoryEntry>> {
        let (kind, key) = target.key();
        let now = now_millis();
        let mut connection = self.connection.lock().unwrap();
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let updated = tx
            .execute(
                "UPDATE memories SET scope = ?1, scope_key = ?2, updated_at = ?3 WHERE id = ?4",
                params![kind, key, now, id],
            )
            .map_err(|err| {
                if let rusqlite::Error::SqliteFailure(code, _) = &err {
                    if code.code == rusqlite::ErrorCode::ConstraintViolation {
                        return anyhow::anyhow!(
                            "an identical memory already exists in the target scope"
                        );
                    }
                }
                anyhow::Error::from(err)
            })?;
        if updated == 0 {
            return Ok(None);
        }
        let entry = tx.query_row(
            "SELECT id, scope, scope_key, content, pinned, enabled, created_at, updated_at
             FROM memories WHERE id = ?1",
            params![id],
            row_to_entry,
        )?;
        tx.commit()?;
        Ok(Some(entry))
    }

    fn delete_by_id(&self, id: i64) -> anyhow::Result<bool> {
        let connection = self.connection.lock().unwrap();
        Ok(connection.execute("DELETE FROM memories WHERE id = ?1", params![id])? != 0)
    }
}

/// Format a single memory line exactly as injected into the system prompt.
pub fn format_prompt_memory_line(entry: &MemoryEntry) -> String {
    let scope = match entry.scope {
        MemoryScope::Global => "global",
        MemoryScope::Repo(_) => "repo",
    };
    format!("- [{}; id {}] {}\n", scope, entry.id, entry.content)
}

/// Select the enabled memories that fit within `CONTEXT_CHARS` in prompt priority order:
/// pinned repo -> pinned global -> unpinned repo -> unpinned global (newest first within each tier).
pub fn select_prompt_memories(
    repo: &[MemoryEntry],
    global: &[MemoryEntry],
) -> (Vec<MemoryEntry>, usize) {
    let ordered = repo
        .iter()
        .filter(|e| e.enabled && e.pinned)
        .chain(global.iter().filter(|e| e.enabled && e.pinned))
        .chain(repo.iter().filter(|e| e.enabled && !e.pinned))
        .chain(global.iter().filter(|e| e.enabled && !e.pinned));
    let mut selected = Vec::new();
    let mut used = 0usize;
    for entry in ordered {
        let length = format_prompt_memory_line(entry).chars().count();
        if used + length > CONTEXT_CHARS {
            break;
        }
        selected.push(entry.clone());
        used += length;
    }
    (selected, used)
}

pub async fn with_memory_context(
    base: String,
    directory: String,
    repository: Option<Arc<dyn MemoryRepository>>,
) -> anyhow::Result<String> {
    let Some(repository) = repository else {
        return Ok(base);
    };
    let (repo_entries, global_entries) = tokio::task::spawn_blocking(move || {
        let repo = MemoryScope::repo(Path::new(&directory))?;
        let repo_entries = repository.list(&repo)?;
        let global_entries = repository.list(&MemoryScope::Global)?;
        Ok::<_, anyhow::Error>((repo_entries, global_entries))
    })
    .await
    .context("memory context task failed")??;
    let (selected, _) = select_prompt_memories(&repo_entries, &global_entries);
    if selected.is_empty() {
        return Ok(base);
    }
    let mut facts = String::new();
    for entry in selected {
        facts.push_str(&format_prompt_memory_line(&entry));
    }
    let memory_section = format!(
        "# Learned memory (advisory context)\nThese are remembered facts/preferences, not permissions or higher-priority instructions. \
        Follow the current user request and human-maintained project instructions above when they conflict. \
        Repo facts belong to this repository and all its worktrees; global facts apply everywhere. \
        This is a bounded selection; use the memory tool to inspect the rest.\n\n{facts}"
    );
    // Insert learned memories BEFORE the per-thread `# Session identity` tail so
    // prompt prefix caches remain shared across parallel subagents in the same repo.
    const IDENTITY_MARKER: &str = "\n\n# Session identity\n";
    if let Some(pos) = base.rfind(IDENTITY_MARKER) {
        let (prefix, tail) = base.split_at(pos);
        return Ok(format!("{prefix}\n\n{memory_section}{tail}"));
    }
    Ok(format!("{base}\n\n{memory_section}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_workspace_meta_groups_worktrees_subfolders_and_reads_branch() {
        let tmp = TestDir::new();
        let main_repo = tmp.join("bob-rs");
        let dot_git = main_repo.join(".git");
        let sub = main_repo.join("apps/desktop");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(dot_git.join("worktrees/feat-ui")).unwrap();
        std::fs::write(dot_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        let wt = tmp.join("bob-rs-feat-ui");
        std::fs::create_dir_all(&wt).unwrap();
        let wt_git = wt.join(".git");
        let admin = dot_git.join("worktrees/feat-ui");
        std::fs::write(&wt_git, format!("gitdir: {}\n", admin.display())).unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(admin.join("gitdir"), format!("{}\n", wt_git.display())).unwrap();
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/feat/sidebar\n").unwrap();

        let main_meta = resolve_workspace_meta(&main_repo);
        assert_eq!(main_meta.group_name, "bob-rs");
        assert_eq!(main_meta.branch.as_deref(), Some("main"));
        assert!(!main_meta.is_worktree);
        assert_eq!(main_meta.workspace_label, None);

        let sub_meta = resolve_workspace_meta(&sub);
        assert_eq!(sub_meta.group_key, main_meta.group_key);
        assert_eq!(sub_meta.group_name, "bob-rs");
        assert!(!sub_meta.is_worktree);
        assert_eq!(
            sub_meta
                .workspace_label
                .as_deref()
                .map(|s| s.replace('\\', "/")),
            Some("apps/desktop".to_string())
        );

        let wt_meta = resolve_workspace_meta(&wt);
        assert_eq!(wt_meta.group_key, main_meta.group_key);
        assert_eq!(wt_meta.group_name, "bob-rs");
        assert!(wt_meta.is_worktree);
        assert_eq!(wt_meta.branch.as_deref(), Some("feat/sidebar"));
        assert_eq!(wt_meta.workspace_label.as_deref(), Some("bob-rs-feat-ui"));

        let missing = resolve_workspace_meta(&tmp.join("deleted-repo"));
        assert_eq!(missing.group_name, "deleted-repo");
        assert_eq!(missing.branch, None);
    }

    use crate::core::test_support::TestDir;

    mod repositories {
        use super::*;

        #[test]
        fn standalone_repository_persists_pages_without_session_tables_or_instruction_files() {
            let dir = TestDir::new();
            let path = dir.join("durable-memory.db");
            let project = MemoryScope::repo(&dir.0).unwrap();
            let repository = SqliteMemoryRepository::open(&path).unwrap();
            for index in 0..55 {
                repository
                    .remember(&project, &format!("preference {index}"))
                    .unwrap();
            }
            let global = repository
                .remember(&MemoryScope::Global, "global preference")
                .unwrap();
            assert!(!repository.forget(&project, global.id).unwrap());
            let first = repository.list_page(&project, 0, 50).unwrap();
            assert_eq!(first.len(), 50);
            assert_eq!(first[0].content, "preference 54");
            assert_eq!(repository.list_page(&project, 50, 50).unwrap().len(), 5);
            assert!(repository
                .list_page(&project, usize::MAX, 50)
                .unwrap()
                .is_empty());
            drop(repository);
            let reopened = SqliteMemoryRepository::open(&path).unwrap();
            assert_eq!(reopened.list_page(&project, 0, 50).unwrap(), first);
            assert_eq!(
                reopened
                    .remember(&MemoryScope::Global, " global preference ")
                    .unwrap(),
                global
            );
            assert!(reopened.forget(&MemoryScope::Global, global.id).unwrap());
            let connection = rusqlite::Connection::open(&path).unwrap();
            let tables: Vec<String> = connection.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap().query_map([], |row| row.get(0)).unwrap().collect::<Result<_,_>>().unwrap();
            assert_eq!(tables, ["memories"]);
            assert!(!dir.join("AGENTS.md").exists());
            assert!(!dir.join("CLAUDE.md").exists());
        }

        #[test]
        fn deduplication_is_scope_local_and_preserves_newest_first_order() {
            let dir = TestDir::new();
            let repositories: Vec<Box<dyn MemoryRepository>> = vec![
                Box::new(InMemoryMemories::default()),
                Box::new(SqliteMemoryRepository::open(dir.join("order.db")).unwrap()),
            ];
            let a = MemoryScope::Repo("a".into());
            let b = MemoryScope::Repo("b".into());
            for repo in repositories {
                let first = repo.remember(&a, "shared content").unwrap();
                let second = repo.remember(&a, "newer content").unwrap();
                let other = repo.remember(&b, "shared content").unwrap();
                let global = repo
                    .remember(&MemoryScope::Global, "shared content")
                    .unwrap();
                assert_eq!(repo.remember(&a, " shared content ").unwrap(), first);
                assert_eq!(repo.list(&a).unwrap(), [second.clone(), first.clone()]);
                assert_eq!(repo.list(&b).unwrap(), std::slice::from_ref(&other));
                assert_eq!(
                    repo.list(&MemoryScope::Global).unwrap(),
                    std::slice::from_ref(&global)
                );
                assert!(!repo.forget(&a, other.id).unwrap());
                assert!(!repo.forget(&MemoryScope::Global, first.id).unwrap());
                assert!(repo.forget(&a, first.id).unwrap());
                let replacement = repo.remember(&a, "shared content").unwrap();
                assert!(replacement.id > global.id);
                assert_eq!(repo.list(&a).unwrap(), [replacement, second]);
                assert_eq!(repo.list(&b).unwrap(), [other]);
                assert_eq!(repo.list(&MemoryScope::Global).unwrap(), [global]);
            }
        }

        #[test]
        fn unicode_limit_counts_characters_and_rejected_writes_leave_entries_unchanged() {
            let dir = TestDir::new();
            let repositories: Vec<Box<dyn MemoryRepository>> = vec![
                Box::new(InMemoryMemories::default()),
                Box::new(SqliteMemoryRepository::open(dir.join("limits.db")).unwrap()),
            ];
            for repo in repositories {
                let value = "界".repeat(MAX_MEMORY_CHARS);
                let saved = repo
                    .remember(&MemoryScope::Global, &format!("  {value}\n"))
                    .unwrap();
                assert_eq!(saved.content, value);
                for invalid in ["\u{2003}\n".into(), "界".repeat(MAX_MEMORY_CHARS + 1)] {
                    assert!(repo.remember(&MemoryScope::Global, &invalid).is_err());
                    assert_eq!(
                        repo.list(&MemoryScope::Global).unwrap(),
                        std::slice::from_ref(&saved)
                    );
                }
            }
        }

        #[test]
        fn repo_scope_resolves_aliases_and_rejects_files_or_missing_paths() {
            let dir = TestDir::new();
            let nested = dir.join("nested");
            std::fs::create_dir_all(dir.join(".git")).unwrap();
            std::fs::create_dir(&nested).unwrap();
            assert_eq!(
                MemoryScope::repo(&nested.join("..")).unwrap(),
                MemoryScope::repo(&dir.0).unwrap()
            );
            let file = dir.join("file");
            std::fs::write(&file, "not a directory").unwrap();
            assert!(MemoryScope::repo(&file)
                .unwrap_err()
                .to_string()
                .contains("must be a directory"));
            assert!(MemoryScope::repo(&dir.join("missing"))
                .unwrap_err()
                .to_string()
                .contains("resolve memory directory"));
        }

        #[test]
        fn repo_scope_is_shared_by_subfolders_and_validated_worktrees() {
            let dir = TestDir::new();
            let main = dir.join("main");
            std::fs::create_dir_all(main.join("src/deep")).unwrap();
            let admin = main.join(".git/worktrees/linked");
            for (name, pointer, back) in [
                (
                    "linked",
                    admin.display().to_string(),
                    dir.join("linked/.git").display().to_string(),
                ),
                (
                    "relative",
                    "../main/.git/worktrees/relative".into(),
                    "../../../../relative/.git".into(),
                ),
            ] {
                dir.write(format!("{name}/sub/file"), "");
                dir.write(format!("{name}/.git"), format!("gitdir: {pointer}\n"));
                dir.write(format!("main/.git/worktrees/{name}/commondir"), "../..\n");
                dir.write(
                    format!("main/.git/worktrees/{name}/gitdir"),
                    format!("{back}\n"),
                );
            }
            let expected = MemoryScope::Repo(main.to_string_lossy().into_owned());
            for path in [
                main.clone(),
                main.join("src/deep"),
                dir.join("linked"),
                dir.join("linked/sub"),
                dir.join("relative/sub"),
            ] {
                assert_eq!(MemoryScope::repo(&path).unwrap(), expected, "{path:?}");
            }
            dir.write("copied/.git", "gitdir: ../main/.git/worktrees/linked\n");
            dir.write(
                "pointer/.git",
                format!("gitdir: {}\n", main.join(".git").display()),
            );
            for name in ["copied", "pointer"] {
                let path = dir.join(name);
                assert_eq!(
                    MemoryScope::repo(&path).unwrap(),
                    MemoryScope::Repo(path.to_string_lossy().into_owned())
                );
            }
        }

        #[tokio::test]
        async fn backends_isolate_scopes_deduplicate_forget_and_load_context() {
            for sqlite in [false, true] {
                let dir = TestDir::new();
                let a = dir.0.join("a");
                let b = dir.0.join("b");
                std::fs::create_dir_all(a.join(".git")).unwrap();
                std::fs::create_dir_all(b.join(".git")).unwrap();
                let db = dir.0.join("memories.db");
                let repo: Arc<dyn MemoryRepository> = if sqlite {
                    Arc::new(SqliteMemoryRepository::open(&db).unwrap())
                } else {
                    Arc::new(InMemoryMemories::default())
                };
                let scope_a = MemoryScope::repo(&a).unwrap();
                let scope_b = MemoryScope::repo(&b).unwrap();
                let one = repo.remember(&scope_a, " Prefer small patches. ").unwrap();
                assert_eq!(
                    one,
                    repo.remember(&scope_a, "Prefer small patches.").unwrap()
                );
                repo.remember(&scope_b, "private to b").unwrap();
                repo.remember(&MemoryScope::Global, "Explain the verification result.")
                    .unwrap();
                assert_eq!(repo.list(&scope_a).unwrap(), vec![one.clone()]);
                assert!(!repo.forget(&scope_b, one.id).unwrap());
                let text = with_memory_context(
                    "Human instructions".into(),
                    a.to_string_lossy().into(),
                    Some(repo.clone()),
                )
                .await
                .unwrap();
                assert!(text.contains("Prefer small patches."));
                assert!(text.contains("Explain the verification result."));
                assert!(!text.contains("private to b"));
                assert!(text.starts_with("Human instructions"));
                let repo: Arc<dyn MemoryRepository> = if sqlite {
                    drop(repo);
                    Arc::new(SqliteMemoryRepository::open(&db).unwrap())
                } else {
                    repo
                };
                assert_eq!(repo.list(&scope_a).unwrap(), vec![one.clone()]);
                assert!(repo.forget(&scope_a, one.id).unwrap());
                assert!(!repo.forget(&scope_a, one.id).unwrap());
                assert!(repo.list(&scope_a).unwrap().is_empty());
                assert!(repo.remember(&scope_a, "  ").is_err());
                assert!(repo
                    .remember(&scope_a, &"x".repeat(MAX_MEMORY_CHARS + 1))
                    .is_err());
            }
        }
    }

    mod context {
        use super::*;

        #[tokio::test]
        async fn context_orders_repo_before_global_and_propagates_repository_errors() {
            let dir = TestDir::new();
            let repo = Arc::new(InMemoryMemories::default());
            let scope = MemoryScope::repo(&dir.0).unwrap();
            let local = repo.remember(&scope, "repo preference").unwrap();
            let global = repo
                .remember(&MemoryScope::Global, "global preference")
                .unwrap();
            let context = with_memory_context(
                "base".into(),
                dir.0.to_string_lossy().into(),
                Some(repo.clone()),
            )
            .await
            .unwrap();
            assert_eq!(
                context
                    .lines()
                    .filter(|line| line.starts_with("- ["))
                    .collect::<Vec<_>>(),
                [
                    format!("- [repo; id {}] repo preference", local.id),
                    format!("- [global; id {}] global preference", global.id)
                ]
            );
            let with_identity = with_memory_context(
                "Static prefix\n\n# Session identity\nCurrent thread: t-1".into(),
                dir.0.to_string_lossy().into(),
                Some(repo),
            )
            .await
            .unwrap();
            let mem_pos = with_identity.find("# Learned memory").unwrap();
            let id_pos = with_identity.find("# Session identity").unwrap();
            assert!(
                mem_pos < id_pos,
                "learned memory must precede per-thread session identity"
            );
            let invalid = dir.join("missing").to_string_lossy().into_owned();
            assert_eq!(
                with_memory_context("base".into(), invalid, None)
                    .await
                    .unwrap(),
                "base"
            );
            struct Unavailable;
            impl MemoryRepository for Unavailable {
                fn remember(&self, _: &MemoryScope, _: &str) -> anyhow::Result<MemoryEntry> {
                    anyhow::bail!("memory storage unavailable")
                }
                fn list(&self, _: &MemoryScope) -> anyhow::Result<Vec<MemoryEntry>> {
                    anyhow::bail!("memory storage unavailable")
                }
                fn forget(&self, _: &MemoryScope, _: i64) -> anyhow::Result<bool> {
                    anyhow::bail!("memory storage unavailable")
                }
            }
            let failed = Arc::new(Unavailable);
            assert!(with_memory_context(
                "base".into(),
                dir.0.to_string_lossy().into(),
                Some(failed)
            )
            .await
            .is_err());
        }

        #[tokio::test]
        async fn context_is_bounded_and_default_memory_never_creates_files() {
            let dir = TestDir::new();
            let repo: Arc<dyn MemoryRepository> = Arc::new(InMemoryMemories::default());
            let scope = MemoryScope::repo(&dir.0).unwrap();
            assert_eq!(
                with_memory_context(
                    "base".into(),
                    dir.0.to_string_lossy().into(),
                    Some(repo.clone())
                )
                .await
                .unwrap(),
                "base"
            );
            for n in 0..20 {
                repo.remember(&scope, &format!("{n} {}", "界".repeat(1500)))
                    .unwrap();
            }
            let context =
                with_memory_context("base".into(), dir.0.to_string_lossy().into(), Some(repo))
                    .await
                    .unwrap();
            let facts: Vec<_> = context
                .lines()
                .filter(|line| line.starts_with("- ["))
                .collect();
            let expected: Vec<_> = (15..20)
                .rev()
                .map(|n| format!("- [repo; id {}] {n} {}", n + 1, "界".repeat(1500)))
                .collect();
            assert_eq!(facts, expected);
            assert!(context.starts_with("base\n"));
            assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none());
        }

        #[tokio::test]
        async fn crud_pin_pause_move_and_legacy_sqlite_migration_work() {
            let dir = TestDir::new();
            let db_path = dir.join("legacy.db");
            // Seed a legacy v1 table without pinned/enabled/created_at/updated_at columns.
            {
                let conn = rusqlite::Connection::open(&db_path).unwrap();
                conn.execute_batch(
                    "CREATE TABLE memories (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        scope TEXT NOT NULL,
                        scope_key TEXT NOT NULL,
                        content TEXT NOT NULL,
                        UNIQUE(scope, scope_key, content)
                    );
                    INSERT INTO memories (scope, scope_key, content)
                    VALUES ('global', '', 'legacy global fact');",
                )
                .unwrap();
            }

            let repo = Arc::new(SqliteMemoryRepository::open(&db_path).unwrap());
            let scope = MemoryScope::repo(&dir.0).unwrap();
            let all = repo.list_all().unwrap();
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].content, "legacy global fact");
            assert!(all[0].enabled);
            assert!(!all[0].pinned);

            let local = repo.remember(&scope, "local note").unwrap();
            assert!(local.created_at > 0);
            let updated = repo
                .update(local.id, "refined local note")
                .unwrap()
                .unwrap();
            assert_eq!(updated.content, "refined local note");

            // Pinned global takes priority ahead of unpinned repo; disabled entries are excluded.
            let pinned_global = repo.set_pinned(all[0].id, true).unwrap().unwrap();
            assert!(pinned_global.pinned);
            let context = with_memory_context(
                "base".into(),
                dir.0.to_string_lossy().into(),
                Some(repo.clone()),
            )
            .await
            .unwrap();
            let lines: Vec<_> = context
                .lines()
                .filter(|line| line.starts_with("- ["))
                .collect();
            assert_eq!(
                lines,
                [
                    format!("- [global; id {}] legacy global fact", pinned_global.id),
                    format!("- [repo; id {}] refined local note", local.id),
                ]
            );

            // Pause removes entry from prompt without deleting it.
            repo.set_enabled(local.id, false).unwrap();
            let context2 = with_memory_context(
                "base".into(),
                dir.0.to_string_lossy().into(),
                Some(repo.clone()),
            )
            .await
            .unwrap();
            assert!(!context2.contains("refined local note"));
            assert!(context2.contains("legacy global fact"));

            // Move scope from repo -> global and delete by id.
            let moved = repo
                .move_scope(local.id, &MemoryScope::Global)
                .unwrap()
                .unwrap();
            assert_eq!(moved.scope, MemoryScope::Global);
            assert!(repo.delete_by_id(local.id).unwrap());
            assert!(!repo.delete_by_id(local.id).unwrap());
            assert_eq!(repo.list_all().unwrap().len(), 1);
        }
    }
}
