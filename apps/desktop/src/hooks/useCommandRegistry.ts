import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../api/tauri";
import type { PaletteAction } from "../components/CommandPalette";
import type { SlashArgOption, SlashSuggestion } from "../components/ComposerPopover";
import type { WorkbenchKind } from "../components/RightWorkbench";
import type { SettingsTab } from "../components/SettingsModal";
import type {
  GitStatusDto,
  JobSummary,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionMode,
  Profile,
  ReasoningEffort,
} from "../types/bob";
import { IS_MAC, REASONING_LEVELS } from "../utils/composer";
import { workbenchShortcuts } from "../utils/workbenchShortcuts";
import {
  formatRelativeTime,
  formatTokens,
  modelProvider,
  shortModelName,
} from "../utils/format";
import {
  promptActions,
  promptExpansion,
  type ExecuteSlashCommand,
  type PromptCatalog,
} from "../utils/promptCommands";
import { themes, themeMode, type Palette, type ThemeId } from "@bob/ui/utils/themes";
import type { ComposerState } from "./useComposerState";

export type SlashInputState =
  | { stage: "command"; query: string }
  | { stage: "arg"; cmd: string; rawArg: string }
  | null;

export interface SlashArgContext {
  cmd: string;
  title: string;
  subtitle?: string;
  emptyText: string;
  options: SlashArgOption[];
}

const ARG_COMMANDS = new Set([
  "/model",
  "/reasoning",
  "/jobs",
  "/diff",
  "/plan",
  "/yolo",
  "/theme",
]);

interface UseCommandRegistryParams {
  paletteOpen: boolean;
  composer: Pick<
    ComposerState,
    "draft" | "tabCycle" | "replaceDraftAndFocus" | "clearDraft"
  >;
  sessionTabs: {
    opened: OpenedSessionDto | null;
    activeTabId: string | null;
    activeSessionHostId: string;
    isLive: boolean;
    isRootThread: boolean;
    currentProfile: Profile | null;
    currentMode: PermissionMode;
    currentYolo: boolean;
    models: ModelInfo[];
    metadata: MetadataSnapshot | null;
    handleClearThread: () => Promise<void>;
    handleUnwindThread: () => Promise<void>;
    handleCompactThread: () => Promise<void>;
    handleForkSession: (sessionId?: string) => Promise<void>;
    handleRenameSession: (sessionId: string, title: string) => Promise<string>;
    handleModeChange: (mode: PermissionMode) => Promise<void>;
    handleToggleYolo: () => Promise<void>;
    handleModelChange: (model: string, reasoning?: ReasoningEffort) => Promise<void>;
    closeTab: (sessionId: string) => Promise<void>;
  };
  workbench: {
    gitStatus: GitStatusDto | null;
    agentsOpen: boolean;
    openWorkbenchKind: (kind: WorkbenchKind, initialPath?: string | null) => void;
    refreshGitStatus: (workspaceOverride?: string) => Promise<void>;
  };
  layout: {
    theme: ThemeId;
    palette: Palette;
    sidebarOpen: boolean;
    setThemeExplicit: (theme: ThemeId) => void;
    toggleSidebar: () => void;
  };
  remoteRunning: boolean;
  voiceActiveModel: string | null | undefined;
  onOpenNewSession: () => void;
  onRequestRenameSession: (sessionId: string, title: string) => void;
  onRequestDeleteSession: (sessionId: string, title: string) => void;
  onOpenFind: () => void;
  onOpenJobs: (job?: JobSummary) => void;
  onToggleNav: (target: "stats" | "memories" | "diagnostics") => void;
  onOpenSettings: (tab: SettingsTab) => void;
  onToggleAgents: () => void;
  onToggleWorkbench: (kind: WorkbenchKind) => void;
  onError: (msg: string | null) => void;
}

