import assert from "node:assert/strict";
import { access, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";

const cwd = process.cwd();
const output = path.join(cwd, ".artifacts/plugin-window-layout", new Date().toISOString().replace(/[:.]/g, "-"));
await mkdir(output, { recursive: true });
const report = { output, scope: "production detached shell; synthetic renderer/client; no native IPC or models", checks: [], pageErrors: [], console: [], externalRequests: [], screenshots: [], cleanup: false };
let browser;
try {
  const modules = await readdir(path.join(cwd, "node_modules/.pnpm"));
  const modulePath = (prefix, file) => {
    const installed = modules.find(name => name.startsWith(prefix + "@"));
    assert(installed, `Existing ${prefix} dependency required; no installation attempted`);
    return pathToFileURL(path.join(cwd, "node_modules/.pnpm", installed, "node_modules", prefix, file)).href;
  };
  const { chromium } = await import(modulePath("playwright-core", "index.mjs"));
  const { build } = await import(modulePath("esbuild", "lib/main.js"));
  const executablePath = process.env.PLUGIN_WINDOW_LAYOUT_BROWSER || "C:/Program Files/Google/Chrome/Application/chrome.exe";
  await access(executablePath);
  const bundle = await build({ absWorkingDir: cwd, entryPoints: ["tests/browser/plugin-window-layout.tsx"],
    alias: { "@": path.join(cwd, "src") }, bundle: true, format: "esm", platform: "browser", target: "es2022", jsx: "automatic", write: false,
    outdir: "in-memory", loader: { ".woff2": "dataurl", ".woff": "dataurl", ".ttf": "dataurl", ".png": "dataurl", ".svg": "dataurl" },
    define: { "process.env.NODE_ENV": '"production"', "import.meta.env": "{}" },
    plugins: [{ name: "refuse-native-transport", setup(build) {
      build.onResolve({ filter: /(?:^@\/lib\/transport$|^\.\/transport$)/ }, () => ({ path: "transport", namespace: "layout-fixture" }));
      build.onLoad({ filter: /.*/, namespace: "layout-fixture" }, () => ({ contents: `
        export const isWeb = false, webToken = null;
        export async function invoke(name) { throw Error("Forbidden layout fixture IPC: " + name); }
        export async function listen() { return () => {}; }
        export const initializeWorkerEvents = async () => {}, pauseWorkerEvents = async () => ({}), resumeWorkerEvents = async () => {}, getWorkerEventCursors = () => ({}), attachRunSources = async () => {}, disposeWebBridge = () => {}, serverVersion = async () => null;
      ` }));
    } }],
  });
  const assets = path.join(cwd, "dist/assets");
  const cssName = (await readdir(assets)).find(name => /^index-.*\.css$/.test(name));
  assert(cssName, "Run pnpm build first to provide the real host stylesheet");
  report.stylesheet = cssName;
  const css = await readFile(path.join(assets, cssName));
  const origin = "http://127.0.0.1:41761";
  const html = '<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="stylesheet" href="/styles.css"><link rel="icon" href="data:,"></head><body><div id="root"></div><script type="module" src="/app.js"></script></body></html>';
  browser = await chromium.launch({ headless: true, executablePath, args: ["--no-proxy-server"] });
  for (const dark of [false, true]) for (const probe of [true, false]) {
    const name = `${dark ? "dark" : "light"}-${probe ? "overflow" : "normal"}`;
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(10_000);
    page.on("pageerror", error => report.pageErrors.push({ name, error: String(error) }));
    page.on("console", message => { if (["error", "warning"].includes(message.type())) report.console.push({ name, text: message.text() }); });
    await page.route("**/*", async route => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) { report.externalRequests.push(url.href); return route.abort(); }
      const resource = url.pathname === "/" ? ["text/html", html] : url.pathname === "/app.js" ? ["text/javascript", bundle.outputFiles.find(file => file.path.endsWith(".js")).text]
        : url.pathname === "/styles.css" ? ["text/css", css] : null;
      if (resource) return route.fulfill({ status: 200, contentType: resource[0], body: resource[1] });
      const assetName = path.basename(url.pathname);
      if (url.pathname === "/" + assetName && (await readdir(assets)).includes(assetName)) return route.fulfill({ status: 200, body: await readFile(path.join(assets, assetName)) });
      return route.fulfill({ status: 404, body: "Not found" });
    });
    const metrics = () => page.evaluate(() => {
      const shell = document.querySelector("[data-plugin-window-root]");
      return { viewport: { width: innerWidth, height: innerHeight }, document: { height: document.scrollingElement.scrollHeight, width: document.scrollingElement.scrollWidth, top: scrollY },
        shell: shell.getBoundingClientRect().toJSON(), header: shell.querySelector("header").getBoundingClientRect().toJSON(),
        composer: document.querySelector(".layout-composer").getBoundingClientRect().toJSON(),
        scrolls: [...document.querySelectorAll("[data-layout-scroll]")].map(element => ({ id: element.dataset.layoutScroll, client: element.clientHeight, scroll: element.scrollHeight, top: element.scrollTop })),
        chain: [shell, shell.lastElementChild, document.querySelector(".layout-fixture"), document.querySelector(".layout-panes"), document.querySelector(".layout-pane")].map(element => ({ class: element.className, minHeight: getComputedStyle(element).minHeight })) };
    });
    const bounded = async (label, interactive = true) => {
      const value = await metrics();
      assert(value.document.height <= value.viewport.height + 1 && value.document.width <= value.viewport.width + 1 && value.document.top === 0, `${label}: document scrolled or overflowed: ${JSON.stringify(value)}`);
      assert(Math.abs(value.shell.top) <= 1 && Math.abs(value.shell.bottom - value.viewport.height) <= 1, `${label}: shell left viewport`);
      assert(value.header.top >= 0 && value.header.bottom <= value.viewport.height && value.composer.top >= value.header.bottom && value.composer.bottom <= value.viewport.height + 1, `${label}: header or composer clipped`);
      // Recovery deliberately makes the renderer inert and uses space for its
      // controls. Normal layouts must retain usable, independently scrolling panes.
      for (const pane of value.scrolls) assert(pane.client > (interactive ? 30 : 0) && pane.scroll > pane.client, `${label}: inner scroll unavailable: ${JSON.stringify(pane)}`);
      for (const link of value.chain) assert.equal(link.minHeight, "0px", `${label}: flex/grid chain cannot shrink: ${link.class}`);
      return value;
    };
    await page.goto(`${origin}/?dark=${Number(dark)}&probe=${Number(probe)}`);
    await page.locator(".layout-fixture").waitFor();
    const initial = await bounded("initial");
    for (const selector of ["conversation", "records"]) {
      const pane = page.locator(`[data-layout-scroll="${selector}"]`);
      await pane.hover(); await page.mouse.wheel(0, 600);
      await page.waitForFunction(id => document.querySelector(`[data-layout-scroll="${id}"]`).scrollTop > 0, selector);
      await pane.evaluate(element => { element.scrollTop = element.scrollHeight; });
      const end = await pane.evaluate(element => ({ top: element.scrollTop, max: element.scrollHeight - element.clientHeight }));
      assert(Math.abs(end.top - end.max) <= 1, "inner content must remain reachable at its end");
      await page.mouse.wheel(0, 1200); await bounded(`${selector} end and wheel`);
    }
    await page.locator('[data-plugin-window-root] > header').hover(); await page.mouse.wheel(0, 1200);
    await page.evaluate(() => window.scrollTo(0, 100000)); await bounded("outer wheel and scrollTo");
    const draft = page.getByRole("textbox", { name: "下一条消息" });
    await draft.fill("缩放后仍保留的草稿🙂");
    await page.setViewportSize({ width: 380, height: 620 }); const narrow = await bounded("narrow resize");
    assert.equal(await draft.inputValue(), "缩放后仍保留的草稿🙂");
    await page.evaluate(() => window.pluginWindowLayoutFixture.setRecovering(true));
    await page.locator("[data-plugin-window-root] > section").waitFor();
    await bounded("recovery panel", false);
    await page.evaluate(() => window.pluginWindowLayoutFixture.setRecovering(false));
    await page.setViewportSize({ width: 1824, height: 1280 }); await bounded("large resize");
    assert.equal(await draft.inputValue(), "缩放后仍保留的草稿🙂");
    const screenshot = path.join(output, `${name}.png`); await page.screenshot({ path: screenshot }); report.screenshots.push(screenshot);
    await page.evaluate(() => window.pluginWindowLayoutFixture.remount());
    await page.locator(".layout-fixture").waitFor(); await bounded("remount");
    assert.deepEqual(await page.evaluate(() => window.pluginWindowLayoutFixture.calls), []);
    report.checks.push({ name, initial, narrow, innerScrolling: "wheel and full end reachability", draftPreserved: true, remounted: true });
    await page.close();
  }
  assert.deepEqual(report.pageErrors, []); assert.deepEqual(report.console, []); assert.deepEqual(report.externalRequests, []);
  report.passed = true;
} catch (error) { report.passed = false; report.failure = String(error.stack || error); process.exitCode = 1; }
finally {
  if (!report.passed && browser) for (const context of browser.contexts()) for (const page of context.pages()) {
    const screenshot = path.join(output, "failure.png"); await page.screenshot({ path: screenshot }).catch(() => {}); report.screenshots.push(screenshot);
  }
  await browser?.close(); report.cleanup = true;
  await writeFile(path.join(output, "report.json"), JSON.stringify(report, null, 2));
  console.log(JSON.stringify({ passed: report.passed, checks: report.checks.length, failure: report.failure, cleanup: report.cleanup, report: path.join(output, "report.json") }));
}
