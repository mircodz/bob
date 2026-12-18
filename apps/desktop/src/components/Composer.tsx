import React from "react";
import {
  AtSign,
  Check,
  CheckCheck,
  ChevronDown,
  Compass,
  CornerDownLeft,
  FileText,
  Folder,
  ImagePlus,
  Loader2,
  Mic,
  MicOff,
  Play,
  Send,
  Shield,
  Square,
  Terminal,
  X,
  Zap,
} from "lucide-react";
import type { SlashArgContext, SlashInputState } from "../hooks/useCommandRegistry";
import type {
  ComposerPopoverState,
  ComposerState,
} from "../hooks/useComposerState";
import type { VoiceUiState } from "../hooks/useVoiceDictation";
import type {
  OpenedSessionDto,
  PermissionMode,
  Profile,
  ReasoningEffort,
  ThreadSummary,
  TodoItem,
  VoiceStatusDto,
} from "../types/bob";
import {
  ALLOWED_IMAGE_TYPES,
  compactModelLabel,
  IMAGE_PATH_EXT_RE,
  mentionFileName,
  REASONING_DESC,
  REASONING_LEVELS,
  REASONING_SHORT,
} from "../utils/composer";
import { formatBytes, modelProvider, shortModelName } from "../utils/format";
import type { QueuedMessageItem } from "../utils/transcript";
import {
  FilePopover,
  SlashArgPopover,
  SlashPopover,
  type SlashSuggestion,
} from "./ComposerPopover";
import { TodoShelf } from "./PromptDeck";
import { QueuedMessagesShelf } from "./QueuedMessagesShelf";
import { SelectMenu } from "./SelectMenu";

interface ComposerProps {
  opened: OpenedSessionDto;
  isRootThread: boolean;
  activeThreadSummary: ThreadSummary | null;
  isThreadBusy: boolean;
  isThreadStopping: boolean;
  isThreadHeldOrInterrupted: boolean;
  activeTodos: TodoItem[];
  queuedMessages: QueuedMessageItem[];
  currentMode: PermissionMode;
  currentYolo: boolean;
  currentProfile: Profile | null;
  composer: ComposerState;
  popovers: ComposerPopoverState;
  commands: {
    slashInput: SlashInputState;
    slashSuggestions: SlashSuggestion[];
    slashArgContext: SlashArgContext | null;
    modelOptions: string[];
    hasMultipleModelProviders: boolean;
    executeSlashCommand: (raw: string) => Promise<boolean>;
  };
  voice: {
    voiceStatus: VoiceStatusDto | null;
    voiceState: VoiceUiState;
    voiceLevel: number;
    handleToggleVoice: () => Promise<void>;
    handleCancelVoice: () => Promise<void>;
  };
  onOpenFileInWorkbench: (filePath: string) => void;
  onInspectText: (title: string, text: string) => void;
  onInspectImage: (title: string, imageUrl: string, imageMeta?: string) => void;
  onSelectPolicyOption: (choice: "normal" | "auto_accept" | "plan" | "yolo") => Promise<void>;
  onModelChange: (model: string, reasoning?: ReasoningEffort) => Promise<void>;
  onResumeActiveThread: () => void;
  onStopActiveThread: () => void;
}

