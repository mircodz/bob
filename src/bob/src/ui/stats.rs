use super::{
    style::{bold, inset, safe, text, Palette},
    tool_render, Hit, HitAction,
};
use anyhow::{bail, Result};
use bob_kernel::{ModelStats, ProjectStats, SessionStats, Stats, ToolStats};
use bob_ui::widgets::{fit_text, SelectList};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    #[default]
    Overview,
    Models,
    Tools,
    Projects,
    Sessions,
}

impl Tab {
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Models,
        Self::Tools,
        Self::Projects,
        Self::Sessions,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Models => "Models",
            Self::Tools => "Tools",
            Self::Projects => "Projects",
            Self::Sessions => "Sessions",
        }
    }

    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    fn previous(self) -> Self {
        let index = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Range {
    #[default]
    AllTime,
    Days7,
    Days30,
}

impl Range {
    pub fn parse(arg: &str) -> Result<Self> {
        match arg.trim() {
            "" | "all" => Ok(Self::AllTime),
            "7d" | "7" => Ok(Self::Days7),
            "30d" | "30" => Ok(Self::Days30),
            _ => bail!("Usage: /stats [7d|30d|all]"),
        }
    }

    pub fn days(self) -> Option<u32> {
        match self {
            Self::AllTime => None,
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::AllTime => 0,
            Self::Days7 => 1,
            Self::Days30 => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AllTime => "All time",
            Self::Days7 => "Last 7 days",
            Self::Days30 => "Last 30 days",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::AllTime => Self::Days7,
            Self::Days7 => Self::Days30,
            Self::Days30 => Self::AllTime,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Recent,
    Requests,
    Tokens,
    Prompts,
}

impl Sort {
    fn cycle(self) -> Self {
        match self {
            Self::Recent => Self::Requests,
            Self::Requests => Self::Tokens,
            Self::Tokens => Self::Prompts,
            Self::Prompts => Self::Recent,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Recent => "last active",
            Self::Requests => "requests",
            Self::Tokens => "tokens",
            Self::Prompts => "prompts",
        }
    }
}

#[derive(Default)]
pub(super) struct StatsView {
    pub tab: Tab,
    pub range: Range,
    cache: [Option<Stats>; 3],
    pub loading: Option<Range>,
    pub error: Option<String>,
    models: SelectList,
    tools: SelectList,
    projects: SelectList,
    sessions: SelectList,
    query: String,
    project_filter: Option<String>,
    filtering: bool,
    sort: Sort,
    revision: u64,
}

pub(super) enum StatsOutcome {
    Stay,
    Close,
    Reload(Range),
}

impl StatsView {
    pub fn new(range: Range) -> Self {
        Self {
            range,
            loading: Some(range),
            revision: 1,
            ..Self::default()
        }
    }

    pub fn visual_revision(&self) -> (u64, u64) {
        (self.revision, bob_ui::theme::generation())
    }

    pub fn is_filtering(&self) -> bool {
        self.tab == Tab::Sessions && self.filtering
    }

    pub fn accept(&mut self, range: Range, result: std::result::Result<Stats, String>) {
        if self.loading == Some(range) {
            self.loading = None;
        }
        match result {
            Ok(stats) => {
                self.error = None;
                self.cache[range.index()] = Some(stats);
            }
            Err(error) => {
                if range == self.range {
                    self.error = Some(error);
                }
            }
        }
        self.revision += 1;
    }

    pub fn current(&self) -> Option<&Stats> {
        self.cache[self.range.index()].as_ref()
    }

    pub fn paste(&mut self, pasted: &str) {
        if !self.is_filtering() {
            return;
        }
        let clean: String = safe(pasted)
            .chars()
            .filter(|ch| !matches!(ch, '\n' | '\r'))
            .take(128usize.saturating_sub(self.query.chars().count()))
            .collect();
        if !clean.is_empty() {
            self.query.push_str(&clean);
            self.sessions.selected = 0;
            self.revision += 1;
        }
    }

    pub fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.filtering = false;
            self.revision += 1;
        }
    }

    pub fn cycle_range(&mut self) -> Option<Range> {
        self.range = self.range.cycle();
        self.error = None;
        self.revision += 1;
        if self.cache[self.range.index()].is_none() {
            self.loading = Some(self.range);
            Some(self.range)
        } else {
            None
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> StatsOutcome {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.is_filtering() {
            match key.code {
                KeyCode::Esc => {
                    self.filtering = false;
                    self.revision += 1;
                }
                KeyCode::Enter | KeyCode::Down | KeyCode::Up => {
                    self.filtering = false;
                    self.revision += 1;
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    self.sessions.selected = 0;
                    self.revision += 1;
                }
                KeyCode::Char('u' | 'U') if control => {
                    self.query.clear();
                    self.sessions.selected = 0;
                    self.revision += 1;
                }
                KeyCode::Char(ch)
                    if !control
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && self.query.chars().count() < 128 =>
                {
                    self.query.push(ch);
                    self.sessions.selected = 0;
                    self.revision += 1;
                }
                _ => {}
            }
            return StatsOutcome::Stay;
        }

        let len = self.active_len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return StatsOutcome::Close,
            KeyCode::Left | KeyCode::BackTab | KeyCode::Char('h') => {
                self.set_tab(self.tab.previous());
            }
            KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                self.set_tab(self.tab.next());
            }
            KeyCode::Char('1') => self.set_tab(Tab::Overview),
            KeyCode::Char('2') => self.set_tab(Tab::Models),
            KeyCode::Char('3') => self.set_tab(Tab::Tools),
            KeyCode::Char('4') => self.set_tab(Tab::Projects),
            KeyCode::Char('5') => self.set_tab(Tab::Sessions),
            KeyCode::Char('r') if !control => {
                if let Some(range) = self.cycle_range() {
                    return StatsOutcome::Reload(range);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(list) = self.active_list_mut() {
                    list.up();
                    self.revision += 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(list) = self.active_list_mut() {
                    list.down(len);
                    self.revision += 1;
                }
            }
            KeyCode::PageUp => {
                if let Some(list) = self.active_list_mut() {
                    list.page_up(10);
                    self.revision += 1;
                }
            }
            KeyCode::PageDown => {
                if let Some(list) = self.active_list_mut() {
                    list.page_down(10, len);
                    self.revision += 1;
                }
            }
            KeyCode::Home => {
                if let Some(list) = self.active_list_mut() {
                    list.selected = 0;
                    self.revision += 1;
                }
            }
            KeyCode::End => {
                if let Some(list) = self.active_list_mut() {
                    list.selected = len.saturating_sub(1);
                    self.revision += 1;
                }
            }
            KeyCode::Enter if self.tab == Tab::Projects => {
                self.jump_to_selected_project();
            }
            KeyCode::Char('/') if self.tab == Tab::Sessions => {
                self.filtering = true;
                self.revision += 1;
            }
            KeyCode::Char('s') if self.tab == Tab::Sessions && !control => {
                self.sort = self.sort.cycle();
                self.sessions.selected = 0;
                self.revision += 1;
            }
            KeyCode::Char('c')
                if self.tab == Tab::Sessions
                    && !control
                    && (!self.query.is_empty() || self.project_filter.is_some()) =>
            {
                self.query.clear();
                self.project_filter = None;
                self.sessions.selected = 0;
                self.revision += 1;
            }
            _ => {}
        }
        StatsOutcome::Stay
    }

    pub fn mouse(&mut self, mouse: MouseEvent, action: Option<HitAction>) -> Option<Range> {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => match action {
                Some(HitAction::StatsTab(tab)) => self.set_tab(tab),
                Some(HitAction::StatsRange) => return self.cycle_range(),
                Some(HitAction::StatsFilter) if self.tab == Tab::Sessions => {
                    self.filtering = true;
                    self.revision += 1;
                }
                Some(HitAction::StatsRow(index)) => {
                    let same = self
                        .active_list_mut()
                        .map(|list| {
                            let same = list.selected == index;
                            list.selected = index;
                            same
                        })
                        .unwrap_or(false);
                    self.filtering = false;
                    self.revision += 1;
                    if same && self.tab == Tab::Projects {
                        self.jump_to_selected_project();
                    }
                }
                _ => {
                    if self.filtering {
                        self.filtering = false;
                        self.revision += 1;
                    }
                }
            },
            MouseEventKind::ScrollUp => {
                if let Some(list) = self.active_list_mut() {
                    list.page_up(3);
                    self.revision += 1;
                }
            }
            MouseEventKind::ScrollDown => {
                let len = self.active_len();
                if let Some(list) = self.active_list_mut() {
                    list.page_down(3, len);
                    self.revision += 1;
                }
            }
            _ => {}
        }
        None
    }

    fn jump_to_selected_project(&mut self) {
        let Some(stats) = self.current() else {
            return;
        };
        let Some(project) = stats.projects.get(self.projects.selected) else {
            return;
        };
        self.project_filter = Some(project.workspace.clone());
        self.sessions.selected = 0;
        self.tab = Tab::Sessions;
        self.filtering = false;
        self.revision += 1;
    }

    fn active_list_mut(&mut self) -> Option<&mut SelectList> {
        match self.tab {
            Tab::Overview => None,
            Tab::Models => Some(&mut self.models),
            Tab::Tools => Some(&mut self.tools),
            Tab::Projects => Some(&mut self.projects),
            Tab::Sessions => Some(&mut self.sessions),
        }
    }

    fn active_len(&self) -> usize {
        let Some(stats) = self.current() else {
            return 0;
        };
        match self.tab {
            Tab::Overview => 0,
            Tab::Models => stats.models.len(),
            Tab::Tools => grouped_tools(&stats.tools).len(),
            Tab::Projects => stats.projects.len(),
            Tab::Sessions => filtered_sessions(
                stats,
                &self.query,
                self.project_filter.as_deref(),
                self.sort,
            )
            .len(),
        }
    }
}

pub(super) fn draw(frame: &mut Frame, view: &mut StatsView, area: Rect, hits: &mut Vec<Hit>) {
    if area.width < 20 || area.height < 5 {
        let msg = fit_text("Stats (widen terminal · Esc back)", area.width as usize);
        frame.render_widget(Paragraph::new(msg).style(text().fg(Palette::DIM())), area);
        return;
    }
    let pad = if area.width >= 48 { 2 } else { 1 };
    let inner = inset(area, pad);
    let width = inner.width as usize;

    draw_header(frame, view, row(inner, 0), hits);
    frame.render_widget(
        Paragraph::new("─".repeat(width)).style(Style::default().fg(Palette::RULE())),
        row(inner, 1),
    );

    let footer_rule_y = inner.bottom().saturating_sub(2);
    let footer_hint_y = inner.bottom().saturating_sub(1);
    if inner.height >= 6 {
        frame.render_widget(
            Paragraph::new("─".repeat(width)).style(Style::default().fg(Palette::RULE())),
            Rect::new(inner.x, footer_rule_y, inner.width, 1),
        );
    }
    let hints = match view.tab {
        Tab::Overview => "←/→ tabs   r range   Esc back to the conversation",
        Tab::Models | Tab::Tools => {
            "←/→ tabs   ↑/↓ scroll   r range   Esc back to the conversation"
        }
        Tab::Projects => "←/→ tabs   ↑/↓ select   Enter sessions   r range   Esc back",
        Tab::Sessions if view.filtering => "Type to filter   Enter apply   Ctrl+U clear   Esc done",
        Tab::Sessions => "←/→ tabs   ↑/↓ select   / filter   s sort   c clear   r range   Esc back",
    };
    frame.render_widget(
        Paragraph::new(fit_text(hints, width)).style(Style::default().fg(Palette::FAINT())),
        Rect::new(inner.x, footer_hint_y, inner.width, 1),
    );

    let body_top = inner.y.saturating_add(3).min(footer_rule_y);
    let body_height = footer_rule_y.saturating_sub(body_top);
    let body = Rect::new(inner.x, body_top, inner.width, body_height);
    if body.height == 0 {
        return;
    }

    if let Some(error) = &view.error {
        let lines = vec![
            Line::styled(
                fit_text(&safe(error), width),
                Style::default().fg(Palette::ERROR()),
            ),
            Line::default(),
            Line::styled(
                "Press r to retry another range or Esc to return.",
                Style::default().fg(Palette::DIM()),
            ),
        ];
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }

    let Some(stats) = view.cache[view.range.index()].clone() else {
        let label = format!("Loading {} statistics…", view.range.label().to_lowercase());
        frame.render_widget(
            Paragraph::new(fit_text(&label, width)).style(Style::default().fg(Palette::DIM())),
            body,
        );
        return;
    };

    match view.tab {
        Tab::Overview => draw_overview(frame, &stats, view.range, body),
        Tab::Models => draw_models(frame, view, &stats, body, hits),
        Tab::Tools => draw_tools(frame, view, &stats, body, hits),
        Tab::Projects => draw_projects(frame, view, &stats, body, hits),
        Tab::Sessions => draw_sessions(frame, view, &stats, body, hits),
    }
}

fn draw_header(frame: &mut Frame, view: &StatsView, area: Rect, hits: &mut Vec<Hit>) {
    let mut spans = vec![
        Span::styled("Stats", bold().fg(Palette::ACCENT())),
        Span::raw("  "),
    ];
    let mut x = area.x + 7;
    for tab in Tab::ALL {
        let label = if view.tab == tab {
            format!("[{}]", tab.label())
        } else {
            format!(" {} ", tab.label())
        };
        let w = label.width() as u16;
        if x + w <= area.right() {
            hits.push(Hit {
                area: Rect::new(x, area.y, w, 1),
                action: HitAction::StatsTab(tab),
            });
        }
        let style = if view.tab == tab {
            bold().fg(Palette::ACCENT()).bg(Palette::SELECTED_BG())
        } else {
            text().fg(Palette::DIM())
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" "));
        x = x.saturating_add(w + 1);
    }

    let right_full = format!("{} · r: 7d / 30d / all", view.range.label());
    let right_short = format!("{} · r", view.range.label());
    let used = (x - area.x) as usize;
    let total = area.width as usize;
    let right = if used + 2 + right_full.width() <= total {
        Some(right_full)
    } else if used + 2 + right_short.width() <= total {
        Some(right_short)
    } else {
        None
    };
    if let Some(right) = right {
        let rw = right.width();
        let pad = total.saturating_sub(used + rw);
        spans.push(Span::raw(" ".repeat(pad)));
        let rx = area.right().saturating_sub(rw as u16);
        hits.push(Hit {
            area: Rect::new(rx, area.y, rw as u16, 1),
            action: HitAction::StatsRange,
        });
        let (head, tail) = right.split_once(" · ").unwrap_or((&right, ""));
        spans.push(Span::styled(head.to_owned(), bold().fg(Palette::ACCENT())));
        if !tail.is_empty() {
            spans.push(Span::styled(
                format!(" · {tail}"),
                Style::default().fg(Palette::FAINT()),
            ));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_overview(frame: &mut Frame, stats: &Stats, range: Range, area: Rect) {
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    let faint = Style::default().fg(Palette::FAINT());
    let accent = Style::default().fg(Palette::ACCENT());

    let mut lines: Vec<Line<'static>> = Vec::new();
    let metrics = [
        (
            commas(stats.sessions),
            plural(stats.sessions, "session", "sessions"),
        ),
        (
            commas(stats.prompts),
            plural(stats.prompts, "prompt", "prompts"),
        ),
        (
            commas(stats.requests),
            plural(stats.requests, "model request", "model requests"),
        ),
        (
            compact_num(stats.tool_calls),
            plural(stats.tool_calls, "tool call", "tool calls"),
        ),
        (
            commas(stats.agents),
            plural(stats.agents, "agent", "agents"),
        ),
    ];
    let mut summary = vec![Span::raw(" ")];
    for (idx, (val, label)) in metrics.into_iter().enumerate() {
        if idx > 0 {
            summary.push(Span::raw("    "));
        }
        summary.push(Span::styled(val, bold()));
        summary.push(Span::styled(format!(" {label}"), dim));
    }
    lines.push(Line::from(summary));
    lines.push(Line::default());

    let grid = build_activity_grid(stats, range, width);
    let facts = build_quick_facts(stats, range);
    if width >= 82 {
        let left_w = 42usize;
        let right_w = width.saturating_sub(left_w + 2);
        let rows = grid.len().max(facts.len() + 1);
        for i in 0..rows {
            let mut spans = if let Some((line, lw)) = grid.get(i) {
                let mut s = line.spans.clone();
                if *lw < left_w {
                    s.push(Span::raw(" ".repeat(left_w - lw)));
                }
                s
            } else {
                vec![Span::raw(" ".repeat(left_w))]
            };
            spans.push(Span::raw("  "));
            if i > 0 {
                if let Some((label, value)) = facts.get(i - 1) {
                    spans.push(Span::styled(format!("{label:<12}"), dim));
                    spans.push(Span::styled(
                        fit_text(value, right_w.saturating_sub(12)),
                        text(),
                    ));
                }
            }
            lines.push(Line::from(spans));
        }
    } else {
        for (line, _) in grid {
            lines.push(line);
        }
        lines.push(Line::default());
        for (label, value) in facts {
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(format!("{label:<12}"), dim),
                Span::styled(fit_text(&value, width.saturating_sub(13)), text()),
            ]));
        }
    }

    lines.push(Line::default());
    let total_in = total_input(&stats.usage);
    let cache_pct = if total_in == 0 {
        0.0
    } else {
        stats.usage.cache_read_input_tokens as f64 * 100.0 / total_in as f64
    };
    lines.push(Line::from(vec![
        Span::styled(" Tokens    ", dim),
        Span::styled(compact_num(total_in), bold()),
        Span::styled(" in · ", dim),
        Span::styled(compact_num(stats.usage.output_tokens), bold()),
        Span::styled(" out · ", dim),
        Span::styled(commas(stats.compactions), bold()),
        Span::styled(
            format!(
                " {}",
                plural(stats.compactions, "compaction", "compactions")
            ),
            dim,
        ),
    ]));
    let bar_w = width.saturating_sub(32).clamp(10, 50);
    let filled = if total_in == 0 {
        0
    } else {
        ((cache_pct / 100.0) * bar_w as f64).round() as usize
    }
    .min(bar_w);
    lines.push(Line::from(vec![
        Span::raw("           "),
        Span::styled("█".repeat(filled), Style::default().fg(Palette::OK())),
        Span::styled("░".repeat(bar_w - filled), faint),
        Span::styled(format!("  {cache_pct:.1}% from cache"), dim),
    ]));

    lines.push(Line::default());
    let (hour_spans, axis) = build_hours_sparkline(stats, range);
    let mut hour_line = vec![Span::styled(" Hours     ", dim)];
    hour_line.extend(hour_spans);
    lines.push(Line::from(hour_line));
    lines.push(Line::from(vec![
        Span::raw("           "),
        Span::styled(axis, faint),
    ]));

    if range != Range::AllTime {
        if let Some(since) = stats.timed_since {
            let start = stats.today - i64::from(range.days().unwrap_or(1)) + 1;
            if since > start {
                lines.push(Line::default());
                lines.push(Line::styled(
                    format!(
                        " Timed request history began {}; older work appears under All time.",
                        short_date(since)
                    ),
                    faint,
                ));
            }
        } else if stats.requests == 0 {
            lines.push(Line::default());
            lines.push(Line::styled(
                " No timed requests recorded in this range yet; switch to All time with r.",
                accent,
            ));
        }
    }

    lines.truncate(area.height as usize);
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_models(
    frame: &mut Frame,
    view: &mut StatsView,
    stats: &Stats,
    area: Rect,
    hits: &mut Vec<Hit>,
) {
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    if stats.models.is_empty() {
        frame.render_widget(
            Paragraph::new(" No model requests recorded in this range.").style(dim),
            area,
        );
        return;
    }
    let total_req: u64 = stats.models.iter().map(|m| m.requests).sum();
    let model_col = width.saturating_sub(54).clamp(16, 40);
    let header = format!(
        "   {:<model_col$} {:>9} {:>7} {:>8} {:>7} {:>8} {:>7}",
        "Model", "Requests", "Share", "Input", "Cached", "Output", "Failed"
    );
    frame.render_widget(
        Paragraph::new(fit_text(&header, width)).style(
            Style::default()
                .fg(Palette::HEADING())
                .add_modifier(Modifier::BOLD),
        ),
        row(area, 0),
    );

    let list_h = area.height.saturating_sub(3) as usize;
    view.models.clamp(stats.models.len());
    let window = view.models.window(stats.models.len(), list_h.max(1));
    for (row_offset, idx) in window.enumerate() {
        let y = area.y + 1 + row_offset as u16;
        if y >= area.bottom().saturating_sub(2) {
            break;
        }
        let item: &ModelStats = &stats.models[idx];
        let selected = view.models.selected == idx;
        let row_rect = Rect::new(area.x, y, area.width, 1);
        hits.push(Hit {
            area: row_rect,
            action: HitAction::StatsRow(idx),
        });
        let bg = if selected {
            Palette::SELECTED_BG()
        } else {
            Palette::BG()
        };
        let total_in = total_input(&item.usage);
        let cached = pct_col(item.usage.cache_read_input_tokens, total_in);
        let share = pct_col(item.requests, total_req);
        let marker = if selected { " › " } else { "   " };
        let name = fit_text(&safe(&item.model), model_col);
        let name_pad = " ".repeat(model_col.saturating_sub(name.width()));
        let spans = vec![
            Span::styled(
                marker,
                Style::default()
                    .fg(Palette::ACCENT())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{name}{name_pad}"),
                if selected {
                    bold().bg(bg)
                } else {
                    text().bg(bg)
                },
            ),
            Span::styled(format!(" {:>9}", commas(item.requests)), text().bg(bg)),
            Span::styled(format!(" {share:>7}"), dim.bg(bg)),
            Span::styled(format!(" {:>8}", compact_num(total_in)), text().bg(bg)),
            Span::styled(format!(" {cached:>7}"), dim.bg(bg)),
            Span::styled(
                format!(" {:>8}", compact_num(item.usage.output_tokens)),
                text().bg(bg),
            ),
            Span::styled(
                format!(" {:>7}", commas(item.failed)),
                Style::default()
                    .fg(if item.failed > 0 {
                        Palette::ERROR()
                    } else {
                        Palette::DIM()
                    })
                    .bg(bg),
            ),
        ];
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            row_rect,
        );
    }

    if area.height >= 3 {
        let footer_y = area.bottom().saturating_sub(1);
        let line = Line::from(vec![
            Span::styled("   Agents    ", dim),
            Span::styled(commas(stats.agents), bold()),
            Span::styled(" launched", dim),
        ]);
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(area.x, footer_y, area.width, 1),
        );
    }
}

include!("stats_tabs.rs");
