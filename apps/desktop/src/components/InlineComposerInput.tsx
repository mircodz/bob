import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
} from "react";
import { mentionFileName } from "../utils/composer";

export interface ComposerInputHandle {
  focus: () => void;
  getSelectionRange: () => { start: number; end: number };
  setSelectionRange: (start: number, end: number) => void;
  containsElement: (el: Element | null) => boolean;
}

interface InlineComposerInputProps {
  value: string;
  disabled: boolean;
  placeholder: string;
  knownMentions: ReadonlySet<string>;
  activeMentionRange: { start: number; end: number } | null;
  onChange: (nextValue: string, caretPos: number) => void;
  onSelect: (caretPos: number) => void;
  onKeyDown: (e: React.KeyboardEvent<HTMLDivElement>) => void;
  onPaste: (e: React.ClipboardEvent<HTMLDivElement>) => void;
  onClickMention: (filePath: string) => void;
  onPromoteMention?: (filePath: string) => void;
}

const FILE_MENTION_RE =
  /(^|\s)@((?:[^\s@()[\]{}<>"'`]+\/[^\s@()[\]{}<>"'`]*|[^\s@()[\]{}<>"'`]+\.[a-zA-Z0-9]{1,10}))(?=$|\s|[.,!?;:)\]}](?:\s|$))/g;

type Segment =
  | { kind: "text"; text: string }
  | { kind: "mention"; path: string; start: number; end: number };

interface MentionMatchSpan {
  start: number;
  end: number;
  path: string;
}

function findMentionSpans(
  value: string,
  knownMentions: ReadonlySet<string>,
  activeMentionRange: { start: number; end: number } | null
): MentionMatchSpan[] {
  if (!value.includes("@")) return [];
  const spans: MentionMatchSpan[] = [];
  const overlapsActive = (s: number, e: number) =>
    activeMentionRange !== null &&
    s <= activeMentionRange.end &&
    e >= activeMentionRange.start;

  FILE_MENTION_RE.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = FILE_MENTION_RE.exec(value)) !== null) {
    const lead = m[1] ?? "";
    let rawPath = m[2] ?? "";
    let trailing = 0;
    while (rawPath.length > 1 && /[.,!?;:)\]}]/.test(rawPath[rawPath.length - 1])) {
      rawPath = rawPath.slice(0, -1);
      trailing += 1;
    }
    if (!rawPath) continue;
    const tokenStart = m.index + lead.length;
    const tokenEnd = m.index + m[0].length - trailing;
    if (overlapsActive(tokenStart, tokenEnd)) continue;
    spans.push({ start: tokenStart, end: tokenEnd, path: rawPath });
  }

  // Also match extensionless workspace paths explicitly inserted via @ popover or Files sidebar.
  if (knownMentions.size > 0) {
    const genericRe = /(^|\s)@([^\s@]+)/g;
    let gm: RegExpExecArray | null;
    while ((gm = genericRe.exec(value)) !== null) {
      const lead = gm[1] ?? "";
      const candidate = gm[2] ?? "";
      if (!knownMentions.has(candidate)) continue;
      const tokenStart = gm.index + lead.length;
      const tokenEnd = tokenStart + 1 + candidate.length;
      if (overlapsActive(tokenStart, tokenEnd)) continue;
      if (spans.some((sp) => tokenStart < sp.end && tokenEnd > sp.start)) continue;
      spans.push({ start: tokenStart, end: tokenEnd, path: candidate });
    }
    spans.sort((a, b) => a.start - b.start);
  }

  return spans;
}

function tokenizeValue(
  value: string,
  knownMentions: ReadonlySet<string>,
  activeMentionRange: { start: number; end: number } | null
): Segment[] {
  const spans = findMentionSpans(value, knownMentions, activeMentionRange);
  if (spans.length === 0) {
    return value ? [{ kind: "text", text: value }] : [];
  }
  const out: Segment[] = [];
  let cursor = 0;
  for (const sp of spans) {
    if (sp.start > cursor) {
      out.push({ kind: "text", text: value.slice(cursor, sp.start) });
    }
    out.push({ kind: "mention", path: sp.path, start: sp.start, end: sp.end });
    cursor = sp.end;
  }
  if (cursor < value.length) {
    out.push({ kind: "text", text: value.slice(cursor) });
  }
  return out;
}

const SVG_NS = "http://www.w3.org/2000/svg";

function createMentionIconSvg(isDir: boolean): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("width", "10.5");
  svg.setAttribute("height", "10.5");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2.1");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");

  if (isDir) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute(
      "d",
      "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"
    );
    svg.appendChild(path);
  } else {
    const p1 = document.createElementNS(SVG_NS, "path");
    p1.setAttribute(
      "d",
      "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"
    );
    const p2 = document.createElementNS(SVG_NS, "path");
    p2.setAttribute("d", "M14 2v4a2 2 0 0 0 2 2h4");
    svg.appendChild(p1);
    svg.appendChild(p2);
  }
  return svg;
}

function createPillNode(filePath: string): HTMLSpanElement {
  const isDir = filePath.endsWith("/");
  const label = mentionFileName(filePath);
  const pill = document.createElement("span");
  pill.className = "mention-pill composer-inline-pill";
  pill.contentEditable = "false";
  pill.dataset.mentionPath = filePath;
  pill.title = isDir ? filePath : `${filePath} — click to open in Files`;
  pill.appendChild(createMentionIconSvg(isDir));
  const nameSpan = document.createElement("span");
  nameSpan.className = "mention-pill-name";
  nameSpan.textContent = label;
  pill.appendChild(nameSpan);
  return pill;
}

function isPillElement(node: Node | null): node is HTMLElement {
  return (
    node instanceof HTMLElement && typeof node.dataset.mentionPath === "string"
  );
}

function isSentinelBr(node: Node | null): boolean {
  return node instanceof HTMLBRElement && node.dataset.sentinel === "true";
}

function readEditorState(el: HTMLElement): {
  text: string;
  start: number;
  end: number;
} {
  const sel = window.getSelection();
  const range =
    sel && sel.rangeCount > 0 && el.contains(sel.anchorNode)
      ? sel.getRangeAt(0)
      : null;

  let text = "";
  let startOffset: number | null = null;
  let endOffset: number | null = null;

  const markBoundary = (container: Node, offset: number, acc: number) => {
    if (range) {
      if (range.startContainer === container && range.startOffset === offset) {
        startOffset = acc;
      }
      if (range.endContainer === container && range.endOffset === offset) {
        endOffset = acc;
      }
    }
  };

  const walk = (parent: Node) => {
    const children = parent.childNodes;
    for (let i = 0; i < children.length; i += 1) {
      markBoundary(parent, i, text.length);
      const child = children[i];
      if (child.nodeType === Node.TEXT_NODE) {
        const raw = (child.nodeValue ?? "").replace(/\u00A0/g, " ");
        const base = text.length;
        if (range) {
          if (range.startContainer === child) {
            startOffset = base + Math.min(range.startOffset, raw.length);
          }
          if (range.endContainer === child) {
            endOffset = base + Math.min(range.endOffset, raw.length);
          }
        }
        text += raw;
      } else if (isPillElement(child)) {
        const path = child.dataset.mentionPath ?? "";
        const serialized = `@${path}`;
        const base = text.length;
        if (range) {
          if (child.contains(range.startContainer)) {
            startOffset = base + serialized.length;
          }
          if (child.contains(range.endContainer)) {
            endOffset = base + serialized.length;
          }
        }
        text += serialized;
      } else if (isSentinelBr(child)) {
        // Ignore visual trailing sentinel <br>.
      } else if (child instanceof HTMLBRElement) {
        text += "\n";
      } else if (child instanceof HTMLElement) {
        const isBlock = child.tagName === "DIV" || child.tagName === "P";
        if (isBlock && text.length > 0 && !text.endsWith("\n")) {
          text += "\n";
        }
        walk(child);
      }
    }
    markBoundary(parent, children.length, text.length);
  };

  walk(el);
  const resolvedStart = startOffset ?? text.length;
  const resolvedEnd = endOffset ?? resolvedStart;
  return {
    text,
    start: Math.min(resolvedStart, resolvedEnd),
    end: Math.max(resolvedStart, resolvedEnd),
  };
}

function resolveDomPoint(
  el: HTMLElement,
  targetOffset: number
): { node: Node; offset: number } {
  const clamped = Math.max(0, targetOffset);
  let acc = 0;
  const children = el.childNodes;
  for (let i = 0; i < children.length; i += 1) {
    const child = children[i];
    if (isSentinelBr(child)) continue;
    if (child.nodeType === Node.TEXT_NODE) {
      const len = (child.nodeValue ?? "").length;
      if (clamped <= acc + len) {
        return { node: child, offset: clamped - acc };
      }
      acc += len;
    } else if (isPillElement(child)) {
      const len = 1 + (child.dataset.mentionPath?.length ?? 0);
      if (clamped <= acc) {
        return { node: el, offset: i };
      }
      if (clamped <= acc + len) {
        return { node: el, offset: i + 1 };
      }
      acc += len;
    } else if (child instanceof HTMLBRElement) {
      if (clamped <= acc) {
        return { node: el, offset: i };
      }
      acc += 1;
      if (clamped <= acc) {
        return { node: el, offset: i + 1 };
      }
    }
  }
  // End of editor (before sentinel <br> if present)
  let endIndex = children.length;
  if (endIndex > 0 && isSentinelBr(children[endIndex - 1])) {
    endIndex -= 1;
  }
  if (endIndex > 0 && children[endIndex - 1].nodeType === Node.TEXT_NODE) {
    const lastText = children[endIndex - 1];
    return { node: lastText, offset: (lastText.nodeValue ?? "").length };
  }
  return { node: el, offset: endIndex };
}

function applySelectionRange(el: HTMLElement, start: number, end: number) {
  const sel = window.getSelection();
  if (!sel) return;
  const s = resolveDomPoint(el, start);
  const e = start === end ? s : resolveDomPoint(el, end);
  const range = document.createRange();
  range.setStart(s.node, s.offset);
  range.setEnd(e.node, e.offset);
  sel.removeAllRanges();
  sel.addRange(range);
}

function findAdjacentPill(
  el: HTMLElement,
  direction: "before" | "after"
): { pill: HTMLElement; start: number; end: number } | null {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0 || !sel.isCollapsed) return null;
  const range = sel.getRangeAt(0);
  if (!el.contains(range.startContainer)) return null;

  let targetPill: HTMLElement | null = null;
  if (range.startContainer === el) {
    const idx =
      direction === "before" ? range.startOffset - 1 : range.startOffset;
    const candidate = idx >= 0 ? el.childNodes[idx] : null;
    if (isPillElement(candidate)) {
      targetPill = candidate;
    }
  } else if (range.startContainer.nodeType === Node.TEXT_NODE) {
    const textNode = range.startContainer;
    const len = (textNode.nodeValue ?? "").length;
    if (direction === "before" && range.startOffset === 0) {
      let prev = textNode.previousSibling;
      while (prev && prev.nodeType === Node.TEXT_NODE && !(prev.nodeValue ?? "").length) {
        prev = prev.previousSibling;
      }
      if (isPillElement(prev)) targetPill = prev;
    } else if (direction === "after" && range.startOffset === len) {
      let next = textNode.nextSibling;
      while (next && next.nodeType === Node.TEXT_NODE && !(next.nodeValue ?? "").length) {
        next = next.nextSibling;
      }
      if (isPillElement(next)) targetPill = next;
    }
  }

  if (!targetPill) return null;

  // Compute exact serialized [start, end] of targetPill within el.
  let acc = 0;
  for (let i = 0; i < el.childNodes.length; i += 1) {
    const child = el.childNodes[i];
    if (child === targetPill) {
      const len = 1 + (targetPill.dataset.mentionPath?.length ?? 0);
      return { pill: targetPill, start: acc, end: acc + len };
    }
    if (child.nodeType === Node.TEXT_NODE) {
      acc += (child.nodeValue ?? "").length;
    } else if (isPillElement(child)) {
      acc += 1 + (child.dataset.mentionPath?.length ?? 0);
    } else if (!isSentinelBr(child) && child instanceof HTMLBRElement) {
      acc += 1;
    }
  }
  return null;
}

export const InlineComposerInput = forwardRef<
  ComposerInputHandle,
  InlineComposerInputProps
>(
  (
    {
      value,
      disabled,
      placeholder,
      knownMentions,
      activeMentionRange,
      onChange,
      onSelect,
      onKeyDown,
      onPaste,
      onClickMention,
      onPromoteMention,
    },
    ref
  ) => {
    const editorRef = useRef<HTMLDivElement>(null);
    const lastValueRef = useRef<string>("");
    const isComposingRef = useRef<boolean>(false);
    const pendingSelectionRef = useRef<{ start: number; end: number } | null>(null);

    const renderDom = useCallback(
      (nextValue: string, restoreCaret?: { start: number; end: number } | null) => {
        const el = editorRef.current;
        if (!el) return;

        const segments = tokenizeValue(nextValue, knownMentions, activeMentionRange);
        const frag = document.createDocumentFragment();

        for (const seg of segments) {
          if (seg.kind === "text") {
            frag.appendChild(document.createTextNode(seg.text));
          } else {
            frag.appendChild(createPillNode(seg.path));
          }
        }

        if (nextValue.endsWith("\n")) {
          const br = document.createElement("br");
          br.dataset.sentinel = "true";
          frag.appendChild(br);
        }

        el.replaceChildren(frag);
        lastValueRef.current = nextValue;

        if (restoreCaret && document.activeElement === el) {
          applySelectionRange(el, restoreCaret.start, restoreCaret.end);
        }
      },
      [activeMentionRange, knownMentions]
    );

    useImperativeHandle(
      ref,
      () => ({
        focus: () => {
          editorRef.current?.focus();
        },
        getSelectionRange: () => {
          const el = editorRef.current;
          if (!el) return { start: lastValueRef.current.length, end: lastValueRef.current.length };
          const state = readEditorState(el);
          return { start: state.start, end: state.end };
        },
        setSelectionRange: (start: number, end: number) => {
          const el = editorRef.current;
          pendingSelectionRef.current = { start, end };
          if (el && document.activeElement === el) {
            applySelectionRange(el, start, end);
            pendingSelectionRef.current = null;
          }
        },
        containsElement: (node: Element | null) => {
          const el = editorRef.current;
          return Boolean(el && node && (el === node || el.contains(node)));
        },
      }),
      []
    );

    useLayoutEffect(() => {
      const el = editorRef.current;
      if (!el) return;
      const expectedSpans = findMentionSpans(value, knownMentions, activeMentionRange);
      if (onPromoteMention) {
        for (const sp of expectedSpans) {
          if (!knownMentions.has(sp.path)) {
            onPromoteMention(sp.path);
          }
        }
      }
      const expectedPillKey = expectedSpans.map((s) => s.path).join("\0");
      const currentPillPaths: string[] = [];
      for (let i = 0; i < el.childNodes.length; i += 1) {
        const child = el.childNodes[i];
        if (isPillElement(child) && child.dataset.mentionPath) {
          currentPillPaths.push(child.dataset.mentionPath);
        }
      }
      const currentPillKey = currentPillPaths.join("\0");
      const domDirty =
        lastValueRef.current !== value || currentPillKey !== expectedPillKey;

      if (domDirty) {
        const currentCaret =
          pendingSelectionRef.current ??
          (document.activeElement === el
            ? (() => {
                const s = readEditorState(el);
                return { start: s.start, end: s.end };
              })()
            : null);
        pendingSelectionRef.current = null;
        renderDom(value, currentCaret);
      } else if (pendingSelectionRef.current && document.activeElement === el) {
        const { start, end } = pendingSelectionRef.current;
        pendingSelectionRef.current = null;
        applySelectionRange(el, start, end);
      }
    }, [activeMentionRange, knownMentions, onPromoteMention, renderDom, value]);

    // Track caret changes from mouse clicks / arrow navigation inside editor.
    useEffect(() => {
      const handleSelectionChange = () => {
        const el = editorRef.current;
        if (!el || document.activeElement !== el) return;
        const sel = window.getSelection();
        if (!sel || sel.rangeCount === 0 || !el.contains(sel.anchorNode)) return;
        const state = readEditorState(el);
        onSelect(state.start);
      };
      document.addEventListener("selectionchange", handleSelectionChange);
      return () =>
        document.removeEventListener("selectionchange", handleSelectionChange);
    }, [onSelect]);

    const replaceRangeAndEmit = useCallback(
      (
        nextValue: string,
        nextStart: number,
        nextEnd = nextStart,
        forceDomSync = true
      ) => {
        pendingSelectionRef.current = { start: nextStart, end: nextEnd };
        if (forceDomSync) {
          renderDom(nextValue, { start: nextStart, end: nextEnd });
          pendingSelectionRef.current = null;
        }
        onChange(nextValue, nextStart);
      },
      [onChange, renderDom]
    );

    const handleInput = useCallback(() => {
      const el = editorRef.current;
      if (!el) return;
      const { text, start } = readEditorState(el);
      if (text === "") {
        el.replaceChildren();
      }
      // If user finished typing a file path followed by whitespace (e.g. "@src/main.rs "),
      // let useLayoutEffect promote it into a pill cleanly.
      lastValueRef.current = text;
      onChange(text, start);
    }, [onChange]);

    const handleKeyDownInternal = useCallback(
      (e: React.KeyboardEvent<HTMLDivElement>) => {
        if (isComposingRef.current) return;
        const el = editorRef.current;

        // Let parent handle popovers, Tab, Enter-to-submit first.
        onKeyDown(e);
        if (e.defaultPrevented || !el) return;

        // Shift+Enter inserts a clean plain newline instead of browser <div>/<br> clutter.
        if (e.key === "Enter" && e.shiftKey) {
          e.preventDefault();
          const { text, start, end } = readEditorState(el);
          const next = `${text.slice(0, start)}\n${text.slice(end)}`;
          replaceRangeAndEmit(next, start + 1);
          return;
        }

        // Atomic single-keystroke deletion of inline file pills.
        if (
          (e.key === "Backspace" || e.key === "Delete") &&
          !e.metaKey &&
          !e.ctrlKey &&
          !e.altKey
        ) {
          const adj = findAdjacentPill(
            el,
            e.key === "Backspace" ? "before" : "after"
          );
          if (adj) {
            e.preventDefault();
            const { text } = readEditorState(el);
            const next = `${text.slice(0, adj.start)}${text.slice(adj.end)}`;
            replaceRangeAndEmit(next, adj.start);
            return;
          }
        }

        // Deterministic left/right arrow stepping over atomic pills (WKWebView safety).
        if (
          (e.key === "ArrowLeft" || e.key === "ArrowRight") &&
          !e.shiftKey &&
          !e.metaKey &&
          !e.ctrlKey &&
          !e.altKey
        ) {
          const adj = findAdjacentPill(
            el,
            e.key === "ArrowLeft" ? "before" : "after"
          );
          if (adj) {
            e.preventDefault();
            const targetPos = e.key === "ArrowLeft" ? adj.start : adj.end;
            applySelectionRange(el, targetPos, targetPos);
            onSelect(targetPos);
          }
        }
      },
      [onKeyDown, onSelect, replaceRangeAndEmit]
    );

    const handlePasteInternal = useCallback(
      (e: React.ClipboardEvent<HTMLDivElement>) => {
        onPaste(e);
        if (e.defaultPrevented) return;
        const el = editorRef.current;
        if (!el) return;
        e.preventDefault();
        const plain = (e.clipboardData?.getData("text/plain") ?? "").replace(
          /\r\n?/g,
          "\n"
        );
        if (!plain) return;
        const { text, start, end } = readEditorState(el);
        const next = `${text.slice(0, start)}${plain}${text.slice(end)}`;
        replaceRangeAndEmit(next, start + plain.length);
      },
      [onPaste, replaceRangeAndEmit]
    );

    const handleClick = useCallback(
      (e: React.MouseEvent<HTMLDivElement>) => {
        const target = e.target as HTMLElement | null;
        const pill = target?.closest?.("[data-mention-path]") as HTMLElement | null;
        if (pill && pill.dataset.mentionPath) {
          e.preventDefault();
          e.stopPropagation();
          onClickMention(pill.dataset.mentionPath);
        }
      },
      [onClickMention]
    );

    return (
      <div
        ref={editorRef}
        role="textbox"
        aria-multiline="true"
        aria-disabled={disabled || undefined}
        contentEditable={!disabled}
        suppressContentEditableWarning
        spellCheck={true}
        className={`composer-textarea composer-inline-input ${disabled ? "disabled" : ""}`}
        data-placeholder={placeholder}
        data-empty={value.length === 0 ? "true" : "false"}
        onInput={handleInput}
        onKeyDown={handleKeyDownInternal}
        onPaste={handlePasteInternal}
        onClick={handleClick}
        onCompositionStart={() => {
          isComposingRef.current = true;
        }}
        onCompositionEnd={() => {
          isComposingRef.current = false;
          handleInput();
        }}
      />
    );
  }
);

InlineComposerInput.displayName = "InlineComposerInput";
