// 黑红剪贴（原型）browser acceptance for the chat shell and ⌘K palette.
//
// Starts an owned Vite on a verified-free loopback port, opens
// tests/browser/black-red-chat.html (production components, mocked IPC and
// storage, no model) in headless Chrome, refuses every non-loopback request,
// and writes report.json plus screenshots under .artifacts/black-red-chat/.
// Only the Vite process tree and the browser started here are stopped.
// Usage: node scripts/test-black-red-chat.mjs
//   BLACK_RED_CHAT_PORT (default 1437), BLACK_RED_CHAT_BROWSER (Chrome path).
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { access, mkdir, readdir, writeFile } from "node:fs/promises";
import net from "node:net";
import path from "node:path";
import { pathToFileURL } from "node:url";

const cwd = process.cwd();
const port = Number(process.env.BLACK_RED_CHAT_PORT || 1437);
const output = path.join(cwd, ".artifacts/black-red-chat", new Date().toISOString().replace(/[:.]/g, "-"));
await mkdir(output, { recursive: true });
const report = { port, output, scenarios: [], console: [], pageErrors: [], externalRequests: [], screenshots: [], cleanup: false };
const VERMILION = [204, 43, 34];

// In-page helpers: colors go through a canvas so oklch()/color-mix() resolve
// to sRGB before the WCAG math.
const HELPERS = `
window.__br = {
  rgba(color) {
    const c = document.createElement("canvas"); c.width = c.height = 1;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    ctx.clearRect(0, 0, 1, 1); ctx.fillStyle = "#000"; ctx.fillStyle = color; ctx.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data; return [r, g, b, a / 255];
  },
  lum([r, g, b]) {
    const f = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  },
  contrast(a, b) {
    const [x, y] = [this.lum(this.rgba(a)), this.lum(this.rgba(b))].sort((m, n) => n - m);
    return Math.round(((x + 0.05) / (y + 0.05)) * 100) / 100;
  },
  style(selector, pseudo) {
    const el = typeof selector === "string" ? document.querySelector(selector) : selector;
    if (!el) throw new Error("missing " + selector);
    return getComputedStyle(el, pseudo || null);
  },
};`;

let server, browser;
const scenario = (name) => {
  const entry = { name, checks: [] };
  report.scenarios.push(entry);
  return (label, value) => entry.checks.push(value === undefined ? label : { [label]: value });
};
const near = (rgba, rgb, tolerance = 3) => rgb.every((channel, i) => Math.abs(rgba[i] - channel) <= tolerance);
const distance = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);

