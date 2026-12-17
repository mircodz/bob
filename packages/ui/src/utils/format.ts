import type { Entry, ThreadSummary, TodoItem, ToolSummary } from "../types/bob";

const HIDDEN_ROOT_TOOLS = new Set([
  "wait_agent",
  "wait_message",
  "job_status",
  "job_output",
  "todo_write",
]);

const HIDDEN_ALL_TOOLS = new Set(["job_status", "job_output", "todo_write"]);

export const COLLAPSIBLE_WORK_TOOLS = new Set([
  "read_file",
  "grep",
  "glob",
  "list_dir",
  "lsp",
  "project_instructions",
  "read_history",
  "search_conversation",
  "read_conversation",
  "edit_file",
  "multi_edit",
  "write_file",
  "create_file",
  "rename_symbol",
  "code_action",
  "bash",
  "explore",
  "read_agent",
  "list_agents",
  "web_search",
  "web_fetch",
  "memory",
]);

const AGENT_REPORT_RE =
  /^Agent\s+[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\s+(completed|failed|cancelled|unknown|running|queued|interrupted):\s*([\s\S]*)$/i;
const CHILD_ALERT_RE =
  /^Agent\s+[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\s+(failed|cancelled|unknown):\s*([\s\S]*)$/i;
const BG_JOB_ALERT_RE =
  /^(Task|Workflow)\s+job\s+\S+\s+(failed|unknown):\s*([\s\S]*)$/i;

export interface ChildReportAlert {
  state: "failed" | "cancelled" | "unknown";
  body: string;
  senderName?: string;
}

export function parseChildReportAlert(entry: Entry): ChildReportAlert | null {
  if (entry.kind !== "coordination") return null;
  const senderName = entry.sender?.name?.trim() || undefined;
  const m = CHILD_ALERT_RE.exec(entry.text);
  if (m) {
    return {
      state: m[1].toLowerCase() as "failed" | "cancelled" | "unknown",
      body: m[2].trim(),
      senderName,
    };
  }
  if (
    entry.text.startsWith("Job ") &&
    entry.text.includes(" interrupted; outcome unknown")
  ) {
    return {
      state: "unknown",
      body: entry.text,
      senderName: "Background shell",
    };
  }
  const jm = BG_JOB_ALERT_RE.exec(entry.text);
  if (jm) {
    const kindLabel = jm[1];
    const state = jm[2].toLowerCase() as "failed" | "unknown";
    let body = jm[3].trim();
    body = body.replace(/\nUse job_output with id=\S+[\s\S]*$/i, "").trim();
    const formatted = formatDelegationMarkdown(kindLabel.toLowerCase(), body);
    return {
      state,
      body: formatted || body,
      senderName: `${kindLabel} batch`,
    };
  }
  return null;
}

export function isAgentAutoReport(entry: Entry): boolean {
  return entry.kind === "coordination" && AGENT_REPORT_RE.test(entry.text);
}

const STARTED_AGENT_ID_RE =
  /\b([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b/i;

export function resolveAgentThread(
  entry: Entry,
  threads: ThreadSummary[]
): ThreadSummary | null {
  if (!threads.length) return null;

  // 1. Direct sender match (e.g. coordination entries from a child or peer)
  if (entry.sender?.thread) {
    const bySender = threads.find((t) => t.id === entry.sender?.thread);
    if (bySender) return bySender;
  }

  // 2. Explicit UUID inside result text (e.g. "Started agent <uuid>." or "Agent <uuid> ...")
  const idMatch = STARTED_AGENT_ID_RE.exec(entry.text);
  if (idMatch) {
    const byId = threads.find((t) => t.id === idMatch[1]);
    if (byId) return byId;
  }

  // 3. Tool input target / name match (spawn_agent, send_message, read_agent, stop_agent)
  const input = entry.tool?.input_preview;
  if (input) {
    for (const key of ["thread_id", "to", "agent", "name"]) {
      const val = input[key];
      if (typeof val !== "string" || !val.trim()) continue;
      const needle = val.trim();
      const byExactId = threads.find((t) => t.id === needle);
      if (byExactId) return byExactId;
      const byName = threads.find(
        (t) => t.parent_thread !== null && t.name.toLowerCase() === needle.toLowerCase()
      );
      if (byName) return byName;
    }
  }

  // 4. Notice text match ("Started agent: <name>" or "Started agent <name>")
  const noticeMatch = /^Started agent:?\s+(.+)$/i.exec(entry.text.trim());
  if (noticeMatch) {
    const needle = noticeMatch[1].trim().toLowerCase();
    const byName = threads.find(
      (t) => t.parent_thread !== null && t.name.toLowerCase() === needle
    );
    if (byName) return byName;
  }

  return null;
}

export function isEntryVisible(entry: Entry, isRoot: boolean): boolean {
  if (entry.tool && HIDDEN_ALL_TOOLS.has(entry.tool.name)) {
    return false;
  }
  if (entry.kind === "notice") {
    if (
      entry.text.startsWith("Shell continues in background") ||
      entry.text.includes(" is waiting for a running ") ||
      entry.text.includes(" is waiting for an earlier tool call to finish.")
    ) {
      return false;
    }
  }
  if (isRoot) {
    if (entry.kind === "coordination") {
      if (parseChildReportAlert(entry) !== null) return true;
      // Hide routine completion auto-reports in root, but surface real child/peer messages
      return !isAgentAutoReport(entry);
    }
    if (entry.tool && HIDDEN_ROOT_TOOLS.has(entry.tool.name)) return false;
  }
  if (entry.kind === "assistant") {
    return Boolean(entry.text.trim() || entry.thinking?.trim());
  }
  return true;
}

export function extractTodosFromEntries(entries: Entry[]): TodoItem[] {
  for (let i = entries.length - 1; i >= 0; i--) {
    const tool = entries[i].tool;
    if (tool?.name === "todo_write" && Array.isArray(tool.input_preview?.todos)) {
      const items: TodoItem[] = [];
      for (const raw of tool.input_preview.todos) {
        if (!raw || typeof raw !== "object") continue;
        const r = raw as Record<string, unknown>;
        const content = typeof r.content === "string" ? r.content : "";
        const status =
          r.status === "completed" || r.status === "in_progress" || r.status === "pending"
            ? r.status
            : "pending";
        const active_form = typeof r.active_form === "string" ? r.active_form : null;
        if (content) items.push({ content, active_form, status });
      }
      return items;
    }
  }
  return [];
}

export function workspaceName(path: string): string {
  const clean = path.replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || clean || "~";
}

export function modelProvider(model: string): string | null {
  if (!model) return null;
  const colon = model.indexOf(":");
  if (colon <= 0) return null;
  const prefix = model.slice(0, colon);
  if (prefix.includes("/") || /\s/.test(prefix)) return null;
  return prefix;
}

export function shortModelName(model: string): string {
  if (!model) return "auto";
  const provider = modelProvider(model);
  const stripped = provider ? model.slice(provider.length + 1) : model;
  const slash = stripped.lastIndexOf("/");
  return slash >= 0 ? stripped.slice(slash + 1) : stripped;
}

export function compactModelLabel(model: string, showProvider: boolean): string {
  if (!model) return "auto";
  const provider = modelProvider(model);
  const name = shortModelName(model);
  return showProvider && provider ? `${provider}:${name}` : name;
}

export function formatTokens(n: number): string {
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 100_000 ? 0 : 1)}k`;
  return String(n);
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(secs < 10 ? 1 : 0)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.floor(secs % 60);
  return `${mins}m ${rem}s`;
}

export function formatRelativeTime(unixSeconds: number): string {
  if (!unixSeconds) return "";
  const now = Math.floor(Date.now() / 1000);
  const diff = Math.max(0, now - unixSeconds);
  if (diff < 45) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  if (diff < 86400 * 7) return `${Math.floor(diff / 86400)}d ago`;
  const d = new Date(unixSeconds * 1000);
  return d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

function strField(input: Record<string, unknown> | undefined, ...keys: string[]): string {
  if (!input) return "";
  for (const key of keys) {
    const val = input[key];
    if (typeof val === "string" && val.trim()) return val.trim();
  }
  return "";
}

function truncateInline(text: string, max = 90): string {
  const oneLine = text.replace(/\s+/g, " ").trim();
  if (oneLine.length <= max) return oneLine;
  return `${oneLine.slice(0, max - 1)}…`;
}

export interface HumanToolDisplay {
  verb: string;
  target: string;
  category: "read" | "write" | "shell" | "search" | "agent" | "web" | "other";
}

export function formatToolTitle(tool: ToolSummary): HumanToolDisplay {
  const input = tool.input_preview || {};
  const path = strField(input, "path", "filePath", "file_path");
  const cmd = strField(input, "command");
  const pattern = strField(input, "pattern", "query");

  switch (tool.name) {
    case "read_file":
      return { verb: "Read", target: path, category: "read" };
    case "edit_file":
    case "multi_edit":
      return { verb: "Edit", target: path, category: "write" };
    case "write_file":
      return { verb: "Write", target: path, category: "write" };
    case "create_file":
      return { verb: "Create", target: path, category: "write" };
    case "bash":
      return { verb: "Run", target: truncateInline(cmd, 88), category: "shell" };
    case "grep":
      return {
        verb: "Search",
        target: pattern ? `${truncateInline(pattern, 50)}${path ? ` in ${path}` : ""}` : path,
        category: "search",
      };
    case "glob":
      return { verb: "Find", target: pattern || path, category: "search" };
    case "list_dir":
      return { verb: "List", target: path || ".", category: "read" };
    case "lsp": {
      const op = strField(input, "operation");
      return {
        verb: op ? `LSP ${op}` : "LSP",
        target: path || strField(input, "query"),
        category: "search",
      };
    }
    case "rename_symbol":
      return {
        verb: "Rename",
        target: strField(input, "newName") || path,
        category: "write",
      };
    case "code_action":
      return { verb: "Code action", target: path, category: "write" };
    case "explore":
      return {
        verb: "Explore",
        target: truncateInline(strField(input, "description", "query"), 72),
        category: "agent",
      };
    case "task": {
      const tasks = Array.isArray(input.tasks) ? input.tasks : [];
      const first =
        tasks.length === 1 && typeof tasks[0] === "object" && tasks[0]
          ? strField(tasks[0] as Record<string, unknown>, "description")
          : tasks.length > 1
            ? `${tasks.length} tasks`
            : "";
      return { verb: "Run task", target: truncateInline(first, 72), category: "agent" };
    }
    case "spawn_agent":
    case "launch_agent":
      return {
        verb: "Spawn agent",
        target: truncateInline(strField(input, "name"), 60),
        category: "agent",
      };
    case "send_message":
      return {
        verb: "Message",
        target: truncateInline(strField(input, "to", "thread_id"), 60),
        category: "agent",
      };
    case "wait_message":
      return {
        verb: "Wait for reply",
        target: truncateInline(strField(input, "from"), 60),
        category: "agent",
      };
    case "wait_agent":
      return {
        verb: "Wait for agent",
        target: truncateInline(strField(input, "thread_id", "agent", "name"), 60),
        category: "agent",
      };
    case "read_agent":
      return {
        verb: "Read agent",
        target:
          strField(input, "agent") ||
          (Array.isArray(input.agents) ? `${input.agents.length} agents` : ""),
        category: "agent",
      };
    case "stop_agent":
      return { verb: "Stop agent", target: strField(input, "name"), category: "agent" };
    case "list_agents":
      return { verb: "List agents", target: "", category: "agent" };
    case "workflow":
      return {
        verb: "Workflow",
        target: truncateInline(strField(input, "title", "shape"), 64),
        category: "agent",
      };
    case "web_search":
      return {
        verb: "Web search",
        target: truncateInline(strField(input, "query"), 72),
        category: "web",
      };
    case "web_fetch":
      return {
        verb: "Fetch",
        target: truncateInline(strField(input, "url"), 72),
        category: "web",
      };
    case "memory":
      return {
        verb: `Memory ${strField(input, "action") || "update"}`,
        target: strField(input, "scope"),
        category: "other",
      };
    case "project_instructions":
      return { verb: "Project instructions", target: path || ".", category: "read" };
    case "ask_user":
      return {
        verb: "Ask user",
        target: truncateInline(strField(input, "question"), 72),
        category: "other",
      };
    case "enter_plan":
      return { verb: "Enter plan mode", target: "", category: "other" };
    case "exit_plan":
      return { verb: "Submit plan", target: "", category: "other" };
    case "read_history": {
      const view = strField(input, "view").replace(/_/g, " ");
      const seq = typeof input.sequence === "number" ? `#${input.sequence}` : "";
      const target = [view, seq].filter(Boolean).join(" ");
      return { verb: "Read history", target, category: "read" };
    }
    case "search_conversation":
      return {
        verb: "Search archive",
        target: truncateInline(strField(input, "query"), 64),
        category: "search",
      };
    case "read_conversation": {
      const view = strField(input, "view").replace(/_/g, " ");
      const seq = typeof input.sequence === "number" ? `#${input.sequence}` : "";
      const target = [view, seq].filter(Boolean).join(" ");
      return { verb: "Read archive", target, category: "read" };
    }
    default: {
      const clean = tool.name.replace(/_/g, " ");
      const verb = clean.charAt(0).toUpperCase() + clean.slice(1);
      return { verb, target: path || pattern || cmd, category: "other" };
    }
  }
}

