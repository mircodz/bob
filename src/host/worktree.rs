//! Deterministic git worktree, review snapshot, verify gate, and atomic
//! integration-branch merge primitives for parallel multi-agent tasks.
//!
//! All mutating operations keep the user's primary repository checkout (`repo_root`)
//! untouched: workers execute inside `.bob/worktrees/<mission>/<task>` on task
//! branches, and approved commits advance `refs/heads/<integration_branch>` via
//! compare-and-swap (`git update-ref`) after rebasing and verifying inside the
//! task worktree.

use anyhow::{bail, ensure, Context};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const GIT_OP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REVIEW_DIFF_BYTES: usize = 512 * 1024;
const MAX_VERIFY_STREAM_BYTES: usize = 128 * 1024;
const MAX_SLUG_LEN: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorktree {
    pub path: PathBuf,
    pub branch: String,
    pub mission_slug: String,
    pub task_slug: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSnapshot {
    pub base_sha: String,
    pub head_sha: String,
    pub commit_count: u32,
    pub changed_files: Vec<String>,
    pub diff: String,
    pub diff_truncated: bool,
    pub has_uncommitted_changes: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyGateResult {
    pub passed: bool,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MergeOutcome {
    Merged {
        commit_sha: String,
        already_up_to_date: bool,
    },
    DirtyWorktree {
        status: String,
    },
    RebaseConflict {
        conflicting_files: Vec<String>,
        details: String,
    },
    VerifyFailed {
        gate: VerifyGateResult,
    },
    RefChanged {
        expected_sha: String,
        details: String,
    },
}

/// Validates and normalizes an identifier used for branch names and worktree directories.
pub fn validate_slug(raw: &str) -> anyhow::Result<String> {
    let slug = raw.trim().to_ascii_lowercase();
    ensure!(
        !slug.is_empty() && slug.len() <= MAX_SLUG_LEN,
        "slug must be 1..={MAX_SLUG_LEN} ASCII characters"
    );
    ensure!(
        !slug.starts_with('-') && !slug.starts_with('.') && !slug.ends_with('.'),
        "slug '{slug}' cannot start with '-' or '.' or end with '.'"
    );
    ensure!(!slug.contains(".."), "slug '{slug}' cannot contain '..'");
    ensure!(
        slug.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')),
        "slug '{slug}' may only contain [a-z0-9_-]"
    );
    Ok(slug)
}

pub fn mission_integration_branch(mission_slug: &str) -> anyhow::Result<String> {
    let slug = validate_slug(mission_slug)?;
    Ok(format!("mission/{slug}"))
}

pub fn task_branch_name(mission_slug: &str, task_slug: &str) -> anyhow::Result<String> {
    let mission = validate_slug(mission_slug)?;
    let task = validate_slug(task_slug)?;
    Ok(format!("mission-task/{mission}/{task}"))
}

pub fn task_worktree_path(
    repo_root: &Path,
    mission_slug: &str,
    task_slug: &str,
) -> anyhow::Result<PathBuf> {
    let mission = validate_slug(mission_slug)?;
    let task = validate_slug(task_slug)?;
    Ok(repo_root
        .join(".bob")
        .join("worktrees")
        .join(mission)
        .join(task))
}

async fn run_git_cmd(cwd: &Path, args: &[&str]) -> anyhow::Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    tokio::time::timeout(GIT_OP_TIMEOUT, cmd.output())
        .await
        .with_context(|| {
            format!(
                "git {:?} timed out after {}s",
                args,
                GIT_OP_TIMEOUT.as_secs()
            )
        })?
        .with_context(|| format!("failed to invoke git {:?}", args))
}

async fn run_git_checked(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = run_git_cmd(cwd, args).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        bail!("git {:?} failed: {detail}", args);
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn ref_exists(repo_root: &Path, full_ref: &str) -> anyhow::Result<bool> {
    let out = run_git_cmd(repo_root, &["show-ref", "--verify", "--quiet", full_ref]).await?;
    Ok(out.status.success())
}

/// Ensures mission worktrees are ignored locally via `.git/info/exclude` if not already ignored,
/// without ever mutating tracked `.gitignore` files.
async fn ensure_local_bob_exclude(repo_root: &Path) -> anyhow::Result<()> {
    let check = run_git_cmd(repo_root, &["check-ignore", "-q", ".bob/worktrees/"]).await?;
    if check.status.success() {
        return Ok(());
    }
    let common_dir_raw = run_git_checked(repo_root, &["rev-parse", "--git-common-dir"]).await?;
    let common_dir = if Path::new(&common_dir_raw).is_absolute() {
        PathBuf::from(common_dir_raw)
    } else {
        repo_root.join(common_dir_raw)
    };
    let info_dir = common_dir.join("info");
    tokio::fs::create_dir_all(&info_dir).await?;
    let exclude = info_dir.join("exclude");
    use tokio::io::AsyncWriteExt;
    tokio::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(exclude)
        .await?
        .write_all(b"\n/.bob/worktrees/\n")
        .await?;
    Ok(())
}

/// Creates `refs/heads/<integration_branch>` at `base_ref` (default `HEAD`) if it does not
/// already exist, returning its commit SHA without modifying `repo_root`'s working tree.
pub async fn ensure_mission_branch(
    repo_root: &Path,
    integration_branch: &str,
    base_ref: Option<&str>,
) -> anyhow::Result<String> {
    let full_ref = format!("refs/heads/{integration_branch}");
    if ref_exists(repo_root, &full_ref).await? {
        return run_git_checked(repo_root, &["rev-parse", &full_ref]).await;
    }
    let target = base_ref.unwrap_or("HEAD");
    let base_sha = run_git_checked(
        repo_root,
        &["rev-parse", "--verify", &format!("{target}^{{commit}}")],
    )
    .await?;
    run_git_checked(repo_root, &["branch", integration_branch, &base_sha]).await?;
    Ok(base_sha)
}

/// Allocates (or reuses) an isolated git worktree at `.bob/worktrees/<mission>/<task>`
/// checked out on branch `mission-task/<mission>/<task>` rooted at `integration_branch`.
pub async fn allocate_task_worktree(
    repo_root: &Path,
    mission_slug: &str,
    task_slug: &str,
    integration_branch: &str,
) -> anyhow::Result<TaskWorktree> {
    let mission = validate_slug(mission_slug)?;
    let task = validate_slug(task_slug)?;
    let branch = task_branch_name(&mission, &task)?;
    let path = task_worktree_path(repo_root, &mission, &task)?;

    ensure!(
        integration_branch == mission_integration_branch(&mission)?,
        "wrong integration branch for mission"
    );
    ensure_local_bob_exclude(repo_root).await?;

    if path.join(".git").exists() {
        check_task_branch(&path, &branch).await?;
        return Ok(TaskWorktree {
            path,
            branch,
            mission_slug: mission,
            task_slug: task,
        });
    }

    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let path_str = path.to_str().context("worktree path is not valid UTF-8")?;
    let full_branch_ref = format!("refs/heads/{branch}");
    if ref_exists(repo_root, &full_branch_ref).await? {
        run_git_checked(repo_root, &["worktree", "add", path_str, &branch]).await?;
    } else {
        run_git_checked(
            repo_root,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                path_str,
                integration_branch,
            ],
        )
        .await?;
    }

    Ok(TaskWorktree {
        path,
        branch,
        mission_slug: mission,
        task_slug: task,
    })
}

/// Captures an immutable review snapshot comparing `HEAD` in `worktree` against
/// its merge-base with `integration_branch`.
pub async fn capture_review_snapshot(
    worktree: &Path,
    integration_branch: &str,
) -> anyhow::Result<ReviewSnapshot> {
    let head_sha = run_git_checked(worktree, &["rev-parse", "HEAD"]).await?;
    let base_sha =
        run_git_checked(worktree, &["merge-base", integration_branch, &head_sha]).await?;
    let range = format!("{base_sha}..{head_sha}");

    let commit_count: u32 = run_git_checked(worktree, &["rev-list", "--count", &range])
        .await?
        .parse()
        .context("invalid git commit count")?;

    let files_raw = run_git_checked(
        worktree,
        &["-c", "core.quotepath=false", "diff", "--name-only", &range],
    )
    .await?;
    let changed_files: Vec<String> = files_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();

    let diff_out = run_git_cmd(worktree, &["-c", "core.quotepath=false", "diff", &range]).await?;
    ensure!(
        diff_out.status.success(),
        "git diff failed: {}",
        String::from_utf8_lossy(&diff_out.stderr).trim()
    );
    let (diff, diff_truncated) = bounded_utf8(&diff_out.stdout, MAX_REVIEW_DIFF_BYTES);

    let status_raw = run_git_checked(worktree, &["status", "--porcelain"]).await?;
    let has_uncommitted_changes = !status_raw.trim().is_empty();

    Ok(ReviewSnapshot {
        base_sha,
        head_sha,
        commit_count,
        changed_files,
        diff,
        diff_truncated,
        has_uncommitted_changes,
    })
}

/// Executes a deterministic verification command inside `worktree` with bounded output.
pub async fn run_verify_gate(
    worktree: &Path,
    command: &str,
    timeout: Duration,
) -> anyhow::Result<VerifyGateResult> {
    let start = Instant::now();
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-lc", command]);
        c
    };
    cmd.current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(output)) => {
            let (stdout, _) = bounded_utf8(&output.stdout, MAX_VERIFY_STREAM_BYTES);
            let (stderr, _) = bounded_utf8(&output.stderr, MAX_VERIFY_STREAM_BYTES);
            Ok(VerifyGateResult {
                passed: output.status.success(),
                timed_out: false,
                exit_code: output.status.code(),
                duration_ms: start.elapsed().as_millis() as u64,
                stdout,
                stderr,
            })
        }
        Ok(Err(err)) => {
            Err(err).with_context(|| format!("failed to spawn verify gate `{command}`"))
        }
        Err(_) => Ok(VerifyGateResult {
            passed: false,
            timed_out: true,
            exit_code: None,
            duration_ms: start.elapsed().as_millis() as u64,
            stdout: String::new(),
            stderr: format!("verification gate timed out after {}s", timeout.as_secs()),
        }),
    }
}

