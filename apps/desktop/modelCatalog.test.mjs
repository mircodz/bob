import assert from "node:assert/strict";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const vite = await createServer({
  root: fileURLToPath(new URL(".", import.meta.url)),
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
  resolve: { dedupe: ["lucide-react", "highlight.js", "react-markdown", "remark-gfm"] },
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const { createModelReader, modelUnavailable } = await vite.ssrLoadModule("/src/utils/modelCatalog.ts");
const { Composer } = await vite.ssrLoadModule("/src/components/Composer.tsx");

test("manual refresh wins over older cache reads and repeated requests are shared", async () => {
  const requests = [];
  const published = [];
  const busy = [];
  const reader = createModelReader(
    (refresh) => new Promise((resolve) => requests.push({ refresh, resolve })),
    (models) => published.push(models),
    (refreshing) => busy.push(refreshing)
  );
  const cached = reader.read();
  assert.equal(reader.read(), cached);
  const manual = reader.read(true);
  assert.equal(reader.read(), manual);
  assert.equal(reader.read(true), manual);
  assert.deepEqual(requests.map((r) => r.refresh), [false, true]);
  requests[1].resolve([]);
  await manual;
  requests[0].resolve([{ id: "gone" }]);
  await cached;
  assert.deepEqual(published, [[]]);
  assert.deepEqual(busy, [true, false]);
});

test("a submit waiting for the cached list observes a newer manual refresh", async () => {
  const requests = [];
  let catalog = [{ id: "gone" }];
  const reader = createModelReader(
    () => new Promise((resolve) => requests.push(resolve)),
    (models) => { catalog = models; },
    () => {}
  );
  const blocked = reader.read().then(() => modelUnavailable(catalog, "gone"));
  const manual = reader.read(true);
  requests[0]([{ id: "gone" }]);
  await new Promise((resolve) => setImmediate(resolve));
  requests[1]([{ id: "replacement" }]);
  await manual;
  assert.equal(await blocked, true);
});

test("failed requests and responses from a previous tab preserve the last catalog", async () => {
  const published = [];
  const reader = createModelReader(
    async (refresh) => {
      if (!refresh) throw new Error("offline");
      return [{ id: "other" }];
    },
    (models) => published.push(models),
    () => {}
  );
  await reader.read();
  const manual = reader.read(true);
  reader.dispose();
  await manual;
  assert.deepEqual(published, []);
});

function composerMarkup(mode, models) {
  const model = "provider:saved";
  return renderToStaticMarkup(createElement(Composer, {
    opened: { mode, session: { id: "tab" } },
    currentProfile: { model, reasoning: "medium" },
    isModelUnavailable: mode === "live" && modelUnavailable(models, model),
    composer: { draft: "keep me", pendingImages: [], pendingTerminals: [], knownMentions: new Set() },
    activeTodos: [],
    queuedMessages: [],
    commands: { modelOptions: models.map((entry) => entry.id) },
    popovers: {},
    voice: {},
  }));
}

test("an unavailable saved model stays clickable and named, but cannot send", () => {
  for (const models of [[], [{ id: "other:saved" }]]) {
    const markup = composerMarkup("live", models);
    const pill = markup.match(/<button[^>]*aria-label="Model [^>]*>/)?.[0];
    assert.match(pill, /provider:saved is unavailable/);
    assert.doesNotMatch(pill, /disabled/);
    assert.match(markup, /class="composer-select-value model unavailable">saved</);
    assert.match(markup, /composer-send-btn" disabled/);
  }
  const restored = composerMarkup("live", [{ id: "provider:saved" }]);
  assert.doesNotMatch(restored, /unavailable|composer-send-btn" disabled/);
});

test("read-only sessions do not flag an empty preview catalog or enable switching", () => {
  const markup = composerMarkup("read_only", []);
  assert.doesNotMatch(markup, /unavailable/);
  assert.match(markup, /<button[^>]*disabled[^>]*aria-label="Model: provider:saved"/);
});