export function isRedundantToolSummary(
  toolName: string,
  summary: string | null | undefined
): boolean {
  if (!summary) return true;
  const trimmed = summary.trim();
  if (!trimmed) return true;
  // Never dump raw JSON as a collapsed summary line
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) return true;

  // Only keep summary sub-lines for tools where they add genuine non-error context
  if (
    toolName === "read_file" ||
    toolName === "grep" ||
    toolName === "glob" ||
    toolName === "list_dir" ||
    toolName === "lsp" ||
    toolName === "project_instructions" ||
    toolName === "read_history" ||
    toolName === "read_conversation" ||
    toolName === "search_conversation" ||
    toolName === "read_agent" ||
    toolName === "list_agents" ||
    toolName === "memory" ||
    toolName === "edit_file" ||
    toolName === "multi_edit" ||
    toolName === "write_file" ||
    toolName === "create_file" ||
    toolName === "rename_symbol" ||
    toolName === "code_action"
  ) {
    return true;
  }
  return false;
}

export function cleanErrorText(raw: string): string {
  return raw
    .replace(/^Preparation failed;\s*nothing executed:\s*/i, "")
    .replace(/^open anchored component:\s*/i, "")
    .replace(/^Execution failed:\s*/i, "")
    .replace(/\s*\(os error \d+\)\s*$/i, "")
    .trim();
}

