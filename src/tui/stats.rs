use super::{
    style::{bold, inset, safe, text, Palette},
    tool_render, Hit, HitAction,
};
use anyhow::{bail, Result};
use bob::kernel::{ModelStats, ProjectStats, Stats, ToolStats};
use bob::ui::widgets::{fit_text, SelectList};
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
}

impl Tab {
    pub const ALL: [Self; 4] = [Self::Overview, Self::Models, Self::Tools, Self::Projects];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Models => "Models",
            Self::Tools => "Tools",
            Self::Projects => "Projects",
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
    Days90,
}

impl Range {
    pub const ALL: [Self; 4] = [Self::Days7, Self::Days30, Self::Days90, Self::AllTime];

    pub fn parse(arg: &str) -> Result<Self> {
        match arg.trim() {
            "" | "all" => Ok(Self::AllTime),
            "7d" | "7" => Ok(Self::Days7),
            "30d" | "30" => Ok(Self::Days30),
            "90d" | "90" => Ok(Self::Days90),
            _ => bail!("Usage: /stats [7d|30d|90d|all]"),
        }
    }

    pub fn days(self) -> Option<u32> {
        match self {
            Self::AllTime => None,
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::Days90 => Some(90),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::AllTime => 0,
            Self::Days7 => 1,
            Self::Days30 => 2,
            Self::Days90 => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AllTime => "All time",
            Self::Days7 => "Last 7 days",
            Self::Days30 => "Last 30 days",
            Self::Days90 => "Last 90 days",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::AllTime => "All",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::AllTime => Self::Days7,
            Self::Days7 => Self::Days30,
            Self::Days30 => Self::Days90,
            Self::Days90 => Self::AllTime,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum TrendMetric {
    #[default]
    Requests,
    Tokens,
}

impl TrendMetric {
    fn toggle(self) -> Self {
        match self {
            Self::Requests => Self::Tokens,
            Self::Tokens => Self::Requests,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Tokens => "tokens",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum ModelSort {
    #[default]
    Requests,
    Tokens,
    Latency,
    Speed,
}

impl ModelSort {
    fn next(self) -> Self {
        match self {
            Self::Requests => Self::Tokens,
            Self::Tokens => Self::Latency,
            Self::Latency => Self::Speed,
            Self::Speed => Self::Requests,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Tokens => "tokens",
            Self::Latency => "avg latency",
            Self::Speed => "speed",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum ToolSort {
    #[default]
    Calls,
    AvgTime,
    TotalTime,
    Failures,
}

impl ToolSort {
    fn next(self) -> Self {
        match self {
            Self::Calls => Self::AvgTime,
            Self::AvgTime => Self::TotalTime,
            Self::TotalTime => Self::Failures,
            Self::Failures => Self::Calls,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Calls => "calls",
            Self::AvgTime => "avg time",
            Self::TotalTime => "total time",
            Self::Failures => "failures",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum ProjectSort {
    #[default]
    Requests,
    Tokens,
    Recent,
    AvgReq,
}

impl ProjectSort {
    fn next(self) -> Self {
        match self {
            Self::Requests => Self::Tokens,
            Self::Tokens => Self::Recent,
            Self::Recent => Self::AvgReq,
            Self::AvgReq => Self::Requests,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Tokens => "tokens",
            Self::Recent => "recent",
            Self::AvgReq => "avg req",
        }
    }
}

#[derive(Default)]
pub(super) struct StatsView {
    pub tab: Tab,
    pub range: Range,
    cache: [Option<Stats>; 4],
    pub loading: Option<Range>,
    pub error: Option<String>,
    overview_scroll: usize,
    overview_max_scroll: usize,
    trend_metric: TrendMetric,
    model_sort: ModelSort,
    tool_sort: ToolSort,
    project_sort: ProjectSort,
    models: SelectList,
    tools: SelectList,
    projects: SelectList,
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
        (self.revision, bob::ui::theme::generation())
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

    pub fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.revision += 1;
        }
    }

    pub fn set_range(&mut self, range: Range) -> Option<Range> {
        if self.range == range {
            return None;
        }
        self.range = range;
        self.overview_scroll = 0;
        self.error = None;
        self.revision += 1;
        if self.cache[self.range.index()].is_none() {
            self.loading = Some(self.range);
            Some(self.range)
        } else {
            None
        }
    }

    pub fn cycle_range(&mut self) -> Option<Range> {
        self.set_range(self.range.cycle())
    }

    fn cycle_sort(&mut self) {
        match self.tab {
            Tab::Overview => {}
            Tab::Models => {
                self.model_sort = self.model_sort.next();
                self.models.selected = 0;
                self.models.scroll = 0;
                self.revision += 1;
            }
            Tab::Tools => {
                self.tool_sort = self.tool_sort.next();
                self.tools.selected = 0;
                self.tools.scroll = 0;
                self.revision += 1;
            }
            Tab::Projects => {
                self.project_sort = self.project_sort.next();
                self.projects.selected = 0;
                self.projects.scroll = 0;
                self.revision += 1;
            }
        }
    }

    fn sort_label(&self) -> &'static str {
        match self.tab {
            Tab::Overview => "",
            Tab::Models => self.model_sort.label(),
            Tab::Tools => self.tool_sort.label(),
            Tab::Projects => self.project_sort.label(),
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> StatsOutcome {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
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
            KeyCode::Char('r') if !control => {
                if let Some(range) = self.cycle_range() {
                    return StatsOutcome::Reload(range);
                }
            }
            KeyCode::Char('m') if !control && self.tab == Tab::Overview => {
                self.trend_metric = self.trend_metric.toggle();
                self.revision += 1;
            }
            KeyCode::Char('s') if !control && self.tab != Tab::Overview => {
                self.cycle_sort();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.tab == Tab::Overview {
                    if self.overview_scroll > 0 {
                        self.overview_scroll -= 1;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.up();
                    self.revision += 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.tab == Tab::Overview {
                    if self.overview_scroll < self.overview_max_scroll {
                        self.overview_scroll += 1;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.down(len);
                    self.revision += 1;
                }
            }
            KeyCode::PageUp => {
                if self.tab == Tab::Overview {
                    let next = self.overview_scroll.saturating_sub(6);
                    if next != self.overview_scroll {
                        self.overview_scroll = next;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.page_up(10);
                    self.revision += 1;
                }
            }
            KeyCode::PageDown => {
                if self.tab == Tab::Overview {
                    let next = (self.overview_scroll + 6).min(self.overview_max_scroll);
                    if next != self.overview_scroll {
                        self.overview_scroll = next;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.page_down(10, len);
                    self.revision += 1;
                }
            }
            KeyCode::Home => {
                if self.tab == Tab::Overview {
                    if self.overview_scroll != 0 {
                        self.overview_scroll = 0;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.selected = 0;
                    self.revision += 1;
                }
            }
            KeyCode::End => {
                if self.tab == Tab::Overview {
                    if self.overview_scroll != self.overview_max_scroll {
                        self.overview_scroll = self.overview_max_scroll;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.selected = len.saturating_sub(1);
                    self.revision += 1;
                }
            }
            _ => {}
        }
        StatsOutcome::Stay
    }

    pub fn mouse(&mut self, mouse: MouseEvent, action: Option<HitAction>) -> Option<Range> {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => match action {
                Some(HitAction::StatsTab(tab)) => self.set_tab(tab),
                Some(HitAction::StatsRange(range)) => return self.set_range(range),
                Some(HitAction::StatsRow(index)) => {
                    if let Some(list) = self.active_list_mut() {
                        list.selected = index;
                    }
                    self.revision += 1;
                }
                _ => {}
            },
            MouseEventKind::ScrollUp => {
                if self.tab == Tab::Overview {
                    let next = self.overview_scroll.saturating_sub(3);
                    if next != self.overview_scroll {
                        self.overview_scroll = next;
                        self.revision += 1;
                    }
                } else if let Some(list) = self.active_list_mut() {
                    list.page_up(3);
                    self.revision += 1;
                }
            }
            MouseEventKind::ScrollDown => {
                if self.tab == Tab::Overview {
                    let next = (self.overview_scroll + 3).min(self.overview_max_scroll);
                    if next != self.overview_scroll {
                        self.overview_scroll = next;
                        self.revision += 1;
                    }
                } else {
                    let len = self.active_len();
                    if let Some(list) = self.active_list_mut() {
                        list.page_down(3, len);
                        self.revision += 1;
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn active_list_mut(&mut self) -> Option<&mut SelectList> {
        match self.tab {
            Tab::Overview => None,
            Tab::Models => Some(&mut self.models),
            Tab::Tools => Some(&mut self.tools),
            Tab::Projects => Some(&mut self.projects),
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
        Tab::Overview => format!(
            "←/→ tabs   ↑/↓ scroll   m trend ({})   r range   Esc back",
            view.trend_metric.label()
        ),
        Tab::Models | Tab::Tools | Tab::Projects => format!(
            "←/→ tabs   ↑/↓ select   s sort ({})   r range   Esc back",
            view.sort_label()
        ),
    };
    frame.render_widget(
        Paragraph::new(fit_text(&hints, width)).style(Style::default().fg(Palette::FAINT())),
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
        Tab::Overview => draw_overview(frame, view, &stats, body),
        Tab::Models => draw_models(frame, view, &stats, body, hits),
        Tab::Tools => draw_tools(frame, view, &stats, body, hits),
        Tab::Projects => draw_projects(frame, view, &stats, body, hits),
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

    let used = (x - area.x) as usize;
    let total = area.width as usize;

    // Clickable 4-pill range selector (`7d  30d  90d  All`) when space permits,
    // falling back to a single clickable pill on compact terminals.
    let pills: Vec<(Range, String)> = Range::ALL
        .into_iter()
        .map(|r| {
            let label = if view.range == r {
                format!("[{}]", r.short_label())
            } else {
                format!(" {} ", r.short_label())
            };
            (r, label)
        })
        .collect();
    let pills_width: usize = pills.iter().map(|(_, s)| s.width()).sum::<usize>() + pills.len() - 1;

    if used + 2 + pills_width <= total {
        let pad = total - used - pills_width;
        spans.push(Span::raw(" ".repeat(pad)));
        let mut rx = area.right().saturating_sub(pills_width as u16);
        for (i, (range, label)) in pills.into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
                rx = rx.saturating_add(1);
            }
            let w = label.width() as u16;
            hits.push(Hit {
                area: Rect::new(rx, area.y, w, 1),
                action: HitAction::StatsRange(range),
            });
            let style = if view.range == range {
                bold().fg(Palette::ACCENT()).bg(Palette::SELECTED_BG())
            } else {
                Style::default().fg(Palette::DIM())
            };
            spans.push(Span::styled(label, style));
            rx = rx.saturating_add(w);
        }
    } else {
        let compact = format!("[{}]", view.range.short_label());
        let cw = compact.width();
        if used + 2 + cw <= total {
            let pad = total - used - cw;
            spans.push(Span::raw(" ".repeat(pad)));
            let rx = area.right().saturating_sub(cw as u16);
            hits.push(Hit {
                area: Rect::new(rx, area.y, cw as u16, 1),
                action: HitAction::StatsRange(view.range.cycle()),
            });
            spans.push(Span::styled(compact, bold().fg(Palette::ACCENT())));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_overview(frame: &mut Frame, view: &mut StatsView, stats: &Stats, area: Rect) {
    let range = view.range;
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    let faint = Style::default().fg(Palette::FAINT());
    let accent = Style::default().fg(Palette::ACCENT());

    let total_failed_models: u64 = stats.models.iter().map(|m| m.failed).sum();
    let total_failed_tools: u64 = stats.tools.iter().map(|t| t.failed).sum();
    let model_attempts = stats.requests.saturating_add(total_failed_models);

    let mut lines: Vec<Line<'static>> = Vec::new();

    // Row 1: Volume & reliability KPI strip (compact labels on narrow terminals so nothing clips)
    let compact_kpi = width < 104;
    let sep = if compact_kpi { " · " } else { "   " };
    let mut kpi1 = vec![
        Span::raw(" "),
        Span::styled(commas(stats.sessions), bold()),
        Span::styled(
            if compact_kpi {
                " sess".to_owned()
            } else {
                format!(" {}", plural(stats.sessions, "session", "sessions"))
            },
            dim,
        ),
        Span::styled(sep, faint),
        Span::styled(commas(stats.prompts), bold()),
        Span::styled(
            format!(" {}", plural(stats.prompts, "prompt", "prompts")),
            dim,
        ),
        Span::styled(sep, faint),
        Span::styled(commas(stats.requests), bold()),
        Span::styled(
            if compact_kpi {
                " req".to_owned()
            } else {
                format!(
                    " {}",
                    plural(stats.requests, "model request", "model requests")
                )
            },
            dim,
        ),
    ];
    if total_failed_models > 0 && model_attempts > 0 {
        let pct = total_failed_models as f64 * 100.0 / model_attempts as f64;
        let label = if compact_kpi {
            format!(" ({pct:.1}%)")
        } else {
            format!(" ({pct:.1}% fail)")
        };
        kpi1.push(Span::styled(
            label,
            Style::default().fg(fail_rate_color(pct)),
        ));
    }
    kpi1.extend([
        Span::styled(sep, faint),
        Span::styled(compact_num(stats.tool_calls), bold()),
        Span::styled(
            if compact_kpi {
                " tools".to_owned()
            } else {
                format!(" {}", plural(stats.tool_calls, "tool call", "tool calls"))
            },
            dim,
        ),
    ]);
    if total_failed_tools > 0 && stats.tool_calls > 0 {
        let pct = total_failed_tools as f64 * 100.0 / stats.tool_calls as f64;
        let label = if compact_kpi {
            format!(" ({pct:.1}%)")
        } else {
            format!(" ({pct:.1}% fail)")
        };
        kpi1.push(Span::styled(
            label,
            Style::default().fg(fail_rate_color(pct)),
        ));
    }
    kpi1.extend([
        Span::styled(sep, faint),
        Span::styled(commas(stats.agents), bold()),
        Span::styled(format!(" {}", plural(stats.agents, "agent", "agents")), dim),
    ]);
    lines.push(Line::from(kpi1));

    // Row 2: Latency & compaction strip (Desktop S1 parity)
    lines.push(Line::from(vec![
        Span::styled(" Latency   ", dim),
        Span::styled("avg req ", faint),
        Span::styled(format_opt_ms(stats.avg_request_ms), bold()),
        Span::styled(" · TTFT ", faint),
        Span::styled(format_opt_ms(stats.avg_first_output_ms), bold()),
        Span::styled(" · avg tool ", faint),
        Span::styled(
            format_opt_ms(stats.avg_tool_ms),
            Style::default()
                .fg(if stats.avg_tool_ms.unwrap_or(0) >= 1_500 {
                    Palette::WARN()
                } else {
                    Palette::TEXT()
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · ", faint),
        Span::styled(commas(stats.compactions), bold()),
        Span::styled(
            format!(
                " {}",
                plural(stats.compactions, "compaction", "compactions")
            ),
            dim,
        ),
    ]));
    lines.push(Line::default());

    // Activity grid + Quick facts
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

    // 4-segment Token Mix bar (Cache read / Cache write / Uncached / Output)
    lines.push(Line::default());
    let total_in = total_input(&stats.usage);
    let total_tokens = total_in.saturating_add(stats.usage.output_tokens);
    let cache_pct = if total_in == 0 {
        0.0
    } else {
        stats.usage.cache_read_input_tokens as f64 * 100.0 / total_in as f64
    };
    let cache_color = if total_in == 0 {
        Palette::DIM()
    } else if cache_pct >= 70.0 {
        Palette::OK()
    } else if cache_pct >= 30.0 {
        Palette::ACCENT()
    } else {
        Palette::WARN()
    };
    lines.push(Line::from(vec![
        Span::styled(" Tokens    ", dim),
        Span::styled(compact_num(total_tokens), bold()),
        Span::styled(" total · ", dim),
        Span::styled(compact_num(total_in), bold()),
        Span::styled(" in · ", dim),
        Span::styled(compact_num(stats.usage.output_tokens), bold()),
        Span::styled(" out · ", dim),
        Span::styled(
            format!("{cache_pct:.1}% from cache"),
            Style::default().fg(cache_color),
        ),
    ]));
    let bar_w = width.saturating_sub(14).clamp(16, 56);
    lines.push(build_token_mix_bar(&stats.usage, bar_w));
    lines.push(Line::from(vec![
        Span::raw("           "),
        Span::styled("■", Style::default().fg(Palette::OK())),
        Span::styled(
            format!(
                " read {}  ",
                compact_num(stats.usage.cache_read_input_tokens)
            ),
            dim,
        ),
        Span::styled("■", Style::default().fg(Palette::ACCENT())),
        Span::styled(
            format!(
                " write {}  ",
                compact_num(stats.usage.cache_creation_input_tokens)
            ),
            dim,
        ),
        Span::styled("■", Style::default().fg(Palette::WARN())),
        Span::styled(
            format!(" uncached {}  ", compact_num(stats.usage.input_tokens)),
            dim,
        ),
        Span::styled("■", faint),
        Span::styled(
            format!(" out {}", compact_num(stats.usage.output_tokens)),
            dim,
        ),
    ]));

    // Daily activity trend sparkline from stats.model_activity (toggleable requests/tokens with `m`)
    if let Some((trend_line, axis_line)) =
        build_daily_trend(stats, range, view.trend_metric, width.saturating_sub(14))
    {
        lines.push(Line::default());
        lines.push(trend_line);
        lines.push(axis_line);
    }

    // Time-of-day sparkline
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

    let visible_h = area.height as usize;
    view.overview_max_scroll = lines.len().saturating_sub(visible_h);
    view.overview_scroll = view.overview_scroll.min(view.overview_max_scroll);
    let start = view.overview_scroll;
    let end = (start + visible_h).min(lines.len());
    let mut visible: Vec<Line<'static>> = lines[start..end].to_vec();
    if end < lines.len() && !visible.is_empty() {
        let last = visible.len() - 1;
        visible[last] = Line::styled(
            format!(" ↓ {} more lines (↑/↓ to scroll)", lines.len() - end),
            faint,
        );
    }
    frame.render_widget(Paragraph::new(visible), area);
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
    let faint = Style::default().fg(Palette::FAINT());
    if stats.models.is_empty() {
        frame.render_widget(
            Paragraph::new(" No model requests recorded in this range.").style(dim),
            area,
        );
        return;
    }

    let mut models = stats.models.clone();
    sort_models(&mut models, view.model_sort);

    let single_provider = single_provider_prefix(&models);
    let total_req: u64 = models.iter().map(|m| m.requests).sum();

    let wide = width >= 104;
    let medium = width >= 78;
    let fixed_cols = if wide {
        66usize
    } else if medium {
        57
    } else {
        41
    };
    let model_col = width.saturating_sub(fixed_cols).clamp(14, 38);
    let header = if wide {
        format!(
            "   {:<model_col$} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8} {:>6}",
            "Model", "Requests", "TTFT", "Avg", "P95", "Speed", "Cache", "Tokens", "Fail"
        )
    } else if medium {
        format!(
            "   {:<model_col$} {:>8} {:>7} {:>7} {:>7} {:>7} {:>8} {:>6}",
            "Model", "Requests", "TTFT", "Avg", "Speed", "Cache", "Tokens", "Fail"
        )
    } else {
        format!(
            "   {:<model_col$} {:>7} {:>7} {:>7} {:>8} {:>6}",
            "Model", "Req", "Avg", "Cache", "Tokens", "Fail"
        )
    };
    frame.render_widget(
        Paragraph::new(fit_text(&header, width)).style(
            Style::default()
                .fg(Palette::HEADING())
                .add_modifier(Modifier::BOLD),
        ),
        row(area, 0),
    );

    let footer_rows: u16 = if area.height >= 6 {
        3
    } else if area.height >= 4 {
        2
    } else {
        0
    };
    let list_h = area.height.saturating_sub(1 + footer_rows) as usize;
    view.models.clamp(models.len());
    let window = view.models.window(models.len(), list_h.max(1));
    let list_bottom = area.bottom().saturating_sub(footer_rows);

    for (row_offset, idx) in window.enumerate() {
        let y = area.y + 1 + row_offset as u16;
        if y >= list_bottom {
            break;
        }
        let item: &ModelStats = &models[idx];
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
        let total_tok = total_in.saturating_add(item.usage.output_tokens);
        let cached = if total_in > 0 {
            pct_col(item.usage.cache_read_input_tokens, total_in)
        } else {
            "—".into()
        };
        let attempts = item.requests.saturating_add(item.failed);
        let fail_pct = if attempts > 0 {
            item.failed as f64 * 100.0 / attempts as f64
        } else {
            0.0
        };
        let fail_str = if item.failed == 0 {
            "0.0%".into()
        } else {
            format!("{fail_pct:.1}%")
        };
        let fail_color = if item.failed == 0 {
            Palette::FAINT()
        } else {
            fail_rate_color(fail_pct)
        };
        let cache_color = if total_in > 0 {
            Palette::OK()
        } else {
            Palette::DIM()
        };
        let label = display_model_name(&item.model, single_provider);
        let name = fit_text(&safe(label), model_col);
        let name_pad = " ".repeat(model_col.saturating_sub(name.width()));
        let marker = if selected { " › " } else { "   " };
        let speed = format_speed(item.output_tokens_per_sec);

        let mut spans = vec![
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
        ];
        if wide {
            spans.extend([
                Span::styled(format!(" {:>8}", commas(item.requests)), text().bg(bg)),
                Span::styled(
                    format!(" {:>7}", format_opt_ms(item.avg_first_output_ms)),
                    dim.bg(bg),
                ),
                Span::styled(
                    format!(" {:>7}", format_opt_ms(item.avg_duration_ms)),
                    text().bg(bg),
                ),
                Span::styled(
                    format!(" {:>7}", format_opt_ms(item.p95_duration_ms)),
                    dim.bg(bg),
                ),
                Span::styled(format!(" {speed:>7}"), dim.bg(bg)),
                Span::styled(
                    format!(" {cached:>7}"),
                    Style::default().fg(cache_color).bg(bg),
                ),
                Span::styled(format!(" {:>8}", compact_num(total_tok)), text().bg(bg)),
                Span::styled(
                    format!(" {fail_str:>6}"),
                    Style::default().fg(fail_color).bg(bg),
                ),
            ]);
        } else if medium {
            spans.extend([
                Span::styled(format!(" {:>8}", commas(item.requests)), text().bg(bg)),
                Span::styled(
                    format!(" {:>7}", format_opt_ms(item.avg_first_output_ms)),
                    dim.bg(bg),
                ),
                Span::styled(
                    format!(" {:>7}", format_opt_ms(item.avg_duration_ms)),
                    text().bg(bg),
                ),
                Span::styled(format!(" {speed:>7}"), dim.bg(bg)),
                Span::styled(
                    format!(" {cached:>7}"),
                    Style::default().fg(cache_color).bg(bg),
                ),
                Span::styled(format!(" {:>8}", compact_num(total_tok)), text().bg(bg)),
                Span::styled(
                    format!(" {fail_str:>6}"),
                    Style::default().fg(fail_color).bg(bg),
                ),
            ]);
        } else {
            spans.extend([
                Span::styled(format!(" {:>7}", commas(item.requests)), text().bg(bg)),
                Span::styled(
                    format!(" {:>7}", format_opt_ms(item.avg_duration_ms)),
                    text().bg(bg),
                ),
                Span::styled(
                    format!(" {cached:>7}"),
                    Style::default().fg(cache_color).bg(bg),
                ),
                Span::styled(format!(" {:>8}", compact_num(total_tok)), text().bg(bg)),
                Span::styled(
                    format!(" {fail_str:>6}"),
                    Style::default().fg(fail_color).bg(bg),
                ),
            ]);
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            row_rect,
        );
    }

    if footer_rows >= 2 {
        let sel = &models[view.models.selected.min(models.len() - 1)];
        let share = pct_col(sel.requests, total_req);
        let detail1 = format!(
            "   {} · {} of requests · TTFT {} · avg {} · p95 {} · {}",
            safe(&sel.model),
            share,
            format_opt_ms(sel.avg_first_output_ms),
            format_opt_ms(sel.avg_duration_ms),
            format_opt_ms(sel.p95_duration_ms),
            format_speed(sel.output_tokens_per_sec),
        );
        let detail2 = format!(
            "   Tokens  {} read · {} write · {} uncached · {} out · {} failed · {} agents launched",
            compact_num(sel.usage.cache_read_input_tokens),
            compact_num(sel.usage.cache_creation_input_tokens),
            compact_num(sel.usage.input_tokens),
            compact_num(sel.usage.output_tokens),
            commas(sel.failed),
            commas(stats.agents),
        );
        let base_y = area.bottom().saturating_sub(footer_rows);
        if footer_rows >= 3 {
            frame.render_widget(
                Paragraph::new(fit_text(&detail1, width)).style(dim),
                Rect::new(area.x, base_y + 1, area.width, 1),
            );
            frame.render_widget(
                Paragraph::new(fit_text(&detail2, width)).style(faint),
                Rect::new(area.x, base_y + 2, area.width, 1),
            );
        } else {
            frame.render_widget(
                Paragraph::new(fit_text(&detail1, width)).style(dim),
                Rect::new(area.x, base_y + 1, area.width, 1),
            );
        }
    }
}

include!("stats_tabs.rs");