async fn check_task_branch(path: &Path, branch: &str) -> anyhow::Result<()> {
    ensure!(
        path.join(".git").is_file() && !path.is_symlink(),
        "expected a linked task worktree"
    );
    let current = run_git_checked(path, &["branch", "--show-current"]).await?;
    ensure!(current == branch, "expected {branch}, found {current}");
    Ok(())
}

async fn check_integration_detached(repo_root: &Path, full_ref: &str) -> anyhow::Result<()> {
    let checkout = run_git_checked(
        repo_root,
        &["for-each-ref", "--format=%(worktreepath)", full_ref],
    )
    .await?;
    ensure!(
        checkout.is_empty(),
        "integration branch is checked out at {checkout}"
    );
    Ok(())
}

/// Rebase-verify-merge of a task worktree onto `integration_branch`.
///
/// Never checks out or modifies `repo_root`: rebases inside `task.path`, runs the
/// optional verify gate on the rebased tree, atomically advances
/// `refs/heads/<integration_branch>` with compare-and-swap (`git update-ref`), and
/// cleans up the task worktree and branch on success.
pub async fn merge_task_into_integration(
    repo_root: &Path,
    task: &TaskWorktree,
    integration_branch: &str,
    verify_cmd: Option<&str>,
    verify_timeout: Duration,
) -> anyhow::Result<MergeOutcome> {
    ensure!(
        integration_branch == mission_integration_branch(&task.mission_slug)?
            && task.branch == task_branch_name(&task.mission_slug, &task.task_slug)?
            && task.path == task_worktree_path(repo_root, &task.mission_slug, &task.task_slug)?,
        "task does not match mission worktree"
    );
    check_task_branch(&task.path, &task.branch).await?;
    let status = run_git_checked(&task.path, &["status", "--porcelain", "-uall"]).await?;
    if !status.trim().is_empty() {
        return Ok(MergeOutcome::DirtyWorktree { status });
    }

    let full_integration_ref = format!("refs/heads/{integration_branch}");
    check_integration_detached(repo_root, &full_integration_ref).await?;
    let old_integration_sha =
        run_git_checked(repo_root, &["rev-parse", &full_integration_ref]).await?;

    // Rebase the task branch onto the current integration branch tip inside the task worktree.
    let rebase = run_git_cmd(
        &task.path,
        &[
            "-c",
            "rebase.updateRefs=false",
            "rebase",
            &old_integration_sha,
        ],
    )
    .await?;
    if !rebase.status.success() {
        let conflicts_out = run_git_cmd(&task.path, &["diff", "--name-only", "--diff-filter=U"])
            .await
            .ok();
        let conflicting_files = conflicts_out
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let details = String::from_utf8_lossy(&rebase.stderr).trim().to_owned();
        let _ = run_git_cmd(&task.path, &["rebase", "--abort"]).await;
        return Ok(MergeOutcome::RebaseConflict {
            conflicting_files,
            details,
        });
    }

    let new_head_sha = run_git_checked(&task.path, &["rev-parse", "HEAD"]).await?;
    if new_head_sha == old_integration_sha {
        remove_task_worktree(repo_root, &task.path, Some(&task.branch)).await?;
        return Ok(MergeOutcome::Merged {
            commit_sha: old_integration_sha,
            already_up_to_date: true,
        });
    }

    if let Some(cmd) = verify_cmd {
        let gate = run_verify_gate(&task.path, cmd, verify_timeout).await?;
        if !gate.passed {
            return Ok(MergeOutcome::VerifyFailed { gate });
        }
    }

    check_task_branch(&task.path, &task.branch).await?;
    ensure!(
        run_git_checked(&task.path, &["rev-parse", "HEAD"]).await? == new_head_sha,
        "task HEAD changed during verification"
    );
    let status = run_git_checked(&task.path, &["status", "--porcelain", "-uall"]).await?;
    if !status.is_empty() {
        return Ok(MergeOutcome::DirtyWorktree { status });
    }
    check_integration_detached(repo_root, &full_integration_ref).await?;
    // Compare-and-swap advance of `refs/heads/<integration_branch>` without touching `repo_root`.
    let cas = run_git_cmd(
        repo_root,
        &[
            "update-ref",
            &full_integration_ref,
            &new_head_sha,
            &old_integration_sha,
        ],
    )
    .await?;
    if !cas.status.success() {
        return Ok(MergeOutcome::RefChanged {
            expected_sha: old_integration_sha,
            details: String::from_utf8_lossy(&cas.stderr).trim().to_owned(),
        });
    }

    remove_task_worktree(repo_root, &task.path, Some(&task.branch)).await?;
    Ok(MergeOutcome::Merged {
        commit_sha: new_head_sha,
        already_up_to_date: false,
    })
}

