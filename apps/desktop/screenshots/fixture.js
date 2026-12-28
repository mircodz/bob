import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";

const workspace = "/projects/waypoint";
const model = "copilot:claude-sonnet-4.6";
const models = [{ id: model, context_window: 200000 }];
const sessions = ["Fix overnight routes", "Show elevation on the map", "Import GPX tracks", "Cache offline tiles"].map((title, i) => ({
  id: `route-${i}`, thread: `thread-${i}`, title, workspace, model, ordinal: 4 - i,
  preview: title, human_previews: [title], message_count: 6,
  updated_at: Date.now() / 1000 - [120, 2700, 10800, 18000][i],
}));
const page = { sessions, next_before: null };
const session = {
  ...sessions[0], profile: { model, reasoning: "high", read_only: false },
  policy: { yolo: false, plan: false, denied_tools: [] },
  permissions: { mode: "normal", default: "ask", rules: [], grants: [], allow_bash: [] },
};
const thread = { id: session.thread, session: session.id, name: "main", model, state: "active", activity: { kind: "tool", name: "bash" }, run: "verify", parent_thread: null };
const paths = ["src/routes.ts", "test/routes.test.ts"];
const entries = [
  { kind: "submission", text: "Why does the night bus from Porto show a negative travel time?" },
  { kind: "assistant", text: "The bus leaves at **23:45** and arrives at **00:20**. `duration()` treats both times as today, so the trip shows **−1,405 minutes** instead of 35." },
  { kind: "submission", text: "Fix it and add a regression test. Keep same-day trips working." },
  ...paths.map(path => ({
    kind: "tool_call", operation: path,
    tool: { name: "edit_file", id: path, state: "done", input_preview: { path } },
  })),
  { kind: "tool_call", operation: "test", tool: { name: "bash", id: "test", state: "done", input_preview: { command: "bun test routes" } } },
  { kind: "assistant", text: "The Porto trip now shows **35 minutes**. I only roll the arrival forward when it falls before departure.\n\n```ts\nconst elapsed = arrival - departure;\nreturn elapsed < 0 ? elapsed + 24 * 60 : elapsed;\n```\n\nAll 12 route tests passed. I’m checking the full timetable and running the browser tests in parallel." },
].map((entry, i) => ({ thread: thread.id, sequence: i + 1, text: "", ...entry }));
if (location.search === "?links") {
  const secure = location.origin.replace("http:", "https:");
  entries.at(-1).text += `\n\n[Guide](${secure}/guide?q=bus#night) [Local](${location.origin}/local) [Failed](${secure}/failed) [Relative](./routes) [Unsupported](file:///routes) [Malformed](https://)`;
}
if (location.search.endsWith("tool-cards")) {
  const preview = '{"nearby_stops":[{"name":"Port';
  entries.push({
    thread: thread.id, sequence: entries.length + 1, kind: "tool_result", operation: "lookup", text: preview,
    tool: { name: "route_lookup", id: "lookup", state: "done", result: "stops",
      presentation: { summary: preview, body_preview: preview } },
  });
}
if (location.search.endsWith("running-command")) {
  const truncated = location.search.startsWith("?mobile");
  const command = `python3 - <<'EOF'\nprint("${"x".repeat(truncated ? 5000 : 3000)}")\nEOF`;
  const input_preview = truncated ? { command: command.slice(0, 1024), preview_truncated: true } : { command };
  entries.push({
    thread: thread.id, sequence: entries.length + 1, kind: "tool_call", operation: "long",
    text: `bash ${JSON.stringify({ command })}`.slice(0, 2048),
    tool: { name: "bash", id: "long", state: "started", input_preview },
  });
}
const view = {
  threads: [thread], entries, sequence: entries.length, entry_sequence: entries.length,
  decisions: [], operations: [], policies: [], error: null,
};
if (location.search === "?agent-message") {
  const to = "cafecafe-0000-4000-8000-000000000001";
  view.threads.push({ ...thread, id: to, name: "Review overnight routes", parent_thread: thread.id });
  const message = "Check Porto.\nCheck Lisbon.\nKeep same-day trips working.";
  const tool = { name: "send_message", id: "message", state: "done", result: "receipt" };
  const receipt = `Message durably queued for ${to}; this acknowledges enqueue, not that the recipient read it.`;
  entries.push({ thread: thread.id, sequence: entries.length + 1, kind: "tool_call", operation: tool.id,
    text: "", tool: { ...tool, input_preview: { to, message } } });
  entries.push({ thread: thread.id, sequence: entries.length + 1, kind: "tool_result", operation: tool.id,
    text: receipt, tool: { ...tool, presentation: { summary: receipt, body_preview: receipt } } });
  view.sequence = view.entry_sequence = entries.length;
}
const metadata = {
  session, sequence: view.sequence,
  context: {
    profile: session.profile, thread: thread.id, message_count: entries.length,
    budget: { context_window: 200000, estimated_input_tokens: 18200, input_limit: 180000, output_reserve: 20000 },
  },
  controls: { questions: [], plans: [], todos: [] },
  threads: [{ thread: thread.id, depth: 0, launch_sequence: 1 }],
  jobs: ["bun run validate --timetable europe.csv", "bunx playwright test routes.spec.ts"].map((title, i) => ({
    id: `job-${i}`, session: session.id, thread: thread.id, kind: "shell", state: "running",
    title, started_at: Date.now() / 1000 - 34 + i * 8, background: true,
  })),
  queue: {
    sequence: view.sequence, submissions: [],
    pending: [{ id: "next", thread: thread.id, text: "Check the Lisbon night train too, then update the release notes." }],
  },
};
if (location.search === "?tasks" || location.search === "?mobile-tasks") {
  metadata.controls.todos = [{ content: "Check routes", active_form: null, status: "in_progress" }];
}
if (location.search === "?plan" || location.search === "?mobile-plan") {
  metadata.jobs = [];
  metadata.queue.pending = [];
  metadata.controls.plans = [{ operation: "plan", revision: 2, plan: "Verify overnight routes." }];
}
if (location.search === "?many-jobs") {
  metadata.jobs = Array.from({ length: 12 }, (_, i) => ({
    ...metadata.jobs[0], id: `job-${i}`, title: `bun test routes-${i}`,
  }));
}
const diff = `diff --git a/src/routes.ts b/src/routes.ts
--- a/src/routes.ts
+++ b/src/routes.ts
@@ -1,3 +1,4 @@
 export function duration(departure: number, arrival: number) {
-  return arrival - departure;
+  const elapsed = arrival - departure;
+  return elapsed < 0 ? elapsed + 24 * 60 : elapsed;
 }
diff --git a/test/routes.test.ts b/test/routes.test.ts
--- a/test/routes.test.ts
+++ b/test/routes.test.ts
@@ -4,3 +4,7 @@
 test("same day", () => {
   expect(duration(540, 600)).toBe(60);
 });
+
+test("overnight", () => {
+  expect(duration(23 * 60 + 45, 20)).toBe(35);
+});
`;
const responses = {
  mobile_device_info: { default_device_name: "Phone", endpoint_id: "example-phone" },
  get_bootstrap: {
    database: "/demo/bob.db", database_exists: true, default_workspace: workspace, workspaces: [workspace],
    auth: { has_any_auth: true, providers: [] }, sessions: page, active_session_ids: [session.id], workspace_groups: {},
  },
  list_sessions: { page, active_session_ids: [session.id] },
  get_storage_stats: { database_bytes: 8388608, sessions: 4, messages: 24 },
  preview_session: { session, view, in_use: false },
  open_session: { session, view, mode: "live", models, metadata, warning: null },
  create_session: {
    session: { ...session, id: "new", message_count: 0 }, mode: "live", models, metadata: null,
    view: { ...view, entries: [], threads: [{ ...thread, session: "new", run: null, activity: null, state: "idle" }] },
  },
  close_session: null,
  get_approval_options: null,
  get_metadata: metadata,
  get_view: view, list_machines: [], list_models: models, list_prompt_commands: [], get_thread_turns: [],
  get_notification_status: "authorized", sync_window_theme: null, remote_status: null, voice_status: null,
  get_git_status: {
    is_repo: true, branch: "fix/overnight", ahead: 0, behind: 0, dirty: paths.length,
    files: paths.map(path => ({ path, status: "modified" })),
  },
  get_git_diff: diff,
};
mockWindows("main");
const fixture = window.fixture = { calls: [], emit, sessions };
mockIPC(async (cmd, args) => {
  fixture.calls.push({ cmd, ...args });
  if (["set_browser_active", "browser_sync", "browser_close", "browser_reload"].includes(cmd)) return;
  if (cmd === "get_tool_output" && args.operationId === "lookup") {
    return JSON.stringify({ nearby_stops: [{ name: "Porto Norte", minutes_away: 12 }] });
  }
  if (cmd === "open_external_url") {
    if (args.url.endsWith("/failed")) throw new Error("No default browser");
    return;
  }
  if (location.search === "?long-diff") {
    if (cmd === "get_git_status") return { ...responses.get_git_status };
    if (cmd === "get_git_diff") {
      const revision = fixture.calls.filter(c => c.cmd === cmd).length;
      if (fixture.delayDiff) {
        fixture.delayDiff = false;
        await new Promise((resolve, reject) => {
          fixture.releaseDiff = fail => fail ? reject(new Error("Diff unavailable")) : resolve();
        });
      }
      return `+${args.path ?? "all"} revision ${revision}\n` + `+${"route ".repeat(48)}\n`.repeat(400);
    }
  }
  if (cmd === "open_session" && fixture.readOnly) return { ...responses.open_session, mode: "read_only" };
  if (cmd === "decide_plan") return { session: session.id, thread: thread.id };
  if (cmd === "pty_spawn") return { id: args.id, shell: "zsh" };
  if (cmd.startsWith("pty_")) return;
  if (cmd === "list_workspace_dir") return [{ name: "routes.ts", path: "routes.ts", size: 12, is_dir: false, ignored: false }];
  if (cmd === "read_workspace_file") return { path: args.relPath, content: "const x = 1;", size: 12, line_count: 1 };
  if (cmd === "get_job_output") return `Output for ${args.jobId}`;
  if (cmd === "set_yolo") return session.policy.yolo = args.enabled;
  if (cmd === "set_permission_mode") return session.permissions.mode = args.mode;
  if (cmd === "set_model") {
    session.profile.reasoning = args.reasoning;
    return session;
  }
  if (args?.sessionId && args.sessionId !== session.id) {
    const other = args.sessionId === "new" ? responses.create_session.session : sessions.find(s => s.id === args.sessionId);
    if (other) {
      const current = { ...session, ...other };
      const history = { ...view, entries: [], decisions: [], threads: [{ ...thread, id: other.thread, session: other.id, activity: null, state: "idle", run: null }] };
      const meta = { ...metadata, session: current, jobs: [], queue: { ...metadata.queue, pending: [] } };
      if (cmd === "preview_session" || cmd === "open_session") {
        if (fixture.delay === other.id) await new Promise(resolve => { fixture.release = resolve; });
        return { ...responses[cmd], session: current, view: history, metadata: meta };
      }
      if (cmd === "get_view") return history;
      if (cmd === "get_metadata") return meta;
    }
  }
  if (!Object.hasOwn(responses, cmd)) console.error(`Missing fixture: ${cmd}`);
  return responses[cmd];
}, { shouldMockEvents: true });
if (location.search === "?mobile-themes") {
  responses.connection_status = { state: "disconnected", machine: null, machine_info: null, error: null };
  await import("../../mobile/src/main.tsx");
} else if (location.search.startsWith("?mobile")) {
  responses.connection_status = { state: "connected", machine: { endpoint_id: "demo", name: "Example" }, machine_info: null, error: null };
  if (location.search === "?mobile") {
    const { prepareApproval } = await import("./mobile.jsx");
    prepareApproval(responses.open_session);
  }
  await import("../../mobile/src/main.tsx");
} else {
  await import("../src/main.tsx");
}
