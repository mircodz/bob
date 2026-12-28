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
  /^Task\s+job\s+\S+\s+(failed|unknown):\s*([\s\S]*)$/i;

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
      body: formatToolText(m[2].trim()),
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
    const state = jm[1].toLowerCase() as "failed" | "unknown";
    let body = jm[2].trim();
    body = body.replace(/\nUse job_output with id=\S+[\s\S]*$/i, "").trim();
    const formatted = formatDelegationMarkdown("task", body);
    return {
      state,
      body: formatted || formatToolText(body),
      senderName: "Task batch",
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

  if (entry.sender?.thread) {
    const bySender = threads.find((t) => t.id === entry.sender?.thread);
    if (bySender) return bySender;
  }

  const idMatch = entry.tool?.name === "send_message" ? null : STARTED_AGENT_ID_RE.exec(entry.text);
  if (idMatch) {
    const byId = threads.find((t) => t.id === idMatch[1]);
    if (byId) return byId;
  }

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

const SHELL_JOB_RUNTIME_RE = /^Shell job \S+ \w+\.\s*Use job_output\b/i;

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
  if (
    entry.kind === "coordination" &&
    !entry.sender &&
    SHELL_JOB_RUNTIME_RE.test(entry.text.trim())
  ) {
    return false;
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
}

export function agentMessage(tool: ToolSummary): string {
  const input = tool.input_preview;
  const message = strField(input, "message", "text");
  if (!message) return "Message text unavailable.";
  return input?.preview_truncated ? `${message}\n…` : message;
}

export function formatToolTitle(tool: ToolSummary, recipientName?: string): HumanToolDisplay {
  const input = tool.input_preview || {};
  const path = strField(input, "path", "filePath", "file_path");
  const cmd = strField(input, "command");
  const pattern = strField(input, "pattern", "query");

  switch (tool.name) {
    case "read_file":
      return { verb: "Read", target: path };
    case "edit_file":
    case "multi_edit":
      return { verb: "Edit", target: path };
    case "write_file":
      return { verb: "Write", target: path };
    case "create_file":
      return { verb: "Create", target: path };
    case "bash":
    case "shell":
      return { verb: "Run", target: truncateInline(cmd, 88) };
    case "grep":
      return {
        verb: "Search",
        target: pattern ? `${truncateInline(pattern, 50)}${path ? ` in ${path}` : ""}` : path,
      };
    case "glob":
      return { verb: "Find", target: pattern || path };
    case "list_dir":
      return { verb: "List", target: path || "." };
    case "lsp": {
      const op = strField(input, "operation");
      return {
        verb: op ? `LSP ${op}` : "LSP",
        target: path || strField(input, "query"),
      };
    }
    case "rename_symbol":
      return {
        verb: "Rename",
        target: strField(input, "newName") || path,
      };
    case "code_action":
      return { verb: "Code action", target: path };
    case "explore":
      return {
        verb: "Explore",
        target: truncateInline(strField(input, "description", "query"), 72),
      };
    case "task": {
      const tasks = Array.isArray(input.tasks) ? input.tasks : [];
      const first =
        tasks.length === 1 && typeof tasks[0] === "object" && tasks[0]
          ? strField(tasks[0] as Record<string, unknown>, "description")
          : tasks.length > 1
            ? `${tasks.length} tasks`
            : "";
      return { verb: "Run task", target: truncateInline(first, 72) };
    }
    case "spawn_agent":
    case "launch_agent":
      return {
        verb: "Spawn agent",
        target: truncateInline(strField(input, "name"), 60),
      };
    case "send_message": {
      const to = recipientName || strField(input, "to", "thread_id");
      return {
        verb: "Message to",
        target: !to || STARTED_AGENT_ID_RE.test(to) ? "agent" : truncateInline(to, 60),
      };
    }
    case "wait_message":
      return {
        verb: "Wait for reply",
        target: truncateInline(strField(input, "from"), 60),
      };
    case "wait_agent":
      return {
        verb: "Wait for agent",
        target: truncateInline(strField(input, "thread_id", "agent", "name"), 60),
      };
    case "read_agent":
      return {
        verb: "Read agent",
        target:
          strField(input, "agent") ||
          (Array.isArray(input.agents) ? `${input.agents.length} agents` : ""),
      };
    case "stop_agent":
      return { verb: "Stop agent", target: strField(input, "name") };
    case "list_agents":
      return { verb: "List agents", target: "" };
    case "open_browser":
      return { verb: "Request sidebar preview", target: truncateInline(strField(input, "url")) };
    case "web_search":
      return {
        verb: "Web search",
        target: truncateInline(strField(input, "query"), 72),
      };
    case "web_fetch":
      return {
        verb: "Fetch",
        target: truncateInline(strField(input, "url"), 72),
      };
    case "memory":
      return {
        verb: `Memory ${strField(input, "action") || "update"}`,
        target: strField(input, "scope"),
      };
    case "project_instructions":
      return { verb: "Project instructions", target: path || "." };
    case "ask_user":
      return {
        verb: "Ask user",
        target: truncateInline(strField(input, "question"), 72),
      };
    case "enter_plan":
      return { verb: "Enter plan mode", target: "" };
    case "exit_plan":
      return { verb: "Submit plan", target: "" };
    case "read_history": {
      const view = strField(input, "view").replace(/_/g, " ");
      const seq = typeof input.sequence === "number" ? `#${input.sequence}` : "";
      const target = [view, seq].filter(Boolean).join(" ");
      return { verb: "Read history", target };
    }
    case "search_conversation":
      return {
        verb: "Search archive",
        target: truncateInline(strField(input, "query"), 64),
      };
    case "read_conversation": {
      const view = strField(input, "view").replace(/_/g, " ");
      const seq = typeof input.sequence === "number" ? `#${input.sequence}` : "";
      const target = [view, seq].filter(Boolean).join(" ");
      return { verb: "Read archive", target };
    }
    default: {
      const clean = tool.name.replace(/_/g, " ");
      const verb = clean.charAt(0).toUpperCase() + clean.slice(1);
      return { verb, target: path || pattern || cmd };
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

const STRUCTURED_START = /^(?:\{\s*(?:"|\}|$)|\[\s*(?:["{\[\]]|$)|"\s*[\[{])/;
const INCOMPLETE_PREVIEW = "Preview incomplete. Full details are unavailable.";

// Format transport data only. Commands, file contents, diffs and shell streams are literal.
export function formatToolText(raw: string, depth = 0): string {
  const text = raw.trim();
  const prefix = /^(?:[\w.-]+\s+|[^\n{\[]+?:\s+)(?=[\[{])/i.exec(text)?.[0] ?? "";
  const payload = text.slice(prefix.length);
  if (!STRUCTURED_START.test(payload) && !(payload.startsWith("[") && payload.endsWith("]"))) {
    const marker = "Structured content:\n";
    const index = text.lastIndexOf(marker);
    if (index === -1) return raw;
    return text.slice(0, index + marker.length) + formatToolText(text.slice(index + marker.length), depth);
  }
  if (depth >= 12) return "…";
  try {
    const value = JSON.parse(payload);
    if (typeof value?.command === "string" && Object.keys(value).length === 1 && (!prefix || /^(bash|shell)\b/i.test(prefix))) {
      return value.command;
    }
    return prefix + formatToolValue(value, depth + 1);
  } catch {
    return STRUCTURED_START.test(payload) ? prefix + INCOMPLETE_PREVIEW : raw;
  }
}

function formatToolValue(value: unknown, depth = 0): string {
  if (depth >= 12) return "…";
  if (typeof value === "string") return formatToolText(value, depth);
  if (Array.isArray(value)) {
    return value.map(item => `• ${formatToolValue(item, depth + 1).replace(/\n/g, "\n  ")}`).join("\n") || "No items";
  }
  if (value && typeof value === "object") {
    return Object.entries(value).map(([key, item]) => {
      const label = key.replace(/_/g, " ").replace(/([a-z])([A-Z])/g, "$1 $2");
      const literal = ["command", "old_string", "new_string", "content", "diff"].includes(key);
      const body = literal && typeof item === "string" ? item : formatToolValue(item, depth + 1);
      return body.includes("\n") || (item && typeof item === "object")
        ? `${label}:\n  ${body.replace(/\n/g, "\n  ")}` : `${label}: ${body}`;
    }).join("\n") || "No details";
  }
  return String(value ?? "none");
}

export function cleanErrorText(raw: string): string {
  const message = raw
    .replace(/^Preparation failed;\s*nothing executed:\s*/i, "")
    .replace(/^open anchored component:\s*/i, "")
    .replace(/^Execution failed:\s*/i, "")
    .replace(/\s*\(os error \d+\)\s*$/i, "")
    .trim();
  return formatToolText(message);
}

const MARKDOWN_RENDER_TOOLS = new Set([
  "task",
  "explore",
  "read_agent",
  "web_fetch",
]);

export function isMarkdownTool(toolName: string): boolean {
  return MARKDOWN_RENDER_TOOLS.has(toolName);
}

function formatDelegationMarkdown(
  toolName: string,
  raw: string,
  isError = false
): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  if (toolName === "read_agent") {
    const single = AGENT_REPORT_RE.exec(trimmed);
    if (single) {
      const state = single[1].toLowerCase();
      const body = formatToolText(single[2].trim());
      return body ? `**Agent · ${state}**\n\n${body}` : `**Agent · ${state}**`;
    }
    return formatToolText(trimmed).replace(/^===\s+(.+?)\s+\([0-9a-f-]{36}\)\s+===$/gim, "### $1");
  }

  if (toolName === "task" || toolName === "explore") {
    if (!trimmed.startsWith("{")) {
      return isError ? cleanErrorText(trimmed) : formatToolText(trimmed);
    }
    try {
      const obj = JSON.parse(trimmed) as {
        message?: string;
        status?: string;
        output?: unknown;
        error?: string;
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
            body = formatToolText(a.output.trim());
          } else if (a.output !== null && a.output !== undefined) {
            body = formatToolValue(a.output);
          } else if (a.note) {
            body = `_${formatToolText(a.note)}_`;
          }
          return body ? `${heading}\n\n${body}` : heading;
        });
        return sections.join("\n\n---\n\n");
      }
      if (typeof obj.output === "string" && obj.output.trim()) {
        return formatToolText(obj.output.trim());
      }
      if (typeof obj.message === "string" && obj.message.trim()) {
        return formatToolText(obj.message.trim());
      }
      if (typeof obj.error === "string" && obj.error.trim()) {
        return cleanErrorText(obj.error);
      }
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
    toolName === "read_agent"
  ) {
    const md = formatDelegationMarkdown(toolName, raw, isError);
    if (md !== null) return md;
  }

  const trimmed = raw.trim();
  const shell = toolName === "bash" || toolName === "shell";
  if (isError && !shell) return cleanErrorText(raw);

  if (toolName === "list_agents" && trimmed.startsWith("{")) {
    try {
      const { agents, next_cursor } = JSON.parse(trimmed) as {
        agents: Array<{ name: string; state: string; current_activity?: string | null }>;
        next_cursor?: string | null;
      };
      const rows = agents.map(({ name, state, current_activity }) =>
        [name, state, current_activity].filter(Boolean).join(" · ")
      );
      if (next_cursor) rows.push("… more agents on the next page");
      return rows.join("\n") || "No agents found.";
    } catch {
      return "Agent list unavailable.";
    }
  }

  if (shell && trimmed.startsWith("{")) {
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
      if (obj.job_id && obj.message) return formatToolText(obj.message);
      if (!obj.stdout && !obj.stderr && !obj.outcome) return isError ? cleanErrorText(raw) : raw;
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
      if (/^\{\s*"(?:stdout|stderr|outcome|core_dumped|exit_code|job_id)"/.test(trimmed)) return INCOMPLETE_PREVIEW;
    }
  }
  if (shell) return isError ? cleanErrorText(raw) : raw;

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
      if (!report.entries && !report.errors && !report.cancelled) return formatToolText(raw);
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
      return formatToolText(raw);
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
        return obj.text.length > 0 ? `${header}${formatToolText(obj.text)}` : `${header}(empty)`;
      }
      if (Array.isArray(obj.entries)) {
        const lines = obj.entries.map((e) => {
          const tag = e.tool_name ? `${e.kind}:${e.tool_name}` : (e.kind ?? "entry");
          const snippet = formatToolText(e.text ?? "").replace(/\s+/g, " ").trim();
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
          const snip = formatToolText(m.snippet ?? "").replace(/\s+/g, " ").trim();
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
      return formatToolText(raw);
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

  return formatToolText(raw);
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

  const fields = Object.entries(inputPreview).filter(([key, value]) => value != null && key !== "preview_truncated");
  if (!fields.length) return isDone ? "(no output)" : "";
  return formatToolValue(Object.fromEntries(fields)) + (inputPreview.preview_truncated ? "\n…" : "");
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
  thoughtOnly: boolean;
} {
  let reads = 0;
  let searches = 0;
  let lists = 0;
  let historyReads = 0;
  let edits = 0;
  let writes = 0;
  let commands = 0;
  let other = 0;
  let thoughts = 0;
  let added = 0;
  let removed = 0;

  for (const e of entries) {
    if (!e.tool) {
      if (e.kind === "assistant" && e.thinking?.trim()) {
        thoughts += 1;
      }
      continue;
    }
    const name = e.tool.name;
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

  if (parts.length === 0 && thoughts > 0) {
    return {
      label: thoughts === 1 ? "Thought" : `Thought · ${thoughts} steps`,
      added: 0,
      removed: 0,
      thoughtOnly: true,
    };
  }

  const joined = parts.join(", ");
  const label = joined
    ? joined.charAt(0).toUpperCase() + joined.slice(1)
    : `${entries.length} actions`;
  return { label, added, removed, thoughtOnly: false };
}

export interface FormattedRecoveryNotice {
  title: string;
  cause: string;
  next: string;
  provider?: boolean;
  tone: "failed" | "approval" | "neutral";
}

function summarizeFailureCause(detail: string): string {
  const lower = ` ${detail.toLowerCase().replace(/[^a-z0-9_]+/g, " ")} `;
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
    ["insufficient_quota", "provider quota exhausted"],
    ["invalid_api_key", "invalid API key"],
    ["model_not_found", "model unavailable"],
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
  return /^[\w .,:;()'!-]{1,100}$/.test(firstLine) ? firstLine : "";
}

export function isProviderRetry(text: string): boolean {
  return /^(?:Model request interrupted · |Model rejected earlier thinking · retrying|Transient provider failure\b)/i.test(
    text
  );
}

export function formatRecoveryNotice(
  text: string,
  retrying = false
): FormattedRecoveryNotice | null {
  if (isProviderRetry(text)) {
    return {
      title: retrying ? "Retrying model request…" : "Model request retried",
      cause: "",
      next: "",
      provider: true,
      tone: "approval",
    };
  }
  if (/^Model request interrupted(?:[:\n]|$)/i.test(text)) {
    return {
      title: "Model request interrupted",
      cause: "",
      next: "",
      provider: true,
      tone: "approval",
    };
  }
  if (/^Model request failed\b|^provider stream failed:/i.test(text)) {
    return {
      title: "Model request failed",
      cause: summarizeFailureCause(text.replace(/^Model request failed[:\s]*/i, "")),
      next: "",
      provider: true,
      tone: "failed",
    };
  }
  if (text.startsWith("Model request cancelled")) {
    return { title: "Model request cancelled", cause: "", next: "", tone: "neutral" };
  }

  if (
    text.startsWith("Owned agent work requires recovery") ||
    text.startsWith("Waiting for interrupted agents")
  ) {
    return {
      title: "Interrupted agents",
      cause: "",
      next: "send a message or /resume to continue",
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