/// Removes a task worktree and optionally deletes its task branch.
pub async fn remove_task_worktree(
    repo_root: &Path,
    worktree: &Path,
    branch: Option<&str>,
) -> anyhow::Result<()> {
    if !worktree.try_exists()? {
        return Ok(());
    }
    if let Some(branch) = branch {
        check_task_branch(worktree, branch).await?;
    }
    let path = worktree
        .to_str()
        .context("worktree path is not valid UTF-8")?;
    run_git_checked(repo_root, &["worktree", "remove", path]).await?;
    if let Some(branch) = branch {
        run_git_checked(repo_root, &["branch", "-D", branch]).await?;
    }
    Ok(())
}

/// Removes clean task worktrees, retaining unmerged task branches for recovery.
pub async fn cleanup_mission_worktrees(
    repo_root: &Path,
    mission_slug: &str,
) -> anyhow::Result<usize> {
    let mission = validate_slug(mission_slug)?;
    let dir = repo_root.join(".bob").join("worktrees").join(&mission);
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut removed = 0usize;
    let mut entries = tokio::fs::read_dir(&dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if entry.file_type().await?.is_dir() && path.join(".git").is_file() {
            let task_name = entry.file_name().to_string_lossy().into_owned();
            let branch = task_branch_name(&mission, &task_name)?;
            check_task_branch(&path, &branch).await?;
            remove_task_worktree(repo_root, &path, None).await?;
            removed += 1;
        }
    }
    let _ = tokio::fs::remove_dir(&dir).await;
    Ok(removed)
}

