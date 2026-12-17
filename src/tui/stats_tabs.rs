fn draw_tools(
    frame: &mut Frame,
    view: &mut StatsView,
    stats: &Stats,
    area: Rect,
    hits: &mut Vec<Hit>,
) {
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    let mut tools = grouped_tools(&stats.tools);
    if tools.is_empty() {
        frame.render_widget(
            Paragraph::new(" No tool calls recorded in this range.").style(dim),
            area,
        );
        return;
    }
    sort_tools(&mut tools, view.tool_sort);

    let max_calls = tools.iter().map(|t| t.calls).max().unwrap_or(1).max(1);
    let wide = width >= 92;
    let name_col = 18usize.min(width / 3).max(10);
    let fixed_extra = if wide { 45 } else { 36 };
    let bar_col = width.saturating_sub(name_col + fixed_extra).clamp(6, 28);
    let header = if wide {
        format!(
            "   {:<name_col$} {:<bar_col$} {:>8} {:>7} {:>8} {:>7} {:>6}",
            "Tool", "Calls", "", "Avg", "Total", "Failed", "Rate"
        )
    } else {
        format!(
            "   {:<name_col$} {:<bar_col$} {:>8} {:>7} {:>7} {:>6}",
            "Tool", "Calls", "", "Avg", "Failed", "Rate"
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

    let list_h = area.height.saturating_sub(3) as usize;
    view.tools.clamp(tools.len());
    let window = view.tools.window(tools.len(), list_h.max(1));
    let more_below = window.end < tools.len();
    for (row_offset, idx) in window.enumerate() {
        let y = area.y + 1 + row_offset as u16;
        if y >= area.bottom().saturating_sub(2) {
            break;
        }
        let item = &tools[idx];
        let selected = view.tools.selected == idx;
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
        let marker = if selected { " › " } else { "   " };
        let name = fit_text(&safe(&item.name), name_col);
        let name_pad = " ".repeat(name_col.saturating_sub(name.width()));
        let bar = bar_eighths(item.calls, max_calls, bar_col);
        let bar_pad = " ".repeat(bar_col.saturating_sub(bar.width()));
        let avg_str = format_opt_ms(item.avg_duration_ms);
        let avg_color = if item.avg_duration_ms.unwrap_or(0) >= 1_500 {
            Palette::WARN()
        } else {
            Palette::DIM()
        };
        let total_str = if item.timed_calls > 0 {
            format_duration_ms(item.total_duration_ms)
        } else {
            "—".into()
        };
        let (failed_str, rate_str, fail_color) = if item.failed == 0 {
            (String::new(), String::new(), Palette::DIM())
        } else {
            let pct = item.failed as f64 * 100.0 / item.calls.max(1) as f64;
            (
                commas(item.failed),
                pct_col(item.failed, item.calls),
                fail_rate_color(pct),
            )
        };
        let mut spans = vec![
            Span::styled(
                marker,
                Style::default()
                    .fg(Palette::ACCENT())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{name}{name_pad} "),
                if selected {
                    bold().bg(bg)
                } else {
                    text().bg(bg)
                },
            ),
            Span::styled(
                format!("{bar}{bar_pad}"),
                Style::default().fg(Palette::ACCENT()).bg(bg),
            ),
            Span::styled(format!(" {:>8}", commas(item.calls)), text().bg(bg)),
            Span::styled(
                format!(" {avg_str:>7}"),
                Style::default().fg(avg_color).bg(bg),
            ),
        ];
        if wide {
            spans.push(Span::styled(format!(" {total_str:>8}"), dim.bg(bg)));
        }
        spans.extend([
            Span::styled(
                format!(" {failed_str:>7}"),
                Style::default().fg(fail_color).bg(bg),
            ),
            Span::styled(
                format!(" {rate_str:>6}"),
                Style::default().fg(fail_color).bg(bg),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            row_rect,
        );
    }

    if area.height >= 3 {
        let mut notable: Vec<&ToolStats> = tools
            .iter()
            .filter(|t| t.failed >= 2 && (t.failed * 100 / t.calls.max(1) >= 5 || t.failed >= 10))
            .collect();
        notable.sort_by_key(|t| std::cmp::Reverse((t.failed * 1000 / t.calls.max(1), t.failed)));
        notable.truncate(3);
        let footer_y = area.bottom().saturating_sub(1);
        let footer = if !notable.is_empty() {
            let parts: Vec<String> = notable
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    if i == 0 {
                        format!(
                            "{} failed {} of {} calls",
                            safe(&t.name),
                            commas(t.failed),
                            commas(t.calls)
                        )
                    } else {
                        format!(
                            "{} {} of {}",
                            safe(&t.name),
                            commas(t.failed),
                            commas(t.calls)
                        )
                    }
                })
                .collect();
            Line::from(vec![
                Span::styled("   Worth a look   ", Style::default().fg(Palette::WARN())),
                Span::styled(fit_text(&parts.join(" · "), width.saturating_sub(18)), dim),
            ])
        } else if let Some(slowest) = tools
            .iter()
            .filter(|t| t.avg_duration_ms.is_some())
            .max_by_key(|t| t.avg_duration_ms.unwrap_or(0))
        {
            let summary = format!(
                "{} avg {} across {} {}",
                safe(&slowest.name),
                format_opt_ms(slowest.avg_duration_ms),
                commas(slowest.timed_calls),
                plural(slowest.timed_calls, "timed call", "timed calls")
            );
            Line::from(vec![
                Span::styled("   Slowest        ", dim),
                Span::styled(fit_text(&summary, width.saturating_sub(18)), text()),
            ])
        } else if more_below {
            Line::styled("   ↓ more", Style::default().fg(Palette::FAINT()))
        } else {
            Line::default()
        };
        frame.render_widget(
            Paragraph::new(footer),
            Rect::new(area.x, footer_y, area.width, 1),
        );
    }
}

fn draw_projects(
    frame: &mut Frame,
    view: &mut StatsView,
    stats: &Stats,
    area: Rect,
    hits: &mut Vec<Hit>,
) {
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    let faint = Style::default().fg(Palette::FAINT());
    if stats.projects.is_empty() {
        frame.render_widget(
            Paragraph::new(" No active projects in this range.").style(dim),
            area,
        );
        return;
    }

    let mut projects = stats.projects.clone();
    sort_projects(&mut projects, view.project_sort);

    let total_req: u64 = projects.iter().map(|p| p.requests).sum();
    let max_req = projects.iter().map(|p| p.requests).max().unwrap_or(1).max(1);
    let show_avg = width >= 90;
    let bar_col = 12usize;
    let fixed_cols = if show_avg { bar_col + 55 } else { bar_col + 47 };
    let proj_col = width.saturating_sub(fixed_cols).clamp(16, 40);
    let header = if show_avg {
        format!(
            "   {:<proj_col$} {:>8} {:>9} {:<bar_col$} {:>6} {:>8} {:>7}  Last active",
            "Project", "Sessions", "Requests", "", "Share", "Tokens", "Avg"
        )
    } else {
        format!(
            "   {:<proj_col$} {:>8} {:>9} {:<bar_col$} {:>6} {:>8}  Last active",
            "Project", "Sessions", "Requests", "", "Share", "Tokens"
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

    let footer_rows: u16 = if area.height >= 4 { 2 } else { 0 };
    let list_h = area.height.saturating_sub(1 + footer_rows) as usize;
    let list_bottom = area.bottom().saturating_sub(footer_rows);
    view.projects.clamp(projects.len());
    let window = view.projects.window(projects.len(), list_h.max(1));
    for (row_offset, idx) in window.enumerate() {
        let y = area.y + 1 + row_offset as u16;
        if y >= list_bottom {
            break;
        }
        let item: &ProjectStats = &projects[idx];
        let selected = view.projects.selected == idx;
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
        let marker = if selected { " › " } else { "   " };
        let label = fit_text(&project_short(&item.workspace), proj_col);
        let pad = " ".repeat(proj_col.saturating_sub(label.width()));
        let bar = bar_eighths(item.requests, max_req, bar_col);
        let bar_pad = " ".repeat(bar_col.saturating_sub(bar.width()));
        let share = share_short(item.requests, total_req);
        let active = relative_day(item.last_active, stats.today);
        let mut spans = vec![
            Span::styled(
                marker,
                Style::default()
                    .fg(Palette::ACCENT())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label}{pad}"),
                if selected {
                    bold().bg(bg)
                } else {
                    text().bg(bg)
                },
            ),
            Span::styled(format!(" {:>8}", commas(item.sessions)), text().bg(bg)),
            Span::styled(format!(" {:>9} ", commas(item.requests)), text().bg(bg)),
            Span::styled(
                format!("{bar}{bar_pad}"),
                Style::default().fg(Palette::ACCENT()).bg(bg),
            ),
            Span::styled(format!(" {share:>6}"), dim.bg(bg)),
            Span::styled(format!(" {:>8}", compact_num(item.tokens)), text().bg(bg)),
        ];
        if show_avg {
            spans.push(Span::styled(
                format!(" {:>7}", format_opt_ms(item.avg_request_ms)),
                dim.bg(bg),
            ));
        }
        spans.push(Span::styled(format!("  {active}"), dim.bg(bg)));
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            row_rect,
        );
    }

    if footer_rows >= 2 {
        let sel = &projects[view.projects.selected.min(projects.len() - 1)];
        let detail = format!(
            "   {} · {} {} · avg req {} · {} tokens",
            single_line(&sel.workspace),
            commas(sel.sessions),
            plural(sel.sessions, "session", "sessions"),
            format_opt_ms(sel.avg_request_ms),
            compact_num(sel.tokens),
        );
        frame.render_widget(
            Paragraph::new(fit_text(&detail, width)).style(faint),
            Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        );
    }
}

fn grouped_tools(raw: &[ToolStats]) -> Vec<ToolStats> {
    let mut map: std::collections::BTreeMap<String, (u64, u64, u64, u64)> =
        std::collections::BTreeMap::new();
    for tool in raw {
        let (title, _) = tool_render::display(&tool.name, &serde_json::Value::Null);
        let entry = map.entry(title).or_default();
        entry.0 = entry.0.saturating_add(tool.calls);
        entry.1 = entry.1.saturating_add(tool.failed);
        if tool.timed_calls > 0 {
            entry.2 = entry.2.saturating_add(tool.total_duration_ms);
            entry.3 = entry.3.saturating_add(tool.timed_calls);
        } else if let Some(avg) = tool.avg_duration_ms {
            entry.2 = entry.2.saturating_add(avg.saturating_mul(tool.calls));
            entry.3 = entry.3.saturating_add(tool.calls);
        }
    }
    let mut list: Vec<ToolStats> = map
        .into_iter()
        .map(|(name, (calls, failed, total_duration_ms, timed_calls))| {
            let avg_duration_ms = (timed_calls > 0).then(|| total_duration_ms / timed_calls);
            ToolStats {
                name,
                calls,
                failed,
                avg_duration_ms,
                total_duration_ms,
                timed_calls,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        b.calls
            .cmp(&a.calls)
            .then_with(|| b.failed.cmp(&a.failed))
            .then_with(|| a.name.cmp(&b.name))
    });
    list
}

fn sort_models(models: &mut [ModelStats], sort: ModelSort) {
    models.sort_by(|a, b| {
        let ord = match sort {
            ModelSort::Requests => b.requests.cmp(&a.requests),
            ModelSort::Tokens => {
                let ta = total_input(&a.usage).saturating_add(a.usage.output_tokens);
                let tb = total_input(&b.usage).saturating_add(b.usage.output_tokens);
                tb.cmp(&ta)
            }
            ModelSort::Latency => b
                .avg_duration_ms
                .unwrap_or(0)
                .cmp(&a.avg_duration_ms.unwrap_or(0)),
            ModelSort::Speed => b
                .output_tokens_per_sec
                .unwrap_or(0.0)
                .total_cmp(&a.output_tokens_per_sec.unwrap_or(0.0)),
        };
        ord.then_with(|| b.requests.cmp(&a.requests))
            .then_with(|| a.model.cmp(&b.model))
    });
}

fn sort_tools(tools: &mut [ToolStats], sort: ToolSort) {
    tools.sort_by(|a, b| {
        let ord = match sort {
            ToolSort::Calls => b.calls.cmp(&a.calls),
            ToolSort::AvgTime => b
                .avg_duration_ms
                .unwrap_or(0)
                .cmp(&a.avg_duration_ms.unwrap_or(0)),
            ToolSort::TotalTime => b.total_duration_ms.cmp(&a.total_duration_ms),
            ToolSort::Failures => b.failed.cmp(&a.failed),
        };
        ord.then_with(|| b.calls.cmp(&a.calls))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn sort_projects(projects: &mut [ProjectStats], sort: ProjectSort) {
    projects.sort_by(|a, b| {
        let ord = match sort {
            ProjectSort::Requests => b.requests.cmp(&a.requests),
            ProjectSort::Tokens => b.tokens.cmp(&a.tokens),
            ProjectSort::Recent => b.last_active.cmp(&a.last_active),
            ProjectSort::AvgReq => b
                .avg_request_ms
                .unwrap_or(0)
                .cmp(&a.avg_request_ms.unwrap_or(0)),
        };
        ord.then_with(|| b.requests.cmp(&a.requests))
            .then_with(|| a.workspace.cmp(&b.workspace))
    });
}

fn single_provider_prefix(models: &[ModelStats]) -> bool {
    let mut provider: Option<&str> = None;
    for item in models {
        let Some((prov, _)) = item.model.split_once(':') else {
            return false;
        };
        match provider {
            None => provider = Some(prov),
            Some(prev) if prev != prov => return false,
            _ => {}
        }
    }
    provider.is_some()
}

fn display_model_name(model: &str, hide_provider: bool) -> &str {
    if hide_provider {
        model.split_once(':').map_or(model, |(_, rest)| rest)
    } else {
        model
    }
}

fn build_token_mix_bar(usage: &bob::types::Usage, width: usize) -> Line<'static> {
    let faint = Style::default().fg(Palette::FAINT());
    let parts = [
        (usage.cache_read_input_tokens, Palette::OK()),
        (usage.cache_creation_input_tokens, Palette::ACCENT()),
        (usage.input_tokens, Palette::WARN()),
        (usage.output_tokens, Palette::DIM()),
    ];
    let total: u64 = parts
        .iter()
        .fold(0u64, |acc, (v, _)| acc.saturating_add(*v));
    if total == 0 || width == 0 {
        return Line::from(vec![
            Span::raw("           "),
            Span::styled("░".repeat(width), faint),
        ]);
    }
    let mut cells = [0usize; 4];
    let mut used = 0usize;
    for (idx, &(val, _)) in parts.iter().enumerate() {
        if val > 0 {
            let w = ((val as u128 * width as u128 + (total as u128 / 2)) / total as u128)
                .max(1)
                .min(width as u128) as usize;
            cells[idx] = w;
            used += w;
        }
    }
    while used > width {
        if let Some((idx, _)) = cells
            .iter()
            .enumerate()
            .filter(|(_, &c)| c > 1)
            .max_by_key(|(_, &c)| c)
        {
            cells[idx] -= 1;
            used -= 1;
        } else {
            break;
        }
    }
    if used < width {
        if let Some((idx, _)) = parts.iter().enumerate().max_by_key(|(_, (v, _))| *v) {
            cells[idx] += width - used;
        }
    }
    let mut spans = vec![Span::raw("           ")];
    for (idx, &(_, color)) in parts.iter().enumerate() {
        if cells[idx] > 0 {
            spans.push(Span::styled("█".repeat(cells[idx]), Style::default().fg(color)));
        }
    }
    Line::from(spans)
}

fn build_daily_trend(
    stats: &Stats,
    range: Range,
    metric: TrendMetric,
    max_width: usize,
) -> Option<(Line<'static>, Line<'static>)> {
    if stats.model_activity.is_empty() || max_width < 12 {
        return None;
    }
    let floor = range.days().map(|d| stats.today - i64::from(d) + 1);
    let mut by_day: std::collections::BTreeMap<i64, u64> = std::collections::BTreeMap::new();
    for entry in &stats.model_activity {
        if entry.day <= stats.today && floor.is_none_or(|f| entry.day >= f) {
            let v = match metric {
                TrendMetric::Requests => entry.requests,
                TrendMetric::Tokens => entry.tokens,
            };
            *by_day.entry(entry.day).or_default() += v;
        }
    }
    if by_day.is_empty() {
        return None;
    }
    let first_day = floor.unwrap_or_else(|| *by_day.keys().next().unwrap_or(&stats.today));
    let span_days = (stats.today - first_day + 1).max(1) as usize;
    // Reserve space for the trailing metric & peak readout so it stays visible on 80-col terminals.
    let bar_budget = max_width.saturating_sub(32).clamp(8, 42);
    let bucket_days = span_days.div_ceil(bar_budget).max(1);
    let mut buckets: Vec<(i64, u64)> = Vec::new();
    let mut cursor = first_day;
    while cursor <= stats.today {
        let end = (cursor + bucket_days as i64 - 1).min(stats.today);
        let mut sum = 0u64;
        for d in cursor..=end {
            sum = sum.saturating_add(by_day.get(&d).copied().unwrap_or(0));
        }
        buckets.push((cursor, sum));
        cursor += bucket_days as i64;
    }
    let max_val = buckets.iter().map(|(_, v)| *v).max().unwrap_or(0);
    if max_val == 0 {
        return None;
    }
    let (peak_day, peak_val) = buckets
        .iter()
        .copied()
        .max_by_key(|(_, v)| *v)
        .unwrap_or((stats.today, 0));

    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let dim = Style::default().fg(Palette::DIM());
    let faint = Style::default().fg(Palette::FAINT());
    let accent = Style::default().fg(Palette::ACCENT());

    let col_repeat = if buckets.len() * 2 <= bar_budget { 2 } else { 1 };
    let mut spans = vec![Span::styled(" Trend     ", dim)];
    for &(_, val) in &buckets {
        if val == 0 {
            spans.push(Span::styled("·".repeat(col_repeat), faint));
        } else {
            let idx = ((val * 7 + max_val / 2) / max_val).min(7) as usize;
            let bar: String = std::iter::repeat_n(BARS[idx], col_repeat).collect();
            spans.push(Span::styled(bar, accent));
        }
    }
    let peak_label = match metric {
        TrendMetric::Requests => format!("{} req", commas(peak_val)),
        TrendMetric::Tokens => format!("{} tok", compact_num(peak_val)),
    };
    let bucket_hint = if bucket_days > 1 {
        format!("{bucket_days}d/bar")
    } else {
        "daily".into()
    };
    spans.push(Span::styled(
        format!(
            "  {} · peak {peak_label} ({})",
            metric.label(),
            short_date(peak_day)
        ),
        dim,
    ));

    let chart_w = buckets.len() * col_repeat;
    let start_label = short_date(first_day);
    let end_label = short_date(stats.today);
    let axis_str = if chart_w >= start_label.len() + end_label.len() + 2 {
        let gap = chart_w - start_label.len() - end_label.len();
        format!("{start_label}{}{end_label}  ({bucket_hint})", " ".repeat(gap))
    } else {
        format!("{start_label}–{end_label}  ({bucket_hint})")
    };
    let axis_line = Line::from(vec![
        Span::raw("           "),
        Span::styled(axis_str, faint),
    ]);
    Some((Line::from(spans), axis_line))
}

fn build_activity_grid(
    stats: &Stats,
    range: Range,
    max_width: usize,
) -> Vec<(Line<'static>, usize)> {
    let mut by_day: std::collections::BTreeMap<i64, u64> = std::collections::BTreeMap::new();
    let floor = range.days().map(|d| stats.today - i64::from(d) + 1);
    for &(day, _, count) in &stats.activity {
        if floor.is_none_or(|f| day >= f) && day <= stats.today {
            *by_day.entry(day).or_default() += count;
        }
    }
    let max_weeks = ((max_width.min(40)).saturating_sub(11) / 2).clamp(4, 14) as i64;
    let desired_weeks = match range {
        Range::Days7 => 2,
        Range::Days30 => 5,
        Range::Days90 => 13,
        Range::AllTime => {
            let earliest = by_day.keys().next().copied().unwrap_or(stats.today);
            ((stats.today - earliest) / 7 + 1).clamp(6, max_weeks)
        }
    }
    .min(max_weeks);

    let this_monday = stats.today - weekday(stats.today) as i64;
    let start_monday = this_monday - (desired_weeks - 1) * 7;
    let max_count = by_day.values().copied().max().unwrap_or(0);

    let dim = Style::default().fg(Palette::DIM());
    let faint = Style::default().fg(Palette::FAINT());
    let mut out = Vec::with_capacity(10);
    let title = " Activity";
    out.push((Line::styled(title, dim), title.width()));

    let mut months = String::from("         ");
    let mut last_month = 0u8;
    for w in 0..desired_weeks {
        let day = start_monday + w * 7;
        let (_, m, _) = civil_from_days(day);
        let target_col = 9 + (w as usize) * 2;
        if m != last_month && months.len() <= target_col {
            months.push_str(&" ".repeat(target_col - months.len()));
            months.push_str(month_name(m));
            last_month = m;
        }
    }
    let mw = months.width();
    out.push((Line::styled(months, faint), mw));

    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    for (dow, label) in DAYS.iter().enumerate() {
        let mut spans = vec![Span::styled(format!("   {label}   "), faint)];
        let mut width_acc = 9usize;
        for w in 0..desired_weeks {
            let day = start_monday + w * 7 + dow as i64;
            if day > stats.today {
                spans.push(Span::raw("  "));
            } else {
                let count = by_day.get(&day).copied().unwrap_or(0);
                let (glyph, style) = heat_cell(count, max_count);
                spans.push(Span::styled(format!("{glyph} "), style));
            }
            width_acc += 2;
        }
        out.push((Line::from(spans), width_acc));
    }

    let legend = vec![
        Span::styled("         less ", faint),
        Span::styled("· ", faint),
        Span::styled("░ ", dim),
        Span::styled("▒ ", Style::default().fg(Palette::ACCENT())),
        Span::styled("▓ ", Style::default().fg(Palette::ACCENT())),
        Span::styled("█ ", bold().fg(Palette::OK())),
        Span::styled("more", faint),
    ];
    let lw = legend.iter().map(Span::width).sum();
    out.push((Line::from(legend), lw));
    out
}

fn build_quick_facts(stats: &Stats, range: Range) -> Vec<(&'static str, String)> {
    let mut all_days: std::collections::BTreeMap<i64, u64> = std::collections::BTreeMap::new();
    let mut hours = [0u64; 24];
    let floor = range.days().map(|d| stats.today - i64::from(d) + 1);
    for &(day, hour, count) in &stats.activity {
        if day <= stats.today {
            *all_days.entry(day).or_default() += count;
            if floor.is_none_or(|f| day >= f) && (hour as usize) < 24 {
                hours[hour as usize] += count;
            }
        }
    }

    let mut current_streak = 0i64;
    let mut cursor = if all_days.get(&stats.today).copied().unwrap_or(0) > 0 {
        stats.today
    } else {
        stats.today - 1
    };
    while all_days.get(&cursor).copied().unwrap_or(0) > 0 {
        current_streak += 1;
        cursor -= 1;
    }

    let mut best_len = 0i64;
    let mut best_range = (stats.today, stats.today);
    let mut run_start = None;
    let mut prev = i64::MIN;
    for (&day, &count) in &all_days {
        if count == 0 {
            continue;
        }
        let start = if prev + 1 == day {
            run_start.unwrap_or(day)
        } else {
            day
        };
        run_start = Some(start);
        prev = day;
        let len = day - start + 1;
        if len >= best_len {
            best_len = len;
            best_range = (start, day);
        }
    }

    let streak_str = if best_len == 0 {
        "0 days".into()
    } else if best_range.0 == best_range.1 {
        format!(
            "{current_streak} {}, best {best_len} ({})",
            plural(current_streak as u64, "day", "days"),
            short_date(best_range.0)
        )
    } else {
        format!(
            "{current_streak} {}, best {best_len} ({}–{})",
            plural(current_streak as u64, "day", "days"),
            short_date(best_range.0),
            short_date(best_range.1)
        )
    };

    let ranged_days: Vec<(i64, u64)> = all_days
        .iter()
        .filter(|(&d, &c)| c > 0 && floor.is_none_or(|f| d >= f))
        .map(|(&d, &c)| (d, c))
        .collect();
    let span_days = match range.days() {
        Some(d) => u64::from(d),
        None => ranged_days
            .first()
            .map_or(1, |(first, _)| (stats.today - *first + 1).max(1) as u64),
    };
    let active_str = format!("{} of {} days", ranged_days.len(), span_days);

    let busiest_str = ranged_days
        .iter()
        .max_by_key(|(_, c)| *c)
        .map_or_else(|| "—".into(), |(d, _)| weekday_short_date(*d));

    let peak_str = hours
        .iter()
        .enumerate()
        .max_by_key(|(_, &c)| c)
        .filter(|(_, &c)| c > 0)
        .map_or_else(|| "—".into(), |(h, _)| hour_label(h as u8));

    let total_req: u64 = stats.models.iter().map(|m| m.requests).sum();
    let top_model = stats.models.first().map_or_else(
        || "—".into(),
        |m| {
            let short = m.model.split_once(':').map_or(m.model.as_str(), |(_, r)| r);
            format!("{} ({})", safe(short), pct_col(m.requests, total_req))
        },
    );

    let proj_req: u64 = stats.projects.iter().map(|p| p.requests).sum();
    let top_project = stats.projects.first().map_or_else(
        || "—".into(),
        |p| {
            format!(
                "{} ({})",
                project_leaf(&p.workspace),
                share_short(p.requests, proj_req)
            )
        },
    );

    let tools = grouped_tools(&stats.tools);
    let top_tool = tools.first().map_or_else(
        || "—".into(),
        |t| {
            format!(
                "{} ({} {})",
                safe(&t.name),
                commas(t.calls),
                plural(t.calls, "call", "calls")
            )
        },
    );

    let mut facts = vec![
        ("Streak", streak_str),
        ("Active", active_str),
        ("Busiest", busiest_str),
        ("Peak hour", peak_str),
        ("Model", top_model),
        ("Project", top_project),
        ("Tool", top_tool),
    ];
    if let Some(slowest) = tools
        .iter()
        .filter(|t| t.avg_duration_ms.is_some())
        .max_by_key(|t| t.avg_duration_ms.unwrap_or(0))
    {
        facts.push((
            "Slowest",
            format!(
                "{} ({} avg)",
                safe(&slowest.name),
                format_opt_ms(slowest.avg_duration_ms)
            ),
        ));
    }
    facts
}

fn build_hours_sparkline(stats: &Stats, range: Range) -> (Vec<Span<'static>>, String) {
    let mut hours = [0u64; 24];
    let floor = range.days().map(|d| stats.today - i64::from(d) + 1);
    for &(day, hour, count) in &stats.activity {
        if floor.is_none_or(|f| day >= f) && day <= stats.today && (hour as usize) < 24 {
            hours[hour as usize] += count;
        }
    }
    let max_h = hours.iter().copied().max().unwrap_or(0);
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let faint = Style::default().fg(Palette::FAINT());
    let accent = Style::default().fg(Palette::ACCENT());
    let mut spans = Vec::with_capacity(24);
    for count in hours {
        if count == 0 || max_h == 0 {
            spans.push(Span::styled("··", faint));
        } else {
            let idx = ((count * 7 + max_h / 2) / max_h).min(7) as usize;
            let ch = BARS[idx];
            spans.push(Span::styled(format!("{ch}{ch}"), accent));
        }
    }
    let axis = "0           6           12          18".to_owned();
    (spans, axis)
}

fn heat_cell(count: u64, max: u64) -> (char, Style) {
    if count == 0 || max == 0 {
        return ('·', Style::default().fg(Palette::FAINT()));
    }
    let ratio = count as f64 / max as f64;
    if ratio <= 0.25 {
        ('░', Style::default().fg(Palette::DIM()))
    } else if ratio <= 0.55 {
        ('▒', Style::default().fg(Palette::ACCENT()))
    } else if ratio <= 0.85 {
        ('▓', Style::default().fg(Palette::ACCENT()))
    } else {
        ('█', bold().fg(Palette::OK()))
    }
}

fn fail_rate_color(pct: f64) -> ratatui::style::Color {
    if pct >= 20.0 {
        Palette::ERROR()
    } else if pct >= 5.0 {
        Palette::WARN()
    } else {
        Palette::DIM()
    }
}

fn format_opt_ms(ms: Option<u64>) -> String {
    ms.map_or_else(|| "—".into(), format_duration_ms)
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else if ms < 3_600_000 {
        let mins = ms / 60_000;
        let secs = (ms % 60_000) / 1_000;
        if secs == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m{secs}s")
        }
    } else {
        let hours = ms / 3_600_000;
        let mins = (ms % 3_600_000) / 60_000;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h{mins}m")
        }
    }
}

fn format_speed(tps: Option<f64>) -> String {
    match tps {
        Some(v) if v.is_finite() && v > 0.0 => format!("{} t/s", v.round() as u64),
        _ => "—".into(),
    }
}

fn row(area: Rect, index: u16) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(index),
        area.width,
        u16::from(index < area.height),
    )
}

fn total_input(usage: &bob::types::Usage) -> u64 {
    usage
        .input_tokens
        .saturating_add(usage.cache_read_input_tokens)
        .saturating_add(usage.cache_creation_input_tokens)
}

fn commas(mut n: u64) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    let mut groups = Vec::new();
    while n >= 1_000 {
        groups.push(format!("{:03}", n % 1_000));
        n /= 1_000;
    }
    let mut out = n.to_string();
    for group in groups.iter().rev() {
        out.push(',');
        out.push_str(group);
    }
    out
}

