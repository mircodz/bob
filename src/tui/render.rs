use super::style::*;
use super::*;
use bob::kernel::Entry;
use ratatui::{layout::Rect, style::Modifier, text::Span};
use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    hash::{Hash, Hasher},
};

pub(super) struct InspectorCache {
    key: (u64, u16, u64, usize, usize, bool),
    lines: Vec<Line<'static>>,
}

pub(super) struct RenderCache {
    pub key: u64,
    pub rows: Vec<Row>,
    pub durable_len: usize,
    pub more_above: bool,
    pub more_below: bool,
    layouts: Layouts,
}
impl RenderCache {
    /// Whether the screen needs transcript this window left out: the anchor
    /// lies beyond it, or the visible rows come within half a margin of an
    /// edge that has more transcript behind it.
    fn outside(&self, viewport: &Viewport, top: usize, height: usize, margin: usize) -> bool {
        if !self.more_above && !self.more_below {
            return false;
        }
        let sequence = |row: &Row| row.anchor.identity.sequence();
        let first = self.rows.iter().find_map(sequence);
        let last = self.rows.iter().rev().find_map(sequence);
        let anchored = viewport
            .anchor
            .as_ref()
            .map(|anchor| anchor.identity.sequence());
        let beyond = match anchored {
            None => self.more_below,
            Some(None) => self.more_below,
            Some(Some(sequence)) => {
                (self.more_above && first.is_none_or(|first| sequence < first))
                    || (self.more_below && last.is_none_or(|last| sequence > last))
            }
        };
        beyond
            || (self.more_above && top < margin / 2)
            || (self.more_below && top + height + margin / 2 > viewport.rows.len())
    }
}
fn cache_key(pane: &Pane, root: bool, width: u16) -> u64 {
    let mut hash = DefaultHasher::new();
    root.hash(&mut hash);
    width.hash(&mut hash);
    bob::ui::theme::generation().hash(&mut hash);
    pane.before.hash(&mut hash);
    for notice in pane.visible_notices() {
        notice.hash(&mut hash);
    }
    pane.content_key.hash(&mut hash);
    pane.inline.revision().hash(&mut hash);
    pane.submission_revision.hash(&mut hash);
    let mut thinking: Vec<_> = pane.expanded_thinking.iter().collect();
    thinking.sort();
    thinking.hash(&mut hash);
    let mut expanded: Vec<_> = pane.expanded.iter().collect();
    expanded.sort_by_key(|id| &id.0);
    expanded.hash(&mut hash);
    for id in expanded {
        pane.full_inputs.contains_key(id).hash(&mut hash);
        pane.pending_inputs.contains(id).hash(&mut hash);
        pane.input_errors.get(id).hash(&mut hash);
        pane.expanded_outputs.contains_key(id).hash(&mut hash);
        pane.pending_outputs.contains_key(id).hash(&mut hash);
        pane.output_errors.get(id).hash(&mut hash);
    }
    hash.finish()
}

pub(super) fn content_key(view: &View) -> u64 {
    let mut hash = DefaultHasher::new();
    {
        view.error.hash(&mut hash);
        for entry in &view.entries {
            entry.sequence.hash(&mut hash);
            entry.kind.hash(&mut hash);
            entry.text.hash(&mut hash);
            entry.operation.hash(&mut hash);
            entry.sender.hash(&mut hash);
            entry.parent_guidance.hash(&mut hash);
            entry
                .submission
                .as_ref()
                .map(|submission| (&submission.id, submission.state))
                .hash(&mut hash);
            entry.is_preview.hash(&mut hash);
            entry.visible_text_bytes.hash(&mut hash);
            entry.thinking.hash(&mut hash);
            if let Some(tool) = &entry.tool {
                tool.id.hash(&mut hash);
                tool.name.hash(&mut hash);
                tool.state.hash(&mut hash);
                preview(&tool.input_preview).hash(&mut hash);
                tool.result.hash(&mut hash);
                tool.presentation
                    .as_ref()
                    .map(|presentation| {
                        (
                            &presentation.summary,
                            &presentation.body_preview,
                            presentation.exit_code,
                        )
                    })
                    .hash(&mut hash);
            }
        }
    }
    hash.finish()
}

#[derive(Clone)]
pub(super) struct Row {
    pub anchor: Anchor,
    pub line: Line<'static>,
    pub band: bool,
    pub hit: HitAction,
}
/// Collapsible reasoning shown above an assistant reply; click toggles it.
/// Collapsed it shows only the header.
fn thinking_rows(rows: &mut Vec<Row>, sequence: i64, thinking: &str, expanded: bool, width: u16) {
    thinking_rows_with_indent(rows, sequence, thinking, expanded, width, 0, true);
}

pub(super) fn thinking_rows_nested(
    rows: &mut Vec<Row>,
    sequence: i64,
    thinking: &str,
    expanded: bool,
    width: u16,
) {
    thinking_rows_with_indent(rows, sequence, thinking, expanded, width, 2, false);
}

fn thinking_rows_with_indent(
    rows: &mut Vec<Row>,
    sequence: i64,
    thinking: &str,
    expanded: bool,
    width: u16,
    indent: u16,
    trailing_blank: bool,
) {
    let identity = AnchorId::Thinking(sequence);
    let hit = HitAction::Thinking(sequence);
    let dim = text().fg(Palette::DIM());
    let row = |line: usize, offset: usize, content: Line<'static>| Row {
        anchor: Anchor {
            identity: identity.clone(),
            line,
            offset,
        },
        line: content,
        band: false,
        hit: hit.clone(),
    };
    let mut header = Vec::new();
    if indent > 0 {
        header.push(Span::raw(" ".repeat(indent as usize)));
    }
    header.push(Span::styled("Thinking", dim.add_modifier(Modifier::BOLD)));
    rows.push(row(0, 0, Line::from(header)));
    if !expanded {
        if trailing_blank {
            rows.push(row(usize::MAX, 0, Line::default()));
        }
        return;
    }
    let body_indent = " ".repeat(indent as usize + 2);
    let body_width = width.saturating_sub(BAND_INSET * 2 + indent + 4).max(1) as usize;
    for (line, rendered) in markdown::markdown(thinking).into_iter().enumerate() {
        let styled = Line::from(
            rendered
                .spans
                .into_iter()
                .map(|mut span| {
                    if span.style.fg.is_none() || span.style.fg == Some(Palette::TEXT()) {
                        span.style = span.style.fg(Palette::DIM()).add_modifier(Modifier::ITALIC);
                    }
                    span
                })
                .collect::<Vec<_>>(),
        );
        for (offset, mut content) in prose_wrap(&styled, body_width) {
            content.spans.insert(0, Span::raw(body_indent.clone()));
            rows.push(row(line + 1, offset, content));
        }
    }
    if trailing_blank {
        rows.push(row(usize::MAX, 0, Line::default()));
    }
}

pub(super) fn append(
    rows: &mut Vec<Row>,
    identity: impl Into<AnchorId>,
    lines: Vec<Line<'static>>,
    band: bool,
    hit: HitAction,
    width: u16,
) {
    let identity = identity.into();
    let width = width.saturating_sub(BAND_INSET * 2).max(1) as usize;
    let base = rows
        .last()
        .filter(|row| row.anchor.identity == identity)
        .map_or(0, |row| row.anchor.line + 1);
    for (line, content) in lines.into_iter().enumerate() {
        let line = base + line;
        let wrapped = if content.style.bg.is_some() {
            wrap(&content, width)
        } else {
            prose_wrap(&content, width)
        };
        for (offset, content) in wrapped {
            rows.push(Row {
                anchor: Anchor {
                    identity: identity.clone(),
                    line,
                    offset,
                },
                line: content,
                band,
                hit: hit.clone(),
            });
        }
    }
}
fn append_output(
    rows: &mut Vec<Row>,
    entry: &Entry,
    source: &str,
    width: u16,
    limit: usize,
) -> bool {
    if source.is_empty() {
        return false;
    }
    let body_width = width.saturating_sub(BAND_INSET * 2 + 4).max(1) as usize;
    let base = rows
        .last()
        .filter(|row| row.anchor.identity == AnchorId::Entry(entry.sequence))
        .map_or(0, |row| row.anchor.line + 1);
    let mut count = 0;
    for (line, source) in safe(source).split('\n').enumerate() {
        for (offset, mut content) in wrap(&Line::styled(source.to_owned(), text()), body_width) {
            if count == limit {
                return true;
            }
            content.spans.insert(0, Span::raw("    "));
            rows.push(Row {
                anchor: Anchor {
                    identity: AnchorId::Entry(entry.sequence),
                    line: base + line,
                    offset,
                },
                line: content,
                band: false,
                hit: entry
                    .operation
                    .as_ref()
                    .map_or(HitAction::Entry(entry.sequence), |id| {
                        HitAction::Tool(id.clone())
                    }),
            });
            count += 1;
        }
    }
    false
}

fn preview(input: &serde_json::Value) -> String {
    [
        "command",
        "path",
        "pattern",
        "name",
        "description",
        "task",
        "text",
    ]
    .into_iter()
    .find_map(|key| input.get(key).and_then(serde_json::Value::as_str))
    .map(|s| clipped(s.lines().next().unwrap_or_default(), 160))
    .unwrap_or_default()
}
fn header(name: String, state: OperationState, detail: String) -> Line<'static> {
    let status = match state {
        OperationState::Done => "",
        OperationState::Started => " · running",
        OperationState::Preparing => " · preparing",
        OperationState::Ready => " · ready",
        OperationState::Approval => " · approval needed",
        OperationState::Failed => " · failed",
        OperationState::Unknown => " · unknown outcome",
        OperationState::Interrupted => " · interrupted",
        OperationState::Cancelled => " · cancelled",
        OperationState::Resolved => " · resolved with evidence",
        OperationState::Pending | OperationState::Waiting => " · waiting",
    };
    Line::from(vec![
        Span::styled("• ", Style::default().fg(state_color(&state))),
        Span::styled(name, bold()),
        Span::styled(
            if detail.is_empty() {
                String::new()
            } else {
                format!(" {detail}")
            },
            text(),
        ),
        Span::styled(status, Style::default().fg(state_color(&state))),
    ])
}
/// A failed model request: its summary line and the full error after it.
/// Older entries put both on one line, separated by the first colon.
fn model_failure(text: &str) -> Option<(&str, &str)> {
    if text.starts_with("Model rejected earlier thinking · retrying") {
        return Some((
            "Model request interrupted · retrying",
            text.split_once('\n').map_or("", |(_, detail)| detail),
        ));
    }
    if !text.starts_with("Model request ") {
        return None;
    }
    let first = text.split('\n').next().unwrap_or(text);
    Some(match first.split_once(": ") {
        Some((summary, _)) => (summary, &text[summary.len() + 2..]),
        None => text.split_once('\n').unwrap_or((text, "")),
    })
}

