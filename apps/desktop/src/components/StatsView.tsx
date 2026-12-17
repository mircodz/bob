import React, { useEffect, useMemo, useState } from "react";
import {
  BarChart3,
  Clock,
  Cpu,
  Flame,
  FolderGit2,
  Layers,
  Loader2,
  Wrench,
} from "lucide-react";
import { api } from "../api/tauri";
import type { Stats } from "../types/bob";
import {
  formatDuration,
  formatRelativeTime,
  formatTokens,
  shortModelName,
  workspaceName,
} from "../utils/format";

const RANGES: Array<{ label: string; days: number | null }> = [
  { label: "7d", days: 7 },
  { label: "30d", days: 30 },
  { label: "90d", days: 90 },
  { label: "All time", days: null },
];

const MODEL_COLORS = [
  "var(--accent)",
  "var(--stat-purple)",
  "var(--green)",
  "var(--amber)",
  "var(--stat-cyan)",
  "var(--stat-pink)",
  "var(--text-3)",
];

function groupToolLabel(name: string): string {
  switch (name) {
    case "read_file":
    case "project_instructions":
      return "Read";
    case "edit_file":
    case "multi_edit":
    case "rename_symbol":
    case "code_action":
      return "Edit";
    case "write_file":
    case "create_file":
      return "Write";
    case "bash":
      return "Run (bash)";
    case "grep":
      return "Search";
    case "glob":
      return "Find";
    case "list_dir":
      return "List";
    case "lsp":
      return "LSP";
    case "explore":
      return "Explore";
    case "task":
    case "spawn_agent":
    case "read_agent":
    case "stop_agent":
    case "list_agents":
      return "Agents";
    case "web_search":
    case "web_fetch":
      return "Web";
    case "todo_write":
      return "Tasks";
    case "memory":
      return "Memory";
    default: {
      const clean = name.replace(/_/g, " ");
      return clean.charAt(0).toUpperCase() + clean.slice(1);
    }
  }
}

function formatHour(h: number): string {
  if (h === 0) return "12 am";
  if (h < 12) return `${h} am`;
  if (h === 12) return "12 pm";
  return `${h - 12} pm`;
}

function formatDayShort(dayNum: number): string {
  return new Date(dayNum * 86400 * 1000).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });
}

function formatMsCompact(ms?: number | null): string {
  if (ms === null || ms === undefined) return "—";
  return formatDuration(ms);
}

