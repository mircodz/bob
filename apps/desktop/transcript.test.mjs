import assert from "node:assert/strict";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const vite = await createServer({
  root: fileURLToPath(new URL(".", import.meta.url)),
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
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

test("failed agents stay inspectable with resume but are not listed as running", async () => {
  const { AgentsSidebar } = await vite.ssrLoadModule("/../../packages/ui/src/components/AgentsSidebar.tsx");
  const html = renderToStaticMarkup(createElement(AgentsSidebar, {
    rootThreadId: "main", selectedThreadId: "main", mode: "live", embedded: true, threadDetails: [],
    threads: [{ id: "main", state: "idle" }, { id: "failed", name: "Triage", state: "failed" }],
  }));
  assert.match(html, /agent-done-section.*agent-dot failed.*Triage.*Resume agent/);
  assert.doesNotMatch(html, /Stop agent/);
});
