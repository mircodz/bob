import type React from "react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { api } from "../api/tauri";
import type {
  MentionSpecialItem,
  SlashSuggestion,
} from "../components/ComposerPopover";
import type { ComposerInputHandle } from "../components/InlineComposerInput";
import type { WorkbenchTab } from "../components/RightWorkbench";
import type { TerminalSnapshot } from "../components/TerminalPane";
import type {
  ClipboardImageDto,
  ImageAttachmentInput,
  OpenedSessionDto,
  SessionSummary,
  View,
} from "../types/bob";
import {
  clipboardDtoToPendingImage,
  formatSubmissionText,
  IMAGE_PATH_EXT_RE,
  MAX_PENDING_IMAGES,
  readFileAsImage,
  type ComposerDraftSnapshot,
  type PendingImage,
  type PendingTerminal,
} from "../utils/composer";
import type { ExecuteSlashCommand } from "../utils/promptCommands";
import type { SlashArgContext, SlashInputState } from "./useCommandRegistry";
import type { DraftAdapter } from "./useSessionTabs";

export interface TabCycleState {
  cmd: string;
  baseQuery: string;
  lastFilled: string;
}

interface UseComposerStateParams {
  opened: OpenedSessionDto | null;
  activeTabId: string | null;
  view: View | null;
  selectedThreadId: string;
  canSubmitToModel: () => Promise<boolean>;
  sessions: SessionSummary[];
  hasMoreAfterRef: React.RefObject<boolean>;
  workbenchTabsRef: React.RefObject<WorkbenchTab[]>;
  readTerminalSnapshotById: (tabId?: string) => TerminalSnapshot | null;
  executeSlashCommandRef: React.RefObject<ExecuteSlashCommand>;
  handleJumpToLatest: () => Promise<void>;
  refreshActiveThread: (threadOverride?: string) => Promise<void>;
  refreshSessionsList: (opts?: {
    search?: string;
    appendBefore?: number;
  }) => Promise<void>;
  onError: (msg: string | null) => void;
}