const MARKDOWN_RENDER_TOOLS = new Set([
  "task",
  "explore",
  "read_agent",
  "workflow",
  "web_fetch",
]);

export function isMarkdownTool(toolName: string): boolean {
  return MARKDOWN_RENDER_TOOLS.has(toolName);
}

function formatDelegationMarkdown(toolName: string, raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  if (toolName === "read_agent") {
    const single = AGENT_REPORT_RE.exec(trimmed);
    if (single) {
      const state = single[1].toLowerCase();
      const body = single[2].trim();
      return body ? `**Agent · ${state}**\n\n${body}` : `**Agent · ${state}**`;
    }
    return trimmed.replace(/^===\s+(.+?)\s+\([0-9a-f-]{36}\)\s+===$/gim, "### $1");
  }

  if (toolName === "task" || toolName === "explore") {
    if (!trimmed.startsWith("{")) {
      return trimmed;
    }
    try {
      const obj = JSON.parse(trimmed) as {
        message?: string;
        status?: string;
        agents?: Array<{
          name?: string;
          thread_id?: string;
          status?: string;
          output?: unknown;
          note?: string | null;
          output_omitted?: boolean;
        }>;
      };
      if (Array.isArray(obj.agents)) {
        const sorted = [...obj.agents].sort((a, b) => {
          const af = a.status === "failed" || a.status === "unknown" ? 0 : 1;
          const bf = b.status === "failed" || b.status === "unknown" ? 0 : 1;
          return af - bf;
        });
        const sections = sorted.map((a) => {
          const heading = `### ${a.name || "Agent"} · ${a.status || "unknown"}`;
          let body = "";
          if (typeof a.output === "string" && a.output.trim()) {
            body = a.output.trim();
          } else if (a.output !== null && a.output !== undefined) {
            body = `\`\`\`json\n${JSON.stringify(a.output, null, 2)}\n\`\`\``;
          } else if (a.note) {
            body = `_${a.note}_`;
          }
          return body ? `${heading}\n\n${body}` : heading;
        });
        return sections.join("\n\n---\n\n");
      }
      if (typeof obj.message === "string" && obj.message.trim()) {
        return obj.message.trim();
      }
    } catch {
      return null;
    }
  }

  if (toolName === "workflow") {
    if (!trimmed.startsWith("{")) return trimmed;
    try {
      const obj = JSON.parse(trimmed) as {
        status?: string;
        error?: string | null;
        output?: unknown;
        agents?: Array<{
          name?: string;
          status?: string;
          output?: unknown;
          note?: string | null;
        }>;
      };
      const parts: string[] = [];
      if (obj.error) {
        parts.push(`**Error:** ${obj.error}`);
      }
      if (obj.output !== null && obj.output !== undefined) {
        if (typeof obj.output === "string") {
          parts.push(obj.output.trim());
        } else if (
          typeof obj.output === "object" &&
          !Array.isArray(obj.output) &&
          typeof (obj.output as Record<string, unknown>).reduced === "string"
        ) {
          parts.push(String((obj.output as Record<string, unknown>).reduced).trim());
        } else {
          parts.push(`\`\`\`json\n${JSON.stringify(obj.output, null, 2)}\n\`\`\``);
        }
      }
      if (Array.isArray(obj.agents)) {
        const failedAgents = obj.agents.filter(
          (a) => a.status === "failed" || a.status === "cancelled" || a.status === "unknown"
        );
        for (const a of failedAgents) {
          const body =
            typeof a.output === "string" && a.output.trim()
              ? a.output.trim()
              : a.note || "";
          parts.push(
            body
              ? `### ${a.name || "Step"} · ${a.status}\n\n${body}`
              : `### ${a.name || "Step"} · ${a.status}`
          );
        }
      }
      if (parts.length > 0) return parts.join("\n\n");
    } catch {
      return null;
    }
  }

  return null;
}