fn is_transient_retry(entry: &Entry) -> bool {
    match entry.kind {
        EntryKind::Recovery => model_failure(&entry.text).is_some_and(|(summary, _)| {
            let (title, next) = summary.split_once(" · ").unwrap_or((summary, ""));
            title == "Model request interrupted"
                && next.to_ascii_lowercase().starts_with("retrying")
        }),
        EntryKind::Notice => entry.text.to_ascii_lowercase().contains("retrying in "),
        _ => false,
    }
}

/// A few words naming why a provider request failed; the full error stays
/// available in the inspector.
pub(super) fn failure_cause(detail: &str) -> String {
    let lower = detail.to_lowercase();
    let known = [
        ("connection reset", "connection reset"),
        ("connection refused", "connection refused"),
        ("connection closed", "connection closed"),
        (
            "error decoding response body",
            "connection dropped mid-response",
        ),
        ("before a final completion", "stream ended early"),
        ("error sending request", "couldn't reach the provider"),
        ("deadline exceeded", "timed out"),
        ("timed out", "timed out"),
        ("context_length_exceeded", "context too long"),
        ("maximum context length", "context too long"),
        ("prompt is too long", "context too long"),
        (" 400 ", "bad request (400)"),
        (" 401 ", "not authorized (401)"),
        (" 403 ", "forbidden (403)"),
        (" 404 ", "not found (404)"),
        (" 408 ", "timed out (408)"),
        (" 413 ", "request too large (413)"),
        (" 429 ", "rate limited (429)"),
        (" 500 ", "provider error (500)"),
        (" 502 ", "provider unavailable (502)"),
        (" 503 ", "provider unavailable (503)"),
        (" 504 ", "provider timed out (504)"),
        (" 529 ", "provider overloaded (529)"),
        ("cancelled", "cancelled"),
    ];
    if let Some((_, cause)) = known.iter().find(|(needle, _)| lower.contains(needle)) {
        return (*cause).to_owned();
    }
    let line = detail.lines().next().unwrap_or_default().trim();
    let line = line
        .strip_prefix("provider stream failed: ")
        .unwrap_or(line);
    let line = line.strip_suffix("; no retry attempted").unwrap_or(line);
    if line.contains('{') {
        return "provider error".to_owned();
    }
    match line.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    }
}

fn agent_failure(entry: &Entry) -> Option<(&str, &str)> {
    entry.child_report_alert()
}

fn append_notice(rows: &mut Vec<Row>, notice: &state::Notice, width: u16) {
    append(
        rows,
        AnchorId::Notice {
            id: notice.id,
            sequence: notice.sequence,
        },
        safe(&notice.text)
            .lines()
            .map(|line| Line::styled(line.to_owned(), text()))
            .chain(std::iter::once(Line::default()))
            .collect(),
        false,
        HitAction::Composer,
        width,
    );
}

pub(super) fn transcript(pane: &Pane, root: bool, width: u16) -> Vec<Row> {
    let mut rows = Vec::new();
    if pane.view.is_none() {
        append(
            &mut rows,
            0,
            vec![Line::styled("Loading conversation…", text())],
            false,
            HitAction::Composer,
            width,
        );
        return rows;
    }
    for (spec, _) in specs(pane, root) {
        rows.extend(layout(pane, root, &spec, width));
    }
    rows
}

/// One piece of the transcript, decided without laying out any text. Indices
/// point into the pane's view entries and notices.
pub(super) enum Spec {
    Notice(usize),
    Group {
        members: Vec<(usize, Option<usize>)>,
        thinking: Vec<usize>,
    },
    Tool {
        entry: usize,
        result: Option<usize>,
    },
    Entry(usize),
    RetryGroup {
        entry: usize,
        count: usize,
    },
    Error,
}

/// What the transcript shows, in order, each piece with the first sequence it
/// covers. Tool results and exploration groups are found through maps, so this
/// stays linear in the conversation and lays out no text.
pub(super) fn specs(pane: &Pane, root: bool) -> Vec<(Spec, i64)> {
    let Some(view) = &pane.view else {
        return Vec::new();
    };
    let entries = &view.entries;
    let notices: Vec<usize> = pane
        .notices
        .iter()
        .enumerate()
        .filter(|(_, notice)| pane.notice_visible(notice))
        .map(|(index, _)| index)
        .collect();
    let mut results = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if matches!(entry.kind, EntryKind::ToolResult | EntryKind::ToolError) {
            if let Some(operation) = &entry.operation {
                results.entry(operation).or_insert(index);
            }
        }
    }
    let mut groups = Vec::new();
    let mut start = 0;
    for &notice in &notices {
        let sequence = pane.notices[notice].sequence;
        let end = entries.partition_point(|entry| entry.sequence <= sequence);
        groups.extend(offset(
            exploration::group_indices(&entries[start..end]),
            start,
        ));
        start = end;
    }
    groups.extend(offset(exploration::group_indices(&entries[start..]), start));
    let tool_id = |index: usize| &entries[index].tool.as_ref().unwrap().id;
    let mut group_at = HashMap::new();
    for (index, group) in groups.iter().enumerate() {
        group_at.entry(tool_id(group[0])).or_insert(index);
    }
    let mut specs = Vec::new();
    let mut notices = notices.into_iter().peekable();
    let mut seen = HashSet::new();
    let mut folded_thinking = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        while let Some(notice) =
            notices.next_if(|&notice| pane.notices[notice].sequence < entry.sequence)
        {
            specs.push((Spec::Notice(notice), pane.notices[notice].sequence));
        }
        if root && !entry.visible_in_root() {
            continue;
        }
        if visibility::hidden_tool(entry)
            || !pane.submission_visible(entry)
            || visibility::hidden_notice(entry)
        {
            continue;
        }
        if let Some(tool) = &entry.tool {
            if !seen.insert(&tool.id) {
                continue;
            }
            if let Some(&group) = group_at.get(&tool.id) {
                let members = &groups[group];
                seen.extend(members.iter().map(|&member| tool_id(member)));
                let first = members[0];
                let last = *members.last().unwrap();
                let thinking: Vec<usize> = (first + 1..last)
                    .filter(|&candidate| {
                        (!root || entries[candidate].visible_in_root())
                            && visibility::thinking_only(&entries[candidate])
                    })
                    .collect();
                folded_thinking.extend(thinking.iter().copied());
                let members = members
                    .iter()
                    .map(|&member| (member, results.get(tool_id(member)).copied()))
                    .collect();
                specs.push((Spec::Group { members, thinking }, entry.sequence));
                continue;
            }
            let result = results.get(&tool.id).copied();
            specs.push((
                Spec::Tool {
                    entry: index,
                    result,
                },
                entry.sequence,
            ));
            continue;
        }
        if folded_thinking.contains(&index) {
            continue;
        }
        if super::inline::long(entry) && super::inline::streaming(pane, entry) {
            continue;
        }
        let has_collapsed_thinking =
            matches!(entry.kind, EntryKind::Assistant | EntryKind::Recovery)
                && entry.thinking.is_some()
                && !pane.expanded_thinking.contains(&entry.sequence);
        if has_collapsed_thinking {
            if let Some((Spec::Entry(previous), _)) = specs.last() {
                if visibility::thinking_only(&entries[*previous])
                    && !pane
                        .expanded_thinking
                        .contains(&entries[*previous].sequence)
                {
                    specs.pop();
                }
            }
        }
        if is_transient_retry(entry) {
            if let Some((Spec::RetryGroup { entry: prev, count }, _)) = specs.last_mut() {
                *prev = index;
                *count += 1;
                continue;
            }
            specs.push((
                Spec::RetryGroup {
                    entry: index,
                    count: 1,
                },
                entry.sequence,
            ));
            continue;
        }
        specs.push((Spec::Entry(index), entry.sequence));
    }
    for notice in notices {
        specs.push((Spec::Notice(notice), pane.notices[notice].sequence));
    }
    if view.error.is_some() {
        specs.push((Spec::Error, i64::MAX - 1));
    }
    specs
}

fn offset(groups: Vec<Vec<usize>>, start: usize) -> impl Iterator<Item = Vec<usize>> {
    groups
        .into_iter()
        .map(move |group| group.into_iter().map(|index| index + start).collect())
}

/// Rows of one piece of the transcript.
pub(super) fn layout(pane: &Pane, root: bool, spec: &Spec, width: u16) -> Vec<Row> {
    #[cfg(test)]
    pane.block_layouts.set(pane.block_layouts.get() + 1);
    let Some(view) = &pane.view else {
        return Vec::new();
    };
    let entries = &view.entries;
    match spec {
        Spec::Notice(index) => {
            let mut rows = Vec::new();
            append_notice(&mut rows, &pane.notices[*index], width);
            rows
        }
        Spec::Group { members, thinking } => {
            let mut rows = Vec::new();
            exploration::Group {
                entries: members
                    .iter()
                    .map(|&(member, _)| &entries[member])
                    .collect(),
                results: members
                    .iter()
                    .map(|&(_, result)| result.map(|result| &entries[result]))
                    .collect(),
                thinking: thinking.iter().map(|&index| &entries[index]).collect(),
            }
            .render(pane, &mut rows, width);
            rows
        }
        Spec::Tool { entry, result } => tool_rows(
            pane,
            &entries[*entry],
            result.map(|result| &entries[result]),
            width,
        ),
        Spec::Entry(index) => entry_rows(pane, root, &entries[*index], width),
        Spec::RetryGroup { entry, count } => {
            entry_rows_with_attempt(pane, root, &entries[*entry], *count, width)
        }
        Spec::Error => view
            .error
            .as_deref()
            .map_or_else(Vec::new, |error| error_rows(error, width)),
    }
}

/// Transcript rows around one place, without laying out the rest of the
/// conversation: at least `above` rows before the piece holding sequence
/// `around` and `below` rows from it on, or `above + below` rows ending at the
/// last piece when following. Also returns whether pieces were left out above
/// and below. Pieces already in `layouts` are not laid out again.
fn window(
    pane: &Pane,
    around: Option<i64>,
    above: usize,
    below: usize,
    layouts: &mut Layouts,
) -> (Vec<Row>, bool, bool) {
    if pane.view.is_none() {
        return (transcript(pane, layouts.root, layouts.width), false, false);
    }
    let Layouts {
        specs,
        blocks,
        root,
        width,
        ..
    } = layouts;
    let mut laid = |index: usize| {
        blocks
            .entry(index)
            .or_insert_with(|| layout(pane, *root, &specs[index].0, *width))
            .len()
    };
    let start = around.map_or(specs.len(), |sequence| {
        specs
            .partition_point(|(_, first)| *first <= sequence)
            .saturating_sub(1)
    });
    let mut after = 0;
    let mut end = start;
    while end < specs.len() && after < below {
        after += laid(end);
        end += 1;
    }
    let wanted = above + below.saturating_sub(after);
    let mut first = start;
    let mut before = 0;
    while first > 0 && before < wanted {
        first -= 1;
        before += laid(first);
    }
    let span = end - first;
    blocks.retain(|&index, _| index + span * 2 >= first && index < end + span * 2);
    let mut rows = Vec::with_capacity(before + after);
    for index in first..end {
        rows.extend(blocks[&index].iter().cloned());
    }
    layouts.window = first..end;
    layouts.ahead = true;
    (rows, first > 0, end < layouts.specs.len())
}

