import React, { useEffect, useMemo, useState } from "react";
import {
  Activity,
  Clock,
  Cpu,
  Flame,
  FolderGit2,
  Layers,
  Loader2,
  PieChart,
  Wrench,
} from "lucide-react";
import { api } from "../api/tauri";
import type { Stats } from "../types/bob";
import {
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
      return "Run";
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
    case "workflow":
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

export const StatsView: React.FC = () => {
  const [days, setDays] = useState<number | null>(30);
  const [stats, setStats] = useState<Stats | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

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
    const busiestLabel = busiestDay
      ? new Date(busiestDay[0] * 86400 * 1000).toLocaleDateString("en-US", {
          weekday: "short",
          month: "short",
          day: "numeric",
          timeZone: "UTC",
        })
      : "—";

    const maxHour = Math.max(1, ...hours);
    let peakHourIdx = -1;
    for (let h = 0; h < 24; h++) {
      if (hours[h] > 0 && (peakHourIdx < 0 || hours[h] > hours[peakHourIdx])) {
        peakHourIdx = h;
      }
    }

    // 52-week heatmap aligned Sun -> Sat
    const numWeeks = 52;
    const todayDow = new Date(stats.today * 86400 * 1000).getUTCDay();
    const endOfWeek = stats.today + (6 - todayDow);
    const start = endOfWeek - numWeeks * 7 + 1;
    let maxHeat = 1;
    for (let d = start; d <= stats.today; d++) {
      const c = allDays.get(d) ?? 0;
      if (c > maxHeat) maxHeat = c;
    }

    const weeks: Array<
      Array<{ day: number; count: number; level: string; dateStr: string; future: boolean }>
    > = [];
    const monthLabels: Array<{ col: number; label: string }> = [];
    let lastMonth = -1;

    for (let w = 0; w < numWeeks; w++) {
      const col: Array<{
        day: number;
        count: number;
        level: string;
        dateStr: string;
        future: boolean;
      }> = [];
      const firstDay = start + w * 7;
      const firstDate = new Date(firstDay * 86400 * 1000);
      const m = firstDate.getUTCMonth();
      if (m !== lastMonth) {
        lastMonth = m;
        monthLabels.push({
          col: w,
          label: firstDate.toLocaleDateString("en-US", { month: "short", timeZone: "UTC" }),
        });
      }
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

    // Group tools under human titles matching TUI /stats
    const groupedMap = new Map<string, { name: string; calls: number; failed: number }>();
    let totalFailedTools = 0;
    for (const t of stats.tools) {
      totalFailedTools += t.failed;
      const label = groupToolLabel(t.name);
      const prev = groupedMap.get(label);
      if (prev) {
        prev.calls += t.calls;
        prev.failed += t.failed;
      } else {
        groupedMap.set(label, { name: label, calls: t.calls, failed: t.failed });
      }
    }
    const groupedTools = Array.from(groupedMap.values()).sort(
      (a, b) => b.calls - a.calls || b.failed - a.failed
    );

    return {
      weeks,
      monthLabels,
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
  const toolFailPct =
    stats.tool_calls > 0
      ? ((derived.totalFailedTools / stats.tool_calls) * 100).toFixed(1)
      : "0.0";

  const maxModelReq = Math.max(1, ...stats.models.map((m) => m.requests));
  const totalModelReq = Math.max(
    1,
    stats.models.reduce((acc, m) => acc + m.requests, 0)
  );
  const maxToolCalls = Math.max(1, ...derived.groupedTools.map((t) => t.calls));
  const maxProjectReq = Math.max(1, ...stats.projects.map((p) => p.requests));
  const totalProjectReq = Math.max(
    1,
    stats.projects.reduce((acc, p) => acc + p.requests, 0)
  );

  const tokenSegments = [
    {
      label: "Cache read",
      value: usage.cache_read_input_tokens,
      color: "var(--green)",
    },
    {
      label: "Cache write",
      value: usage.cache_creation_input_tokens,
      color: "var(--accent)",
    },
    {
      label: "Uncached input",
      value: usage.input_tokens,
      color: "var(--amber)",
    },
    {
      label: "Output",
      value: usage.output_tokens,
      color: "var(--text-2)",
    },
  ];

  return (
    <div className="stats-scroll">
      <div className="stats-container">
        <div className="stats-header">
          <div>
            <h1 className="stats-title">Usage & Telemetry</h1>
            <p className="stats-sub">
              {stats.sessions.toLocaleString()} sessions · {stats.prompts.toLocaleString()} prompts ·{" "}
              {stats.agents.toLocaleString()} agents
            </p>
          </div>
          <div className="mode-segmented">
            {RANGES.map((r) => (
              <button
                key={r.label}
                type="button"
                className={`mode-btn ${days === r.days ? "active" : ""}`}
                onClick={() => setDays(r.days)}
              >
                {r.label}
              </button>
            ))}
          </div>
        </div>

        {/* KPI Row */}
        <div className="kpi-grid">
          <div className="kpi-card">
            <div className="kpi-label">
              <span>Total Tokens</span>
              <Cpu size={14} color="var(--text-3)" />
            </div>
            <div className="kpi-value">{formatTokens(totalTokens)}</div>
            <div className="kpi-meta">
              {cacheHitPct}% cache hit · {formatTokens(usage.output_tokens)} out
            </div>
          </div>

          <div className="kpi-card">
            <div className="kpi-label">
              <span>Model Requests</span>
              <Activity size={14} color="var(--text-3)" />
            </div>
            <div className="kpi-value">{stats.requests.toLocaleString()}</div>
            <div className="kpi-meta">{stats.compactions.toLocaleString()} compactions</div>
          </div>

          <div className="kpi-card">
            <div className="kpi-label">
              <span>Tool Calls</span>
              <Wrench size={14} color="var(--text-3)" />
            </div>
            <div className="kpi-value">{stats.tool_calls.toLocaleString()}</div>
            <div className="kpi-meta">
              {derived.totalFailedTools.toLocaleString()} failed ({toolFailPct}%)
            </div>
          </div>

          <div className="kpi-card">
            <div className="kpi-label">
              <span>Streak</span>
              <Flame size={14} color="var(--text-3)" />
            </div>
            <div className="kpi-value">{derived.currentStreak}d</div>
            <div className="kpi-meta">
              Best {derived.bestStreak}d · {derived.activeDays}/{derived.spanDays} active days
            </div>
          </div>
        </div>

        {/* 52-Week Activity Calendar */}
        <div className="panel-card">
          <div className="panel-card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <Layers size={14} color="var(--text-2)" />
              Activity (Last 52 Weeks)
            </span>
            <span className="heatmap-legend">
              <span>Less</span>
              <span className="heatmap-cell" />
              <span className="heatmap-cell l1" />
              <span className="heatmap-cell l2" />
              <span className="heatmap-cell l3" />
              <span className="heatmap-cell l4" />
              <span>More</span>
            </span>
          </div>
          <div className="heatmap-scroll">
            <div className="heatmap-calendar">
              <div className="heatmap-months">
                {derived.monthLabels.map((m) => (
                  <span
                    key={`${m.col}-${m.label}`}
                    className="heatmap-month-label"
                    style={{ gridColumnStart: m.col + 1 }}
                  >
                    {m.label}
                  </span>
                ))}
              </div>
              <div className="heatmap-body">
                <div className="heatmap-days">
                  <span />
                  <span>Mon</span>
                  <span />
                  <span>Wed</span>
                  <span />
                  <span>Fri</span>
                  <span />
                </div>
                <div className="heatmap-grid">
                  {derived.weeks.flatMap((week) =>
                    week.map((cell) => (
                      <div
                        key={cell.day}
                        className={`heatmap-cell ${cell.level} ${cell.future ? "future" : ""}`}
                        title={
                          cell.future
                            ? undefined
                            : `${cell.dateStr}: ${cell.count} ${cell.count === 1 ? "request" : "requests"}`
                        }
                      />
                    ))
                  )}
                </div>
              </div>
            </div>
          </div>
          <div className="stats-facts-bar">
            <span>
              Busiest day <strong>{derived.busiestLabel}</strong>
            </span>
            <span>
              Peak hour <strong>{derived.peakHourLabel}</strong>
            </span>
            <span>
              Active <strong>{derived.activeDays}</strong> of {derived.spanDays} days
            </span>
          </div>
        </div>

        {/* Time of Day + Token Breakdown */}
        <div className="stats-two-col">
          <div className="panel-card">
            <div className="panel-card-title">
              <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <Clock size={14} color="var(--text-2)" />
                Activity by Hour
              </span>
              <span className="mono" style={{ fontSize: 11.5, color: "var(--text-3)", fontWeight: 400 }}>
                Peak {derived.peakHourLabel}
              </span>
            </div>
            <div className="hour-chart">
              {derived.hours.map((count, h) => {
                const pct = count === 0 ? 0 : Math.max(8, Math.round((count / derived.maxHour) * 100));
                return (
                  <div
                    key={h}
                    className="hour-col"
                    title={`${formatHour(h)}: ${count.toLocaleString()} requests`}
                  >
                    <div className="hour-bar-wrap">
                      <div
                        className={`hour-bar ${count === 0 ? "empty" : ""}`}
                        style={{ height: count === 0 ? "3px" : `${pct}%` }}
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

          <div className="panel-card">
            <div className="panel-card-title">
              <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <PieChart size={14} color="var(--text-2)" />
                Token Breakdown
              </span>
              <span className="mono" style={{ fontSize: 11.5, color: "var(--green-text)", fontWeight: 500 }}>
                {cacheHitPct}% cached
              </span>
            </div>
            <div className="stacked-bar">
              {tokenSegments.map((seg) => {
                const pct = totalTokens > 0 ? (seg.value / totalTokens) * 100 : 0;
                if (pct <= 0) return null;
                return (
                  <div
                    key={seg.label}
                    style={{ width: `${Math.max(1, pct)}%`, background: seg.color }}
                    title={`${seg.label}: ${formatTokens(seg.value)} (${pct.toFixed(1)}%)`}
                  />
                );
              })}
            </div>
            <div className="token-legend-grid">
              {tokenSegments.map((seg) => {
                const pct = totalTokens > 0 ? ((seg.value / totalTokens) * 100).toFixed(1) : "0.0";
                return (
                  <div key={seg.label} className="token-legend-row">
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 7 }}>
                      <span
                        style={{
                          width: 7,
                          height: 7,
                          borderRadius: 2,
                          background: seg.color,
                          flexShrink: 0,
                        }}
                      />
                      <span style={{ color: "var(--text-2)" }}>{seg.label}</span>
                    </span>
                    <span className="mono" style={{ color: "var(--text)" }}>
                      {formatTokens(seg.value)}{" "}
                      <span style={{ color: "var(--text-3)", fontSize: 11 }}>({pct}%)</span>
                    </span>
                  </div>
                );
              })}
            </div>
          </div>
        </div>

        {/* Models + Tools */}
        <div className="stats-two-col">
          <div className="panel-card">
            <div className="panel-card-title">
              <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <Cpu size={14} color="var(--text-2)" />
                Models
              </span>
            </div>
            {stats.models.slice(0, 8).map((m) => {
              const mIn =
                m.usage.input_tokens +
                m.usage.cache_creation_input_tokens +
                m.usage.cache_read_input_tokens;
              const mTotal = mIn + m.usage.output_tokens;
              const share = Math.round((m.requests / totalModelReq) * 100);
              return (
                <div key={m.model} className="bar-row">
                  <div className="bar-row-top">
                    <span className="mono">{shortModelName(m.model)}</span>
                    <span className="mono" style={{ color: "var(--text-3)", fontSize: 11.5 }}>
                      {m.requests.toLocaleString()} req ({share}%) · {formatTokens(mTotal)}
                      {m.failed > 0 ? (
                        <span style={{ color: "var(--red-text)" }}> · {m.failed} err</span>
                      ) : null}
                    </span>
                  </div>
                  <div className="bar-track">
                    <div
                      className="bar-fill"
                      style={{ width: `${Math.max(3, (m.requests / maxModelReq) * 100)}%` }}
                    />
                  </div>
                </div>
              );
            })}
            {stats.models.length === 0 && (
              <div style={{ color: "var(--text-3)", fontSize: 12.5 }}>No requests recorded</div>
            )}
          </div>

          <div className="panel-card">
            <div className="panel-card-title">
              <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <Wrench size={14} color="var(--text-2)" />
                Tools
              </span>
            </div>
            {derived.groupedTools.slice(0, 8).map((t) => (
              <div key={t.name} className="bar-row">
                <div className="bar-row-top">
                  <span style={{ fontWeight: 500 }}>{t.name}</span>
                  <span className="mono" style={{ color: "var(--text-3)", fontSize: 11.5 }}>
                    {t.calls.toLocaleString()} calls
                    {t.failed > 0 ? (
                      <span style={{ color: "var(--red-text)" }}> · {t.failed} err</span>
                    ) : null}
                  </span>
                </div>
                <div className="bar-track">
                  <div
                    className="bar-fill secondary"
                    style={{ width: `${Math.max(3, (t.calls / maxToolCalls) * 100)}%` }}
                  />
                </div>
              </div>
            ))}
            {derived.groupedTools.length === 0 && (
              <div style={{ color: "var(--text-3)", fontSize: 12.5 }}>No tool calls recorded</div>
            )}
          </div>
        </div>

        {/* Workspaces / Projects */}
        <div className="panel-card">
          <div className="panel-card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <FolderGit2 size={14} color="var(--text-2)" />
              Projects
            </span>
            <span className="mono" style={{ fontSize: 11.5, color: "var(--text-3)", fontWeight: 400 }}>
              {stats.projects.length} {stats.projects.length === 1 ? "workspace" : "workspaces"}
            </span>
          </div>
          {stats.projects.slice(0, 10).map((p) => {
            const share = Math.round((p.requests / totalProjectReq) * 100);
            return (
              <div key={p.workspace} className="bar-row">
                <div className="bar-row-top">
                  <span className="mono" title={p.workspace}>
                    {workspaceName(p.workspace)}
                  </span>
                  <span className="mono" style={{ color: "var(--text-3)", fontSize: 11.5 }}>
                    {p.sessions} sess · {p.requests.toLocaleString()} req ({share}%) ·{" "}
                    {formatTokens(p.tokens)} · {formatRelativeTime(p.last_active)}
                  </span>
                </div>
                <div className="bar-track">
                  <div
                    className="bar-fill"
                    style={{ width: `${Math.max(3, (p.requests / maxProjectReq) * 100)}%` }}
                  />
                </div>
              </div>
            );
          })}
          {stats.projects.length === 0 && (
            <div style={{ color: "var(--text-3)", fontSize: 12.5 }}>No active projects</div>
          )}
        </div>
      </div>
    </div>
  );
};