export function formatToolBody(toolName: string, raw: string, isError: boolean): string {
  if (!raw) return "";

  if (
    toolName === "task" ||
    toolName === "explore" ||
    toolName === "read_agent" ||
    toolName === "workflow"
  ) {
    const md = formatDelegationMarkdown(toolName, raw);
    if (md !== null) return md;
  }

  if (isError) return cleanErrorText(raw);

  const trimmed = raw.trim();

  if (toolName === "bash" && trimmed.startsWith("{")) {
    try {
      const obj = JSON.parse(trimmed) as {
        stdout?: { text?: string; truncated?: boolean; incomplete?: boolean };
        stderr?: { text?: string; truncated?: boolean; incomplete?: boolean };
        signal?: number | null;
        core_dumped?: boolean;
        outcome?: string;
        job_id?: string;
        message?: string;
      };
      if (obj.job_id && obj.message) return obj.message;
      const parts: string[] = [];
      if (obj.stdout?.text) parts.push(obj.stdout.text.trimEnd());
      if (obj.stderr?.text) {
        parts.push(`stderr:\n${obj.stderr.text.trimEnd()}`);
      }
      if (obj.stdout?.truncated || obj.stderr?.truncated) {
        parts.push("[output truncated]");
      }
      if (typeof obj.signal === "number") {
        parts.push(`signal ${obj.signal}${obj.core_dumped ? " (core dumped)" : ""}`);
      }
      if (parts.length > 0) return parts.join("\n\n");
      return obj.outcome && obj.outcome !== "exited" ? `Outcome: ${obj.outcome}` : "(no output)";
    } catch {
      return raw;
    }
  }

  if (
    (toolName === "grep" || toolName === "glob" || toolName === "list_dir") &&
    trimmed.startsWith("{")
  ) {
    try {
      const report = JSON.parse(trimmed) as {
        entries?: Array<{ path?: string; kind?: string; line?: number; text?: string }>;
        errors?: string[];
        cancelled?: boolean;
        truncated?: boolean;
        limits_reached?: string[];
      };
      const lines: string[] = [];
      if (report.cancelled) lines.push("[search cancelled]");
      for (const e of report.entries ?? []) {
        const p = e.path ?? "";
        if (typeof e.line === "number" && typeof e.text === "string") {
          lines.push(`${p}:${e.line}  ${e.text}`);
        } else if (e.kind === "dir" || e.kind === "directory") {
          lines.push(`${p}/`);
        } else if (p) {
          lines.push(p);
        }
      }
      if (report.errors && report.errors.length > 0) {
        lines.push("", ...report.errors.map((err) => `error: ${err}`));
      }
      if (report.truncated || (report.limits_reached && report.limits_reached.length > 0)) {
        lines.push("", "(truncated)");
      }
      return lines.length > 0 ? lines.join("\n") : "(no matches)";
    } catch {
      return raw;
    }
  }

  if (
    (toolName === "read_history" ||
      toolName === "read_conversation" ||
      toolName === "search_conversation") &&
    trimmed.startsWith("{")
  ) {
    try {
      const obj = JSON.parse(trimmed) as {
        view?: string;
        text?: string;
        offset?: number;
        total_bytes?: number;
        next_offset?: number | null;
        next_cursor?: string | null;
        entries?: Array<{
          sequence?: number;
          kind?: string;
          tool_name?: string;
          text?: string;
        }>;
        matches?: Array<{
          title?: string;
          workspace?: string;
          sequence?: number;
          snippet?: string;
        }>;
        threads?: Array<{ thread_id?: string; name?: string }>;
      };
      if (typeof obj.text === "string") {
        const header =
          typeof obj.total_bytes === "number" && obj.next_offset != null
            ? `[bytes ${obj.offset ?? 0}..${obj.next_offset} of ${obj.total_bytes}]\n\n`
            : "";
        return obj.text.length > 0 ? `${header}${obj.text}` : `${header}(empty)`;
      }
      if (Array.isArray(obj.entries)) {
        const lines = obj.entries.map((e) => {
          const tag = e.tool_name ? `${e.kind}:${e.tool_name}` : (e.kind ?? "entry");
          const snippet = (e.text ?? "").replace(/\s+/g, " ").trim();
          const cut = snippet.length > 140 ? `${snippet.slice(0, 139)}…` : snippet;
          return `#${e.sequence ?? "?"}  [${tag}]  ${cut}`;
        });
        if (obj.next_cursor) lines.push("… more pages available");
        return lines.length > 0 ? lines.join("\n") : "(no entries)";
      }
      if (Array.isArray(obj.matches)) {
        const lines = obj.matches.map((m) => {
          const head = [m.title, m.workspace ? workspaceName(m.workspace) : ""]
            .filter(Boolean)
            .join(" · ");
          const snip = (m.snippet ?? "").replace(/\s+/g, " ").trim();
          return `${head}${m.sequence != null ? ` #${m.sequence}` : ""}\n  ${snip}`;
        });
        return lines.length > 0 ? lines.join("\n") : "(no matches)";
      }
      if (Array.isArray(obj.threads)) {
        return obj.threads
          .map((t) => `${t.name || "Thread"} (${t.thread_id ?? ""})`)
          .join("\n");
      }
    } catch {
      return "";
    }
  }

  if (toolName === "read_file") {
    // Strip model-facing <project-instruction> blocks and offset/limit paging hints
    return raw
      .replace(/\n*<project-instruction>[\s\S]*?<\/project-instruction>\s*/g, "")
      .replace(/\n*\.\.\.\s*\[output truncated;\s*use offset=\d+ and limit to read further\]\s*$/gi, "")
      .replace(/\.\.\.\s*\[line truncated;\s*use offset=\d+ and column_offset=\d+ to continue\]/gi, "…")
      .trimEnd();
  }

  return raw;
}

