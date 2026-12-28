import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { createServer } from "vite";

const vite = await createServer({
  root: fileURLToPath(new URL("../", import.meta.url)),
  cacheDir: "node_modules/.vite-screenshots",
  server: { host: "127.0.0.1", port: 0, strictPort: false, hmr: false, watch: null },
  optimizeDeps: { include: ["@tauri-apps/api/mocks"] },
  plugins: [{
    name: "desktop-fixture",
    transformIndexHtml: html => html.replace("/src/main.tsx", "/screenshots/fixture.js"),
  }],
});
after(() => vite.close());
await vite.listen();
const browser = await chromium.launch({ channel: "chrome" });
after(() => browser.close());

async function workspace(t, theme, mode = "desktop") {
  const mobile = mode.startsWith("mobile");
  const page = await browser.newPage({
    viewport: mobile ? { width: 393, height: 852 } : { width: 1600, height: 900 },
    deviceScaleFactor: 3, reducedMotion: "reduce", isMobile: mobile, hasTouch: mobile,
  });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  page.setDefaultTimeout(10000);
  if (mode === "long-diff") await page.clock.install();
  await page.clock.setFixedTime(new Date("2026-06-12T15:00:00Z"));
  await page.addInitScript(([key, id]) => {
    if (!localStorage.getItem(key)) localStorage.setItem(key, id);
  }, [mobile ? "bob-mobile-theme" : "bob-theme", theme]);
  await page.goto(vite.resolvedUrls.local[0] + (mode === "desktop" ? "" : `?${mode}`));
  if (mode === "mobile-themes") return page;
  if (mobile) {
    await page.locator(".session-card").first().click();
    await page.locator(".mobile-root .composer-textarea:enabled").waitFor();
    assert.equal(await page.locator("html").getAttribute("data-theme"), theme);
    return page;
  }
  await page.getByText("All 12 route tests passed", { exact: false }).waitFor();
  await page.locator(".composer-deck").waitFor();
  assert.equal(await page.locator("html").getAttribute("data-theme"), theme);
  return page;
}

const writeScreenshots = process.env.BOB_WRITE_SCREENSHOTS === "1";
const output = name => new URL(`../../../docs/screenshots/${name}.png`, import.meta.url);

async function capture(t, theme) {
  const page = await workspace(t, theme);
  assert.match(await page.locator(".session-item.selected").innerText(), /Fix overnight routes/);
  await page.getByText("Edited 2 files, ran 1 command").click();
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.fonts.ready);
  const jobs = page.locator(".shell-job-row");
  await jobs.nth(1).waitFor();
  assert.equal(await jobs.count(), 2);
  const queue = page.locator(".queue-shelf-text");
  assert.match(await queue.innerText(), /Lisbon night train/);
  const landmarks = [page.getByText("Why does the night bus"), page.getByText("bun test routes"), jobs.last(), queue];
  const positions = await Promise.all(landmarks.map(async item => {
    const visible = await item.evaluate(el => new Promise(resolve => {
      const observer = new IntersectionObserver(([entry]) => {
        observer.disconnect();
        resolve(entry.intersectionRatio);
      });
      observer.observe(el);
    }));
    assert.ok(visible > 0.99, `Clipped: ${await item.innerText()}`);
    return item.boundingBox();
  }));
  if (!writeScreenshots) return { page, positions };
  const png = await page.screenshot({
    path: fileURLToPath(output(theme)), animations: "disabled", caret: "hide",
  });
  return { page, positions, image: png.toString("base64") };
}

test("show the same conversation in Studio Fog and Studio Slate", async t => {
  const light = await capture(t, "light");
  const dark = await capture(t, "dark");
  assert.deepEqual(light.positions, dark.positions, "Both themes must line up across the split");
  if (!writeScreenshots) return;
  const merged = await light.page.evaluate(async sources => {
    const [fog, slate] = await Promise.all(sources.map(async source => {
      const image = new Image();
      image.src = `data:image/png;base64,${source}`;
      await image.decode();
      return image;
    }));
    const { width, height } = fog;
    const canvas = Object.assign(document.createElement("canvas"), { width, height });
    const ctx = canvas.getContext("2d");
    ctx.drawImage(fog, 0, 0);
    const split = new Path2D();
    split.moveTo(width * 0.66, 0);
    split.lineTo(width * 0.34, height);
    const right = new Path2D(split);
    right.lineTo(width, height);
    right.lineTo(width, 0);
    ctx.save();
    ctx.clip(right);
    ctx.drawImage(slate, 0, 0);
    ctx.restore();
    ctx.strokeStyle = "#a1aaba";
    ctx.lineWidth = devicePixelRatio;
    ctx.stroke(split);
    return canvas.toDataURL().split(",")[1];
  }, [light.image, dark.image]);
  await writeFile(output("conversation"), Buffer.from(merged, "base64"));
});

