fn draw_tools(
    frame: &mut Frame,
    view: &mut StatsView,
    stats: &Stats,
    area: Rect,
    hits: &mut Vec<Hit>,
) {
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    let tools = grouped_tools(&stats.tools);
    if tools.is_empty() {
        frame.render_widget(
            Paragraph::new(" No tool calls recorded in this range.").style(dim),
            area,
        );
        return;
    }

    let max_calls = tools.iter().map(|t| t.calls).max().unwrap_or(1).max(1);
    let name_col = 18usize.min(width / 3).max(10);
    let bar_col = width.saturating_sub(name_col + 28).clamp(8, 34);
    let header = format!(
        "   {:<name_col$} {:<bar_col$} {:>8} {:>8} {:>6}",
        "Tool", "Calls", "", "Failed", "Rate"
    );
    frame.render_widget(
        Paragraph::new(fit_text(&header, width))
            .style(Style::default().fg(Palette::HEADING()).add_modifier(Modifier::BOLD)),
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
        let (failed_str, rate_str, fail_color) = if item.failed == 0 {
            (String::new(), String::new(), Palette::DIM())
        } else {
            let pct = item.failed as f64 * 100.0 / item.calls.max(1) as f64;
            let color = if pct >= 20.0 {
                Palette::ERROR()
            } else if pct >= 5.0 {
                Palette::WARN()
            } else {
                Palette::DIM()
            };
            (commas(item.failed), pct_col(item.failed, item.calls), color)
        };
        let spans = vec![
            Span::styled(
                marker,
                Style::default()
                    .fg(Palette::ACCENT())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{name}{name_pad} "),
                if selected { bold().bg(bg) } else { text().bg(bg) },
            ),
            Span::styled(
                format!("{bar}{bar_pad}"),
                Style::default().fg(Palette::ACCENT()).bg(bg),
            ),
            Span::styled(format!(" {:>8}", commas(item.calls)), text().bg(bg)),
            Span::styled(
                format!(" {failed_str:>8}"),
                Style::default().fg(fail_color).bg(bg),
            ),
            Span::styled(
                format!(" {rate_str:>6}"),
                Style::default().fg(fail_color).bg(bg),
            ),
        ];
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
        notable.sort_by_key(|t| {
            std::cmp::Reverse((t.failed * 1000 / t.calls.max(1), t.failed))
        });
        notable.truncate(3);
        let footer_y = area.bottom().saturating_sub(1);
        let footer = if !notable.is_empty() {
            let parts: Vec<String> = notable
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    if i == 0 {
                        format!("{} failed {} of {} calls", safe(&t.name), commas(t.failed), commas(t.calls))
                    } else {
                        format!("{} {} of {}", safe(&t.name), commas(t.failed), commas(t.calls))
                    }
                })
                .collect();
            Line::from(vec![
                Span::styled("   Worth a look   ", Style::default().fg(Palette::WARN())),
                Span::styled(
                    fit_text(&parts.join(" · "), width.saturating_sub(18)),
                    dim,
                ),
            ])
        } else if more_below {
            Line::styled("   ↓ more", Style::default().fg(Palette::FAINT()))
        } else {
            Line::default()
        };
        frame.render_widget(Paragraph::new(footer), Rect::new(area.x, footer_y, area.width, 1));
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
    if stats.projects.is_empty() {
        frame.render_widget(
            Paragraph::new(" No active projects in this range.").style(dim),
            area,
        );
        return;
    }

    let total_req: u64 = stats.projects.iter().map(|p| p.requests).sum();
    let max_req = stats
        .projects
        .iter()
        .map(|p| p.requests)
        .max()
        .unwrap_or(1)
        .max(1);
    let bar_col = 12usize;
    let proj_col = width.saturating_sub(bar_col + 47).clamp(16, 40);
    let header = format!(
        "   {:<proj_col$} {:>8} {:>9} {:<bar_col$} {:>6} {:>8}  Last active",
        "Project", "Sessions", "Requests", "", "Share", "Tokens"
    );
    frame.render_widget(
        Paragraph::new(fit_text(&header, width))
            .style(Style::default().fg(Palette::HEADING()).add_modifier(Modifier::BOLD)),
        row(area, 0),
    );

    let list_h = area.height.saturating_sub(1) as usize;
    view.projects.clamp(stats.projects.len());
    let window = view.projects.window(stats.projects.len(), list_h.max(1));
    for (row_offset, idx) in window.enumerate() {
        let y = area.y + 1 + row_offset as u16;
        if y >= area.bottom() {
            break;
        }
        let item: &ProjectStats = &stats.projects[idx];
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
        let spans = vec![
            Span::styled(
                marker,
                Style::default()
                    .fg(Palette::ACCENT())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label}{pad}"),
                if selected { bold().bg(bg) } else { text().bg(bg) },
            ),
            Span::styled(format!(" {:>8}", commas(item.sessions)), text().bg(bg)),
            Span::styled(format!(" {:>9} ", commas(item.requests)), text().bg(bg)),
            Span::styled(
                format!("{bar}{bar_pad}"),
                Style::default().fg(Palette::ACCENT()).bg(bg),
            ),
            Span::styled(format!(" {share:>6}"), dim.bg(bg)),
            Span::styled(format!(" {:>8}", compact_num(item.tokens)), text().bg(bg)),
            Span::styled(format!("  {active}"), dim.bg(bg)),
        ];
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            row_rect,
        );
    }
}