fn compact_num(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 10_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n < 1_000_000 {
        format!("{}k", n / 1_000)
    } else if n < 1_000_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    }
}

fn pct_col(part: u64, total: u64) -> String {
    if total == 0 || part == 0 {
        "0.0%".into()
    } else {
        let pct = part as f64 * 100.0 / total as f64;
        if pct < 0.1 {
            "<0.1%".into()
        } else {
            format!("{pct:.1}%")
        }
    }
}

fn share_short(part: u64, total: u64) -> String {
    if total == 0 || part == 0 {
        "0%".into()
    } else {
        let pct = part as f64 * 100.0 / total as f64;
        if pct < 1.0 {
            "<1%".into()
        } else {
            format!("{pct:.0}%")
        }
    }
}

fn bar_eighths(part: u64, max: u64, width: usize) -> String {
    if part == 0 || max == 0 || width == 0 {
        return String::new();
    }
    const BLOCKS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let eighths = ((part as u128 * (width as u128 * 8) + (max as u128 / 2)) / max as u128)
        .max(1)
        .min((width * 8) as u128) as usize;
    let full = eighths / 8;
    let rem = eighths % 8;
    let mut out = "█".repeat(full);
    if rem > 0 && full < width {
        out.push(BLOCKS[rem]);
    }
    out
}

