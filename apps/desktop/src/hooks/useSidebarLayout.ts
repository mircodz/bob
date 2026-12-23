import type React from "react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { readInitialTheme, themeMode, type ThemeId } from "../utils/themes";
import { api } from "../api/tauri";
import {
  clampSidebarWidth,
  readInitialCollapsedWorkspaces,
  readInitialSidebarOpen,
  readInitialSidebarWidth,
  SIDEBAR_DEFAULT_WIDTH,
} from "../utils/storage";

export function useSidebarLayout() {
  const [theme, setTheme] = useState(readInitialTheme);
  const [systemLight, setSystemLight] = useState(() => window.matchMedia("(prefers-color-scheme: light)").matches);
  const palette = theme === "system" ? (systemLight ? "light" : "dark") : theme;
  const [sidebarOpen, setSidebarOpen] = useState<boolean>(readInitialSidebarOpen);
  const [sidebarWidth, setSidebarWidth] = useState<number>(readInitialSidebarWidth);
  const [resizingSidebar, setResizingSidebar] = useState(false);
  const [collapsedWorkspaces, setCollapsedWorkspaces] = useState<Set<string>>(
    readInitialCollapsedWorkspaces
  );
  const sidebarResizeCleanupRef = useRef<(() => void) | null>(null);

  const toggleSidebar = useCallback(() => {
    setSidebarOpen((prev) => {
      const next = !prev;
      try {
        localStorage.setItem("bob-sidebar-open", String(next));
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const setThemeExplicit = useCallback((next: ThemeId) => {
    setTheme(next);
    try {
      localStorage.setItem("bob-theme", next);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: light)");
    const update = () => setSystemLight(media.matches);
    media.addEventListener("change", update);
    update();
    return () => media.removeEventListener("change", update);
  }, []);

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = palette;
    const rgb = getComputedStyle(root).backgroundColor.match(/\d+/g);
    if (rgb) void api.syncWindowTheme(themeMode(theme), rgb.slice(0, 3).map(Number)).catch(() => {});
  }, [theme, palette]);

  const toggleWorkspaceGroup = useCallback((groupKey: string) => {
    setCollapsedWorkspaces((prev) => {
      const next = new Set(prev);
      if (next.has(groupKey)) next.delete(groupKey);
      else next.add(groupKey);
      try {
        localStorage.setItem("bob-collapsed-workspaces-v1", JSON.stringify([...next]));
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const startSidebarResize = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      sidebarResizeCleanupRef.current?.();
      const startX = e.clientX;
      const startWidth = sidebarWidth;
      let latest = startWidth;
      setResizingSidebar(true);
      const onMove = (ev: MouseEvent) => {
        latest = clampSidebarWidth(startWidth + (ev.clientX - startX));
        setSidebarWidth(latest);
      };
      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        sidebarResizeCleanupRef.current = null;
      };
      const onUp = () => {
        cleanup();
        setResizingSidebar(false);
        try {
          localStorage.setItem("bob-sidebar-width", String(latest));
        } catch {
          // ignore
        }
      };
      sidebarResizeCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [sidebarWidth]
  );

  useEffect(() => {
    return () => {
      sidebarResizeCleanupRef.current?.();
    };
  }, []);

  const resetSidebarWidth = useCallback(() => {
    setSidebarWidth(SIDEBAR_DEFAULT_WIDTH);
    try {
      localStorage.setItem("bob-sidebar-width", String(SIDEBAR_DEFAULT_WIDTH));
    } catch {
      // ignore
    }
  }, []);

  return {
    theme,
    palette,
    setThemeExplicit,
    sidebarOpen,
    toggleSidebar,
    sidebarWidth,
    resizingSidebar,
    startSidebarResize,
    resetSidebarWidth,
    collapsedWorkspaces,
    toggleWorkspaceGroup,
  };
}
