import type { LspServerHealthDto } from "../api/tauri";

export type LspSummaryTone = "failed" | "indexing" | "starting" | "ready";

export interface LspServerSummary {
  tone: LspSummaryTone;
  label: string;
  tooltip: string;
}

export function summarizeLspServers(
  servers: LspServerHealthDto[]
): LspServerSummary | null {
  if (servers.length === 0) return null;
  const failed = servers.filter((s) => s.state === "failed");
  const indexing = servers.filter((s) => s.state === "indexing");
  const starting = servers.filter((s) => s.state === "starting");
  const ready = servers.filter((s) => s.state === "ready");
  const tone: LspSummaryTone =
    failed.length > 0
      ? "failed"
      : indexing.length > 0
        ? "indexing"
        : starting.length > 0
          ? "starting"
          : "ready";

  let label = "LSP";
  if (failed.length > 0) {
    label =
      servers.length === 1
        ? `LSP · ${failed[0].name} error`
        : `LSP · ${ready.length}/${servers.length}`;
  } else if (indexing.length > 0) {
    const pct = indexing.find((s) => s.progress !== null)?.progress;
    label = pct != null ? `LSP · ${pct}%` : "LSP · indexing";
  } else if (starting.length > 0) {
    label = "LSP · starting";
  } else if (servers.length === 1) {
    label = `LSP · ${servers[0].name}`;
  } else {
    label = `LSP · ${ready.length}`;
  }

  const tooltip = `${servers
    .map((s) => {
      const st =
        s.state === "indexing" && s.progress !== null
          ? `indexing ${s.progress}%`
          : s.state === "failed" && s.message
            ? `failed (${s.message})`
            : s.state;
      return `${s.name}: ${st}`;
    })
    .join(" · ")} — click to manage LSP servers`;

  return { tone, label, tooltip };
}
