import type React from "react";
import { useEffect } from "react";
import type { SettingsTab } from "../components/SettingsModal";
import type { OpenTab } from "../components/TabBar";
import type { OpenedSessionDto } from "../types/bob";
import { ALLOWED_IMAGE_TYPES, IS_MAC } from "../utils/composer";
import type { ComposerPopoverState, ComposerState } from "./useComposerState";
import type { VoiceUiState } from "./useVoiceDictation";

interface UseGlobalShortcutsParams {
  nav: "sessions" | "stats" | "memories" | "diagnostics";
  sessionTabs: {
    onboardingActive: boolean;
    openedRef: React.RefObject<OpenedSessionDto | null>;
    activeTabIdRef: React.RefObject<string | null>;
    openTabsRef: React.RefObject<OpenTab[]>;
    isLive: boolean;
    isThreadBusy: boolean;
    selectedThreadId: string;
    closeTab: (sessionId: string) => Promise<void>;
    openSession: (sessionId: string) => Promise<void>;
    handleStopThread: (threadId: string) => void;
  };
  composer: Pick<
    ComposerState,
    | "textareaRef"
    | "policyMenuOpen"
    | "setPolicyMenuOpen"
    | "setPopoverDismissedFor"
    | "handleAddImageFiles"
    | "handleNativeClipboardPaste"
  >;
  popovers: Pick<
    ComposerPopoverState,
    "slashPopoverOpen" | "slashArgPopoverOpen" | "filePopoverOpen" | "popoverKey"
  >;
  voice: {
    voiceState: VoiceUiState;
    handleToggleVoice: () => Promise<void>;
    handleCancelVoice: () => Promise<void>;
  };
  paletteOpen: boolean;
  setPaletteOpen: React.Dispatch<React.SetStateAction<boolean>>;
  findOpen: boolean;
  setFindOpen: React.Dispatch<React.SetStateAction<boolean>>;
  onOpenFind: () => void;
  settingsTab: SettingsTab | null;
  setSettingsTab: React.Dispatch<React.SetStateAction<SettingsTab | null>>;
  inspectorOpen: boolean;
  onCloseInspector: () => void;
  jobsModalOpen: boolean;
  setJobsModalOpen: React.Dispatch<React.SetStateAction<boolean>>;
  newSessionOpen: boolean;
  setNewSessionOpen: React.Dispatch<React.SetStateAction<boolean>>;
  onToggleSidebar: () => void;
  setAgentsOpen: React.Dispatch<React.SetStateAction<boolean>>;
}

