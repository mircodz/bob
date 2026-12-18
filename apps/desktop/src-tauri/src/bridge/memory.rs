use super::DesktopState;
use crate::dto::MemorySnapshotDto;
use anyhow::{anyhow, Context, Result};
use bob::host::build_memory_snapshot;
use std::path::Path;

impl DesktopState {
    pub async fn list_memories(&self, workspace: Option<String>) -> Result<MemorySnapshotDto> {
        self.host.list_memories(workspace).await
    }

    pub async fn create_memory(
        &self,
        scope: String,
        directory: Option<String>,
        content: String,
        pinned: Option<bool>,
        enabled: Option<bool>,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.host.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let target = resolve_memory_scope(&scope, directory.as_deref())?;
            let entry = repo.remember(&target, &content)?;
            if let Some(p) = pinned {
                if p != entry.pinned {
                    repo.set_pinned(entry.id, p)?;
                }
            }
            if let Some(e) = enabled {
                if e != entry.enabled {
                    repo.set_enabled(entry.id, e)?;
                }
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("create memory task failed")?
    }

    pub async fn update_memory(
        &self,
        id: i64,
        content: String,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.host.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let updated = repo.update(id, &content)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("update memory task failed")?
    }

    pub async fn set_memory_pinned(
        &self,
        id: i64,
        pinned: bool,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.host.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let updated = repo.set_pinned(id, pinned)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("pin memory task failed")?
    }

    pub async fn set_memory_enabled(
        &self,
        id: i64,
        enabled: bool,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.host.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let updated = repo.set_enabled(id, enabled)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("toggle memory task failed")?
    }

    pub async fn move_memory_scope(
        &self,
        id: i64,
        scope: String,
        directory: Option<String>,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.host.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            let target = resolve_memory_scope(&scope, directory.as_deref())?;
            let updated = repo.move_scope(id, &target)?;
            if updated.is_none() {
                anyhow::bail!("memory not found");
            }
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("move memory scope task failed")?
    }

    pub async fn delete_memory(
        &self,
        id: i64,
        active_workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let database = self.host.database.clone();
        tokio::task::spawn_blocking(move || {
            use bob::core::memory::MemoryRepository;
            let repo = bob::storage::open_memories_store(&database)?;
            repo.delete_by_id(id)?;
            build_memory_snapshot(&repo, active_workspace.as_deref())
        })
        .await
        .context("delete memory task failed")?
    }
}

fn resolve_memory_scope(
    scope: &str,
    directory: Option<&str>,
) -> Result<bob::core::memory::MemoryScope> {
    use bob::core::memory::MemoryScope;
    match scope {
        "global" => Ok(MemoryScope::Global),
        "repo" | "project" => {
            let dir = directory
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("repo scope requires a workspace directory"))?;
            let path = Path::new(dir);
            if path.is_dir() {
                MemoryScope::repo(path)
            } else {
                Ok(MemoryScope::Repo(dir.to_owned()))
            }
        }
        other => anyhow::bail!("unknown memory scope: {other}"),
    }
}