test("pair Desktop with a mobile command approval", async t => {
  const desktop = await capture(t, "black");
  const phone = await workspace(t, "black", "mobile");
  await phone.getByRole("button", { name: "Approve once" }).waitFor();
  await phone.getByText("Import the weekend hikes", { exact: false }).waitFor();
  await phone.evaluate(() => document.fonts.ready);
  const desktopStop = await desktop.page.locator(".composer-act-btn").evaluate(el => ({
    radius: parseFloat(getComputedStyle(el).borderTopLeftRadius), height: el.getBoundingClientRect().height,
  }));
  const mobile = writeScreenshots && await phone.screenshot({ path: fileURLToPath(output("mobile")), animations: "disabled", caret: "hide" });
  for (const width of [320, 393, 430]) {
    await phone.setViewportSize({ width, height: 770 });
    const card = await phone.locator(".prompt-card").boundingBox();
    const shell = await phone.locator(".composer-shell").boundingBox();
    assert.equal(card.x, shell.x);
    assert.equal(card.width, shell.width);
    const buttons = await phone.locator(".prompt-approval button, .composer-act-btn").evaluateAll(els => els.map(el => {
      const { width, height } = el.getBoundingClientRect();
      const style = getComputedStyle(el);
      const [rx, ry = rx] = style.borderTopLeftRadius.split(" ").map(parseFloat);
      const inset = parseFloat(style.borderTopWidth);
      return { width, height, visibleHeight: height - 2 * inset, radius: [rx, ry - inset], font: style.font };
    }));
    assert.equal(buttons.length, 3);
    assert.deepEqual(buttons[0], buttons[1]);
    for (const button of buttons) {
      assert.equal(button.height, 44);
      assert.equal(button.visibleHeight, button === buttons[2] ? desktopStop.height : 28);
      assert.deepEqual(button.radius, [desktopStop.radius, desktopStop.radius]);
    }
  }
  if (!writeScreenshots) return;
  const hero = await browser.newPage({ viewport: { width: 1920, height: 1080 }, deviceScaleFactor: 2.5 });
  t.after(() => hero.close());
  await hero.goto(new URL("hero.html", import.meta.url).href);
  await hero.evaluate(async images => {
    await Promise.all(Object.entries(images).map(async ([id, png]) => {
      const image = document.getElementById(id);
      image.src = `data:image/png;base64,${png}`;
      await image.decode();
    }));
  }, { desktop: desktop.image, mobile: mobile.toString("base64") });
  await hero.screenshot({ path: fileURLToPath(output("bob")) });
});

test("mobile composer keeps 44px targets aligned in one row with and without a draft", async t => {
  const phone = await workspace(t, "dark", "mobile");
  const composer = phone.locator(".mobile-root .composer-box");
  const input = composer.locator("textarea");
  assert.deepEqual(await input.evaluate(el => [getComputedStyle(el).fontSize, getComputedStyle(el, '::placeholder').fontSize]), ["16px", "14px"]);
  await composer.getByRole("button", { name: "Composer settings" }).click();
  const dialog = phone.getByRole("dialog", { name: "Composer settings" });
  assert.equal(await dialog.locator("select").count(), 3);
  assert.equal((await dialog.locator(".lucide-brain").boundingBox()).width, 19);
  await dialog.getByLabel("Thinking effort").selectOption("low");
  await dialog.getByLabel("Permission policy").selectOption("yolo");
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await composer.getByText("YOLO").waitFor();
  assert.equal((await composer.locator('.composer-controls .lucide-image-plus').boundingBox()).width, 13);
  assert.equal((await composer.locator('.composer-chip.yolo').boundingBox()).height, 22);
  assert.equal((await composer.locator('.composer-chip.yolo svg').boundingBox()).width, 11);
  for (const [width, height] of [[320, 640], [393, 844], [430, 932], [844, 390]]) {
    await phone.setViewportSize({ width, height });
    for (const draft of ["", "Review these tracks."]) {
      await input.fill(draft);
      const footer = await composer.locator(".composer-footer").boundingBox();
      assert.equal(footer.height, 44);
      assert.ok((await composer.boundingBox()).height <= 90);
      let left = footer.x;
      for (const name of ["Attach image", "Composer settings", ...(draft ? ["Steer", "Queue"] : ["Stop"])]) {
        const box = await composer.getByRole("button", { name, exact: true }).boundingBox();
        assert.ok(box.width >= 44 && box.height >= 44);
        assert.equal(box.y + box.height / 2, footer.y + footer.height / 2);
        assert.ok(box.x >= left && box.x + box.width <= footer.x + footer.width && box.y + box.height <= height, `${name} overflows at ${width}px`);
        left = box.x + box.width;
      }
    }
  }
});