// Global keyboard shortcuts:
// Cmd/Ctrl+F (Find in thread), Cmd/Ctrl+K (Palette), Cmd/Ctrl+N (New Session),
// Cmd/Ctrl+B (Toggle Left Sidebar), Cmd/Ctrl+W (Close Tab), Cmd/Ctrl+1..9 (Switch Tab),
// Ctrl+T (Side panel — no Ctrl+G), Ctrl+R (Voice dictation), Cmd/Ctrl+V (native clipboard paste),
// Esc (cancel voice -> close overlay/find/popover -> stop active turn).
export function useGlobalShortcuts({
  nav,
  sessionTabs,
  composer,
  popovers,
  voice,
  paletteOpen,
  setPaletteOpen,
  findOpen,
  setFindOpen,
  onOpenFind,
  settingsTab,
  setSettingsTab,
  inspectorOpen,
  onCloseInspector,
  jobsModalOpen,
  setJobsModalOpen,
  newSessionOpen,
  setNewSessionOpen,
  onToggleSidebar,
  setAgentsOpen,
}: UseGlobalShortcutsParams) {
  const {
    onboardingActive,
    openedRef,
    activeTabIdRef,
    openTabsRef,
    isLive,
    isThreadBusy,
    selectedThreadId,
    closeTab: onCloseTab,
    openSession: onOpenSession,
    handleStopThread: onStopThread,
  } = sessionTabs;
  const {
    textareaRef,
    policyMenuOpen,
    setPolicyMenuOpen,
    setPopoverDismissedFor: onDismissPopover,
    handleAddImageFiles: onAddImageFiles,
    handleNativeClipboardPaste: onNativeClipboardPaste,
  } = composer;
  const {
    slashPopoverOpen,
    slashArgPopoverOpen,
    filePopoverOpen,
    popoverKey,
  } = popovers;
  const {
    voiceState,
    handleToggleVoice: onToggleVoice,
    handleCancelVoice: onCancelVoice,
  } = voice;
  useEffect(() => {
    if (onboardingActive) return;

    const onKeyDown = (e: KeyboardEvent) => {
      const key = e.key.toLowerCase();
      const targetEl = e.target as HTMLElement | null;
      const inTerminal = Boolean(targetEl?.closest?.(".wb-terminal-host, .xterm"));
      const primaryMod = IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      const allowPrimaryShortcuts = primaryMod && !e.altKey && (!inTerminal || IS_MAC);

      if (allowPrimaryShortcuts && key === "f") {
        if (openedRef.current && nav === "sessions") {
          e.preventDefault();
          onOpenFind();
          return;
        }
      }
      if (allowPrimaryShortcuts && key === ",") {
        e.preventDefault();
        setSettingsTab((prev) => (prev ? null : "general"));
        return;
      }
      if (allowPrimaryShortcuts && key === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if (allowPrimaryShortcuts && key === "b") {
        e.preventDefault();
        onToggleSidebar();
        return;
      }
      if (allowPrimaryShortcuts && key === "n") {
        e.preventDefault();
        setPaletteOpen(false);
        setNewSessionOpen(true);
        return;
      }
      if (allowPrimaryShortcuts && key === "w") {
        if (activeTabIdRef.current) {
          e.preventDefault();
          void onCloseTab(activeTabIdRef.current);
          return;
        }
      }
      if (allowPrimaryShortcuts && /^[1-9]$/.test(e.key)) {
        const tabs = openTabsRef.current;
        if (tabs.length > 0) {
          e.preventDefault();
          const num = Number.parseInt(e.key, 10);
          const target = num === 9 ? tabs[tabs.length - 1] : tabs[num - 1];
          if (target) {
            void onOpenSession(target.sessionId);
          }
          return;
        }
      }
      if (!inTerminal && (e.metaKey || e.ctrlKey) && !e.altKey && key === "v") {
        const active = document.activeElement;
        const inComposer = active === textareaRef.current;
        const inOtherInput =
          active instanceof HTMLInputElement ||
          (active instanceof HTMLTextAreaElement && !inComposer);
        if (!inOtherInput && openedRef.current?.mode === "live") {
          // Inside the composer, let the OS native paste shortcut (Cmd+V on macOS,
          // Ctrl+V on Windows/Linux) flow to <textarea onPaste> so plain-text undo works.
          // Intercept Ctrl+V on macOS (WebKit doesn't fire paste) AND any Cmd/Ctrl+V
          // pressed while focus is outside an input (e.g. transcript viewport).
          const isMacCtrlV = IS_MAC && e.ctrlKey && !e.metaKey;
          if (!inComposer || isMacCtrlV) {
            e.preventDefault();
            void onNativeClipboardPaste({ insertTextFallback: true });
            return;
          }
        }
      }
      if (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && key === "t") {
        e.preventDefault();
        setAgentsOpen((v) => !v);
        return;
      }
      if (!inTerminal && e.ctrlKey && !e.metaKey && !e.altKey && key === "r") {
        if (isLive || voiceState !== "idle") {
          e.preventDefault();
          void onToggleVoice();
          return;
        }
      }
      if (!inTerminal && e.key === "Escape") {
        if (voiceState === "listening" || voiceState === "loading") {
          e.preventDefault();
          void onCancelVoice();
        } else if (policyMenuOpen) {
          e.preventDefault();
          setPolicyMenuOpen(false);
        } else if (paletteOpen) {
          e.preventDefault();
          setPaletteOpen(false);
        } else if (findOpen) {
          e.preventDefault();
          setFindOpen(false);
        } else if (settingsTab) {
          e.preventDefault();
          setSettingsTab(null);
        } else if (inspectorOpen) {
          e.preventDefault();
          onCloseInspector();
        } else if (jobsModalOpen) {
          e.preventDefault();
          setJobsModalOpen(false);
        } else if (newSessionOpen) {
          e.preventDefault();
          setNewSessionOpen(false);
        } else if (slashPopoverOpen || slashArgPopoverOpen || filePopoverOpen) {
          e.preventDefault();
          if (popoverKey) onDismissPopover(popoverKey);
        } else if (isLive && isThreadBusy && selectedThreadId && openedRef.current) {
          e.preventDefault();
          onStopThread(selectedThreadId);
        }
      }
    };

    const onWindowPaste = (e: ClipboardEvent) => {
      const targetEl = e.target as HTMLElement | null;
      const active = document.activeElement;
      if (
        targetEl?.closest?.(".wb-terminal-host, .xterm") ||
        (active instanceof HTMLElement &&
          active.closest(".wb-terminal-host, .xterm"))
      ) {
        return;
      }
      if (
        active instanceof HTMLInputElement ||
        active instanceof HTMLTextAreaElement
      ) {
        return;
      }
      if (openedRef.current?.mode !== "live") return;
      const items = Array.from(e.clipboardData?.items ?? []);
      const webImages = items
        .filter(
          (item) =>
            item.kind === "file" &&
            ALLOWED_IMAGE_TYPES.has(item.type.toLowerCase())
        )
        .map((item) => item.getAsFile())
        .filter((f): f is File => f !== null);
      if (webImages.length > 0) {
        e.preventDefault();
        void onAddImageFiles(webImages);
        textareaRef.current?.focus();
        return;
      }
      e.preventDefault();
      void onNativeClipboardPaste({ insertTextFallback: false });
    };

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("paste", onWindowPaste);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("paste", onWindowPaste);
    };
  }, [
    activeTabIdRef,
    filePopoverOpen,
    findOpen,
    inspectorOpen,
    isLive,
    isThreadBusy,
    jobsModalOpen,
    nav,
    newSessionOpen,
    onAddImageFiles,
    onCancelVoice,
    onCloseInspector,
    onCloseTab,
    onDismissPopover,
    onNativeClipboardPaste,
    onOpenFind,
    onOpenSession,
    onStopThread,
    onToggleSidebar,
    onToggleVoice,
    onboardingActive,
    openTabsRef,
    openedRef,
    paletteOpen,
    policyMenuOpen,
    popoverKey,
    selectedThreadId,
    setAgentsOpen,
    setFindOpen,
    setJobsModalOpen,
    setNewSessionOpen,
    setPaletteOpen,
    setPolicyMenuOpen,
    setSettingsTab,
    settingsTab,
    slashArgPopoverOpen,
    slashPopoverOpen,
    textareaRef,
    voiceState,
  ]);
}