export function useComposerState({
  opened,
  selectedThreadId,
  canSubmitToModel,
  sessions,
  hasMoreAfterRef,
  workbenchTabsRef,
  readTerminalSnapshotById,
  executeSlashCommandRef,
  handleJumpToLatest,
  refreshActiveThread,
  refreshSessionsList,
  onError,
}: UseComposerStateParams) {
  const [draft, setDraft] = useState("");
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  const [pendingTerminals, setPendingTerminals] = useState<PendingTerminal[]>([]);
  const [knownMentions, setKnownMentions] = useState<Set<string>>(() => new Set());
  const [dragActive, setDragActive] = useState(false);
  const [cursorPos, setCursorPos] = useState(0);
  const [sending, setSending] = useState(false);
  const [policyMenuOpen, setPolicyMenuOpen] = useState(false);

  // Composer inline popovers (/ commands, /cmd <args>, & @file completion)
  const [popoverDismissedFor, setPopoverDismissedFor] = useState<string | null>(null);
  const [popoverIndex, setPopoverIndex] = useState(0);
  const [tabCycle, setTabCycle] = useState<TabCycleState | null>(null);

  const [steeringIds, setSteeringIds] = useState<Record<string, boolean>>({});
  const [recallingIds, setRecallingIds] = useState<Record<string, boolean>>({});

  const textareaRef = useRef<ComposerInputHandle>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const policyMenuRef = useRef<HTMLDivElement>(null);

  const openedRef = useRef(opened);
  openedRef.current = opened;
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const pendingImagesRef = useRef(pendingImages);
  pendingImagesRef.current = pendingImages;
  const pendingTerminalsRef = useRef(pendingTerminals);
  pendingTerminalsRef.current = pendingTerminals;
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  const registerKnownMention = useCallback((filePath: string) => {
    setKnownMentions((prev) => {
      if (prev.has(filePath)) return prev;
      const next = new Set(prev);
      next.add(filePath);
      return next;
    });
  }, []);

  const handleAddClipboardImages = useCallback((incoming: ClipboardImageDto[]) => {
    if (incoming.length === 0) return;
    const room = MAX_PENDING_IMAGES - pendingImagesRef.current.length;
    if (room <= 0) {
      onErrorRef.current(`Up to ${MAX_PENDING_IMAGES} images can be attached per message.`);
      return;
    }
    const added = incoming.slice(0, room).map(clipboardDtoToPendingImage);
    setPendingImages((prev) => [...prev, ...added].slice(0, MAX_PENDING_IMAGES));
    if (incoming.length > room) {
      onErrorRef.current(
        `Attached ${added.length} image(s); limit is ${MAX_PENDING_IMAGES} per message.`
      );
    }
  }, []);

  const insertTextAtComposerCaret = useCallback((inserted: string) => {
    if (!inserted) return;
    const ta = textareaRef.current;
    const cur = draftRef.current;
    const sel = ta ? ta.getSelectionRange() : { start: cur.length, end: cur.length };
    const next = cur.slice(0, sel.start) + inserted + cur.slice(sel.end);
    const nextPos = sel.start + inserted.length;
    setDraft(next);
    setCursorPos(nextPos);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextPos, nextPos);
      }
    });
  }, []);

  const handleInsertAtContext = useCallback(() => {
    const ta = textareaRef.current;
    const cur = draftRef.current;
    const sel = ta ? ta.getSelectionRange() : { start: cur.length, end: cur.length };
    const before = cur.slice(0, sel.start);
    const prefix = before.length > 0 && !/\s$/.test(before) ? " @" : "@";
    const next = before + prefix + cur.slice(sel.end);
    const nextPos = sel.start + prefix.length;
    setDraft(next);
    setCursorPos(nextPos);
    setPopoverDismissedFor(null);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextPos, nextPos);
      }
    });
  }, []);

  const handleNativeClipboardPaste = useCallback(
    async (opts?: { insertTextFallback?: boolean; fallbackText?: string }) => {
      const curOpened = openedRef.current;
      try {
        const res = await api.readClipboard();
        if (res.kind === "images" && res.images.length > 0) {
          if (curOpened?.mode === "live") {
            handleAddClipboardImages(res.images);
            textareaRef.current?.focus();
          }
          return true;
        }
        if (res.kind === "text" && res.text.length > 0) {
          // If clipboard holds a single local image file path or file:// URL, attach it.
          const trimmed = res.text.trim();
          if (
            curOpened?.mode === "live" &&
            !trimmed.includes("\n") &&
            trimmed.length <= 4096 &&
            IMAGE_PATH_EXT_RE.test(trimmed)
          ) {
            try {
              const imgs = await api.readImageFiles([trimmed]);
              if (imgs.length > 0) {
                handleAddClipboardImages(imgs);
                textareaRef.current?.focus();
                return true;
              }
            } catch {
              // Fall through to inserting plain text
            }
          }
          if (opts?.insertTextFallback) {
            insertTextAtComposerCaret(res.text);
            return true;
          }
        }
      } catch (err) {
        onErrorRef.current(err instanceof Error ? err.message : String(err));
        return true;
      }
      if (opts?.insertTextFallback && opts.fallbackText) {
        insertTextAtComposerCaret(opts.fallbackText);
        return true;
      }
      return false;
    },
    [handleAddClipboardImages, insertTextAtComposerCaret]
  );

  // Tauri v2 native OS drag-and-drop (Finder / Explorer / Linux file managers)
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    api
      .onDragDrop((ev) => {
        if (disposed) return;
        if (ev.type === "enter" || ev.type === "over") {
          if (openedRef.current?.mode === "live") {
            setDragActive(true);
          }
        } else if (ev.type === "leave") {
          setDragActive(false);
        } else if (ev.type === "drop") {
          setDragActive(false);
          if (openedRef.current?.mode !== "live" || ev.paths.length === 0) return;
          const imgPaths = ev.paths.filter((p) => IMAGE_PATH_EXT_RE.test(p));
          if (imgPaths.length === 0) return;
          api
            .readImageFiles(imgPaths)
            .then((imgs) => {
              if (!disposed && imgs.length > 0) handleAddClipboardImages(imgs);
            })
            .catch((err) => {
              if (!disposed) onErrorRef.current(String(err));
            });
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        // Running outside Tauri webview (e.g. plain browser dev)
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [handleAddClipboardImages]);

  // Close unified policy dropdown when clicking outside.
  useEffect(() => {
    if (!policyMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (policyMenuRef.current && !policyMenuRef.current.contains(e.target as Node)) {
        setPolicyMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    return () => window.removeEventListener("mousedown", onPointerDown);
  }, [policyMenuOpen]);

  const handleAddImageFiles = useCallback(async (files: FileList | File[]) => {
    const incoming = Array.from(files);
    if (incoming.length === 0) return;
    const room = MAX_PENDING_IMAGES - pendingImagesRef.current.length;
    if (room <= 0) {
      onErrorRef.current(`Up to ${MAX_PENDING_IMAGES} images can be attached per message.`);
      return;
    }
    const slice = incoming.slice(0, room);
    const added: PendingImage[] = [];
    const errors: string[] = [];
    for (const f of slice) {
      try {
        added.push(await readFileAsImage(f));
      } catch (err) {
        errors.push(err instanceof Error ? err.message : String(err));
      }
    }
    if (added.length > 0) {
      setPendingImages((prev) => [...prev, ...added].slice(0, MAX_PENDING_IMAGES));
    }
    if (errors.length > 0) {
      onErrorRef.current(errors[0]);
    } else if (incoming.length > room) {
      onErrorRef.current(
        `Attached ${added.length} image(s); limit is ${MAX_PENDING_IMAGES} per message.`
      );
    }
  }, []);

  const attachTerminalSnapshot = useCallback((snapshot: TerminalSnapshot) => {
    const id = `term-${snapshot.tabId}-${Date.now()}`;
    setPendingTerminals((prev) => [
      ...prev.filter((item) => item.tabId !== snapshot.tabId),
      { ...snapshot, id },
    ]);
    onErrorRef.current(null);
    window.requestAnimationFrame(() => {
      textareaRef.current?.focus();
    });
  }, []);

  const insertSpokenText = useCallback((rawText: string) => {
    const spoken = rawText.trim();
    if (!spoken) return;
    const prev = draftRef.current;
    const ta = textareaRef.current;
    const pos = ta ? ta.getSelectionRange().start : prev.length;
    const before = prev.slice(0, pos);
    const after = prev.slice(pos);
    const lead = before.length > 0 && !/\s$/.test(before) ? " " : "";
    const trail = after.length > 0 && !/^\s/.test(after) ? " " : "";
    const next = `${before}${lead}${spoken}${trail}${after}`;
    const nextPos = before.length + lead.length + spoken.length;
    setDraft(next);
    setCursorPos(nextPos);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextPos, nextPos);
      }
    });
  }, []);

  const replaceDraftAndFocus = useCallback((next: string, updateCursor = true) => {
    setDraft(next);
    if (updateCursor) {
      setCursorPos(next.length);
    }
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        if (updateCursor) {
          el.setSelectionRange(next.length, next.length);
        }
      }
    });
  }, []);

  const prependDraftAndFocus = useCallback((editText: string) => {
    let nextLen = editText.length;
    setDraft((prev) => {
      const trimmed = prev.trim();
      const next = trimmed ? `${editText}\n${prev}` : editText;
      nextLen = next.length;
      return next;
    });
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextLen, nextLen);
        setCursorPos(nextLen);
      }
    });
  }, []);

  const clearDraft = useCallback((resetTabCycle = false) => {
    setDraft("");
    setCursorPos(0);
    if (resetTabCycle) {
      setTabCycle(null);
    }
    onErrorRef.current(null);
  }, []);

  const draftAdapter = useMemo<DraftAdapter>(
    () => ({
      readDraftSnapshot: (): ComposerDraftSnapshot => ({
        draft: draftRef.current,
        pendingImages: pendingImagesRef.current,
        pendingTerminals: pendingTerminalsRef.current,
      }),
      restoreDraftSnapshot: (snap: ComposerDraftSnapshot, syncCursor: boolean) => {
        setDraft(snap.draft);
        setPendingImages(snap.pendingImages);
        setPendingTerminals(snap.pendingTerminals);
        if (syncCursor) {
          setCursorPos(snap.draft.length);
        }
      },
      resetDraft: () => {
        setDraft("");
        setPendingImages([]);
        setPendingTerminals([]);
      },
    }),
    []
  );

  const handleSubmit = useCallback(
    async (forceSteer = false) => {
      const text = draft.trim();
      const images = pendingImages;
      const terminals = [...pendingTerminals];

      if (
        (!text && images.length === 0 && terminals.length === 0) ||
        !opened ||
        sending
      ) {
        return;
      }
      const slash = text.startsWith("/")
        ? await executeSlashCommandRef.current(text, images.length + terminals.length > 0)
        : false;
      if (slash === true || opened.mode !== "live" || !selectedThreadId) return;

      const draftIsCurrent = () =>
        openedRef.current?.session.id === opened.session.id &&
        draftRef.current === draft &&
        pendingImagesRef.current === images &&
        pendingTerminalsRef.current === pendingTerminals;
      setSending(true);
      onErrorRef.current(null);
      try {
        const formatted = await formatSubmissionText({
          rawText: text,
          expandPrompt: slash || undefined,
          pendingTerminals: terminals,
          workbenchTabs: workbenchTabsRef.current,
          readTerminalSnapshotById,
        });
        if (!draftIsCurrent()) return;
        if (!formatted.ok) {
          onErrorRef.current(formatted.error);
          return;
        }
        if (!(await canSubmitToModel()) || !draftIsCurrent()) return;
        const payload: ImageAttachmentInput[] = images.map((img) => ({
          media_type: img.mediaType,
          filename: img.filename,
          data_base64: img.dataBase64,
        }));
        await api.submitMessage(
          selectedThreadId,
          formatted.text,
          forceSteer,
          opened.session.id,
          payload
        );
        if (!draftIsCurrent()) return;
        setDraft("");
        setPendingImages([]);
        setPendingTerminals([]);
        setCursorPos(0);
        if (hasMoreAfterRef.current) {
          await handleJumpToLatest();
        } else {
          await refreshActiveThread();
        }
        if (!sessions.some((s) => s.id === opened.session.id)) {
          void refreshSessionsList();
        }
      } catch (e) {
        if (openedRef.current?.session.id === opened.session.id) onErrorRef.current(String(e));
      } finally {
        setSending(false);
      }
    },
    [
      canSubmitToModel,
      draft,
      executeSlashCommandRef,
      handleJumpToLatest,
      hasMoreAfterRef,
      opened,
      pendingImages,
      pendingTerminals,
      readTerminalSnapshotById,
      refreshActiveThread,
      refreshSessionsList,
      selectedThreadId,
      sending,
      sessions,
      workbenchTabsRef,
    ]
  );

  const handleSteerQueued = useCallback(
    async (submissionId: string) => {
      if (!opened || opened.mode !== "live") return;
      setSteeringIds((prev) => ({ ...prev, [submissionId]: true }));
      onErrorRef.current(null);
      try {
        await api.steerSubmission(submissionId, opened.session.id);
        await refreshActiveThread();
      } catch (e) {
        onErrorRef.current(String(e));
      } finally {
        setSteeringIds((prev) => {
          const next = { ...prev };
          delete next[submissionId];
          return next;
        });
      }
    },
    [opened, refreshActiveThread]
  );

  const handleRecallQueued = useCallback(
    async (submissionId: string, editText?: string) => {
      if (!opened || opened.mode !== "live") return;
      setRecallingIds((prev) => ({ ...prev, [submissionId]: true }));
      onErrorRef.current(null);
      try {
        await api.recallSubmission(submissionId, opened.session.id);
        if (editText !== undefined) {
          prependDraftAndFocus(editText);
        }
        await refreshActiveThread();
      } catch (e) {
        onErrorRef.current(String(e));
      } finally {
        setRecallingIds((prev) => {
          const next = { ...prev };
          delete next[submissionId];
          return next;
        });
      }
    },
    [opened, prependDraftAndFocus, refreshActiveThread]
  );

  return {
    draft,
    setDraft,
    pendingImages,
    setPendingImages,
    pendingTerminals,
    setPendingTerminals,
    knownMentions,
    registerKnownMention,
    dragActive,
    setDragActive,
    cursorPos,
    setCursorPos,
    sending,
    policyMenuOpen,
    setPolicyMenuOpen,
    popoverDismissedFor,
    setPopoverDismissedFor,
    popoverIndex,
    setPopoverIndex,
    tabCycle,
    setTabCycle,
    steeringIds,
    recallingIds,
    textareaRef,
    fileInputRef,
    policyMenuRef,
    handleInsertAtContext,
    handleNativeClipboardPaste,
    handleAddImageFiles,
    attachTerminalSnapshot,
    handleSubmit,
    handleSteerQueued,
    handleRecallQueued,
    insertSpokenText,
    replaceDraftAndFocus,
    prependDraftAndFocus,
    clearDraft,
    draftAdapter,
  };
}