test("Mobile has one session menu and explains unavailable terminals", async t => {
  const phone = await workspace(t, "black", "mobile-workbench");
  await phone.setViewportSize({ width: 320, height: 640 });
  const header = phone.locator('.mobile-topbar');
  assert.equal(await header.getByRole('button').count(), 2);
  const dot = await header.locator('.conn-dot.connected').boundingBox();
  assert.ok(dot.x + dot.width < (await header.locator('.mobile-topbar-title').boundingBox()).x);
  const menu = header.getByRole('button', { name: 'Workbench' });
  const drawer = phone.getByRole('dialog', { name: 'Workbench' });
  await menu.click();
  await drawer.getByText('Fork session').waitFor();
  assert.equal(await drawer.getByText('Choose theme').count(), 0);
  assert.ok(await drawer.getByRole('button', { name: 'Terminal' }).isEnabled());
  await drawer.getByLabel('Close drawer').click();
  await phone.getByTitle('Back to sessions').click();
  await phone.getByTitle('New session', { exact: true }).click();
  await phone.getByPlaceholder('/path/to/repo').fill('/projects/waypoint');
  await phone.getByRole('button', { name: 'Start Session' }).click();
  await menu.click();
  await drawer.getByText('Send a message first').waitFor();
  assert.ok(await drawer.getByRole('button', { name: /Terminal/ }).isDisabled());
  await drawer.getByLabel('Close drawer').click();
  await phone.getByTitle('Back to sessions').click();
  await phone.evaluate(() => { window.fixture.readOnly = true; });
  await phone.locator('.session-card').first().click();
  await menu.click();
  await drawer.getByText('Read-only session').waitFor();
  assert.ok(await drawer.getByRole('button', { name: /Terminal/ }).isDisabled());
  await phone.evaluate(() => window.fixture.emit('bob:connection-state', { state: 'disconnected', machine: { endpoint_id: 'demo' } }));
  await drawer.getByText('Host disconnected').waitFor();
  assert.deepEqual(await calls(phone, 'pty_spawn'), []);
});

test("Mobile workbench icons have labels, keyboard focus and 44px tap targets", async t => {
  const page = await workspace(t, "black", "mobile-workbench");
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workbench", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Files" }).click();
  await page.locator(".mw-row").click();
  await page.locator(".mobile-workspace pre").waitFor();
  const toolbar = page.locator(".mw-toolbar");
  const back = toolbar.getByRole("button", { name: "Back", exact: true });
  const refresh = toolbar.getByRole("button", { name: "Refresh", exact: true });
  for (const button of [back, refresh]) {
    const { x, width, height } = await button.boundingBox();
    assert.ok(width >= 44 && height >= 44 && x >= 0 && x + width <= 320);
    await button.hover();
    assert.equal(await button.evaluate(el => getComputedStyle(el).backgroundClip), "padding-box");
  }
  await back.focus();
  await page.keyboard.press("Tab");
  assert.ok(await refresh.evaluate(el => el.matches(":focus-visible") && getComputedStyle(el).outlineStyle !== "none"));
  const reads = (await calls(page, "read_workspace_file")).length;
  await page.keyboard.press("Enter");
  await page.waitForFunction(n => window.fixture.calls.filter(c => c.cmd === "read_workspace_file").length > n, reads);
  await back.click();
  await page.locator(".mw-row").waitFor();
});

test("Mobile drawer restores selections and shells per session, never silently restarts", async t => {
  const phone = await workspace(t, "dark", "mobile-workbench");
  await phone.setViewportSize({ width: 320, height: 640 });
  const button = name => phone.getByRole("button", { name, exact: true });
  const open = async name => {
    await button("Workbench").click();
    await phone.getByRole("dialog").getByRole("button", { name, exact: true }).click();
  };
  const switchTo = async title => {
    await phone.getByTitle("Back to sessions").click();
    await phone.locator(".session-card").filter({ hasText: title }).click();
    await phone.locator(".composer-textarea:enabled").waitFor();
  };
  await open("Agents");
  await phone.locator(".agents-embedded").waitFor();
  await open("Files");
  await phone.locator(".mw-row").click();
  const preview = phone.locator(".mobile-workspace pre");
  await preview.waitFor();
  assert.match(await preview.innerText(), /const x = 1/);
  await open("Changes");
  await phone.locator(".mw-row").first().click();
  await preview.waitFor();
  assert.match(await preview.innerText(), /diff --git/);
  await button("Back to chat").click();
  await phone.locator(".mobile-job-pill").last().click();
  await phone.getByText("Output for job-1").waitFor();
  await button("Back to chat").click();
  await open("Terminal");
  await button("Ctrl+C").click();
  const [first] = await calls(phone, "pty_spawn");
  assert.equal(first.hostId, "demo");
  assert.equal((await calls(phone, "pty_write"))[0].id, first.id);
  await button("Hide terminal").click();
  await switchTo("Show elevation");
  await button("Send").waitFor();
  await open("Files");
  await phone.locator(".mw-row").waitFor();
  await button("Back to chat").click();
  await open("Terminal");
  await button("Ctrl+C").waitFor();
  const [, second] = await calls(phone, "pty_spawn");
  assert.notEqual(first.id, second.id);
  assert.deepEqual(await calls(phone, "pty_kill"), []);
  await phone.evaluate(id => window.fixture.emit("bob:pty-exit", { id, code: null }), first.id);
  await button("Close terminal").click();
  assert.deepEqual((await calls(phone, "pty_kill")).map(c => c.id), [second.id]);
  await switchTo("Fix overnight");
  await open("Files");
  await preview.waitFor();
  assert.match(await preview.innerText(), /const x = 1/);
  await open("Jobs");
  await phone.getByText("Output for job-1").waitFor();
  await button("Back to chat").click();
  await open("Terminal");
  await phone.getByText("Shell disconnected").waitFor();
  assert.equal((await calls(phone, "pty_spawn")).length, 2);
  await button("Restart").click();
  await button("Ctrl+C").waitFor();
  assert.equal((await calls(phone, "pty_spawn")).length, 3);
});

