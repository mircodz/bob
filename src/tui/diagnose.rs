use bob::kernel::Diagnosis;

/// The current state of the session's integrations, for the report.
pub(super) struct Integration {
    pub line: String,
    pub problem: Option<String>,
}

/// A plain-text health report: what bob measured in this session, then likely causes.
pub(super) fn report(
    diagnosis: &Diagnosis,
    model: &str,
    context: Option<(usize, usize)>,
    integrations: &[Integration],
) -> String {
    let mut lines = vec![format!(
        "Diagnosis · bob {} · {}",
        env!("BOB_VERSION"),
        std::env::consts::OS
    )];
    lines.push(format!(
        "Session   {} {} · {} held · {} unknown outcomes · {} waiting for approval",
        diagnosis.threads,
        plural(diagnosis.threads, "thread", "threads"),
        diagnosis.held_threads,
        diagnosis.unknown_operations,
        diagnosis.pending_approvals
    ));
    let percent = context.map(|(used, window)| used * 100 / window.max(1));
    lines.push(match (context, percent) {
        (Some((used, window)), Some(percent)) => format!(
            "Model     {model} · context {percent}% ({} of {} tokens)",
            tokens(used),
            tokens(window)
        ),
        _ => format!("Model     {model}"),
    });
    lines.push(format!(
        "Requests  {} model requests · {} failed · {} retried · {} tool calls",
        diagnosis.model_requests,
        diagnosis.failed_model_requests,
        diagnosis.retries,
        diagnosis.tool_calls
    ));
    let first = percentiles(&diagnosis.first_output_ms);
    let whole = percentiles(&diagnosis.request_ms);
    lines.push(match (first, whole) {
        (Some((first_median, first_p90)), Some((whole_median, whole_p90))) => format!(
            "Timing    first output {} median, {} p90 · whole request {} median, {} p90 · last {} requests",
            duration(first_median),
            duration(first_p90),
            duration(whole_median),
            duration(whole_p90),
            diagnosis.request_ms.len()
        ),
        (None, Some((median, p90))) => format!(
            "Timing    whole request {} median, {} p90 · last {} requests",
            duration(median),
            duration(p90),
            diagnosis.request_ms.len()
        ),
        _ => "Timing    no timed model requests yet".into(),
    });
    for (index, (name, detail, took)) in diagnosis.slow_tools.iter().enumerate() {
        lines.push(format!(
            "{}{name} {}{}",
            if index == 0 {
                "Slowest   "
            } else {
                "          "
            },
            duration(*took),
            if detail.is_empty() {
                String::new()
            } else {
                format!(" · {detail}")
            }
        ));
    }
    if !diagnosis.failing_tools.is_empty() {
        lines.push(format!(
            "Failing   {}",
            diagnosis
                .failing_tools
                .iter()
                .map(|(name, count)| format!("{name} {count}"))
                .collect::<Vec<_>>()
                .join(" · ")
        ));
    }
    if let Some(problem) = &diagnosis.last_problem {
        lines.push(format!("Last problem  {}", one_line(problem)));
    }
    if let Some(database) = &diagnosis.database {
        lines.push(format!(
            "Database  {database} · {}",
            size(diagnosis.database_bytes)
        ));
    }
    lines.extend(
        integrations
            .iter()
            .map(|integration| integration.line.clone()),
    );

    let mut causes = Vec::new();
    if diagnosis.unknown_operations > 0 {
        causes.push(format!(
            "{} tool {} ended with an unknown outcome, so the thread waits for you. Check what it touched, then send a message to continue.",
            diagnosis.unknown_operations,
            plural(diagnosis.unknown_operations, "call", "calls")
        ));
    }
    if diagnosis.pending_approvals > 0 {
        causes.push(format!(
            "{} tool {} waiting for your approval.",
            diagnosis.pending_approvals,
            plural(diagnosis.pending_approvals, "call is", "calls are")
        ));
    }
    if diagnosis.failed_model_requests > 0 || diagnosis.retries >= 3 {
        causes.push(format!(
            "The provider was unreliable: {} failed and {} retried model requests{}.",
            diagnosis.failed_model_requests,
            diagnosis.retries,
            diagnosis
                .last_problem
                .as_deref()
                .map(|problem| format!("; latest: {}", one_line(problem)))
                .unwrap_or_default()
        ));
    }
    if let Some((_, p90)) = first.filter(|(_, p90)| *p90 > 30_000) {
        causes.push(if percent.is_some_and(|percent| percent >= 40) {
            format!(
                "Slow first output ({} p90) with a large context; /compact makes requests smaller and faster to start.",
                duration(p90)
            )
        } else {
            format!(
                "Slow first output ({} p90) even with a small context; the provider itself is slow right now.",
                duration(p90)
            )
        });
    }
    if let Some(percent) = percent.filter(|percent| *percent >= 80) {
        causes.push(format!(
            "Context is {percent}% full; /compact frees space before it has to happen mid-turn."
        ));
    }
    causes.extend(
        integrations
            .iter()
            .filter_map(|integration| integration.problem.clone()),
    );
    lines.push(String::new());
    if causes.is_empty() {
        lines.push("No problems found in this session.".into());
    } else {
        lines.push("Likely causes".into());
        lines.extend(causes.into_iter().map(|cause| format!("• {cause}")));
    }
    lines.join("\n")
}