fn bounded_utf8(bytes: &[u8], limit: usize) -> (String, bool) {
    if bytes.len() <= limit {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    let mut end = limit;
    while end > 0 && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    let mut text = String::from_utf8_lossy(&bytes[..end]).into_owned();
    text.push_str("\n... (truncated)");
    (text, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRepo {
        dir: PathBuf,
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn init_temp_repo(name: &str) -> TempRepo {
        let dir = std::env::temp_dir().join(format!("bob-wt-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        run_git_checked(&dir, &["init", "-b", "main"])
            .await
            .unwrap();
        run_git_checked(&dir, &["config", "user.name", "Bob Test"])
            .await
            .unwrap();
        run_git_checked(&dir, &["config", "user.email", "bob@example.com"])
            .await
            .unwrap();
        std::fs::write(dir.join("README.md"), "# demo\n").unwrap();
        std::fs::write(dir.join("shared.txt"), "line 1\nline 2\n").unwrap();
        run_git_checked(&dir, &["add", "."]).await.unwrap();
        run_git_checked(&dir, &["commit", "-m", "initial commit"])
            .await
            .unwrap();
        TempRepo { dir }
    }

    async fn commit_file(worktree: &Path, name: &str, contents: &str, msg: &str) {
        std::fs::write(worktree.join(name), contents).unwrap();
        run_git_checked(worktree, &["add", name]).await.unwrap();
        run_git_checked(worktree, &["commit", "-m", msg])
            .await
            .unwrap();
    }

    #[test]
    fn validate_slug_rejects_traversal_and_bad_refs() {
        assert_eq!(validate_slug("Auth-Flow_1").unwrap(), "auth-flow_1");
        assert!(validate_slug("").is_err());
        assert!(validate_slug("../escape").is_err());
        assert!(validate_slug("a/b").is_err());
        assert!(validate_slug("-leading-dash").is_err());
        assert!(validate_slug("a..b").is_err());
    }

    #[tokio::test]
    async fn parallel_worktrees_merge_sequentially_without_touching_dirty_main_checkout() {
        let repo = init_temp_repo("parallel-merge").await;

        // Dirty the user's primary `main` checkout — mission ops must never touch it!
        std::fs::write(repo.dir.join("README.md"), "# dirty local work\n").unwrap();
        let main_sha_before = run_git_checked(&repo.dir, &["rev-parse", "main"])
            .await
            .unwrap();

        let integration = mission_integration_branch("payments").unwrap();
        let base_sha = ensure_mission_branch(&repo.dir, &integration, Some("main"))
            .await
            .unwrap();
        assert_eq!(base_sha, main_sha_before);

        let wt1 = allocate_task_worktree(&repo.dir, "payments", "card-1", &integration)
            .await
            .unwrap();
        let wt2 = allocate_task_worktree(&repo.dir, "payments", "card-2", &integration)
            .await
            .unwrap();

        // Re-allocating an existing worktree reuses it cleanly.
        let wt1_reused = allocate_task_worktree(&repo.dir, "payments", "card-1", &integration)
            .await
            .unwrap();
        assert_eq!(wt1_reused.path, wt1.path);

        // Both workers commit disjoint files concurrently in their own worktrees.
        commit_file(&wt1.path, "alpha.txt", "alpha body\n", "add alpha").await;
        commit_file(&wt2.path, "beta.txt", "beta body\n", "add beta").await;

        let snap1 = capture_review_snapshot(&wt1.path, &integration)
            .await
            .unwrap();
        assert_eq!(snap1.commit_count, 1);
        assert_eq!(snap1.changed_files, vec!["alpha.txt"]);
        assert!(snap1.diff.contains("+alpha body"));
        assert!(!snap1.has_uncommitted_changes);

        let verify_ok = if cfg!(target_os = "windows") {
            "exit 0"
        } else {
            "test -f alpha.txt || test -f beta.txt"
        };

        // Merge card 1, then card 2 (card 2 rebases cleanly onto card 1!).
        let m1 = merge_task_into_integration(
            &repo.dir,
            &wt1,
            &integration,
            Some(verify_ok),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        assert!(matches!(
            m1,
            MergeOutcome::Merged {
                already_up_to_date: false,
                ..
            }
        ));
        assert!(!wt1.path.exists());

        let m2 = merge_task_into_integration(
            &repo.dir,
            &wt2,
            &integration,
            Some(verify_ok),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        assert!(matches!(
            m2,
            MergeOutcome::Merged {
                already_up_to_date: false,
                ..
            }
        ));
        assert!(!wt2.path.exists());

        // Integration branch contains BOTH commits, while primary checkout stayed on dirty `main`!
        let files_in_integration =
            run_git_checked(&repo.dir, &["ls-tree", "--name-only", &integration])
                .await
                .unwrap();
        assert!(files_in_integration.contains("alpha.txt"));
        assert!(files_in_integration.contains("beta.txt"));
        assert_eq!(
            run_git_checked(&repo.dir, &["branch", "--show-current"])
                .await
                .unwrap(),
            "main"
        );
        assert_eq!(
            std::fs::read_to_string(repo.dir.join("README.md")).unwrap(),
            "# dirty local work\n"
        );
        assert_eq!(
            run_git_checked(&repo.dir, &["rev-parse", "main"])
                .await
                .unwrap(),
            main_sha_before
        );
    }

    #[tokio::test]
    async fn verify_edits_and_mismatched_worktrees_are_preserved() {
        let repo = init_temp_repo("preserve").await;
        let integration = "mission/demo";
        let base = ensure_mission_branch(&repo.dir, integration, None)
            .await
            .unwrap();
        let task = allocate_task_worktree(&repo.dir, "demo", "one", integration)
            .await
            .unwrap();
        commit_file(&task.path, "change", "ok", "change").await;
        let result = merge_task_into_integration(
            &repo.dir,
            &task,
            integration,
            Some("echo dirty > local.txt"),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(matches!(result, MergeOutcome::DirtyWorktree { .. }));
        assert_eq!(
            run_git_checked(&repo.dir, &["rev-parse", integration])
                .await
                .unwrap(),
            base
        );
        assert!(cleanup_mission_worktrees(&repo.dir, "demo").await.is_err());
        run_git_checked(&task.path, &["switch", "-c", "other"])
            .await
            .unwrap();
        assert!(
            allocate_task_worktree(&repo.dir, "demo", "one", integration)
                .await
                .is_err()
        );
        assert!(task.path.join("local.txt").exists());
    }

    #[tokio::test]
    async fn merge_reports_rebase_conflict_verify_failure_and_dirty_worktree_safely() {
        let repo = init_temp_repo("conflicts-and-gates").await;
        let integration = mission_integration_branch("safety").unwrap();
        ensure_mission_branch(&repo.dir, &integration, Some("main"))
            .await
            .unwrap();

        let wt1 = allocate_task_worktree(&repo.dir, "safety", "t1", &integration)
            .await
            .unwrap();
        let wt2 = allocate_task_worktree(&repo.dir, "safety", "t2", &integration)
            .await
            .unwrap();

        // Dirty worktree guard refuses to merge uncommitted edits.
        std::fs::write(wt1.path.join("uncommitted.txt"), "wip").unwrap();
        let dirty = merge_task_into_integration(
            &repo.dir,
            &wt1,
            &integration,
            None,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(matches!(dirty, MergeOutcome::DirtyWorktree { .. }));
        std::fs::remove_file(wt1.path.join("uncommitted.txt")).unwrap();

        // Verify gate failure prevents advancing integration branch and keeps worktree intact.
        commit_file(&wt1.path, "shared.txt", "from t1\n", "t1 change").await;
        let int_before_fail = run_git_checked(&repo.dir, &["rev-parse", &integration])
            .await
            .unwrap();
        let failed = merge_task_into_integration(
            &repo.dir,
            &wt1,
            &integration,
            Some("exit 1"),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(matches!(
            failed,
            MergeOutcome::VerifyFailed {
                gate: VerifyGateResult {
                    passed: false,
                    exit_code: Some(1),
                    ..
                }
            }
        ));
        assert_eq!(
            run_git_checked(&repo.dir, &["rev-parse", &integration])
                .await
                .unwrap(),
            int_before_fail
        );
        assert!(wt1.path.exists());

        // Now let t1 merge without failing gate, then t2 edits the same line -> rebase conflict!
        let ok = merge_task_into_integration(
            &repo.dir,
            &wt1,
            &integration,
            None,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(matches!(ok, MergeOutcome::Merged { .. }));

        commit_file(
            &wt2.path,
            "shared.txt",
            "from t2 conflicting\n",
            "t2 change",
        )
        .await;
        let int_before_conflict = run_git_checked(&repo.dir, &["rev-parse", &integration])
            .await
            .unwrap();
        let conflict = merge_task_into_integration(
            &repo.dir,
            &wt2,
            &integration,
            None,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        match conflict {
            MergeOutcome::RebaseConflict {
                conflicting_files, ..
            } => {
                assert_eq!(conflicting_files, vec!["shared.txt"]);
            }
            other => panic!("expected RebaseConflict, got {other:?}"),
        }
        // Rebase was cleanly aborted (worktree clean) and integration branch untouched.
        assert_eq!(
            run_git_checked(&wt2.path, &["status", "--porcelain"])
                .await
                .unwrap(),
            ""
        );
        assert_eq!(
            run_git_checked(&repo.dir, &["rev-parse", &integration])
                .await
                .unwrap(),
            int_before_conflict
        );

        let cleaned = cleanup_mission_worktrees(&repo.dir, "safety")
            .await
            .unwrap();
        assert_eq!(cleaned, 1);
        assert!(!wt2.path.exists());
        assert!(ref_exists(&repo.dir, &format!("refs/heads/{}", wt2.branch))
            .await
            .unwrap());
    }
}
