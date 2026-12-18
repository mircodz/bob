use super::super::exploration;
use super::{AnchorId, Pane, View};
use bob::kernel::Entry;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Query {
    Replace(Option<i64>),
    Around(i64),
    Refresh(Option<i64>),
    Older(i64),
    Newer(i64),
}
impl Query {
    pub(super) fn before(self) -> Option<i64> {
        match self {
            Self::Replace(before) | Self::Refresh(before) => before,
            Self::Older(before) => Some(before),
            Self::Around(anchor) => anchor.checked_add(1),
            Self::Newer(_) => None,
        }
    }

    pub(super) async fn read(
        self,
        handle: &super::super::handle::TuiHandle,
        thread: bob::kernel::ThreadId,
        limit: usize,
    ) -> anyhow::Result<View> {
        match self {
            Self::Newer(after) | Self::Around(after) => {
                let previous = handle
                    .transcript(Some(thread.clone()), after.checked_add(1), limit)
                    .await?;
                let mut next = handle.transcript_after(Some(thread), after, limit).await?;
                next.entries.splice(..0, previous.entries);
                Ok(next)
            }
            _ => handle.transcript(Some(thread), self.before(), limit).await,
        }
    }
}

#[derive(Default)]
pub(super) struct History {
    pub(super) pending: Option<Query>,
    pub(super) direction: Option<bool>,
    pub(super) older_exhausted: bool,
    pub(super) debt: isize,
}

impl Pane {
    pub(super) fn history_query(&self) -> Option<Query> {
        let view = self.view.as_ref()?;
        let height = self.viewport.height.max(1);
        // The whole conversation stays in memory: backfill older pages until exhausted.
        if !self.history.older_exhausted {
            return view
                .entries
                .first()
                .map(|entry| Query::Older(entry.sequence));
        }
        match self.history.direction {
            Some(false)
                if self.before.is_some()
                    && ((!self.viewport.more_below
                        && self.viewport.top.saturating_add(height * 2)
                            >= self.viewport.rows.len())
                        || self.history.debt > 0) =>
            {
                view.entries
                    .last()
                    .map(|entry| Query::Newer(entry.sequence))
            }
            _ => None,
        }
    }

    pub(super) fn refresh_query(&self) -> Query {
        let Some(view) = &self.view else {
            return self
                .viewport
                .anchor
                .as_ref()
                .and_then(|anchor| anchor.identity.sequence())
                .map_or_else(|| Query::Replace(self.query_before()), Query::Around);
        };
        if self.before.is_none()
            && (self.viewport.anchor.is_none()
                || (!self.viewport.more_below
                    && self
                        .viewport
                        .top
                        .saturating_add(self.viewport.height.max(1) * 2)
                        >= self.viewport.rows.len()))
        {
            if let Some(last) = view.entries.last() {
                return Query::Newer(last.sequence);
            }
        }
        Query::Refresh(self.query_before())
    }