/// The pieces of the transcript and the rows of those laid out so far. They stay
/// valid as long as the render cache key, so a window that moves lays out only
/// the pieces new to it.
pub(super) struct Layouts {
    specs: Vec<(Spec, i64)>,
    blocks: HashMap<usize, Vec<Row>>,
    root: bool,
    width: u16,
    /// The pieces in the window, and whether pieces beyond it remain to be laid
    /// out while idle.
    window: std::ops::Range<usize>,
    ahead: bool,
}

impl Layouts {
    fn new(pane: &Pane, root: bool, width: u16) -> Self {
        Self {
            specs: specs(pane, root),
            blocks: HashMap::new(),
            root,
            width,
            window: 0..0,
            ahead: false,
        }
    }
}

/// Whether the transcript has pieces near its window that are not laid out yet.
/// Waits for the history backfill, since every page it adds starts the layout
/// over.
pub(super) fn prefetching(pane: &Pane) -> bool {
    pane.backfilled()
        && pane
            .rendered
            .as_ref()
            .is_some_and(|cache| cache.layouts.ahead)
}

/// Lays out pieces beyond the window for at most about `budget`, so scrolling
/// into them only stitches rows already laid out; the slowest part is
/// highlighting code the first time it is shown. Pieces above go first, since
/// scrolling back through the conversation is the common case.
pub(super) fn prefetch(pane: &mut Pane, budget: Duration) {
    let Some(mut cache) = pane.rendered.take() else {
        return;
    };
    let layouts = &mut cache.layouts;
    if pane.content_key.is_none() || cache.key != cache_key(pane, layouts.root, layouts.width) {
        // The pane changed since the last frame, which lays it out again.
        layouts.ahead = false;
        pane.rendered = Some(cache);
        return;
    }
    let started = std::time::Instant::now();
    let reach = pane.viewport.height.max(8) * 4;
    let mut more = false;
    'sides: for down in [false, true] {
        let mut index = if down {
            layouts.window.end
        } else {
            layouts.window.start
        };
        let mut rows = 0;
        while rows < reach
            && (if down {
                index < layouts.specs.len()
            } else {
                index > 0
            })
        {
            if !down {
                index -= 1;
            }
            rows += match layouts.blocks.get(&index) {
                Some(block) => block.len(),
                None if started.elapsed() >= budget => {
                    more = true;
                    break 'sides;
                }
                None => {
                    let block = layout(pane, layouts.root, &layouts.specs[index].0, layouts.width);
                    let count = block.len();
                    layouts.blocks.insert(index, block);
                    count
                }
            };
            if down {
                index += 1;
            }
        }
    }
    layouts.ahead = more;
    pane.rendered = Some(cache);
}

fn tool_rows(pane: &Pane, entry: &Entry, result: Option<&Entry>, width: u16) -> Vec<Row> {
    let mut rows = Vec::new();
    let tool = entry.tool.as_ref().unwrap();
    let output_page = pane.expanded_outputs.get(&tool.id);
    let mut full_entry;
    let shown = if pane.full_inputs.contains_key(&tool.id) || output_page.is_some() {
        full_entry = entry.clone();
        let shown_tool = full_entry.tool.as_mut().unwrap();
        if let Some(input) = pane.full_inputs.get(&tool.id) {
            shown_tool.input_preview = input.clone();
        }
        if output_page.is_some() {
            if let Some(presentation) = &mut shown_tool.presentation {
                presentation.body_preview = None;
            }
        }
        &full_entry
    } else {
        entry
    };
    let mut full_result;
    let result = if let (Some(page), Some(result)) = (output_page, result) {
        full_result = result.clone();
        full_result.text = page.text.clone();
        full_result.is_preview = page.next_offset.is_some();
        Some(&full_result)
    } else {
        result
    };
    let input_state = if pane.pending_inputs.contains(&tool.id) {
        tool_render::BashInputState::Loading
    } else if let Some(error) = pane.input_errors.get(&tool.id) {
        tool_render::BashInputState::Failed(error)
    } else {
        tool_render::BashInputState::Unavailable
    };
    tool_render::tool_with_input_state(
        &mut rows,
        shown,
        result,
        pane.expanded.contains(&tool.id),
        width,
        input_state,
    );
    if pane.expanded.contains(&tool.id) {
        let status = if pane.pending_outputs.contains_key(&tool.id) {
            Some(("Loading full output…".into(), Palette::DIM()))
        } else {
            pane.output_errors.get(&tool.id).map(|error| {
                (
                    format!("Full output unavailable: {}", safe(error)),
                    Palette::ERROR(),
                )
            })
        };
        if let Some((status, color)) = status {
            append(
                &mut rows,
                entry.sequence,
                vec![
                    Line::styled(format!("    {status}"), text().fg(color)),
                    Line::default(),
                ],
                false,
                HitAction::Tool(tool.id.clone()),
                width,
            );
        }
    }
    rows
}

fn entry_rows(pane: &Pane, root: bool, entry: &Entry, width: u16) -> Vec<Row> {
    entry_rows_with_attempt(pane, root, entry, 1, width)
}

