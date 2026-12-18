import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

export interface UseVirtualListOptions<T> {
  scrollRef: React.RefObject<HTMLDivElement | null>;
  items: T[];
  getKey: (item: T) => string;
  estimateHeight: (item: T) => number;
  gap?: number;
  overscanPx?: number;
  hysteresisPx?: number;
  stickToBottom: boolean;
  resetKey: string;
  topOffsetPx?: number;
  onProgrammaticScroll?: (nextScrollTop: number) => void;
}

export interface UseVirtualListResult {
  startIndex: number;
  endIndex: number;
  topPad: number;
  bottomPad: number;
  totalHeight: number;
  measureRowRef: (key: string) => (el: HTMLDivElement | null) => void;
  scrollToIndex: (index: number, align?: "center" | "start" | "end") => void;
  getVisibleIndexAtViewportY: (viewportOffsetY: number) => number;
}

interface RowAnchor {
  kind: "row";
  key: string;
  oldIdx: number;
  newIdx: number;
  viewportOffset: number;
  isShifted: boolean;
}

interface ScrollHeightAnchor {
  kind: "scroll_height";
  prevScrollHeight: number;
}

type PreCommitAnchor = RowAnchor | ScrollHeightAnchor | null;

function findIndexForOffset(offsets: Float64Array, target: number): number {
  let lo = 0;
  let hi = offsets.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >>> 1;
    if (offsets[mid] <= target) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return lo;
}

function computeSliceRange(
  offsets: Float64Array,
  totalHeight: number,
  effectiveTop: number,
  viewportHeight: number,
  overscanPx: number
): { start: number; end: number } {
  const n = offsets.length;
  if (n === 0) return { start: 0, end: 0 };
  const minY = Math.max(0, effectiveTop - overscanPx);
  const maxY = Math.min(totalHeight, effectiveTop + viewportHeight + overscanPx);
  const start = findIndexForOffset(offsets, minY);
  let end = findIndexForOffset(offsets, maxY);
  while (end < n && offsets[end] <= maxY) {
    end++;
  }
  const clampedEnd = Math.min(n, Math.max(start + 1, end));
  if (effectiveTop + viewportHeight + overscanPx >= totalHeight) {
    return { start, end: n };
  }
  return { start, end: clampedEnd };
}