export function formatToolInputFallback(
  toolName: string,
  inputPreview: Record<string, unknown> | undefined,
  state?: string
): string {
  const isDone = state === "done" || state === "resolved";
  if (!inputPreview) return isDone ? "(no output)" : "";

  if (toolName === "bash" || toolName === "shell") {
    const cmd = typeof inputPreview.command === "string" ? inputPreview.command.trimEnd() : "";
    const truncated = inputPreview.preview_truncated === true;
    if (cmd) {
      const cmdBlock = `$ ${cmd}${truncated ? "\n…" : ""}`;
      return isDone ? `${cmdBlock}\n\n(no output)` : cmdBlock;
    }
    return isDone ? "(no output)" : "";
  }

  const cleaned: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(inputPreview)) {
    if (v === null || v === undefined || k === "preview_truncated") continue;
    cleaned[k] = v;
  }
  const keys = Object.keys(cleaned);
  if (keys.length === 0) return isDone ? "(no output)" : "";
  if (keys.length === 1 && typeof cleaned[keys[0]] === "string") {
    const val = (cleaned[keys[0]] as string).trimEnd();
    return isDone ? `${val}\n\n(no output)` : val;
  }
  return JSON.stringify(cleaned, null, 2);
}

const FILE_MUTATION_TOOLS = new Set([
  "edit_file",
  "multi_edit",
  "write_file",
  "create_file",
]);

