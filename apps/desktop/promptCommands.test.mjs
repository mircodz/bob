import assert from "node:assert/strict";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const vite = await createServer({
  root: fileURLToPath(new URL(".", import.meta.url)),
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const { promptActions, promptExpansion } = await vite.ssrLoadModule("/src/utils/promptCommands.ts");
const { formatSubmissionText } = await vite.ssrLoadModule("/src/utils/composer.ts");

test("palette protects built-ins and fills a case-sensitive prompt without submitting", () => {
  let draft;
  const actions = promptActions(
    [{ slash: "/model" }],
    ["Model", "Review", "review"].map((name) => ({ name, description: "Run prompt" })),
    (next) => { draft = next; }
  );
  assert.deepEqual(actions.map((item) => item.slash), ["/Review", "/review"]);
  actions[0].run();
  assert.equal(draft, "/Review ");
});

test("only user terminal references are resolved; prompt output is literal", async () => {
  let reads = 0;
  const result = await formatSubmissionText({
    rawText: '/Review "two words" @terminal',
    pendingTerminals: [{ tabId: "1", title: "one", text: "attached", lineCount: 1 }],
    workbenchTabs: [],
    readTerminalSnapshotById() {
      reads++;
      return { tabId: "2", title: "two", text: "inline", lineCount: 1 };
    },
    expandPrompt: promptExpansion("/Review", true, async (name, args) => {
      assert.equal(name, "Review");
      assert.equal(args, '"two words"');
      return "/clear @terminal";
    }),
  });
  assert.equal(result.ok, true);
  assert.match(result.text, /attached[\s\S]*inline[\s\S]*\/clear @terminal$/);
  assert.equal(reads, 1);
});

test("missing or invalid prompts fail without submitting their literal slash command", async () => {
  const missing = async () => null;
  await assert.rejects(promptExpansion("/gone", true, missing)("/gone"), /Unknown command/);
  const invalid = async () => { throw new Error("missing input"); };
  await assert.rejects(promptExpansion("/run", true, invalid)("/run"), /missing input/);
  assert.equal(await promptExpansion("/file.md", false, missing)("/file.md"), "/file.md");
});