test("mobile keeps saved palettes and follows appearance only in System", async t => {
  const phone = await workspace(t, "light", "mobile-themes");
  await phone.setViewportSize({ width: 320, height: 640 });
  const open = phone.getByRole("button", { name: "Settings" });
  const picker = phone.getByRole("radiogroup", { name: "Theme" });
  await open.click();
  assert.equal(await phone.locator("html").getAttribute("data-theme"), "light");
  assert.equal(await picker.getByRole("radio").count(), 6);
  assert.ok(await picker.evaluate(el => el.scrollWidth <= el.clientWidth));
  for (const id of ["black", "midnight", "dark", "parchment"]) {
    await picker.locator(`label:has(input[value="${id}"])`).click();
    await phone.locator(`html[data-theme="${id}"]`).waitFor();
  }
  await phone.getByRole("button", { name: "Done" }).click();
  await phone.reload();
  await open.click();
  assert.equal(await phone.locator("html").getAttribute("data-theme"), "parchment");
  await phone.emulateMedia({ colorScheme: "dark" });
  await picker.locator('label:has(input[value="system"])').click();
  await phone.locator('html[data-theme="dark"]').waitFor();
  await phone.emulateMedia({ colorScheme: "light" });
  await phone.locator('html[data-theme="light"]').waitFor();
  assert.equal(await phone.evaluate(() => localStorage.getItem("bob-mobile-theme")), "system");
});

const calls = (page, command) => page.evaluate(cmd => window.fixture.calls.filter(item => item.cmd === cmd), command);

for (const mode of ["plan", "mobile-plan"]) {
  test(`${mode}: equal actions and room for feedback at narrow widths`, async t => {
    const mobile = mode === "mobile-plan";
    const page = await workspace(t, "dark", mode);
    const card = page.locator(".prompt-card.plan");
    const feedback = card.getByRole("textbox");
    const approve = card.getByRole("button", { name: "Approve Plan" });
    const revise = card.getByRole("button", { name: "Revise" });
    await feedback.waitFor();
    await page.evaluate(() => document.fonts.ready);
    for (const width of mobile ? [320, 393, 430] : [640, 340]) {
      if (mobile) await page.setViewportSize({ width, height: 800 });
      else await card.evaluate((el, w) => { el.style.width = `${w}px`; }, width);
      const [input, first, second] = await Promise.all([feedback, approve, revise].map(el => el.boundingBox()));
      assert.equal(first.y, second.y);
      assert.equal(first.height, second.height);
      assert.ok(Math.abs(first.width - second.width) <= 1);
      assert.ok(await card.evaluate(el => el.scrollWidth <= el.clientWidth));
      if (mobile || width === 340) {
        assert.ok(input.y + input.height <= first.y);
        assert.ok(input.width >= first.width + second.width);
      } else {
        assert.ok(input.x + input.width <= first.x);
      }
      if (mobile) assert.ok(first.height >= 44 && input.height >= 44);
    }
    await feedback.fill("  Include weekends  ");
    await page.keyboard.press("Tab");
    assert.ok(await approve.evaluate(el => el.matches(":focus-visible") && getComputedStyle(el).outlineStyle !== "none"));
    if (mobile) {
      for (const button of [approve, revise]) {
        await button.hover();
        assert.equal(await button.evaluate(el => getComputedStyle(el).backgroundClip), "padding-box");
      }
    }
    await (mobile ? approve : revise).click();
    const [decision] = await calls(page, "decide_plan");
    assert.equal(decision.operationId, "plan");
    assert.equal(decision.revision, 2);
    assert.equal(decision.approve, mobile);
    assert.equal(decision.feedback, mobile ? null : "Include weekends");
  });
}

