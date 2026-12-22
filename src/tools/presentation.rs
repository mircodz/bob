use super::*;
use crate::kernel::{ToolBody, ToolPresentation};

pub(super) fn repository_text<S: AsRef<str>>(report: &repository::SearchReport<S>) -> String {
    let mut text = String::new();
    if report.cancelled {
        text.push_str("[!] Search cancelled.\n");
    }
    text.push_str(&repository::render(report));
    text
}

#[cfg(test)]
pub(super) fn repository_display(text: &str) -> Result<String> {
    if let Ok(report) = serde_json::from_str::<repository::SearchReport<String>>(text) {
        return Ok(repository_text(&report));
    }
    Ok(text.to_owned())
}

pub(super) fn repository_display_legacy(text: &str) -> Option<String> {
    serde_json::from_str::<repository::SearchReport<String>>(text)
        .ok()
        .map(|report| repository_text(&report))
}

pub(super) fn repository_result(report: &repository::SearchReport) -> Option<String> {
    const FOOTER: &str = "\n[Preview; inspect for full result]";
    const LIMIT: usize = 2048 - FOOTER.len();
    let mut preview = String::new();
    if report.cancelled {
        preview.push_str("[!] Search cancelled.\n");
    }
    preview.push_str(&repository::render_entries(report).join("\n"));
    if preview.len() > LIMIT {
        let mut end = LIMIT;
        while !preview.is_char_boundary(end) {
            end -= 1;
        }
        preview.truncate(end);
    }
    preview.push_str(FOOTER);
    Some(preview)
}