    pub(super) fn stitch_history(&mut self, view: &mut View, query: Query, limit: usize) {
        let count = match query {
            Query::Newer(after) | Query::Around(after) => view
                .entries
                .iter()
                .filter(|entry| entry.sequence > after)
                .count(),
            _ => view.entries.len(),
        };
        let old_groups: Vec<_> = self
            .view
            .as_ref()
            .map(|previous| {
                exploration::groups(&previous.entries)
                    .into_iter()
                    .map(|group| {
                        let first = group.entries[0].sequence;
                        let last = group.entries.last().unwrap().sequence;
                        let expanded = self.expanded.contains(group.first());
                        let anchored = self.viewport.anchor.as_ref().is_some_and(|anchor| {
                            anchor.identity == AnchorId::Entry(first)
                                && (anchor.line == 0 || !expanded)
                        });
                        (first, last, expanded, anchored)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut entries = self
            .view
            .as_mut()
            .map(|previous| std::mem::take(&mut previous.entries))
            .unwrap_or_default();
        match query {
            Query::Replace(before) => {
                entries.clear();
                self.history.older_exhausted = count < limit;
                self.before = before;
            }
            Query::Around(anchor) => {
                entries.clear();
                self.history.older_exhausted = view
                    .entries
                    .iter()
                    .filter(|entry| entry.sequence <= anchor)
                    .count()
                    < limit;
                self.before = if count < limit {
                    None
                } else {
                    view.entries
                        .last()
                        .and_then(|entry| entry.sequence.checked_add(1))
                };
            }
            Query::Older(_) => self.history.older_exhausted = count < limit,
            Query::Newer(_) => {
                self.before = if count < limit {
                    None
                } else {
                    view.entries
                        .last()
                        .and_then(|entry| entry.sequence.checked_add(1))
                };
                if self.before.is_some() && self.viewport.anchor.is_none() {
                    self.history.direction = Some(false);
                }
            }
            Query::Refresh(_) => {}
        }
        // A queued submission moves to its delivery position when consumed;
        // keep only its latest copy so the transcript holds it exactly once.
        let incoming = std::mem::take(&mut view.entries);
        let mut latest = HashMap::new();
        for entry in &incoming {
            if let Some(submission) = &entry.submission {
                latest.insert(submission.id.clone(), entry.sequence);
            }
        }
        let current = |entry: &Entry| {
            entry.submission.as_ref().is_none_or(|submission| {
                latest
                    .get(&submission.id)
                    .is_none_or(|&sequence| sequence == entry.sequence)
            })
        };
        entries.retain(current);
        let mut incoming: Vec<_> = incoming.into_iter().filter(current).collect();
        incoming.sort_by_key(|entry| entry.sequence);
        let mut merged = Vec::with_capacity(entries.len() + incoming.len());
        let mut old = entries.into_iter().peekable();
        for entry in incoming {
            while let Some(earlier) = old.next_if(|earlier| earlier.sequence < entry.sequence) {
                merged.push(earlier);
            }
            old.next_if(|same| same.sequence == entry.sequence);
            if merged
                .last()
                .is_some_and(|last: &Entry| last.sequence == entry.sequence)
            {
                merged.pop();
            }
            merged.push(entry);
        }
        merged.extend(old);
        let mut entries = merged;
        let root = entries.first().is_some_and(|entry| {
            view.threads
                .iter()
                .any(|thread| thread.id == entry.thread && thread.parent_thread.is_none())
        });
        let first = entries.first().map(|entry| entry.sequence);
        let last = entries.last().map(|entry| entry.sequence);
        // Retain query boundaries even when an entire fetched page is invisible.
        entries.retain(|entry| {
            let hidden = (root && !entry.visible_in_root())
                || super::super::visibility::hidden_tool(entry)
                || super::super::visibility::hidden_notice(entry)
                || (entry.kind == bob::kernel::EntryKind::Assistant
                    && entry.text.trim().is_empty()
                    && entry.thinking.is_none()
                    && !entry.is_preview);
            Some(entry.sequence) == first || Some(entry.sequence) == last || !hidden
        });
        let mut next_old = 0;
        for group in exploration::groups(&entries) {
            let first = group.entries[0].sequence;
            let last = group.entries.last().unwrap().sequence;
            while old_groups
                .get(next_old)
                .is_some_and(|&(_, old_last, _, _)| old_last < first)
            {
                next_old += 1;
            }
            for (old_first, old_last, expanded, anchored) in &old_groups[next_old..] {
                if *old_first > last {
                    break;
                }
                if first <= *old_last && last >= *old_first {
                    if *expanded {
                        self.expanded.insert(group.first().clone());
                    }
                    if *anchored {
                        if let Some(anchor) = self.viewport.anchor.as_mut() {
                            anchor.identity = AnchorId::Entry(first);
                            anchor.line = 0;
                        }
                    }
                }
            }
        }
        view.entries = entries;
        if matches!(
            (query, self.history.direction),
            (Query::Older(_), Some(true)) | (Query::Newer(_), Some(false))
        ) {
            let debt = std::mem::take(&mut self.history.debt);
            self.viewport.pending_scroll = self.viewport.pending_scroll.saturating_add(debt);
            self.viewport.pending_follow =
                self.before.is_none() && self.viewport.pending_scroll > 0;
        }
        if self.history.older_exhausted && self.viewport.pending_scroll < 0 && count == 0 {
            self.viewport.pending_scroll = 0;
        }
        self.pinned_before = self.viewport.anchor.as_ref().and_then(|anchor| {
            anchor.identity.sequence()?;
            view.entries.last()?.sequence.checked_add(1)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Anchor, App, Reply, ThreadId};
    use super::*;
    use bob::kernel::{Entry, EntryKind, OperationId};

    fn view(start: i64, end: i64) -> View {
        View {
            policies: Vec::new(),
            sequence: 10_000,
            entry_sequence: 9_999,
            threads: Vec::new(),
            entries: (start..end)
                .map(|sequence| Entry {
                    sequence,
                    sender: None,
                    parent_guidance: false,
                    submission: None,
                    thread: ThreadId("root".into()),
                    kind: EntryKind::Notice,
                    text: format!("entry {sequence}"),
                    artifact: None,
                    operation: None,
                    tool: None,
                    is_preview: false,
                    visible_text_bytes: None,
                    thinking: None,
                    attachments: Vec::new(),
                })
                .collect(),
            decisions: Vec::new(),
            operations: Vec::new(),
            error: None,
        }
    }

    fn anchor(sequence: i64) -> Anchor {
        Anchor {
            identity: AnchorId::Entry(sequence),
            line: 0,
            offset: 0,
        }
    }

    fn layout(pane: &mut Pane, height: usize) {
        pane.viewport.rows = pane
            .view
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .map(|entry| anchor(entry.sequence))
            .collect();
        pane.viewport.position(height);
    }

    fn accept(pane: &mut Pane, mut view: View, query: Query, limit: usize) {
        pane.stitch_history(&mut view, query, limit);
        pane.view = Some(view);
    }

    #[test]
    fn ordinary_scroll_prefetches_older_without_replacing_or_jumping() {
        let mut pane = Pane {
            view: Some(view(100, 120)),
            ..Default::default()
        };
        pane.viewport.anchor = Some(anchor(105));
        layout(&mut pane, 4);
        pane.scroll(-3);
        assert_eq!(pane.history_query(), Some(Query::Older(100)));
        let previous = pane.viewport.anchor.clone();
        accept(&mut pane, view(80, 100), Query::Older(100), 20);
        layout(&mut pane, 4);
        assert_eq!(pane.viewport.anchor, previous);
        assert_eq!(pane.viewport.top, 22);
        assert_eq!(pane.view.as_ref().unwrap().entries.len(), 40);
        assert_eq!(pane.history_query(), Some(Query::Older(80)));
    }

    #[test]
    fn overscroll_moves_into_newly_loaded_rows() {
        let mut pane = Pane {
            view: Some(view(10, 20)),
            ..Default::default()
        };
        pane.viewport.anchor = Some(anchor(10));
        layout(&mut pane, 4);
        pane.scroll(-3);
        assert_eq!(pane.history.debt, -3);
        accept(&mut pane, view(0, 10), Query::Older(10), 10);
        layout(&mut pane, 4);
        assert_eq!(pane.viewport.anchor, Some(anchor(7)));
        assert_eq!(pane.viewport.top, 7);
        assert_eq!(pane.viewport.pending_scroll, 0);
    }

    #[test]
    fn newer_scroll_stitches_and_follows_only_at_real_tail() {
        let mut pane = Pane {
            view: Some(view(10, 20)),
            before: Some(20),
            ..Default::default()
        };
        pane.history.older_exhausted = true;
        pane.viewport.anchor = Some(anchor(16));
        layout(&mut pane, 4);
        pane.scroll(3);
        assert_eq!(pane.history_query(), Some(Query::Newer(19)));
        accept(&mut pane, view(10, 30), Query::Newer(19), 10);
        layout(&mut pane, 4);
        assert_eq!(pane.viewport.anchor, Some(anchor(19)));
        assert_eq!(pane.before, Some(30));
        pane.scroll(200);
        accept(&mut pane, view(20, 30), Query::Newer(29), 10);
        layout(&mut pane, 4);
        assert_eq!(pane.before, None);
        assert_eq!(pane.viewport.anchor, None);
        assert_eq!(pane.viewport.top, 16);
    }

    #[test]
    fn exhaustion_does_not_repeat_older_queries() {
        let mut pane = Pane {
            view: Some(view(1, 10)),
            ..Default::default()
        };
        pane.viewport.anchor = Some(anchor(1));
        layout(&mut pane, 4);
        pane.scroll(-3);
        accept(&mut pane, view(0, 0), Query::Older(1), 10);
        layout(&mut pane, 4);
        assert!(pane.history.older_exhausted);
        assert_eq!(pane.history_query(), None);
        assert_eq!(pane.viewport.pending_scroll, 0);
        assert_eq!(pane.viewport.anchor, Some(anchor(1)));
    }

    #[test]
    fn overlap_refresh_updates_entries_without_duplicates_or_losing_history() {
        let mut pane = Pane {
            view: Some(view(1, 10)),
            ..Default::default()
        };
        let mut updated = view(7, 13);
        updated.entries[0].text = "changed".into();
        accept(&mut pane, updated, Query::Newer(9), 10);
        let entries = &pane.view.as_ref().unwrap().entries;
        assert_eq!(entries.len(), 12);
        assert_eq!(entries[6].text, "changed");
        assert!(entries
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence));
    }

    #[test]
    fn long_bidirectional_walk_keeps_visible_anchor_and_full_history() {
        let mut pane = Pane {
            view: Some(view(1900, 2000)),
            ..Default::default()
        };
        for start in (0..19).rev().map(|page| page * 100) {
            let first = pane.view.as_ref().unwrap().entries[0].sequence;
            pane.viewport.anchor = Some(anchor(first + 10));
            layout(&mut pane, 20);
            let previous = pane.viewport.anchor.clone();
            accept(
                &mut pane,
                view(start, start + 100),
                Query::Older(first),
                100,
            );
            layout(&mut pane, 20);
            assert_eq!(pane.viewport.anchor, previous);
        }
        assert_eq!(pane.view.as_ref().unwrap().entries.len(), 2000);
        assert!(pane.before.is_none());
    }

    #[test]
    fn evicted_pane_requests_surrounding_anchor_not_old_window_tail() {
        let mut pane = Pane::default();
        pane.viewport.anchor = Some(anchor(123));
        pane.before = Some(900);
        pane.pinned_before = Some(900);
        assert_eq!(pane.refresh_query(), Query::Around(123));
        accept(&mut pane, view(24, 224), Query::Around(123), 100);
        layout(&mut pane, 20);
        assert_eq!(pane.viewport.anchor, Some(anchor(123)));
        assert_eq!(pane.viewport.top, 99);
        assert_eq!(pane.before, Some(224));
    }

    #[test]
    fn reversing_direction_does_not_apply_old_scroll_debt_to_new_page() {
        let mut pane = Pane {
            view: Some(view(10, 30)),
            ..Default::default()
        };
        pane.viewport.anchor = Some(anchor(10));
        layout(&mut pane, 4);
        pane.scroll(-3);
        pane.scroll(3);
        let previous = pane.viewport.anchor.clone();
        accept(&mut pane, view(0, 10), Query::Older(10), 10);
        layout(&mut pane, 4);
        assert_eq!(pane.viewport.anchor, previous);
        assert_eq!(pane.viewport.pending_scroll, 0);
    }

    #[test]
    fn stale_generation_and_runtime_replies_cannot_replace_current_window() {
        let mut app = App::new(10);
        let thread = ThreadId("root".into());
        app.select(thread.clone());
        let pane = app.pane_mut().unwrap();
        pane.generation = 4;
        pane.view = Some(view(10, 20));
        pane.history.pending = Some(Query::Older(10));
        app.reading = true;
        app.reading_request = Some((thread.clone(), 4));
        app.reply(Reply::View {
            thread: thread.clone(),
            generation: 3,
            result: Ok(view(0, 10)),
        });
        assert!(app.reading);
        assert_eq!(
            app.pane().unwrap().view.as_ref().unwrap().entries[0].sequence,
            10
        );
        app.runtime_epoch = 2;
        app.reply(Reply::Runtime {
            epoch: 1,
            reply: Box::new(Reply::View {
                thread,
                generation: 4,
                result: Ok(view(0, 10)),
            }),
        });
        assert!(app.reading);
        assert_eq!(
            app.pane().unwrap().view.as_ref().unwrap().entries[0].sequence,
            10
        );
    }

    #[test]
    fn invisible_pages_keep_query_progress_without_growing_retained_content() {
        let mut pane = Pane {
            view: Some(view(2000, 2001)),
            ..Default::default()
        };
        pane.viewport.anchor = Some(anchor(2000));
        layout(&mut pane, 4);
        pane.history.direction = Some(true);
        for start in (0..20).rev().map(|page| page * 100) {
            let first = pane.view.as_ref().unwrap().entries[0].sequence;
            let mut hidden = view(start, start + 100);
            for entry in &mut hidden.entries {
                entry.kind = EntryKind::Assistant;
                entry.text.clear();
            }
            accept(&mut pane, hidden, Query::Older(first), 100);
            assert_eq!(pane.history_query(), Some(Query::Older(start)));
            assert!(pane.view.as_ref().unwrap().entries.len() <= 3);
            assert_eq!(pane.viewport.anchor, Some(anchor(2000)));
        }
        accept(&mut pane, view(-1, 0), Query::Older(0), 100);
        assert!(pane
            .view
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.sequence == -1));
        assert!(pane
            .view
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.sequence == 2000));
    }

    #[test]
    fn a_consumed_queued_submission_appears_once_at_its_new_position() {
        let submission = |state| {
            Some(bob::kernel::EntrySubmission {
                id: bob::kernel::CommandId("queued".into()),
                state,
                ordinal: 1,
                sequence: 1,
            })
        };
        let mut pane = Pane::default();
        let mut first = view(0, 5);
        first.entries[2].kind = EntryKind::Submission;
        first.entries[2].submission = submission(bob::kernel::SubmissionState::Pending);
        accept(&mut pane, first, Query::Replace(None), 100);
        let mut moved = view(5, 7);
        moved.entries[0].kind = EntryKind::Submission;
        moved.entries[0].submission = submission(bob::kernel::SubmissionState::Consumed);
        accept(&mut pane, moved, Query::Newer(4), 100);
        let sequences: Vec<_> = pane
            .view
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .filter(|entry| entry.submission.is_some())
            .map(|entry| entry.sequence)
            .collect();
        assert_eq!(sequences, [5]);
    }

    #[test]
    fn pending_submission_pages_remain_valid_pagination_boundaries() {
        let mut pane = Pane::default();
        for start in [100, 0] {
            let mut page = view(start, start + 100);
            for entry in &mut page.entries {
                entry.kind = EntryKind::Submission;
                entry.submission = Some(bob::kernel::EntrySubmission {
                    id: bob::kernel::CommandId(format!("input-{}", entry.sequence)),
                    state: bob::kernel::SubmissionState::Pending,
                    ordinal: entry.sequence,
                    sequence: page.sequence,
                });
            }
            let query = if start == 100 {
                Query::Replace(None)
            } else {
                Query::Older(100)
            };
            accept(&mut pane, page, query, 100);
            pane.reconcile_submissions();
            assert!(crate::tui::render::transcript(&pane, false, 120).is_empty());
        }
        assert_eq!(
            pane.view
                .as_ref()
                .unwrap()
                .entries
                .first()
                .unwrap()
                .sequence,
            0
        );
        assert_eq!(
            pane.view.as_ref().unwrap().entries.last().unwrap().sequence,
            199
        );
        assert_eq!(pane.view.as_ref().unwrap().entries.len(), 200);
        pane.history.direction = Some(true);
        assert_eq!(pane.history_query(), Some(Query::Older(0)));
    }

    #[test]
    fn hidden_instruction_pages_keep_pagination_boundaries() {
        hidden_tool_pages_keep_pagination_boundaries("project_instructions");
    }

    #[test]
    fn hidden_todo_pages_keep_pagination_boundaries() {
        hidden_tool_pages_keep_pagination_boundaries("todo_write");
    }

    fn hidden_tool_pages_keep_pagination_boundaries(name: &str) {
        let mut pane = Pane {
            view: Some(view(2000, 2001)),
            ..Default::default()
        };
        pane.viewport.anchor = Some(anchor(2000));
        layout(&mut pane, 4);
        pane.history.direction = Some(true);
        for start in (0..20).rev().map(|page| page * 100) {
            let first = pane.view.as_ref().unwrap().entries[0].sequence;
            let mut hidden = tools(start, start + 100);
            for entry in &mut hidden.entries {
                let tool = entry.tool.as_mut().unwrap();
                tool.name = name.into();
                tool.presentation =
                    (name == "project_instructions").then(|| bob::kernel::ToolResultPresentation {
                        summary: Some("1 convention sources".into()),
                        body_preview: None,
                        exit_code: None,
                    });
            }
            accept(&mut pane, hidden, Query::Older(first), 100);
            assert_eq!(pane.history_query(), Some(Query::Older(start)));
            assert!(pane.view.as_ref().unwrap().entries.len() <= 3);
            assert_eq!(pane.viewport.anchor, Some(anchor(2000)));
            for root in [true, false] {
                assert!(crate::tui::render::transcript(&pane, root, 120)
                    .iter()
                    .all(
                        |row| !row.line.to_string().contains(if name == "todo_write" {
                            "Plan"
                        } else {
                            name
                        })
                    ));
            }
        }
    }

    fn tools(start: i64, end: i64) -> View {
        let mut view = view(start, end);
        for entry in &mut view.entries {
            let operation = OperationId(format!("tool-{}", entry.sequence));
            entry.kind = EntryKind::ToolCall;
            entry.operation = Some(operation.clone());
            entry.tool = Some(bob::kernel::ToolSummary {
                id: operation,
                name: "read_file".into(),
                state: bob::kernel::OperationState::Done,
                input_preview: serde_json::json!({"path": "file.rs"}),
                result: None,
                presentation: None,
            });
        }
        view
    }

    #[test]
    fn exploration_group_seam_preserves_summary_anchor_and_expansion() {
        let mut pane = Pane {
            view: Some(tools(100, 110)),
            ..Default::default()
        };
        pane.expanded.insert(OperationId("tool-100".into()));
        pane.viewport.anchor = Some(anchor(100));
        accept(&mut pane, tools(90, 100), Query::Older(100), 10);
        assert_eq!(pane.viewport.anchor, Some(anchor(90)));
        assert!(pane.expanded.contains(&OperationId("tool-90".into())));
    }

    #[test]
    fn thinking_before_a_tool_call_stays_between_the_calls() {
        let mut view = tools(10, 14);
        view.entries[0].tool.as_mut().unwrap().name = "bash".into();
        view.entries[3].tool.as_mut().unwrap().name = "edit_file".into();
        for entry in &mut view.entries[1..3] {
            entry.kind = EntryKind::Assistant;
            entry.tool = None;
            entry.text = String::new();
        }
        view.entries[1].thinking = Some("Checking the parser first".into());
        let mut pane = Pane::default();
        accept(&mut pane, view, Query::Replace(None), 100);
        let entries = &pane.view.as_ref().unwrap().entries;
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.sequence)
                .collect::<Vec<_>>(),
            [10, 11, 13]
        );
        let screen = crate::tui::render::transcript(&pane, false, 120)
            .iter()
            .map(|row| row.line.to_string())
            .collect::<Vec<_>>();
        assert!(screen.iter().any(|line| line.trim() == "Thinking"));
        assert!(!screen
            .iter()
            .any(|line| line.contains("Checking the parser")));
    }

    #[test]
    fn thinking_inside_exploration_folds_into_group_and_expands_for_inspection() {
        let mut view = tools(10, 18);
        for entry in &mut view.entries[3..5] {
            entry.kind = EntryKind::Assistant;
            entry.tool = None;
            entry.text = String::new();
        }
        view.entries[3].thinking = Some("Checking the parser first".into());
        let mut pane = Pane::default();
        accept(&mut pane, view, Query::Replace(None), 100);
        let entries = &pane.view.as_ref().unwrap().entries;
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.sequence)
                .collect::<Vec<_>>(),
            [10, 11, 12, 13, 15, 16, 17]
        );
        let groups = exploration::groups(entries);
        assert_eq!(
            groups
                .iter()
                .map(|group| group.entries.len())
                .collect::<Vec<_>>(),
            [6]
        );
        assert_eq!(groups[0].thinking.len(), 1);
        assert_eq!(groups[0].thinking[0].sequence, 13);