test("Messages expand and inspect the actual text without fetching a delivery receipt", async t => {
  const page = await workspace(t, "light", "agent-message");
  const row = page.locator(".tool-row").filter({ hasText: "Review overnight routes" });
  const message = row.locator(".tool-message");
  await message.waitFor();
  assert.equal(await row.count(), 1);
  assert.doesNotMatch(await row.innerText(), /cafecafe|durably queued/);
  assert.ok(await message.evaluate(el => el.scrollHeight > el.clientHeight));
  await row.locator(".tool-head").click();
  assert.ok(await message.evaluate(el => el.scrollHeight === el.clientHeight));
  await row.getByTitle("Open full output").click();
  await page.getByText("Check Lisbon.", { exact: false }).nth(1).waitFor();
  assert.ok(!(await calls(page, "get_tool_output")).some(c => c.operationId === "message"));
});

for (const mode of ["tool-cards", "mobile-tool-cards"]) {
  test(`${mode}: unknown tools replace truncated previews with readable results`, async t => {
    const page = await workspace(t, "light", mode);
    const row = page.locator(".tool-row").filter({ hasText: "Route lookup" });
    assert.doesNotMatch(await row.innerText(), /nearby_stops|[{}]/);
    await row.locator(".tool-head").click();
    await row.getByText("Porto Norte", { exact: false }).waitFor();
    assert.match(await row.innerText(), /minutes away: 12/i);
    assert.doesNotMatch(await row.innerText(), /nearby_stops|[{}]|\[object Object\]/);
  });
}