export const Composer: React.FC<ComposerProps> = ({
  opened,
  isRootThread,
  activeThreadSummary,
  isThreadBusy,
  isThreadStopping,
  isThreadHeldOrInterrupted,
  activeTodos,
  queuedMessages,
  currentMode,
  currentYolo,
  currentProfile,
  composer,
  popovers,
  commands,
  voice,
  onOpenFileInWorkbench,
  onInspectText,
  onInspectImage,
  onSelectPolicyOption,
  onModelChange,
  onResumeActiveThread,
  onStopActiveThread,
}) => {
  const {
    draft,
    setDraft,
    pendingImages,
    setPendingImages,
    pendingTerminals,
    setPendingTerminals,
    pendingFiles,
    setPendingFiles,
    dragActive,
    setDragActive: onSetDragActive,
    setCursorPos: onCursorPosChange,
    sending,
    policyMenuOpen,
    setPolicyMenuOpen: onSetPolicyMenuOpen,
    popoverIndex,
    setPopoverIndex: onSetPopoverIndex,
    tabCycle,
    setTabCycle: onSetTabCycle,
    steeringIds,
    recallingIds,
    textareaRef,
    fileInputRef,
    policyMenuRef,
    handleInsertAtContext: onInsertAtContext,
    handleNativeClipboardPaste: onNativeClipboardPaste,
    handleAddImageFiles: onAddImageFiles,
    handleSubmit: onSubmit,
    handleSteerQueued: onSteerQueued,
    handleRecallQueued: onRecallQueued,
    replaceDraftAndFocus: onReplaceDraftAndFocus,
  } = composer;
  const {
    fileResults,
    fileLoading,
    mentionMatch,
    slashPopoverOpen,
    slashArgPopoverOpen,
    filePopoverOpen,
    terminalMentionItems,
    pickSpecialMention: onPickSpecialMention,
    insertMentionAtCaret: onInsertMentionAtCaret,
  } = popovers;
  const {
    slashInput,
    slashSuggestions,
    slashArgContext,
    modelOptions,
    hasMultipleModelProviders,
    executeSlashCommand: onExecuteSlashCommand,
  } = commands;
  const {
    voiceStatus,
    voiceState,
    voiceLevel,
    handleToggleVoice: onToggleVoice,
    handleCancelVoice: onCancelVoice,
  } = voice;

  const onDraftChange = (val: string, pos: number) => {
    setDraft(val);
    onCursorPosChange(pos);
  };
  const onRemovePendingFile = (filePath: string) =>
    setPendingFiles((prev) => prev.filter((item) => item !== filePath));
  const onRemovePendingTerminal = (id: string) =>
    setPendingTerminals((prev) => prev.filter((item) => item.id !== id));
  const onRemovePendingImage = (id: string) =>
    setPendingImages((prev) => prev.filter((item) => item.id !== id));

  const hasTodos = activeTodos.length > 0;

  return (
    <div className="composer-wrap">
      {slashPopoverOpen && (
        <SlashPopover
          items={slashSuggestions}
          activeIndex={Math.min(popoverIndex, slashSuggestions.length - 1)}
          onHover={onSetPopoverIndex}
          onPick={(item) => {
            onSetTabCycle(null);
            if (item.needsArg) {
              const next = `${item.slash} `;
              onReplaceDraftAndFocus(next, true);
            } else {
              void onExecuteSlashCommand(item.slash);
            }
          }}
        />
      )}
      {slashArgPopoverOpen && slashArgContext && (
        <SlashArgPopover
          title={slashArgContext.title}
          subtitle={slashArgContext.subtitle}
          options={slashArgContext.options}
          emptyText={slashArgContext.emptyText}
          activeIndex={Math.min(
            popoverIndex,
            Math.max(0, slashArgContext.options.length - 1)
          )}
          onHover={onSetPopoverIndex}
          onPick={(opt) => {
            void opt.run();
          }}
        />
      )}
      {filePopoverOpen && mentionMatch && (
        <FilePopover
          query={mentionMatch.query}
          files={fileResults}
          specialItems={terminalMentionItems}
          loading={fileLoading}
          activeIndex={Math.min(
            popoverIndex,
            Math.max(0, terminalMentionItems.length + fileResults.length - 1)
          )}
          onHover={onSetPopoverIndex}
          onPick={onInsertMentionAtCaret}
          onPickSpecial={onPickSpecialMention}
        />
      )}

      <div
        className={`composer-shell ${
          hasTodos
            ? "has-todos has-shelf"
            : queuedMessages.length > 0
              ? "has-shelf"
              : ""
        } ${dragActive ? "drag-active" : ""}`}
        onDragOver={(e) => {
          if (opened.mode !== "live") return;
          if (e.dataTransfer.types.includes("Files")) {
            e.preventDefault();
            onSetDragActive(true);
          }
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
            onSetDragActive(false);
          }
        }}
        onDrop={(e) => {
          onSetDragActive(false);
          if (opened.mode !== "live") return;
          const files = Array.from(e.dataTransfer.files).filter((f) =>
            f.type.startsWith("image/")
          );
          if (files.length > 0) {
            e.preventDefault();
            void onAddImageFiles(files);
          }
        }}
      >
        <TodoShelf key={opened.session.id} todos={activeTodos} embedded />
        <QueuedMessagesShelf
          mode={opened.mode}
          queuedMessages={queuedMessages}
          hasTodos={hasTodos}
          steeringIds={steeringIds}
          recallingIds={recallingIds}
          onSteer={(id) => void onSteerQueued(id)}
          onRecall={(id, editText) => void onRecallQueued(id, editText)}
        />
        <div className="composer-box">
          <input
            ref={fileInputRef}
            type="file"
            accept="image/png,image/jpeg,image/webp,image/gif"
            multiple
            style={{ display: "none" }}
            onChange={(e) => {
              if (e.target.files && e.target.files.length > 0) {
                void onAddImageFiles(e.target.files);
                e.target.value = "";
              }
            }}
          />

          {(pendingFiles.length > 0 ||
            pendingImages.length > 0 ||
            pendingTerminals.length > 0) && (
            <div className="pending-images-strip">
              {pendingFiles.map((filePath) => {
                const isDir = filePath.endsWith("/");
                const label = mentionFileName(filePath);
                return (
                  <div key={filePath} className="pending-file-chip">
                    <button
                      type="button"
                      className="pending-file-btn"
                      title={
                        isDir
                          ? filePath
                          : `${filePath} — click to open in Files`
                      }
                      onClick={() => {
                        if (!isDir) onOpenFileInWorkbench(filePath);
                      }}
                    >
                      {isDir ? <Folder size={11} /> : <FileText size={11} />}
                      <span className="pending-file-name mono">{label}</span>
                    </button>
                    <button
                      type="button"
                      className="pending-image-remove"
                      title={`Remove ${label}`}
                      onClick={() => onRemovePendingFile(filePath)}
                    >
                      <X size={11} />
                    </button>
                  </div>
                );
              })}
              {pendingTerminals.map((term) => (
                <div key={term.id} className="pending-terminal-chip">
                  <button
                    type="button"
                    className="pending-image-preview-btn"
                    title={`${term.title} (${term.isSelection ? "selection" : "recent output"}, ${term.lineCount} lines) — click to preview`}
                    onClick={() =>
                      onInspectText(
                        `Terminal · ${term.title} (${term.isSelection ? "selection" : `${term.lineCount} lines`})`,
                        term.text
                      )
                    }
                  >
                    <Terminal size={12} color="var(--accent)" />
                    <span className="pending-image-name mono">
                      {term.title}
                      {term.isSelection ? " sel" : ""} · {term.lineCount}L
                    </span>
                  </button>
                  <button
                    type="button"
                    className="pending-image-remove"
                    title="Remove terminal output"
                    onClick={() => onRemovePendingTerminal(term.id)}
                  >
                    <X size={11} />
                  </button>
                </div>
              ))}
              {pendingImages.map((img) => (
                <div key={img.id} className="pending-image-chip">
                  <button
                    type="button"
                    className="pending-image-preview-btn"
                    title={`${img.filename} (${formatBytes(img.bytes)}) — click to preview`}
                    onClick={() =>
                      onInspectImage(
                        img.filename,
                        img.dataUrl,
                        `${img.mediaType.replace(/^image\//, "").toUpperCase()} · ${formatBytes(img.bytes)}`
                      )
                    }
                  >
                    <img
                      src={img.dataUrl}
                      alt={img.filename}
                      className="pending-image-thumb"
                    />
                    <span className="pending-image-name">{img.filename}</span>
                  </button>
                  <button
                    type="button"
                    className="pending-image-remove"
                    title="Remove image"
                    onClick={() => onRemovePendingImage(img.id)}
                  >
                    <X size={11} />
                  </button>
                </div>
              ))}
            </div>
          )}

          {voiceState !== "idle" && (
            <div className="voice-live-pill">
              {voiceState === "listening" ? (
                <>
                  <span className="voice-rec-dot" />
                  <span className="voice-live-label">Listening</span>
                  <div className="voice-bars" aria-hidden="true">
                    {[0.35, 0.7, 1.0, 0.75, 0.45].map((weight, i) => {
                      const h = Math.max(
                        3,
                        Math.min(14, Math.round(3 + voiceLevel * 12 * weight))
                      );
                      return (
                        <span
                          key={i}
                          className="voice-bar"
                          style={{ height: `${h}px` }}
                        />
                      );
                    })}
                  </div>
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ height: 22, padding: "0 8px", fontSize: 11 }}
                    onClick={() => void onToggleVoice()}
                    title="Finish and transcribe (Ctrl+R)"
                  >
                    Done
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 22, width: 22, padding: 0 }}
                    onClick={() => void onCancelVoice()}
                    title="Cancel recording (Esc)"
                  >
                    <X size={12} />
                  </button>
                </>
              ) : (
                <>
                  <Loader2 size={12} className="spin" color="var(--accent)" />
                  <span className="voice-live-label">
                    {voiceState === "loading"
                      ? "Loading Whisper model…"
                      : "Transcribing…"}
                  </span>
                  {voiceState === "loading" && (
                    <button
                      type="button"
                      className="btn-ghost"
                      style={{ height: 22, width: 22, padding: 0 }}
                      onClick={() => void onCancelVoice()}
                      title="Cancel (Esc)"
                    >
                      <X size={12} />
                    </button>
                  )}
                </>
              )}
            </div>
          )}

          <textarea
            ref={textareaRef}
            className="composer-textarea"
            rows={1}
            disabled={opened.mode !== "live"}
            placeholder={
              opened.mode === "read_only"
                ? "Read-only Live Inspect — watching updates from the active CLI session…"
                : opened.mode === "connecting"
                  ? "Attaching live session…"
                  : isThreadBusy
                    ? "Queue follow-up… (Enter to queue · ⌘↵ / ⌥↵ to steer now · Esc to stop)"
                    : isRootThread
                      ? "Ask bob anything… (/ commands, @ files, paste images, Ctrl+R voice)"
                      : `Message ${activeThreadSummary?.name || "agent"}…`
            }
            value={draft}
            onPaste={(e) => {
              if (opened.mode !== "live") return;
              const items = Array.from(e.clipboardData?.items ?? []);
              const directImageFiles = items
                .filter(
                  (item) =>
                    item.kind === "file" &&
                    ALLOWED_IMAGE_TYPES.has(item.type.toLowerCase())
                )
                .map((item) => item.getAsFile())
                .filter((f): f is File => f !== null);
              if (directImageFiles.length > 0) {
                e.preventDefault();
                void onAddImageFiles(directImageFiles);
                return;
              }
              const fallbackWebImages = Array.from(
                e.clipboardData?.files ?? []
              ).filter((f) => ALLOWED_IMAGE_TYPES.has(f.type.toLowerCase()));
              if (fallbackWebImages.length > 0) {
                e.preventDefault();
                void onAddImageFiles(fallbackWebImages);
                return;
              }
              // Detect non-web image formats (e.g. macOS TIFF/Preview/Finder copy),
              // empty-file clipboardData, or pasted local image file paths -> read
              // natively via OS pasteboard with safe text fallback.
              const types = Array.from(e.clipboardData?.types ?? []);
              const plainText = e.clipboardData?.getData("text/plain") ?? "";
              const trimmedText = plainText.trim();
              const hasNativeImageSignal =
                types.some(
                  (t) => t === "Files" || t.toLowerCase().startsWith("image/")
                ) ||
                items.some((i) => i.kind === "file") ||
                trimmedText.length === 0 ||
                (!trimmedText.includes("\n") &&
                  trimmedText.length <= 4096 &&
                  IMAGE_PATH_EXT_RE.test(trimmedText));
              if (hasNativeImageSignal) {
                e.preventDefault();
                void onNativeClipboardPaste({
                  insertTextFallback: true,
                  fallbackText: plainText,
                });
              }
            }}
            onChange={(e) => {
              onSetTabCycle(null);
              onDraftChange(
                e.target.value,
                e.target.selectionStart ?? e.target.value.length
              );
            }}
            onSelect={(e) => {
              onCursorPosChange(e.currentTarget.selectionStart ?? 0);
            }}
            onKeyDown={(e) => {
              if (slashPopoverOpen) {
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  onSetPopoverIndex((i) => (i + 1) % slashSuggestions.length);
                  return;
                }
                if (e.key === "ArrowUp") {
                  e.preventDefault();
                  onSetPopoverIndex(
                    (i) =>
                      (i - 1 + slashSuggestions.length) % slashSuggestions.length
                  );
                  return;
                }
                if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
                  const picked =
                    slashSuggestions[
                      Math.min(popoverIndex, slashSuggestions.length - 1)
                    ];
                  if (picked && !picked.disabled) {
                    e.preventDefault();
                    onSetTabCycle(null);
                    if (e.key === "Tab") {
                      const next = picked.hasArgs ? `${picked.slash} ` : picked.slash;
                      onDraftChange(next, next.length);
                    } else if (picked.needsArg) {
                      const next = `${picked.slash} `;
                      onDraftChange(next, next.length);
                    } else {
                      void onExecuteSlashCommand(picked.slash);
                    }
                    return;
                  }
                }
              } else if (slashArgPopoverOpen && slashArgContext) {
                const opts = slashArgContext.options;
                if (opts.length > 0) {
                  if (e.key === "ArrowDown") {
                    e.preventDefault();
                    onSetPopoverIndex((i) => (i + 1) % opts.length);
                    return;
                  }
                  if (e.key === "ArrowUp") {
                    e.preventDefault();
                    onSetPopoverIndex((i) => (i - 1 + opts.length) % opts.length);
                    return;
                  }
                  if (e.key === "Tab") {
                    e.preventDefault();
                    const curIdx = Math.min(popoverIndex, opts.length - 1);
                    const curOpt = opts[curIdx];
                    const rawArg =
                      slashInput?.stage === "arg" ? slashInput.rawArg : "";
                    const alreadyFilled =
                      rawArg.trim().toLowerCase() === curOpt.value.toLowerCase();
                    const nextIdx = alreadyFilled
                      ? (curIdx + (e.shiftKey ? -1 : 1) + opts.length) % opts.length
                      : curIdx;
                    const chosen = opts[nextIdx];
                    const baseQuery =
                      tabCycle && tabCycle.cmd === slashArgContext.cmd
                        ? tabCycle.baseQuery
                        : rawArg;
                    const nextDraft = `${slashArgContext.cmd} ${chosen.value}`;
                    onSetTabCycle({
                      cmd: slashArgContext.cmd,
                      baseQuery,
                      lastFilled: chosen.value,
                    });
                    onSetPopoverIndex(nextIdx);
                    onDraftChange(nextDraft, nextDraft.length);
                    return;
                  }
                  if (e.key === "Enter" && !e.shiftKey) {
                    const picked = opts[Math.min(popoverIndex, opts.length - 1)];
                    if (picked) {
                      e.preventDefault();
                      void picked.run();
                      return;
                    }
                  }
                }
              } else if (
                filePopoverOpen &&
                terminalMentionItems.length + fileResults.length > 0
              ) {
                const totalCount =
                  terminalMentionItems.length + fileResults.length;
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  onSetPopoverIndex((i) => (i + 1) % totalCount);
                  return;
                }
                if (e.key === "ArrowUp") {
                  e.preventDefault();
                  onSetPopoverIndex((i) => (i - 1 + totalCount) % totalCount);
                  return;
                }
                if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
                  const clampedIdx = Math.min(popoverIndex, totalCount - 1);
                  if (clampedIdx < terminalMentionItems.length) {
                    const special = terminalMentionItems[clampedIdx];
                    if (special) {
                      e.preventDefault();
                      onPickSpecialMention(special);
                      return;
                    }
                  } else {
                    const picked =
                      fileResults[clampedIdx - terminalMentionItems.length];
                    if (picked) {
                      e.preventDefault();
                      onInsertMentionAtCaret(picked);
                      return;
                    }
                  }
                }
              }
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void onSubmit(
                  isThreadBusy && (e.metaKey || e.ctrlKey || e.altKey)
                );
              }
            }}
          />

          <div className="composer-footer">
            <div className="composer-controls">
              <div className="policy-dropdown" ref={policyMenuRef}>
                <button
                  type="button"
                  disabled={opened.mode !== "live"}
                  className={`composer-chip ${
                    currentMode === "plan"
                      ? "plan"
                      : currentYolo
                        ? "yolo"
                        : currentMode === "auto_accept"
                          ? "auto"
                          : ""
                  }`}
                  onClick={() => onSetPolicyMenuOpen((v) => !v)}
                  title={
                    currentMode === "plan"
                      ? currentYolo
                        ? "Plan mode (read-only) · YOLO armed"
                        : "Plan mode — read-only planning"
                      : currentYolo
                        ? "YOLO mode — auto-approves all tool calls"
                        : currentMode === "auto_accept"
                          ? "Auto-Accept — auto-approves file edits"
                          : "Ask — confirms edits and commands"
                  }
                >
                  {currentMode === "plan" ? (
                    <Compass size={11} />
                  ) : currentYolo ? (
                    <Zap size={11} />
                  ) : currentMode === "auto_accept" ? (
                    <CheckCheck size={11} />
                  ) : (
                    <Shield size={11} />
                  )}
                  <span>
                    {currentMode === "plan"
                      ? currentYolo
                        ? "Plan · YOLO"
                        : "Plan"
                      : currentYolo
                        ? "YOLO"
                        : currentMode === "auto_accept"
                          ? "Auto"
                          : "Ask"}
                  </span>
                  <ChevronDown
                    size={10}
                    className={`chip-caret ${policyMenuOpen ? "open" : ""}`}
                  />
                </button>

                {policyMenuOpen && (
                  <div className="policy-menu" role="menu">
                    {(
                      [
                        {
                          id: "normal" as const,
                          label: "Ask",
                          desc: "Confirm edits & commands",
                          icon: <Shield size={12} />,
                          active: !currentYolo && currentMode === "normal",
                        },
                        {
                          id: "auto_accept" as const,
                          label: "Auto-Accept",
                          desc: "Auto-approve file edits",
                          icon: <CheckCheck size={12} />,
                          active: !currentYolo && currentMode === "auto_accept",
                        },
                        {
                          id: "plan" as const,
                          label: "Plan",
                          desc: "Read-only planning mode",
                          icon: <Compass size={12} />,
                          active: currentMode === "plan",
                        },
                        {
                          id: "yolo" as const,
                          label: "YOLO",
                          desc: "Bypass all approval prompts",
                          icon: <Zap size={12} />,
                          active: currentYolo && currentMode !== "plan",
                          tone: "yolo",
                        },
                      ]
                    ).map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        role="menuitemradio"
                        aria-checked={opt.active}
                        className={`policy-menu-item ${opt.active ? "active" : ""} ${
                          opt.tone ?? ""
                        }`}
                        onClick={() => {
                          onSetPolicyMenuOpen(false);
                          void onSelectPolicyOption(opt.id);
                        }}
                      >
                        <span className="policy-menu-icon">{opt.icon}</span>
                        <span className="policy-menu-copy">
                          <span className="policy-menu-label">{opt.label}</span>
                          <span className="policy-menu-desc">{opt.desc}</span>
                        </span>
                        {opt.active && <Check size={12} className="policy-menu-check" />}
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {currentProfile && (
                <>
                  <SelectMenu
                    variant="pill"
                    placement="top"
                    disabled={opened.mode !== "live"}
                    ariaLabel="Model"
                    title={`Model: ${currentProfile.model}`}
                    value={currentProfile.model}
                    triggerLabel={compactModelLabel(
                      currentProfile.model,
                      hasMultipleModelProviders
                    )}
                    valueClassName="model"
                    menuWidth={272}
                    maxHeight={300}
                    searchable={modelOptions.length > 8}
                    searchPlaceholder="Filter models…"
                    options={modelOptions.map((m) => {
                      const prov = modelProvider(m);
                      return {
                        value: m,
                        label: shortModelName(m),
                        badge:
                          hasMultipleModelProviders && prov ? prov : undefined,
                        mono: true,
                        keywords: m,
                      };
                    })}
                    onChange={(nextModel) =>
                      void onModelChange(nextModel, currentProfile.reasoning)
                    }
                  />

                  <SelectMenu<ReasoningEffort>
                    variant="pill"
                    placement="top"
                    disabled={opened.mode !== "live"}
                    ariaLabel="Thinking effort"
                    title={`Thinking effort: ${currentProfile.reasoning}`}
                    value={currentProfile.reasoning}
                    triggerLabel={REASONING_SHORT[currentProfile.reasoning]}
                    menuWidth={220}
                    leadingIcon={
                      <svg
                        width="10"
                        height="10"
                        viewBox="0 0 10 10"
                        fill="currentColor"
                        className="chip-leading-icon"
                        aria-hidden="true"
                      >
                        <path d="M5 0.5 6.2 3.8 9.5 5 6.2 6.2 5 9.5 3.8 6.2 0.5 5 3.8 3.8Z" />
                      </svg>
                    }
                    options={REASONING_LEVELS.map((lvl) => ({
                      value: lvl,
                      label: lvl === "medium" ? "Medium" : REASONING_SHORT[lvl],
                      description: REASONING_DESC[lvl],
                    }))}
                    onChange={(nextReasoning) =>
                      void onModelChange(currentProfile.model, nextReasoning)
                    }
                  />
                </>
              )}
            </div>

            <div className="composer-actions">
              {opened.mode === "live" && (
                <>
                  <button
                    type="button"
                    className="btn-ghost composer-icon-btn"
                    title="Add file context (@)"
                    onClick={onInsertAtContext}
                  >
                    <AtSign size={13} />
                  </button>

                  <button
                    type="button"
                    className="btn-ghost composer-icon-btn"
                    title="Attach image (PNG, JPEG, WebP, GIF — or Cmd/Ctrl+V / drop)"
                    onClick={() => fileInputRef.current?.click()}
                  >
                    <ImagePlus size={13} />
                  </button>

                  {voiceStatus?.supported !== false && (
                    <button
                      type="button"
                      className={`btn-ghost composer-icon-btn ${
                        voiceState === "listening" ? "voice-mic-active" : ""
                      }`}
                      disabled={voiceState === "transcribing"}
                      onClick={() => void onToggleVoice()}
                      title={
                        voiceState === "listening"
                          ? "Stop and transcribe (Ctrl+R)"
                          : voiceStatus?.active_model
                            ? `Dictate with Whisper ${voiceStatus.active_model} (Ctrl+R)`
                            : "Voice dictation (Ctrl+R)"
                      }
                    >
                      {voiceState === "listening" ? (
                        <MicOff size={13} />
                      ) : voiceState === "loading" ||
                        voiceState === "transcribing" ? (
                        <Loader2 size={13} className="spin" />
                      ) : (
                        <Mic size={13} />
                      )}
                    </button>
                  )}
                </>
              )}

              {opened.mode === "live" && isThreadHeldOrInterrupted && (
                <button
                  type="button"
                  className="btn-secondary composer-act-btn"
                  onClick={onResumeActiveThread}
                >
                  <Play size={11} color="var(--green)" />
                  Resume
                </button>
              )}

              {opened.mode === "live" && isThreadBusy && (
                <button
                  type="button"
                  className="btn-danger composer-act-btn"
                  disabled={isThreadStopping}
                  onClick={onStopActiveThread}
                >
                  {isThreadStopping ? (
                    <Loader2 size={11} className="spin" />
                  ) : (
                    <Square size={11} />
                  )}
                  {isThreadStopping ? "Stopping…" : "Stop"}
                </button>
              )}

              <button
                type="button"
                className="btn-primary composer-send-btn"
                disabled={
                  opened.mode !== "live" ||
                  (!draft.trim() &&
                    pendingFiles.length === 0 &&
                    pendingImages.length === 0 &&
                    pendingTerminals.length === 0) ||
                  sending
                }
                title={
                  isThreadBusy
                    ? "Queue for after this turn (Enter) · Cmd/Alt+Enter to steer immediately"
                    : "Send message (Enter)"
                }
                onClick={() => void onSubmit(false)}
              >
                {isThreadBusy ? (
                  <>
                    <CornerDownLeft size={12} />
                    Queue
                  </>
                ) : (
                  <>
                    <Send size={12} />
                    Send
                  </>
                )}
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
