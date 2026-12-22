import React, { useEffect, useRef } from "react";
import { Check, FileCode, Terminal } from "lucide-react";

export interface SlashSuggestion {
  id: string;
  slash: string;
  argHint?: string;
  label: string;
  description: string;
  preview?: string;
  hasArgs?: boolean;
  disabled?: boolean;
  needsArg?: boolean;
  prompt?: boolean;
}

export interface SlashArgOption {
  id: string;
  value: string;
  label: string;
  detail?: string;
  badge?: string;
  badgeTone?: "accent" | "live" | "warn" | "danger" | "neutral";
  dotTone?: "live" | "warn" | "danger" | "muted";
  codeBadge?: { code: string; cls: string };
  active?: boolean;
  run: () => void | Promise<void>;
}

interface SlashPopoverProps {
  items: SlashSuggestion[];
  activeIndex: number;
  onHover: (idx: number) => void;
  onPick: (item: SlashSuggestion) => void;
}

export const SlashPopover: React.FC<SlashPopoverProps> = ({
  items,
  activeIndex,
  onHover,
  onPick,
}) => {
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = listRef.current?.querySelector(`[data-idx="${activeIndex}"]`);
    if (el instanceof HTMLElement) {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [activeIndex]);

  if (items.length === 0) return null;

  return (
    <div className="composer-popover" role="listbox" aria-label="Slash commands">
      <div className="composer-popover-head">
        <span>Commands</span>
        <span className="mono">Tab options · Enter run · Esc dismiss</span>
      </div>
      <div ref={listRef} className="composer-popover-list">
        {items.map((item, idx) => (
          <button
            key={item.id}
            type="button"
            data-idx={idx}
            disabled={item.disabled}
            className={`composer-popover-row ${idx === activeIndex ? "active" : ""} ${
              item.disabled ? "disabled" : ""
            }`}
            onMouseEnter={() => onHover(idx)}
            onMouseDown={(e) => {
              e.preventDefault();
              if (!item.disabled) onPick(item);
            }}
          >
            <Terminal size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
            <span className="composer-popover-cmd mono">
              {item.slash}
              {item.argHint ? <span className="composer-popover-arg"> {item.argHint}</span> : null}
            </span>
            <span className="composer-popover-desc">{item.description}</span>
            {item.preview && (
              <span className="composer-popover-preview mono">{item.preview}</span>
            )}
          </button>
        ))}
      </div>
    </div>
  );
};

interface SlashArgPopoverProps {
  title: string;
  subtitle?: string;
  options: SlashArgOption[];
  emptyText: string;
  activeIndex: number;
  onHover: (idx: number) => void;
  onPick: (opt: SlashArgOption) => void;
}

function badgeClass(tone: SlashArgOption["badgeTone"]): string {
  switch (tone) {
    case "accent":
      return "badge-accent";
    case "live":
      return "badge-live";
    case "warn":
      return "badge-readonly";
    case "danger":
      return "badge-danger";
    default:
      return "badge-neutral";
  }
}