export const StatsView: React.FC = () => {
  const [days, setDays] = useState<number | null>(30);
  const [stats, setStats] = useState<Stats | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [chartMetric, setChartMetric] = useState<"requests" | "tokens">("requests");
  const [isolatedModel, setIsolatedModel] = useState<string | null>(null);
  const [hoveredBucket, setHoveredBucket] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    api
      .getStats(days)
      .then((res) => {
        if (alive) setStats(res);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [days]);

  const derived = useMemo(() => {
    if (!stats) return null;

    const allDays = new Map<number, number>();
    const hours = new Array<number>(24).fill(0);
    const floor = days !== null ? stats.today - days + 1 : null;

    for (const [day, hour, count] of stats.activity) {
      if (day <= stats.today) {
        allDays.set(day, (allDays.get(day) ?? 0) + count);
        if ((floor === null || day >= floor) && hour >= 0 && hour < 24) {
          hours[hour] += count;
        }
      }
    }

    // Current streak
    let currentStreak = 0;
    let cursor = (allDays.get(stats.today) ?? 0) > 0 ? stats.today : stats.today - 1;
    while ((allDays.get(cursor) ?? 0) > 0) {
      currentStreak += 1;
      cursor -= 1;
    }

    // Best streak
    const sortedDays = Array.from(allDays.entries())
      .filter(([, c]) => c > 0)
      .sort((a, b) => a[0] - b[0]);
    let bestStreak = 0;
    let runLen = 0;
    let prevDay = -Infinity;
    for (const [d] of sortedDays) {
      runLen = d === prevDay + 1 ? runLen + 1 : 1;
      prevDay = d;
      if (runLen > bestStreak) bestStreak = runLen;
    }

    // Active days & busiest day in selected range
    const rangedDays = sortedDays.filter(([d]) => floor === null || d >= floor);
    const spanDays =
      days !== null
        ? days
        : rangedDays.length > 0
          ? Math.max(1, stats.today - rangedDays[0][0] + 1)
          : 1;
    let busiestDay: [number, number] | null = null;
    for (const entry of rangedDays) {
      if (!busiestDay || entry[1] > busiestDay[1]) busiestDay = entry;
    }
    const busiestLabel = busiestDay ? formatDayShort(busiestDay[0]) : "—";

    const maxHour = Math.max(1, ...hours);
    let peakHourIdx = -1;
    for (let h = 0; h < 24; h++) {
      if (hours[h] > 0 && (peakHourIdx < 0 || hours[h] > hours[peakHourIdx])) {
        peakHourIdx = h;
      }
    }

    // Model palette (top 6 models get dedicated colors, remainder collapse to "Other")
    const sortedModels = [...stats.models].sort(
      (a, b) => b.requests - a.requests || b.failed - a.failed
    );
    const topModelIds = sortedModels.slice(0, 6).map((m) => m.model);
    const modelColorMap = new Map<string, string>();
    topModelIds.forEach((id, idx) => {
      modelColorMap.set(id, MODEL_COLORS[idx % (MODEL_COLORS.length - 1)]);
    });
    const hasOtherModels = sortedModels.length > 6;
    const legendModels: Array<{ id: string; label: string; color: string }> = topModelIds.map(
      (id, idx) => ({
        id,
        label: shortModelName(id),
        color: MODEL_COLORS[idx % (MODEL_COLORS.length - 1)],
      })
    );
    if (hasOtherModels) {
      legendModels.push({
        id: "__other__",
        label: `Other (${sortedModels.length - 6})`,
        color: MODEL_COLORS[MODEL_COLORS.length - 1],
      });
    }

    // Build stacked daily (or weekly if All-time > 90d) series by model
    const rawModelActivity = stats.model_activity ?? [];
    const minActivityDay =
      rawModelActivity.length > 0
        ? Math.min(...rawModelActivity.map((r) => r.day))
        : stats.today - 29;
    const startDay =
      days !== null ? stats.today - days + 1 : Math.min(minActivityDay, stats.today);
    const totalDaysSpan = Math.max(1, stats.today - startDay + 1);
    const bucketSize = totalDaysSpan > 90 ? 7 : 1;
    const numBuckets = Math.ceil(totalDaysSpan / bucketSize);

    const buckets: Array<{
      key: string;
      label: string;
      startDay: number;
      endDay: number;
      byModel: Map<string, { requests: number; tokens: number }>;
    }> = [];
    for (let i = 0; i < numBuckets; i++) {
      const bStart = startDay + i * bucketSize;
      const bEnd = Math.min(stats.today, bStart + bucketSize - 1);
      const label =
        bucketSize === 1
          ? bStart === stats.today
            ? "Today"
            : formatDayShort(bStart)
          : `${formatDayShort(bStart)} – ${formatDayShort(bEnd)}`;
      buckets.push({
        key: `${bStart}-${bEnd}`,
        label,
        startDay: bStart,
        endDay: bEnd,
        byModel: new Map(),
      });
    }

    for (const row of rawModelActivity) {
      if (row.day < startDay || row.day > stats.today) continue;
      const idx = Math.floor((row.day - startDay) / bucketSize);
      const bucket = buckets[idx];
      if (!bucket) continue;
      const key = modelColorMap.has(row.model) ? row.model : "__other__";
      const prev = bucket.byModel.get(key) ?? { requests: 0, tokens: 0 };
      prev.requests += row.requests;
      prev.tokens += row.tokens;
      bucket.byModel.set(key, prev);
    }

    // 26-week compact heatmap aligned Sun -> Sat (cleanly fits in 2-col card)
    const numWeeks = 26;
    const todayDow = new Date(stats.today * 86400 * 1000).getUTCDay();
    const endOfWeek = stats.today + (6 - todayDow);
    const heatStart = endOfWeek - numWeeks * 7 + 1;
    let maxHeat = 1;
    for (let d = heatStart; d <= stats.today; d++) {
      const c = allDays.get(d) ?? 0;
      if (c > maxHeat) maxHeat = c;
    }
    const weeks: Array<
      Array<{ day: number; count: number; level: string; dateStr: string; future: boolean }>
    > = [];
    for (let w = 0; w < numWeeks; w++) {
      const col: Array<{
        day: number;
        count: number;
        level: string;
        dateStr: string;
        future: boolean;
      }> = [];
      const firstDay = heatStart + w * 7;
      for (let dow = 0; dow < 7; dow++) {
        const d = firstDay + dow;
        const future = d > stats.today;
        const count = future ? 0 : (allDays.get(d) ?? 0);
        const ratio = count / maxHeat;
        const level =
          future || count === 0
            ? ""
            : ratio < 0.25
              ? "l1"
              : ratio < 0.55
                ? "l2"
                : ratio < 0.85
                  ? "l3"
                  : "l4";
        const dateStr = new Date(d * 86400 * 1000).toISOString().slice(0, 10);
        col.push({ day: d, count, level, dateStr, future });
      }
      weeks.push(col);
    }

    // Group tools under human titles with weighted average duration
    const groupedMap = new Map<
      string,
      {
        name: string;
        calls: number;
        failed: number;
        totalMs: number;
        timedCalls: number;
      }
    >();
    let totalFailedTools = 0;
    for (const t of stats.tools) {
      totalFailedTools += t.failed;
      const label = groupToolLabel(t.name);
      const prev = groupedMap.get(label);
      const tMs = t.total_duration_ms ?? 0;
      const tCalls = t.timed_calls ?? 0;
      if (prev) {
        prev.calls += t.calls;
        prev.failed += t.failed;
        prev.totalMs += tMs;
        prev.timedCalls += tCalls;
      } else {
        groupedMap.set(label, {
          name: label,
          calls: t.calls,
          failed: t.failed,
          totalMs: tMs,
          timedCalls: tCalls,
        });
      }
    }
    const groupedTools = Array.from(groupedMap.values())
      .map((g) => ({
        name: g.name,
        calls: g.calls,
        failed: g.failed,
        avgMs: g.timedCalls > 0 ? Math.round(g.totalMs / g.timedCalls) : null,
      }))
      .sort((a, b) => b.calls - a.calls || b.failed - a.failed);

    const totalFailedModels = stats.models.reduce((acc, m) => acc + m.failed, 0);

    return {
      weeks,
      hours,
      maxHour,
      peakHourLabel: peakHourIdx >= 0 ? formatHour(peakHourIdx) : "—",
      currentStreak,
      bestStreak,
      activeDays: rangedDays.length,
      spanDays,
      busiestLabel,
      groupedTools,
      totalFailedTools,
      totalFailedModels,
      sortedModels,
      modelColorMap,
      legendModels,
      buckets,
      bucketSize,
    };
  }, [days, stats]);

  if (loading && !stats) {
    return (
      <div className="empty-state">
        <Loader2 size={22} color="var(--accent)" className="spin" />
        <div>Loading usage analytics…</div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="empty-state">
        <div style={{ color: "var(--red-text)" }}>{error}</div>
      </div>
    );
  }

  if (!stats || !derived) return null;

  const { usage } = stats;
  const totalInput =
    usage.input_tokens + usage.cache_creation_input_tokens + usage.cache_read_input_tokens;
  const totalTokens = totalInput + usage.output_tokens;
  const cacheHitPct =
    totalInput > 0 ? ((usage.cache_read_input_tokens / totalInput) * 100).toFixed(1) : "0.0";
  const modelAttempts = stats.requests + derived.totalFailedModels;
  const modelFailPct =
    modelAttempts > 0 ? ((derived.totalFailedModels / modelAttempts) * 100).toFixed(1) : "0.0";
  const toolFailPct =
    stats.tool_calls > 0
      ? ((derived.totalFailedTools / stats.tool_calls) * 100).toFixed(1)
      : "0.0";
  const maxToolCalls = Math.max(1, ...derived.groupedTools.map((t) => t.calls));

  // Compute max height across active chart buckets
  const bucketTotals = derived.buckets.map((b) => {
    let sum = 0;
    for (const m of derived.legendModels) {
      if (isolatedModel && isolatedModel !== m.id) continue;
      const cell = b.byModel.get(m.id);
      if (cell) sum += chartMetric === "requests" ? cell.requests : cell.tokens;
    }
    return sum;
  });
  const maxBucketVal = Math.max(1, ...bucketTotals);

  const axisIndices =
    derived.buckets.length <= 5
      ? derived.buckets.map((_, i) => i)
      : [
          0,
          Math.floor((derived.buckets.length - 1) * 0.25),
          Math.floor((derived.buckets.length - 1) * 0.5),
          Math.floor((derived.buckets.length - 1) * 0.75),
          derived.buckets.length - 1,
        ];

  const tokenSegments = [
    { label: "Cache read", value: usage.cache_read_input_tokens, color: "var(--green)" },
    { label: "Cache write", value: usage.cache_creation_input_tokens, color: "var(--accent)" },
    { label: "Uncached", value: usage.input_tokens, color: "var(--amber)" },
    { label: "Output", value: usage.output_tokens, color: "var(--text-2)" },
  ];

  const topToolShare =
    derived.groupedTools.length > 0 && stats.tool_calls > 0
      ? `${Math.round((derived.groupedTools[0].calls / stats.tool_calls) * 100)}% ${derived.groupedTools[0].name}`
      : null;

  return (
    <div className="stats-scroll">
      <div className="stats-container">
        <div className="stats-header">
          <div>
            <h1 className="stats-title">Usage &amp; Activity</h1>
            <p className="stats-sub">
              {stats.sessions.toLocaleString()} sessions · {stats.prompts.toLocaleString()} prompts
              {" · "}
              {stats.agents.toLocaleString()} subagents
            </p>
          </div>
          <div className="mode-segmented">
            {RANGES.map((r) => (
              <button
                key={r.label}
                type="button"
                className={`mode-btn ${days === r.days ? "active" : ""}`}
                onClick={() => {
                  setDays(r.days);
                  setIsolatedModel(null);
                  setHoveredBucket(null);
                }}
              >
                {r.label}
              </button>
            ))}
          </div>
        </div>

        {/* KPI Strip */}
        <div className="kpi-grid">
          <div className="kpi-card">
            <div className="kpi-label">
              <span>Total Tokens</span>
              <span className="stat-pill green mono">{cacheHitPct}% cached</span>
            </div>
            <div className="kpi-value mono">{formatTokens(totalTokens)}</div>
            <div className="kpi-meta">
              <strong>{formatTokens(usage.cache_read_input_tokens)}</strong> cache read ·{" "}
              <strong>{formatTokens(usage.output_tokens)}</strong> out
            </div>
          </div>

          <div className="kpi-card">
            <div className="kpi-label">
              <span>Model Requests</span>
              <span className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
                {modelFailPct}% fail
              </span>
            </div>
            <div className="kpi-value mono">{stats.requests.toLocaleString()}</div>
            <div className="kpi-meta">
              Avg <strong>{formatMsCompact(stats.avg_request_ms)}</strong> · TTFT{" "}
              <strong>{formatMsCompact(stats.avg_first_output_ms)}</strong> ·{" "}
              {stats.compactions.toLocaleString()} compact
            </div>
          </div>

          <div className="kpi-card">
            <div className="kpi-label">
              <span>Tool Calls</span>
              <span className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
                {toolFailPct}% fail
              </span>
            </div>
            <div className="kpi-value mono">{stats.tool_calls.toLocaleString()}</div>
            <div className="kpi-meta">
              Avg <strong>{formatMsCompact(stats.avg_tool_ms)}</strong>
              {topToolShare ? ` · ${topToolShare}` : ""}
            </div>
          </div>

          <div className="kpi-card">
            <div className="kpi-label">
              <span>Active Cadence</span>
              <span className="stat-pill accent mono">
                <Flame size={10} />
                {derived.currentStreak}d streak
              </span>
            </div>
            <div className="kpi-value mono">
              {derived.activeDays} / {derived.spanDays}d
            </div>
            <div className="kpi-meta">
              Best <strong>{derived.bestStreak}d</strong> · Peak{" "}
              <strong>{derived.peakHourLabel}</strong>
            </div>
          </div>
        </div>

        {/* Stacked Activity by Model */}
        <div className="panel-card">
          <div className="panel-card-title stats-model-chart-head">
            <span className="stats-chart-title-wrap">
              <BarChart3 size={14} color="var(--text-2)" />
              <span>Activity by Model</span>
              <span className="stats-hover-readout mono">
                {hoveredBucket ??
                  (derived.bucketSize > 1
                    ? "Weekly buckets · click a model to isolate"
                    : "Daily · click a model to isolate")}
              </span>
            </span>
            <div className="stats-chart-controls">
              <div className="stat-legend">
                {derived.legendModels.map((m) => (
                  <button
                    key={m.id}
                    type="button"
                    className={`stat-legend-chip ${
                      isolatedModel && isolatedModel !== m.id ? "dim" : ""
                    }`}
                    onClick={() =>
                      setIsolatedModel((prev) => (prev === m.id ? null : m.id))
                    }
                  >
                    <span className="stat-dot" style={{ background: m.color }} />
                    <span className="mono">{m.label}</span>
                  </button>
                ))}
              </div>
              <div className="mode-segmented">
                <button
                  type="button"
                  className={`mode-btn ${chartMetric === "requests" ? "active" : ""}`}
                  onClick={() => setChartMetric("requests")}
                >
                  Requests
                </button>
                <button
                  type="button"
                  className={`mode-btn ${chartMetric === "tokens" ? "active" : ""}`}
                  onClick={() => setChartMetric("tokens")}
                >
                  Tokens
                </button>
              </div>
            </div>
          </div>

          {derived.buckets.length > 0 && derived.legendModels.length > 0 ? (
            <>
              <div className="stacked-daily-chart">
                {derived.buckets.map((bucket, idx) => {
                  const total = bucketTotals[idx];
                  const hPct =
                    total === 0 ? 0 : Math.max(4, Math.round((total / maxBucketVal) * 100));
                  const breakdownParts: string[] = [];
                  for (const m of derived.legendModels) {
                    if (isolatedModel && isolatedModel !== m.id) continue;
                    const cell = bucket.byModel.get(m.id);
                    const val = cell
                      ? chartMetric === "requests"
                        ? cell.requests
                        : cell.tokens
                      : 0;
                    if (val > 0) {
                      breakdownParts.push(
                        `${m.label} ${
                          chartMetric === "requests"
                            ? val.toLocaleString()
                            : formatTokens(val)
                        }`
                      );
                    }
                  }
                  const tip =
                    breakdownParts.length > 0
                      ? `${bucket.label}: ${breakdownParts.join(" · ")}`
                      : `${bucket.label}: no activity`;
                  return (
                    <div
                      key={bucket.key}
                      className="stacked-daily-col"
                      title={tip}
                      onMouseEnter={() => setHoveredBucket(tip)}
                      onMouseLeave={() => setHoveredBucket(null)}
                    >
                      {total > 0 ? (
                        <div className="stacked-daily-stack" style={{ height: `${hPct}%` }}>
                          {derived.legendModels.map((m) => {
                            if (isolatedModel && isolatedModel !== m.id) return null;
                            const cell = bucket.byModel.get(m.id);
                            const val = cell
                              ? chartMetric === "requests"
                                ? cell.requests
                                : cell.tokens
                              : 0;
                            if (val <= 0) return null;
                            const segPct = Math.max(3, (val / total) * 100);
                            return (
                              <div
                                key={m.id}
                                className="stacked-daily-seg"
                                style={{ height: `${segPct}%`, background: m.color }}
                              />
                            );
                          })}
                        </div>
                      ) : (
                        <div className="stacked-daily-empty" />
                      )}
                    </div>
                  );
                })}
              </div>
              <div className="stacked-daily-axis mono">
                {axisIndices.map((idx, pos) => (
                  <span key={`${idx}-${pos}`}>{derived.buckets[idx]?.label ?? ""}</span>
                ))}
              </div>
            </>
          ) : (
            <div className="stats-empty-note">
              No timed model requests recorded in this range yet.
            </div>
          )}
        </div>

        {/* Models Table — Volume, Latency & Cache Efficiency */}
        <div className="panel-card">
          <div className="panel-card-title">
            <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
              <Cpu size={14} color="var(--text-2)" />
              Models — Volume, Latency &amp; Cache Efficiency
            </span>
            <span className="mono" style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
              TTFT = first output · Speed = output tok/s
            </span>
          </div>
          {derived.sortedModels.length > 0 ? (
            <div className="stat-table-wrap">
              <table className="stat-table">
                <thead>
                  <tr>
                    <th>Model</th>
                    <th className="num">Requests</th>
                    <th className="num">Avg TTFT</th>
                    <th className="num">Avg Dur</th>
                    <th className="num">P95</th>
                    <th className="num">Speed</th>
                    <th className="num">Cache Hit</th>
                    <th className="num">Tokens</th>
                    <th className="num">Fail</th>
                  </tr>
                </thead>
                <tbody>
                  {derived.sortedModels.slice(0, 12).map((m) => {
                    const mIn =
                      m.usage.input_tokens +
                      m.usage.cache_creation_input_tokens +
                      m.usage.cache_read_input_tokens;
                    const mTotal = mIn + m.usage.output_tokens;
                    const mCachePct =
                      mIn > 0
                        ? `${((m.usage.cache_read_input_tokens / mIn) * 100).toFixed(1)}%`
                        : "—";
                    const attempts = m.requests + m.failed;
                    const failPct =
                      attempts > 0 ? ((m.failed / attempts) * 100).toFixed(1) : "0.0";
                    const colorKey = derived.modelColorMap.has(m.model) ? m.model : "__other__";
                    const dotColor =
                      derived.modelColorMap.get(m.model) ??
                      MODEL_COLORS[MODEL_COLORS.length - 1];
                    const isIsolated = isolatedModel === colorKey;
                    return (
                      <tr
                        key={m.model}
                        className={isIsolated ? "active" : ""}
                        style={{ cursor: "pointer" }}
                        onClick={() =>
                          setIsolatedModel((prev) => (prev === colorKey ? null : colorKey))
                        }
                        title={`${m.model} — click to isolate in chart above`}
                      >
                        <td>
                          <span className="stat-model-cell">
                            <span className="stat-dot" style={{ background: dotColor }} />
                            <span className="mono">{shortModelName(m.model)}</span>
                          </span>
                        </td>
                        <td className="num mono">{m.requests.toLocaleString()}</td>
                        <td className="num mono">{formatMsCompact(m.avg_first_output_ms)}</td>
                        <td className="num mono">{formatMsCompact(m.avg_duration_ms)}</td>
                        <td className="num mono">{formatMsCompact(m.p95_duration_ms)}</td>
                        <td className="num mono">
                          {m.output_tokens_per_sec
                            ? `${Math.round(m.output_tokens_per_sec)} t/s`
                            : "—"}
                        </td>
                        <td
                          className="num mono"
                          style={{ color: mIn > 0 ? "var(--green-text)" : "var(--text-3)" }}
                        >
                          {mCachePct}
                        </td>
                        <td className="num mono">{formatTokens(mTotal)}</td>
                        <td
                          className="num mono"
                          style={{
                            color: m.failed > 0 ? "var(--amber-text)" : "var(--text-3)",
                          }}
                        >
                          {failPct}%
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ) : (
            <div className="stats-empty-note">No model requests recorded.</div>
          )}
        </div>

        {/* Two-column: Tools (Calls + Avg Duration) & Activity Rhythm */}
        <div className="stats-two-col">
          <div className="panel-card">
            <div className="panel-card-title">
              <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
                <Wrench size={14} color="var(--text-2)" />
                Tools — Calls &amp; Avg Duration
              </span>
              <span className="mono" style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
                {stats.tool_calls.toLocaleString()} total
              </span>
            </div>
            {derived.groupedTools.length > 0 ? (
              <div className="stat-table-wrap">
                <table className="stat-table">
                  <thead>
                    <tr>
                      <th>Tool</th>
                      <th className="num">Calls</th>
                      <th className="num">Avg Time</th>
                      <th className="num">Fail</th>
                    </tr>
                  </thead>
                  <tbody>
                    {derived.groupedTools.slice(0, 9).map((t, idx) => {
                      const failPct =
                        t.calls > 0 ? ((t.failed / t.calls) * 100).toFixed(1) : "0.0";
                      const barColor =
                        MODEL_COLORS[idx % (MODEL_COLORS.length - 1)];
                      return (
                        <tr key={t.name}>
                          <td>
                            <div className="stat-micro-bar-wrap">
                              <span className="stat-tool-name">{t.name}</span>
                              <div className="stat-micro-track">
                                <div
                                  className="stat-micro-fill"
                                  style={{
                                    width: `${Math.max(4, (t.calls / maxToolCalls) * 100)}%`,
                                    background: barColor,
                                  }}
                                />
                              </div>
                            </div>
                          </td>
                          <td className="num mono">{t.calls.toLocaleString()}</td>
                          <td
                            className="num mono"
                            style={{
                              color:
                                (t.avgMs ?? 0) >= 1500
                                  ? "var(--amber-text)"
                                  : "var(--text-2)",
                            }}
                          >
                            {formatMsCompact(t.avgMs)}
                          </td>
                          <td
                            className="num mono"
                            style={{
                              color:
                                t.failed > 0 && (t.failed / Math.max(1, t.calls)) >= 0.03
                                  ? "var(--amber-text)"
                                  : "var(--text-3)",
                            }}
                          >
                            {failPct}%
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            ) : (
              <div className="stats-empty-note">No tool calls recorded.</div>
            )}
          </div>

          <div className="panel-card">
            <div className="panel-card-title">
              <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
                <Layers size={14} color="var(--text-2)" />
                Activity Rhythm
              </span>
              <span className="mono" style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
                Last 26w · Busiest {derived.busiestLabel}
              </span>
            </div>

            <div className="stat-mini-heatmap">
              {derived.weeks.map((week, wIdx) => (
                <div key={wIdx} className="stat-mini-hm-col">
                  {week.map((cell) => (
                    <div
                      key={cell.day}
                      className={`stat-mini-hm-cell ${cell.level} ${cell.future ? "future" : ""}`}
                      title={
                        cell.future
                          ? undefined
                          : `${cell.dateStr}: ${cell.count} ${cell.count === 1 ? "request" : "requests"}`
                      }
                    />
                  ))}
                </div>
              ))}
            </div>

            {/* Compact Hour of Day bar strip */}
            <div className="stat-sub-block">
              <div className="stat-sub-head">
                <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                  <Clock size={12} />
                  Time of day
                </span>
                <span className="mono">Peak {derived.peakHourLabel}</span>
              </div>
              <div className="hour-chart compact">
                {derived.hours.map((count, h) => {
                  const pct =
                    count === 0 ? 0 : Math.max(10, Math.round((count / derived.maxHour) * 100));
                  return (
                    <div
                      key={h}
                      className="hour-col"
                      title={`${formatHour(h)}: ${count.toLocaleString()} requests`}
                    >
                      <div className="hour-bar-wrap">
                        <div
                          className={`hour-bar ${count === 0 ? "empty" : ""}`}
                          style={{ height: count === 0 ? "2px" : `${pct}%` }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
              <div className="hour-axis mono">
                <span>12a</span>
                <span>6a</span>
                <span>12p</span>
                <span>6p</span>
                <span>11p</span>
              </div>
            </div>

            {/* Token Mix */}
            <div className="stat-sub-block">
              <div className="stat-sub-head">
                <span>Token mix</span>
                <span className="mono" style={{ color: "var(--green-text)" }}>
                  {cacheHitPct}% cache hit
                </span>
              </div>
              <div className="stat-split-bar">
                {tokenSegments.map((seg) => {
                  const pct = totalTokens > 0 ? (seg.value / totalTokens) * 100 : 0;
                  if (pct <= 0) return null;
                  return (
                    <div
                      key={seg.label}
                      className="stat-split-seg"
                      style={{ width: `${Math.max(1, pct)}%`, background: seg.color }}
                      title={`${seg.label}: ${formatTokens(seg.value)} (${pct.toFixed(1)}%)`}
                    />
                  );
                })}
              </div>
              <div className="stat-inline-legend mono">
                {tokenSegments.map((seg) => (
                  <span key={seg.label} className="stat-inline-legend-item">
                    <span className="stat-dot" style={{ background: seg.color }} />
                    <span>
                      {seg.label} {formatTokens(seg.value)}
                    </span>
                  </span>
                ))}
              </div>
            </div>
          </div>
        </div>

        {/* Projects Table */}
        <div className="panel-card">
          <div className="panel-card-title">
            <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
              <FolderGit2 size={14} color="var(--text-2)" />
              Projects
            </span>
            <span className="mono" style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
              {stats.projects.length}{" "}
              {stats.projects.length === 1 ? "workspace" : "workspaces"}
            </span>
          </div>
          {stats.projects.length > 0 ? (
            <div className="stat-table-wrap">
              <table className="stat-table">
                <thead>
                  <tr>
                    <th>Workspace</th>
                    <th className="num">Sessions</th>
                    <th className="num">Requests</th>
                    <th className="num">Avg Req</th>
                    <th className="num">Tokens</th>
                    <th className="num">Last Active</th>
                  </tr>
                </thead>
                <tbody>
                  {stats.projects.slice(0, 12).map((p) => (
                    <tr key={p.workspace}>
                      <td
                        className="mono"
                        style={{ color: "var(--text)", fontWeight: 560 }}
                        title={p.workspace}
                      >
                        {workspaceName(p.workspace)}
                      </td>
                      <td className="num mono">{p.sessions.toLocaleString()}</td>
                      <td className="num mono">{p.requests.toLocaleString()}</td>
                      <td className="num mono">{formatMsCompact(p.avg_request_ms)}</td>
                      <td className="num mono">{formatTokens(p.tokens)}</td>
                      <td className="num mono">{formatRelativeTime(p.last_active)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <div className="stats-empty-note">No active projects in this range.</div>
          )}
        </div>
      </div>
    </div>
  );
};
