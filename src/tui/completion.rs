use super::{commands::COMMANDS, state::Draft};
use bob::core::commands::CustomCommand;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Slash,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub label: String,
    pub description: String,
}

#[derive(Default)]
pub(super) struct Completion {
    pub items: Vec<Item>,
    pub selected: usize,
    pub kind: Option<Kind>,
    at: Option<usize>,
}

impl Completion {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub fn refresh(&mut self, draft: &Draft, custom: &[CustomCommand], files: &[String]) {
        self.refresh_with_jobs(draft, custom, files, &[]);
    }

    #[cfg(test)]
    pub fn refresh_with_jobs(
        &mut self,
        draft: &Draft,
        custom: &[CustomCommand],
        files: &[String],
        jobs: &[bob::kernel::JobSummary],
    ) {
        self.refresh_with_context(draft, custom, files, jobs, &[]);
    }

    pub fn refresh_with_context(
        &mut self,
        draft: &Draft,
        custom: &[CustomCommand],
        files: &[String],
        jobs: &[bob::kernel::JobSummary],
        models: &[String],
    ) {
        if let Some((at, query)) = at_token(draft) {
            self.kind = Some(Kind::File);
            self.at = Some(at);
            self.items = fuzzy_rank(files, query, 8)
                .into_iter()
                .map(|label| Item {
                    label: label.to_owned(),
                    description: String::new(),
                })
                .collect();
        } else if draft.text.starts_with('/') && !draft.text.contains(char::is_whitespace) {
            self.kind = Some(Kind::Slash);
            self.at = None;
            self.items = COMMANDS
                .iter()
                .map(|(label, description)| Item {
                    label: (*label).into(),
                    description: (*description).into(),
                })
                .chain(custom.iter().map(|command| Item {
                    label: format!("/{}", command.name),
                    description: command.description.clone(),
                }))
                .filter(|item| item.label.starts_with(&draft.text))
                .collect();
            if !jobs.is_empty() && draft.text.len() >= 2 && "/jobs".starts_with(&draft.text) {
                if let Some(job_items) = slash_argument_items("/jobs ", jobs, models) {
                    self.items.extend(job_items);
                }
            }
        } else if let Some(items) = slash_argument_items(&draft.text, jobs, models) {
            self.kind = Some(Kind::Slash);
            self.at = None;
            self.items = items;
        } else {
            self.clear();
        }
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    pub fn accept(&mut self, draft: &mut Draft) -> Option<Kind> {
        let item = self.items.get(self.selected)?;
        let kind = self.kind?;
        let accepted = match kind {
            Kind::Slash => draft.replace(0..draft.text.len(), &item.label),
            Kind::File => draft.insert_mention(self.at?..draft.cursor, &item.label),
        };
        if !accepted {
            return None;
        }
        self.clear();
        Some(kind)
    }
}

fn slash_argument_items(
    text: &str,
    jobs: &[bob::kernel::JobSummary],
    models: &[String],
) -> Option<Vec<Item>> {
    use bob::kernel::{JobKind, JobState};
    let (verb, _) = text.split_once(char::is_whitespace)?;
    let candidates: Vec<Item> = match verb {
        "/jobs" => {
            let mut items = Vec::new();
            for job in jobs {
                let kind = match job.kind {
                    JobKind::Shell => "bash",
                    JobKind::Task => "task",
                    JobKind::Turn => "turn",
                };
                let title: String = job
                    .title
                    .replace(['\r', '\n'], " ")
                    .chars()
                    .take(48)
                    .collect();
                if matches!(
                    job.state,
                    JobState::Running | JobState::Stopping | JobState::Queued
                ) {
                    items.push(Item {
                        label: format!("/jobs stop {}", job.id),
                        description: format!("stop {kind}: {title}"),
                    });
                }
            }
            for job in jobs {
                let kind = match job.kind {
                    JobKind::Shell => "bash",
                    JobKind::Task => "task",
                    JobKind::Turn => "turn",
                };
                let state = match job.state {
                    JobState::Queued => "queued",
                    JobState::Running => "running",
                    JobState::Stopping => "stopping",
                    JobState::Completed => "done",
                    JobState::Failed => "failed",
                    JobState::Cancelled => "cancelled",
                    JobState::Unknown => "unknown",
                };
                let title: String = job
                    .title
                    .replace(['\r', '\n'], " ")
                    .chars()
                    .take(48)
                    .collect();
                items.push(Item {
                    label: format!("/jobs {}", job.id),
                    description: format!("inspect {kind} ({state}): {title}"),
                });
            }
            items
        }
        "/stats" => [
            ("/stats 7d", "usage over the last 7 days"),
            ("/stats 30d", "usage over the last 30 days"),
            ("/stats 90d", "usage over the last 90 days"),
            ("/stats all", "all-time usage statistics"),
        ]
        .into_iter()
        .map(|(label, description)| Item {
            label: label.into(),
            description: description.into(),
        })
        .collect(),
        "/mcp" => [("/mcp reload", "reload configured MCP servers")]
            .into_iter()
            .map(|(label, description)| Item {
                label: label.into(),
                description: description.into(),
            })
            .collect(),
        "/lsp" => [("/lsp reload", "reload configured language servers")]
            .into_iter()
            .map(|(label, description)| Item {
                label: label.into(),
                description: description.into(),
            })
            .collect(),
        "/reasoning" => [
            ("/reasoning off", "disable extended thinking"),
            ("/reasoning low", "light reasoning effort"),
            ("/reasoning medium", "balanced reasoning effort"),
            ("/reasoning high", "deep reasoning effort"),
            ("/reasoning max", "maximum reasoning effort"),
        ]
        .into_iter()
        .map(|(label, description)| Item {
            label: label.into(),
            description: description.into(),
        })
        .collect(),
        "/model" | "/models" => {
            if models.is_empty() {
                return None;
            }
            let single_provider = {
                let mut iter = models.iter().map(|id| id.split_once(':'));
                iter.next().flatten().and_then(|(first, _)| {
                    (!first.is_empty() && iter.all(|p| matches!(p, Some((pr, _)) if pr == first)))
                        .then_some(first)
                })
            };
            models
                .iter()
                .map(|id| {
                    let display = single_provider
                        .and_then(|prefix| id.strip_prefix(prefix)?.strip_prefix(':'))
                        .unwrap_or(id.as_str());
                    Item {
                        label: format!("{verb} {display}"),
                        description: format!("switch model to {display}"),
                    }
                })
                .collect()
        }
        "/plan" => [
            ("/plan normal", "prompt before edits and shell commands"),
            ("/plan auto", "auto-accept workspace edits"),
            ("/plan plan", "read-only planning mode"),
        ]
        .into_iter()
        .map(|(label, description)| Item {
            label: label.into(),
            description: description.into(),
        })
        .collect(),
        "/yolo" => [
            ("/yolo on", "bypass permission prompts for this session"),
            ("/yolo off", "restore normal permission prompts"),
        ]
        .into_iter()
        .map(|(label, description)| Item {
            label: label.into(),
            description: description.into(),
        })
        .collect(),
        "/theme" => bob::ui::theme::Theme::NAMES
            .iter()
            .map(|name| Item {
                label: format!("/theme {name}"),
                description: format!("switch to {name} theme"),
            })
            .collect(),
        _ => return None,
    };
    let filtered: Vec<Item> = candidates
        .into_iter()
        .filter(|item| item.label.starts_with(text) && item.label != text)
        .collect();
    (!filtered.is_empty()).then_some(filtered)
}

pub(super) fn at_token(draft: &Draft) -> Option<(usize, &str)> {
    for (offset, ch) in draft.text[..draft.cursor].char_indices().rev() {
        if ch == '@' {
            let valid_boundary = draft.text[..offset].chars().next_back().is_none_or(|prev| {
                prev.is_whitespace()
                    || matches!(prev, '(' | '[' | '{' | ',' | ':' | ';' | '"' | '\'' | '`')
            });
            return valid_boundary.then_some((offset, &draft.text[offset + 1..draft.cursor]));
        }
        if ch.is_whitespace() {
            break;
        }
    }
    None
}

pub(super) async fn branch(cwd: &Path) -> Option<String> {
    use std::{process::Stdio, time::Duration};
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(dunce::simplified(cwd))
        .args(["branch", "--show-current"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = bob::core::process::ManagedProcess::spawn(&mut command).ok()?;
    match tokio::time::timeout(Duration::from_secs(2), child.collect_output(4096)).await {
        Ok(Ok(output)) if output.status.success() && !output.stdout.truncated() => {
            let branch = String::from_utf8_lossy(&output.stdout.bytes)
                .trim()
                .to_owned();
            (!branch.is_empty()).then_some(branch)
        }
        _ => {
            let _ = child.terminate_and_wait().await;
            None
        }
    }
}

pub(super) async fn gather_files(cwd: &Path) -> Vec<String> {
    use std::{process::Stdio, time::Duration};
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(dunce::simplified(cwd))
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Ok(mut child) = bob::core::process::ManagedProcess::spawn(&mut command) {
        match tokio::time::timeout(
            Duration::from_secs(2),
            child.collect_output(2 * 1024 * 1024),
        )
        .await
        {
            Ok(Ok(output)) if output.status.success() && !output.stdout.truncated() => {
                return output
                    .stdout
                    .bytes
                    .split(|byte| *byte == 0)
                    .filter(|path| !path.is_empty())
                    .take(20_000)
                    .map(|path| String::from_utf8_lossy(path).into_owned())
                    .collect();
            }
            _ => {
                let _ = child.terminate_and_wait().await;
            }
        }
    }
    let cwd = cwd.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut files = Vec::new();
        walk(&cwd, &cwd, &mut files, 0);
        files.sort();
        files
    })
    .await
    .unwrap_or_default()
}

fn walk(root: &Path, dir: &Path, files: &mut Vec<String>, depth: usize) {
    if depth > 12 || files.len() >= 20_000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            if name.starts_with('.')
                || ["target", "node_modules", "dist", "build"].contains(&name.as_ref())
            {
                continue;
            }
            walk(root, &entry.path(), files, depth + 1);
        } else if let Ok(path) = entry.path().strip_prefix(root) {
            files.push(path.to_string_lossy().into_owned());
        }
        if files.len() >= 20_000 {
            break;
        }
    }
}

