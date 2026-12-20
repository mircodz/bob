import type { OpenTab } from "../components/TabBar";
import type { SessionSummary, WorkspaceGroupDto } from "../types/bob";
import { workspaceName } from "./format";

export type ThemeMode = "light" | "dark";

export interface NotificationPreferences {
  enabled: boolean;
  onlyWhenUnfocused: boolean;
  sound: boolean;
  onWaiting: boolean;
  onFailed: boolean;
  onDone: boolean;
}

export const DEFAULT_NOTIFICATION_PREFS: NotificationPreferences = {
  enabled: true,
  onlyWhenUnfocused: true,
  sound: true,
  onWaiting: true,
  onFailed: true,
  onDone: true,
};

const NOTIFICATION_PREFS_KEY = "bob-notifications-v1";

export function readNotificationPreferences(): NotificationPreferences {
  try {
    const raw = localStorage.getItem(NOTIFICATION_PREFS_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<NotificationPreferences>;
      return {
        enabled:
          typeof parsed.enabled === "boolean"
            ? parsed.enabled
            : DEFAULT_NOTIFICATION_PREFS.enabled,
        onlyWhenUnfocused:
          typeof parsed.onlyWhenUnfocused === "boolean"
            ? parsed.onlyWhenUnfocused
            : DEFAULT_NOTIFICATION_PREFS.onlyWhenUnfocused,
        sound:
          typeof parsed.sound === "boolean"
            ? parsed.sound
            : DEFAULT_NOTIFICATION_PREFS.sound,
        onWaiting:
          typeof parsed.onWaiting === "boolean"
            ? parsed.onWaiting
            : DEFAULT_NOTIFICATION_PREFS.onWaiting,
        onFailed:
          typeof parsed.onFailed === "boolean"
            ? parsed.onFailed
            : DEFAULT_NOTIFICATION_PREFS.onFailed,
        onDone:
          typeof parsed.onDone === "boolean"
            ? parsed.onDone
            : DEFAULT_NOTIFICATION_PREFS.onDone,
      };
    }
  } catch {
    // ignore storage errors
  }
  return { ...DEFAULT_NOTIFICATION_PREFS };
}

export function writeNotificationPreferences(prefs: NotificationPreferences): void {
  try {
    localStorage.setItem(NOTIFICATION_PREFS_KEY, JSON.stringify(prefs));
  } catch {
    // ignore storage errors
  }
}

export const SIDEBAR_MIN_WIDTH = 200;
export const SIDEBAR_MAX_WIDTH = 440;
export const SIDEBAR_DEFAULT_WIDTH = 276;

export function clampSidebarWidth(w: number): number {
  if (!Number.isFinite(w)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, Math.round(w)));
}

export function readInitialTheme(): ThemeMode {
  const attr = document.documentElement.dataset.theme;
  if (attr === "light" || attr === "dark") return attr;
  return "dark";
}

export function readInitialSidebarOpen(): boolean {
  try {
    const saved = localStorage.getItem("bob-sidebar-open");
    if (saved === "false") return false;
  } catch {
    // ignore
  }
  return true;
}

export function readInitialSidebarWidth(): number {
  try {
    const raw = localStorage.getItem("bob-sidebar-width");
    if (raw) {
      return clampSidebarWidth(Number(raw));
    }
  } catch {
    // ignore
  }
  return SIDEBAR_DEFAULT_WIDTH;
}

export function readInitialCollapsedWorkspaces(): Set<string> {
  try {
    const raw = localStorage.getItem("bob-collapsed-workspaces-v1");
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) {
        return new Set(parsed.filter((x): x is string => typeof x === "string"));
      }
    }
  } catch {
    // ignore
  }
  return new Set();
}

export type SessionGroupStatusDot =
  | "waiting"
  | "failed"
  | "working"
  | "unread"
  | "live"
  | "open"
  | null;

export interface GroupedWorkspaceSessions {
  key: string;
  name: string;
  sessions: SessionSummary[];
  statusDot: SessionGroupStatusDot;
}

export function groupSessionsByWorkspace(
  sessions: SessionSummary[],
  openTabs: OpenTab[],
  activeIds: Set<string>,
  openedSessionId: string | undefined,
  workspaceGroups: Record<string, WorkspaceGroupDto>
): GroupedWorkspaceSessions[] {
  const groups: GroupedWorkspaceSessions[] = [];
  const byKey = new Map<string, GroupedWorkspaceSessions>();
  const tabById = new Map(openTabs.map((t) => [t.sessionId, t]));
  const rank: Record<string, number> = {
    waiting: 5,
    failed: 4,
    working: 3,
    unread: 2,
    live: 1,
    open: 0,
  };

  for (const s of sessions) {
    const tab = tabById.get(s.id);
    if (s.message_count === 0 && !tab && openedSessionId !== s.id) {
      continue;
    }
    const meta = workspaceGroups[s.workspace];
    const key = meta?.group_key || s.workspace || "__unknown__";
    const name = meta?.group_name || workspaceName(s.workspace) || "Other";
    let group = byKey.get(key);
    if (!group) {
      group = { key, name, sessions: [], statusDot: null };
      byKey.set(key, group);
      groups.push(group);
    }
    group.sessions.push(s);

    let candidate: SessionGroupStatusDot = null;
    if (tab) {
      candidate =
        tab.status === "waiting"
          ? "waiting"
          : tab.status === "failed"
            ? "failed"
            : tab.status === "working"
              ? "working"
              : tab.unread
                ? "unread"
                : "open";
    } else if (activeIds.has(s.id)) {
      candidate = "live";
    }
    if (
      candidate &&
      (!group.statusDot || (rank[candidate] ?? -1) > (rank[group.statusDot] ?? -1))
    ) {
      group.statusDot = candidate;
    }
  }
  return groups;
}