export function useCommandRegistry({
  paletteOpen,
  composer,
  sessionTabs,
  workbench,
  layout,
  remoteRunning,
  voiceActiveModel,
  onOpenNewSession,
  onRequestRenameSession,
  onRequestDeleteSession,
  onOpenFind,
  onOpenJobs,
  onToggleNav,
  onOpenSettings,
  onToggleAgents,
  onToggleWorkbench,
  onError,
}: UseCommandRegistryParams) {
  const {
    draft,
    tabCycle,
    replaceDraftAndFocus: onReplaceDraftAndFocus,
    clearDraft: onClearDraft,
  } = composer;
  const {
    opened,
    activeTabId,
    isLive,
    isRootThread,
    currentProfile,
    currentMode,
    currentYolo,
    models,
    metadata,
    handleClearThread: onClearThread,
    handleUnwindThread: onUnwindThread,
    handleCompactThread: onCompactThread,
    handleForkSession: onForkSession,
    handleRenameSession: onRenameSession,
    handleModeChange: onModeChange,
    handleToggleYolo: onToggleYolo,
    handleModelChange: onModelChange,
    closeTab: onCloseTab,
  } = sessionTabs;
  const jobs = metadata?.jobs;
  const {
    gitStatus,
    agentsOpen,
    openWorkbenchKind: onOpenWorkbenchKind,
    refreshGitStatus: onRefreshGitStatus,
  } = workbench;
  const {
    theme,
    sidebarOpen,
    setThemeExplicit: onSetThemeExplicit,
    palette,
    toggleSidebar: onToggleSidebar,
  } = layout;
  const modelOptions = useMemo(() => models.map((m) => m.id), [models]);

  const hasMultipleModelProviders = useMemo(() => {
    const providers = new Set<string>();
    for (const m of modelOptions) {
      providers.add(modelProvider(m) ?? "");
      if (providers.size > 1) return true;
    }
    return false;
  }, [modelOptions]);

  const localSessionId =
    isLive && sessionTabs.activeSessionHostId === "local" ? opened?.session.id : undefined;
  const [catalog, setCatalog] = useState<PromptCatalog & { sessionId: string }>();
  const showPrompts = paletteOpen || draft.startsWith("/");
  useEffect(() => {
    if (!showPrompts || !localSessionId) return;
    let disposed = false;
    api.listPromptCommands(localSessionId).then(
      (result) => {
        if (disposed) return;
        setCatalog({ sessionId: localSessionId, ...result });
        if (result.diagnostics.length) onError(result.diagnostics.join("\n"));
      },
      (error) => {
        if (!disposed) {
          setCatalog(undefined);
          onError(String(error));
        }
      }
    );
    return () => {
      disposed = true;
    };
  }, [localSessionId, showPrompts, onError]);

  // Unified action registry backing both Cmd/Ctrl+K palette and inline / slash commands.
  const paletteActions = useMemo<PaletteAction[]>(() => {
    const modKey = IS_MAC ? "⌘" : "Ctrl+";
    const hasWorkspace = opened?.session.id === activeTabId && !!opened?.session.workspace;
    const items: PaletteAction[] = [
      {
        id: "new",
        slash: "/new",
        label: "New Session",
        description: "Start a new session in a workspace",
        category: "Session",
        shortcut: `${modKey}N`,
        keywords: ["create", "workspace"],
        run: onOpenNewSession,
      },
      {
        id: "fork",
        slash: "/fork",
        label: "Fork Session",
        description: "Branch this conversation into an independent session",
        category: "Session",
        disabled: !opened,
        keywords: ["branch", "clone", "copy", "duplicate"],
        run: () => onForkSession(),
      },
      {
        id: "rename",
        slash: "/rename",
        argHint: "[title]",
        label: "Rename Session",
        description: "Change the title of the current session",
        category: "Session",
        disabled: !opened,
        keywords: ["title", "label", "name", "rename"],
        run: async (arg) => {
          if (!opened) return;
          const inlineTitle = arg?.trim();
          if (inlineTitle) {
            try {
              await onRenameSession(opened.session.id, inlineTitle);
            } catch (e) {
              onError(String(e));
            }
          } else {
            onRequestRenameSession(
              opened.session.id,
              opened.session.title || "Untitled session"
            );
          }
        },
      },
      {
        id: "delete-session",
        label: "Delete Current Session",
        description: "Permanently delete the active session and its history",
        category: "Session",
        disabled: !opened,
        keywords: ["remove", "trash", "delete"],
        run: () => {
          if (opened) {
            onRequestDeleteSession(
              opened.session.id,
              opened.session.title || "Untitled session"
            );
          }
        },
      },
      {
        id: "clear",
        slash: "/clear",
        label: "Clear Context",
        description: "Reset working context while preserving transcript history",
        category: "Session",
        disabled: !isLive,
        keywords: ["reset", "context"],
        run: onClearThread,
      },
      {
        id: "unwind",
        slash: "/unwind",
        label: "Unwind Last Turn",
        description: "Undo the last human message and restore it into the prompt",
        category: "Session",
        disabled: !isLive || !isRootThread,
        keywords: ["undo", "revert", "back"],
        run: onUnwindThread,
      },
      {
        id: "compact",
        slash: "/compact",
        label: "Compact Context",
        description: "Summarize older turns to free context window budget",
        category: "Session",
        disabled: !isLive,
        keywords: ["summarize", "compress"],
        run: onCompactThread,
      },
      {
        id: "find",
        label: "Find in Conversation",
        description: "Search messages, tools, and errors in the current thread",
        category: "View",
        shortcut: `${modKey}F`,
        disabled: !opened,
        keywords: ["search", "grep", "ctrl+f", "filter"],
        run: onOpenFind,
      },
      {
        id: "diff",
        slash: "/diff",
        argHint: "[file]",
        label: "Toggle Git Changes",
        description: "Inspect uncommitted git status and diffs for this workspace",
        category: "View",
        shortcut: workbenchShortcuts.diffs,
        disabled: !hasWorkspace,
        keywords: ["git", "status", "changes"],
        run: () => onToggleWorkbench("diffs"),
        runSlash: (arg?: string) => {
          void onRefreshGitStatus();
          const q = (arg ?? "").trim();
          if (q && q.toLowerCase() !== "all") {
            const match =
              gitStatus?.files.find((f) => f.path === q)?.path ??
              gitStatus?.files.find((f) =>
                f.path.toLowerCase().includes(q.toLowerCase())
              )?.path ??
              q;
            onOpenWorkbenchKind("diffs", match);
          } else {
            onOpenWorkbenchKind(
              "diffs",
              q.toLowerCase() === "all" ? null : undefined
            );
          }
        },
      },
      {
        id: "files",
        label: "Toggle Workspace Files",
        description: "Show or hide the workspace file explorer and code viewer",
        category: "View",
        shortcut: workbenchShortcuts.files,
        disabled: !hasWorkspace,
        keywords: ["files", "explorer", "tree", "browse", "code"],
        run: () => onToggleWorkbench("files"),
      },
      {
        id: "terminal",
        label: "Toggle Terminal",
        description: "Show or hide the session terminal, creating one if needed",
        category: "View",
        shortcut: workbenchShortcuts.terminal,
        disabled: !hasWorkspace,
        keywords: ["terminal", "shell", "pty", "bash", "zsh"],
        run: () => onToggleWorkbench("terminal"),
      },
      {
        id: "new-terminal",
        label: "New Terminal",
        description: "Start a new shell in the session workspace",
        category: "View",
        disabled: !hasWorkspace,
        keywords: ["terminal", "shell", "pty", "bash", "zsh"],
        run: () => onOpenWorkbenchKind("terminal"),
      },
      {
        id: "jobs",
        slash: "/jobs",
        argHint: "[job]",
        label: "Session Jobs",
        description: "Inspect background shell commands and job output",
        category: "View",
        disabled: !opened,
        keywords: ["background", "shell", "output", "ps"],
        run: (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          const allJobs = jobs ?? [];
          if (q && q !== "all") {
            const match =
              allJobs.find((j) => j.id.toLowerCase() === q) ??
              allJobs.find((j) => j.id.toLowerCase().startsWith(q)) ??
              allJobs.find((j) => j.title.toLowerCase().includes(q));
            onOpenJobs(match);
            return;
          }
          onOpenJobs();
        },
      },
      {
        id: "stats",
        slash: "/stats",
        label: "Usage & Telemetry",
        description: "View token usage, models, tools, and activity heatmap",
        category: "View",
        keywords: ["usage", "tokens", "analytics"],
        run: () => onToggleNav("stats"),
      },
      {
        id: "memories",
        slash: "/memory",
        label: "Memories",
        description: "Browse, add, edit, pin, pause, or delete learned memories",
        category: "View",
        keywords: ["memory", "memories", "facts", "preferences"],
        run: () => onToggleNav("memories"),
      },
      {
        id: "diagnose",
        slash: "/diagnose",
        label: "Session Diagnostics",
        description: "Inspect threads, latency, retries, and database health",
        category: "View",
        keywords: ["health", "debug", "latency"],
        run: () => onToggleNav("diagnostics"),
      },
      {
        id: "plan",
        slash: "/plan",
        argHint: "[normal|auto|plan]",
        label: currentMode === "plan" ? "Leave Plan Mode" : "Switch to Plan Mode",
        description:
          currentMode === "plan"
            ? "Return from read-only Plan mode to Normal mode"
            : "Enter read-only Plan mode or choose a permission mode",
        category: "Mode",
        disabled: !isLive,
        keywords: ["readonly", "permission", "mode"],
        run: (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) {
            return onModeChange(currentMode === "plan" ? "normal" : "plan");
          }
          if (q === "normal" || q === "off") return onModeChange("normal");
          if (q === "auto" || q === "auto_accept" || q === "auto-accept") {
            return onModeChange("auto_accept");
          }
          if (q === "plan" || q === "on") return onModeChange("plan");
          onError(`Unknown mode "${q}". Choose normal, auto_accept, or plan.`);
        },
      },
      {
        id: "yolo",
        slash: "/yolo",
        argHint: "[on|off]",
        label: currentYolo ? "Disable YOLO Mode" : "Enable YOLO Mode",
        description: currentYolo
          ? "Require normal tool approvals again"
          : "Auto-approve tool calls without prompting",
        category: "Mode",
        disabled: !isLive,
        keywords: ["auto", "approve", "bypass"],
        run: async (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) {
            await onToggleYolo();
            return;
          }
          if (q === "on" || q === "true" || q === "enable") {
            if (!currentYolo) await onToggleYolo();
            return;
          }
          if (q === "off" || q === "false" || q === "disable") {
            if (currentYolo) await onToggleYolo();
            return;
          }
          onError(`Unknown value "${q}". Use /yolo on or /yolo off.`);
        },
      },
      {
        id: "model",
        slash: "/model",
        argHint: "<name>",
        label: "Switch Model",
        description: currentProfile
          ? `Current: ${shortModelName(currentProfile.model)}`
          : "Change the active model",
        category: "Model",
        disabled: !isLive || !currentProfile,
        keywords: ["llm", "claude", "gpt", "gemini"],
        run: async (arg?: string) => {
          if (!currentProfile) return;
          const q = (arg ?? "").trim();
          if (!q) {
            onReplaceDraftAndFocus("/model ", true);
            return;
          }
          const lower = q.toLowerCase();
          const match =
            modelOptions.find((m) => m.toLowerCase() === lower) ??
            modelOptions.find((m) => shortModelName(m).toLowerCase() === lower) ??
            modelOptions.find((m) => m.toLowerCase().includes(lower));
          await onModelChange(match ?? q, currentProfile.reasoning);
        },
      },
      {
        id: "reasoning",
        slash: "/reasoning",
        argHint: "<level>",
        label: "Set Reasoning Effort",
        description: currentProfile
          ? `Current: ${currentProfile.reasoning}`
          : "Adjust model thinking depth",
        category: "Model",
        disabled: !isLive || !currentProfile,
        keywords: ["think", "thinking", "effort"],
        run: async (arg?: string) => {
          if (!currentProfile) return;
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) {
            onReplaceDraftAndFocus("/reasoning ", true);
            return;
          }
          if (!REASONING_LEVELS.includes(q as ReasoningEffort)) {
            onError(
              `Unknown reasoning level "${q}". Choose one of: ${REASONING_LEVELS.join(", ")}.`
            );
            return;
          }
          await onModelChange(currentProfile.model, q as ReasoningEffort);
        },
      },
      {
        id: "theme",
        slash: "/theme",
        argHint: "[theme]",
        label: `Switch to ${themeMode(palette) === "dark" ? "Light" : "Dark"} Theme`,
        description: "Toggle light and dark, or use /theme to choose a palette",
        category: "View",
        keywords: ["dark", "light", "appearance", "color"],
        run: (arg?: string) => {
          const q = (arg ?? "").trim().toLowerCase();
          if (!q) return onSetThemeExplicit(themeMode(palette) === "dark" ? "light" : "dark");
          const match = themes.find(({ id, name }) => q === id || q === name.toLowerCase());
          if (match) return onSetThemeExplicit(match.id);
          onError(`Unknown theme "${q}". Choose from: ${themes.map(({ id }) => id).join(", ")}.`);
        },
      },
      {
        id: "sidebar",
        label: sidebarOpen ? "Hide Sessions Sidebar" : "Show Sessions Sidebar",
        description: "Collapse or expand the left sessions sidebar",
        category: "View",
        shortcut: `${modKey}B`,
        keywords: ["rail", "left", "collapse", "sidebar"],
        run: onToggleSidebar,
      },
      {
        id: "settings",
        slash: "/settings",
        label: "Settings",
        description:
          "Appearance, providers, MCP servers, voice, and remote control",
        category: "View",
        shortcut: `${modKey},`,
        keywords: [
          "preferences",
          "config",
          "theme",
          "providers",
          "mcp",
          "voice",
          "remote",
        ],
        run: () => onOpenSettings("general"),
      },
      {
        id: "providers",
        slash: "/providers",
        label: "Providers & Login",
        description:
          "Sign in to GitHub Copilot, Claude, OpenAI, or configure API keys",
        category: "Model",
        keywords: [
          "login",
          "auth",
          "oauth",
          "copilot",
          "anthropic",
          "claude",
          "openai",
          "deepseek",
          "api key",
        ],
        run: () => onOpenSettings("providers"),
      },
      {
        id: "voice",
        slash: "/voice",
        label: "Voice Dictation Setup",
        description: voiceActiveModel
          ? `Local Whisper · active: ${voiceActiveModel}`
          : "Download and configure local Whisper speech-to-text",
        category: "Model",
        shortcut: "Ctrl+R",
        keywords: ["mic", "whisper", "dictation", "speech", "audio"],
        run: () => onOpenSettings("voice"),
      },
      {
        id: "mcp",
        slash: "/mcp",
        label: "MCP Servers & Config",
        description:
          "Add, edit, hot-reload MCP servers and edit external config files",
        category: "View",
        keywords: ["mcp", "tools", "servers", "config", "reload", "integrations"],
        run: () => onOpenSettings("mcp"),
      },
      {
        id: "lsp",
        slash: "/lsp",
        label: "Language Servers (LSP)",
        description:
          "Inspect live LSP health, add presets, edit or hot-reload language servers",
        category: "View",
        keywords: [
          "lsp",
          "language",
          "server",
          "rust-analyzer",
          "typescript",
          "diagnostics",
        ],
        run: () => onOpenSettings("lsp"),
      },
      {
        id: "remote",
        slash: "/pair",
        label: "Remote Control & Phone Pairing",
        description: remoteRunning
          ? "Remote P2P host is online · pair a phone or manage devices"
          : "Pair your iPhone / Android over P2P and manage remote access",
        category: "View",
        keywords: ["phone", "iphone", "mobile", "remote", "qr", "pair", "daemon"],
        run: () => onOpenSettings("remote"),
      },
      {
        id: "close-tab",
        label: "Close Current Tab",
        description: "Close the active session tab and release its lease",
        category: "Session",
        shortcut: `${modKey}W`,
        disabled: !activeTabId,
        keywords: ["tab", "close"],
        run: () => {
          if (activeTabId) void onCloseTab(activeTabId);
        },
      },
      {
        id: "agents",
        label: agentsOpen ? "Hide Side Panel" : "Show Side Panel",
        description:
          "Toggle the right-hand workspace panel (Agents, Files, Diffs, Terminal)",
        category: "View",
        shortcut: "Ctrl+T",
        keywords: [
          "sidebar",
          "panel",
          "agents",
          "files",
          "diffs",
          "terminal",
          "threads",
        ],
        run: onToggleAgents,
      },
    ];

    if (isLive && currentProfile) {
      for (const m of modelOptions) {
        if (m === currentProfile.model) continue;
        const short = shortModelName(m);
        const provider = modelProvider(m);
        items.push({
          id: `model:${m}`,
          label: `Model: ${hasMultipleModelProviders && provider ? `${provider}:${short}` : short}`,
          description: hasMultipleModelProviders ? m : "Switch active model",
          category: "Model",
          keywords: ["switch", "model", short, m],
          run: () => onModelChange(m, currentProfile.reasoning),
        });
      }
      for (const lvl of REASONING_LEVELS) {
        if (lvl === currentProfile.reasoning) continue;
        items.push({
          id: `reasoning:${lvl}`,
          label: `Reasoning: ${lvl}`,
          description: `Set thinking effort to ${lvl}`,
          category: "Model",
          keywords: ["think", "reasoning", lvl],
          run: () => onModelChange(currentProfile.model, lvl),
        });
      }
    }

    if (catalog && catalog.sessionId === localSessionId) {
      items.push(...promptActions(items, catalog.prompts, onReplaceDraftAndFocus));
    }
    return items;
  }, [
    activeTabId,
    catalog,
    localSessionId,
    agentsOpen,
    currentMode,
    currentProfile,
    currentYolo,
    gitStatus,
    hasMultipleModelProviders,
    isLive,
    isRootThread,
    jobs,
    modelOptions,
    onClearThread,
    onCloseTab,
    onCompactThread,
    onError,
    onForkSession,
    onModeChange,
    onModelChange,
    onOpenFind,
    onOpenJobs,
    onOpenNewSession,
    onOpenSettings,
    onOpenWorkbenchKind,
    onRefreshGitStatus,
    onRenameSession,
    onReplaceDraftAndFocus,
    onRequestDeleteSession,
    onRequestRenameSession,
    onSetThemeExplicit,
    onToggleAgents,
    onToggleWorkbench,
    onToggleNav,
    onToggleSidebar,
    onToggleYolo,
    onUnwindThread,
    opened,
    remoteRunning,
    sidebarOpen,
    palette,
    voiceActiveModel,
  ]);

  // Two-stage slash parsing:
  // Stage 1 ("command"): `/...` with no space yet -> command list with option previews
  // Stage 2 ("arg"):     `/cmd <filter>` -> live argument picker with Tab cycling
  const slashInput = useMemo<SlashInputState>(() => {
    if (!isLive || !draft.startsWith("/") || draft.includes("\n")) return null;
    const spaceIdx = draft.indexOf(" ");
    if (spaceIdx === -1) {
      if (draft.slice(1).includes("/")) return null;
      return { stage: "command", query: draft.slice(1).toLowerCase() };
    }
    const cmd = draft.slice(0, spaceIdx).toLowerCase();
    if (cmd.slice(1).includes("/")) return null;
    return { stage: "arg", cmd, rawArg: draft.slice(spaceIdx + 1) };
  }, [draft, isLive]);

  const slashSuggestions = useMemo<SlashSuggestion[]>(() => {
    if (!slashInput || slashInput.stage !== "command") return [];
    const jobList = jobs ?? [];
    const activeJobCount = jobList.filter(
      (j) => j.state === "running" || j.state === "stopping" || j.state === "queued"
    ).length;

    const previewFor = (id: string): string | undefined => {
      switch (id) {
        case "reasoning":
          return REASONING_LEVELS.map((l) =>
            l === currentProfile?.reasoning ? `[${l}]` : l
          ).join(" · ");
        case "model":
          return currentProfile
            ? `${shortModelName(currentProfile.model)} · ${modelOptions.length} models`
            : `${modelOptions.length} models`;
        case "jobs":
          return activeJobCount > 0
            ? `${activeJobCount} running · ${jobList.length} total`
            : jobList.length > 0
              ? `${jobList.length} recorded`
              : "none";
        case "diff":
          return gitStatus?.is_repo
            ? gitStatus.dirty > 0
              ? `${gitStatus.branch} · ${gitStatus.dirty} changed`
              : `${gitStatus.branch} · clean`
            : undefined;
        case "plan":
          return (["normal", "auto_accept", "plan"] as PermissionMode[])
            .map((m) => {
              const lbl = m === "auto_accept" ? "auto" : m;
              return m === currentMode ? `[${lbl}]` : lbl;
            })
            .join(" · ");
        case "yolo":
          return currentYolo ? "[on] · off" : "on · [off]";
        case "theme":
          return themes.map(({ id }) => id === theme ? `[${id}]` : id).join(" · ");
        default:
          return undefined;
      }
    };

    const base = paletteActions
      .filter((a) => Boolean(a.slash))
      .map<SlashSuggestion>((a) => ({
        id: a.id,
        slash: a.slash!,
        argHint: a.argHint,
        label: a.label,
        description: a.description,
        preview: previewFor(a.id),
        prompt: a.category === "Prompt",
        hasArgs: a.category === "Prompt" || ARG_COMMANDS.has(a.slash!.toLowerCase()),
        disabled: a.disabled,
        needsArg: a.category === "Prompt" || a.id === "model" || a.id === "reasoning",
      }));

    if (!slashInput.query) return base;
    const matches = base.filter(
      (s) =>
        s.slash.slice(1).toLowerCase().includes(slashInput.query) ||
        s.label.toLowerCase().includes(slashInput.query)
    );
    // Don't run a partial match (including a built-in) ahead of a typed command.
    const exact = matches.findIndex((s) =>
      s.prompt ? s.slash === draft : s.slash.toLowerCase() === `/${slashInput.query}`
    );
    if (exact > 0) matches.unshift(...matches.splice(exact, 1));
    return matches;
  }, [
    currentMode,
    currentProfile,
    currentYolo,
    gitStatus,
    jobs,
    draft,
    modelOptions.length,
    paletteActions,
    slashInput,
    theme,
  ]);

  const slashArgContext = useMemo<SlashArgContext | null>(() => {
    if (!slashInput || slashInput.stage !== "arg") return null;
    const { cmd, rawArg } = slashInput;
    if (!ARG_COMMANDS.has(cmd)) return null;

    // Keep full candidate list visible while cycling via Tab / Shift+Tab.
    const isTabCycling =
      tabCycle !== null &&
      tabCycle.cmd === cmd &&
      rawArg.toLowerCase() === tabCycle.lastFilled.toLowerCase();
    const filterQ = (isTabCycling ? tabCycle.baseQuery : rawArg).trim().toLowerCase();

    const finish = () => {
      onClearDraft(true);
    };

    if (cmd === "/reasoning" && currentProfile) {
      const descriptions: Record<ReasoningEffort, string> = {
        off: "No extended thinking — fastest responses",
        low: "Light reasoning for quick edits",
        medium: "Balanced reasoning depth",
        high: "Deep reasoning for complex work",
        max: "Maximum reasoning token budget",
      };
      const all: SlashArgOption[] = REASONING_LEVELS.map((lvl) => {
        const isCurrent = currentProfile.reasoning === lvl;
        return {
          id: `reasoning:${lvl}`,
          value: lvl,
          label: lvl,
          detail: descriptions[lvl],
          badge: isCurrent ? "Current" : undefined,
          badgeTone: isCurrent ? "accent" : "neutral",
          active: isCurrent,
          run: async () => {
            finish();
            await onModelChange(currentProfile.model, lvl);
          },
        };
      });
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Reasoning effort",
        subtitle: `current: ${currentProfile.reasoning}`,
        emptyText: `No reasoning level matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/model" && currentProfile) {
      const windowById = new Map(models.map((m) => [m.id, m.context_window]));
      const shortCounts = new Map<string, number>();
      for (const m of modelOptions) {
        const short = shortModelName(m);
        shortCounts.set(short, (shortCounts.get(short) ?? 0) + 1);
      }
      const all: SlashArgOption[] = modelOptions.map((m) => {
        const short = shortModelName(m);
        const provider = modelProvider(m);
        const isCurrent = m === currentProfile.model;
        const ctx = windowById.get(m);
        const hasCollision = (shortCounts.get(short) ?? 0) > 1;
        const uniqueVal = hasCollision ? m : short;
        return {
          id: `model:${m}`,
          value: uniqueVal,
          label: short,
          detail:
            hasMultipleModelProviders || hasCollision ? (provider ?? m) : undefined,
          badge: isCurrent
            ? "Current"
            : ctx
              ? `${formatTokens(ctx)} ctx`
              : undefined,
          badgeTone: isCurrent ? "accent" : "neutral",
          active: isCurrent,
          run: async () => {
            finish();
            await onModelChange(m, currentProfile.reasoning);
          },
        };
      });
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Switch model",
        subtitle: `${modelOptions.length} available`,
        emptyText: `No model matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/jobs") {
      const sorted = [...(jobs ?? [])].sort((a, b) => {
        const aAct =
          a.state === "running" || a.state === "stopping" || a.state === "queued"
            ? 0
            : 1;
        const bAct =
          b.state === "running" || b.state === "stopping" || b.state === "queued"
            ? 0
            : 1;
        if (aAct !== bAct) return aAct - bAct;
        return b.started_at - a.started_at;
      });
      const activeCount = sorted.filter(
        (j) => j.state === "running" || j.state === "stopping" || j.state === "queued"
      ).length;
      const all: SlashArgOption[] = [
        {
          id: "jobs:all",
          value: "all",
          label: "All jobs",
          detail:
            sorted.length > 0
              ? `${activeCount} running · ${sorted.length} total in session`
              : "Open jobs inspector",
          dotTone: activeCount > 0 ? "live" : "muted",
          run: () => {
            finish();
            onOpenJobs();
          },
        },
        ...sorted.slice(0, 12).map<SlashArgOption>((job) => {
          const tone: SlashArgOption["badgeTone"] =
            job.state === "running"
              ? "live"
              : job.state === "stopping"
                ? "warn"
                : job.state === "failed"
                  ? "danger"
                  : "neutral";
          const dotTone: SlashArgOption["dotTone"] =
            job.state === "running"
              ? "live"
              : job.state === "stopping"
                ? "warn"
                : job.state === "failed"
                  ? "danger"
                  : "muted";
          const stateLabel =
            job.state === "running"
              ? "Running"
              : job.state === "stopping"
                ? "Stopping…"
                : job.state === "completed"
                  ? "Done"
                  : job.state === "failed"
                    ? "Failed"
                    : job.state === "cancelled"
                      ? "Stopped"
                      : job.state;
          return {
            id: `job:${job.id}`,
            value: job.id.slice(0, 8),
            label: job.title,
            detail: `${job.background ? "bg · " : ""}${formatRelativeTime(job.started_at)}`,
            badge: stateLabel,
            badgeTone: tone,
            dotTone,
            run: () => {
              finish();
              onOpenJobs(job);
            },
          };
        }),
      ];
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              o.value.toLowerCase().includes(filterQ) ||
              (o.badge?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Session jobs",
        subtitle:
          activeCount > 0 ? `${activeCount} active` : `${sorted.length} recorded`,
        emptyText: `No job matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/diff") {
      const files = gitStatus?.files ?? [];
      const codeFor = (status: string): { code: string; cls: string } => {
        switch (status) {
          case "added":
            return { code: "A", cls: "add" };
          case "deleted":
            return { code: "D", cls: "del" };
          case "renamed":
            return { code: "R", cls: "mod" };
          case "untracked":
            return { code: "?", cls: "new" };
          case "conflict":
            return { code: "!", cls: "del" };
          default:
            return { code: "M", cls: "mod" };
        }
      };
      const all: SlashArgOption[] = [
        {
          id: "diff:all",
          value: "all",
          label: "All changes",
          detail: gitStatus?.dirty
            ? `${gitStatus.dirty} uncommitted files on ${gitStatus.branch || "HEAD"}`
            : "Working tree is clean",
          dotTone: gitStatus?.dirty ? "warn" : "live",
          run: () => {
            finish();
            void onRefreshGitStatus();
            onOpenWorkbenchKind("diffs", null);
          },
        },
        ...files.slice(0, 20).map<SlashArgOption>((f) => {
          const slash = f.path.lastIndexOf("/");
          const base = slash >= 0 ? f.path.slice(slash + 1) : f.path;
          const dir = slash >= 0 ? f.path.slice(0, slash) : "";
          return {
            id: `diff:${f.path}`,
            value: f.path,
            label: base,
            detail: dir || f.status,
            codeBadge: codeFor(f.status),
            run: () => {
              finish();
              void onRefreshGitStatus();
              onOpenWorkbenchKind("diffs", f.path);
            },
          };
        }),
      ];
      const options = filterQ
        ? all.filter(
            (o) =>
              o.value.toLowerCase().includes(filterQ) ||
              o.label.toLowerCase().includes(filterQ)
          )
        : all;
      return {
        cmd,
        title: "Workspace changes",
        subtitle: gitStatus?.is_repo ? gitStatus.branch || "HEAD" : "not a git repo",
        emptyText: `No changed file matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/plan") {
      const modes: Array<{
        mode: PermissionMode;
        value: string;
        label: string;
        detail: string;
      }> = [
        {
          mode: "normal",
          value: "normal",
          label: "normal",
          detail: "Ask before writes and shell commands",
        },
        {
          mode: "auto_accept",
          value: "auto_accept",
          label: "auto_accept",
          detail: "Auto-approve edits while asking on shell commands",
        },
        {
          mode: "plan",
          value: "plan",
          label: "plan",
          detail: "Read-only planning mode until plan is approved",
        },
      ];
      const all: SlashArgOption[] = modes.map((m) => ({
        id: `mode:${m.mode}`,
        value: m.value,
        label: m.label,
        detail: m.detail,
        badge: currentMode === m.mode ? "Current" : undefined,
        badgeTone: currentMode === m.mode ? "accent" : "neutral",
        active: currentMode === m.mode,
        run: async () => {
          finish();
          await onModeChange(m.mode);
        },
      }));
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.toLowerCase().includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "Permission mode",
        subtitle: `current: ${currentMode}`,
        emptyText: `No mode matching “${filterQ}”`,
        options,
      };
    }

    if (cmd === "/yolo") {
      const all: SlashArgOption[] = [
        {
          id: "yolo:on",
          value: "on",
          label: "on",
          detail: "Auto-approve tool calls without prompting",
          badge: currentYolo ? "Current" : undefined,
          badgeTone: currentYolo ? "danger" : "neutral",
          active: currentYolo,
          run: async () => {
            finish();
            if (!currentYolo) await onToggleYolo();
          },
        },
        {
          id: "yolo:off",
          value: "off",
          label: "off",
          detail: "Require normal tool approval prompts",
          badge: !currentYolo ? "Current" : undefined,
          badgeTone: !currentYolo ? "accent" : "neutral",
          active: !currentYolo,
          run: async () => {
            finish();
            if (currentYolo) await onToggleYolo();
          },
        },
      ];
      const options = filterQ
        ? all.filter(
            (o) =>
              o.label.includes(filterQ) ||
              (o.detail?.toLowerCase().includes(filterQ) ?? false)
          )
        : all;
      return {
        cmd,
        title: "YOLO mode",
        subtitle: currentYolo ? "currently ON" : "currently OFF",
        emptyText: `Use on or off`,
        options,
      };
    }

    if (cmd === "/theme") {
      const options = themes
        .filter(({ id, name }) => id.includes(filterQ) || name.toLowerCase().includes(filterQ))
        .map<SlashArgOption>(({ id, name, detail }) => ({
          id: `theme:${id}`,
          value: id,
          label: id,
          detail: `${name} · ${detail}`,
          badge: theme === id ? "Current" : undefined,
          badgeTone: theme === id ? "accent" : "neutral",
          active: theme === id,
          run: () => {
            finish();
            onSetThemeExplicit(id);
          },
        }));
      return {
        cmd,
        title: "Interface theme",
        subtitle: `current: ${theme}`,
        emptyText: "No matching theme",
        options,
      };
    }

    return null;
  }, [
    currentMode,
    currentProfile,
    currentYolo,
    gitStatus,
    hasMultipleModelProviders,
    jobs,
    modelOptions,
    models,
    onClearDraft,
    onModeChange,
    onModelChange,
    onOpenJobs,
    onOpenWorkbenchKind,
    onRefreshGitStatus,
    onSetThemeExplicit,
    onToggleYolo,
    slashInput,
    tabCycle,
    theme,
  ]);

  const executeSlashCommand = useCallback<ExecuteSlashCommand>(
    async (raw, hasAttachments = false) => {
      const trimmed = raw.trim();
      if (!trimmed.startsWith("/")) return false;
      const spaceIdx = trimmed.search(/\s/);
      const cmdToken = spaceIdx === -1 ? trimmed : trimmed.slice(0, spaceIdx);
      const arg = spaceIdx === -1 ? "" : trimmed.slice(spaceIdx + 1).trim();
      // Do not hijack filesystem paths like /Users/foo/bar
      if (cmdToken.slice(1).includes("/")) return false;
      const action = paletteActions.find((a) =>
        a.category === "Prompt" ? a.slash === cmdToken : a.slash === cmdToken.toLowerCase()
      );
      if (!action || action.category === "Prompt") {
        // Recheck on submit, even if discovery is still pending or files have changed.
        const required = !!action || (!hasAttachments && /^\/[a-z][a-z0-9_-]*$/i.test(cmdToken));
        if (!required && !/^\/[\p{L}\p{N}_.-]+$/u.test(cmdToken)) return false;
        return promptExpansion(cmdToken, required, (name, args) =>
          localSessionId
            ? api.expandPromptCommand(localSessionId, name, args)
            : Promise.resolve(null)
        );
      }
      if (hasAttachments || (spaceIdx !== -1 && trimmed[spaceIdx] !== " ")) return false;
      if (action.disabled) {
        onError(`${action.slash} is unavailable in the current session state.`);
        return true;
      }
      onClearDraft(false);
      await (action.runSlash ?? action.run)(arg || undefined);
      return true;
    },
    [localSessionId, onClearDraft, onError, paletteActions]
  );

  return {
    modelOptions,
    hasMultipleModelProviders,
    paletteActions,
    slashInput,
    slashSuggestions,
    slashArgContext,
    executeSlashCommand,
  };
}
