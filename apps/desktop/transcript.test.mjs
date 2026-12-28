import assert from "node:assert/strict";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const vite = await createServer({
  root: fileURLToPath(new URL(".", import.meta.url)),
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
  configFile: false,
  resolve: {
    alias: { "@bob/ui": fileURLToPath(new URL("../../packages/ui/src", import.meta.url)) },
    dedupe: ["react", "react-dom", "highlight.js", "react-markdown", "remark-gfm", "lucide-react"],
  },
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const { BobTransportProvider } = await vite.ssrLoadModule("/../../packages/ui/src/transport.tsx");
const { ToolCard } = await vite.ssrLoadModule("/../../packages/ui/src/components/ToolCard.tsx");
const { PromptDeck } = await vite.ssrLoadModule("/../../packages/ui/src/components/PromptDeck.tsx");
const { acceptsRefresh, acceptsSnapshot, combineTranscriptEntries, mergeDisplacedEntries, selectLiveAttempt } =
  await vite.ssrLoadModule("/src/utils/transcript.ts");
const page = (first, last) => Array.from({ length: last - first + 1 }, (_, i) => ({ sequence: first + i }));

test("refresh after paging forward preserves order and latest tool states", () => {
  const tail = page(141, 220);
  const newer = page(81, 220);
  const older = mergeDisplacedEntries([], page(1, 80), tail);
  const entries = combineTranscriptEntries({ entries: tail }, older, newer);
  assert.deepEqual(entries, page(1, 220));
  assert.equal(entries.at(-1), tail.at(-1));
});

test("delayed active refresh cannot replace a newer completed view or a new window", async () => {
  let view = { sequence: 1, state: "active" };
  const generation = 2;
  const apply = (v) => {
    if (acceptsRefresh(generation, generation, v.sequence, view.sequence)) view = v;
  };
  let resolve;
  const delayed = new Promise((done) => { resolve = done; }).then(apply);
  apply({ sequence: 3, state: "completed" });
  resolve({ sequence: 2, state: "active" });
  await delayed;
  assert.equal(view.state, "completed");
  assert.equal(acceptsRefresh(1, 2, 4, 3), false);
});

test("drop superseded drafts without blocking streaming or a new instance", () => {
  const live = { session_id: "s", instance: "a", revision: 8, sequence: 11,
    attempts: [{thread: "main", operation: "op", settled_sequence: null}] };
  assert.equal(acceptsSnapshot(live, { ...live, revision: 7 }), false);
  assert.equal(acceptsSnapshot(live, { ...live, revision: 9 }), true);
  assert.equal(acceptsSnapshot(live, { ...live, instance: "b", revision: 1 }), true);
  assert.equal(selectLiveAttempt(live, "s", "main", 12, new Set(), "failed"), null);
  assert.equal(selectLiveAttempt(live, "s", "main", 12, new Set(), "active"), live.attempts[0]);
});

test("provider retry notices stay concise and distinguish active from historical retries", async () => {
  const { formatRecoveryNotice } = await vite.ssrLoadModule("/../../packages/ui/src/utils/format.ts");
  const detail = 'provider stream failed: copilot 400 Bad Request: {"error":{"message":"provider detail"}}';
  for (const summary of ["Model request interrupted · retrying without rejected thinking blocks", "Model rejected earlier thinking · retrying without those blocks"]) {
    const text = `${summary}\n${detail}`;
    const notice = formatRecoveryNotice(text, true);
    assert.equal(notice.provider, true);
    assert.match(notice.title, /retrying/i);
    assert.doesNotMatch(JSON.stringify(notice), /provider detail/);
    assert.match(formatRecoveryNotice(text, false).title, /retried/i);
  }
  const failed = formatRecoveryNotice(`Model request failed\n${detail}`);
  assert.equal(failed.tone, "failed");
  assert.doesNotMatch(JSON.stringify(failed), /provider detail/);
});

test("shell output preserves JSON printed by the command itself", async () => {
  const { formatToolBody } = await vite.ssrLoadModule("/../../packages/ui/src/utils/format.ts");
  const text = '{"result":"test passed"}';
  assert.equal(formatToolBody("bash", JSON.stringify({ stdout: { text } }), false), text);
});

test("agent listings show names, states and activity without exposing the tool protocol", async () => {
  const { formatToolBody, formatToolInputFallback } = await vite.ssrLoadModule("/../../packages/ui/src/utils/format.ts");
  const output = JSON.stringify({ agents: [
    { name: "Solver", state: "running", current_activity: "bash", thread_id: "id" },
    { name: "Review", state: "completed" },
  ], next_cursor: "cursor" });
  assert.equal(formatToolBody("list_agents", output, false),
    "Solver · running · bash\nReview · completed\n… more agents on the next page");
  assert.equal(formatToolBody("list_agents", '{"agents":[]}', false), "No agents found.");
  assert.doesNotMatch(formatToolBody("list_agents", output.slice(0, 60), false), /\{/);
  assert.equal(formatToolInputFallback("grep", { pattern: "units", path: "src" }), "pattern: units\npath: src");
});

function visibleText(component, props) {
  return renderToStaticMarkup(createElement(BobTransportProvider, { value: {} }, createElement(component, props)))
    .replace(/<[^>]*>/g, "").replaceAll("&quot;", '"').replace(/&#(?:x27|39);/g, "'");
}

function toolText(name, state, input, output, initialExpanded = true) {
  const kind = state === "started" ? "tool_call" : state === "failed" ? "tool_error" : "tool_result";
  const text = typeof output === "string" ? output : JSON.stringify(output ?? input);
  const tool = { id: "op", name, state, input_preview: input };
  return visibleText(ToolCard, { entry: { kind, text, tool }, initialExpanded });
}

const protocol = /[{}]|"\w+"\s*:|\[object Object\]|\\n|preview_truncated/;
const nested = { filters: [{ region: "West", options: { tier: "Silver" } }] };

test("running tools render arguments rather than the serialized call", () => {
  for (const [name, input, expected] of [
    ["bash", { command: "echo first\necho second", preview_truncated: true }, /first\necho second/],
    ["task", { tasks: [{ description: "Check tests", prompt: "Review coverage" }] }, /Review coverage/],
    ["read_agent", { agents: ["Solver", "Reviewer"] }, /Solver[\s\S]*Reviewer/],
    ["lsp", { operation: "definition", path: "app.ts", line: 37, character: 2 }, /37/],
    ["custom_lookup", nested, /West[\s\S]*Silver/],
  ]) {
    const text = toolText(name, "started", input);
    assert.match(text, expected, name);
    assert.doesNotMatch(text, protocol, name);
  }
});

test("agent messages show literal text, never successful queue receipts or recipient IDs", () => {
  const id = "03dffc16-6a3f-42db-b228-7f55374bc3b7";
  const message = 'Keep this exact:\n{"result":"example"}';
  for (const initialExpanded of [false, true]) {
    for (const text of [`Message durably queued for ${id}`, `Resumed ${id} with your message`]) {
      const tool = { id: "op", name: "send_message", state: "done", input_preview: { to: id, message },
        result: "receipt", presentation: { summary: text, body_preview: text } };
      const entry = { kind: "tool_result", text, tool };
      const card = visibleText(ToolCard, { entry, initialExpanded, navigateThread: { id, name: "Reviewer" } });
      assert.equal(card, `Message toReviewer${message}`);
      assert.equal(visibleText(ToolCard, { entry, initialExpanded }), `Message toagent${message}`);
    }
    const failed = toolText("send_message", "failed", { to: "Reviewer", message }, { error: "Agent stopped" }, initialExpanded);
    assert.ok(failed.includes(message) && failed.includes("Agent stopped"));
  }
  assert.ok(toolText("send_message", "started", { thread_id: "Tester", text: message }).includes(message));
});

test("completed tool cards retain useful result values without protocol wrappers", () => {
  for (const [name, output, expected] of [
    ["task", { agents: [{ name: "Check", status: "completed", output: { finding: "All clear" } }] }, /All clear/],
    ["bash", { stdout: { text: "Build passed" } }, /Build passed/],
    ["read_history", { entries: [{ sequence: 7, kind: "assistant", text: "Earlier note" }] }, /Earlier note/],
    ["read_conversation", { text: "Archived note" }, /Archived note/],
    ["search_conversation", { matches: [{ title: "Session", snippet: "Found note" }] }, /Found note/],
    ["list_agents", { agents: [{ name: "Reviewer", state: "running" }] }, /Reviewer.*running/],
    ["grep", { entries: [{ path: "app.ts", line: 8, text: "matched line" }] }, /matched line/],
    ["glob", { entries: [{ path: "found.ts" }] }, /found\.ts/],
    ["list_dir", { entries: [{ kind: "dir", path: "scripts" }] }, /scripts/],
    ["web_search", { results: [{ title: "Design notes", snippet: "Useful link" }] }, /Design notes/],
    ["lsp", { diagnostics: [{ message: "Unused import" }] }, /Unused import/],
    ["custom_lookup", nested, /region[\s\S]*West[\s\S]*tier[\s\S]*Silver/i],
  ]) {
    const text = toolText(name, "done", {}, output);
    assert.match(text, expected, name);
    assert.doesNotMatch(text, protocol, name);
  }
});

test("collapsed and expanded failures explain the error without serialized details", () => {
  for (const name of ["bash", "task", "read_file", "custom_lookup"]) {
    for (const expanded of [false, true]) {
      const text = toolText(name, "failed", {}, { error: "Permission denied" }, expanded);
      assert.match(text, /Permission denied/, name);
      assert.doesNotMatch(text, protocol, name);
    }
  }
});

test("incomplete result previews never expose partial JSON", () => {
  for (const [name, preview] of [
    ["task", '{"agents":[{"output":"partial'], ["bash", '{"stdout":{"text":"partial'],
    ["read_history", '{"entries":[{"sequence":1'], ["grep", '{"entries":[{"path":"src/'],
    ["lsp", '{"diagnostics":[{"message":"partial'], ["custom_lookup", '[{"region":"Wes'],
  ]) {
    const tool = { id: "op", name, state: "done", input_preview: {},
      presentation: { summary: preview, body_preview: preview } };
    const entry = { kind: "tool_result", text: preview, is_preview: true, tool };
    const text = visibleText(ToolCard, { entry, initialExpanded: true });
    assert.match(text, /incomplete|unavailable/i, name);
    assert.doesNotMatch(text, protocol, name);
  }
});

test("file and command content retains literal JSON", () => {
  const content = '{"result":"user data"}';
  const command = `echo '${content}'`;
  assert.ok(toolText("bash", "started", { command }).includes(command));
  assert.ok(toolText("read_file", "done", { path: "data.json" }, `1\t${content}`).includes(content));
  assert.ok(toolText("create_file", "started", { path: "data.json", content }).includes(content));
  for (const body of [{ kind: "command", command }, { kind: "create", content },
    { kind: "edit", old_string: "{}", new_string: content }]) {
    const decisions = [{ operation: "op", revision: 1, preview: "", presentation: { title: "Confirm", body } }];
    const text = visibleText(PromptDeck, { sessionId: "s", mode: "live", decisions, jobs: [] });
    assert.ok(text.includes(body.command ?? content), body.kind);
  }
});

test("generic approvals and shell jobs show readable arguments", () => {
  const preview = JSON.stringify(nested);
  const jobs = [{ id: "job", kind: "shell", state: "running", background: true, title: '{"command":"npm test"}' }];
  for (const presentation of [null, { title: "Lookup", body: { kind: "text", text: preview } }]) {
    const decisions = [{ operation: "op", revision: 1, name: "custom_lookup", preview, presentation }];
    const text = visibleText(PromptDeck, { sessionId: "s", mode: "live", decisions, jobs });
    assert.match(text, /West[\s\S]*Silver/);
    assert.match(text, /npm test/);
    assert.doesNotMatch(text, protocol);
  }
});

test("failed agents stay inspectable with resume but are not listed as running", async () => {
  const { AgentsSidebar } = await vite.ssrLoadModule("/../../packages/ui/src/components/AgentsSidebar.tsx");
  const html = renderToStaticMarkup(createElement(AgentsSidebar, {
    rootThreadId: "main", selectedThreadId: "main", mode: "live", embedded: true, threadDetails: [],
    threads: [{ id: "main", state: "idle" }, { id: "failed", name: "Triage", state: "failed" }],
  }));
  assert.match(html, /agent-done-section.*agent-dot failed.*Triage.*Resume agent/);
  assert.doesNotMatch(html, /Stop agent/);
});