for (const mode of ["running-command", "mobile-running-command"]) {
  test(`${mode}: show a multiline shell preview without serialized arguments`, async t => {
    const page = await workspace(t, "dark", mode);
    const row = page.locator(".tool-row").filter({ hasText: "python3" });
    await row.locator(".tool-head").click();
    const command = await row.locator(".bash-cmd-part").textContent();
    assert.match(command, /^python3 - <<'EOF'\nprint\("/);
    assert.match(command, mode === "running-command" ? /\nEOF$/ : /\n…$/);
    assert.equal(await row.locator(".bash-out-part").textContent(), "Running…");
    assert.doesNotMatch(await row.textContent(), /bash \{|"command":|\\nprint/);
  });
}

for (const mode of ["tasks", "mobile-tasks"]) {
  test(`${mode}: remember the Tasks bar separately for each session`, async t => {
    const page = await workspace(t, "dark", mode);
    const mobile = mode === "mobile-tasks";
    const select = async title => {
      if (mobile) await page.getByTitle("Back to sessions").click();
      const item = page.locator(mobile ? ".session-card" : ".session-item").filter({ hasText: title });
      await item.click();
      if (!mobile) await item.and(page.locator(".selected")).waitFor();
    };
    const tasks = page.locator(".todo-head");
    await page.locator(".todo-list").waitFor();
    await tasks.click();
    assert.equal(await tasks.getAttribute("aria-expanded"), "false");
    await select("Show elevation");
    await page.locator(".todo-list").waitFor();
    await select("Fix overnight");
    await page.locator('.todo-head[aria-expanded="false"]').waitFor();
    assert.equal(await page.locator(".todo-list").count(), 0);
    await tasks.click();
    await select("Show elevation");
    await select("Fix overnight");
    await page.locator(".todo-list").waitFor();
  });
}

test("Desktop collapses long job lists and keeps expanded jobs scrollable", async t => {
  const page = await workspace(t, "dark", "many-jobs");
  const toggle = page.getByRole("button", { name: "12 background jobs" });
  const rows = page.locator(".shell-job-row");
  await toggle.waitFor();
  assert.equal(await toggle.getAttribute("aria-expanded"), "false");
  assert.equal(await rows.count(), 0);
  await toggle.press("Enter");
  await rows.last().waitFor();
  assert.equal(await rows.count(), 12);
  assert.equal(await toggle.getAttribute("aria-expanded"), "true");
  assert.ok(await page.locator(".shell-jobs-list").evaluate(el =>
    el.scrollHeight > el.clientHeight && el.clientHeight <= window.innerHeight * 0.2));
  await rows.last().getByRole("button", { name: "Stop" }).scrollIntoViewIfNeeded();
  await rows.last().click();
  await page.locator(".jobs-pane .job-list-row.selected").getByText("bun test routes-11").waitFor();
  await toggle.click();
  assert.equal(await rows.count(), 0);
  assert.equal((await calls(page, "stop_job")).length, 0);
});

test("Workbench shortcuts toggle panels without writing to or replacing the focused terminal", async t => {
  const page = await workspace(t, "dark");
  const primary = await page.evaluate(() => navigator.platform.toLowerCase().includes("mac") ? "Meta" : "Control");
  const active = page.locator('.workbench-rail:visible .workbench-tab[aria-selected="true"]');
  const terminal = page.locator(".xterm-helper-textarea:focus");
  const toggleTerminal = () => page.keyboard.press("Control+Backquote");
  await toggleTerminal();
  await terminal.waitFor({ state: "attached" });
  await toggleTerminal();
  await active.waitFor({ state: "hidden" });
  await page.locator(".composer-textarea:focus").waitFor();
  await toggleTerminal();
  await terminal.waitFor({ state: "attached" });
  await page.keyboard.press(`${primary}+Shift+KeyE`);
  await active.getByText("Files").waitFor();
  await toggleTerminal();
  await terminal.waitFor({ state: "attached" });
  await page.keyboard.press(`${primary}+Shift+KeyD`);
  await active.getByText("Diffs").waitFor();
  await page.locator(".git-diff-pane .diff-line.add").first().waitFor();
  assert.equal((await calls(page, "pty_spawn")).length, 1);
  assert.deepEqual(await calls(page, "pty_write"), []);
  assert.deepEqual(await calls(page, "pty_kill"), []);
});

test("Sidebar preview uses one URL, reloads and hides behind dialogs", async t => {
  const page = await workspace(t, "dark");
  await page.getByRole("button", { name: "Git Changes", exact: true }).click();
  await page.locator(".workbench-add-btn").click();
  await page.locator(".workbench-launcher-card").filter({ hasText: "Browser" }).click();
  const address = page.getByRole("textbox", { name: "Browser URL" });
  await address.fill("file:///routes");
  await address.press("Enter");
  assert.ok(!(await calls(page, "browser_sync")).some(c => c.bounds));
  const url = new URL("/scene", page.url()).href;
  await address.fill(url);
  await address.press("Enter");
  const waitShown = () => page.waitForFunction(() => !!window.fixture.calls.filter(c => c.cmd === "browser_sync").at(-1)?.bounds);
  await waitShown();
  const shown = (await calls(page, "browser_sync")).at(-1);
  assert.equal(shown.url, url);
  assert.equal(shown.localOnly, false);
  assert.ok(shown.bounds.width > 100 && shown.bounds.height > 100);
  const finished = payload => page.evaluate(data => window.fixture.emit("bob:browser-navigation", data),
    { owner: shown.owner, revision: shown.revision, status: "finished", url, ...payload });
  await finished({ url: url + "2" });
  await page.waitForFunction(u => document.querySelector('[aria-label="Browser URL"]').value === u, url + "2");
  await page.getByRole("button", { name: "Reload", exact: true }).click();
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === "browser_reload"));
  assert.equal((await calls(page, "browser_reload"))[0].owner, shown.owner);
  await finished({ url: url + "2" });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.waitForFunction(() => window.fixture.calls.filter(c => c.cmd === "browser_sync").at(-1)?.bounds === null);
  await page.keyboard.press("Escape");
  await waitShown();
  await page.setViewportSize({ width: 1300, height: 770 });
  await page.waitForFunction(h => window.fixture.calls.some(c => c.cmd === "browser_sync" && c.bounds && c.bounds.height !== h), shown.bounds.height);
  await page.clock.install();
  await address.fill("localhost:5173");
  await address.press("Enter");
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === "browser_sync" && c.url === "http://localhost:5173/"));
  await finished({}); // A late event from the previous page must not cancel the warning.
  await page.clock.fastForward(9000);
  await page.getByText(/Check the server and reload/).waitFor();
  await page.getByRole("button", { name: "Reload", exact: true }).click();
  await page.waitForFunction(rev => window.fixture.calls.some(c => c.cmd === "browser_sync" && c.bounds && c.revision === rev + 2), shown.revision);
  assert.equal(await address.inputValue(), "http://localhost:5173/");
  await page.getByRole("button", { name: "Close Browser", exact: true }).click();
  await page.waitForFunction(owner => window.fixture.calls.some(c => c.cmd === "browser_close" && c.owner === owner), shown.owner);
});