fn fuzzy_rank<'a>(files: &'a [String], query: &str, limit: usize) -> Vec<&'a str> {
    if query.is_empty() {
        return files.iter().take(limit).map(String::as_str).collect();
    }
    let query: Vec<char> = query.to_lowercase().chars().collect();
    let mut matches: Vec<_> = files
        .iter()
        .filter_map(|path| score(path, &query).map(|score| (path.as_str(), score)))
        .collect();
    matches.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.len().cmp(&b.0.len()))
            .then_with(|| a.0.cmp(b.0))
    });
    matches
        .into_iter()
        .take(limit)
        .map(|(path, _)| path)
        .collect()
}

fn score(path: &str, query: &[char]) -> Option<i64> {
    let hay: Vec<char> = path.to_lowercase().chars().collect();
    let basename = hay.iter().rposition(|ch| *ch == '/').map_or(0, |i| i + 1);
    let (mut qi, mut total, mut consecutive, mut boundary) = (0, 0, false, true);
    for (hi, ch) in hay.into_iter().enumerate() {
        if qi < query.len() && ch == query[qi] {
            total += 1
                + if consecutive { 5 } else { 0 }
                + if boundary { 3 } else { 0 }
                + if hi >= basename { 2 } else { 0 };
            qi += 1;
            consecutive = true;
        } else {
            consecutive = false;
        }
        boundary = matches!(ch, '/' | '_' | '-' | '.');
    }
    (qi == query.len()).then_some(total - path.len() as i64 / 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_registry_and_prefix_descriptions_are_preserved() {
        let mut completion = Completion::default();
        let mut draft = Draft::default();
        draft.insert("/");
        completion.refresh(&draft, &[], &[]);
        assert_eq!(completion.items.len(), 26);
        assert_eq!(completion.items[0].label, "/new");
        assert_eq!(completion.items[1].label, "/fork");
        assert_eq!(completion.items[2].label, "/rename");
        assert_eq!(completion.items[4].label, "/unwind");
        assert_eq!(completion.items[7].label, "/stats");
        assert_eq!(completion.items[25].label, "/exit");
        draft.insert("co");
        completion.refresh(&draft, &[], &[]);
        assert_eq!(
            completion
                .items
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["/copy", "/context", "/compact"]
        );
        assert_eq!(completion.items[1].description, "show context-window usage");
        completion.selected = 2;
        assert_eq!(completion.accept(&mut draft), Some(Kind::Slash));
        assert_eq!(draft.text, "/compact");
    }

    #[test]
    fn jobs_command_completes_stop_and_inspect_job_ids() {
        use bob::kernel::{JobId, JobKind, JobState, JobSummary, SessionId, ThreadId};
        let jobs = [
            JobSummary {
                id: JobId("job-running".into()),
                session: SessionId::new(),
                thread: ThreadId::new(),
                operation: None,
                run: None,
                kind: JobKind::Shell,
                state: JobState::Running,
                title: "cargo test --workspace".into(),
                result: None,
                started_at: 0,
                background: true,
            },
            JobSummary {
                id: JobId("job-done".into()),
                session: SessionId::new(),
                thread: ThreadId::new(),
                operation: None,
                run: None,
                kind: JobKind::Shell,
                state: JobState::Completed,
                title: "cargo build".into(),
                result: None,
                started_at: 0,
                background: true,
            },
        ];
        let mut completion = Completion::default();
        let mut draft = Draft::default();
        draft.insert("/jobs");
        completion.refresh_with_jobs(&draft, &[], &[], &jobs);
        assert_eq!(
            completion
                .items
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            [
                "/jobs",
                "/jobs stop job-running",
                "/jobs job-running",
                "/jobs job-done",
            ]
        );
        draft.insert(" stop ");
        completion.refresh_with_jobs(&draft, &[], &[], &jobs);
        assert_eq!(
            completion
                .items
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["/jobs stop job-running"]
        );
        assert_eq!(completion.accept(&mut draft), Some(Kind::Slash));
        assert_eq!(draft.text, "/jobs stop job-running");
    }

    #[test]
    fn custom_command_menu_contains_description_and_clamps_selection() {
        use bob::core::customizations::{Catalog, Prompt};
        let mut catalog = Catalog::default();
        catalog.prompts.insert(
            "review".into(),
            Prompt {
                description: "Review staged changes".into(),
                source: "review.prompt.md".into(),
                body: "$ARGUMENTS".into(),
                legacy: false,
                agent: None,
                tools: None,
                model: None,
            },
        );
        let custom = bob::core::commands::CommandCatalog::from(catalog).commands;
        let mut completion = Completion::default();
        let mut draft = Draft::default();
        draft.insert("/");
        completion.refresh(&draft, &custom, &[]);
        completion.selected = 17;
        draft.insert("rev");
        completion.refresh(&draft, &custom, &[]);
        assert_eq!(completion.selected, 0);
        assert_eq!(completion.items[0].description, "Review staged changes");
        completion.accept(&mut draft);
        assert_eq!(draft.text, "/review");
        draft.insert(" args");
        completion.refresh(&draft, &custom, &[]);
        assert!(completion.items.is_empty());
    }

    #[test]
    fn unicode_file_completion_uses_filename_shorthand_and_expands_on_resolve() {
        let files = [
            "src/界.rs".to_owned(),
            "crates/界.rs".to_owned(),
            "other.rs".to_owned(),
        ];
        let mut completion = Completion::default();
        let mut draft = Draft::default();
        draft.insert("λ @界 suffix");
        draft.cursor = "λ @界".len();
        completion.refresh(&draft, &[], &files);
        assert_eq!(completion.kind, Some(Kind::File));
        assert_eq!(completion.accept(&mut draft), Some(Kind::File));
        // Already followed by whitespace: no duplicate space, filename-only shorthand shown.
        assert_eq!(draft.text, "λ @界.rs suffix");
        assert_eq!(&draft.text[draft.cursor..], " suffix");
        assert_eq!(
            draft.resolved_text().as_deref(),
            Some("λ @src/界.rs suffix")
        );
        assert!(completion.items.is_empty());

        // Second file with the same basename disambiguates with parent directory and appends space.
        draft.cursor = draft.text.len();
        draft.insert(" @crates/界");
        completion.refresh(&draft, &[], &files);
        assert_eq!(completion.accept(&mut draft), Some(Kind::File));
        assert_eq!(draft.text, "λ @界.rs suffix @crates/界.rs ");
        assert_eq!(
            draft.resolved_text().as_deref(),
            Some("λ @src/界.rs suffix @crates/界.rs ")
        );
    }

    #[test]
    fn at_token_ignores_emails_and_midword_at_signs() {
        let mut draft = Draft::default();
        draft.insert("email user@example.com");
        assert_eq!(at_token(&draft), None);

        let mut draft = Draft::default();
        draft.insert("check (@src");
        assert_eq!(at_token(&draft), Some((7, "src")));
    }

    #[test]
    fn slash_argument_completion_includes_stats_90d_and_lsp_reload() {
        let mut completion = Completion::default();
        let mut draft = Draft::default();
        draft.insert("/stats ");
        completion.refresh(&draft, &[], &[]);
        assert!(completion
            .items
            .iter()
            .any(|item| item.label == "/stats 90d"));

        draft.clear();
        draft.insert("/lsp ");
        completion.refresh(&draft, &[], &[]);
        assert!(completion
            .items
            .iter()
            .any(|item| item.label == "/lsp reload"));
    }

    #[test]
    fn file_fuzzy_ranking_prefers_basename_and_accepts_gaps() {
        let files = ["files/mod.rs", "src/files.rs", "src/session.rs"].map(String::from);
        assert_eq!(
            fuzzy_rank(&files, "files", 2),
            ["src/files.rs", "files/mod.rs"]
        );
        assert_eq!(fuzzy_rank(&files, "SESN", 8), ["src/session.rs"]);
        assert_eq!(fuzzy_rank(&files, "", 1), ["files/mod.rs"]);
    }
}
