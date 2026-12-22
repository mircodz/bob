import type { WorkbenchTab } from "../components/RightWorkbench";
import type { TerminalSnapshot } from "../components/TerminalPane";
import type { ClipboardImageDto, ReasoningEffort } from "../types/bob";
import { formatBytes, modelProvider, shortModelName } from "./format";
import type { ExpandPrompt } from "./promptCommands";

export const REASONING_LEVELS: ReasoningEffort[] = ["off", "low", "medium", "high", "max"];

export const REASONING_SHORT: Record<ReasoningEffort, string> = {
  off: "Off",
  low: "Low",
  medium: "Med",
  high: "High",
  max: "Max",
};

export const REASONING_DESC: Record<ReasoningEffort, string> = {
  off: "No extended thinking",
  low: "Fast, light reasoning",
  medium: "Balanced depth & speed",
  high: "Deep multi-step reasoning",
  max: "Maximum reasoning budget",
};

export const MAX_PENDING_IMAGES = 8;
export const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
export const ALLOWED_IMAGE_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/jpg",
  "image/webp",
  "image/gif",
]);
export const IMAGE_PATH_EXT_RE = /\.(png|jpe?g|webp|gif|tiff?|bmp)['"]?$/i;
export const IS_MAC =
  typeof navigator !== "undefined" &&
  navigator.platform.toLowerCase().includes("mac");

export interface PendingImage {
  id: string;
  filename: string;
  mediaType: string;
  dataBase64: string;
  dataUrl: string;
  bytes: number;
}

export type PendingTerminal = TerminalSnapshot & { id: string };

export interface ComposerDraftSnapshot {
  draft: string;
  pendingImages: PendingImage[];
  pendingTerminals: PendingTerminal[];
}

export function compactModelLabel(modelId: string, showProvider = false): string {
  const short = shortModelName(modelId).replace(/^claude-/i, "");
  if (!showProvider) return short;
  const provider = modelProvider(modelId);
  return provider ? `${provider}:${short}` : short;
}

export function clipboardDtoToPendingImage(img: ClipboardImageDto): PendingImage {
  const mime = img.media_type === "image/jpg" ? "image/jpeg" : img.media_type;
  return {
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    filename: img.filename || "clipboard.png",
    mediaType: mime,
    dataBase64: img.data_base64,
    dataUrl: `data:${mime};base64,${img.data_base64}`,
    bytes: img.bytes,
  };
}

export function readFileAsImage(file: File): Promise<PendingImage> {
  return new Promise((resolve, reject) => {
    const rawMime = (file.type || "").toLowerCase();
    const mime = rawMime === "image/jpg" ? "image/jpeg" : rawMime;
    if (!ALLOWED_IMAGE_TYPES.has(mime)) {
      reject(
        new Error(
          `Unsupported image type "${mime || file.name}". Use PNG, JPEG, WebP, or GIF.`
        )
      );
      return;
    }
    if (file.size === 0 || file.size > MAX_IMAGE_BYTES) {
      reject(
        new Error(
          `Image "${file.name || "pasted image"}" must be under ${formatBytes(MAX_IMAGE_BYTES)}.`
        )
      );
      return;
    }
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(`Failed to read ${file.name || "image"}`));
    reader.onload = () => {
      const dataUrl = typeof reader.result === "string" ? reader.result : "";
      const comma = dataUrl.indexOf(",");
      if (comma < 0) {
        reject(new Error("Invalid image data URL"));
        return;
      }
      const dataBase64 = dataUrl.slice(comma + 1);
      const ext = mime.split("/")[1]?.replace("jpeg", "jpg") || "png";
      const filename =
        file.name && file.name.trim()
          ? file.name.trim()
          : `pasted-image-${Date.now().toString(36)}.${ext}`;
      resolve({
        id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
        filename,
        mediaType: mime,
        dataBase64,
        dataUrl,
        bytes: file.size,
      });
    };
    reader.readAsDataURL(file);
  });
}

export function mentionFileName(rawPath: string): string {
  const isDir = rawPath.endsWith("/");
  const clean = isDir ? rawPath.slice(0, -1) : rawPath;
  const slash = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
  const base = slash >= 0 ? clean.slice(slash + 1) : clean;
  return isDir ? `${base}/` : base;
}

export type FormatSubmissionResult =
  | { ok: true; text: string }
  | { ok: false; error: string };

export async function formatSubmissionText(opts: {
  rawText: string;
  expandPrompt?: ExpandPrompt;
  pendingTerminals: PendingTerminal[];
  workbenchTabs: WorkbenchTab[];
  readTerminalSnapshotById: (tabId?: string) => TerminalSnapshot | null;
}): Promise<FormatSubmissionResult> {
  let text = opts.rawText;
  const terminals = [...opts.pendingTerminals];

  // Expand inline @terminal and @terminal:<slug> tokens directly from live terminal buffers
  // without matching workspace paths like @terminal.ts or @terminal/mod.rs.
  const terminalTokenRe = /(^|\s)@terminal(?::([a-z0-9_-]+))?(?=$|\s|[.,!?;:)](?:\s|$))/gi;
  const tokenMatches = Array.from(text.matchAll(terminalTokenRe));
  if (tokenMatches.length > 0) {
    const termTabs = opts.workbenchTabs.filter((t) => t.kind === "terminal");
    for (const m of tokenMatches) {
      const slug = m[2]?.toLowerCase();
      let targetTabId: string | undefined;
      if (slug) {
        const found = termTabs.find(
          (t) => t.title.toLowerCase().replace(/\s+/g, "-") === slug
        );
        if (!found) {
          return {
            ok: false,
            error: `No open terminal tab matching @terminal:${slug}.`,
          };
        }
        targetTabId = found.id;
      }
      const snap = opts.readTerminalSnapshotById(targetTabId);
      if (!snap) {
        return {
          ok: false,
          error:
            "No terminal output available for @terminal — open a Terminal tab and run a command first.",
        };
      }
      if (!terminals.some((t) => t.tabId === snap.tabId)) {
        terminals.push({ ...snap, id: `inline-${snap.tabId}` });
      }
    }
    text = text
      .replace(terminalTokenRe, "$1")
      .replace(/[ \t]{2,}/g, " ")
      .replace(/^[ \t]+|[ \t]+$/gm, "")
      .trim();
  }

  // Only the user's own input may request terminal output, never a prompt template.
  let finalText = opts.expandPrompt ? await opts.expandPrompt(text) : text;
  if (terminals.length > 0) {
    const blocks = terminals.map((t) => {
      const source = t.isSelection ? "selection" : "recent";
      return `<terminal-output shell="${t.title}" source="${source}" lines="${t.lineCount}">\n\`\`\`text\n${t.text}\n\`\`\`\n</terminal-output>`;
    });
    const promptBody = finalText || "Inspect this terminal output.";
    finalText = `${blocks.join("\n\n")}\n\n${promptBody}`;
  }

  return { ok: true, text: finalText };
}
