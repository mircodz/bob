import React, { useEffect, useMemo, useRef, useState } from "react";
import { Command, FolderGit2, Loader2, MessageSquareText, Search, X } from "lucide-react";
import { api } from "../api/tauri";
import type { ContentSearchMatch, SessionSummary, SessionTabStatus } from "../types/bob";
import { formatRelativeTime, workspaceName } from "../utils/format";

export function renderHighlightedText(text: string, query: string): React.ReactNode {
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((t) => t.length > 0);
  if (terms.length === 0) return text;
  const escaped = terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const re = new RegExp(`(${escaped.join("|")})`, "gi");
  const parts = text.split(re);
  if (parts.length <= 1) return text;
  return parts.map((part, i) =>
    i % 2 === 1 ? (
      <mark key={i} className="search-mark">
        {part}
      </mark>
    ) : (
      part
    )
  );
}

export interface PaletteAction {
  id: string;
  slash?: string;
  argHint?: string;
  label: string;
  description: string;
  category: "Session" | "Mode" | "View" | "Model" | "Prompt";
  shortcut?: string;
  disabled?: boolean;
  keywords?: string[];
  run: (arg?: string) => void | Promise<void>;
  runSlash?: (arg?: string) => void | Promise<void>;
}

interface CommandPaletteProps {
  actions: PaletteAction[];
  sessions: SessionSummary[];
  currentSessionId: string | null;
  openTabStatuses?: Record<string, SessionTabStatus>;
  onSelectSession: (sessionId: string) => void;
  onSelectMessageMatch?: (
    sessionId: string,
    threadId: string,
    sequence: number | null
  ) => void;
  onClose: () => void;
}

interface PaletteRow {
  key: string;
  group: string;
  label: string;
  detail: string;
  slash?: string;
  shortcut?: string;
  badge?: string;
  disabled?: boolean;
  onSelect: () => void;
}

function fuzzyScore(haystack: string, query: string): number {
  if (!query) return 1;
  const h = haystack.toLowerCase();
  const q = query.toLowerCase();
  if (h === q) return 1000;
  if (h.startsWith(q)) return 800;
  const idx = h.indexOf(q);
  if (idx !== -1) return 600 - Math.min(idx, 200);
  // Subsequence fallback
  let qi = 0;
  let gaps = 0;
  for (let i = 0; i < h.length && qi < q.length; i++) {
    if (h[i] === q[qi]) {
      qi++;
    } else if (qi > 0) {
      gaps++;
    }
  }
  return qi === q.length ? Math.max(10, 300 - gaps) : 0;
}

