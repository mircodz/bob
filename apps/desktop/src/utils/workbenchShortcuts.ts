import { IS_MAC } from "./composer";

export const workbenchShortcuts = {
  terminal: "Ctrl+`",
  files: IS_MAC ? "⇧⌘E" : "Ctrl+Shift+E",
  diffs: IS_MAC ? "⇧⌘D" : "Ctrl+Shift+D",
};

export function matchWorkbenchShortcut(
  event: KeyboardEvent,
  isMac = IS_MAC
): keyof typeof workbenchShortcuts | null {
  if (event.isComposing || event.keyCode === 229 || event.altKey) return null;
  const ctrl = event.ctrlKey && !event.metaKey;
  if (ctrl && !event.shiftKey && event.key === "`") return "terminal";
  const primary = isMac ? event.metaKey && !event.ctrlKey : ctrl;
  if (!primary || !event.shiftKey) return null;
  switch (event.key.toLowerCase()) {
    case "e": return "files";
    case "d": return "diffs";
    default: return null;
  }
}
