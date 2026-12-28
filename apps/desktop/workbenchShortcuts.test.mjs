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
const { matchWorkbenchShortcut: match } = await vite.ssrLoadModule("/src/utils/workbenchShortcuts.ts");

for (const mac of [false, true]) {
  const platform = mac ? "macOS" : "Windows/Linux";
  const ctrl = { ctrlKey: true };
  const primary = mac ? { metaKey: true } : ctrl;

  test(`${platform}: only Control with a literal backtick toggles the terminal`, () => {
    assert.equal(match({ ...ctrl, key: "`" }, mac), "terminal");
    assert.equal(match({ metaKey: true, key: "`" }, mac), null);
    assert.equal(match({ ...ctrl, code: "Backquote", key: "§" }, mac), null);
    assert.equal(match({ ...ctrl, key: "`", shiftKey: true }, mac), null);
    assert.equal(match({ ...ctrl, key: "`", altKey: true }, mac), null);
    assert.equal(match({ key: "`" }, mac), null);
  });

  test(`${platform}: Files and Git Changes require exactly primary + Shift`, () => {
    for (const [key, panel] of [["E", "files"], ["D", "diffs"]]) {
      const event = { ...primary, key, shiftKey: true };
      assert.equal(match(event, mac), panel);
      assert.equal(match({ ...event, key: key.toLowerCase() }, mac), panel);
      assert.equal(match(event, !mac), null);
      assert.equal(match({ ...event, shiftKey: false }, mac), null);
      assert.equal(match({ ...event, ctrlKey: true, metaKey: true }, mac), null);
      assert.equal(match({ ...event, altKey: true }, mac), null);
      assert.equal(match({ ...event, isComposing: true }, mac), null);
      assert.equal(match({ ...event, keyCode: 229 }, mac), null);
    }
  });

  test(`${platform}: do not intercept other shortcuts or shell input`, () => {
    for (const key of ["t", "g", "c", "d", "e", "r", "v"]) {
      assert.equal(match({ ...ctrl, key }, mac), null);
    }
  });
}