fn entry_rows_with_attempt(
    pane: &Pane,
    root: bool,
    entry: &Entry,
    attempt: usize,
    width: u16,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let agent_failure = agent_failure(entry);
    let long_body = if super::inline::long(entry) {
        match super::inline::rows(pane, entry, width) {
            Some(body) => Some(body),
            None => return rows,
        }
    } else {
        None
    };
    if matches!(entry.kind, EntryKind::Assistant | EntryKind::Recovery) {
        if let Some(thinking) = &entry.thinking {
            thinking_rows(
                &mut rows,
                entry.sequence,
                thinking,
                pane.expanded_thinking.contains(&entry.sequence),
                width,
            );
        }
    }
    if let Some(body) = long_body {
        rows.extend(body);
        rows.push(Row {
            anchor: Anchor {
                identity: AnchorId::Entry(entry.sequence),
                line: 0,
                offset: 0,
            },
            line: Line::default(),
            band: false,
            hit: HitAction::Entry(entry.sequence),
        });
        return rows;
    }
    if entry.kind == EntryKind::Assistant {
        if !entry.text.trim().is_empty() {
            rows.extend(super::live::complete_rows(entry, width));
            rows.push(Row {
                anchor: Anchor {
                    identity: AnchorId::Entry(entry.sequence),
                    line: 0,
                    offset: 0,
                },
                line: Line::default(),
                band: false,
                hit: HitAction::Entry(entry.sequence),
            });
        }
        return rows;
    }
    let kind = if !root && entry.kind == EntryKind::Coordination && entry.parent_guidance {
        EntryKind::Submission
    } else {
        entry.kind
    };
    let band = kind == EntryKind::Submission;
    let mut lines = match kind {
        EntryKind::Coordination => {
            if let Some((state, body)) = agent_failure {
                let op_state = match state {
                    "failed" => OperationState::Failed,
                    "unknown" => OperationState::Unknown,
                    _ => OperationState::Cancelled,
                };
                let verb = match state {
                    "failed" => "Agent failed",
                    "unknown" => "Agent interrupted",
                    _ => "Agent stopped",
                };
                let label = entry
                    .sender
                    .as_ref()
                    .and_then(|s| s.name.as_deref())
                    .filter(|n| !n.trim().is_empty())
                    .map(|n| safe(n).split_whitespace().collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let is_task_job = entry.text.starts_with("Task job ");
                let mut lines = vec![header(
                    if is_task_job && label.is_empty() {
                        "Task batch".into()
                    } else if label.is_empty() {
                        "Agent report".into()
                    } else {
                        verb.into()
                    },
                    op_state,
                    label,
                )];
                let cleaned = body
                    .split("\nUse job_output with id=")
                    .next()
                    .unwrap_or(body)
                    .trim();
                let formatted = if is_task_job {
                    output_style::format_task_job_markdown(cleaned)
                } else {
                    None
                };
                lines.extend(
                    markdown::markdown(formatted.as_deref().unwrap_or(cleaned))
                        .into_iter()
                        .map(|mut line| {
                            line.spans.insert(0, Span::raw("  "));
                            line
                        }),
                );
                lines
            } else if let Some(sender) = &entry.sender {
                let name = sender
                    .name
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(&sender.thread.0);
                let name = safe(name).split_whitespace().collect::<Vec<_>>().join(" ");
                let mut lines = vec![Line::styled(format!("Message from {name}"), bold())];
                lines.extend(markdown::markdown(&entry.text).into_iter().map(|mut line| {
                    line.spans.insert(0, Span::raw("   "));
                    line
                }));
                lines
            } else {
                safe(&entry.text)
                    .lines()
                    .map(|line| Line::styled(line.to_owned(), text()))
                    .collect()
            }
        }
        EntryKind::ToolError => {
            append(
                &mut rows,
                entry.sequence,
                vec![header(
                    "Tool".into(),
                    OperationState::Unknown,
                    "Details unavailable · inspect".into(),
                )],
                false,
                HitAction::Entry(entry.sequence),
                width,
            );
            let truncated = append_output(&mut rows, entry, &entry.text, width, 6);
            if truncated {
                vec![Line::styled(
                    "  … right-click to inspect retained output",
                    text().fg(Palette::DIM()),
                )]
            } else {
                Vec::new()
            }
        }
        EntryKind::ToolResult => {
            let truncated = append_output(&mut rows, entry, &entry.text, width, 6);
            if truncated {
                vec![Line::styled(
                    "  … right-click to inspect retained output",
                    text().fg(Palette::DIM()),
                )]
            } else {
                Vec::new()
            }
        }
        EntryKind::Submission => {
            append(
                &mut rows,
                entry.sequence,
                vec![Line::default()],
                true,
                HitAction::Entry(entry.sequence),
                width,
            );
            let body_width = width.saturating_sub(BAND_INSET * 2 + 4).max(1) as usize;
            let mut next_line = 0usize;
            if !entry.text.is_empty() {
                let mut in_fence = false;
                for (line, source) in safe(&entry.text).split('\n').enumerate() {
                    if source.trim_start().starts_with("```") {
                        in_fence = !in_fence;
                    }
                    let styled_line = if in_fence {
                        Line::styled(source.to_owned(), text())
                    } else {
                        format_submission_line(source)
                    };
                    for (offset, mut content) in prose_wrap(&styled_line, body_width) {
                        let marker = if line == 0 && offset == 0 {
                            "› "
                        } else {
                            "  "
                        };
                        content
                            .spans
                            .insert(0, Span::styled(marker, text().fg(Palette::DIM())));
                        rows.push(Row {
                            anchor: Anchor {
                                identity: AnchorId::Entry(entry.sequence),
                                line: line + 1,
                                offset,
                            },
                            line: content,
                            band: true,
                            hit: HitAction::Entry(entry.sequence),
                        });
                    }
                    next_line = line + 2;
                }
            }
            let missing_badges: Vec<String> = entry
                .attachments
                .iter()
                .map(|att| format!("[{}]", att.filename.as_deref().unwrap_or("image")))
                .filter(|badge| !entry.text.contains(badge.as_str()))
                .collect();
            if !missing_badges.is_empty() {
                let marker = if next_line == 0 { "› " } else { "  " };
                rows.push(Row {
                    anchor: Anchor {
                        identity: AnchorId::Entry(entry.sequence),
                        line: next_line.max(1),
                        offset: 0,
                    },
                    line: Line::from(vec![
                        Span::styled(marker, text().fg(Palette::DIM())),
                        Span::styled(
                            missing_badges.join(" "),
                            Style::default().fg(Palette::ACCENT()),
                        ),
                    ]),
                    band: true,
                    hit: HitAction::Entry(entry.sequence),
                });
            }
            vec![Line::default()]
        }
        EntryKind::ToolCall => vec![header(
            "Tool".into(),
            OperationState::Unknown,
            "Details unavailable · inspect".into(),
        )],
        EntryKind::AgentStarted => vec![header(
            "Started agent:".into(),
            OperationState::Done,
            entry
                .text
                .strip_prefix("Started agent ")
                .unwrap_or(&entry.text)
                .split(" (")
                .next()
                .unwrap_or("agent")
                .to_owned(),
        )],
        EntryKind::Recovery => match model_failure(&entry.text) {
            Some((summary, detail)) => {
                let (title, next) = summary.split_once(" · ").unwrap_or((summary, ""));
                let state = if title.ends_with("failed") {
                    OperationState::Failed
                } else if title.ends_with("cancelled") {
                    OperationState::Cancelled
                } else {
                    OperationState::Interrupted
                };
                let mut spans = vec![
                    Span::styled("• ", Style::default().fg(state_color(&state))),
                    Span::styled(safe(title), bold()),
                ];
                if state != OperationState::Cancelled && !detail.trim().is_empty() {
                    spans.push(Span::styled(
                        format!(" · {}", safe(&failure_cause(detail))),
                        text(),
                    ));
                }
                if !next.is_empty() {
                    spans.push(Span::styled(
                        format!(" · {}", safe(next)),
                        Style::default().fg(state_color(&state)),
                    ));
                }
                if attempt > 1 {
                    spans.push(Span::styled(
                        format!(" (attempt {attempt})"),
                        Style::default().fg(Palette::DIM()),
                    ));
                }
                vec![Line::from(spans)]
            }
            None if entry.text.starts_with("Owned agent work requires recovery")
                || entry.text.starts_with("Waiting for interrupted agents") =>
            {
                vec![Line::from(vec![
                    Span::styled("• ", Style::default().fg(Palette::WARN())),
                    Span::styled("Interrupted agents", bold()),
                    Span::styled(
                        " · send a message or /resume to continue",
                        Style::default().fg(Palette::WARN()),
                    ),
                ])]
            }
            None if entry.text.starts_with("Background shell ")
                && entry.text.contains(" has an unknown outcome") =>
            {
                vec![Line::from(vec![
                    Span::styled("• ", Style::default().fg(Palette::WARN())),
                    Span::styled("Background shell interrupted", bold()),
                    Span::styled(
                        " · inspect job output, then send a message or /resume",
                        Style::default().fg(Palette::WARN()),
                    ),
                ])]
            }
            None => vec![Line::styled(
                if attempt > 1 {
                    format!("{} (attempt {attempt})", safe(&entry.text))
                } else {
                    safe(&entry.text)
                },
                text().fg(Palette::WARN()),
            )],
        },
        _ => {
            let mut lines: Vec<Line<'static>> = safe(&entry.text)
                .lines()
                .map(|line| Line::styled(line.to_owned(), text()))
                .collect();
            if attempt > 1 {
                if let Some(last) = lines.last_mut() {
                    last.spans.push(Span::styled(
                        format!(" (attempt {attempt})"),
                        Style::default().fg(Palette::DIM()),
                    ));
                }
            }
            lines
        }
    };
    if entry.is_preview {
        lines.push(Line::styled(
            "… preview · right-click to inspect retained content",
            Style::default().fg(Palette::DIM()),
        ));
    }
    let row_hit = if kind == EntryKind::AgentStarted {
        entry
            .text
            .rsplit_once('(')
            .and_then(|(_, rest)| rest.strip_suffix(')'))
            .filter(|id| uuid::Uuid::parse_str(id).is_ok())
            .and_then(|id| {
                pane.view
                    .as_ref()?
                    .threads
                    .iter()
                    .find(|t| t.id.0 == id)
                    .map(|t| HitAction::Thread(t.id.clone()))
            })
            .unwrap_or(HitAction::Entry(entry.sequence))
    } else {
        HitAction::Entry(entry.sequence)
    };
    append(
        &mut rows,
        entry.sequence,
        lines,
        band,
        row_hit.clone(),
        width,
    );
    append(
        &mut rows,
        entry.sequence,
        vec![Line::default()],
        false,
        row_hit,
        width,
    );
    rows
}

fn error_rows(error: &str, width: u16) -> Vec<Row> {
    let mut rows = Vec::new();
    append(
        &mut rows,
        i64::MAX - 1,
        std::iter::once(Line::styled("Kernel error", bold().fg(Palette::ERROR())))
            .chain(
                safe(error)
                    .lines()
                    .map(|line| Line::styled(line.to_owned(), text())),
            )
            .chain(std::iter::once(Line::default()))
            .collect(),
        false,
        HitAction::Composer,
        width,
    );
    rows
}

pub(super) fn draw(frame: &mut Frame, app: &mut App) {
    app.last_lsp_stamp = app.lsp_stamp();
    app.focus_active_prompt();
    let area = frame.area();
    app.size = area;
    app.hits.clear();
    frame.render_widget(Block::default().style(text().bg(Palette::BG())), area);
    if let Some(view) = app.stats.as_mut() {
        let mut hits = Vec::new();
        stats::draw(frame, view, area, &mut hits);
        app.hits = hits;
        sanitize_buffer(frame.buffer_mut());
        return;
    }
    if area.width < 12 || area.height < 5 {
        let rejected = app.draft_mut().limit_reached;
        let layout = composer::layout(app.draft_mut(), area.width.max(1) as usize);
        let error = app
            .live_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.error.as_ref());
        let lines = if let Some(error) = error {
            vec![Line::styled(
                format!("Kernel error: {}", safe(error)),
                bold().fg(Palette::ERROR()),
            )]
        } else if rejected {
            vec![Line::styled(
                composer::LIMIT_NOTICE,
                text().fg(Palette::WARN()),
            )]
        } else {
            layout
                .rows
                .iter()
                .skip(
                    layout
                        .cursor_row
                        .saturating_sub(area.height.saturating_sub(1) as usize),
                )
                .take(area.height as usize)
                .cloned()
                .collect()
        };
        frame.render_widget(Paragraph::new(lines).style(text()), area);
        sanitize_buffer(frame.buffer_mut());
        return;
    }
    let side = if app.sidebar {
        52.min(area.width.saturating_sub(24))
    } else {
        0
    };
    let main = Rect::new(area.x, area.y, area.width.saturating_sub(side), area.height);
    let input_width = main.width.saturating_sub(BAND_INSET * 2 + 4).max(1) as usize;
    let rejected = app.draft_mut().limit_reached;
    let input = composer::layout(app.draft_mut(), input_width);
    let cursor_row = input.cursor_row;
    let cursor_col = input.cursor_col;
    let content_height = input
        .rows
        .len()
        .clamp(1, 12)
        .min(main.height.saturating_sub(4).max(1) as usize);
    let has_permission = app.pane().is_some_and(|p| p.permission.is_some());
    let controls_height = if has_permission {
        0
    } else {
        control_render::prompt_height(app, main.width, main.height)
    };
    let has_prompt = has_permission || controls_height > 0;
    let composer_height = if has_prompt && main.height < 12 {
        0
    } else {
        (content_height as u16 + 2).min(main.height.saturating_sub(if has_prompt { 7 } else { 1 }))
    };
    let content_height = content_height.min(composer_height.saturating_sub(2) as usize);
    let composer_y = main.bottom().saturating_sub(1 + composer_height);
    let composer = Rect::new(main.x, composer_y, main.width, composer_height);
    let todo_lines = if app.show_todos {
        app.pane()
            .map(|pane| control_render::todo_lines(pane, main.width.saturating_sub(BAND_INSET * 2)))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let todos_height = (todo_lines.len() as u16)
        .min(14)
        .min(composer_y.saturating_sub(main.y + if has_prompt { 7 } else { 2 }) / 3);
    let panel_width = main.width.saturating_sub(BAND_INSET * 2) as usize;
    let job_lines = app
        .pane()
        .map(|pane| jobs::panel_lines(&pane.jobs, panel_width))
        .unwrap_or_default();
    let running_job_ids: Vec<bob::kernel::JobId> = app
        .pane()
        .map(|pane| {
            jobs::running_shell_jobs(&pane.jobs)
                .into_iter()
                .map(|job| job.id.clone())
                .collect()
        })
        .unwrap_or_default();
    let queue_lines = app
        .pane()
        .map(|pane| jobs::queue_lines(&pane.visible_queue(), panel_width))
        .unwrap_or_default();
    let auxiliary_budget = composer_y.saturating_sub(main.y + if has_prompt { 7 } else { 2 }) / 3;
    let jobs_height = (job_lines.len() as u16).min(8).min(auxiliary_budget);
    let queue_height = (queue_lines.len() as u16).min(6).min(auxiliary_budget);
    let prompt_bottom = composer_y.saturating_sub(todos_height + jobs_height + queue_height);
    let invalidated_permission = app.focus == Focus::PermissionInvalidated
        && !has_prompt
        && app.pane().is_none_or(|pane| !pane.decision_followup);
    let permission_height = if has_permission {
        9.min(prompt_bottom.saturating_sub(main.y))
    } else if invalidated_permission {
        3.min(prompt_bottom.saturating_sub(main.y))
    } else {
        controls_height.min(prompt_bottom.saturating_sub(main.y))
    };
    let permission_area = Rect::new(
        main.x,
        prompt_bottom.saturating_sub(permission_height),
        main.width,
        permission_height,
    );
    let live_snapshot = app.live_snapshot.clone();
    let selected_id = app.selected.clone();
    let selected_thread = app
        .threads
        .iter()
        .find(|thread| Some(&thread.id) == selected_id.as_ref());
    let activity_line = selected_thread
        .filter(|_| {
            !has_prompt
                && app.focus != Focus::Inspector
                && app.pane().is_some_and(|pane| pane.before.is_none())
        })
        .and_then(|thread| {
            let attempt = live_snapshot
                .as_ref()
                .and_then(|snapshot| {
                    snapshot.attempts.iter().rev().find(|attempt| {
                        attempt.thread == thread.id
                            && thread.run.as_ref() == Some(&attempt.run)
                            && matches!(thread.state, ThreadState::Active | ThreadState::Stopping)
                            && attempt.settled_sequence.is_none()
                            && app.pane().is_none_or(|pane| {
                                !pane.committed_operations.contains(&attempt.operation)
                            })
                    })
                })
                .map(std::sync::Arc::as_ref);
            activity::line(
                thread,
                attempt,
                app.activity.since(&thread.id),
                app.started_at.elapsed(),
                if app.focus == Focus::Composer
                    && (app.picker.is_some() || !app.completion.items.is_empty())
                {
                    "^X stop · esc close"
                } else if thread.parent_thread.is_some() {
                    "^X stop · esc main"
                } else if app.focus == Focus::Sidebar {
                    "esc to compose"
                } else {
                    "esc to interrupt"
                },
            )
        });
    let notice_line = live_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.error.as_ref())
        .map(|error| {
            Line::styled(
                format!("Kernel error: {}", safe(error)),
                bold().fg(Palette::ERROR()),
            )
        })
        .or_else(|| {
            app.pane()
                .and_then(|pane| pane.inline.error.as_ref())
                .map(|error| {
                    Line::styled(
                        format!("Reply unavailable: {}", safe(error)),
                        bold().fg(Palette::ERROR()),
                    )
                })
        })
        .or_else(|| {
            rejected.then(|| Line::styled(composer::LIMIT_NOTICE, text().fg(Palette::WARN())))
        })
        .or_else(|| {
            app.pane()
                .and_then(|pane| pane.receipt.as_ref())
                .filter(|(_, when)| {
                    activity_line.is_none() && when.elapsed() < Duration::from_secs(3)
                })
                .map(|(receipt, _)| Line::styled(receipt.clone(), text().fg(Palette::DIM())))
        });
    let mut activity_rows = Vec::new();
    if let Some(line) = activity_line.filter(|_| notice_line.is_none()) {
        append(
            &mut activity_rows,
            AnchorId::Activity,
            vec![line, Line::default()],
            false,
            HitAction::Live,
            main.width,
        );
    }
    let activity_height = u16::from(notice_line.is_some() && permission_area.y > main.y);
    let transcript_area = Rect::new(
        main.x,
        main.y,
        main.width,
        permission_area.y.saturating_sub(main.y + activity_height),
    );
    if let Some(line) = notice_line.filter(|_| activity_height > 0) {
        frame.render_widget(
            Paragraph::new(line),
            inset(
                Rect::new(main.x, transcript_area.bottom(), main.width, 1),
                BAND_INSET,
            ),
        );
    }
    let root = app
        .threads
        .iter()
        .find(|t| Some(&t.id) == app.selected.as_ref())
        .is_none_or(|t| t.parent_thread.is_none());
    let mut hits = Vec::new();
    if app.focus == Focus::Inspector {
        if let Some(pane) = app.pane_mut() {
            if let Some(inspector) = pane.inspector.as_mut() {
                let key = (
                    pane.inspection_epoch,
                    transcript_area.width,
                    bob::ui::theme::generation(),
                    inspector.text.as_ptr() as usize,
                    inspector.text.len(),
                    inspector.pending,
                );
                let cache = match pane
                    .inspector_rendered
                    .take()
                    .filter(|cache| cache.key == key)
                {
                    Some(cache) => cache,
                    None => {
                        let job_meta = match &inspector.target {
                            InspectionTarget::Job(id) => {
                                pane.jobs.iter().find(|job| &job.id == id).cloned()
                            }
                            _ => None,
                        };
                        let mut lines = vec![
                            Line::styled(safe(&inspector.title), bold()),
                            Line::styled(
                                if matches!(inspector.target, InspectionTarget::Job(_)) {
                                    format!(
                                        "Bytes {}–{} of {} · ↑/↓ scroll · n/p pages · r refresh · Esc closes",
                                        inspector.offset,
                                        inspector.offset + inspector.text.len(),
                                        inspector.total
                                    )
                                } else if matches!(
                                    inspector.target,
                                    InspectionTarget::Entry(_) | InspectionTarget::ToolOutput(_)
                                ) {
                                    format!(
                                        "Bytes {}–{} of {} · ↑/↓ scroll · n/p pages · Esc closes",
                                        inspector.offset,
                                        inspector.offset + inspector.text.len(),
                                        inspector.total
                                    )
                                } else {
                                    format!(
                                        "Bytes {}–{} · artifact slice · n/p pages · Esc closes",
                                        inspector.offset,
                                        inspector.offset + inspector.text.len()
                                    )
                                },
                                Style::default().fg(Palette::DIM()),
                            ),
                        ];
                        if let Some(job) = &job_meta {
                            if job.kind == bob::kernel::JobKind::Shell {
                                let mut cmd_spans =
                                    vec![Span::styled("$ ", Style::default().fg(Palette::DIM()))];
                                cmd_spans.extend(bob::ui::highlight::highlight_line(
                                    &safe(&job.title),
                                    "sh",
                                ));
                                lines.push(Line::from(cmd_spans));
                            } else {
                                lines.push(Line::styled(
                                    safe(&job.title),
                                    Style::default().fg(Palette::DIM()),
                                ));
                            }
                        }
                        lines.push(Line::default());
                        let (style, rendered_text): (
                            Option<output_style::Kind>,
                            std::borrow::Cow<'_, str>,
                        ) = match &inspector.target {
                            InspectionTarget::ToolOutput(id) => (
                                pane.view
                                    .as_ref()
                                    .and_then(|view| {
                                        view.entries.iter().find_map(|entry| {
                                            entry.tool.as_ref().filter(|tool| &tool.id == id)
                                        })
                                    })
                                    .map(|tool| {
                                        output_style::kind(
                                            &tool.name,
                                            &tool.input_preview,
                                            &inspector.text,
                                        )
                                    }),
                                std::borrow::Cow::Borrowed(inspector.text.as_str()),
                            ),
                            InspectionTarget::Job(_) => match job_meta.as_ref().map(|j| j.kind) {
                                Some(bob::kernel::JobKind::Task) => {
                                    let formatted =
                                        output_style::format_task_job_markdown(&inspector.text);
                                    (
                                        Some(output_style::Kind::Markdown),
                                        formatted.map_or(
                                            std::borrow::Cow::Borrowed(inspector.text.as_str()),
                                            std::borrow::Cow::Owned,
                                        ),
                                    )
                                }
                                Some(bob::kernel::JobKind::Shell) => (
                                    Some(output_style::kind(
                                        "bash",
                                        &serde_json::Value::Null,
                                        &inspector.text,
                                    )),
                                    std::borrow::Cow::Borrowed(inspector.text.as_str()),
                                ),
                                _ => (None, std::borrow::Cow::Borrowed(inspector.text.as_str())),
                            },
                            _ => (None, std::borrow::Cow::Borrowed(inspector.text.as_str())),
                        };
                        match style.filter(|_| !inspector.pending) {
                            Some(style) => {
                                lines.extend(output_style::lines(&style, rendered_text.as_ref()))
                            }
                            None => lines.extend(
                                safe(rendered_text.as_ref())
                                    .lines()
                                    .map(|line| Line::styled(line.to_owned(), text())),
                            ),
                        }
                        let lines: Vec<_> = lines
                            .iter()
                            .flat_map(|line| {
                                wrap(
                                    line,
                                    transcript_area.width.saturating_sub(BAND_INSET * 2).max(1)
                                        as usize,
                                )
                                .into_iter()
                                .map(|(_, line)| line)
                            })
                            .collect();
                        #[cfg(test)]
                        {
                            pane.inspector_builds += 1;
                        }
                        InspectorCache { key, lines }
                    }
                };
                let max = cache
                    .lines
                    .len()
                    .saturating_sub(transcript_area.height as usize)
                    .min(u16::MAX as usize) as u16;
                inspector.scroll = inspector.scroll.min(max);
                frame.render_widget(
                    Paragraph::new(
                        cache
                            .lines
                            .iter()
                            .skip(inspector.scroll as usize)
                            .take(transcript_area.height as usize)
                            .cloned()
                            .collect::<Vec<_>>(),
                    ),
                    inset(transcript_area, BAND_INSET),
                );
                pane.inspector_rendered = Some(cache);
            }
        }
    } else if let Some(pane) = app.pane_mut() {
        super::inline::handoff(pane);
        if let Some(thread) = &selected_id {
            live::rows(
                pane,
                live_snapshot.as_deref(),
                thread,
                transcript_area.width,
            );
        }
        if pane.content_key.is_none() {
            pane.content_key = pane.view.as_ref().map(content_key);
        }
        let key = cache_key(pane, root, transcript_area.width);
        let height = transcript_area.height as usize;
        let margin = height.max(8) * 2;
        let mut cache = pane.rendered.take().filter(|cache| cache.key == key);
        let mut layouts = None;
        let mut builds = 0u32;
        let top = loop {
            let mut current = match cache.take() {
                Some(current) => current,
                None => {
                    let scale = 1usize << builds.min(10);
                    builds += 1;
                    let around = pane
                        .viewport
                        .anchor
                        .as_ref()
                        .and_then(|anchor| anchor.identity.sequence());
                    let pending = pane.viewport.pending_scroll;
                    let mut layouts = layouts
                        .take()
                        .unwrap_or_else(|| Layouts::new(pane, root, transcript_area.width));
                    let (rows, more_above, more_below) = window(
                        pane,
                        around,
                        margin * scale + pending.min(0).unsigned_abs(),
                        (height + margin) * scale + pending.max(0).unsigned_abs(),
                        &mut layouts,
                    );
                    pane.viewport.rows = rows.iter().map(|row| row.anchor.clone()).collect();
                    let durable_len = rows.len();
                    #[cfg(test)]
                    {
                        pane.render_builds += 1;
                    }
                    RenderCache {
                        key,
                        rows,
                        durable_len,
                        more_above,
                        more_below,
                        layouts,
                    }
                }
            };
            pane.viewport.more_above = current.more_above;
            pane.viewport.more_below = current.more_below;
            let live_rows = pane
                .live_rendered
                .as_ref()
                .filter(|_| !current.more_below)
                .map_or(&[][..], |cache| cache.rows.as_slice());
            let durable_rows = effective_durable_rows(pane, &current.rows, live_rows);
            let activity = if current.more_below {
                &[][..]
            } else {
                activity_rows.as_slice()
            };
            pane.viewport.rows.truncate(current.durable_len);
            if pane.viewport.rows.len() > durable_rows.len() {
                pane.viewport.rows.truncate(durable_rows.len());
            } else if pane.viewport.rows.len() < durable_rows.len() {
                let start = pane.viewport.rows.len();
                pane.viewport
                    .rows
                    .extend(durable_rows[start..].iter().map(|row| row.anchor.clone()));
            }
            current.durable_len = durable_rows.len();
            pane.viewport.rows.extend(
                live_rows
                    .iter()
                    .chain(activity)
                    .map(|row| row.anchor.clone()),
            );
            if pane.viewport.anchor.is_none() {
                pane.pinned_before = None;
            }
            let top = pane.viewport.position(height);
            if builds < 8 && current.outside(&pane.viewport, top, height, margin) {
                layouts = Some(current.layouts);
                continue;
            }
            cache = Some(current);
            break top;
        };
        let cache = cache.unwrap();
        let live_rows = pane
            .live_rendered
            .as_ref()
            .filter(|_| !cache.more_below)
            .map_or(&[][..], |cache| cache.rows.as_slice());
        let durable_rows = effective_durable_rows(pane, &cache.rows, live_rows);
        let activity = if cache.more_below {
            &[][..]
        } else {
            activity_rows.as_slice()
        };
        for (y, row) in durable_rows
            .iter()
            .chain(live_rows)
            .chain(activity)
            .skip(top)
            .take(transcript_area.height as usize)
            .enumerate()
        {
            let rect = Rect::new(
                transcript_area.x,
                transcript_area.y + y as u16,
                transcript_area.width,
                1,
            );
            if row.band {
                frame.render_widget(
                    Block::default().style(Style::default().bg(Palette::INPUT_BG())),
                    inset(rect, BAND_INSET),
                );
            }
            frame.render_widget(
                Paragraph::new(row.line.clone()).style(if row.band {
                    text().bg(Palette::INPUT_BG())
                } else {
                    text()
                }),
                inset(rect, if row.band { BAND_INSET + 1 } else { BAND_INSET }),
            );
            hits.push(Hit {
                area: rect,
                action: row.hit.clone(),
            });
        }
        pane.rendered = Some(cache);
        if pane.viewport.anchor.is_some() && transcript_area.height > 0 {
            let label = " Reading · Shift+↓ to follow ";
            let width =
                (unicode_width::UnicodeWidthStr::width(label) as u16).min(transcript_area.width);
            frame.render_widget(
                Paragraph::new(label).style(text().fg(Palette::DIM()).bg(Palette::INPUT_BG())),
                Rect::new(
                    transcript_area.x + transcript_area.width.saturating_sub(width) / 2,
                    transcript_area.bottom() - 1,
                    width,
                    1,
                ),
            );
        }
    } else {
        frame.render_widget(
            Paragraph::new(safe(&app.status))
                .style(text())
                .wrap(Wrap { trim: false }),
            inset(transcript_area, BAND_INSET),
        );
    }
    if todos_height > 0 {
        frame.render_widget(
            Paragraph::new(
                todo_lines
                    .into_iter()
                    .take(todos_height as usize)
                    .collect::<Vec<_>>(),
            )
            .style(text()),
            inset(
                Rect::new(main.x, prompt_bottom, main.width, todos_height),
                BAND_INSET,
            ),
        );
    }
    if jobs_height > 0 {
        let jobs_y = prompt_bottom + todos_height;
        frame.render_widget(
            Paragraph::new(job_lines).style(text()),
            inset(
                Rect::new(main.x, jobs_y, main.width, jobs_height),
                BAND_INSET,
            ),
        );
        for (idx, job_id) in running_job_ids
            .into_iter()
            .take(jobs_height.saturating_sub(1) as usize)
            .enumerate()
        {
            hits.push(Hit {
                area: Rect::new(main.x, jobs_y + 1 + idx as u16, main.width, 1),
                action: HitAction::Job(job_id),
            });
        }
    }
    if queue_height > 0 {
        frame.render_widget(
            Paragraph::new(queue_lines).style(text()),
            inset(
                Rect::new(main.x, composer_y - queue_height, main.width, queue_height),
                BAND_INSET,
            ),
        );
    }
    if !has_permission && controls_height > 0 {
        control_render::draw_prompt(frame, app, permission_area, &mut hits);
    }
    if invalidated_permission {
        frame.render_widget(
            Block::default().style(text().bg(Palette::INPUT_BG())),
            inset(permission_area, BAND_MARGIN),
        );
        frame.render_widget(
            Paragraph::new(
                "Permission changed or closed.\nTab to review current permission · Esc to compose",
            )
            .style(text().fg(Palette::WARN()))
            .wrap(Wrap { trim: false }),
            inset(permission_area, BAND_INSET),
        );
    } else if has_permission && permission_height > 0 {
        let focused = app.focus == Focus::Permission;
        if let Some(permission) = app.pane_mut().and_then(|p| p.permission.as_mut()) {
            frame.render_widget(
                Block::default().style(text().bg(Palette::BG())),
                permission_area,
            );
            let top_pad = u16::from(permission_area.height > 2);
            let content = inset(
                Rect {
                    y: permission_area.y + top_pad,
                    height: permission_area.height.saturating_sub(top_pad),
                    ..permission_area
                },
                BAND_INSET,
            );
            let choice_rows =
                (permission.options.len().max(1) as u16).min(content.height.saturating_sub(2));
            let hint_rows = 1;
            let header_rows = u16::from(content.height > choice_rows + hint_rows);
            let height = content
                .height
                .saturating_sub(header_rows + choice_rows + hint_rows);
            if header_rows > 0 {
                frame.render_widget(
                    Paragraph::new(Line::styled(
                        approval::title(&permission.decision),
                        bold().fg(Palette::WARN()),
                    )),
                    Rect::new(content.x, content.y, content.width, 1),
                );
            }
            if permission.rendered.as_ref().is_none_or(|cache| {
                cache.width != content.width
                    || cache.details != permission.details
                    || cache.theme != bob::ui::theme::generation()
            }) {
                permission.rendered = Some(approval::Cache {
                    width: content.width,
                    details: permission.details,
                    theme: bob::ui::theme::generation(),
                    rows: approval::rows(
                        &permission.decision,
                        permission.details,
                        content.width as usize,
                    ),
                });
            }
            let details = &permission.rendered.as_ref().unwrap().rows;
            permission.scroll = permission.scroll.min(
                details
                    .len()
                    .saturating_sub(height as usize)
                    .min(u16::MAX as usize) as u16,
            );
            frame.render_widget(
                Paragraph::new(
                    details
                        .iter()
                        .skip(permission.scroll as usize)
                        .take(height as usize)
                        .cloned()
                        .collect::<Vec<_>>(),
                ),
                Rect::new(content.x, content.y + header_rows, content.width, height),
            );
            let start = permission
                .choice
                .unwrap_or(0)
                .saturating_sub(choice_rows.saturating_sub(1) as usize);
            let mut choices = permission
                .options
                .iter()
                .enumerate()
                .skip(start)
                .take(choice_rows as usize)
                .map(|(index, option)| {
                    approval::option_line(
                        option,
                        index,
                        focused && permission.choice == Some(index),
                    )
                })
                .collect::<Vec<_>>();
            if permission.pending {
                choices = vec![Line::styled(
                    "Decision pending…",
                    text().fg(Palette::WARN()),
                )];
            } else if !permission.options_loaded {
                choices = vec![Line::styled(
                    "Loading approval options…",
                    text().fg(Palette::DIM()),
                )];
            }
            let choice_y = content.bottom().saturating_sub(choice_rows + hint_rows);
            frame.render_widget(
                Paragraph::new(choices),
                Rect::new(content.x, choice_y, content.width, choice_rows),
            );
            let hint = if permission.pending || !permission.options_loaded {
                "Waiting for current approval options"
            } else if focused {
                if content.width < 32 {
                    "↑↓ · 1-9 · Enter · Esc deny"
                } else {
                    "↑↓ move · 1-9 pick · enter confirm · esc deny · PgUp/PgDn inspect"
                }
            } else {
                "Tab to choose · Esc deny · draft is separate"
            };
            frame.render_widget(
                Paragraph::new(hint).style(text().fg(Palette::FAINT())),
                Rect::new(
                    content.x,
                    content.bottom().saturating_sub(hint_rows),
                    content.width,
                    hint_rows,
                ),
            );
            hits.push(Hit {
                area: permission_area,
                action: HitAction::Permission,
            });
        }
    }
    let band = inset(composer, BAND_INSET);
    frame.render_widget(Block::default().style(text().bg(Palette::INPUT_BG())), band);
    let start_row = bob::ui::widgets::keep_visible(
        app.draft_mut().scroll,
        cursor_row,
        content_height,
        input.rows.len(),
    );
    app.draft_mut().scroll = start_row;
    let input_x = band.x + 1;
    let input_y = composer.y + u16::from(composer.height > 1);
    if composer.height > 1 {
        frame.render_widget(
            Paragraph::new(if start_row == 0 { "›" } else { " " })
                .style(text().fg(Palette::DIM()).bg(Palette::INPUT_BG())),
            Rect::new(input_x, input_y, 1.min(main.width), 1),
        );
        let empty = app.draft_mut().text.is_empty();
        let busy = app
            .threads
            .iter()
            .find(|thread| Some(&thread.id) == app.selected.as_ref())
            .is_some_and(|thread| {
                matches!(thread.state, ThreadState::Active | ThreadState::Stopping)
            });
        let input_rows = if empty && !busy {
            vec![Line::styled(
                if app
                    .threads
                    .iter()
                    .find(|thread| Some(&thread.id) == app.selected.as_ref())
                    .is_some_and(|thread| thread.parent_thread.is_some())
                {
                    "send a message...  (esc → main)"
                } else {
                    "send a message...  (Ctrl+J or Shift+Enter for newline)"
                },
                text().fg(Palette::FAINT()),
            )]
        } else {
            input
                .rows
                .iter()
                .skip(start_row)
                .take(content_height)
                .cloned()
                .collect::<Vec<_>>()
        };
        frame.render_widget(
            Paragraph::new(input_rows).style(text().bg(Palette::INPUT_BG())),
            Rect::new(
                input_x + 2,
                input_y,
                input_width.min(main.width.saturating_sub(BAND_INSET + 2) as usize) as u16,
                content_height as u16,
            ),
        );
        if app.focus == Focus::Composer && main.width > BAND_INSET + 2 {
            let x =
                (input_x + 2 + cursor_col as u16).min(main.right().saturating_sub(BAND_INSET + 1));
            let y = (input_y + cursor_row.saturating_sub(start_row) as u16)
                .min(composer.bottom().saturating_sub(1));
            frame.set_cursor_position((x, y));
        }
    }
    hits.push(Hit {
        area: composer,
        action: HitAction::Composer,
    });
    let selected = app
        .threads
        .iter()
        .find(|t| Some(&t.id) == app.selected.as_ref());
    if main.height > 0 {
        let bar = inset(Rect::new(main.x, main.bottom() - 1, main.width, 1), 3);
        let waiting_agents = app.waiting_child_threads();
        let mut hint_segments: Vec<(String, ratatui::style::Color)> = Vec::new();
        match app.voice_state {
            super::state::VoiceState::Loading => {
                hint_segments.push(("◌ loading voice".into(), Palette::DIM()));
            }
            super::state::VoiceState::Listening => {
                hint_segments.push((
                    "● recording · ^R stop · esc cancel".into(),
                    Palette::ERROR(),
                ));
            }
            super::state::VoiceState::Transcribing => {
                hint_segments.push(("◌ transcribing".into(), Palette::DIM()));
            }
            _ => {}
        }
        if app.has_child_threads() {
            if waiting_agents > 0 {
                hint_segments.push((
                    format!("^T agents ({waiting_agents} waiting)"),
                    Palette::WARN(),
                ));
            } else {
                hint_segments.push(("^T agents".into(), Palette::FAINT()));
            }
        }
        if app
            .pane()
            .and_then(|pane| pane.controls.as_ref())
            .is_some_and(|controls| !controls.todos.is_empty())
        {
            hint_segments.push((
                if app.show_todos {
                    "^L hide todos".into()
                } else {
                    "^L show todos".into()
                },
                Palette::FAINT(),
            ));
        }
        let mut hint_spans: Vec<Span<'static>> = Vec::new();
        for (idx, (segment, color)) in hint_segments.into_iter().enumerate() {
            if idx > 0 {
                hint_spans.push(Span::styled("  ", text().fg(Palette::FAINT())));
            }
            hint_spans.push(Span::styled(segment, text().fg(color)));
        }
        let hint_line = Line::from(hint_spans);
        let hint_width = hint_line.width();
        let reserve = if hint_width > 0 && hint_width + 24 <= bar.width as usize {
            hint_width as u16 + 2
        } else {
            0
        };
        let left_budget = bar.width.saturating_sub(reserve) as usize;

        let mut spans = Vec::new();
        let separator = || Span::styled("  ", text().fg(Palette::FAINT()));
        if let Some(host) = &app.remote_host {
            let disconnected = app
                .live_snapshot
                .as_ref()
                .and_then(|s| s.error.as_ref())
                .is_some();
            spans.push(Span::styled(
                if disconnected { "○ " } else { "● " },
                text().fg(if disconnected {
                    Palette::ERROR()
                } else {
                    Palette::OK()
                }),
            ));
            spans.push(Span::styled(
                format!("@{}", safe(host)),
                bold().fg(Palette::ACCENT()),
            ));
            spans.push(separator());
        }
        if let Some(thread) = selected {
            if let Some(session) = app.pane().and_then(|pane| pane.session.as_ref()) {
                let (mode, color) = if session.permissions.mode == bob::kernel::PermissionMode::Plan
                {
                    ("plan", Palette::WARN())
                } else if session.policy.yolo {
                    ("YOLO", Palette::ERROR())
                } else if session.permissions.mode == bob::kernel::PermissionMode::AutoAccept {
                    ("auto-accept", Palette::OK())
                } else {
                    ("normal", Palette::DIM())
                };
                spans.push(Span::styled(mode, text().fg(color)));
            } else if let Some(policy) = app
                .pane()
                .and_then(|p| p.view.as_ref())
                .and_then(|v| v.policies.iter().find(|p| p.session == thread.session))
            {
                spans.push(Span::styled(
                    if policy.policy.yolo { "YOLO" } else { "normal" },
                    text().fg(if policy.policy.yolo {
                        Palette::ERROR()
                    } else {
                        Palette::DIM()
                    }),
                ));
            }
            if thread.parent_thread.is_some() {
                spans.push(separator());
                spans.push(Span::styled(
                    format!(
                        "to:{}",
                        bob::ui::widgets::fit_text(
                            &safe(&thread.name),
                            main.width.saturating_sub(20) as usize
                        )
                    ),
                    text().fg(Palette::ACCENT()),
                ));
            } else if let Some(context) = app
                .pane()
                .and_then(|pane| pane.context.as_ref())
                .filter(|c| c.budget.context_window > 0)
            {
                let pct = context.budget.estimated_input_tokens.saturating_mul(100)
                    / context.budget.context_window.max(1);
                let color = if pct >= 85 {
                    Palette::ERROR()
                } else if pct >= 65 {
                    Palette::WARN()
                } else {
                    Palette::DIM()
                };
                spans.push(separator());
                spans.push(Span::styled(format!("ctx {pct}%"), text().fg(color)));
            }
            if let Some((model_label, effort_label)) = status_model_badge(app) {
                spans.push(separator());
                if app.model_unavailable() {
                    spans.push(Span::styled(
                        format!("{} · /model", safe(&model_label)),
                        text().fg(Palette::ERROR()),
                    ));
                } else {
                    spans.push(Span::styled(safe(&model_label), text().fg(Palette::DIM())));
                }
                if let Some(effort) = effort_label {
                    spans.push(Span::styled(
                        format!(" · {effort}"),
                        text().fg(Palette::FAINT()),
                    ));
                }
            }
        } else {
            spans.push(Span::styled("loading", text().fg(Palette::DIM())));
        }

        let mut tail_spans: Vec<Span<'static>> = Vec::new();
        if let Some(branch) = &app.branch {
            tail_spans.push(separator());
            tail_spans.push(Span::styled(
                format!("⎇ {}", safe(branch)),
                text().fg(Palette::LINK()),
            ));
        }
        if let Some(services) = &app.services {
            for (name, health) in services.lsp_statuses() {
                use bob::core::lsp::Health;
                let (glyph, label, color) = match health {
                    Health::Starting => ("○", name, Palette::DIM()),
                    Health::Indexing(Some(percent)) => {
                        ("◐", format!("{name} {percent}%"), Palette::WARN())
                    }
                    Health::Indexing(None) => ("◐", name, Palette::WARN()),
                    Health::Ready => ("●", name, Palette::OK()),
                    Health::Failed(_) => ("●", name, Palette::ERROR()),
                };
                tail_spans.push(separator());
                tail_spans.push(Span::styled(
                    format!("{glyph} {}", safe(&label)),
                    text().fg(color),
                ));
            }
        } else if let Some(handle) = &app.handle {
            for server in handle.remote_lsp_statuses() {
                let (glyph, label, color) = match server.state.as_str() {
                    "starting" => ("○", server.name, Palette::DIM()),
                    "indexing" => match server.progress {
                        Some(percent) => {
                            ("◐", format!("{} {percent}%", server.name), Palette::WARN())
                        }
                        None => ("◐", server.name, Palette::WARN()),
                    },
                    "ready" => ("●", server.name, Palette::OK()),
                    "failed" => ("●", server.name, Palette::ERROR()),
                    _ => continue,
                };
                tail_spans.push(separator());
                tail_spans.push(Span::styled(
                    format!("{glyph} {}", safe(&label)),
                    text().fg(color),
                ));
            }
        }
        if let Some(workspace) = &app.workspace {
            let workspace = dunce::simplified(workspace);
            let full_ws = safe(
                &std::env::home_dir()
                    .and_then(|home| {
                        workspace.strip_prefix(home).ok().map(|rest| {
                            if rest.as_os_str().is_empty() {
                                "~".to_owned()
                            } else {
                                format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
                            }
                        })
                    })
                    .unwrap_or_else(|| workspace.display().to_string()),
            );
            let used_width =
                Line::from(spans.clone()).width() + Line::from(tail_spans.clone()).width() + 2;
            let ws_budget = left_budget.saturating_sub(used_width).max(12);
            let shown_ws = fit_left_path(&full_ws, ws_budget);
            spans.push(separator());
            spans.push(Span::styled(shown_ws, text().fg(Palette::ACCENT())));
        }
        spans.extend(tail_spans);

        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect {
                width: bar.width.saturating_sub(reserve),
                ..bar
            },
        );
        if reserve > 0 {
            frame.render_widget(
                Paragraph::new(hint_line),
                Rect::new(
                    bar.right().saturating_sub(hint_width as u16),
                    bar.y,
                    (hint_width as u16).min(bar.width),
                    1,
                ),
            );
        }
    }
    if side > 0 {
        let sidebar = Rect::new(main.right(), area.y, side, area.height);
        app.sidebar_area = sidebar;
        let bg = Style::default().bg(Palette::INPUT_BG());
        frame.render_widget(ratatui::widgets::Clear, sidebar);
        frame.render_widget(Block::default().style(bg), sidebar);
        let visible_threads = app.visible_threads();
        let running = visible_threads
            .iter()
            .filter(|thread| {
                thread.parent_thread.is_some()
                    && matches!(thread.state, ThreadState::Active | ThreadState::Stopping)
            })
            .count();
        let waiting = visible_threads
            .iter()
            .filter(|thread| thread.parent_thread.is_some() && thread.needs_approval)
            .count();
        let held = visible_threads
            .iter()
            .filter(|thread| {
                thread.parent_thread.is_some()
                    && matches!(thread.state, ThreadState::Held | ThreadState::Interrupted)
            })
            .count();
        let mut header = format!("  AGENTS · {running} running");
        if waiting > 0 {
            header.push_str(&format!(" · {waiting} waiting"));
        }
        if held > 0 {
            header.push_str(&format!(" · {held} stopped"));
        }
        let mut lines = vec![Line::default(), Line::styled(header, bg.fg(Palette::DIM()))];
        let depths = sidebar_depths(&app.threads, &app.thread_details);
        let threads = visible_threads;
        let selected = threads
            .iter()
            .position(|t| Some(&t.id) == app.selected.as_ref())
            .unwrap_or(0);
        let height = sidebar.height.saturating_sub(4) as usize;
        let max_scroll = threads.len().saturating_sub(height);
        let start = if height == 0 {
            0
        } else if app.sidebar_follow_selected {
            bob::ui::widgets::keep_visible(app.sidebar_scroll, selected, height, threads.len())
        } else {
            app.sidebar_scroll.min(max_scroll)
        };
        for (y, thread) in threads.into_iter().skip(start).take(height).enumerate() {
            let (color, done) = sidebar_thread_style(thread);
            let depth = depths.get(&thread.id).copied().unwrap_or(0);
            let safe_name = if thread.parent_thread.is_none() {
                None
            } else {
                Some(safe(&thread.name))
            };
            let line = bob::ui::sidebar::row(
                safe_name.as_deref().unwrap_or("main"),
                depth,
                color,
                done,
                app.selected.as_ref() == Some(&thread.id),
                sidebar.width.saturating_sub(2) as usize,
            );
            let rect = Rect::new(
                sidebar.x + 1,
                sidebar.y + 2 + y as u16,
                sidebar.width.saturating_sub(2),
                1,
            );
            lines.push(line);
            hits.push(Hit {
                area: rect,
                action: HitAction::Thread(thread.id.clone()),
            });
        }
        app.sidebar_scroll = start;
        lines.push(Line::default());
        let toggle = app
            .selected
            .as_ref()
            .map_or("^X stop", |thread| app.toggle_hint(thread));
        lines.push(Line::styled(
            format!("  ↑↓/jk select · {toggle} · esc main · ^T close"),
            bg.fg(Palette::FAINT()),
        ));
        frame.render_widget(Paragraph::new(lines).style(bg), inset(sidebar, 1));
    } else {
        app.sidebar_area = Rect::default();
    }
    if app.focus == Focus::Composer && app.picker.is_none() && !app.completion.items.is_empty() {
        let height = (app.completion.items.len() as u16).min(composer.y.saturating_sub(main.y));
        let start = app
            .completion
            .selected
            .saturating_sub(height.saturating_sub(1) as usize);
        let menu = Rect::new(
            main.x,
            composer.y.saturating_sub(height),
            main.width,
            height,
        );
        frame.render_widget(ratatui::widgets::Clear, menu);
        frame.render_widget(Block::default().style(text().bg(Palette::POPUP_BG())), menu);
        let max_inner = menu.width.saturating_sub(3) as usize;
        let label_width = app
            .completion
            .items
            .iter()
            .skip(start)
            .take(height as usize)
            .map(|item| unicode_width::UnicodeWidthStr::width(safe(&item.label).as_str()))
            .max()
            .unwrap_or(8)
            .max(8)
            .min(max_inner);
        for (row, (index, item)) in app
            .completion
            .items
            .iter()
            .enumerate()
            .skip(start)
            .take(height as usize)
            .enumerate()
        {
            let selected = index == app.completion.selected;
            let bg = if selected {
                Palette::SELECTED_BG()
            } else {
                Palette::POPUP_BG()
            };
            let command_style = if selected {
                bold().fg(Palette::ACCENT()).bg(bg)
            } else {
                text().bg(bg)
            };
            let mut spans = vec![Span::styled(
                format!(" {} ", if selected { "❯" } else { " " }),
                text().fg(Palette::ACCENT()).bg(bg),
            )];
            if app.completion.kind == Some(completion::Kind::File) {
                let label = fit_left_path(&safe(&item.label), max_inner);
                spans.push(Span::styled(label, command_style));
            } else {
                let raw_label = safe(&item.label);
                let label = bob::ui::widgets::fit_text(&raw_label, label_width);
                let pad = label_width
                    .saturating_sub(unicode_width::UnicodeWidthStr::width(label.as_str()));
                spans.push(Span::styled(
                    format!("{label}{}", " ".repeat(pad)),
                    command_style,
                ));
                let desc_budget = max_inner.saturating_sub(label_width + 2);
                if desc_budget > 0 {
                    let desc = bob::ui::widgets::fit_text(&safe(&item.description), desc_budget);
                    spans.push(Span::styled(
                        format!("  {desc}"),
                        text().fg(Palette::FAINT()).bg(bg),
                    ));
                }
            }
            let line = Line::from(spans);
            let rect = Rect::new(menu.x, menu.y + row as u16, menu.width, 1);
            frame.render_widget(
                Paragraph::new(line).style(text().bg(Palette::POPUP_BG())),
                rect,
            );
            hits.push(Hit {
                area: rect,
                action: HitAction::Completion(index),
            });
        }
    }
    control_render::draw_picker(frame, app, main, composer, &mut hits);
    app.hits = hits;
    sanitize_buffer(frame.buffer_mut());
}