test("Only fresh, locally confirmed agent requests can open the session preview", async t => {
  const page = await workspace(t, "light");
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === "set_browser_active" && c.active));
  const { sessionId, generation } = (await calls(page, "set_browser_active")).filter(c => c.active).at(-1);
  const url = new URL("/scene", page.url()).href;
  const request = (operationId, overrides = {}) => page.evaluate(payload => window.fixture.emit("bob:open-browser", payload),
    { sessionId, generation, url, operationId, ...overrides });
  const banner = page.getByRole("group", { name: "Local preview request" });
  await request("wrong", { sessionId: "route-1" });
  await request("stale", { generation: "old" });
  assert.equal(await banner.count(), 0);
  await request("one");
  await banner.getByRole("button", { name: "Dismiss" }).click();
  await request("one");
  assert.equal(await banner.count(), 0);
  await request("two");
  assert.equal((await calls(page, "browser_sync")).length, 0);
  await banner.getByRole("button", { name: "Open preview" }).click();
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === "browser_sync" && c.bounds && c.localOnly));
  const first = (await calls(page, "browser_sync")).at(-1);
  assert.equal(first.url, url);
  await request("three", { url: url + "2" });
  await banner.getByRole("button", { name: "Open preview" }).click();
  await page.waitForFunction(url => window.fixture.calls.some(c => c.cmd === "browser_sync" && c.bounds && c.url === url), url + "2");
  assert.equal(await page.locator(".workbench-tab").count(), 1);
  await page.locator(".session-item").filter({ hasText: "Show elevation" }).click();
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === "set_browser_active" && c.active && c.sessionId === "route-1"));
  await page.locator('.tab-strip [role="tab"]').filter({ hasText: "Fix overnight" }).click();
  await page.waitForFunction(old => window.fixture.calls.some(c => c.cmd === "set_browser_active" && c.active && c.sessionId === "route-0" && c.generation !== old), generation);
  await request("late");
  assert.equal(await banner.count(), 0);
  assert.equal(await page.getByLabel("Browser URL").inputValue(), url + "2");
  assert.deepEqual(await calls(page, "open_external_url"), []);
});

test("Desktop isolates side panels and keeps only the owner's shell alive until closed", async t => {
  const page = await workspace(t, "dark");
  const openTool = name => page.locator(`.activity-bar [aria-label="${name}"]`).click();
  const session = title => page.locator(".session-item").filter({ hasText: title });
  const tab = title => page.locator('.tab-strip [role="tab"]').filter({ hasText: title });
  const active = page.locator('.workbench-rail:visible .workbench-tab[aria-selected="true"]');
  await openTool("Terminal");
  await active.getByText("zsh").waitFor();
  const [first] = await calls(page, "pty_spawn");
  assert.equal(first.workspace, "/projects/waypoint");
  await session("Show elevation").click();
  await session("Show elevation").and(page.locator(".selected")).waitFor();
  assert.equal(await active.count(), 0);
  await page.evaluate(id => window.fixture.emit("bob:pty-output", { id, data_base64: btoa("background output\r\n") }), first.id);
  await openTool("Git Changes");
  await page.locator(".git-diff-pane .diff-line.add").first().waitFor();
  assert.equal(await page.locator(".workbench-tab").count(), 1);
  await tab("Fix overnight").click();
  await active.getByText("zsh").waitFor();
  await page.locator('.wb-terminal-action-btn[title^="Attach"]').click();
  const attachment = page.locator(".pending-terminal-chip");
  await attachment.waitFor();
  await openTool("Session Jobs");
  await page.locator(".jobs-pane .job-list-row").nth(1).click();
  const selected = page.locator(".jobs-pane:visible .job-list-row.selected");
  const jobTitle = await selected.innerText();
  await tab("Show elevation").click();
  await active.getByText("Diffs").waitFor();
  assert.equal(await attachment.count(), 0);
  await page.evaluate(() => {
    window.fixture.sessions[2].workspace = "/projects/other";
    window.fixture.delay = "route-2";
  });
  await session("Import GPX").click();
  await page.waitForFunction(() => !!window.fixture.release);
  assert.equal(await active.count(), 0);
  assert.equal(await page.locator('.composer-deck').count(), 0);
  await tab("Fix overnight").click();
  await page.evaluate(() => { window.fixture.delay = null; window.fixture.release(); });
  await active.getByText("Jobs").waitFor();
  await attachment.waitFor();
  assert.equal(await selected.innerText(), jobTitle);
  await tab("Import GPX").click();
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === 'open_session' && c.sessionId === 'route-2'));
  await openTool("Terminal");
  await active.getByText("zsh").waitFor();
  const spawns = await calls(page, "pty_spawn");
  assert.equal(spawns.length, 2);
  assert.equal(spawns[1].workspace, "/projects/other");
  assert.deepEqual(await calls(page, "pty_kill"), []);
  await tab("Fix overnight").locator(".tab-close-btn").click();
  await page.waitForFunction(() => window.fixture.calls.some(c => c.cmd === 'pty_kill'));
  assert.deepEqual((await calls(page, "pty_kill")).map(c => c.id), [first.id]);
  await active.getByText("zsh").waitFor();
});

test("review Git changes", async t => {
  const page = await workspace(t, "light");
  await page.getByRole("button", { name: "Git Changes", exact: true }).click();
  await page.locator(".git-diff-pane .diff-line.add").first().waitFor();
  await page.locator(".git-diff-pane .diff-line.del").first().waitFor();
});