fn draw_sessions(
    frame: &mut Frame,
    view: &mut StatsView,
    stats: &Stats,
    area: Rect,
    hits: &mut Vec<Hit>,
) {
    let width = area.width as usize;
    let dim = Style::default().fg(Palette::DIM());
    let faint = Style::default().fg(Palette::FAINT());

    let filter_row = row(area, 0);
    hits.push(Hit {
        area: filter_row,
        action: HitAction::StatsFilter,
    });
    let mut filter_spans = vec![Span::styled("   Filter: ", dim)];
    if view.filtering {
        filter_spans.push(Span::styled(safe(&view.query), text()));
        filter_spans.push(Span::styled("▌", Style::default().fg(Palette::ACCENT())));
    } else if !view.query.is_empty() {
        filter_spans.push(Span::styled(safe(&view.query), text()));
    } else {
        filter_spans.push(Span::styled("/ to filter", faint));
    }
    if let Some(project) = &view.project_filter {
        filter_spans.push(Span::styled(
            format!("   [project: {}]", project_leaf(project)),
            Style::default().fg(Palette::ACCENT()),
        ));
    }
    let sort_label = format!("sorted by {}", view.sort.label());
    let left_w: usize = filter_spans.iter().map(Span::width).sum();
    if left_w + 2 + sort_label.width() <= width {
        filter_spans.push(Span::raw(" ".repeat(width - left_w - sort_label.width())));
        filter_spans.push(Span::styled(sort_label, faint));
    }
    frame.render_widget(Paragraph::new(Line::from(filter_spans)), filter_row);

    let sessions = filtered_sessions(stats, &view.query, view.project_filter.as_deref(), view.sort);
    if sessions.is_empty() {
        frame.render_widget(
            Paragraph::new("   No matching sessions.").style(dim),
            row(area, 2),
        );
        return;
    }

    let proj_col = 14usize;
    let title_col = width.saturating_sub(proj_col + 39).clamp(12, 60);
    let header = format!(
        "     {:<13} {:<proj_col$} {:<title_col$} {:>8} {:>9}",
        "Last active", "Project", "Title", "Prompts", "Requests"
    );
    if area.height >= 3 {
        frame.render_widget(
            Paragraph::new(fit_text(&header, width))
                .style(Style::default().fg(Palette::HEADING()).add_modifier(Modifier::BOLD)),
            row(area, 2),
        );
    }

    let list_top = area.y.saturating_add(3);
    let detail_h = u16::from(area.height >= 6) * 2;
    let list_bottom = area.bottom().saturating_sub(detail_h);
    let list_h = list_bottom.saturating_sub(list_top) as usize;
    view.sessions.clamp(sessions.len());
    let window = view.sessions.window(sessions.len(), list_h.max(1));
    for (row_offset, idx) in window.enumerate() {
        let y = list_top + row_offset as u16;
        if y >= list_bottom {
            break;
        }
        let item = sessions[idx];
        let selected = view.sessions.selected == idx;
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
        let marker = if selected { "   › " } else { "     " };
        let stamp = fit_text(&timestamp_label(item.last_active, stats.today), 13);
        let stamp_pad = " ".repeat(13usize.saturating_sub(stamp.width()));
        let proj = fit_text(&project_leaf(&item.workspace), proj_col);
        let proj_pad = " ".repeat(proj_col.saturating_sub(proj.width()));
        let title_raw = if item.title.trim().is_empty() {
            "Untitled"
        } else {
            item.title.as_str()
        };
        let title = fit_text(&single_line(title_raw), title_col);
        let title_pad = " ".repeat(title_col.saturating_sub(title.width()));
        let spans = vec![
            Span::styled(
                marker,
                Style::default()
                    .fg(Palette::ACCENT())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{stamp}{stamp_pad} "), dim.bg(bg)),
            Span::styled(format!("{proj}{proj_pad} "), dim.bg(bg)),
            Span::styled(
                format!("{title}{title_pad}"),
                if selected { bold().bg(bg) } else { text().bg(bg) },
            ),
            Span::styled(format!(" {:>8}", commas(item.prompts)), text().bg(bg)),
            Span::styled(format!(" {:>9}", commas(item.requests)), text().bg(bg)),
        ];
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(bg)),
            row_rect,
        );
    }

    if detail_h > 0 {
        if let Some(selected) = sessions.get(view.sessions.selected) {
            let detail = format!(
                "   {} · {} tokens · {} {} · {} {} · id {}",
                project_short(&selected.workspace),
                compact_num(selected.tokens),
                commas(selected.agents),
                plural(selected.agents, "agent", "agents"),
                commas(selected.prompts),
                plural(selected.prompts, "prompt", "prompts"),
                &selected.id.0[..selected.id.0.len().min(8)],
            );
            frame.render_widget(
                Paragraph::new(fit_text(&detail, width)).style(dim),
                Rect::new(area.x, area.bottom() - 1, area.width, 1),
            );
        }
    }
}