fn effective_durable_rows<'a>(pane: &Pane, durable: &'a [Row], live: &[Row]) -> &'a [Row] {
    let live_starts_collapsed_thinking = matches!(
        live.first(),
        Some(Row {
            hit: HitAction::LiveThinking(op),
            ..
        }) if !pane.expanded_live_thinking.contains(op)
    );
    if live_starts_collapsed_thinking && durable.len() >= 2 {
        let tail = &durable[durable.len() - 2..];
        if let (
            Row {
                hit: HitAction::Thinking(seq_a),
                anchor: Anchor { line: 0, .. },
                ..
            },
            Row {
                hit: HitAction::Thinking(seq_b),
                anchor: Anchor {
                    line: usize::MAX, ..
                },
                ..
            },
        ) = (&tail[0], &tail[1])
        {
            if seq_a == seq_b && !pane.expanded_thinking.contains(seq_a) {
                return &durable[..durable.len() - 2];
            }
        }
    }
    durable
}

pub(super) fn sidebar_thread_style(thread: &ThreadSummary) -> (ratatui::style::Color, bool) {
    let done = thread.parent_thread.is_some() && terminal_thread(&thread.state);
    let color = if thread.needs_approval {
        Palette::WARN()
    } else if thread.parent_thread.is_none() && thread.state != ThreadState::Active {
        Palette::FAINT()
    } else {
        thread_color(&thread.state)
    };
    (color, done)
}