export const CommandPalette: React.FC<CommandPaletteProps> = ({
  actions,
  sessions,
  currentSessionId,
  openTabStatuses,
  onSelectSession,
  onSelectMessageMatch,
  onClose,
}) => {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [contentMatches, setContentMatches] = useState<ContentSearchMatch[]>([]);
  const [searchingContent, setSearchingContent] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const trimmed = query.trim();
    if (!onSelectMessageMatch || trimmed.length < 2 || trimmed.startsWith("/")) {
      setContentMatches([]);
      setSearchingContent(false);
      return;
    }
    let alive = true;
    setSearchingContent(true);
    const timer = window.setTimeout(() => {
      api
        .searchContent({ query: trimmed, limit: 10 })
        .then((page) => {
          if (!alive) return;
          setContentMatches(page.matches.filter((m) => m.sequence !== null));
        })
        .catch(() => {
          if (alive) setContentMatches([]);
        })
        .finally(() => {
          if (alive) setSearchingContent(false);
        });
    }, 180);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [onSelectMessageMatch, query]);

  const rows = useMemo<PaletteRow[]>(() => {
    const q = query.trim();
    const actionMatches: Array<{ score: number; row: PaletteRow }> = [];
    for (const action of actions) {
      const searchText = [
        action.slash ?? "",
        action.label,
        action.description,
        action.category,
        ...(action.keywords ?? []),
      ].join(" ");
      const score = q
        ? Math.max(
            fuzzyScore(action.label, q),
            action.slash ? fuzzyScore(action.slash, q) : 0,
            fuzzyScore(searchText, q) * 0.7
          )
        : 100;
      if (score > 0) {
        actionMatches.push({
          score: action.disabled ? score * 0.4 : score,
          row: {
            key: `action:${action.id}`,
            group: action.category,
            label: action.label,
            detail: action.description,
            slash: action.slash
              ? action.argHint
                ? `${action.slash} ${action.argHint}`
                : action.slash
              : undefined,
            shortcut: action.shortcut,
            disabled: action.disabled,
            onSelect: () => {
              if (action.disabled) return;
              onClose();
              void action.run();
            },
          },
        });
      }
    }

    const sessionMatches: Array<{ score: number; row: PaletteRow }> = [];
    const sessionLimit = q ? 12 : 6;
    for (const s of sessions) {
      const title = s.title || s.preview || "Untitled session";
      const ws = workspaceName(s.workspace);
      const score = q
        ? Math.max(fuzzyScore(title, q), fuzzyScore(ws, q) * 0.85, fuzzyScore(s.workspace, q) * 0.6)
        : 50;
      if (score > 0) {
        const tabSt = openTabStatuses?.[s.id];
        const badge =
          s.id === currentSessionId
            ? "Current"
            : tabSt === "waiting"
              ? "Waiting"
              : tabSt === "working"
                ? "Working"
                : tabSt === "failed"
                  ? "Failed"
                  : tabSt
                    ? "Open tab"
                    : undefined;
        sessionMatches.push({
          score,
          row: {
            key: `session:${s.id}`,
            group: "Switch Session",
            label: title,
            detail: `${ws} · ${formatRelativeTime(s.updated_at)}`,
            badge,
            onSelect: () => {
              onClose();
              if (s.id !== currentSessionId) {
                onSelectSession(s.id);
              }
            },
          },
        });
      }
    }

    if (q) {
      actionMatches.sort((a, b) => b.score - a.score);
      sessionMatches.sort((a, b) => b.score - a.score);
    }

    const messageRows: PaletteRow[] =
      q.length >= 2 && !q.startsWith("/") && onSelectMessageMatch
        ? contentMatches.map((m, i) => {
            const roleLabel =
              m.kind === "submission"
                ? "You"
                : m.kind === "assistant"
                  ? "Bob"
                  : m.thread_name || m.kind;
            return {
              key: `msg:${m.session_id}:${m.thread_id}:${m.sequence ?? i}`,
              group: "Message Matches",
              label: `${m.title || "Untitled session"} · ${roleLabel}`,
              detail: m.snippet,
              badge: workspaceName(m.workspace),
              onSelect: () => {
                onClose();
                onSelectMessageMatch(m.session_id, m.thread_id, m.sequence);
              },
            };
          })
        : [];

    return [
      ...actionMatches.map((m) => m.row),
      ...sessionMatches.slice(0, sessionLimit).map((m) => m.row),
      ...messageRows,
    ];
  }, [
    actions,
    contentMatches,
    currentSessionId,
    onClose,
    onSelectMessageMatch,
    onSelectSession,
    openTabStatuses,
    query,
    sessions,
  ]);

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  useEffect(() => {
    setActiveIndex((i) => (rows.length === 0 ? 0 : Math.min(i, rows.length - 1)));
  }, [rows.length]);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const clampedActiveIndex = rows.length === 0 ? 0 : Math.min(activeIndex, rows.length - 1);

  useEffect(() => {
    const el = listRef.current?.querySelector(`[data-idx="${clampedActiveIndex}"]`);
    if (el instanceof HTMLElement) {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [clampedActiveIndex]);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      if (rows.length > 0) {
        setActiveIndex((i) => (i + 1) % rows.length);
      }
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (rows.length > 0) {
        setActiveIndex((i) => (i - 1 + rows.length) % rows.length);
      }
    } else if (e.key === "Enter") {
      e.preventDefault();
      const picked = rows[clampedActiveIndex];
      if (picked && !picked.disabled) {
        picked.onSelect();
      }
    }
  };

  let lastGroup = "";

  return (
    <div className="modal-backdrop palette-backdrop" onClick={onClose}>
      <div
        className="palette-card"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <div className="palette-search-row">
          <Search size={15} color="var(--text-3)" />
          <input
            ref={inputRef}
            type="text"
            className="palette-input"
            placeholder="Type a command, session name, or search messages…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <button
            type="button"
            className="btn-ghost"
            style={{ width: 24, height: 24, padding: 0 }}
            onClick={onClose}
            title="Close (Esc)"
          >
            <X size={14} />
          </button>
        </div>

        <div ref={listRef} className="palette-list">
          {rows.length === 0 ? (
            <div className="palette-empty">
              {searchingContent ? (
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <Loader2 size={12} className="spin" />
                  Searching messages…
                </span>
              ) : (
                "No matching commands, sessions, or messages"
              )}
            </div>
          ) : (
            rows.map((row, idx) => {
              const showGroup = row.group !== lastGroup;
              lastGroup = row.group;
              return (
                <React.Fragment key={row.key}>
                  {showGroup && (
                    <div className="palette-group">
                      <span>{row.group}</span>
                    </div>
                  )}
                  <button
                    type="button"
                    data-idx={idx}
                    disabled={row.disabled}
                    className={`palette-item ${idx === clampedActiveIndex ? "active" : ""} ${
                      row.disabled ? "disabled" : ""
                    }`}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onClick={row.onSelect}
                  >
                    <div className="palette-item-main">
                      <div className="palette-item-top">
                        {row.group === "Switch Session" && (
                          <FolderGit2 size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
                        )}
                        {row.group === "Message Matches" && (
                          <MessageSquareText
                            size={12}
                            color="var(--accent-text)"
                            style={{ flexShrink: 0 }}
                          />
                        )}
                        <span className="palette-item-label">{row.label}</span>
                        {row.slash && <span className="palette-slash mono">{row.slash}</span>}
                        {row.badge && <span className="badge badge-accent">{row.badge}</span>}
                      </div>
                      <div className="palette-item-detail">
                        {row.group === "Message Matches"
                          ? renderHighlightedText(row.detail, query)
                          : row.detail}
                      </div>
                    </div>
                    {row.shortcut && <kbd className="kbd-chip">{row.shortcut}</kbd>}
                  </button>
                </React.Fragment>
              );
            })
          )}
          {searchingContent && rows.length > 0 && (
            <div className="palette-searching-row">
              <Loader2 size={11} className="spin" />
              <span>Searching messages across sessions…</span>
            </div>
          )}
        </div>

        <div className="palette-footer">
          <span className="palette-hint">
            <Command size={11} />
            <span>↑↓ navigate · Enter run · Esc close</span>
          </span>
          <span className="palette-hint mono">
            Tip: type / or @ directly in the prompt
          </span>
        </div>
      </div>
    </div>
  );
};