pub(super) fn diff_preview(before: &str, after: &str, limit: usize) -> String {
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(500))
        .diff_lines(before, after);
    let (mut added, mut removed) = (0, 0);
    for op in diff.ops() {
        if op.tag() != similar::DiffTag::Equal {
            removed += op.old_range().len();
            added += op.new_range().len();
        }
    }
    if removed == 0 && added == 0 {
        return "No content changes.".into();
    }
    let mut out = format!("+{added} -{removed}\n");
    for group in diff.grouped_ops(3) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let old = first.old_range().start..last.old_range().end;
        let new = first.new_range().start..last.new_range().end;
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            old.start + 1,
            old.len(),
            new.start + 1,
            new.len()
        ));
        for change in group.iter().flat_map(|op| diff.iter_changes(op)) {
            let line = change.value();
            if out.len() + line.len() + 2 > limit {
                out.push_str(
                    "... [diff preview truncated; exact contents retained in prepared action]\n",
                );
                return out;
            }
            out.push(match change.tag() {
                similar::ChangeTag::Equal => ' ',
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
            });
            out.push_str(line);
            if change.missing_newline() {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    out
}

pub(super) fn prepared(invocation: &Invocation, bound: &Bound) -> Result<ToolPresentation> {
    let mut details = vec![format!(
        "Workspace: {}",
        dunce::simplified(&bound.workspace_root).display()
    )];
    if bound.root != bound.workspace_root {
        details.push(format!(
            "External path capability: {} (explicit approval required in Normal mode)",
            dunce::simplified(&bound.root).display()
        ));
    }
    if let Action::Repository { metadata, .. } = &bound.action {
        for requirement in metadata.iter().flat_map(|metadata| &metadata.requirements) {
            details.push(format!(
                "External Git metadata root: {} (read-only; {:?} pointer: {}; explicit approval required in Normal mode)",
                dunce::simplified(&requirement.root).display(), requirement.kind, dunce::simplified(&requirement.source).display()
            ));
        }
        if !metadata.is_empty() {
            details.push(format!("Exact Git metadata manifest sha256: {}. Only pinned pointer files and info/exclude; file traversal stays within {}.", digest(&serde_json::to_vec(metadata)?), dunce::simplified(&bound.root).display()));
        }
    }
    let (title, target, body) = match &bound.action {
        Action::Read { path, snapshot } => (
            "Read file".into(),
            Some(dunce::simplified(path).display().to_string()),
            ToolBody::Text {
                text: format!("UTF-8 file ({} bytes); numbered output is paged and clipped with continuation cursors", snapshot.len),
            },
        ),
        Action::Edit {
            path,
            snapshot,
            result_sha256,
            ..
        } => {
            details.extend([
                format!("Before sha256: {}", snapshot.sha256),
                format!("After sha256: {result_sha256}"),
            ]);
            (
                match invocation.name.as_str() { "write_file" => "Write file", "multi_edit" => "Edit file", _ => "Edit file" }.into(),
                Some(dunce::simplified(path).display().to_string()),
                match invocation.name.as_str() {
                    "edit_file" => {
                        let input: EditInput = serde_json::from_value(invocation.input.clone())?;
                        ToolBody::Edit { old_string: input.old_string, new_string: input.new_string }
                    }
                    "write_file" => {
                        let input: create::CreateInput = serde_json::from_value(invocation.input.clone())?;
                        ToolBody::Create { content: input.content }
                    }
                    _ => ToolBody::Text { text: mutation_preview(invocation)? },
                },
            )
        }
        Action::Create {
            path,
            ancestor_parent,
            content_sha256,
            ..
        } => {
            let input: create::CreateInput = serde_json::from_value(invocation.input.clone())?;
            details.push(format!("Pinned existing parent: {}. Missing descendants to create: {}", dunce::simplified(ancestor_parent).display(), path.parent().context("missing creation parent")?.strip_prefix(ancestor_parent)?.display()));
            details.push(format!(
                "Create only; never overwrite. {} bytes, sha256 {content_sha256}",
                input.content.len()
            ));
            (
                "Create file".into(),
                Some(dunce::simplified(path).display().to_string()),
                ToolBody::Create {
                    content: input.content,
                },
            )
        }
        Action::Shell {
            executable,
            snapshot,
            dialect,
            helper,
        } => {
            let input: ShellInput = serde_json::from_value(invocation.input.clone())?;
            details.extend([
                format!("Dialect: {dialect}"),
                format!(
                    "Executable: {} (sha256 {})",
                    dunce::simplified(executable).display(),
                    snapshot.sha256
                ),
                format!("Timeout: {}", timeout_description(&input)),
                SHELL_LIMITATION.into(),
            ]);
            if dialect == "PowerShell 7" {
                details.push("After approval, a contained PowerShell 7 version probe runs before the command (up to 10 seconds).".into());
            }
            if let Some(helper) = helper {
                details.push(format!(
                    "Worker: {} (sha256 {})",
                    dunce::simplified(&helper.path).display(),
                    helper.snapshot.sha256
                ));
            }
            (
                "Run shell command".into(),
                Some(dunce::simplified(&bound.root).display().to_string()),
                ToolBody::Command {
                    command: input.command,
                },
            )
        }
        Action::Repository { path, .. } => (
            match invocation.name.as_str() {
                "list_dir" => "List directory",
                "glob" => "Find paths",
                _ => "Search contents",
            }
            .into(),
            Some(dunce::simplified(path).display().to_string()),
            ToolBody::Text {
                text: invocation.input.get("pattern").and_then(Value::as_str).map(|pattern| format!("Pattern: {pattern}")).unwrap_or_else(|| "Immediate directory entries".into()),
            },
        ),
        Action::Skill { name } => (
            "Load skill".into(),
            Some(name.clone()),
            ToolBody::Text {
                text: skill::CONTRACT.into(),
            },
        ),
        Action::Instructions { path, .. } => (
            "Read project conventions".into(),
            Some(dunce::simplified(path).display().to_string()),
            ToolBody::Text {
                text: crate::project_instructions::CONTRACT.into(),
            },
        ),
    };
    Ok(ToolPresentation {
        title,
        target,
        body,
        details,
    })
}