function lineDiffCounts(oldStr: string, newStr: string): { added: number; removed: number } {
  const oldLines = oldStr === "" ? [] : oldStr.split("\n");
  const newLines = newStr === "" ? [] : newStr.split("\n");
  let prefix = 0;
  while (
    prefix < oldLines.length &&
    prefix < newLines.length &&
    oldLines[prefix] === newLines[prefix]
  ) {
    prefix++;
  }
  let suffix = 0;
  while (
    suffix < oldLines.length - prefix &&
    suffix < newLines.length - prefix &&
    oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix++;
  }
  return {
    removed: Math.max(0, oldLines.length - prefix - suffix),
    added: Math.max(0, newLines.length - prefix - suffix),
  };
}

export interface FileTurnDiff {
  path: string;
  added: number;
  removed: number;
  entries: Entry[];
}

export interface TurnDiffSummary {
  files: FileTurnDiff[];
  totalAdded: number;
  totalRemoved: number;
}

export function extractFileEditDelta(
  entry: Entry
): { path: string; added: number; removed: number } | null {
  const tool = entry.tool;
  if (!tool || !FILE_MUTATION_TOOLS.has(tool.name)) return null;
  if (entry.kind === "tool_error" || tool.state === "failed" || tool.state === "unknown") {
    return null;
  }
  if (tool.state !== "done" && tool.state !== "resolved") return null;

  const input = tool.input_preview || {};
  const path = strField(input, "path", "filePath", "file_path");
  if (!path) return null;

  // Prefer bob's exact +N -M line when present in tool output or preview
  const candidateTexts = [
    entry.text,
    tool.presentation?.body_preview ?? "",
    tool.presentation?.summary ?? "",
  ];
  for (const text of candidateTexts) {
    const m = /(?:^|\n)\+(\d+)\s+-(\d+)(?:\s|$)/.exec(text);
    if (m) {
      return {
        path,
        added: Number.parseInt(m[1], 10),
        removed: Number.parseInt(m[2], 10),
      };
    }
  }

  if (tool.name === "edit_file") {
    const oldStr = typeof input.old_string === "string" ? input.old_string : "";
    const newStr = typeof input.new_string === "string" ? input.new_string : "";
    if (oldStr || newStr) {
      return { path, ...lineDiffCounts(oldStr, newStr) };
    }
  } else if (tool.name === "multi_edit" && Array.isArray(input.edits)) {
    let added = 0;
    let removed = 0;
    for (const raw of input.edits) {
      if (!raw || typeof raw !== "object") continue;
      const e = raw as Record<string, unknown>;
      const oldStr = typeof e.old_string === "string" ? e.old_string : "";
      const newStr = typeof e.new_string === "string" ? e.new_string : "";
      const d = lineDiffCounts(oldStr, newStr);
      added += d.added;
      removed += d.removed;
    }
    return { path, added, removed };
  } else if (tool.name === "create_file" || tool.name === "write_file") {
    const content = typeof input.content === "string" ? input.content : "";
    const lines = content ? content.split("\n").length : 0;
    return { path, added: lines, removed: 0 };
  }

  return { path, added: 0, removed: 0 };
}