fn plural<'a>(count: u64, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 {
        one
    } else {
        many
    }
}

fn single_line(raw: &str) -> String {
    safe(raw).replace(['\n', '\r'], " ")
}

fn project_short(workspace: &str) -> String {
    let path = dunce::simplified(std::path::Path::new(workspace));
    let shortened = std::env::home_dir().and_then(|home| {
        path.strip_prefix(home).ok().map(|rel| {
            if rel.as_os_str().is_empty() {
                "~".into()
            } else {
                rel.display().to_string()
            }
        })
    });
    single_line(&shortened.unwrap_or_else(|| path.display().to_string()))
}

fn project_leaf(workspace: &str) -> String {
    let path = dunce::simplified(std::path::Path::new(workspace));
    if std::env::home_dir().is_some_and(|home| home == path) {
        return "~".into();
    }
    let leaf = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    single_line(&leaf)
}

fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m as u8, d as u8)
}

fn month_name(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "???",
    }
}

fn short_date(day: i64) -> String {
    let (_, m, d) = civil_from_days(day);
    format!("{} {d}", month_name(m))
}

fn weekday_short_date(day: i64) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    format!("{} {}", NAMES[weekday(day)], short_date(day))
}

fn relative_day(local_secs: i64, today: i64) -> String {
    let day = local_secs.div_euclid(86_400);
    if day == today {
        "today".into()
    } else if day == today - 1 {
        "yesterday".into()
    } else {
        let (y, m, d) = civil_from_days(day);
        let (ty, _, _) = civil_from_days(today);
        if y == ty {
            format!("{} {d}", month_name(m))
        } else {
            format!("{} {y}", month_name(m))
        }
    }
}