fn grouped_tools(raw: &[ToolStats]) -> Vec<ToolStats> {
    let mut map: std::collections::BTreeMap<String, (u64, u64)> = std::collections::BTreeMap::new();
    for tool in raw {
        let (title, _) = tool_render::display(&tool.name, &serde_json::Value::Null);
        let entry = map.entry(title).or_default();
        entry.0 += tool.calls;
        entry.1 += tool.failed;
    }
    let mut list: Vec<ToolStats> = map
        .into_iter()
        .map(|(name, (calls, failed))| ToolStats {
            name,
            calls,
            failed,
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

fn filtered_sessions<'a>(
    stats: &'a Stats,
    query: &str,
    project: Option<&str>,
    sort: Sort,
) -> Vec<&'a SessionStats> {
    let needle = query.trim().to_lowercase();
    let mut out: Vec<&SessionStats> = stats
        .session_list
        .iter()
        .filter(|s| project.is_none_or(|p| s.workspace == p))
        .filter(|s| {
            needle.is_empty()
                || s.title.to_lowercase().contains(&needle)
                || s.workspace.to_lowercase().contains(&needle)
                || s.id.0.to_lowercase().contains(&needle)
        })
        .collect();
    match sort {
        Sort::Recent => out.sort_by_key(|s| std::cmp::Reverse(s.last_active)),
        Sort::Requests => out.sort_by_key(|s| std::cmp::Reverse((s.requests, s.last_active))),
        Sort::Tokens => out.sort_by_key(|s| std::cmp::Reverse((s.tokens, s.last_active))),
        Sort::Prompts => out.sort_by_key(|s| std::cmp::Reverse((s.prompts, s.last_active))),
    }
    out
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
        |t| format!("{} ({} {})", safe(&t.name), commas(t.calls), plural(t.calls, "call", "calls")),
    );

    vec![
        ("Streak", streak_str),
        ("Active", active_str),
        ("Busiest", busiest_str),
        ("Peak hour", peak_str),
        ("Model", top_model),
        ("Project", top_project),
        ("Tool", top_tool),
    ]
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

fn row(area: Rect, index: u16) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(index),
        area.width,
        u16::from(index < area.height),
    )
}