/// Median and 90th percentile of sorted samples.
fn percentiles(sorted: &[u64]) -> Option<(u64, u64)> {
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    (!sorted.is_empty()).then(|| (at(0.5), at(0.9)))
}

fn duration(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms}ms"),
        1_000..=59_999 => format!("{:.1}s", ms as f64 / 1000.0),
        60_000..=3_599_999 => format!("{}m{:02}s", ms / 60_000, ms / 1000 % 60),
        _ => format!("{}h{:02}m", ms / 3_600_000, ms / 60_000 % 60),
    }
}

fn tokens(count: usize) -> String {
    match count {
        0..=999 => count.to_string(),
        1_000..=999_999 => format!("{}k", count / 1000),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=1_023 => format!("{bytes} B"),
        1_024..=1_048_575 => format!("{} KB", bytes / 1024),
        1_048_576..=1_073_741_823 => format!("{} MB", bytes / 1_048_576),
        _ => format!("{:.1} GB", bytes as f64 / 1_073_741_824.0),
    }
}

fn plural<'a>(count: u64, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 {
        one
    } else {
        many
    }
}

/// Recovery entries put a summary on the first line and the error after it.
fn one_line(text: &str) -> String {
    let joined = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    match joined.char_indices().nth(200) {
        Some((end, _)) => format!("{}…", &joined[..end]),
        None => joined,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_healthy_session_says_so_and_a_troubled_one_names_its_causes() {
        let healthy = Diagnosis {
            threads: 1,
            model_requests: 4,
            first_output_ms: vec![900, 1_200, 1_500, 2_000],
            request_ms: vec![4_000, 5_000, 6_000, 61_000],
            ..Default::default()
        };
        let text = report(&healthy, "copilot:model", Some((20_000, 200_000)), &[]);
        assert!(text.contains("context 10% (20k of 200k tokens)"), "{text}");
        assert!(
            text.contains("first output 1.5s median, 2.0s p90 · whole request 6.0s median, 1m01s p90 · last 4 requests"),
            "{text}"
        );
        assert!(
            text.ends_with("No problems found in this session."),
            "{text}"
        );

        let troubled = Diagnosis {
            threads: 2,
            held_threads: 1,
            unknown_operations: 1,
            failed_model_requests: 2,
            retries: 9,
            first_output_ms: vec![45_000],
            request_ms: vec![90_000],
            slow_tools: vec![("bash".into(), "cargo test".into(), 190_000)],
            failing_tools: vec![("edit_file".into(), 3)],
            last_problem: Some(
                "Model request failed\nprovider stream failed: error decoding response body".into(),
            ),
            ..Default::default()
        };
        let mcp = Integration {
            line: "MCP       kusto · Failed".into(),
            problem: Some("MCP server kusto failed: connection refused".into()),
        };
        let text = report(&troubled, "copilot:model", Some((170_000, 200_000)), &[mcp]);
        for expected in [
            "Slowest   bash 3m10s · cargo test",
            "Failing   edit_file 3",
            "Last problem  Model request failed · provider stream failed: error decoding response body",
            "• 1 tool call ended with an unknown outcome",
            "• The provider was unreliable: 2 failed and 9 retried model requests; latest: Model request failed",
            "• Slow first output (45.0s p90) with a large context; /compact",
            "• Context is 85% full",
            "• MCP server kusto failed: connection refused",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
    }
}
