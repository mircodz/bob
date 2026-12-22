import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, RefreshCw, Search } from "lucide-react";

export interface SelectMenuOption<T extends string = string> {
  value: T;
  label: string;
  description?: string;
  badge?: string;
  icon?: React.ReactNode;
  mono?: boolean;
  tone?: "default" | "danger";
  keywords?: string;
}

export interface SelectMenuProps<T extends string = string> {
  value: T;
  options: SelectMenuOption<T>[];
  onChange: (value: T) => void;
  variant?: "field" | "pill";
  placement?: "bottom" | "top";
  align?: "start" | "end";
  disabled?: boolean;
  ariaLabel?: string;
  title?: string;
  leadingIcon?: React.ReactNode;
  triggerLabel?: string;
  valueClassName?: string;
  menuWidth?: number;
  maxHeight?: number;
  searchable?: boolean;
  searchPlaceholder?: string;
  onRefresh?: () => void;
  refreshing?: boolean;
}

interface MenuPos {
  left: number;
  top?: number;
  bottom?: number;
  width: number;
  openedUp: boolean;
}

export function SelectMenu<T extends string = string>({
  value,
  options,
  onChange,
  variant = "field",
  placement = "bottom",
  align = "start",
  disabled = false,
  ariaLabel,
  title,
  leadingIcon,
  triggerLabel,
  valueClassName,
  menuWidth,
  maxHeight = 280,
  searchable = false,
  searchPlaceholder = "Filter…",
  onRefresh,
  refreshing,
}: SelectMenuProps<T>) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [highlighted, setHighlighted] = useState(0);
  const [pos, setPos] = useState<MenuPos | null>(null);

  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const refreshRef = useRef<HTMLButtonElement>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const selected = useMemo(
    () => options.find((opt) => opt.value === value) ?? options[0],
    [options, value]
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!searchable || !q) return options;
    return options.filter((opt) => {
      const hay = `${opt.label} ${opt.value} ${opt.description ?? ""} ${opt.badge ?? ""} ${opt.keywords ?? ""}`.toLowerCase();
      return hay.includes(q);
    });
  }, [options, query, searchable]);

  const computePos = useCallback(() => {
    const el = triggerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const desiredWidth = Math.min(
      vw - 16,
      Math.max(menuWidth ?? rect.width, variant === "field" ? rect.width : 180)
    );

    let left = align === "end" ? rect.right - desiredWidth : rect.left;
    left = Math.max(8, Math.min(left, vw - desiredWidth - 8));

    const spaceAbove = rect.top - 12;
    const spaceBelow = vh - rect.bottom - 12;
    const preferTop = placement === "top";
    const openedUp = preferTop
      ? spaceAbove >= 140 || spaceAbove >= spaceBelow
      : spaceBelow < 160 && spaceAbove > spaceBelow;

    if (openedUp) {
      setPos({
        left,
        bottom: vh - rect.top + 6,
        width: desiredWidth,
        openedUp: true,
      });
    } else {
      setPos({
        left,
        top: rect.bottom + 6,
        width: desiredWidth,
        openedUp: false,
      });
    }
  }, [align, menuWidth, placement, variant]);

  const closeMenu = useCallback((restoreFocus = false) => {
    setOpen(false);
    setQuery("");
    if (restoreFocus) {
      requestAnimationFrame(() => triggerRef.current?.focus());
    }
  }, []);

  const openMenu = useCallback(() => {
    if (disabled) return;
    const idx = Math.max(
      0,
      options.findIndex((opt) => opt.value === value)
    );
    setHighlighted(idx);
    setQuery("");
    setOpen(true);
  }, [disabled, options, value]);

  const selectOption = useCallback(
    (opt: SelectMenuOption<T>) => {
      if (opt.value !== value) {
        onChange(opt.value);
      }
      closeMenu(true);
    },
    [closeMenu, onChange, value]
  );

  useLayoutEffect(() => {
    if (!open) return;
    computePos();
  }, [open, computePos]);

  useEffect(() => {
    if (!open) return;
    if (searchable) {
      requestAnimationFrame(() => searchRef.current?.focus());
    }
    const activeEl = optionRefs.current[highlighted];
    if (activeEl) {
      activeEl.scrollIntoView({ block: "nearest" });
    }
  }, [open, searchable]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!open) return;
    setHighlighted((prev) =>
      filtered.length === 0 ? 0 : Math.min(prev, filtered.length - 1)
    );
  }, [filtered.length, open]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        triggerRef.current?.contains(target) ||
        menuRef.current?.contains(target)
      ) {
        return;
      }
      closeMenu(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        closeMenu(true);
        return;
      }
      if (e.key === "ArrowDown") {
        e.preventDefault();
        e.stopPropagation();
        setHighlighted((i) => {
          const next = filtered.length === 0 ? 0 : (i + 1) % filtered.length;
          optionRefs.current[next]?.scrollIntoView({ block: "nearest" });
          return next;
        });
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        e.stopPropagation();
        setHighlighted((i) => {
          const next =
            filtered.length === 0
              ? 0
              : (i - 1 + filtered.length) % filtered.length;
          optionRefs.current[next]?.scrollIntoView({ block: "nearest" });
          return next;
        });
      } else if (e.key === "Home") {
        if (!searchable) {
          e.preventDefault();
          setHighlighted(0);
          optionRefs.current[0]?.scrollIntoView({ block: "nearest" });
        }
      } else if (e.key === "End") {
        if (!searchable && filtered.length > 0) {
          e.preventDefault();
          const last = filtered.length - 1;
          setHighlighted(last);
          optionRefs.current[last]?.scrollIntoView({ block: "nearest" });
        }
      } else if (e.key === "Enter") {
        if (e.target === refreshRef.current) return;
        const chosen = filtered[highlighted];
        if (chosen) {
          e.preventDefault();
          e.stopPropagation();
          selectOption(chosen);
        }
      } else if (e.key === "Tab") {
        if (refreshRef.current && !e.shiftKey && e.target !== refreshRef.current) {
          e.preventDefault();
          refreshRef.current.focus();
          return;
        }
        closeMenu(false);
      }
    };
    const onResize = () => computePos();
    const onScroll = (e: Event) => {
      if (menuRef.current?.contains(e.target as Node)) return;
      computePos();
    };

    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onResize);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("resize", onResize);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [closeMenu, computePos, filtered, highlighted, open, searchable, selectOption]);

  const labelText = triggerLabel ?? selected?.label ?? "";

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={title}
        className={
          variant === "pill"
            ? `composer-select-wrap ${open ? "open" : ""} ${disabled ? "disabled" : ""}`
            : `select-field-trigger ${open ? "open" : ""}`
        }
        onClick={() => (open ? closeMenu(false) : openMenu())}
      >
        {leadingIcon}
        {variant === "pill" ? (
          <>
            <span className={`composer-select-value ${valueClassName ?? ""}`}>
              {labelText}
            </span>
            <ChevronDown
              size={10}
              className={`chip-caret ${open ? "open" : ""}`}
            />
          </>
        ) : (
          <>
            <span className="select-field-value">
              <span className={selected?.mono ? "mono" : undefined}>
                {labelText}
              </span>
              {selected?.badge && (
                <span className="select-field-badge mono">{selected.badge}</span>
              )}
            </span>
            <ChevronDown
              size={13}
              className={`select-field-caret ${open ? "open" : ""}`}
            />
          </>
        )}
      </button>

      {open &&
        pos &&
        createPortal(
          <div
            ref={menuRef}
            className={`select-menu-popover ${pos.openedUp ? "up" : "down"}`}
            style={{
              left: pos.left,
              top: pos.top,
              bottom: pos.bottom,
              width: pos.width,
            }}
            onClick={(e) => e.stopPropagation()}
            onMouseDown={(e) => e.stopPropagation()}
          >
            {searchable && (
              <div className="select-menu-search-wrap">
                <Search size={12} className="select-menu-search-icon" />
                <input
                  ref={searchRef}
                  type="text"
                  className="select-menu-search"
                  placeholder={searchPlaceholder}
                  value={query}
                  onChange={(e) => {
                    setQuery(e.target.value);
                    setHighlighted(0);
                  }}
                />
              </div>
            )}

            <div
              role="listbox"
              aria-label={ariaLabel}
              className="select-menu-list"
              style={{ maxHeight }}
            >
              {filtered.length === 0 ? (
                <div className="select-menu-empty">No matching options</div>
              ) : (
                filtered.map((opt, idx) => {
                  const isSelected = opt.value === value;
                  const isHighlighted = idx === highlighted;
                  return (
                    <button
                      key={opt.value}
                      ref={(node) => {
                        optionRefs.current[idx] = node;
                      }}
                      type="button"
                      role="option"
                      aria-selected={isSelected}
                      className={`select-menu-item ${isSelected ? "selected" : ""} ${
                        isHighlighted ? "highlighted" : ""
                      } ${opt.tone === "danger" ? "danger" : ""}`}
                      onMouseEnter={() => setHighlighted(idx)}
                      onClick={() => selectOption(opt)}
                    >
                      {opt.icon && (
                        <span className="select-menu-icon">{opt.icon}</span>
                      )}
                      <span className="select-menu-copy">
                        <span className="select-menu-row-top">
                          <span
                            className={`select-menu-label ${opt.mono ? "mono" : ""}`}
                          >
                            {opt.label}
                          </span>
                          {opt.badge && (
                            <span className="select-menu-badge mono">
                              {opt.badge}
                            </span>
                          )}
                        </span>
                        {opt.description && (
                          <span className="select-menu-desc">
                            {opt.description}
                          </span>
                        )}
                      </span>
                      <span className="select-menu-check-slot">
                        {isSelected && (
                          <Check size={12} className="select-menu-check" />
                        )}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
            {onRefresh && (
              <button
                ref={refreshRef}
                type="button"
                className="select-menu-item"
                aria-disabled={refreshing}
                onClick={refreshing ? undefined : onRefresh}
              >
                <RefreshCw size={12} className={refreshing ? "spin" : undefined} />
                <span className="select-menu-label" aria-live="polite">
                  {refreshing ? "Refreshing models…" : "Refresh models"}
                </span>
              </button>
            )}
          </div>,
          document.body
        )}
    </>
  );
}