fn hour_label(hour: u8) -> String {
    match hour {
        0 => "12 am".into(),
        1..=11 => format!("{hour} am"),
        12 => "12 pm".into(),
        13..=23 => format!("{} pm", hour - 12),
        _ => format!("{hour}:00"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{render::draw, state::App, state::Reply};
    use bob::kernel::{DailyModelActivity, SessionId, ThreadId, ThreadState, ThreadSummary, View};
    use bob::types::Usage;
    use crossterm::event::KeyEventKind;
    use ratatui::{backend::TestBackend, Terminal};
    use tokio::task::JoinSet;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        buffer
            .content
            .chunks(usize::from(width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn sample_stats() -> Stats {
        // 20797 = 2026-12-10 (Thursday)
        let today = 20_797;
        Stats {
            today,
            timed_since: Some(today - 10),
            sessions: 18,
            prompts: 512,
            requests: 6_365,
            compactions: 205,
            tool_calls: 8_200,
            agents: 23,
            usage: Usage {
                input_tokens: 100_000_000,
                output_tokens: 19_500_000,
                cache_creation_input_tokens: 20_000_000,
                cache_read_input_tokens: 1_540_000_000,
            },
            activity: vec![
                (today - 2, 2, 10),
                (today - 1, 14, 25),
                (today, 2, 40),
            ],
            model_activity: vec![
                DailyModelActivity {
                    day: today - 2,
                    model: "copilot:claude-opus-5.5".into(),
                    requests: 10,
                    tokens: 250_000,
                },
                DailyModelActivity {
                    day: today - 1,
                    model: "copilot:claude-opus-5.5".into(),
                    requests: 25,
                    tokens: 600_000,
                },
                DailyModelActivity {
                    day: today,
                    model: "copilot:claude-opus-5.5".into(),
                    requests: 40,
                    tokens: 1_200_000,
                },
            ],
            avg_first_output_ms: Some(640),
            avg_request_ms: Some(2_400),
            avg_tool_ms: Some(320),
            models: vec![
                ModelStats {
                    model: "copilot:claude-opus-5.5".into(),
                    requests: 6_340,
                    failed: 180,
                    usage: Usage {
                        input_tokens: 100_000_000,
                        output_tokens: 19_500_000,
                        cache_creation_input_tokens: 20_000_000,
                        cache_read_input_tokens: 1_540_000_000,
                    },
                    avg_first_output_ms: Some(610),
                    avg_duration_ms: Some(2_400),
                    p95_duration_ms: Some(8_100),
                    output_tokens_per_sec: Some(78.4),
                },
                ModelStats {
                    model: "copilot:grok-4.7".into(),
                    requests: 25,
                    failed: 0,
                    usage: Usage::default(),
                    avg_first_output_ms: Some(320),
                    avg_duration_ms: Some(1_100),
                    p95_duration_ms: Some(2_200),
                    output_tokens_per_sec: Some(112.0),
                },
            ],
            tools: vec![
                ToolStats {
                    name: "bash".into(),
                    calls: 2_930,
                    failed: 69,
                    avg_duration_ms: Some(1_850),
                    total_duration_ms: 5_420_500,
                    timed_calls: 2_930,
                },
                ToolStats {
                    name: "edit_file".into(),
                    calls: 600,
                    failed: 50,
                    avg_duration_ms: Some(40),
                    total_duration_ms: 24_000,
                    timed_calls: 600,
                },
                ToolStats {
                    name: "multi_edit".into(),
                    calls: 201,
                    failed: 19,
                    avg_duration_ms: Some(100),
                    total_duration_ms: 20_100,
                    timed_calls: 201,
                },
                ToolStats {
                    name: "write_file".into(),
                    calls: 80,
                    failed: 5,
                    avg_duration_ms: Some(50),
                    total_duration_ms: 4_000,
                    timed_calls: 80,
                },
                ToolStats {
                    name: "create_file".into(),
                    calls: 28,
                    failed: 2,
                    avg_duration_ms: Some(30),
                    total_duration_ms: 840,
                    timed_calls: 28,
                },
                ToolStats {
                    name: "lsp".into(),
                    calls: 18,
                    failed: 11,
                    avg_duration_ms: Some(450),
                    total_duration_ms: 8_100,
                    timed_calls: 18,
                },
            ],
            projects: vec![
                ProjectStats {
                    workspace: "/work/bob-rs".into(),
                    sessions: 11,
                    requests: 5_322,
                    tokens: 1_410_000_000,
                    last_active: today * 86_400 + 43_320,
                    avg_request_ms: Some(2_350),
                },
                ProjectStats {
                    workspace: "/work/ofbot".into(),
                    sessions: 1,
                    requests: 581,
                    tokens: 160_000_000,
                    last_active: (today - 5) * 86_400 + 83_640,
                    avg_request_ms: Some(3_100),
                },
            ],
            session_list: Vec::new(),
        }
    }

    #[test]
    fn civil_calendar_and_weekday_match_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday(0), 3); // Thu
        assert_eq!(civil_from_days(20_797), (2026, 12, 10));
        assert_eq!(weekday(20_797), 3); // Thu Dec 10, 2026
    }

    #[test]
    fn range_parsing_and_cycling_cover_90d() {
        assert_eq!(Range::parse("").unwrap(), Range::AllTime);
        assert_eq!(Range::parse("7d").unwrap(), Range::Days7);
        assert_eq!(Range::parse("30d").unwrap(), Range::Days30);
        assert_eq!(Range::parse("90d").unwrap(), Range::Days90);
        assert_eq!(Range::parse("90").unwrap(), Range::Days90);
        assert_eq!(Range::parse("all").unwrap(), Range::AllTime);
        assert!(Range::parse("14d").is_err());

        assert_eq!(Range::AllTime.cycle(), Range::Days7);
        assert_eq!(Range::Days7.cycle(), Range::Days30);
        assert_eq!(Range::Days30.cycle(), Range::Days90);
        assert_eq!(Range::Days90.cycle(), Range::AllTime);
    }

    #[test]
    fn grouped_tools_aggregates_weighted_durations() {
        let stats = sample_stats();
        let grouped = grouped_tools(&stats.tools);
        let edit = grouped.iter().find(|t| t.name == "Edit").unwrap();
        assert_eq!(edit.calls, 801);
        assert_eq!(edit.failed, 69);
        assert_eq!(edit.timed_calls, 801);
        assert_eq!(edit.total_duration_ms, 44_100);
        assert_eq!(edit.avg_duration_ms, Some(44_100 / 801));
    }

    #[test]
    fn duration_and_speed_formatting_are_compact() {
        assert_eq!(format_duration_ms(45), "45ms");
        assert_eq!(format_duration_ms(1_850), "1.9s");
        assert_eq!(format_duration_ms(125_000), "2m5s");
        assert_eq!(format_duration_ms(3_600_000), "1h");
        assert_eq!(format_opt_ms(None), "—");
        assert_eq!(format_speed(Some(78.6)), "79 t/s");
        assert_eq!(format_speed(None), "—");
    }

    #[tokio::test]
    async fn stats_renders_full_screen_tabs_and_never_resumes() {
        let mut jobs = JoinSet::new();
        let mut app = App::new(80);
        app.sidebar = true;
        let thread = ThreadId("root-thread".into());
        let session = SessionId("root-session".into());
        app.threads = vec![ThreadSummary {
            id: thread.clone(),
            session,
            name: String::new(),
            model: "copilot:claude-opus-5.5".into(),
            parent_run: None,
            parent_thread: None,
            state: ThreadState::Active,
            needs_approval: false,
            run: None,
            activity: None,
        }];
        app.select_initial(thread.clone());
        app.panes.get_mut(&thread).unwrap().view = Some(View {
            sequence: 1,
            entry_sequence: 1,
            threads: app.threads.clone(),
            entries: Vec::new(),
            operations: Vec::new(),
            decisions: Vec::new(),
            policies: Vec::new(),
            error: None,
        });

        app.draft_mut().insert("/stats");
        assert!(!app.key(key(KeyCode::Enter), &mut jobs));
        assert!(app.stats.is_some());
        assert!(app.draft_mut().text.is_empty());

        let epoch = app.stats_epoch;
        app.reply(Reply::Stats {
            epoch,
            range: Range::AllTime,
            result: Ok(sample_stats()),
        });

        // Overview covers the entire frame with latency, token mix, daily trend, and clickable range pills.
        let text = screen(&mut app, 120, 36);
        assert!(text.contains("[Overview]"), "{text}");
        assert!(text.contains("7d") && text.contains("90d") && text.contains("[All]"), "{text}");
        assert!(text.contains("6,365 model requests"), "{text}");
        assert!(text.contains("avg req 2.4s"), "{text}");
        assert!(text.contains("TTFT 640ms"), "{text}");
        assert!(text.contains("avg tool 320ms"), "{text}");
        assert!(text.contains("92.8% from cache"), "{text}");
        assert!(text.contains("write 20.0M"), "{text}");
        assert!(text.contains("Trend"), "{text}");
        assert!(text.contains("peak 40 req"), "{text}");
        assert!(text.contains("3 days, best 3"), "{text}");
        assert!(text.contains("Peak hour   2 am"), "{text}");
        assert!(!text.contains("Enter resume"), "{text}");

        // 'm' toggles the daily trend metric between requests and tokens.
        app.key(key(KeyCode::Char('m')), &mut jobs);
        let text = screen(&mut app, 120, 36);
        assert!(text.contains("peak 1.2M tok"), "{text}");

        // Standard 80x24 terminal keeps all KPIs and trend readout unclipped.
        let narrow = screen(&mut app, 80, 24);
        assert!(narrow.contains("18 sess"), "{narrow}");
        assert!(narrow.contains("6,365 req"), "{narrow}");
        assert!(narrow.contains("8.2k tools"), "{narrow}");
        assert!(narrow.contains("23 agents"), "{narrow}");
        assert!(narrow.contains("avg req 2.4s"), "{narrow}");
        assert!(narrow.contains("TTFT 640ms"), "{narrow}");

        // Short terminal makes Overview scrollable instead of silently clipping.
        let short = screen(&mut app, 100, 14);
        assert!(short.contains("more lines"), "{short}");
        app.key(key(KeyCode::Down), &mut jobs);
        assert_eq!(app.stats.as_ref().unwrap().overview_scroll, 1);

        // Models tab shows TTFT, Avg, P95, Speed, Cache, Tokens, Fail, and detail footer.
        app.key(key(KeyCode::Right), &mut jobs);
        let text = screen(&mut app, 120, 32);
        assert!(text.contains("[Models]"), "{text}");
        assert!(text.contains("TTFT") && text.contains("P95") && text.contains("Speed"), "{text}");
        assert!(text.contains("claude-opus-5.5"), "{text}");
        assert!(text.contains("610ms"), "{text}");
        assert!(text.contains("8.1s"), "{text}");
        assert!(text.contains("78 t/s"), "{text}");
        assert!(text.contains("copilot:claude-opus-5.5"), "{text}");
        assert!(text.contains("23 agents launched"), "{text}");

        // 's' cycles sort order on Models (Speed puts grok-4.7 112 t/s first).
        app.key(key(KeyCode::Char('s')), &mut jobs); // Tokens
        app.key(key(KeyCode::Char('s')), &mut jobs); // Latency
        app.key(key(KeyCode::Char('s')), &mut jobs); // Speed
        let sorted = screen(&mut app, 120, 32);
        assert!(sorted.contains("sort (speed)"), "{sorted}");
        assert!(sorted.contains("copilot:grok-4.7"), "{sorted}");

        // Tools tab shows weighted Avg + Total duration alongside failure highlights.
        app.key(key(KeyCode::Right), &mut jobs);
        let text = screen(&mut app, 120, 32);
        assert!(text.contains("[Tools]"), "{text}");
        assert!(text.contains("Avg") && text.contains("Total"), "{text}");
        assert!(text.contains("1.9s"), "{text}");
        assert!(text.contains("Edit") && text.contains("801") && text.contains("55ms"), "{text}");
        assert!(text.contains("Write") && text.contains("108"), "{text}");
        assert!(
            text.contains("Worth a look   LSP failed 11 of 18 calls"),
            "{text}"
        );

        // Projects tab shows Avg request latency and full workspace footer.
        app.key(key(KeyCode::Right), &mut jobs);
        let text = screen(&mut app, 120, 32);
        assert!(text.contains("[Projects]"), "{text}");
        assert!(text.contains("/work/bob-rs"), "{text}");
        assert!(text.contains("2.4s"), "{text}");
        assert!(text.contains("/work/ofbot"), "{text}");

        // 'r' cycles range through 7d -> 30d -> 90d -> AllTime, and Esc closes cleanly.
        app.key(key(KeyCode::Char('r')), &mut jobs);
        assert_eq!(app.stats.as_ref().unwrap().range, Range::Days7);
        app.key(key(KeyCode::Char('r')), &mut jobs);
        assert_eq!(app.stats.as_ref().unwrap().range, Range::Days30);
        app.key(key(KeyCode::Char('r')), &mut jobs);
        assert_eq!(app.stats.as_ref().unwrap().range, Range::Days90);
        app.key(
            KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Press),
            &mut jobs,
        );
        assert!(app.stats.is_none());
        assert!(jobs.is_empty(), "no StopThread or command spawned on Esc");
    }
}