export type ComposerState = ReturnType<typeof useComposerState>;

interface UseComposerPopoversParams {
  composer: ComposerState;
  slashInput: SlashInputState;
  slashSuggestions: SlashSuggestion[];
  slashArgContext: SlashArgContext | null;
  isLive: boolean;
  workspace: string | undefined;
  workbenchTabs: WorkbenchTab[];
  activeWorkbenchTabId: string | null;
  readTerminalSnapshotById: (tabId?: string) => TerminalSnapshot | null;
  onError: (msg: string | null) => void;
}

export function useComposerPopovers({
  composer,
  slashInput,
  slashSuggestions,
  slashArgContext,
  isLive,
  workspace,
  workbenchTabs,
  activeWorkbenchTabId,
  readTerminalSnapshotById,
  onError,
}: UseComposerPopoversParams) {
  const {
    draft,
    cursorPos,
    tabCycle,
    popoverDismissedFor,
    setPopoverIndex,
    setPopoverDismissedFor,
    setTabCycle,
    setDraft,
    setCursorPos,
    knownMentions,
    registerKnownMention,
    textareaRef,
    attachTerminalSnapshot,
  } = composer;
  const [fileResults, setFileResults] = useState<string[]>([]);
  const [fileLoading, setFileLoading] = useState(false);
  const fileSearchGenRef = useRef(0);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  const mentionMatch = useMemo<{ start: number; end: number; query: string } | null>(() => {
    if (!isLive || !workspace) return null;
    const pos = Math.min(cursorPos, draft.length);
    const before = draft.slice(0, pos);
    const m = /(?:^|\s)@([^\s@]*)$/.exec(before);
    if (!m) return null;
    const query = m[1] ?? "";
    // Don't re-open the popover or unpack a committed inline pill when the caret sits right after it.
    if (query && knownMentions.has(query)) return null;
    const atIndex = before.lastIndexOf("@");
    if (atIndex < 0) return null;
    return { start: atIndex, end: pos, query };
  }, [cursorPos, draft, isLive, knownMentions, workspace]);

  const popoverKey =
    slashInput?.stage === "command"
      ? `slash:${slashInput.query}`
      : slashInput?.stage === "arg" && slashArgContext
        ? `slash-arg:${slashInput.cmd}:${
            tabCycle &&
            tabCycle.cmd === slashInput.cmd &&
            slashInput.rawArg.toLowerCase() === tabCycle.lastFilled.toLowerCase()
              ? tabCycle.baseQuery
              : slashInput.rawArg
          }`
        : mentionMatch !== null
          ? `mention:${mentionMatch.start}:${mentionMatch.query}`
          : null;

  const slashPopoverOpen =
    slashInput?.stage === "command" &&
    slashSuggestions.length > 0 &&
    popoverDismissedFor !== popoverKey;

  const slashArgPopoverOpen =
    slashInput?.stage === "arg" &&
    slashArgContext !== null &&
    popoverDismissedFor !== popoverKey;

  const filePopoverOpen =
    !slashPopoverOpen &&
    !slashArgPopoverOpen &&
    mentionMatch !== null &&
    popoverDismissedFor !== popoverKey;

  useEffect(() => {
    setPopoverIndex(0);
    if (popoverKey === null) {
      setPopoverDismissedFor(null);
      setTabCycle(null);
    }
  }, [popoverKey, setPopoverDismissedFor, setPopoverIndex, setTabCycle]);

  // Clear cached @mention results whenever the active workspace changes
  useEffect(() => {
    setFileResults([]);
  }, [workspace]);

  // Debounced workspace file search for @mention
  useEffect(() => {
    if (!filePopoverOpen || !mentionMatch || !workspace) {
      fileSearchGenRef.current += 1;
      setFileLoading(false);
      return;
    }
    const ws = workspace;
    const q = mentionMatch.query;
    const gen = ++fileSearchGenRef.current;
    setFileLoading(true);
    const timer = window.setTimeout(() => {
      api
        .listWorkspaceFiles(ws, q)
        .then((files) => {
          if (fileSearchGenRef.current === gen) {
            setFileResults(files.slice(0, 12));
          }
        })
        .catch(() => {
          if (fileSearchGenRef.current === gen) {
            setFileResults([]);
          }
        })
        .finally(() => {
          if (fileSearchGenRef.current === gen) {
            setFileLoading(false);
          }
        });
    }, 70);
    return () => {
      window.clearTimeout(timer);
      fileSearchGenRef.current += 1;
      setFileLoading(false);
    };
  }, [filePopoverOpen, mentionMatch, workspace]);

  const terminalMentionItems = useMemo<MentionSpecialItem[]>(() => {
    if (!mentionMatch) return [];
    const termTabs = workbenchTabs.filter((t) => t.kind === "terminal");
    if (termTabs.length === 0) return [];
    const rawQ = mentionMatch.query.toLowerCase();
    const activeTerm =
      termTabs.find((t) => t.id === activeWorkbenchTabId) ?? termTabs[termTabs.length - 1];
    const items: MentionSpecialItem[] = [];
    if (
      rawQ === "" ||
      "terminal".startsWith(rawQ) ||
      activeTerm.title.toLowerCase().includes(rawQ)
    ) {
      items.push({
        id: `special-term-active`,
        kind: "terminal",
        label: "@terminal",
        detail: `${activeTerm.title} · attach selection or recent output`,
        tabId: activeTerm.id,
      });
    }
    if (termTabs.length > 1) {
      for (const tab of termTabs) {
        if (tab.id === activeTerm.id) continue;
        const slug = `terminal:${tab.title.toLowerCase().replace(/\s+/g, "-")}`;
        if (rawQ === "" || slug.includes(rawQ) || tab.title.toLowerCase().includes(rawQ)) {
          items.push({
            id: `special-term-${tab.id}`,
            kind: "terminal",
            label: `@${slug}`,
            detail: `${tab.title} · attach selection or recent output`,
            tabId: tab.id,
          });
        }
      }
    }
    return items;
  }, [activeWorkbenchTabId, mentionMatch, workbenchTabs]);

  const pickSpecialMention = useCallback(
    (item: MentionSpecialItem) => {
      const snap = readTerminalSnapshotById(item.tabId);
      if (mentionMatch) {
        const before = draft.slice(0, mentionMatch.start);
        const after = draft.slice(mentionMatch.end);
        const next = `${before}${after}`;
        const nextPos = before.length;
        setDraft(next);
        setCursorPos(nextPos);
        setPopoverDismissedFor(null);
        window.requestAnimationFrame(() => {
          const ta = textareaRef.current;
          if (ta) {
            ta.focus();
            ta.setSelectionRange(nextPos, nextPos);
          }
        });
      }
      if (!snap) {
        onErrorRef.current(
          "Terminal has no output yet — run a command or select text first."
        );
        return;
      }
      attachTerminalSnapshot(snap);
    },
    [
      attachTerminalSnapshot,
      draft,
      mentionMatch,
      readTerminalSnapshotById,
      setCursorPos,
      setDraft,
      setPopoverDismissedFor,
      textareaRef,
    ]
  );

  const insertMentionAtCaret = useCallback(
    (filePath: string) => {
      const normalized = filePath.trim();
      if (!normalized) return;
      registerKnownMention(normalized);
      const token = `@${normalized}`;
      let next: string;
      let nextPos: number;
      if (mentionMatch) {
        const before = draft.slice(0, mentionMatch.start);
        const after = draft.slice(mentionMatch.end);
        const trail = after.startsWith(" ") ? "" : " ";
        next = `${before}${token}${trail}${after}`;
        nextPos = before.length + token.length + trail.length;
      } else {
        const ta = textareaRef.current;
        const sel = ta
          ? ta.getSelectionRange()
          : { start: draft.length, end: draft.length };
        const before = draft.slice(0, sel.start);
        const after = draft.slice(sel.end);
        const lead = before.length > 0 && !/\s$/.test(before) ? " " : "";
        const trail = after.startsWith(" ") ? "" : " ";
        next = `${before}${lead}${token}${trail}${after}`;
        nextPos = before.length + lead.length + token.length + trail.length;
      }
      setDraft(next);
      setCursorPos(nextPos);
      setPopoverDismissedFor(null);
      window.requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (ta) {
          ta.focus();
          ta.setSelectionRange(nextPos, nextPos);
        }
      });
    },
    [
      draft,
      mentionMatch,
      registerKnownMention,
      setCursorPos,
      setDraft,
      setPopoverDismissedFor,
      textareaRef,
    ]
  );

  return {
    fileResults,
    fileLoading,
    mentionMatch,
    popoverKey,
    slashPopoverOpen,
    slashArgPopoverOpen,
    filePopoverOpen,
    terminalMentionItems,
    pickSpecialMention,
    insertMentionAtCaret,
  };
}

export type ComposerPopoverState = ReturnType<typeof useComposerPopovers>;