export function summarizeTurnChanges(entries: Entry[]): TurnDiffSummary | null {
  const byPath = new Map<string, FileTurnDiff>();
  for (const entry of entries) {
    const delta = extractFileEditDelta(entry);
    if (!delta) continue;
    const existing = byPath.get(delta.path);
    if (existing) {
      existing.added += delta.added;
      existing.removed += delta.removed;
      existing.entries.push(entry);
    } else {
      byPath.set(delta.path, {
        path: delta.path,
        added: delta.added,
        removed: delta.removed,
        entries: [entry],
      });
    }
  }
  if (byPath.size === 0) return null;
  const files = Array.from(byPath.values());
  let totalAdded = 0;
  let totalRemoved = 0;
  for (const f of files) {
    totalAdded += f.added;
    totalRemoved += f.removed;
  }
  return { files, totalAdded, totalRemoved };
}

export function summarizeToolGroup(entries: Entry[]): {
  label: string;
  added: number;
  removed: number;
} {
  let reads = 0;
  let searches = 0;
  let lists = 0;
  let historyReads = 0;
  let edits = 0;
  let writes = 0;
  let commands = 0;
  let other = 0;
  let added = 0;
  let removed = 0;

  for (const e of entries) {
    const name = e.tool?.name;
    if (name === "read_file" || name === "project_instructions") {
      reads += 1;
    } else if (
      name === "grep" ||
      name === "glob" ||
      name === "lsp" ||
      name === "explore" ||
      name === "web_search"
    ) {
      searches += 1;
    } else if (name === "list_dir") {
      lists += 1;
    } else if (
      name === "read_history" ||
      name === "read_conversation" ||
      name === "search_conversation"
    ) {
      historyReads += 1;
    } else if (
      name === "edit_file" ||
      name === "multi_edit" ||
      name === "rename_symbol" ||
      name === "code_action"
    ) {
      edits += 1;
    } else if (name === "write_file" || name === "create_file") {
      writes += 1;
    } else if (name === "bash") {
      commands += 1;
    } else {
      other += 1;
    }

    const delta = extractFileEditDelta(e);
    if (delta) {
      added += delta.added;
      removed += delta.removed;
    }
  }

  const parts: string[] = [];
  if (reads > 0) parts.push(`read ${reads} ${reads === 1 ? "file" : "files"}`);
  if (searches > 0) parts.push(`${searches} ${searches === 1 ? "search" : "searches"}`);
  if (lists > 0) parts.push(`${lists} ${lists === 1 ? "listing" : "listings"}`);
  if (historyReads > 0) {
    parts.push(`${historyReads} ${historyReads === 1 ? "history read" : "history reads"}`);
  }
  if (edits > 0) parts.push(`edited ${edits} ${edits === 1 ? "file" : "files"}`);
  if (writes > 0) parts.push(`wrote ${writes} ${writes === 1 ? "file" : "files"}`);
  if (commands > 0) parts.push(`ran ${commands} ${commands === 1 ? "command" : "commands"}`);
  if (other > 0) parts.push(`${other} ${other === 1 ? "action" : "actions"}`);

  const joined = parts.join(", ");
  const label = joined
    ? joined.charAt(0).toUpperCase() + joined.slice(1)
    : `${entries.length} actions`;
  return { label, added, removed };
}