fn total_input(usage: &bob_types::Usage) -> u64 {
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

fn timestamp_label(local_secs: i64, today: i64) -> String {
    let day = local_secs.div_euclid(86_400);
    let rem = local_secs.rem_euclid(86_400);
    let hh = rem / 3_600;
    let mm = (rem % 3_600) / 60;
    if day == today {
        format!("today {hh:02}:{mm:02}")
    } else {
        let (_, m, d) = civil_from_days(day);
        format!("{} {d} {hh:02}:{mm:02}", month_name(m))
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
    use crate::ui::{render::draw, state::App, state::Reply};
    use bob_kernel::{SessionId, ThreadId, ThreadState, ThreadSummary, View};
    use bob_types::Usage;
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
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 1_540_000_000,
            },
            activity: vec![
                (today - 2, 2, 10),
                (today - 1, 14, 25),
                (today, 2, 40),
            ],
            models: vec![
                ModelStats {
                    model: "copilot:claude-opus-5.5".into(),
                    requests: 6_340,
                    failed: 180,
                    usage: Usage {
                        input_tokens: 100_000_000,
                        output_tokens: 19_500_000,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 1_540_000_000,
                    },
                },
                ModelStats {
                    model: "copilot:grok-4.7".into(),
                    requests: 25,
                    failed: 0,
                    usage: Usage::default(),
                },
            ],
            tools: vec![
                ToolStats {
                    name: "bash".into(),
                    calls: 2_930,
                    failed: 69,
                },
                ToolStats {
                    name: "edit_file".into(),
                    calls: 600,
                    failed: 50,
                },
                ToolStats {
                    name: "multi_edit".into(),
                    calls: 201,
                    failed: 19,
                },
                ToolStats {
                    name: "write_file".into(),
                    calls: 80,
                    failed: 5,
                },
                ToolStats {
                    name: "create_file".into(),
                    calls: 28,
                    failed: 2,
                },
                ToolStats {
                    name: "lsp".into(),
                    calls: 18,
                    failed: 11,
                },
            ],
            projects: vec![
                ProjectStats {
                    workspace: "/work/bob-rs".into(),
                    sessions: 11,
                    requests: 5_322,
                    tokens: 1_410_000_000,
                    last_active: today * 86_400 + 43_320,
                },
                ProjectStats {
                    workspace: "/work/ofbot".into(),
                    sessions: 1,
                    requests: 581,
                    tokens: 160_000_000,
                    last_active: (today - 5) * 86_400 + 83_640,
                },
            ],
            session_list: vec![
                SessionStats {
                    id: SessionId("a094b7f7-5e4b-4cd7-b02c-f0ffa02b7f32".into()),
                    title: "Fix looping summarized context stream bug".into(),
                    workspace: "/work/bob-rs".into(),
                    last_active: today * 86_400 + 43_320,
                    prompts: 147,
                    requests: 4_817,
                    tokens: 1_300_000_000,
                    agents: 17,
                },
                SessionStats {
                    id: SessionId("11111111-2222-3333-4444-555555555555".into()),
                    title: "Build openfront bot".into(),
                    workspace: "/work/ofbot".into(),
                    last_active: (today - 5) * 86_400 + 83_640,
                    prompts: 120,
                    requests: 581,
                    tokens: 160_000_000,
                    agents: 4,
                },
            ],
        }
    }

    #[test]
    fn civil_calendar_and_weekday_match_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday(0), 3); // Thu
        assert_eq!(civil_from_days(20_797), (2026, 12, 10));
        assert_eq!(weekday(20_797), 3); // Thu Dec 10, 2026
    }

    #[tokio::test]
    async fn stats_renders_full_screen_tabs_filters_projects_and_never_resumes() {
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

        // Overview covers the entire frame (no sidebar or composer chrome).
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("[Overview]"), "{text}");
        assert!(text.contains("6,365 model requests"), "{text}");
        assert!(text.contains("93.9% from cache"), "{text}");
        assert!(text.contains("3 days, best 3"), "{text}");
        assert!(text.contains("Peak hour   2 am"), "{text}");
        assert!(!text.contains("Enter resume"), "{text}");

        // Models tab
        app.key(key(KeyCode::Right), &mut jobs);
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("[Models]"), "{text}");
        assert!(text.contains("copilot:claude-opus-5.5"), "{text}");
        assert!(text.contains("23 launched"), "{text}");

        // Tools tab groups Edit and Write and highlights high-failure tools.
        app.key(key(KeyCode::Right), &mut jobs);
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("[Tools]"), "{text}");
        assert!(text.contains("Edit"), "{text}");
        assert!(text.contains("801"), "{text}");
        assert!(text.contains("Write"), "{text}");
        assert!(text.contains("108"), "{text}");
        assert!(text.contains("Worth a look   LSP failed 11 of 18 calls"), "{text}");

        // Projects tab -> select second project -> Enter jumps to Sessions filtered to ofbot.
        app.key(key(KeyCode::Right), &mut jobs);
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("[Projects]"), "{text}");
        app.key(key(KeyCode::Down), &mut jobs);
        app.key(key(KeyCode::Enter), &mut jobs);
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("[Sessions]"), "{text}");
        assert!(text.contains("[project: ofbot]"), "{text}");
        assert!(text.contains("Build openfront bot"), "{text}");
        assert!(!text.contains("Fix looping summarized"), "{text}");

        // Enter on Sessions does NOT resume or close; 'c' clears project filter; '/' filters by text.
        app.key(key(KeyCode::Enter), &mut jobs);
        assert!(app.stats.is_some());
        app.key(key(KeyCode::Char('c')), &mut jobs);
        app.key(key(KeyCode::Char('/')), &mut jobs);
        app.paste("looping\n");
        app.key(key(KeyCode::Enter), &mut jobs);
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("Fix looping summarized"), "{text}");
        assert!(!text.contains("Build openfront bot"), "{text}");

        // 'r' cycles range and Esc closes /stats without queuing any StopThread job.
        app.key(key(KeyCode::Char('r')), &mut jobs);
        assert_eq!(app.stats.as_ref().unwrap().range, Range::Days7);
        app.key(
            KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Press),
            &mut jobs,
        );
        assert!(app.stats.is_none());
        assert!(jobs.is_empty(), "no StopThread or command spawned on Esc");
    }
}