pub(super) fn sidebar_depths(
    threads: &[ThreadSummary],
    details: &[bob::kernel::ThreadDetails],
) -> HashMap<ThreadId, usize> {
    let mut depths: HashMap<ThreadId, usize> = details
        .iter()
        .map(|detail| (detail.thread.clone(), detail.depth))
        .collect();
    if depths.len() >= threads.len() {
        return depths;
    }
    let parents: HashMap<&ThreadId, Option<&ThreadId>> = threads
        .iter()
        .map(|t| (&t.id, t.parent_thread.as_ref()))
        .collect();
    let max_depth = threads.len();
    for thread in threads {
        if depths.contains_key(&thread.id) {
            continue;
        }
        let mut depth = 0;
        let mut parent = thread.parent_thread.as_ref();
        while let Some(id) = parent {
            if let Some(&known) = depths.get(id) {
                depth += known + 1;
                break;
            }
            depth += 1;
            if depth >= max_depth {
                break;
            }
            parent = parents.get(id).copied().flatten();
        }
        depths.insert(thread.id.clone(), depth);
    }
    depths
}

fn format_submission_line(source: &str) -> Line<'static> {
    if !source.contains('@') {
        return Line::styled(source.to_owned(), text());
    }
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    let bytes = source.as_bytes();
    while let Some(rel) = source[cursor..].find('@') {
        let at = cursor + rel;
        let valid_lead = source[..at].chars().next_back().is_none_or(|c| {
            c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ':' | ';' | '"' | '\'' | '`')
        });
        let rest = &source[at + 1..];
        let token_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '}' | '"' | '\'' | '`'))
            .unwrap_or(rest.len());
        let token = &rest[..token_len];
        let trimmed = token.trim_end_matches(['.', ',', '!', '?', ';', ':']);
        let looks_like_file = !trimmed.is_empty()
            && (trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty()
                        && !ext.is_empty()
                        && ext.len() <= 10
                        && ext.chars().all(|c| c.is_ascii_alphanumeric())
                }));
        if valid_lead && looks_like_file {
            if at > cursor {
                spans.push(Span::styled(source[cursor..at].to_owned(), text()));
            }
            let is_dir = trimmed.ends_with('/') || trimmed.ends_with('\\');
            let clean = trimmed.trim_end_matches(['/', '\\']);
            let base = clean.rsplit(['/', '\\']).next().unwrap_or(clean);
            let display = if is_dir {
                format!("@{base}/")
            } else {
                format!("@{base}")
            };
            spans.push(Span::styled(display, text().fg(Palette::ACCENT())));
            cursor = at + 1 + trimmed.len();
        } else {
            let next = (at + 1).min(bytes.len());
            spans.push(Span::styled(source[cursor..next].to_owned(), text()));
            cursor = next;
        }
    }
    if cursor < source.len() {
        spans.push(Span::styled(source[cursor..].to_owned(), text()));
    }
    if spans.is_empty() {
        Line::styled(source.to_owned(), text())
    } else {
        Line::from(spans)
    }
}

