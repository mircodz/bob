import { useCallback, useEffect, useLayoutEffect, useState } from "react";

export const themes = [
  { id: "system", name: "System", detail: "Follow device appearance", mode: "system" },
  { id: "light", name: "Studio Fog", detail: "Cool light", mode: "light" },
  { id: "dark", name: "Studio Slate", detail: "Classic dark", mode: "dark" },
  { id: "black", name: "True Black", detail: "Black & cobalt", mode: "dark" },
  { id: "midnight", name: "Midnight", detail: "Indigo & lavender", mode: "dark" },
  { id: "parchment", name: "Parchment", detail: "Warm paper", mode: "light" },
] as const;

export type ThemeId = (typeof themes)[number]["id"];
export type Palette = Exclude<ThemeId, "system">;

export function themeMode(id: ThemeId) {
  return themes.find((theme) => theme.id === id)!.mode;
}

function readInitialTheme(key: string): ThemeId {
  try {
    const saved = localStorage.getItem(key);
    return themes.find(({ id }) => id === saved)?.id ?? "system";
  } catch {
    return "system";
  }
}

export function useTheme(key: string) {
  const [theme, select] = useState(() => readInitialTheme(key));
  const [media] = useState(() => window.matchMedia("(prefers-color-scheme: light)"));
  const [systemLight, setSystemLight] = useState(media.matches);
  const palette: Palette = theme === "system" ? (systemLight ? "light" : "dark") : theme;

  useEffect(() => {
    const update = () => setSystemLight(media.matches);
    media.addEventListener("change", update);
    update();
    return () => media.removeEventListener("change", update);
  }, [media]);

  useLayoutEffect(() => {
    document.documentElement.dataset.theme = palette;
  }, [palette]);

  const setTheme = useCallback((next: ThemeId) => {
    select(next);
    try {
      localStorage.setItem(key, next);
    } catch {}
  }, [key]);

  return { theme, palette, setTheme };
}