test("Git refresh keeps the rendered diff and scroll until the target changes", async t => {
  const page = await workspace(t, "dark", "long-diff");
  await page.getByRole("button", { name: "Git Changes", exact: true }).click();
  const pane = page.locator(".git-diff-scroll");
  const first = pane.locator(".diff-line").first();
  const refresh = page.locator(".git-drawer-head").getByRole("button", { name: "Refresh" });
  const position = () => pane.evaluate(el => [el.scrollLeft, el.scrollTop]);
  const requests = async () => (await calls(page, "get_git_diff")).length;
  const startRefresh = async () => {
    const count = await requests();
    await page.evaluate(() => { window.fixture.delayDiff = true; });
    await refresh.click();
    await page.waitForFunction(() => !window.fixture.delayDiff);
    await page.locator('.git-diff-scroll[aria-busy="true"]').waitFor();
    assert.equal(await refresh.getAttribute("aria-busy"), "true");
    assert.ok(await refresh.isDisabled());
    assert.equal(await requests(), count + 1);
  };
  await pane.getByText("+src/routes.ts revision", { exact: false }).waitFor();
  await page.evaluate(() => document.fonts.ready);
  const size = await refresh.boundingBox();
  assert.equal(size.height, 24);
  await page.locator(".git-drawer-head button").first().focus();
  await page.keyboard.press("Tab");
  assert.ok(await refresh.evaluate(el => el.matches(":focus-visible") && getComputedStyle(el).outlineStyle !== "none"));
  const line = await first.elementHandle();
  await pane.evaluate(el => el.scrollTo(120, 1500));
  const retained = async () => {
    assert.deepEqual(await position(), [120, 1500]);
    assert.ok(await line.evaluate(el => el.isConnected));
    assert.deepEqual(await refresh.boundingBox(), size);
  };
  const before = await requests();
  const statusCount = (await calls(page, "get_git_status")).length;
  await startRefresh();
  // Pass the initial 320ms status debounce while the manual refresh is pending.
  await page.clock.fastForward(400);
  assert.equal((await calls(page, "get_git_status")).length, statusCount + 1);
  await retained();
  await page.evaluate(() => window.fixture.releaseDiff());
  await pane.getByText(`+src/routes.ts revision ${before + 1}`, { exact: true }).waitFor();
  assert.equal(await requests(), before + 1);
  await retained();
  await startRefresh();
  await page.evaluate(() => window.fixture.releaseDiff(true));
  await page.locator('.git-diff-toolbar [role="status"]').waitFor();
  await retained();
  await startRefresh();
  await page.locator('.git-file-row[title="test/routes.test.ts"]').click();
  await pane.getByText("+test/routes.test.ts revision", { exact: false }).waitFor();
  assert.deepEqual(await position(), [0, 0]);
  await page.evaluate(() => window.fixture.releaseDiff());
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.match(await first.innerText(), /test\/routes.test.ts/);
  await pane.evaluate(el => el.scrollTo(120, 1500));
  await page.locator(".git-file-list > .git-file-row").click();
  await pane.getByText("+all revision", { exact: false }).waitFor();
  assert.deepEqual(await position(), [0, 0]);
});

test("Desktop Markdown opens web links externally without leaving the chat", async t => {
  const page = await workspace(t, "light", "links");
  const original = page.url();
  const { origin } = new URL(original);
  const secure = origin.replace("http:", "https:");
  const guide = `${secure}/guide?q=bus#night`;
  const link = name => page.locator(".prose").getByText(name, { exact: true });
  await page.locator(".composer-textarea").fill("Keep this draft");
  await link("Guide").click();
  await link("Local").press("Enter");
  await link("Guide").click({ modifiers: ["ControlOrMeta"] });
  await link("Guide").click({ button: "middle" });
  for (const name of ["Relative", "Unsupported", "Malformed", "Failed"]) await link(name).click();
  assert.deepEqual((await calls(page, "open_external_url")).map(c => c.url),
    [guide, `${origin}/local`, guide, guide, `${secure}/failed`]);
  assert.equal(page.url(), original);
  assert.equal(page.context().pages().length, 1);
  assert.equal(await page.locator(".composer-textarea").innerText(), "Keep this draft");
});

test("switch to True Black in Settings", async t => {
  const page = await workspace(t, "dark");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByText("8.0 MB on disk · 4 sessions · 24 messages").waitFor();
  const picker = page.getByRole("radiogroup", { name: "Theme" });
  await picker.getByText("True Black").click();
  await page.locator('html[data-theme="black"]').waitFor();
  assert.equal(await picker.getByRole("radio").count(), 6);
  assert.equal(await page.evaluate(() => localStorage.getItem("bob-theme")), "black");
});