export interface FormattedRecoveryNotice {
  title: string;
  cause: string;
  next: string;
  detail: string;
  tone: "failed" | "approval" | "neutral";
}

function summarizeFailureCause(detail: string): string {
  const lower = detail.toLowerCase();
  const known: Array<[string, string]> = [
    ["connection reset", "connection reset"],
    ["connection refused", "connection refused"],
    ["connection closed", "connection closed"],
    ["error decoding response body", "connection dropped mid-response"],
    ["before a final completion", "stream ended early"],
    ["error sending request", "couldn't reach the provider"],
    ["deadline exceeded", "timed out"],
    ["timed out", "timed out"],
    ["context_length_exceeded", "context too long"],
    ["maximum context length", "context too long"],
    ["prompt is too long", "context too long"],
    [" 400 ", "bad request (400)"],
    [" 401 ", "not authorized (401)"],
    [" 403 ", "forbidden (403)"],
    [" 404 ", "not found (404)"],
    [" 408 ", "timed out (408)"],
    [" 413 ", "request too large (413)"],
    [" 429 ", "rate limited (429)"],
    [" 500 ", "provider error (500)"],
    [" 502 ", "provider unavailable (502)"],
    [" 503 ", "provider unavailable (503)"],
    [" 504 ", "provider timed out (504)"],
    [" 529 ", "provider overloaded (529)"],
    ["cancelled", "cancelled"],
  ];
  for (const [needle, label] of known) {
    if (lower.includes(needle)) return label;
  }
  const firstLine = (detail.split("\n")[0] ?? "")
    .trim()
    .replace(/^provider stream failed:\s*/i, "")
    .replace(/;\s*no retry attempted$/i, "");
  return firstLine.length > 120 ? `${firstLine.slice(0, 119)}…` : firstLine;
}

export function formatRecoveryNotice(text: string): FormattedRecoveryNotice | null {
  if (text.startsWith("Model request ")) {
    const nl = text.indexOf("\n");
    const first = nl >= 0 ? text.slice(0, nl) : text;
    const colon = first.indexOf(": ");
    let summary = first;
    let detail = nl >= 0 ? text.slice(nl + 1).trim() : "";
    if (colon >= 0) {
      summary = first.slice(0, colon);
      detail = text.slice(colon + 2).trim();
    }
    const dot = summary.indexOf(" · ");
    const title = dot >= 0 ? summary.slice(0, dot) : summary;
    const next = dot >= 0 ? summary.slice(dot + 3) : "";
    const tone: FormattedRecoveryNotice["tone"] = title.endsWith("failed")
      ? "failed"
      : title.endsWith("cancelled")
        ? "neutral"
        : "approval";
    const cause = tone !== "neutral" && detail ? summarizeFailureCause(detail) : "";
    return { title, cause, next, detail, tone };
  }

  if (
    text.startsWith("Owned agent work requires recovery") ||
    text.startsWith("Waiting for interrupted agents")
  ) {
    return {
      title: "Interrupted agents",
      cause: "",
      next: "send a message or /resume to continue",
      detail: text,
      tone: "approval",
    };
  }

  if (
    text.startsWith("Background shell ") &&
    text.includes(" has an unknown outcome")
  ) {
    return {
      title: "Background shell interrupted",
      cause: "",
      next: "inspect job output, then send a message or /resume",
      detail: text,
      tone: "approval",
    };
  }

  return null;
}

export function isFullContrastNotice(entry: Entry): boolean {
  if (entry.kind === "agent_started") return true;
  if (entry.kind === "notice") {
    const t = entry.text.toLowerCase();
    return (
      t.startsWith("resumed") ||
      t.includes("mcp") ||
      t.startsWith("started agent") ||
      t.startsWith("connected")
    );
  }
  return false;
}

export function percentile(sorted: number[], p: number): number | null {
  if (sorted.length === 0) return null;
  const idx = Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * p));
  return sorted[idx];
}
