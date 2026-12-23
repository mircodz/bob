import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ChevronDown,
  ChevronRight,
  Code2,
  Loader2,
  RefreshCw,
} from "lucide-react";
import { api } from "../api/tauri";
import type {
  SessionTrace,
  TraceManifestDto,
  TraceSpan,
  TraceTurn,
} from "../types/bob";
import {
  formatBytes,
  formatDuration,
  formatTokens,
  shortModelName,
} from "../utils/format";

interface SessionDiagnosticsViewProps {
  sessionId: string | null;
  sessionTitle?: string | null;
  initialThreadId?: string | null;
  initialOperationId?: string;
}

type TurnFilter = "all" | "slow" | "issues";

function formatMs(ms?: number | null): string {
  if (ms === null || ms === undefined) return "—";
  return formatDuration(ms);
}

export const SessionDiagnosticsView: React.FC<SessionDiagnosticsViewProps> = ({
  sessionId,
  sessionTitle,
  initialThreadId,
  initialOperationId,
}) => {
  const targetOperation = useRef(initialOperationId);
  const inspectorRef = useRef<HTMLDivElement>(null);
  const [threadOverride, setThreadOverride] = useState<{
    sessionId: string | null;
    threadId: string;
  } | null>(null);
  const effectiveThreadId =
    threadOverride && threadOverride.sessionId === sessionId
      ? threadOverride.threadId
      : (initialThreadId ?? null);

  const [trace, setTrace] = useState<SessionTrace | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<TurnFilter>("all");
  const [expandedTurns, setExpandedTurns] = useState<Set<number>>(new Set());
  const [selectedSpan, setSelectedSpan] = useState<{
    turnIndex: number;
    span: TraceSpan;
  } | null>(null);
  const selectedSpanRef = useRef(selectedSpan);
  selectedSpanRef.current = selectedSpan;
  const [manifest, setManifest] = useState<TraceManifestDto | null>(null);
  const [manifestLoading, setManifestLoading] = useState(false);
  const [manifestError, setManifestError] = useState<string | null>(null);
  const [showManifest, setShowManifest] = useState(false);

  const traceReqIdRef = useRef(0);
  const manifestReqIdRef = useRef(0);

  const loadTrace = useCallback(async () => {
    const reqId = ++traceReqIdRef.current;
    manifestReqIdRef.current += 1;
    if (!sessionId) {
      setTrace(null);
      setError(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const next = await api.getSessionTrace(sessionId, effectiveThreadId);
      if (traceReqIdRef.current !== reqId) return;
      setTrace(next);
      const target = targetOperation.current;
      let picked: { turnIndex: number; span: TraceSpan } | null = null;
      for (let i = next.turns.length - 1; i >= 0 && !picked; i--) {
        const turn = next.turns[i];
        for (let j = turn.spans.length - 1; j >= 0; j--) {
          if (target ? turn.spans[j].operation_id === target : turn.spans[j].kind !== "tool") {
            picked = { turnIndex: turn.index, span: turn.spans[j] };
            break;
          }
        }
        if (!target && !picked && turn.spans.length > 0) {
          picked = { turnIndex: turn.index, span: turn.spans[turn.spans.length - 1] };
        }
      }
      setExpandedTurns(new Set(target && picked ? [picked.turnIndex] : []));
      setSelectedSpan(picked);
      setShowManifest(false);
      setManifest(null);
      setManifestError(null);
      setManifestLoading(false);
    } catch (e) {
      if (traceReqIdRef.current === reqId) {
        setError(String(e));
      }
    } finally {
      if (traceReqIdRef.current === reqId) {
        setLoading(false);
      }
    }
  }, [effectiveThreadId, sessionId]);

  useEffect(() => {
    void loadTrace();
  }, [loadTrace]);

  useEffect(() => {
    if (selectedSpan && selectedSpan.span.operation_id === targetOperation.current) {
      inspectorRef.current?.scrollIntoView({ block: "start" });
    }
  }, [selectedSpan]);

  const handleSelectSpan = useCallback((turnIndex: number, span: TraceSpan) => {
    targetOperation.current = undefined;
    manifestReqIdRef.current += 1;
    setSelectedSpan({ turnIndex, span });
    setShowManifest(false);
    setManifest(null);
    setManifestError(null);
    setManifestLoading(false);
  }, []);

  const handleToggleManifest = useCallback(async () => {
    const artifactId = selectedSpan?.span.manifest_artifact;
    if (!artifactId) return;
    if (showManifest) {
      setShowManifest(false);
      return;
    }
    setShowManifest(true);
    if (manifest && manifest.artifact_id === artifactId) {
      return;
    }
    const reqId = ++manifestReqIdRef.current;
    setManifestLoading(true);
    setManifestError(null);
    try {
      const data = await api.getTraceManifest(artifactId);
      if (
        manifestReqIdRef.current === reqId &&
        selectedSpanRef.current?.span.manifest_artifact === artifactId &&
        data.artifact_id === artifactId
      ) {
        setManifest(data);
      }
    } catch (e) {
      if (
        manifestReqIdRef.current === reqId &&
        selectedSpanRef.current?.span.manifest_artifact === artifactId
      ) {
        setManifestError(String(e));
      }
    } finally {
      if (manifestReqIdRef.current === reqId) {
        setManifestLoading(false);
      }
    }
  }, [manifest, selectedSpan, showManifest]);

  const derived = useMemo(() => {
    if (!trace) return null;
    const totalInput =
      trace.usage.input_tokens +
      trace.usage.cache_read_input_tokens +
      trace.usage.cache_creation_input_tokens;
    const cacheHitPct =
      totalInput > 0 ? (trace.usage.cache_read_input_tokens / totalInput) * 100 : null;

    const splitTotal = Math.max(
      1,
      trace.ttft_ms_total +
        trace.stream_ms_total +
        trace.tool_exec_ms_total +
        trace.wait_ms_total
    );
    const timeSplit = [
      {
        label: "TTFT",
        ms: trace.ttft_ms_total,
        pct: (trace.ttft_ms_total / splitTotal) * 100,
        color: "var(--amber)",
      },
      {
        label: "Stream",
        ms: trace.stream_ms_total,
        pct: (trace.stream_ms_total / splitTotal) * 100,
        color: "var(--accent)",
      },
      {
        label: "Tools",
        ms: trace.tool_exec_ms_total,
        pct: (trace.tool_exec_ms_total / splitTotal) * 100,
        color: "var(--green)",
      },
      {
        label: "Wait",
        ms: trace.wait_ms_total,
        pct: (trace.wait_ms_total / splitTotal) * 100,
        color: "var(--text-3)",
      },
    ];

    // Bucket requests into at most 40 bars so long sessions never overflow the 3-column chart cards.
    const MAX_BARS = 40;
    const reqs = trace.requests;
    const bucketSize = reqs.length > MAX_BARS ? Math.ceil(reqs.length / MAX_BARS) : 1;
    const requestBuckets: Array<{
      key: string;
      firstIdx: number;
      lastIdx: number;
      count: number;
      failed: boolean;
      failedCount: number;
      isCompact: boolean;
      totalMs: number;
      avgMs: number;
      ttftMs: number;
      cacheHitPct: number | null;
      minCacheHitPct: number | null;
      firstItem: (typeof reqs)[number];
    }> = [];
    for (let i = 0; i < reqs.length; i += bucketSize) {
      const slice = reqs.slice(i, i + bucketSize);
      const failedItems = slice.filter((r) => r.failed);
      const okItems = slice.filter((r) => !r.failed);
      const peakItem = slice.reduce((a, b) => (b.total_ms > a.total_ms ? b : a), slice[0]);
      const avgMs = Math.round(
        slice.reduce((acc, r) => acc + r.total_ms, 0) / Math.max(1, slice.length)
      );
      const ttftItems = okItems.length > 0 ? okItems : slice;
      const avgTtftMs = Math.round(
        ttftItems.reduce((acc, r) => acc + r.ttft_ms, 0) / Math.max(1, ttftItems.length)
      );
      const cacheItems = slice.filter((r) => r.cache_hit_pct !== null);
      const avgCache =
        cacheItems.length > 0
          ? cacheItems.reduce((acc, r) => acc + (r.cache_hit_pct ?? 0), 0) / cacheItems.length
          : null;
      const minCacheItem =
        cacheItems.length > 0
          ? cacheItems.reduce(
              (a, b) => ((b.cache_hit_pct ?? 100) < (a.cache_hit_pct ?? 100) ? b : a),
              cacheItems[0]
            )
          : slice[0];
      requestBuckets.push({
        key: `${slice[0].operation_id}-${slice.length}`,
        firstIdx: slice[0].index,
        lastIdx: slice[slice.length - 1].index,
        count: slice.length,
        failed: failedItems.length > 0,
        failedCount: failedItems.length,
        isCompact: slice.some((r) => r.is_compact),
        totalMs: peakItem.total_ms,
        avgMs,
        ttftMs: slice.length === 1 ? slice[0].ttft_ms : avgTtftMs,
        cacheHitPct: avgCache,
        minCacheHitPct: minCacheItem?.cache_hit_pct ?? null,
        firstItem: slice[0],
      });
    }

    const maxReqMs = Math.max(1, ...requestBuckets.map((b) => b.totalMs));
    const slowCount = trace.turns.filter((t) => t.total_ms >= 5000).length;
    const issueCount = trace.turns.filter((t) => t.errors > 0 || t.retries > 0).length;
    const filteredTurns = trace.turns.filter((t: TraceTurn) => {
      if (filter === "slow") return t.total_ms >= 5000;
      if (filter === "issues") return t.errors > 0 || t.retries > 0;
      return true;
    });

    return {
      cacheHitPct,
      timeSplit,
      splitTotal,
      maxReqMs,
      requestBuckets,
      bucketSize,
      slowCount,
      issueCount,
      filteredTurns,
    };
  }, [filter, trace]);

  if (!sessionId) {
    return (
      <div className="empty-state">
        <div style={{ fontWeight: 560, color: "var(--text)" }}>No session selected</div>
        <div style={{ fontSize: 12.2, color: "var(--text-3)" }}>
          Open any session (live or historical) to inspect request timings, cache hit trends, and
          turn-by-turn waterfalls.
        </div>
      </div>
    );
  }

  if (loading && !trace) {
    return (
      <div className="empty-state">
        <Loader2 size={20} color="var(--accent)" className="spin" />
        <div>Loading session trace…</div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="onboarding-error-box">
        <div>{error}</div>
        <div>
          <button type="button" className="btn-secondary" onClick={() => void loadTrace()}>
            <RefreshCw size={12} />
            <span>Retry</span>
          </button>
        </div>
      </div>
    );
  }

  if (!trace || !derived) return null;

  const toggleTurn = (turnIdx: number) => {
    setExpandedTurns((prev) => {
      const next = new Set(prev);
      if (next.has(turnIdx)) next.delete(turnIdx);
      else next.add(turnIdx);
      return next;
    });
  };

  const inner = (
    <div className="stats-container diag-container">
      {/* Header */}
      <div className="diag-head">
        <div className="diag-head-copy">
          <div className="diag-title-line">
            <Activity size={15} color="var(--accent)" />
            <h2 className="diag-title">
              Session Diagnostics
              {sessionTitle ? (
                <span className="diag-session-name"> — {sessionTitle}</span>
              ) : null}
            </h2>
          </div>
          <div className="diag-sub mono">
            {trace.model ? shortModelName(trace.model) : "—"} · {trace.turns.length}{" "}
            {trace.turns.length === 1 ? "turn" : "turns"} · {trace.total_requests} req ·{" "}
            {trace.total_tool_calls} tools
            {trace.database_bytes > 0 ? ` · db ${formatBytes(trace.database_bytes)}` : ""}
          </div>
          {targetOperation.current && !selectedSpan && (
            <div role="status">The requested operation is not in this trace.</div>
          )}
        </div>

        <div className="diag-head-actions">
          {trace.threads.length > 1 && (
            <select
              className="diag-thread-select mono"
              value={trace.thread_id}
              onChange={(e) => {
                targetOperation.current = undefined;
                setSelectedSpan(null);
                setTrace(null);
                setThreadOverride({ sessionId, threadId: e.target.value });
              }}
              title="Switch inspected thread (root or subagent)"
            >
              {trace.threads.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.is_root ? "root" : t.name || t.id.slice(0, 8)} ({t.requests} req ·{" "}
                  {t.tool_calls} tools)
                </option>
              ))}
            </select>
          )}
          <button
            type="button"
            className="btn-secondary"
            style={{ height: 27, fontSize: 11.6 }}
            disabled={loading}
            onClick={() => void loadTrace()}
          >
            {loading ? <Loader2 size={12} className="spin" /> : <RefreshCw size={12} />}
            <span>Refresh</span>
          </button>
        </div>
      </div>

      {/* Health Pills */}
      <div className="diag-pills-row mono">
        <span className={`stat-pill ${derived.cacheHitPct !== null && derived.cacheHitPct >= 70 ? "green" : ""}`}>
          {derived.cacheHitPct !== null
            ? `${derived.cacheHitPct.toFixed(1)}% cache hit`
            : "No cache data"}
        </span>
        <span className="stat-pill">P50 TTFT {formatMs(trace.p50_first_output_ms)}</span>
        <span className="stat-pill">P95 req {formatMs(trace.p95_request_ms)}</span>
        <span className="stat-pill">Wall {formatMs(trace.total_wall_ms)}</span>
        {trace.compactions > 0 && (
          <span className="stat-pill accent">
            {trace.compactions} {trace.compactions === 1 ? "compaction" : "compactions"}
          </span>
        )}
        {trace.retries > 0 && (
          <span className="stat-pill amber">
            {trace.retries} {trace.retries === 1 ? "retry" : "retries"}
          </span>
        )}
        {(trace.failed_requests > 0 || trace.failed_tool_calls > 0) && (
          <span className="stat-pill red">
            {trace.failed_requests + trace.failed_tool_calls}{" "}
            {trace.failed_requests + trace.failed_tool_calls === 1 ? "error" : "errors"}
          </span>
        )}
      </div>

      {/* 3-Chart Health Strip */}
      <div className="diag-charts-grid">
        {/* Chart 1: Where Time Went */}
        <div className="panel-card diag-chart-card">
          <div className="panel-card-title" style={{ marginBottom: 8 }}>
            <span>Where Time Went</span>
            <span className="mono" style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
              {formatMs(
                trace.ttft_ms_total +
                  trace.stream_ms_total +
                  trace.tool_exec_ms_total +
                  trace.wait_ms_total
              )}
            </span>
          </div>
          <div className="stat-split-bar" style={{ height: 12, marginBottom: 12 }}>
            {derived.timeSplit.map((seg) =>
              seg.ms > 0 ? (
                <div
                  key={seg.label}
                  className="stat-split-seg"
                  style={{ width: `${Math.max(1.5, seg.pct)}%`, background: seg.color }}
                  title={`${seg.label}: ${formatMs(seg.ms)} (${seg.pct.toFixed(0)}%)`}
                />
              ) : null
            )}
          </div>
          <div className="diag-split-legend">
            {derived.timeSplit.map((seg) => (
              <div key={seg.label} className="diag-split-item">
                <span className="stat-dot" style={{ background: seg.color }} />
                <span>{seg.label}</span>
                <strong className="mono">{formatMs(seg.ms)}</strong>
                <span className="mono diag-pct">({Math.round(seg.pct)}%)</span>
              </div>
            ))}
          </div>
        </div>

        {/* Chart 2: Latency per Request */}
        <div className="panel-card diag-chart-card">
          <div className="panel-card-title" style={{ marginBottom: 6 }}>
            <span>Latency per Request</span>
            <span className="mono" style={{ fontSize: 10.6, color: "var(--text-3)", fontWeight: 400 }}>
              {derived.bucketSize > 1
                ? `Peak / ${derived.bucketSize} req`
                : "TTFT · Stream · Fail"}
            </span>
          </div>
          {derived.requestBuckets.length > 0 ? (
            <>
              <div className="diag-spark-bars">
                {derived.requestBuckets.map((b) => {
                  const h = Math.max(8, Math.round((b.totalMs / derived.maxReqMs) * 100));
                  const ttftPct =
                    b.totalMs > 0 ? Math.min(100, Math.round((b.ttftMs / b.totalMs) * 100)) : 0;
                  const r = b.firstItem;
                  const tip =
                    b.count === 1
                      ? r.failed
                        ? `Req #${r.index} (T${r.turn_index}): failed after ${formatMs(r.total_ms)}${r.error ? ` — ${r.error}` : ""}`
                        : `Req #${r.index} (T${r.turn_index})${r.is_compact ? " [compact]" : ""}: TTFT ${formatMs(r.ttft_ms)} · Total ${formatMs(r.total_ms)}`
                      : `Reqs #${b.firstIdx}–#${b.lastIdx}: avg ${formatMs(b.avgMs)} · peak ${formatMs(b.totalMs)}${b.failedCount > 0 ? ` · ${b.failedCount} failed` : ""}`;
                  return (
                    <div key={b.key} className="diag-spark-col" title={tip}>
                      <span className="diag-spark-stack" style={{ height: `${h}%` }}>
                        {b.failed ? (
                          <span style={{ height: "100%", background: "var(--red)" }} />
                        ) : (
                          <>
                            <span style={{ height: `${ttftPct}%`, background: "var(--amber)" }} />
                            <span
                              style={{
                                height: `${Math.max(0, 100 - ttftPct)}%`,
                                background: b.isCompact
                                  ? "var(--stat-purple)"
                                  : "var(--accent)",
                              }}
                            />
                          </>
                        )}
                      </span>
                    </div>
                  );
                })}
              </div>
              <div className="stacked-daily-axis mono">
                <span>#1</span>
                {trace.requests.length > 2 && (
                  <span>#{Math.ceil(trace.requests.length / 2)}</span>
                )}
                {trace.requests.length > 1 && <span>#{trace.requests.length}</span>}
              </div>
            </>
          ) : (
            <div className="stats-empty-note">No model requests recorded.</div>
          )}
        </div>

        {/* Chart 3: Cache Hit per Request */}
        <div className="panel-card diag-chart-card">
          <div className="panel-card-title" style={{ marginBottom: 6 }}>
            <span>Cache Hit per Request</span>
            <span className="mono" style={{ fontSize: 10.6, color: "var(--text-3)", fontWeight: 400 }}>
              {derived.bucketSize > 1
                ? `Avg / ${derived.bucketSize} req`
                : "Spots cache misses"}
            </span>
          </div>
          {derived.requestBuckets.length > 0 ? (
            <>
              <div className="diag-spark-bars">
                {derived.requestBuckets.map((b) => {
                  const r = b.firstItem;
                  const hit = b.cacheHitPct !== null ? Math.round(b.cacheHitPct) : null;
                  const minHit = b.minCacheHitPct !== null ? Math.round(b.minCacheHitPct) : null;
                  const tip =
                    b.count === 1
                      ? r.failed
                        ? `Req #${r.index} (T${r.turn_index}): failed before usage`
                        : hit !== null
                          ? `Req #${r.index} (T${r.turn_index})${r.is_compact ? " [compact]" : ""}: ${hit}% cached (${formatTokens(r.cache_read_tokens)} read / ${formatTokens(r.input_tokens + r.cache_write_tokens)} uncached)`
                          : `Req #${r.index} (T${r.turn_index}): no token usage recorded`
                      : hit !== null
                        ? `Reqs #${b.firstIdx}–#${b.lastIdx}: avg ${hit}% cached${minHit !== null && minHit < hit ? ` · min ${minHit}%` : ""}`
                        : `Reqs #${b.firstIdx}–#${b.lastIdx}: no usage recorded`;
                  return (
                    <div key={b.key} className="diag-spark-col" title={tip}>
                      {b.failed && hit === null ? (
                        <span className="diag-spark-stack" style={{ height: "14%" }}>
                          <span style={{ height: "100%", background: "var(--red)" }} />
                        </span>
                      ) : hit !== null ? (
                        <span className="diag-spark-stack" style={{ height: "100%" }}>
                          <span style={{ height: `${hit}%`, background: "var(--green)" }} />
                          <span
                            style={{
                              height: `${Math.max(0, 100 - hit)}%`,
                              background: "var(--amber)",
                              opacity: 0.65,
                            }}
                          />
                        </span>
                      ) : (
                        <span className="diag-spark-stack" style={{ height: "10%" }}>
                          <span style={{ height: "100%", background: "var(--bg-hover)" }} />
                        </span>
                      )}
                    </div>
                  );
                })}
              </div>
              <div className="stacked-daily-axis mono">
                <span>#1</span>
                {trace.requests.length > 2 && (
                  <span>#{Math.ceil(trace.requests.length / 2)}</span>
                )}
                {trace.requests.length > 1 && <span>#{trace.requests.length}</span>}
              </div>
            </>
          ) : (
            <div className="stats-empty-note">No token usage recorded.</div>
          )}
        </div>
      </div>

      {/* Turn-by-Turn Waterfall */}
      <div className="panel-card">
        <div className="panel-card-title stats-model-chart-head">
          <span>Conversation Timeline (Turn Waterfall)</span>
          <div className="diag-filter-chips">
            <button
              type="button"
              className={`diag-chip ${filter === "all" ? "active" : ""}`}
              onClick={() => setFilter("all")}
            >
              All turns ({trace.turns.length})
            </button>
            <button
              type="button"
              className={`diag-chip ${filter === "slow" ? "active" : ""}`}
              onClick={() => setFilter("slow")}
            >
              Slow &gt;5s ({derived.slowCount})
            </button>
            <button
              type="button"
              className={`diag-chip ${filter === "issues" ? "active" : ""}`}
              onClick={() => setFilter("issues")}
            >
              Retries &amp; Errors ({derived.issueCount})
            </button>
          </div>
        </div>

        {derived.filteredTurns.length === 0 ? (
          <div className="stats-empty-note">No turns match this filter.</div>
        ) : (
          <div className="wf-turn-list">
            {derived.filteredTurns.map((turn) => {
              const isOpen = expandedTurns.has(turn.index);
              const denom = Math.max(1, turn.total_ms);
              return (
                <div key={turn.run_id} className="wf-turn-card">
                  <button
                    type="button"
                    className="wf-turn-head"
                    onClick={() => toggleTurn(turn.index)}
                  >
                    <span className="wf-turn-chevron">
                      {isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                    </span>
                    <span className="wf-turn-idx mono">T{turn.index}</span>
                    <span className="wf-turn-prompt">
                      {turn.prompt || "(no prompt text)"}
                    </span>
                    <span className="wf-turn-meta mono">
                      <span>{turn.requests} req</span>
                      <span>{turn.tool_calls} tools</span>
                      {turn.cache_hit_pct !== null && (
                        <span style={{ color: "var(--green-text)" }}>
                          {Math.round(turn.cache_hit_pct)}% cached
                        </span>
                      )}
                      {(turn.retries > 0 || turn.errors > 0) && (
                        <span className="stat-pill red">
                          {turn.retries > 0 ? `${turn.retries} retry` : ""}
                          {turn.retries > 0 && turn.errors > 0 ? " · " : ""}
                          {turn.errors > 0 ? `${turn.errors} err` : ""}
                        </span>
                      )}
                      <strong style={{ color: "var(--text)" }}>
                        {formatMs(turn.total_ms)}
                      </strong>
                    </span>
                  </button>

                  {isOpen && (
                    <div className="wf-body">
                      {turn.spans.map((span) => {
                        const leftPct = Math.min(98, (span.offset_ms / denom) * 100);
                        const widthPct = Math.max(
                          1.4,
                          Math.min(100 - leftPct, (span.duration_ms / denom) * 100)
                        );
                        const isSelected =
                          selectedSpan?.span.operation_id === span.operation_id;
                        const dotColor = span.failed
                          ? "var(--red)"
                          : span.kind === "compact"
                            ? "var(--stat-purple)"
                            : span.kind === "model"
                              ? "var(--accent)"
                              : "var(--green)";
                        const label =
                          span.kind === "tool"
                            ? span.detail
                              ? `${span.name} · ${span.detail}`
                              : span.name
                            : `${span.name} · ${shortModelName(span.model ?? span.detail)}`;
                        const metaText = span.failed
                          ? span.state
                          : span.kind === "tool"
                            ? span.exit_code !== null
                              ? `exit ${span.exit_code}`
                              : span.state
                            : span.cache_hit_pct !== null
                              ? `${formatTokens(span.input_tokens + span.cache_read_tokens + span.cache_write_tokens)} · ${Math.round(span.cache_hit_pct)}%`
                              : span.state;

                        const ttftWidth =
                          span.kind !== "tool" && span.ttft_ms !== null && span.duration_ms > 0
                            ? Math.min(100, Math.round((span.ttft_ms / span.duration_ms) * 100))
                            : 0;
                        const waitWidth =
                          span.kind === "tool" && span.duration_ms > 0
                            ? Math.min(100, Math.round((span.wait_ms / span.duration_ms) * 100))
                            : 0;

                        return (
                          <button
                            key={span.operation_id}
                            type="button"
                            className={`wf-row ${isSelected ? "selected" : ""}`}
                            onClick={() => handleSelectSpan(turn.index, span)}
                          >
                            <span className="wf-name mono" title={label}>
                              <span className="stat-dot" style={{ background: dotColor }} />
                              <span className="wf-name-text">{label}</span>
                            </span>
                            <span className="wf-track">
                              <span
                                className="wf-span"
                                style={{ left: `${leftPct}%`, width: `${widthPct}%` }}
                              >
                                {span.failed ? (
                                  <span className="wf-fail" />
                                ) : span.kind === "tool" ? (
                                  <>
                                    {waitWidth > 0 && (
                                      <span className="wf-wait" style={{ width: `${waitWidth}%` }} />
                                    )}
                                    <span className="wf-exec" />
                                  </>
                                ) : (
                                  <>
                                    {ttftWidth > 0 && (
                                      <span className="wf-ttft" style={{ width: `${ttftWidth}%` }} />
                                    )}
                                    <span
                                      className="wf-stream"
                                      style={
                                        span.kind === "compact"
                                          ? { background: "var(--stat-purple)" }
                                          : undefined
                                      }
                                    />
                                  </>
                                )}
                              </span>
                            </span>
                            <span
                              className="wf-dur mono"
                              style={{
                                color: span.failed ? "var(--red-text)" : "var(--text-2)",
                              }}
                            >
                              {formatMs(span.duration_ms)}
                            </span>
                            <span className="wf-meta mono">{metaText}</span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {/* Quick Inspector for Selected Span */}
        {selectedSpan && (
          <div className="wf-inspector" ref={inspectorRef}>
            <div className="wf-inspector-top">
              <div className="wf-inspector-title mono">
                {selectedSpan.span.kind === "tool"
                  ? `${selectedSpan.span.name}${selectedSpan.span.detail ? ` · ${selectedSpan.span.detail}` : ""}`
                  : `${selectedSpan.span.name} · ${shortModelName(selectedSpan.span.model ?? selectedSpan.span.detail)}`}
                <span style={{ color: "var(--text-3)", fontWeight: 400 }}>
                  {" "}
                  · Turn {selectedSpan.turnIndex} · {selectedSpan.span.state}
                </span>
              </div>
              {selectedSpan.span.manifest_artifact && (
                <button
                  type="button"
                  className="btn-secondary"
                  style={{ height: 25, fontSize: 11.3 }}
                  onClick={() => void handleToggleManifest()}
                >
                  <Code2 size={12} />
                  <span>
                    {showManifest ? "Hide request manifest" : "Inspect request manifest"}
                  </span>
                </button>
              )}
            </div>

            <div className="wf-inspector-kv mono">
              <span>
                Duration: <strong>{formatMs(selectedSpan.span.duration_ms)}</strong>
              </span>
              {selectedSpan.span.wait_ms > 0 && (
                <span>
                  Queue/Wait: <strong>{formatMs(selectedSpan.span.wait_ms)}</strong>
                </span>
              )}
              {selectedSpan.span.ttft_ms !== null && (
                <span>
                  TTFT: <strong>{formatMs(selectedSpan.span.ttft_ms)}</strong>
                </span>
              )}
              {selectedSpan.span.output_tokens_per_sec && (
                <span>
                  Speed:{" "}
                  <strong>{Math.round(selectedSpan.span.output_tokens_per_sec)} tok/s</strong>
                </span>
              )}
              {selectedSpan.span.kind !== "tool" && (
                <>
                  <span>
                    Input:{" "}
                    <strong>
                      {formatTokens(
                        selectedSpan.span.input_tokens +
                          selectedSpan.span.cache_read_tokens +
                          selectedSpan.span.cache_write_tokens
                      )}
                    </strong>
                    {selectedSpan.span.cache_hit_pct !== null
                      ? ` (${selectedSpan.span.cache_hit_pct.toFixed(1)}% cached)`
                      : ""}
                  </span>
                  <span>
                    Output: <strong>{formatTokens(selectedSpan.span.output_tokens)}</strong>
                  </span>
                </>
              )}
              {(selectedSpan.span.estimated_input_tokens !== null ||
                selectedSpan.span.measured_input_tokens !== null) && (
                <span>
                  Est / Measured:{" "}
                  <strong>
                    {selectedSpan.span.estimated_input_tokens !== null
                      ? formatTokens(selectedSpan.span.estimated_input_tokens)
                      : "—"}{" "}
                    /{" "}
                    {selectedSpan.span.measured_input_tokens !== null
                      ? formatTokens(selectedSpan.span.measured_input_tokens)
                      : "—"}
                  </strong>
                </span>
              )}
              {selectedSpan.span.exit_code !== null && (
                <span>
                  Exit code: <strong>{selectedSpan.span.exit_code}</strong>
                </span>
              )}
            </div>

            {selectedSpan.span.error && (
              <div className="wf-inspector-err mono">{selectedSpan.span.error}</div>
            )}

            {showManifest && (
              <div className="wf-manifest-box">
                {manifestLoading ? (
                  <div className="onboarding-waiting">
                    <Loader2 size={13} className="spin" />
                    <span>Loading request manifest…</span>
                  </div>
                ) : manifestError ? (
                  <div className="wf-inspector-err mono">{manifestError}</div>
                ) : manifest ? (
                  <>
                    <div className="wf-manifest-chips mono">
                      {manifest.model && (
                        <span className="stat-pill">model {manifest.model}</span>
                      )}
                      {manifest.reasoning && (
                        <span className="stat-pill accent">reasoning {manifest.reasoning}</span>
                      )}
                      <span className="stat-pill">
                        system {formatBytes(manifest.system_bytes)}
                      </span>
                      <span className="stat-pill">{manifest.messages_count} messages</span>
                      <span className="stat-pill">{manifest.tools_count} tools</span>
                    </div>
                    <pre className="wf-manifest-pre mono">{manifest.preview_json}</pre>
                  </>
                ) : null}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );

  return <div className="stats-scroll">{inner}</div>;
};