export const SlashArgPopover: React.FC<SlashArgPopoverProps> = ({
  title,
  subtitle,
  options,
  emptyText,
  activeIndex,
  onHover,
  onPick,
}) => {
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = listRef.current?.querySelector(`[data-idx="${activeIndex}"]`);
    if (el instanceof HTMLElement) {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [activeIndex]);

  return (
    <div className="composer-popover" role="listbox" aria-label={title}>
      <div className="composer-popover-head">
        <span>
          <strong style={{ color: "var(--text-2)", fontWeight: 600 }}>{title}</strong>
          {subtitle ? <span className="mono"> · {subtitle}</span> : null}
        </span>
        <span className="mono">Tab cycle · Enter select · Esc dismiss</span>
      </div>
      <div ref={listRef} className="composer-popover-list">
        {options.length === 0 ? (
          <div className="composer-popover-empty">{emptyText}</div>
        ) : (
          options.map((opt, idx) => (
            <button
              key={opt.id}
              type="button"
              data-idx={idx}
              className={`composer-popover-row ${idx === activeIndex ? "active" : ""}`}
              onMouseEnter={() => onHover(idx)}
              onMouseDown={(e) => {
                e.preventDefault();
                onPick(opt);
              }}
            >
              {opt.codeBadge ? (
                <span className={`git-status-badge ${opt.codeBadge.cls} mono`}>
                  {opt.codeBadge.code}
                </span>
              ) : opt.dotTone ? (
                <span className={`popover-dot ${opt.dotTone}`} />
              ) : opt.active ? (
                <Check size={12} color="var(--accent-text)" style={{ flexShrink: 0 }} />
              ) : (
                <span className="popover-dot muted" />
              )}
              <span className="composer-arg-label mono">{opt.label}</span>
              {opt.detail && <span className="composer-popover-desc">{opt.detail}</span>}
              {opt.badge && (
                <span
                  className={`badge ${badgeClass(opt.badgeTone)} mono`}
                  style={{ marginLeft: "auto", flexShrink: 0 }}
                >
                  {opt.badge}
                </span>
              )}
            </button>
          ))
        )}
      </div>
    </div>
  );
};

export interface MentionSpecialItem {
  id: string;
  kind: "terminal";
  label: string;
  detail: string;
  tabId: string;
}

interface FilePopoverProps {
  query: string;
  files: string[];
  specialItems?: MentionSpecialItem[];
  loading: boolean;
  activeIndex: number;
  onHover: (idx: number) => void;
  onPick: (path: string) => void;
  onPickSpecial?: (item: MentionSpecialItem) => void;
}

export const FilePopover: React.FC<FilePopoverProps> = ({
  query,
  files,
  specialItems = [],
  loading,
  activeIndex,
  onHover,
  onPick,
  onPickSpecial,
}) => {
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = listRef.current?.querySelector(`[data-idx="${activeIndex}"]`);
    if (el instanceof HTMLElement) {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [activeIndex]);

  const totalItems = specialItems.length + files.length;

  return (
    <div className="composer-popover" role="listbox" aria-label="Context and workspace files">
      <div className="composer-popover-head">
        <span>Context {query ? `matching “${query}”` : "& workspace files"}</span>
        <span className="mono">Tab / Enter insert · Esc dismiss</span>
      </div>
      <div ref={listRef} className="composer-popover-list">
        {loading && totalItems === 0 ? (
          <div className="composer-popover-empty">Searching workspace files…</div>
        ) : totalItems === 0 ? (
          <div className="composer-popover-empty">No matching files or context</div>
        ) : (
          <>
            {specialItems.map((item, idx) => (
              <button
                key={item.id}
                type="button"
                data-idx={idx}
                className={`composer-popover-row ${idx === activeIndex ? "active" : ""}`}
                onMouseEnter={() => onHover(idx)}
                onMouseDown={(e) => {
                  e.preventDefault();
                  onPickSpecial?.(item);
                }}
              >
                <Terminal size={12} color="var(--accent)" style={{ flexShrink: 0 }} />
                <span className="composer-file-base mono">{item.label}</span>
                <span className="composer-file-dir">{item.detail}</span>
              </button>
            ))}
            {files.map((filePath, fileIdx) => {
              const idx = specialItems.length + fileIdx;
              const slashIdx = filePath.lastIndexOf("/");
              const dir = slashIdx >= 0 ? filePath.slice(0, slashIdx + 1) : "";
              const base = slashIdx >= 0 ? filePath.slice(slashIdx + 1) : filePath;
              return (
                <button
                  key={filePath}
                  type="button"
                  data-idx={idx}
                  className={`composer-popover-row ${idx === activeIndex ? "active" : ""}`}
                  onMouseEnter={() => onHover(idx)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onPick(filePath);
                  }}
                >
                  <FileCode size={12} color="var(--text-3)" style={{ flexShrink: 0 }} />
                  <span className="composer-file-base mono">{base}</span>
                  {dir && <span className="composer-file-dir mono">{dir}</span>}
                </button>
              );
            })}
          </>
        )}
      </div>
    </div>
  );
};
