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

export function readInitialTheme(): ThemeId {
  try {
    const saved = localStorage.getItem("bob-theme");
    return themes.find(({ id }) => id === saved)?.id ?? "system";
  } catch {
    return "system";
  }
}