fn status_model_badge(app: &App) -> Option<(String, Option<&'static str>)> {
    let profile = app
        .pane()
        .and_then(|pane| pane.context.as_ref())
        .map(|c| &c.profile);
    let raw_model = profile
        .map(|p| p.model.as_str())
        .filter(|m| !m.is_empty())
        .or(app.model.as_deref())
        .filter(|m| !m.is_empty())?;
    let single_provider = {
        let local_models = app.provider.as_ref().map(|provider| provider.models());
        let models: &[bob::kernel::ModelInfo] = match local_models.as_deref() {
            Some(models) if !models.is_empty() => models,
            _ => &app.remote_models,
        };
        let mut iter = models.iter().map(|m| m.id.split_once(':'));
        iter.next().flatten().and_then(|(first, _)| {
            (!first.is_empty() && iter.all(|pair| matches!(pair, Some((p, _)) if p == first)))
                .then(|| first.to_owned())
        })
    };
    let display = single_provider
        .as_deref()
        .and_then(|prefix| raw_model.strip_prefix(prefix)?.strip_prefix(':'))
        .unwrap_or(raw_model)
        .to_owned();
    let effort = profile.and_then(|p| {
        (p.reasoning != bob::types::ReasoningEffort::Off).then_some(p.reasoning.label())
    });
    Some((display, effort))
}

fn fit_left_path(path: &str, max_width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    if max_width == 0 || path.width() <= max_width {
        return path.to_owned();
    }
    if max_width == 1 {
        return "…".to_owned();
    }
    let budget = max_width - 1;
    let mut width = 0usize;
    let mut start = path.len();
    for (idx, ch) in path.char_indices().rev() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + w > budget {
            break;
        }
        width += w;
        start = idx;
    }
    let tail = &path[start..];
    if let Some(slash) = tail.find(['/', '\\']) {
        if slash + 1 < tail.len() && tail[slash..].width() >= budget / 2 {
            return format!("…{}", &tail[slash..]);
        }
    }
    format!("…{tail}")
}