try {
  await new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.once("error", reject);
    probe.listen(port, "127.0.0.1", () => probe.close(resolve));
  });
  const installed = (await readdir(path.join(cwd, "node_modules/.pnpm"))).find((name) => name.startsWith("playwright-core@"));
  assert(installed, "Existing playwright-core dependency required; no installation attempted");
  const { chromium } = await import(pathToFileURL(path.join(cwd, "node_modules/.pnpm", installed, "node_modules/playwright-core/index.mjs")).href);
  const executable = process.env.BLACK_RED_CHAT_BROWSER || "C:/Program Files/Google/Chrome/Application/chrome.exe";
  await access(executable);
  server = spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", String(port), "--strictPort"], { cwd, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
  report.serverPid = server.pid;
  let serverLog = "";
  server.stdout.on("data", (d) => (serverLog += d));
  server.stderr.on("data", (d) => (serverLog += d));
  const base = `http://127.0.0.1:${port}/tests/browser/black-red-chat.html`;
  for (let attempt = 0; attempt < 240; attempt++) {
    try { if ((await fetch(base)).ok) break; } catch {}
    if (attempt === 239) throw new Error("Vite failed: " + serverLog);
    await new Promise((r) => setTimeout(r, 250));
  }
  browser = await chromium.launch({ headless: true, executablePath: executable });

  async function open(name, query, { width = 1440, height = 900, reducedMotion, forcedColors, platform, userAgent } = {}) {
    const context = await browser.newContext({ viewport: { width, height }, reducedMotion: reducedMotion ?? "no-preference", forcedColors: forcedColors ?? "none", userAgent });
    // Shortcut labels/bindings follow navigator.platform (⌘ on macOS).
    if (platform) await context.addInitScript((value) => Object.defineProperty(Navigator.prototype, "platform", { get: () => value, configurable: true }), platform);
    await context.route("**/*", (route) => {
      const url = new URL(route.request().url());
      if (url.hostname === "127.0.0.1" || url.protocol === "data:" || url.protocol === "blob:") return route.continue();
      report.externalRequests.push(url.href);
      return route.abort();
    });
    await context.addInitScript(HELPERS);
    const page = await context.newPage();
    page.on("console", (msg) => {
      if (msg.type() !== "error" && msg.type() !== "warning") return;
      // motion.dev's dev-only notice whenever reduced motion is emulated.
      if (reducedMotion === "reduce" && /motion\.dev\/troubleshooting\/reduced-motion/.test(msg.text())) return;
      report.console.push({ name, type: msg.type(), text: msg.text() });
    });
    page.on("pageerror", (error) => report.pageErrors.push({ name, error: String(error) }));
    page.setDefaultTimeout(60_000);
    await page.goto(`${base}?${query}`, { waitUntil: "domcontentloaded", timeout: 240_000 });
    if (new URLSearchParams(query).has("productionShell")) {
      await page.waitForSelector("#chat-open-pages", { state: "attached" });
    } else {
      await page.waitForSelector("[data-chat-shell] [data-tab-key][data-active]");
    }
    await page.waitForSelector(".prose-chat");
    await page.waitForTimeout(600);
    return page;
  }
  const shot = async (page, file, locator) => {
    const target = path.join(output, file);
    await (locator ?? page).screenshot({ path: target });
    report.screenshots.push(target);
  };
  const activeDescription = (page) => page.evaluate(() => {
    const a = document.activeElement;
    return { tag: a?.tagName ?? null, editable: Boolean(a?.isContentEditable), role: a?.getAttribute("role") ?? null };
  });
  const paletteOpen = (page) => page.evaluate(() => document.querySelector("dialog[data-command-palette]").open);
  const snapshot = (page) => page.evaluate(() => window.__blackRedFixture.snapshot());
  const composer = (page) => page.locator('[data-onboarding-target="composer"] [contenteditable="true"]').first();

  {
    const check = scenario("adaptive conversation across desktop, splits and phone");
    const page = await open("adaptive conversation", "productionShell=1&layoutSample=1", {
      width: 2560, height: 1392, reducedMotion: "reduce",
    });
    page.setDefaultTimeout(10_000);
    const panes = page.locator("[data-conversation-file-drop]");
    const measure = () => panes.evaluateAll((elements) => elements.map((pane) => {
      const rect = (element) => {
        const { left, right, width, top, bottom } = element.getBoundingClientRect();
        return { left, right, width, top, bottom };
      };
      const box = (selector) => {
        const element = pane.querySelector(selector);
        return element ? rect(element) : null;
      };
      const timeline = pane.querySelector("[data-virtual-inner]");
      const rail = pane.querySelector("[data-conversation-rail]");
      const toolbar = pane.querySelector(".conversation-composer-toolbar");
      return {
        pane: rect(pane), timeline: rect(timeline), anchors: box(".conversation-anchor-rail"),
        composer: box('[data-onboarding-target="composer"]'), status: box("[data-conversation-status]"),
        send: box('[data-composer-action="send"]'), toolbarOverflow: toolbar.scrollWidth - toolbar.clientWidth,
        prose: box(".prose-chat > p"), code: box(".md-codeblock"), table: box(".prose-chat table"),
        codeScrolls: [...pane.querySelectorAll(".md-codeblock pre")].some((pre) => pre.scrollWidth > pre.clientWidth),
        scrollOverflow: timeline.parentElement.scrollWidth - timeline.parentElement.clientWidth,
        rail: { ...rect(rail), display: getComputedStyle(rail).display, position: getComputedStyle(rail).position },
      };
    }));
    const within = (actual, expected) => Math.abs(actual - expected) <= 1;
    const aligned = (layout) => {
      const { timeline, composer: editor, status, pane, anchors, send } = layout;
      assert(within(timeline.left, editor.left) && within(timeline.right, editor.right), JSON.stringify(layout));
      assert(within(status.left, editor.left) && within(status.right, editor.right), JSON.stringify(layout));
      assert(editor.left > pane.left && editor.right < pane.right && layout.scrollOverflow <= 1, JSON.stringify(layout));
      assert(!anchors || anchors.right < timeline.left, `anchor rail overlaps the timeline: ${JSON.stringify(layout)}`);
      assert(send.right <= editor.right + 1 && layout.toolbarOverflow <= 1,
        `composer actions must fit even in a compact split: ${JSON.stringify(layout)}`);
    };
    const setQueue = (count) => page.evaluate(async (count) => {
      const { useChatStore, sessionKey } = await import("/src/features/chat/store.ts");
      const { active } = useChatStore.getState();
      const key = sessionKey(active.engine, active.sessionId, active.workspacePath);
      const queue = Array.from({ length: count }, (_, index) => ({
        id: `layout-${index}`, text: `复核修改并整理结果 ${index + 1}`, images: [], queuedAt: index + 1,
      }));
      useChatStore.setState((state) => ({ bySession: {
        ...state.bySession, [key]: { ...state.bySession[key], queue },
      } }));
    }, count);

    const [wide] = await measure();
    aligned(wide);
    assert(wide.timeline.width >= 1300 && wide.timeline.width / wide.pane.width >= 0.65, JSON.stringify(wide));
    assert(wide.prose.width > 750 && wide.prose.width < wide.code.width - 160, JSON.stringify(wide));
    assert(within(wide.table.width, wide.code.width) && wide.code.width >= wide.timeline.width - 48, JSON.stringify(wide));
    assert.equal(wide.rail.display, "none");
    await setQueue(2);
    await page.locator("[data-conversation-rail]").waitFor({ state: "visible" });
    const [withQueue] = await measure();
    aligned(withQueue);
    assert(within(withQueue.timeline.left, wide.timeline.left) && within(withQueue.timeline.right, wide.timeline.right),
      "the rail appearing does not shift the transcript horizontally");
    assert(withQueue.rail.position === "absolute" && withQueue.rail.left > wide.timeline.right && withQueue.rail.right < wide.pane.right,
      JSON.stringify(withQueue));
    check("desktop geometry and side rail", { pane: wide.pane.width, timeline: wide.timeline.width, prose: wide.prose.width, rail: withQueue.rail.width });
    await page.locator("[data-virtual-inner]").evaluate((el) => { el.parentElement.scrollTop = 0; });
    await shot(page, "conversation-wide-2560.png");

    const draft = "复核版式后记录结果。\n比较长回复和表格。\n复核分屏。\n检查宽屏任务队列。";
    const editable = composer(page);
    const editorHandle = await editable.elementHandle();
    await editable.fill(draft);
    await page.locator('[data-composer-expanded="true"]').waitFor();
    assert(within((await measure())[0].composer.width, wide.composer.width), "a long draft stays inside the column alongside the rail");
    await setQueue(0);
    await page.locator("[data-conversation-rail]").waitFor({ state: "hidden" });
    assert((await measure())[0].composer.width > wide.composer.width + 60, "a long draft can widen into the free gutters");

    await page.getByRole("button", { name: "展开右侧面板" }).click();
    const [filesOpen] = await measure();
    assert(filesOpen.pane.width < wide.pane.width - 250 && filesOpen.timeline.width < wide.timeline.width - 100,
      "opening files reflows the transcript to the reduced pane width");
    await page.getByRole("button", { name: "收起右侧面板" }).click();
    await page.getByRole("button", { name: "收起侧边栏", exact: true }).click();
    await page.setViewportSize({ width: 390, height: 844 });
    const [narrow] = await measure();
    aligned(narrow);
    assert(narrow.timeline.width >= narrow.pane.width - 50 && narrow.codeScrolls, JSON.stringify(narrow));
    assert.equal(await editable.evaluate((el, before) => el === before, editorHandle), true, "resizing preserves the editor node");
    assert.match(await editable.innerText(), /检查宽屏任务队列/);
    await editable.fill("");
    await setQueue(1);
    await page.locator("[data-conversation-rail]").waitFor({ state: "visible" });
    await page.waitForFunction(() => {
      const scroller = document.querySelector("[data-virtual-inner]").parentElement;
      return scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop <= 1;
    }, null, { timeout: 3000 });
    const [stacked] = await measure();
    aligned(stacked);
    assert(stacked.rail.position === "static" && within(stacked.rail.width, stacked.timeline.width)
      && stacked.rail.bottom <= stacked.composer.top, JSON.stringify(stacked));
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    check("390px phone keeps the queued card above the aligned composer", { timeline: narrow.timeline.width });
    await shot(page, "conversation-narrow-390.png");

    await setQueue(0);
    await page.setViewportSize({ width: 1824, height: 1080 });
    await page.evaluate(async () => {
      const { useChatStore } = await import("/src/features/chat/store.ts");
      const { useSplitStore } = await import("/src/features/chat/split/store.ts");
      useSplitStore.getState().dropSession("solo", "right", useChatStore.getState().openTabs[1]);
    });
    await panes.nth(1).locator("[data-virtual-inner]").waitFor();
    const divider = await page.locator("[data-split-divider]").boundingBox();
    const middle = divider.y + divider.height / 2;
    await page.mouse.move(divider.x + divider.width / 2, middle);
    await page.mouse.down();
    await page.mouse.move(40, middle, { steps: 6 });
    await page.mouse.up();
    const [smallSplit, largeSplit] = await measure();
    aligned(smallSplit);
    aligned(largeSplit);
    assert(within(smallSplit.pane.width, 220) && smallSplit.timeline.width >= 170, JSON.stringify(smallSplit));
    assert(largeSplit.timeline.width > 1100 && largeSplit.pane.width > 1590, JSON.stringify(largeSplit));
    await panes.first().locator(".composer-editable").click();
    await page.keyboard.press("Control+f");
    const search = panes.first().getByRole("search");
    await search.getByRole("textbox").fill("样式");
    assert(await search.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), "search fits in the smallest split");
    check("splits use their own widths in the same window", [smallSplit.timeline.width, largeSplit.timeline.width]);
    await page.context().close();
  }

  // Session status is displayed as one strip. Per-turn summaries keep their
  // compact chips so the two sets of information can be read at a glance.
  {
    const check = scenario("conversation-status-strip");
    for (const theme of ["light", "dark"]) {
      const page = await open("conversation-status-strip", `theme=${theme}&statusSample=1`);
      const strip = page.locator('[data-onboarding-target="composer-status"]');
      const context = strip.getByRole("button", { name: "上下文窗口", exact: true });
      await strip.getByRole("button", { name: /会话 69 tok\/s/ }).waitFor();
      await strip.getByRole("button", { name: /5h 剩余 67%/ }).waitFor();
      const appearance = await strip.evaluate((element) => {
        const style = getComputedStyle(element);
        const metrics = [...element.querySelectorAll("button")].map((button) => ({
          radius: getComputedStyle(button).borderRadius,
          separator: getComputedStyle(button).borderInlineStartWidth,
        }));
        const summary = document.querySelector('[role="group"][aria-label="本轮小结"] > span');
        return {
          accentWidth: style.borderInlineStartWidth,
          surface: style.backgroundColor,
          controlRadii: metrics.map((metric) => metric.radius),
          separatorCount: metrics.filter((metric) => metric.separator === "1px").length,
          turnSummaryRadius: summary ? getComputedStyle(summary).borderRadius : null,
        };
      });
      assert.equal(appearance.accentWidth, "3px", "the common strip has a vermilion start edge");
      assert.match(appearance.surface, /^rgb\(/, "the strip has an opaque reading surface");
      assert(appearance.controlRadii.length >= 5 && appearance.controlRadii.every((radius) => radius === "0px"),
        `expected flat controls: ${JSON.stringify(appearance)}`);
      assert(appearance.separatorCount >= 2, "adjacent status controls have visible separators");
      assert(parseFloat(appearance.turnSummaryRadius) > 0, "per-turn summaries remain rounded");
      check(`${theme} status strip and turn summary`, appearance);
      await shot(page, `conversation-status-${theme}.png`, page.locator("[data-conversation-footer]"));

      await page.keyboard.press("Tab");
      await context.focus();
      assert.equal(await context.evaluate((button) => getComputedStyle(button).outlineWidth), "2px");
      const details = page.getByRole("dialog", { name: "上下文窗口", exact: true });
      await context.press("Space");
      await details.waitFor({ timeout: 8000 });
      await page.keyboard.press("Escape");
      await details.waitFor({ state: "hidden", timeout: 8000 });

      if (theme === "light") {
        await page.setViewportSize({ width: 390, height: 850 });
        await page.waitForFunction(() => {
          const width = document.querySelector('[data-onboarding-target="composer-status"]').getBoundingClientRect().width;
          return width > 300 && width <= window.innerWidth;
        });
        const width = await strip.evaluate((element) => ({
          stripWidth: element.clientWidth,
          contentWidth: element.scrollWidth,
          overflow: [...element.querySelectorAll("button")].some((button) => button.scrollWidth > button.clientWidth + 1),
        }));
        assert(width.contentWidth <= width.stripWidth + 1 && !width.overflow,
          `narrow status strip should wrap: ${JSON.stringify(width)}`);
        check("390 px viewport wraps complete controls", width);
      }
      await page.context().close();
    }
  }

  // The main layout must give the top edge to content and keep navigation
  // usable from the footer on both sides of the mobile breakpoint.
  {
    const check = scenario("main-window-navigation");
    for (const width of [1440, 390]) {
      const page = await open("main-window-navigation", "theme=light&productionShell=1", {
        width,
        reducedMotion: "reduce",
      });
      const center = page.locator("#center-tabpanel");
      const pages = page.locator("#chat-open-pages");
      const trigger = page.getByRole("button", { name: "已打开页面", exact: true });

      await page.getByRole("button", { name: "收起侧边栏", exact: true }).click();
      const before = await center.boundingBox();
      assert(before && before.y <= 1, "content starts directly below native window chrome");
      assert.equal(await pages.isVisible(), false, "tabs start collapsed");
      assert.equal(await trigger.getAttribute("aria-expanded"), "false");
      assert.equal(await page.getByRole("button", { name: "展开侧边栏", exact: true }).isVisible(), true);

      await trigger.press("Space");
      const tabs = pages.getByRole("tab");
      const active = pages.locator('[role="tab"][aria-selected="true"]');
      assert.equal(await active.evaluate((tab) => document.activeElement === tab), true);
      const expandedCenter = await center.boundingBox();
      const strip = await pages.boundingBox();
      assert(expandedCenter && strip && expandedCenter.y === before.y && strip.y >= expandedCenter.y + expandedCenter.height,
        "expanded tabs sit below the center pane");
      await page.keyboard.press("ArrowRight");
      await page.keyboard.press("Enter");
      assert.equal(await tabs.nth(1).getAttribute("aria-selected"), "true");
      await page.keyboard.press("Escape");
      assert.equal(await pages.isVisible(), false);
      assert.equal(await trigger.evaluate((button) => document.activeElement === button), true);

      if (width < 768) {
        await page.getByRole("button", { name: "展开右侧面板" }).click();
      }
      const changes = page.getByRole("button", { name: "变更", exact: true });
      await changes.click();
      assert.equal(await changes.getAttribute("aria-pressed"), "true");
      await page.getByRole("button", { name: "收起右侧面板" }).click();
      assert.equal(await changes.count(), 0, "collapsed panel tabs leave the accessibility tree");
      const bell = page.locator('[data-onboarding-target="status-bar"] [data-onboarding-target="assistant-notices"]');
      await bell.click();
      const inbox = page.locator(".assistant-notices-inbox");
      await inbox.waitFor({ state: "visible" });
      const inboxBox = await inbox.boundingBox();
      const bellBox = await bell.boundingBox();
      assert(inboxBox && bellBox && inboxBox.y + inboxBox.height < bellBox.y,
        "the notification inbox opens above the footer");
      check("footer and side-panel navigation", { width, contentTop: before.y });
      await page.context().close();
    }
  }

  {
    const name = "custom-window-controls";
    const check = scenario(name);
    const windows = { userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" };
    const shell = "productionShell=1&customWindow=1&theme=light";
    const page = await open(name, shell, windows);
    const titlebar = page.locator('[data-window-titlebar][data-tauri-drag-region="deep"]');
    const controls = titlebar.getByRole("group", { name: "窗口控件", exact: true });
    const minimize = controls.getByRole("button", { name: "最小化窗口", exact: true });
    const maximize = controls.getByRole("button", { name: "最大化窗口", exact: true });
    const close = controls.getByRole("button", { name: "关闭窗口", exact: true });
    await controls.waitFor({ state: "visible" });
    const bar = await titlebar.boundingBox();
    const buttons = await controls.boundingBox();
    const center = await page.locator("#center-tabpanel").boundingBox();
    assert(bar && buttons && center && bar.x === 0 && bar.y === 0 && bar.width === 1440);
    assert(buttons.x > bar.width * 0.9 && buttons.x + buttons.width <= bar.width);
    assert(center.y >= bar.height, "the toolbar reserves space above the chat");
    const readButton = (locator) => locator.evaluate((button) => {
      const face = getComputedStyle(button, "::after");
      const icon = getComputedStyle(button.querySelector("svg"));
      return { fill: window.__br.rgba(face.backgroundColor), cut: face.clipPath, contrast: window.__br.contrast(icon.color, face.backgroundColor), opacity: icon.opacity };
    });
    const ink = await readButton(minimize);
    const red = await readButton(close);
    assert(near(ink.fill, [23, 19, 21]) && near(red.fill, VERMILION));
    for (const button of [ink, red]) {
      assert(button.cut.startsWith("polygon(") && button.contrast >= 4.5 && button.opacity === "1");
    }
    await shot(page, "black-red-window-controls.png", titlebar);

    await minimize.press("Tab");
    assert.equal(await maximize.evaluate((button) => document.activeElement === button && getComputedStyle(button).outlineWidth === "2px"), true);
    await page.keyboard.press("Enter");
    const restore = controls.getByRole("button", { name: "还原窗口", exact: true });
    await restore.waitFor({ state: "visible" });
    await titlebar.getByRole("button", { name: "收起侧边栏", exact: true }).click();
    await titlebar.getByRole("button", { name: "展开侧边栏", exact: true }).waitFor();
    assert.deepEqual(await controls.boundingBox(), buttons, "controls stay in the top right when the sidebar collapses");
    assert.equal(await page.locator('[data-onboarding-target="status-bar"] [data-window-controls]').count(), 0);
    const search = titlebar.getByRole("button", { name: "搜索会话…", exact: true });
    await search.click();
    const palette = page.getByRole("dialog", { name: "搜索会话…", exact: true });
    await palette.waitFor({ state: "visible" });
    await page.keyboard.press("Escape");
    await palette.waitFor({ state: "hidden" });
    assert(await search.evaluate((button) => button === document.activeElement), "search returns focus to the toolbar");
    await restore.click();
    await maximize.waitFor();
    await minimize.click();
    await close.click();
    assert.deepEqual(await page.evaluate(() => window.__blackRedFixture.calls.map(({ command }) => command).filter(
      (command) => /^plugin:window\|(toggle_maximize|minimize|close)$/.test(command),
    )), ["plugin:window|toggle_maximize", "plugin:window|toggle_maximize", "plugin:window|minimize", "plugin:window|close"]);
    check("full-width draggable toolbar, top-right controls, sidebar toggle, search focus, and window commands");
    await page.context().close();

    const pending = await open(name, `${shell}&pendingTitlebar=1`, windows);
    await pending.waitForFunction(() => window.__blackRedFixture.calls.some(({ command }) => command === "plugin:window|is_decorated"));
    assert.equal(await pending.locator("[data-window-controls]").count(), 0);
    check("pending custom setting does not draw buttons over native chrome");
    await pending.context().close();
  }

  // ---- 1. Dark shell: chrome shapes, dimmed bubble, quiet reading area ----
  {
    const check = scenario("dark-shell");
    const page = await open("dark-shell", "theme=dark");
    const state = await page.evaluate(() => {
      const br = window.__br;
      const nav = '[data-chat-shell] [data-sidebar-nav-item][data-emphasis="primary"]';
      const tab = "[data-chat-shell] [data-tab-strip] [data-tab-key][data-active]";
      const bubble = document.querySelector(".bg-bubble-user");
      const main = br.style("[data-chat-main-panel]");
      const sidebar = br.style("aside");
      const proseDots = [...document.querySelectorAll(".prose-chat, .prose-chat *")]
        .filter((el) => /radial-gradient/.test(getComputedStyle(el).backgroundImage)).length;
      return {
        dark: document.documentElement.classList.contains("dark"),
        preset: document.documentElement.dataset.themePreset,
        navSlab: br.rgba(br.style(nav, "::after").backgroundColor),
        navHalftone: br.style(nav, "::after").backgroundImage.includes("radial-gradient"),
        tabCard: br.rgba(br.style(tab, "::after").backgroundColor),
        tabPlate: br.rgba(br.style(tab, "::before").backgroundColor),
        tabContrast: br.contrast(br.style(tab).color, br.style(tab, "::after").backgroundColor),
        selectedRowShadow: br.style("[data-chat-shell] [data-sidebar-thread-row][data-selected]").boxShadow,
        bubbleBg: br.rgba(getComputedStyle(bubble).backgroundColor),
        bubbleImage: getComputedStyle(bubble).backgroundImage,
        bubbleContrast: br.contrast(getComputedStyle(bubble).color, getComputedStyle(bubble).backgroundColor),
        textOnMain: br.contrast(br.style(".prose-chat").color, main.backgroundColor),
        tertiaryOnSidebar: br.contrast(getComputedStyle(document.documentElement).getPropertyValue("--color-text-tertiary"), sidebar.backgroundColor),
        mainBackdrop: main.backgroundImage,
        proseDots,
        codeBlocks: document.querySelectorAll(".md-codeblock, .md-codeblock-single-wrap").length,
        tables: document.querySelectorAll(".prose-chat table").length,
        alerts: document.querySelectorAll(".prose-chat .md-alert").length,
        backdropCanvas: (() => {
          const canvas = document.querySelector("[data-conversation-backdrop] > canvas");
          return canvas ? { opacity: getComputedStyle(canvas).opacity, filter: getComputedStyle(canvas).filter } : null;
        })(),
        disabledSend: (() => {
          const el = document.querySelector('[data-chat-shell] [data-composer-action="send"]');
          return { disabled: el.disabled, opacity: getComputedStyle(el).opacity, slab: br.rgba(br.style(el, "::after").backgroundColor), slabImage: br.style(el, "::after").backgroundImage };
        })(),
      };
    });
    assert.equal(state.dark, true); assert.equal(state.preset, "black-red");
    assert(near(state.navSlab, VERMILION), `nav slab ${state.navSlab}`); assert(state.navHalftone, "nav halftone");
    assert(near(state.tabCard, [223, 211, 193]), `active tab card ${state.tabCard}`);
    assert(near(state.tabPlate, VERMILION), `active tab plate ${state.tabPlate}`);
    assert(state.tabContrast >= 7, `active tab contrast ${state.tabContrast}`);
    assert(/rgb\(204, 43, 34\) 4px 0px 0px 0px inset/.test(state.selectedRowShadow), `selected row bar ${state.selectedRowShadow}`);
    // Neon D2: the user's procedural backdrop is toned down, not replaced.
    assert(state.backdropCanvas && state.backdropCanvas.opacity === "0.34" && /saturate\(0\.28\)/.test(state.backdropCanvas.filter), `backdrop ${JSON.stringify(state.backdropCanvas)}`);
    // Neon extra 1: empty composer → solid, centred, full-opacity disabled slab.
    assert(state.disabledSend.disabled && state.disabledSend.opacity === "1" && state.disabledSend.slabImage === "none" && near(state.disabledSend.slab, [45, 38, 40]), `disabled send ${JSON.stringify(state.disabledSend)}`);
    check("backdrop + disabled send", { backdropCanvas: state.backdropCanvas, disabledSend: state.disabledSend });
    assert(near(state.bubbleBg, [42, 35, 37]) && state.bubbleImage === "none", `dimmed bubble ${state.bubbleBg} ${state.bubbleImage}`);
    assert(state.bubbleContrast >= 7, `bubble contrast ${state.bubbleContrast}`);
    assert(state.textOnMain >= 7 && state.tertiaryOnSidebar >= 4.5, `text contrast ${state.textOnMain}/${state.tertiaryOnSidebar}`);
    assert.equal(state.mainBackdrop, "none"); assert.equal(state.proseDots, 0);
    assert(state.codeBlocks >= 3 && state.tables >= 1 && state.alerts >= 3, "long session renders code, table and alerts");
    check("chrome", { navSlab: state.navSlab, tabCard: state.tabCard, tabPlate: state.tabPlate, tabContrast: state.tabContrast });
    check("reading area", { bubbleBg: state.bubbleBg, bubbleContrast: state.bubbleContrast, textOnMain: state.textOnMain, tertiaryOnSidebar: state.tertiaryOnSidebar, proseDots: state.proseDots, codeBlocks: state.codeBlocks, tables: state.tables, alerts: state.alerts });
    await shot(page, "dark-shell.png");
    // Send slab + focus stroke that is not cropped by the tab scroller.
    await composer(page).click();
    await page.keyboard.type("检查发送按钮");
    const send = await page.evaluate(() => {
      const br = window.__br;
      const el = document.querySelector('[data-chat-shell] [data-composer-action="send"]');
      return { radius: br.style(el).borderTopLeftRadius, slab: br.rgba(br.style(el, "::after").backgroundColor), plate: br.rgba(br.style(el, "::before").backgroundColor), disabled: el.disabled };
    });
    assert.equal(send.radius, "0px"); assert(near(send.slab, VERMILION), `send slab ${send.slab}`); assert.equal(send.disabled, false);
    check("send slab", send);
    await shot(page, "dark-composer.png", page.locator('[data-onboarding-target="composer"]'));
    // CJK text arrives via insertText (no keydown); press a real key so the
    // scripted focus below counts as keyboard focus (:focus-visible).
    await page.keyboard.press("End");
    await page.evaluate(() => document.querySelector('[data-chat-shell] [data-tab-key][data-active] > [role="tab"]').focus());
    // :has(:focus-visible) settles on the next frame; read after it.
    await page.waitForTimeout(250);
    const tabFocus = await page.evaluate(() => {
      const br = window.__br;
      const tab = document.querySelector("[data-chat-shell] [data-tab-key][data-active]");
      const scroller = document.querySelector("[data-chat-shell] [data-tab-scroller]").getBoundingClientRect();
      const s = br.style(tab), r = tab.getBoundingClientRect();
      const reach = parseFloat(s.outlineWidth) + parseFloat(s.outlineOffset);
      return { style: s.outlineStyle, color: br.rgba(s.outlineColor), reach,
        inside: r.top - reach >= scroller.top - 0.5 && r.bottom + reach <= scroller.bottom + 0.5 };
    });
    assert.equal(tabFocus.style, "solid"); assert(near(tabFocus.color, [255, 242, 220]), `tab focus ${tabFocus.color}`);
    assert(tabFocus.inside, "tab focus stroke fits inside the scroller (not cropped)");
    check("tab focus stroke", tabFocus);
    await shot(page, "dark-tab-focus.png", page.locator("[data-chat-shell] [data-tab-strip]"));
    await page.evaluate(() => document.querySelector("[data-chat-shell] [data-sidebar-thread-row][data-selected] [data-thread-select]").focus());
    await page.waitForTimeout(250);
    const rowFocus = await page.evaluate(() => {
      const br = window.__br;
      const s = br.style("[data-chat-shell] [data-sidebar-thread-row][data-selected]");
      return { style: s.outlineStyle, color: br.rgba(s.outlineColor), offset: s.outlineOffset };
    });
    assert.equal(rowFocus.style, "solid"); assert.equal(rowFocus.offset, "-2px");
    assert(near(rowFocus.color, [255, 242, 220]), `row focus ${rowFocus.color}`);
    check("sidebar row inset focus stroke", rowFocus);
    await page.context().close();
  }

  // ---- 2. ⌘K keyboard path: search, ↑/↓, Enter, focus return ----------
  {
    const check = scenario("palette-keyboard");
    const page = await open("palette-keyboard", "theme=dark");
    await composer(page).click();
    await page.keyboard.press("Control+k");
    await page.waitForFunction(() => document.querySelector("dialog[data-command-palette]").open);
    assert.deepEqual(await activeDescription(page), { tag: "INPUT", editable: false, role: "combobox" });
    const chrome = await page.evaluate(() => {
      const br = window.__br;
      return {
        header: br.style("[data-command-palette-header]").display,
        footer: br.style("[data-command-palette-footer]").display,
        keys: [...document.querySelectorAll("[data-command-palette-header] kbd")].map((k) => k.textContent),
        panel: br.rgba(br.style("[data-command-palette-panel]", "::after").backgroundColor),
        plate: br.rgba(br.style("[data-command-palette-panel]", "::before").backgroundColor),
        searchOutline: { style: br.style("[data-command-palette-search]").outlineStyle, color: br.rgba(br.style("[data-command-palette-search]").outlineColor) },
      };
    });
    assert.equal(chrome.header, "flex"); assert.equal(chrome.footer, "flex"); assert.deepEqual(chrome.keys, ["Ctrl", "K"]);
    assert(near(chrome.panel, [28, 23, 25]), `charcoal panel ${chrome.panel}`); assert(near(chrome.plate, VERMILION), `palette plate ${chrome.plate}`);
    assert.equal(chrome.searchOutline.style, "solid"); assert(near(chrome.searchOutline.color, [255, 242, 220]), "independent focus stroke");
    check("charcoal palette", chrome);
    await page.keyboard.press("Tab");
    assert.equal((await activeDescription(page)).role, "combobox", "Tab keeps focus in the field");
    await page.keyboard.type("插件");
    await page.waitForTimeout(250); // rows fade their fill over 150ms
    const rows = await page.evaluate(() => {
      const br = window.__br;
      const input = document.querySelector("[data-command-palette] input");
      const options = [...document.querySelectorAll('[data-command-palette] [role="option"]')];
      const active = options.find((o) => o.getAttribute("aria-selected") === "true");
      return {
        titles: options.map((o) => o.textContent), descendant: input.getAttribute("aria-activedescendant"), firstId: options[0]?.id,
        enterShown: options.map((o) => br.style(o.querySelector("[data-command-palette-enter]")).display),
        activeFill: br.rgba(br.style(active).backgroundColor), activeShadow: br.style(active).boxShadow,
        titleContrast: br.contrast(br.style(active.querySelector("span")).color, br.style(active).backgroundColor),
        tabIndexes: options.map((o) => o.tabIndex),
      };
    });
    assert.deepEqual(rows.titles, ["插件管理", "打开插件市场"]);
    assert.equal(rows.descendant, rows.firstId); assert.deepEqual(rows.enterShown, ["block", "none"]);
    assert(near(rows.activeFill, VERMILION)); assert(/inset/.test(rows.activeShadow), "active row edge bar");
    assert(rows.titleContrast >= 4.5, `active title contrast ${rows.titleContrast}`); assert.deepEqual(rows.tabIndexes, [-1, -1]);
    check("filter + active row cues", rows);
    await shot(page, "dark-palette.png");
    await page.keyboard.press("ArrowDown");
    const second = await page.evaluate(() => {
      const input = document.querySelector("[data-command-palette] input");
      const options = [...document.querySelectorAll('[data-command-palette] [role="option"]')];
      return { descendant: input.getAttribute("aria-activedescendant"), secondId: options[1].id, selected: options.map((o) => o.getAttribute("aria-selected")) };
    });
    assert.equal(second.descendant, second.secondId); assert.deepEqual(second.selected, ["false", "true"]);
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => window.__blackRedFixture.snapshot().pluginHub.open);
    const after = await snapshot(page);
    assert.equal(await paletteOpen(page), false); assert.equal(after.pluginHub.view, "market");
    // The hub replaces the conversation, so the composer that opened the
    // palette is gone; focus return is asserted where the opener survives
    // (Escape, backdrop and the theme command in the next scenario).
    check("ArrowDown/Up/Enter ran 打开插件市场 (hub view = market)", { pluginHub: after.pluginHub, focus: after.activeElement });
    await page.locator('[data-fixture-surface="plugin-hub"]').waitFor();
    await shot(page, "dark-after-enter.png");
    await page.context().close();
  }

  // ---- 3. Pointer path, Escape and backdrop close ------------------------
  {
    const check = scenario("palette-pointer-escape");
    const page = await open("palette-pointer-escape", "theme=dark");
    await composer(page).click();
    await page.keyboard.press("Control+k");
    await page.waitForFunction(() => document.querySelector("dialog[data-command-palette]").open);
    await page.keyboard.press("Escape");
    assert.equal(await paletteOpen(page), false);
    assert.deepEqual(await activeDescription(page), { tag: "DIV", editable: true, role: "textbox" }, "Escape returns focus");
    check("Escape closes and returns focus to the composer");
    await page.keyboard.press("Control+k");
    await page.mouse.click(8, 890);
    assert.equal(await paletteOpen(page), false, "backdrop press closes");
    check("backdrop press closes");
    await page.keyboard.press("Control+k");
    const guideRow = page.locator('[data-command-palette] [role="option"]', { hasText: "快捷键指南" });
    await guideRow.hover();
    assert.equal(await guideRow.getAttribute("aria-selected"), "true", "hover moves the highlight");
    await guideRow.click();
    await page.waitForFunction(() => window.__blackRedFixture.snapshot().shortcutsGuideOpen);
    assert.equal(await paletteOpen(page), false);
    check("click ran 快捷键指南 (real ShortcutsGuideModal opened)");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !window.__blackRedFixture.snapshot().shortcutsGuideOpen);
    // Plugin-style command through the same registry: theme toggle.
    await composer(page).click();
    await page.keyboard.press("Control+k");
    await page.keyboard.type("深浅");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => !document.documentElement.classList.contains("dark"));
    assert.deepEqual(await activeDescription(page), { tag: "DIV", editable: true, role: "textbox" });
    check("registered fixture command toggled the theme; focus returned");
    // Reopen and type immediately: the field must already be empty, or the
    // keys append to the last query ("深浅深浅") and Enter matches nothing.
    await page.keyboard.press("Control+k");
    await page.keyboard.type("深浅");
    assert.equal(await page.evaluate(() => document.querySelector("[data-command-palette] input").value), "深浅");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.documentElement.classList.contains("dark"));
    check("immediate reopen starts from an empty query (no stale text appended)");
    await page.context().close();
  }

  // ---- 4. Light paper + real Settings preset / theme sync ----------------
  {
    const check = scenario("light-settings-sync");
    const page = await open("light-settings-sync", "theme=light");
    const light = await page.evaluate(() => {
      const br = window.__br;
      const tab = "[data-chat-shell] [data-tab-strip] [data-tab-key][data-active]";
      const main = br.style("[data-chat-main-panel]").backgroundColor;
      const root = getComputedStyle(document.documentElement);
      return {
        tabCard: br.rgba(br.style(tab, "::after").backgroundColor),
        tabContrast: br.contrast(br.style(tab).color, br.style(tab, "::after").backgroundColor),
        sendPlate: br.rgba(br.style('[data-chat-shell] [data-composer-action="send"]', "::before").backgroundColor),
        tertiaryOnSidebar: br.contrast(root.getPropertyValue("--color-text-tertiary"), br.style("aside").backgroundColor),
        tertiaryOnMain: br.contrast(root.getPropertyValue("--color-text-tertiary"), main),
        errorOnMain: br.contrast(root.getPropertyValue("--color-text-error-primary"), main),
        warningOnMain: br.contrast(root.getPropertyValue("--color-text-warning-primary"), main),
        error: br.rgba(root.getPropertyValue("--color-text-error-primary")),
        warning: br.rgba(root.getPropertyValue("--color-text-warning-primary")),
      };
    });
    assert(near(light.tabCard, [23, 19, 21]), `ink tab ${light.tabCard}`); assert(light.tabContrast >= 7);
    assert(light.tertiaryOnSidebar >= 4.5 && light.tertiaryOnMain >= 4.5, "tertiary text ≥4.5:1");
    assert(light.errorOnMain >= 4.5 && light.warningOnMain >= 4.5, "danger / warning text ≥4.5:1");
    assert(distance(light.error, VERMILION) > 40 && distance(light.warning, VERMILION) > 60, "danger / warning differ from the chrome vermilion");
    check("paper chrome + semantic separation", light);
    await shot(page, "light-shell.png");
    await page.keyboard.press("Control+k");
    const paper = await page.evaluate(() => window.__br.rgba(window.__br.style("[data-command-palette-panel]", "::after").backgroundColor));
    assert(near(paper, [248, 241, 230]), `paper palette ${paper}`);
    await shot(page, "light-palette.png");
    await page.keyboard.type("设置");
    await page.keyboard.press("Enter");
    const settings = page.locator("[data-fixture-settings]");
    await settings.waitFor();
    assert.equal(await page.evaluate(() => location.hash), "#/settings");
    check("打开设置 opened the real GeneralSection overlay (#/settings)");
    const writesBefore = (await snapshot(page)).settingsWrites;
    // The ✓ is rendered only inside the selected preset (Material filter-chip
    // style): exactly one button carries it, so the row's total width — and
    // whether it wraps — does not depend on which preset is selected.
    const presetChecks = () => page.evaluate(() => {
      const labels = ["清透云雾", "温润暖纸", "弥散微光", "经典纯白", "黑红剪贴"];
      const buttons = [...document.querySelectorAll("[data-fixture-settings] button[aria-pressed]")]
        .filter((b) => labels.some((label) => b.textContent.includes(label)));
      return {
        rows: buttons.map((b) => ({ label: b.textContent.trim(), pressed: b.getAttribute("aria-pressed") === "true", check: Boolean(b.querySelector("svg")) })),
        total: Math.round(buttons.reduce((sum, b) => sum + b.getBoundingClientRect().width, 0)),
        lines: new Set(buttons.map((b) => Math.round(b.getBoundingClientRect().top))).size,
      };
    });
    const before = await presetChecks();
    assert.equal(before.rows.length, 5);
    assert(before.rows.every((b) => b.check === b.pressed), `✓ only on the selected preset ${JSON.stringify(before)}`);
    assert.equal(before.lines, 1, "the five presets fit on one line in the 860px settings overlay");
    await settings.getByRole("button", { name: /经典纯白/ }).click();
    await page.waitForFunction(() => document.documentElement.dataset.themePreset === "classic");
    const classic = await page.evaluate(() => ({
      cached: localStorage.getItem("ccgui-next.theme-preset:v1"),
      tabRadius: getComputedStyle(document.querySelector("[data-chat-shell] [data-tab-key][data-active]")).borderTopLeftRadius,
      navAfter: getComputedStyle(document.querySelector('[data-chat-shell] [data-sidebar-nav-item][data-emphasis="primary"]'), "::after").content,
    }));
    assert.equal(classic.cached, "classic"); assert.equal(classic.tabRadius, "8px"); assert.equal(classic.navAfter, "none");
    const afterSwitch = await presetChecks();
    assert(afterSwitch.rows.every((b) => b.check === b.pressed) && afterSwitch.rows.find((b) => b.label.includes("经典纯白")).pressed, "✓ follows the selection");
    assert(Math.abs(afterSwitch.total - before.total) <= 1 && afterSwitch.lines === before.lines, "row width and wrapping unchanged when the ✓ moves");
    check("✓ on the selected preset only; row width and line count stable across a switch", { before, afterSwitch });
    await settings.getByRole("button", { name: /黑红剪贴/ }).click();
    await page.waitForFunction(() => document.documentElement.dataset.themePreset === "black-red");
    await page.waitForFunction((before) => window.__blackRedFixture.snapshot().settingsWrites >= before + 2, writesBefore);
    const back = await page.evaluate(() => ({
      cached: localStorage.getItem("ccgui-next.theme-preset:v1"),
      pressed: [...document.querySelectorAll("[data-fixture-settings] button[aria-pressed]")].filter((b) => b.getAttribute("aria-pressed") === "true").map((b) => b.textContent.trim()),
      accentNote: document.querySelector("[data-fixture-settings]").textContent.includes("主操作按钮使用朱红色"),
    }));
    assert.equal(back.cached, "black-red"); assert(back.pressed.some((label) => label.includes("黑红剪贴")) && back.accentNote);
    check("preset switch through Settings persisted and cached (classic → black-red)", back);
    await page.waitForTimeout(250); // let the buttons' 150ms colour transition settle before the screenshot
    await shot(page, "light-settings.png");
    await settings.getByRole("button", { name: "关闭", exact: true }).first().click();
    await page.waitForFunction(() => location.hash === "#/" || location.hash === "");
    await page.context().close();
  }

  // ---- 5. Other presets keep their original look -------------------------
  {
    const check = scenario("other-presets-unchanged");
    for (const preset of ["mist", "warm", "aurora", "classic"]) {
      const page = await open(`preset-${preset}`, `theme=light&preset=${preset}`, { width: 1280, height: 820 });
      await composer(page).click();
      await page.keyboard.type("x");
      await page.keyboard.press("Control+k");
      const state = await page.evaluate(() => {
        const br = window.__br;
        const bubble = document.querySelector(".bg-bubble-user");
        return {
          header: br.style("[data-command-palette-header]").display,
          footer: br.style("[data-command-palette-footer]").display,
          panelRadius: br.style("[data-command-palette-panel]").borderTopLeftRadius,
          optionRadius: br.style('[data-command-palette] [role="option"]').borderTopLeftRadius,
          sendRadius: br.style('[data-chat-shell] [data-composer-action="send"]').borderTopLeftRadius,
          sendAfter: br.style('[data-chat-shell] [data-composer-action="send"]', "::after").content,
          tabRadius: br.style("[data-chat-shell] [data-tab-key][data-active]").borderTopLeftRadius,
          bubbleText: br.rgba(getComputedStyle(bubble).color),
          backdrop: (() => { const c = getComputedStyle(document.querySelector("[data-conversation-backdrop] > canvas")); return `${c.opacity}|${c.filter}`; })(),
        };
      });
      assert.equal(state.backdrop, "1|none", `${preset} keeps the backdrop canvas untouched`);
      assert.equal(state.header, "none"); assert.equal(state.footer, "none");
      assert.equal(state.panelRadius, "16px"); assert.equal(state.optionRadius, "10px");
      assert.equal(state.sendAfter, "none"); assert.notEqual(state.sendRadius, "0px"); assert.equal(state.tabRadius, "8px");
      assert(near(state.bubbleText, [255, 255, 255]), `${preset} bubble keeps white text`);
      check(preset, state);
      if (preset === "mist") await shot(page, "mist-palette.png");
      await page.context().close();
    }
  }

  // ---- 6. Scope: chrome stays inside the main chat shell ----------------
  {
    const check = scenario("scope-isolation");
    const page = await open("scope-isolation", "theme=dark&accent=teal");
    const outside = await page.evaluate(() => {
      const root = document.documentElement;
      const br = window.__br;
      const host = document.createElement("div");
      host.innerHTML = `
        <button data-composer-action="send" class="rounded-full">x</button>
        <div data-tab-strip><div data-tab-key="x" data-active class="rounded-lg">t</div></div>
        <button data-sidebar-nav-item data-emphasis="primary" class="rounded-2lg">n</button>
        <button data-primary class="bg-button-primary text-text-white">Primary</button>
        <button data-solid class="bg-accent-500 text-white">Solid</button>
        <button data-disabled class="bg-button-primary" disabled>Disabled</button>
        <div data-indicator class="bg-button-primary">Indicator</div>`;
      document.body.appendChild(host);
      const pick = (sel) => host.querySelector(sel);
      const fill = (selector, pseudo) => {
        const style = getComputedStyle(pick(selector), pseudo);
        return style.backgroundImage.match(/(?:rgba?|oklch|color)\([^)]+\)/)?.[0] ?? style.backgroundColor;
      };
      const primaryColors = () => ({
        rest: br.rgba(fill("[data-primary]")),
        hover: br.rgba(fill("[data-primary]", "::before")),
        solid: br.rgba(fill("[data-solid]")),
        disabled: br.rgba(fill("[data-disabled]")),
        hoverContrast: br.contrast(getComputedStyle(pick("[data-primary]")).color, fill("[data-primary]", "::before")),
      });
      const result = {
        sendRadius: getComputedStyle(pick("[data-composer-action]")).borderTopLeftRadius,
        sendAfter: getComputedStyle(pick("[data-composer-action]"), "::after").content,
        tabAfter: getComputedStyle(pick("[data-tab-key]"), "::after").content,
        navAfter: getComputedStyle(pick("[data-sidebar-nav-item]"), "::after").content,
        surface: getComputedStyle(root).getPropertyValue("--surface-main-backdrop").trim(),
        accent: br.rgba(getComputedStyle(root).getPropertyValue("--color-accent-500").trim()),
        indicator: br.rgba(fill("[data-indicator]")),
        darkPrimary: primaryColors(),
      };
      root.classList.remove("dark");
      const lightPrimary = primaryColors();
      root.dataset.themePreset = "classic";
      const classicPrimary = primaryColors();
      root.dataset.themePreset = "black-red";
      root.classList.add("dark");
      host.remove();
      return { ...result, lightPrimary, classicPrimary };
    });
    assert.notEqual(outside.sendRadius, "0px"); assert.equal(outside.sendAfter, "none");
    assert.equal(outside.tabAfter, "none"); assert.equal(outside.navAfter, "none"); assert.equal(outside.surface, "none");
    for (const colors of [outside.darkPrimary, outside.lightPrimary]) {
      assert(near(colors.rest, VERMILION) && near(colors.solid, VERMILION));
      assert(near(colors.hover, [218, 48, 38]) && colors.hoverContrast >= 4.5);
      assert(!near(colors.disabled, VERMILION) && !near(colors.disabled, outside.accent));
    }
    assert(near(outside.indicator, outside.accent), "non-button indicators still use the accent");
    assert(near(outside.classicPrimary.rest, outside.accent) && near(outside.classicPrimary.solid, outside.accent));
    check("shared and standalone primary buttons are vermilion outside the chat shell only in black-red", outside);
    await page.context().close();
  }

  // ---- 7. Narrow window, long session, palette ---------------------------
  {
    const check = scenario("narrow");
    const page = await open("narrow", "theme=dark", { width: 390, height: 800 });
    // Walk the timeline up to the long reply so its code blocks are mounted.
    for (let step = 0; step < 40; step++) {
      const found = await page.evaluate(() => {
        const pre = [...document.querySelectorAll(".md-codeblock pre, .md-codeblock-single")];
        if (pre.length >= 2) return true;
        const scroller = [...document.querySelectorAll("*")].find((el) => el.scrollHeight > el.clientHeight + 40 && /(auto|scroll)/.test(getComputedStyle(el).overflowY) && el.querySelector(".prose-chat"));
        if (scroller) scroller.scrollTop = Math.max(0, scroller.scrollTop - 600);
        return false;
      });
      if (found) break;
      await page.waitForTimeout(150);
    }
    const layout = await page.evaluate(() => {
      const pres = [...document.querySelectorAll(".md-codeblock pre, .md-codeblock-single")];
      return {
        viewport: innerWidth, doc: document.documentElement.scrollWidth, body: document.body.scrollWidth,
        codeScrollsInside: pres.some((pre) => pre.scrollWidth > pre.clientWidth + 1),
        codeWithinViewport: pres.every((pre) => pre.getBoundingClientRect().right <= innerWidth + 1),
      };
    });
    assert(layout.doc <= layout.viewport + 1 && layout.body <= layout.viewport + 1, `overflow ${JSON.stringify(layout)}`);
    assert(layout.codeScrollsInside && layout.codeWithinViewport, "long code scrolls inside its block");
    await shot(page, "narrow-shell.png");
    await page.keyboard.press("Control+k");
    const palette = await page.evaluate(() => {
      const panel = document.querySelector("[data-command-palette-panel]").getBoundingClientRect();
      const footer = document.querySelector("[data-command-palette-footer]").getBoundingClientRect();
      return { left: panel.left, right: panel.right, footerBottom: footer.bottom, viewport: innerWidth, height: innerHeight, doc: document.documentElement.scrollWidth };
    });
    assert(palette.left >= 0 && palette.right <= palette.viewport && palette.footerBottom <= palette.height, `narrow palette ${JSON.stringify(palette)}`);
    assert(palette.doc <= palette.viewport + 1);
    check("no horizontal overflow; code scrolls in place; palette fits", { layout, palette });
    await shot(page, "narrow-palette.png");
    await page.context().close();
  }

  // ---- 8. Reduced motion + running/stop slab -----------------------------
  {
    const check = scenario("reduced-motion-and-stop");
    const page = await open("reduced-motion", "theme=dark", { reducedMotion: "reduce" });
    const motion = await page.evaluate(() => {
      const br = window.__br;
      return {
        nav: br.style('[data-chat-shell] [data-sidebar-nav-item][data-emphasis="primary"]', "::after").transitionDuration,
        tab: br.style("[data-chat-shell] [data-tab-key][data-active]", "::after").transitionDuration,
        send: br.style('[data-chat-shell] [data-composer-action]', "::after").transitionDuration,
      };
    });
    assert(Object.values(motion).every((value) => value.split(",").every((d) => parseFloat(d) === 0)), `reduced motion ${JSON.stringify(motion)}`);
    check("reduced motion disables chrome transitions", motion);
    // A draft in the composer makes the running turn offer 排队 / 引导.
    await composer(page).click();
    await page.keyboard.type("运行中仍可追加引导");
    await page.keyboard.press("Control+k");
    await page.keyboard.type("运行中");
    await page.keyboard.press("Enter");
    const stop = page.locator('[data-chat-shell] [data-composer-action="stop"]');
    await stop.waitFor();
    const stopStyle = await page.evaluate(() => {
      const br = window.__br;
      const el = document.querySelector('[data-chat-shell] [data-composer-action="stop"]');
      const steer = document.querySelector('[data-chat-shell] [data-composer-followup="steer"]');
      const queue = document.querySelector('[data-chat-shell] [data-composer-followup="queue"]');
      const s = getComputedStyle(steer);
      return {
        slab: br.rgba(br.style(el, "::after").backgroundColor), plate: br.rgba(br.style(el, "::before").backgroundColor),
        stopDots: br.style(el, "::after").backgroundImage,
        steer: { image: s.backgroundImage, bg: br.rgba(s.backgroundColor), fg: br.rgba(s.color), border: s.borderTopWidth, radius: s.borderTopLeftRadius, height: s.height, contrast: br.contrast(s.color, s.backgroundColor) },
        queueRadius: getComputedStyle(queue).borderTopLeftRadius,
      };
    });
    assert(near(stopStyle.slab, [223, 211, 193]) && near(stopStyle.plate, VERMILION), `stop slab ${JSON.stringify(stopStyle)}`);
    assert.equal(stopStyle.stopDots, "none", "stop slab is solid (no halftone)");
    // Neon D1: 引导 is a neutral ink/paper outline, not the accent gradient.
    assert.equal(stopStyle.steer.image, "none"); assert(near(stopStyle.steer.bg, [38, 32, 34]) && near(stopStyle.steer.fg, [241, 233, 221]), `steer ${JSON.stringify(stopStyle.steer)}`);
    // 1.5px is snapped to whole device pixels (1px at DPR 1, 3 device px at 2x).
    assert(["1px", "1.5px"].includes(stopStyle.steer.border), `steer border ${stopStyle.steer.border}`);
    assert.equal(stopStyle.steer.radius, "4px"); assert.equal(stopStyle.steer.height, "30px");
    assert(stopStyle.steer.contrast >= 7, `steer contrast ${stopStyle.steer.contrast}`); assert.equal(stopStyle.queueRadius, "4px");
    await shot(page, "dark-stop.png", page.locator('[data-onboarding-target="composer"]'));
    await stop.click();
    await page.locator('[data-chat-shell] [data-composer-action="send"]').waitFor();
    assert.equal((await snapshot(page)).interrupts, 1);
    check("stop: solid inverse slab on a vermilion plate; 引导 neutral outline; click interrupts (fixture)", stopStyle);
    await page.context().close();
  }

  // ---- 9. Session switching, danger notice and diff semantics ------------
  {
    const check = scenario("sessions-danger-diff");
    const page = await open("sessions-danger-diff", "theme=dark", { width: 1280, height: 820 });
    await page.locator("[data-chat-shell] aside").getByRole("button", { name: "主题变量" }).click();
    await page.waitForFunction(() => document.querySelector("[data-chat-shell] [data-tab-key][data-active]")?.getAttribute("data-tab-key")?.includes("fixture-tokens"));
    assert.equal(await page.locator("[data-chat-shell] [data-sidebar-thread-row][data-selected]").innerText().then((t) => t.includes("主题变量")), true);
    await page.locator('[data-chat-shell] [data-tab-key*="fixture-plugin-window"] [role="tab"]').click();
    const notice = page.getByText("演示失败：此夹具未连接模型", { exact: false });
    await notice.waitFor();
    const danger = await notice.evaluate((el) => {
      const br = window.__br;
      const color = getComputedStyle(el).color;
      return { color: br.rgba(color), contrast: br.contrast(color, getComputedStyle(document.querySelector("[data-chat-main-panel]")).backgroundColor) };
    });
    assert(distance(danger.color, VERMILION) > 60 && danger.contrast >= 4.5, `danger notice ${JSON.stringify(danger)}`);
    await shot(page, "dark-danger.png");
    await page.locator('[data-chat-shell] [data-tab-key="diff"] [role="tab"]').click();
    await page.getByText("--collage-vermilion: #d23a21;", { exact: false }).waitFor();
    const diff = await page.evaluate(() => {
      const br = window.__br;
      const main = getComputedStyle(document.querySelector("[data-chat-main-panel]")).backgroundColor;
      const line = (text) => [...document.querySelectorAll("span")].find((s) => s.textContent.startsWith(text));
      const add = getComputedStyle(line("+  --collage-vermilion")).color;
      const del = getComputedStyle(line("-/* removed")).color;
      return { add: br.rgba(add), del: br.rgba(del), addContrast: br.contrast(add, main), delContrast: br.contrast(del, main) };
    });
    assert(diff.addContrast >= 4.5 && diff.delContrast >= 4.5, `diff contrast ${JSON.stringify(diff)}`);
    assert(distance(diff.del, VERMILION) > 60, "diff deletions differ from chrome vermilion");
    check("sidebar/tab switching; danger notice and diff lines legible and distinct", { danger, diff });
    await shot(page, "dark-diff.png");
    await page.context().close();
  }

  // ---- 10. macOS keycaps, forced colors, shared dark success color -----
  {
    const check = scenario("platform-and-contrast-modes");
    let page = await open("mac-keycaps", "theme=dark", { platform: "MacIntel" });
    await page.keyboard.press("Meta+k");
    await page.waitForFunction(() => document.querySelector("dialog[data-command-palette]").open);
    const mac = await page.evaluate(() => ({
      keys: [...document.querySelectorAll("[data-command-palette-header] kbd")].map((k) => k.textContent),
      headerText: document.querySelector("[data-command-palette-header]").textContent,
    }));
    assert.deepEqual(mac.keys, ["⌘", "K"]); assert(!mac.headerText.includes("+"), "no + between macOS keycaps");
    check("macOS: ⌘K opens; header keycaps ⌘ K without separator", mac);
    await page.context().close();

    page = await open("forced-colors", "theme=dark", { forcedColors: "active" });
    await page.keyboard.press("Control+k");
    await page.waitForFunction(() => document.querySelector("dialog[data-command-palette]").open);
    const forced = await page.evaluate(() => {
      const row = document.querySelector('[data-command-palette] [role="option"][aria-selected="true"]');
      const tab = document.querySelector("[data-chat-shell] [data-tab-key][data-active]");
      return { row: getComputedStyle(row).outlineStyle, tab: getComputedStyle(tab).outlineStyle, enter: getComputedStyle(row.querySelector("[data-command-palette-enter]")).display };
    });
    assert.equal(forced.row, "solid"); assert.equal(forced.tab, "solid"); assert.equal(forced.enter, "block");
    check("forced colors: active row and current tab keep a system outline; Enter glyph stays", forced);
    await shot(page, "forced-colors-palette.png");
    await page.context().close();

    page = await open("dark-mist-success", "theme=dark&preset=mist");
    await page.locator('[data-chat-shell] [data-tab-key="diff"] [role="tab"]').click();
    await page.getByText("--collage-vermilion: #d23a21;", { exact: false }).waitFor();
    const mist = await page.evaluate(() => {
      const br = window.__br;
      const main = getComputedStyle(document.querySelector("[data-chat-main-panel]")).backgroundColor;
      const add = getComputedStyle([...document.querySelectorAll("span")].find((s) => s.textContent.startsWith("+  --collage-vermilion"))).color;
      return { addContrast: br.contrast(add, main) };
    });
    assert(mist.addContrast >= 4.5, `dark mist diff additions ${mist.addContrast}`);
    check("shared dark success color: diff additions legible under mist too", mist);
    await page.context().close();
  }

  assert.equal(report.pageErrors.length, 0, JSON.stringify(report.pageErrors));
  assert.equal(report.console.length, 0, JSON.stringify(report.console));
  assert.equal(report.externalRequests.length, 0, JSON.stringify(report.externalRequests));
  report.passed = true;
} catch (error) {
  report.passed = false;
  report.failure = String(error.stack || error);
  process.exitCode = 1;
  if (browser) for (const context of browser.contexts()) for (const page of context.pages()) {
    const failureShot = path.join(output, `failure-${report.scenarios.length}.png`);
    await page.screenshot({ path: failureShot, fullPage: true }).catch(() => {});
    report.screenshots.push(failureShot);
  }
} finally {
  await browser?.close();
  if (server?.pid) {
    if (process.platform === "win32") await new Promise((resolve) => { const stop = spawn("taskkill", ["/PID", String(server.pid), "/T", "/F"], { windowsHide: true, stdio: "ignore" }); stop.once("exit", resolve); });
    else server.kill("SIGTERM");
    for (let attempt = 0; attempt < 30; attempt++) { try { process.kill(server.pid, 0); } catch { report.cleanup = true; break; } await new Promise((r) => setTimeout(r, 100)); }
  }
  await writeFile(path.join(output, "report.json"), JSON.stringify(report, null, 2));
  console.log(JSON.stringify({ passed: report.passed, output, scenarios: report.scenarios.map((s) => s.name), failure: report.failure, console: report.console, pageErrors: report.pageErrors, externalRequests: report.externalRequests, cleanup: report.cleanup }, null, 2));
}