        // Collapsed: intermediate thinking folds into the exploration group.
        let collapsed = crate::tui::render::transcript(&pane, false, 120);
        assert!(!collapsed
            .iter()
            .any(|row| row.line.to_string().trim() == "Thinking"));
        assert!(collapsed
            .iter()
            .any(|row| row.line.to_string().contains("Explored")));

        // Expanding the exploration group reveals the clickable Thinking step in place.
        pane.expanded.insert(OperationId("tool-10".into()));
        let expanded = crate::tui::render::transcript(&pane, false, 120);
        let thinking_row = expanded
            .iter()
            .find(|row| row.line.to_string().trim() == "Thinking")
            .expect("nested thinking header");
        assert!(matches!(
            thinking_row.hit,
            crate::tui::state::HitAction::Thinking(13)
        ));
        assert!(!expanded
            .iter()
            .any(|row| row.line.to_string().contains("Checking the parser")));

        // Clicking the nested Thinking row expands its full reasoning inline.
        pane.expanded_thinking.insert(13);
        let inspected = crate::tui::render::transcript(&pane, false, 120);
        assert!(inspected
            .iter()
            .any(|row| row.line.to_string().contains("Checking the parser first")));
    }

    #[test]
    fn inactive_pane_cache_remains_bounded_and_retains_only_anchor_for_evictions() {
        let mut app = App::new(100);
        for index in 0..12 {
            app.select(ThreadId(format!("thread-{index}")));
            let pane = app.pane_mut().unwrap();
            pane.view = Some(view(0, 600));
            pane.viewport.anchor = Some(anchor(10));
            layout(pane, 20);
        }
        assert_eq!(
            app.panes
                .values()
                .filter(|pane| pane.view.is_some())
                .count(),
            8
        );
        for pane in app.panes.values().filter(|pane| pane.view.is_none()) {
            assert_eq!(pane.viewport.anchor, Some(anchor(10)));
            assert!(pane.viewport.rows.is_empty());
            assert!(pane.history.pending.is_none());
            assert_eq!(pane.refresh_query(), Query::Around(10));
        }
    }

    #[test]
    fn stitched_final_response_preserves_live_identity_anchor() {
        let mut app = App::new(10);
        let thread = ThreadId("root".into());
        let operation = OperationId("live".into());
        app.select(thread.clone());
        let pane = app.pane_mut().unwrap();
        pane.view = Some(view(1, 10));
        pane.history.pending = Some(Query::Newer(9));
        pane.viewport.anchor = Some(Anchor {
            identity: AnchorId::Live {
                instance: "runtime".into(),
                operation: operation.clone(),
            },
            line: 2,
            offset: 4,
        });
        let mut final_view = view(10, 11);
        final_view.entries[0].kind = EntryKind::Assistant;
        final_view.entries[0].operation = Some(operation.clone());
        app.reply(Reply::View {
            thread,
            generation: 0,
            result: Ok(final_view),
        });
        let pane = app.pane().unwrap();
        assert_eq!(
            pane.viewport.anchor,
            Some(Anchor {
                identity: AnchorId::Body(10),
                line: 2,
                offset: 4
            })
        );
        assert!(pane.committed_operations.contains(&operation));
        assert_eq!(pane.view.as_ref().unwrap().entries.len(), 10);
    }
}
