import React, { useCallback, useMemo, useRef, useState } from "react";
import type { ThreadTurn } from "../types/bob";

const MAX_TICKS = 48;

interface TurnTimelineProps {
  turns: ThreadTurn[];
  activeIndex: number;
  isScrolling: boolean;
  onSelectTurn: (turn: ThreadTurn) => void;
}

export const TurnTimeline: React.FC<TurnTimelineProps> = React.memo(
  ({ turns, activeIndex, isScrolling, onSelectTurn }) => {
    const trackRef = useRef<HTMLDivElement | null>(null);
    const [hoverIndex, setHoverIndex] = useState<number | null>(null);
    const [dragging, setDragging] = useState(false);
    const [popoverTop, setPopoverTop] = useState(0);

    const count = turns.length;
    const clampedActive = count > 0 ? Math.max(0, Math.min(count - 1, activeIndex)) : 0;
    const tickCount = Math.min(count, MAX_TICKS);

    const tickIndices = useMemo(
      () => Array.from({ length: tickCount }, (_, i) => i),
      [tickCount]
    );

    const turnToTick = useCallback(
      (turnIdx: number) => {
        if (tickCount <= 1 || count <= 1) return 0;
        return Math.round((turnIdx / (count - 1)) * (tickCount - 1));
      },
      [count, tickCount]
    );

    const resolveFromClientY = useCallback(
      (clientY: number): { index: number; yInTrack: number } => {
        const el = trackRef.current;
        if (!el || count <= 1) return { index: 0, yInTrack: 0 };
        const rect = el.getBoundingClientRect();
        const pad = 8;
        const innerH = Math.max(1, rect.height - pad * 2);
        const relY = Math.max(0, Math.min(innerH, clientY - rect.top - pad));
        const ratio = relY / innerH;
        const index = Math.round(ratio * (count - 1));
        return { index, yInTrack: pad + relY };
      },
      [count]
    );

    const handlePointerMove = useCallback(
      (e: React.PointerEvent<HTMLDivElement>) => {
        const { index, yInTrack } = resolveFromClientY(e.clientY);
        setHoverIndex(index);
        setPopoverTop(yInTrack);
      },
      [resolveFromClientY]
    );

    const handlePointerDown = useCallback(
      (e: React.PointerEvent<HTMLDivElement>) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        const { index, yInTrack } = resolveFromClientY(e.clientY);
        setDragging(true);
        setHoverIndex(index);
        setPopoverTop(yInTrack);
      },
      [resolveFromClientY]
    );

    const handlePointerUp = useCallback(
      (e: React.PointerEvent<HTMLDivElement>) => {
        if (!dragging) return;
        if (e.currentTarget.hasPointerCapture(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
        const { index } = resolveFromClientY(e.clientY);
        setDragging(false);
        const target = turns[index];
        if (target) {
          onSelectTurn(target);
        }
      },
      [dragging, onSelectTurn, resolveFromClientY, turns]
    );

    const handlePointerCancel = useCallback(
      (e: React.PointerEvent<HTMLDivElement>) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
        setDragging(false);
        setHoverIndex(null);
      },
      []
    );

    const handlePointerLeave = useCallback(() => {
      if (!dragging) {
        setHoverIndex(null);
      }
    }, [dragging]);

    const handleKeyDown = useCallback(
      (e: React.KeyboardEvent<HTMLDivElement>) => {
        if (count === 0) return;
        let next: number | null = null;
        if (e.key === "ArrowUp") next = Math.max(0, clampedActive - 1);
        else if (e.key === "ArrowDown") next = Math.min(count - 1, clampedActive + 1);
        else if (e.key === "Home") next = 0;
        else if (e.key === "End") next = count - 1;
        if (next !== null && next !== clampedActive) {
          e.preventDefault();
          onSelectTurn(turns[next]);
        }
      },
      [clampedActive, count, onSelectTurn, turns]
    );

    if (count < 2) return null;

    const activeTick = turnToTick(clampedActive);
    const hoverTick = hoverIndex !== null ? turnToTick(hoverIndex) : null;
    const previewTurn = hoverIndex !== null ? turns[hoverIndex] : null;
    const dense = tickCount > 26;

    return (
      <div
        className={`turn-timeline ${isScrolling ? "scrolling" : ""} ${
          hoverIndex !== null || dragging ? "engaged" : ""
        }`}
      >
        {previewTurn && (
          <div
            className="turn-timeline-popover"
            style={{ top: popoverTop }}
            role="tooltip"
          >
            <div className="turn-timeline-popover-head">
              <span className="mono">
                Turn {previewTurn.index} / {count}
              </span>
              {hoverIndex === clampedActive && (
                <span className="turn-timeline-current">Current</span>
              )}
            </div>
            <div className="turn-timeline-popover-text">{previewTurn.preview}</div>
          </div>
        )}

        <div
          ref={trackRef}
          className={`turn-timeline-track ${dense ? "dense" : ""}`}
          role="slider"
          tabIndex={0}
          aria-label="Conversation turns"
          aria-orientation="vertical"
          aria-valuemin={1}
          aria-valuemax={count}
          aria-valuenow={clampedActive + 1}
          aria-valuetext={`Turn ${clampedActive + 1} of ${count}`}
          onPointerMove={handlePointerMove}
          onPointerDown={handlePointerDown}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerCancel}
          onPointerLeave={handlePointerLeave}
          onKeyDown={handleKeyDown}
        >
          {tickIndices.map((tick) => {
            const isActive = tick === activeTick;
            const isHovered = hoverTick !== null && tick === hoverTick;
            let cls = "turn-tick";
            if (isHovered) cls += " hovered";
            else if (isActive) cls += " active";

            return <span key={tick} className={cls} aria-hidden="true" />;
          })}
        </div>
      </div>
    );
  }
);
TurnTimeline.displayName = "TurnTimeline";