export function useVirtualList<T>({
  scrollRef,
  items,
  getKey,
  estimateHeight,
  gap = 0,
  overscanPx = 3000,
  hysteresisPx = 1000,
  stickToBottom,
  resetKey,
  topOffsetPx = 20,
  onProgrammaticScroll,
}: UseVirtualListOptions<T>): UseVirtualListResult {
  const measuredRef = useRef<Map<string, number>>(new Map());
  const nodeToKeyRef = useRef<Map<Element, string>>(new Map());
  const keyToNodeRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const keyToIndexRef = useRef<Map<string, number>>(new Map());
  const observerRef = useRef<ResizeObserver | null>(null);
  const stickRef = useRef(stickToBottom);
  stickRef.current = stickToBottom;
  const onProgrammaticScrollRef = useRef(onProgrammaticScroll);
  onProgrammaticScrollRef.current = onProgrammaticScroll;

  const scrollTopRef = useRef(0);
  const viewportHeightRef = useRef(800);

  // Committed DOM state — written ONLY in useLayoutEffect so render stays pure
  // and immune to React StrictMode double-invocations or concurrent aborts.
  const committedResetKeyRef = useRef<string>(resetKey);
  const committedKeysRef = useRef<string[]>([]);
  const committedRangeRef = useRef<{ start: number; end: number }>({ start: 0, end: 0 });
  const committedTopPadRef = useRef<number>(0);

  const pendingAlignRef = useRef<{
    key: string;
    align: "center" | "start" | "end";
    remaining: number;
  } | null>(null);

  const [measureTick, setMeasureTick] = useState(0);
  const [rangeTick, setRangeTick] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(800);

  const applyProgrammaticScroll = useCallback((el: HTMLDivElement, nextTop: number) => {
    const clamped = Math.max(0, nextTop);
    onProgrammaticScrollRef.current?.(clamped);
    el.scrollTop = clamped;
    const actual = el.scrollTop;
    scrollTopRef.current = actual;
    if (actual !== clamped) {
      onProgrammaticScrollRef.current?.(actual);
    }
  }, []);

  const isReset = committedResetKeyRef.current !== resetKey;

  const { keys, keyToIndex } = useMemo(() => {
    const arr = new Array<string>(items.length);
    const map = new Map<string, number>();
    for (let i = 0; i < items.length; i++) {
      const k = getKey(items[i]);
      arr[i] = k;
      map.set(k, i);
    }
    return { keys: arr, keyToIndex: map };
  }, [items, getKey]);
  keyToIndexRef.current = keyToIndex;

  const layout = useMemo(() => {
    const n = items.length;
    const offsets = new Float64Array(n);
    const sizes = new Float64Array(n);
    let y = 0;
    const measured = isReset ? null : measuredRef.current;
    for (let i = 0; i < n; i++) {
      offsets[i] = y;
      const h = measured?.get(keys[i]) ?? estimateHeight(items[i]);
      sizes[i] = h;
      y += h + (i < n - 1 ? gap : 0);
    }
    return { offsets, sizes, totalHeight: y };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [items, keys, estimateHeight, gap, measureTick, isReset]);

  const layoutRef = useRef(layout);
  layoutRef.current = layout;

  // Capture a live visible DOM anchor BEFORE React mutates the DOM.
  // Pure read against the currently committed DOM so double-renders see identical values.
  let preCommitAnchor: PreCommitAnchor = null;
  const liveEl = scrollRef.current;
  const prevKeys = isReset ? [] : committedKeysRef.current;
  const prevRange = isReset ? { start: 0, end: 0 } : committedRangeRef.current;

  if (
    !isReset &&
    !stickToBottom &&
    !pendingAlignRef.current &&
    liveEl &&
    items.length > 0 &&
    prevKeys.length > 0 &&
    prevRange.end > prevRange.start
  ) {
    const containerTop = liveEl.getBoundingClientRect().top;
    const containerBottom = containerTop + liveEl.clientHeight;
    const scanEnd = Math.min(prevRange.end, prevKeys.length);

    // Pass 1: first surviving mounted row intersecting the viewport.
    for (let i = prevRange.start; i < scanEnd; i++) {
      const k = prevKeys[i];
      const node = keyToNodeRef.current.get(k);
      if (!node) continue;
      const rect = node.getBoundingClientRect();
      if (rect.bottom <= containerTop + 1) continue;
      if (rect.top >= containerBottom) break;
      const newIdx = keyToIndex.get(k);
      if (newIdx !== undefined) {
        preCommitAnchor = {
          kind: "row",
          key: k,
          oldIdx: i,
          newIdx,
          viewportOffset: rect.top - containerTop,
          isShifted: newIdx !== i,
        };
        break;
      }
    }

    // Pass 2: if every visible row merged at a page boundary (e.g. tool_group merge),
    // fall back to the first surviving mounted row near the viewport.
    if (!preCommitAnchor && prevKeys !== keys) {
      const maxFallbackDist = overscanPx + liveEl.clientHeight;
      for (let i = prevRange.start; i < scanEnd; i++) {
        const k = prevKeys[i];
        const newIdx = keyToIndex.get(k);
        if (newIdx === undefined) continue;
        const node = keyToNodeRef.current.get(k);
        if (!node) continue;
        const rect = node.getBoundingClientRect();
        if (Math.abs(rect.top - containerTop) > maxFallbackDist) continue;
        preCommitAnchor = {
          kind: "row",
          key: k,
          oldIdx: i,
          newIdx,
          viewportOffset: rect.top - containerTop,
          isShifted: newIdx !== i,
        };
        break;
      }
    }

    // Pass 3: ultra-rare case where every prior item merged on prepend.
    if (
      !preCommitAnchor &&
      prevKeys !== keys &&
      keys.length >= prevKeys.length &&
      prevKeys[0] !== keys[0]
    ) {
      preCommitAnchor = {
        kind: "scroll_height",
        prevScrollHeight: liveEl.scrollHeight,
      };
    }
  }

  // Derive [startIndex, endIndex, topPad, bottomPad] for this render.
  const { startIndex, endIndex, topPad, bottomPad } = useMemo(() => {
    const n = items.length;
    if (n === 0) {
      return { startIndex: 0, endIndex: 0, topPad: 0, bottomPad: 0 };
    }
    const { offsets, sizes, totalHeight } = layout;
    const vh = viewportHeight;
    const el = scrollRef.current;
    const liveScrollTop = el ? el.scrollTop : scrollTopRef.current;

    let start: number;
    let end: number;

    if (preCommitAnchor?.kind === "row" && preCommitAnchor.isShifted) {
      // Prepend / structural insertion above the user's visible anchor:
      // center the mounted window around the anchor's new index so the anchor
      // stays mounted and newly prepended rows above it mount in one shot.
      const estimatedEffectiveTop = Math.max(
        0,
        offsets[preCommitAnchor.newIdx] - preCommitAnchor.viewportOffset
      );
      const range = computeSliceRange(offsets, totalHeight, estimatedEffectiveTop, vh, overscanPx);
      start = Math.min(range.start, preCommitAnchor.newIdx);
      end = Math.min(n, Math.max(range.end, preCommitAnchor.newIdx + 1));
    } else if (preCommitAnchor?.kind === "scroll_height") {
      const estimatedAdded = Math.max(0, totalHeight - preCommitAnchor.prevScrollHeight);
      const estimatedEffectiveTop = Math.max(0, liveScrollTop + estimatedAdded - topOffsetPx);
      const range = computeSliceRange(offsets, totalHeight, estimatedEffectiveTop, vh, overscanPx);
      start = range.start;
      end = range.end;
    } else {
      const effectiveTop =
        stickToBottom && totalHeight > vh
          ? Math.max(0, totalHeight - vh)
          : Math.max(0, liveScrollTop - topOffsetPx);
      const minNeeded = Math.max(0, effectiveTop - hysteresisPx);
      const maxNeeded = Math.min(totalHeight, effectiveTop + vh + hysteresisPx);
      const cur = isReset ? { start: 0, end: 0 } : committedRangeRef.current;
      const curStart = Math.min(Math.max(0, cur.start), n - 1);
      const curEnd = Math.min(Math.max(curStart + 1, cur.end), n);
      const renderedTop = curStart === 0 ? 0 : offsets[curStart];
      const renderedBottom = curEnd >= n ? totalHeight : offsets[curEnd - 1] + sizes[curEnd - 1];

      const coversWindow =
        !isReset &&
        cur.end > cur.start &&
        cur.end <= n &&
        (curStart === 0 || renderedTop <= minNeeded) &&
        (curEnd >= n || renderedBottom >= maxNeeded) &&
        !(stickToBottom && curEnd < n);

      if (coversWindow) {
        start = curStart;
        end = curEnd;
      } else {
        const range = computeSliceRange(offsets, totalHeight, effectiveTop, vh, overscanPx);
        start = range.start;
        end = range.end;
        if (preCommitAnchor?.kind === "row") {
          start = Math.min(start, preCommitAnchor.newIdx);
          end = Math.min(n, Math.max(end, preCommitAnchor.newIdx + 1));
        }
      }
    }

    const tPad = offsets[start];
    const lastRenderedBottom = end > 0 ? offsets[end - 1] + sizes[end - 1] : 0;
    const bPad = Math.max(0, totalHeight - lastRenderedBottom);
    return { startIndex: start, endIndex: end, topPad: tPad, bottomPad: bPad };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    hysteresisPx,
    isReset,
    items.length,
    layout,
    overscanPx,
    preCommitAnchor?.kind,
    preCommitAnchor?.kind === "row" ? preCommitAnchor.newIdx : 0,
    preCommitAnchor?.kind === "row" ? preCommitAnchor.isShifted : false,
    rangeTick,
    stickToBottom,
    topOffsetPx,
    viewportHeight,
  ]);

  // Synchronously measure all mounted rows in one batched pass and lock the
  // visible DOM anchor to its exact pre-commit pixel offset BEFORE paint.
  useLayoutEffect(() => {
    const el = scrollRef.current;

    if (committedResetKeyRef.current !== resetKey) {
      committedResetKeyRef.current = resetKey;
      measuredRef.current.clear();
      pendingAlignRef.current = null;
      scrollTopRef.current = el ? el.scrollTop : 0;
    }

    const prevCommittedKeys = committedKeysRef.current;
    const prevCommittedRange = committedRangeRef.current;
    const prevCommittedTopPad = committedTopPadRef.current;
    const structureChanged =
      prevCommittedKeys !== keys ||
      prevCommittedRange.start !== startIndex ||
      prevCommittedRange.end !== endIndex ||
      Math.abs(prevCommittedTopPad - topPad) >= 0.5;

    committedKeysRef.current = keys;
    committedRangeRef.current = { start: startIndex, end: endIndex };
    committedTopPadRef.current = topPad;

    if (!el) return;

    // 1. Batched DOM read phase (no writes interleaved -> zero layout thrashing).
    let anyChanged = false;
    for (let idx = startIndex; idx < endIndex; idx++) {
      const key = keys[idx];
      if (!key) continue;
      const node = keyToNodeRef.current.get(key);
      if (!node) continue;
      const actualH = node.getBoundingClientRect().height;
      if (actualH <= 0) continue;
      const prevMeasured = measuredRef.current.get(key);
      if (prevMeasured === undefined || Math.abs(actualH - prevMeasured) >= 0.5) {
        measuredRef.current.set(key, actualH);
        anyChanged = true;
      }
    }

    // 2. Single exact DOM write phase: lock the visible anchor row to its
    // pre-commit viewport offset (0.0px drift across prepends & upward shifts).
    const isAligning = pendingAlignRef.current !== null;
    if (!stickRef.current && !isAligning && (structureChanged || anyChanged) && preCommitAnchor) {
      if (preCommitAnchor.kind === "row") {
        const anchorNode = keyToNodeRef.current.get(preCommitAnchor.key);
        if (anchorNode) {
          const currentOffset =
            anchorNode.getBoundingClientRect().top - el.getBoundingClientRect().top;
          const delta = currentOffset - preCommitAnchor.viewportOffset;
          if (Math.abs(delta) >= 0.5) {
            applyProgrammaticScroll(el, el.scrollTop + delta);
          }
        }
      } else if (preCommitAnchor.kind === "scroll_height") {
        const delta = el.scrollHeight - preCommitAnchor.prevScrollHeight;
        if (Math.abs(delta) >= 0.5) {
          applyProgrammaticScroll(el, el.scrollTop + delta);
        }
      }
    }

    // 3. Refine scrollToIndex alignment using exact measured DOM rect.
    const pending = pendingAlignRef.current;
    if (pending) {
      const node = keyToNodeRef.current.get(pending.key);
      if (node) {
        const containerRect = el.getBoundingClientRect();
        const rowRect = node.getBoundingClientRect();
        const rowTopInScroll = el.scrollTop + (rowRect.top - containerRect.top);
        let desired = rowTopInScroll;
        if (pending.align === "center") {
          desired = Math.max(0, rowTopInScroll - (el.clientHeight - rowRect.height) / 2);
        } else if (pending.align === "end") {
          desired = Math.max(0, rowTopInScroll + rowRect.height - el.clientHeight);
        } else {
          desired = Math.max(0, rowTopInScroll - 16);
        }
        if (Math.abs(el.scrollTop - desired) > 2) {
          applyProgrammaticScroll(el, desired);
        }
        pending.remaining -= 1;
        if (pending.remaining <= 0) {
          pendingAlignRef.current = null;
        }
      }
    }

    scrollTopRef.current = el.scrollTop;

    if (anyChanged) {
      setMeasureTick((t) => t + 1);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [applyProgrammaticScroll, endIndex, keys, measureTick, resetKey, scrollRef, startIndex, topPad]);

  // Single ResizeObserver handles viewport resizing and asynchronous row height
  // changes AFTER initial mount (e.g. async image load, manual card expand,
  // window width reflow). Uses the exact same getBoundingClientRect().height
  // API as useLayoutEffect so initial mount observations are guaranteed no-ops.
  useEffect(() => {
    const observer = new ResizeObserver((entries) => {
      let changed = false;
      let scrollDelta = 0;
      const el = scrollRef.current;
      const containerTop = el ? el.getBoundingClientRect().top : 0;
      const { sizes } = layoutRef.current;
      const isAligning = pendingAlignRef.current !== null;

      for (const entry of entries) {
        const target = entry.target;
        if (target === el) {
          const nextH = entry.contentRect.height;
          if (nextH > 0) {
            viewportHeightRef.current = nextH;
            setViewportHeight((prev) => (Math.abs(prev - nextH) >= 1 ? nextH : prev));
          }
          continue;
        }
        const key = nodeToKeyRef.current.get(target);
        if (!key) continue;
        const rect = target.getBoundingClientRect();
        const measuredH = rect.height;
        if (measuredH <= 0) continue;
        const prev = measuredRef.current.get(key);
        if (prev !== undefined && Math.abs(prev - measuredH) < 0.5) {
          continue;
        }
        const idx = keyToIndexRef.current.get(key);
        const oldHeight = prev ?? (idx !== undefined ? sizes[idx] : measuredH);
        const diff = measuredH - oldHeight;
        measuredRef.current.set(key, measuredH);
        changed = true;
        if (!stickRef.current && !isAligning && el) {
          const prevBottomInViewport = rect.bottom - diff;
          if (prevBottomInViewport <= containerTop + 2) {
            scrollDelta += diff;
          }
        }
      }

      if (scrollDelta !== 0 && el) {
        applyProgrammaticScroll(el, el.scrollTop + scrollDelta);
      }
      if (changed) {
        setMeasureTick((t) => t + 1);
      }
    });

    observerRef.current = observer;
    const el = scrollRef.current;
    if (el) {
      observer.observe(el);
      if (el.clientHeight > 0) {
        viewportHeightRef.current = el.clientHeight;
        setViewportHeight(el.clientHeight);
      }
    }
    for (const node of keyToNodeRef.current.values()) {
      observer.observe(node);
    }
    return () => {
      observer.disconnect();
      observerRef.current = null;
    };
  }, [applyProgrammaticScroll, scrollRef]);

  // Passive rAF scroll listener with hysteresis: triggers ZERO React re-renders
  // while scrolling within the overscanned buffer.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    let rafId: number | null = null;
    const checkWindow = () => {
      rafId = null;
      const curEl = scrollRef.current;
      if (!curEl) return;
      const st = curEl.scrollTop;
      scrollTopRef.current = st;

      const { offsets, sizes, totalHeight } = layoutRef.current;
      const n = offsets.length;
      if (n === 0) return;

      const vh = viewportHeightRef.current;
      const visibleTop = Math.max(0, st - topOffsetPx);
      const visibleBottom = visibleTop + vh;
      const cur = committedRangeRef.current;
      const curStart = Math.min(Math.max(0, cur.start), n - 1);
      const curEnd = Math.min(Math.max(curStart + 1, cur.end), n);

      const renderedTop = curStart === 0 ? 0 : offsets[curStart];
      const renderedBottom = curEnd >= n ? totalHeight : offsets[curEnd - 1] + sizes[curEnd - 1];

      const needEarlier = curStart > 0 && renderedTop > Math.max(0, visibleTop - hysteresisPx);
      const needLater =
        curEnd < n && renderedBottom < Math.min(totalHeight, visibleBottom + hysteresisPx);

      if (needEarlier || needLater) {
        const next = computeSliceRange(offsets, totalHeight, visibleTop, vh, overscanPx);
        if (next.start !== cur.start || next.end !== cur.end) {
          setRangeTick((t) => t + 1);
        }
      }
    };

    const onScroll = () => {
      if (scrollRef.current) {
        scrollTopRef.current = scrollRef.current.scrollTop;
      }
      if (rafId !== null) return;
      rafId = requestAnimationFrame(checkWindow);
    };

    scrollTopRef.current = el.scrollTop;
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      el.removeEventListener("scroll", onScroll);
      if (rafId !== null) cancelAnimationFrame(rafId);
    };
  }, [hysteresisPx, overscanPx, resetKey, scrollRef, topOffsetPx]);

  const refCallbacksRef = useRef<Map<string, (el: HTMLDivElement | null) => void>>(new Map());
  const measureRowRef = useCallback((key: string) => {
    let cb = refCallbacksRef.current.get(key);
    if (!cb) {
      cb = (el: HTMLDivElement | null) => {
        const prev = keyToNodeRef.current.get(key);
        if (prev && prev !== el) {
          observerRef.current?.unobserve(prev);
          nodeToKeyRef.current.delete(prev);
          keyToNodeRef.current.delete(key);
        }
        if (el) {
          keyToNodeRef.current.set(key, el);
          nodeToKeyRef.current.set(el, key);
          observerRef.current?.observe(el);
        }
      };
      refCallbacksRef.current.set(key, cb);
    }
    return cb;
  }, []);

  useLayoutEffect(() => {
    refCallbacksRef.current.clear();
  }, [resetKey]);

  const scrollToIndex = useCallback(
    (index: number, align: "center" | "start" | "end" = "center") => {
      const el = scrollRef.current;
      const { offsets, sizes } = layoutRef.current;
      if (!el || index < 0 || index >= offsets.length) return;
      const key = keys[index];
      const itemTop = topOffsetPx + offsets[index];
      const itemHeight = sizes[index];
      let targetTop = itemTop;
      if (align === "center") {
        targetTop = Math.max(0, itemTop - (el.clientHeight - itemHeight) / 2);
      } else if (align === "end") {
        targetTop = Math.max(0, itemTop + itemHeight - el.clientHeight);
      } else {
        targetTop = Math.max(0, itemTop - 16);
      }
      pendingAlignRef.current = { key, align, remaining: 2 };
      applyProgrammaticScroll(el, targetTop);
      setRangeTick((t) => t + 1);
    },
    [applyProgrammaticScroll, keys, scrollRef, topOffsetPx]
  );

  const getVisibleIndexAtViewportY = useCallback(
    (viewportOffsetY: number): number => {
      const el = scrollRef.current;
      if (!el) return -1;
      const prevKeys = committedKeysRef.current;
      const prevRange = committedRangeRef.current;
      const n = prevKeys.length;
      if (n === 0) return -1;

      const containerTop = el.getBoundingClientRect().top;
      const targetY = containerTop + viewportOffsetY;
      const scanEnd = Math.min(prevRange.end, n);
      let firstMounted = -1;
      let lastMounted = -1;

      for (let i = prevRange.start; i < scanEnd; i++) {
        const node = keyToNodeRef.current.get(prevKeys[i]);
        if (!node) continue;
        if (firstMounted < 0) firstMounted = i;
        lastMounted = i;
        const rect = node.getBoundingClientRect();
        if (rect.bottom > targetY) {
          return i;
        }
      }

      const { offsets } = layoutRef.current;
      if (offsets.length === 0) return lastMounted >= 0 ? lastMounted : firstMounted;
      const target = Math.max(0, el.scrollTop + viewportOffsetY - topOffsetPx);
      return findIndexForOffset(offsets, target);
    },
    [scrollRef, topOffsetPx]
  );

  return {
    startIndex,
    endIndex,
    topPad,
    bottomPad,
    totalHeight: layout.totalHeight,
    measureRowRef,
    scrollToIndex,
    getVisibleIndexAtViewportY,
  };
}
