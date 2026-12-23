import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const vite = await createServer({
  root: fileURLToPath(new URL(".", import.meta.url)),
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const { themes } = await vite.ssrLoadModule("/src/utils/themes.ts");
const { ThemePicker } = await vite.ssrLoadModule("/src/components/ThemePicker.tsx");
const html = readFileSync(new URL("index.html", import.meta.url), "utf8");
const bootstrap = html.match(/<script>([\s\S]*?)<\/script>/)[1];

test("before React loads, fixed palettes override system appearance and unknown values follow it", () => {
  for (const system of ["light", "dark"]) {
    for (const saved of [null, "invalid", ...themes.map(({ id }) => id)]) {
      const dataset = {};
      runInNewContext(bootstrap, {
        document: { documentElement: { dataset } },
        navigator: {},
        localStorage: { getItem: (key) => key === "bob-theme" ? saved : null },
        window: { matchMedia: () => ({ matches: system === "light" }) },
      });
      assert.equal(dataset.theme, [null, "invalid", "system"].includes(saved) ? system : saved);
    }
  }
});

test("the theme picker previews every palette and selects only the saved choice", () => {
  const markup = renderToStaticMarkup(createElement(ThemePicker, { theme: "black", onChange() {} }));
  assert.equal(markup.match(/type="radio"/g).length, themes.length);
  assert.equal(markup.match(/checked=""/g).length, 1);
  assert.match(markup, /<input(?=[^>]*checked)(?=[^>]*value="black")/);
  for (const { id, name } of themes) {
    assert.ok(markup.includes(name));
    if (id !== "system") assert.ok(markup.includes(`data-theme="${id}"`));
  }
});
