use super::{
    render::{self, Row},
    state::{HitAction, Pane},
    style::{bold, state_color, text, Palette},
    tool_render,
};
use bob::kernel::{Entry, EntryKind, OperationId, OperationState};
use ratatui::text::{Line, Span};
use std::collections::HashSet;

pub(super) struct Group<'a> {
    pub entries: Vec<&'a Entry>,
    /// Each tool's result entry, when the caller has looked them up.
    pub results: Vec<Option<&'a Entry>>,
    /// Thinking-only assistant turns folded between exploration calls in this group.
    pub thinking: Vec<&'a Entry>,
}

/// Runs of three or more exploration tools, as indices into `entries`.
pub(super) fn group_indices(entries: &[Entry]) -> Vec<Vec<usize>> {
    let mut groups = Vec::new();
    let mut run = Vec::new();
    let mut seen = HashSet::new();
    let finish = |run: &mut Vec<usize>, groups: &mut Vec<Vec<usize>>| {
        if run.len() >= 3 {
            groups.push(std::mem::take(run));
        } else {
            run.clear();
        }
    };
    for (index, entry) in entries.iter().enumerate() {
        if super::visibility::hidden_tool(entry) || super::visibility::hidden_notice(entry) {
            continue;
        }
        if let Some(tool) = &entry.tool {
            if !seen.insert(&tool.id) {
                continue;
            }
            match tool.name.as_str() {
                "read_file"
                | "grep"
                | "glob"
                | "list_dir"
                | "read_history"
                | "read_conversation"
                | "search_conversation" => run.push(index),
                _ => finish(&mut run, &mut groups),
            }
        } else if !(entry.kind == EntryKind::Assistant
            && entry.text.trim().is_empty()
            && !entry.is_preview)
        {
            finish(&mut run, &mut groups);
        }
    }
    finish(&mut run, &mut groups);
    groups
}

pub(super) fn groups(entries: &[Entry]) -> Vec<Group<'_>> {
    group_indices(entries)
        .into_iter()
        .map(|run| {
            let first = run[0];
            let last = *run.last().unwrap();
            let thinking = entries[first + 1..last]
                .iter()
                .filter(|entry| super::visibility::thinking_only(entry))
                .collect();
            Group {
                entries: run.into_iter().map(|index| &entries[index]).collect(),
                results: Vec::new(),
                thinking,
            }
        })
        .collect()
}

impl Group<'_> {
    pub fn first(&self) -> &OperationId {
        &self.entries[0].tool.as_ref().unwrap().id
    }
    pub fn render(&self, pane: &Pane, rows: &mut Vec<Row>, width: u16) {
        let mut files = HashSet::new();
        let mut directories = HashSet::new();
        let mut searches = 0;
        let mut history_reads = 0;
        let mut errors = 0;
        let mut running = None;
        for (index, entry) in self.entries.iter().enumerate() {
            let tool = entry.tool.as_ref().unwrap();
            match tool.name.as_str() {
                "read_file" => {
                    if let Some(path) = tool.input_preview["path"].as_str() {
                        files.insert(path);
                    }
                }
                "list_dir" => {
                    directories.insert(tool.input_preview["path"].as_str().unwrap_or("."));
                }
                "read_history" | "read_conversation" | "search_conversation" => {
                    history_reads += 1;
                }
                _ => searches += 1,
            }
            if matches!(
                tool.state,
                OperationState::Failed
                    | OperationState::Unknown
                    | OperationState::Interrupted
                    | OperationState::Cancelled
            ) {
                errors += 1;
            } else if tool.state != OperationState::Done && running.is_none() {
                running = Some(index);
            }
        }
        let mut counts = Vec::new();
        for (count, one, many) in [
            (files.len(), "file", "files"),
            (searches, "search", "searches"),
            (directories.len(), "directory", "directories"),
            (history_reads, "history read", "history reads"),
        ] {
            if count > 0 {
                counts.push(format!("{count} {}", if count == 1 { one } else { many }));
            }
        }
        let mut summary = format!(
            "{} {}",
            if running.is_some() {
                "Exploring"
            } else {
                "Explored"
            },
            counts.join(" · ")
        );
        if errors > 0 {
            summary.push_str(&format!(" · {errors} failed"));
        }
        let color = if errors > 0 {
            Palette::ERROR()
        } else if running.is_some() {
            Palette::RUNNING()
        } else {
            Palette::OK()
        };
        let first = self.entries[0];
        let hit = HitAction::Tool(self.first().clone());
        render::append(
            rows,
            first.sequence,
            vec![Line::from(vec![
                Span::styled("• ", text().fg(color)),
                Span::styled(summary, bold()),
            ])],
            false,
            hit.clone(),
            width,
        );
        let expanded = pane.expanded.contains(self.first());
        let mut next_thinking = 0;
        let render_thinking = |rows: &mut Vec<Row>, entry: &Entry| {
            let Some(thinking) = entry.thinking.as_deref() else {
                return;
            };
            let thinking_expanded = pane.expanded_thinking.contains(&entry.sequence);
            if !expanded && !thinking_expanded {
                return;
            }
            render::thinking_rows_nested(rows, entry.sequence, thinking, thinking_expanded, width);
        };
        for (index, entry) in self.entries.iter().enumerate() {
            while let Some(&thought) = self.thinking.get(next_thinking) {
                if thought.sequence >= entry.sequence {
                    break;
                }
                render_thinking(rows, thought);
                next_thinking += 1;
            }
            let tool = entry.tool.as_ref().unwrap();
            let failed = matches!(
                tool.state,
                OperationState::Failed
                    | OperationState::Unknown
                    | OperationState::Interrupted
                    | OperationState::Cancelled
            );
            let result = self.results.get(index).copied().flatten();
            if !expanded && !failed && running != Some(index) {
                continue;
            }
            if failed {
                let start = rows.len();
                tool_render::tool(rows, entry, result, expanded, width.saturating_sub(2));
                while rows.len() > start && rows.last().is_some_and(|row| row.line.width() == 0) {
                    rows.pop();
                }
                for row in &mut rows[start..] {
                    row.line.spans.insert(0, Span::raw("  "));
                    if !expanded {
                        row.hit = hit.clone();
                    }
                }
            } else {
                let (title, detail) = tool_render::display(&tool.name, &tool.input_preview);
                let line = Line::from(vec![
                    Span::raw("  "),
                    Span::styled("• ", text().fg(state_color(&tool.state))),
                    Span::styled(title, bold()),
                    Span::styled(format!(" {detail}"), text().fg(Palette::DIM())),
                ]);
                render::append(rows, entry.sequence, vec![line], false, hit.clone(), width);
            }
        }
        for &thought in &self.thinking[next_thinking..] {
            render_thinking(rows, thought);
        }
        render::append(
            rows,
            first.sequence,
            vec![Line::default()],
            false,
            hit,
            width,
        );
    }
}
