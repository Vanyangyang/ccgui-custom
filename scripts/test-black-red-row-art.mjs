// Browser verification for Black & Red Collage selected sidebar row random art.
// Starts an owned loopback Vite on a free port, refuses all external network
// requests, exercises real AiChatSidebar + GeneralSection + black-red.css,
// verifies light/dark/narrow/reduced-motion/forced-colors/preset-switch/
// async-race/missing-file/import-clear paths, and writes report.json +
// screenshots under .artifacts/black-red-row-art/.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { access, mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import net from "node:net";
import path from "node:path";
import { pathToFileURL } from "node:url";

const cwd = process.cwd();
const port = Number(process.env.BLACK_RED_ROW_ART_PORT || 1439);
const output = path.join(
  cwd,
  ".artifacts/black-red-row-art",
  new Date().toISOString().replace(/[:.]/g, "-"),
);
await mkdir(output, { recursive: true });

const report = {
  port,
  output,
  realArtCount: 0,
  scenarios: [],
  console: [],
  pageErrors: [],
  externalRequests: [],
  screenshots: [],
  cleanup: false,
  passed: false,
};

const scenario = (name) => {
  const entry = { name, checks: [] };
  report.scenarios.push(entry);
  return (label, value) =>
    entry.checks.push(value === undefined ? label : { [label]: value });
};

// Load local official Phantom Thieves art if present on this machine (never bundled in repo).
const PHANTOM_DIR = "C:/Users/Administrator/Pictures/CCGUI/P5R/Phantom-Thieves";
const SYNTHETIC_PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAADklEQVR42mP8z8DwnwEAAgMB/U4S4b0AAAAASUVORK5CYII=";

async function loadTestImages() {
  const images = [];
  const payloads = {};
  try {
    const entries = (await readdir(PHANTOM_DIR))
      .filter((name) => name.toLowerCase().endsWith(".png"))
      .sort();
    for (const name of entries) {
      const fullPath = `${PHANTOM_DIR}/${name}`;
      const buf = await readFile(fullPath);
      images.push(fullPath);
      payloads[fullPath] = { mime: "image/png", dataBase64: buf.toString("base64") };
    }
  } catch {
    // Fallback to synthetic rasters if local Pictures set is absent.
  }
  report.realArtCount = images.length;
  if (images.length < 3) {
    for (const name of ["synthetic-a.png", "synthetic-b.png", "synthetic-c.png"]) {
      const fakePath = `C:/Fixture/${name}`;
      images.push(fakePath);
      payloads[fakePath] = { mime: "image/png", dataBase64: SYNTHETIC_PNG };
    }
  }
  return { images, payloads };
}

let server, browser;
try {
  await new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.once("error", reject);
    probe.listen(port, "127.0.0.1", () => probe.close(resolve));
  });

  const { images, payloads } = await loadTestImages();
  const installed = (await readdir(path.join(cwd, "node_modules/.pnpm"))).find((name) =>
    name.startsWith("playwright-core@"),
  );
  assert(installed, "Existing playwright-core dependency required");
  const { chromium } = await import(
    pathToFileURL(
      path.join(
        cwd,
        "node_modules/.pnpm",
        installed,
        "node_modules/playwright-core/index.mjs",
      ),
    ).href
  );
  const executable =
    process.env.BLACK_RED_ROW_ART_BROWSER ||
    "C:/Program Files/Google/Chrome/Application/chrome.exe";
  await access(executable);

  server = spawn(
    process.execPath,
    [
      "node_modules/vite/bin/vite.js",
      "--host",
      "127.0.0.1",
      "--port",
      String(port),
      "--strictPort",
    ],
    { cwd, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] },
  );
  let serverLog = "";
  server.stdout.on("data", (d) => (serverLog += d));
  server.stderr.on("data", (d) => (serverLog += d));

  const base = `http://127.0.0.1:${port}/tests/browser/black-red-row-art.html`;
  for (let attempt = 0; attempt < 240; attempt += 1) {
    try {
      if ((await fetch(base)).ok) break;
    } catch {}
    if (attempt === 239) throw new Error("Vite failed: " + serverLog);
    await new Promise((r) => setTimeout(r, 250));
  }

  browser = await chromium.launch({ headless: true, executablePath: executable });

  async function open(name, query, seed, opts = {}) {
    const context = await browser.newContext({
      viewport: { width: opts.width ?? 1100, height: opts.height ?? 720 },
      reducedMotion: opts.reducedMotion ?? "no-preference",
      forcedColors: opts.forcedColors ?? "none",
    });
    await context.route("**/*", (route) => {
      const url = new URL(route.request().url());
      if (
        url.hostname === "127.0.0.1" ||
        url.protocol === "data:" ||
        url.protocol === "blob:"
      ) {
        return route.continue();
      }
      report.externalRequests.push(url.href);
      return route.abort();
    });
    await context.addInitScript((seedData) => {
      window.__ROW_ART_SEED__ = seedData;
    }, seed);

    const page = await context.newPage();
    page.on("console", (msg) => {
      if (msg.type() !== "error" && msg.type() !== "warning") return;
      if (opts.reducedMotion === "reduce" && /motion\.dev\/troubleshooting\/reduced-motion/.test(msg.text())) {
        return;
      }
      report.console.push({ name, type: msg.type(), text: msg.text() });
    });
    page.on("pageerror", (error) =>
      report.pageErrors.push({ name, error: String(error) }),
    );
    await page.goto(`${base}?${query}`, { waitUntil: "domcontentloaded", timeout: 120_000 });
    await page.waitForSelector("[data-sidebar-thread-row][data-selected]");
    await page.waitForTimeout(300);
    return page;
  }

  const shot = async (page, file, locator) => {
    const target = path.join(output, file);
    await (locator ?? page).screenshot({ path: target, animations: "disabled" });
    report.screenshots.push(target);
  };

  // ---- 1. Light & Dark visual geometry, focus stroke, hover & streaming stability ----
  for (const themeMode of ["light", "dark"]) {
    const check = scenario(`visual-${themeMode}`);
    const page = await open(`visual-${themeMode}`, `theme=${themeMode}&width=460`, {
      // The first two fixture conversation IDs have distinct assignments
      // in a three-image gallery.
      images: images.slice(0, 3),
      payloads,
    });
    await page.waitForSelector("[data-sidebar-thread-row][data-selected] [data-sidebar-row-art='ready']");
    const metrics = await page.evaluate(() => {
      const rows = [...document.querySelectorAll("[data-sidebar-thread-row]")];
      const selected = document.querySelector("[data-sidebar-thread-row][data-selected]");
      const unselected = rows.find((r) => !r.hasAttribute("data-selected"));
      const art = selected.querySelector("[data-sidebar-row-art]");
      const img = selected.querySelector("[data-sidebar-row-art-image]");
      const btn = selected.querySelector("[data-thread-select]");
      const title = btn.querySelector("[data-thread-title]");
      const workspace = selected.querySelector("[data-thread-workspace-chip]");
      const sRow = getComputedStyle(selected);
      const sArt = getComputedStyle(art);
      const sImg = getComputedStyle(img);
      const rSel = selected.getBoundingClientRect();
      const rUns = unselected.getBoundingClientRect();
      const rImg = img.getBoundingClientRect();
      const titleRight = title.getBoundingClientRect().right;
      const buttonRight = btn.getBoundingClientRect().right;
      const workspaceLeft = workspace?.getBoundingClientRect().left ?? null;
      const hit = document.elementFromPoint(rImg.left + rImg.width / 2, rImg.top + rImg.height / 2);
      return {
        artCount: document.querySelectorAll("[data-sidebar-row-art]").length,
        selectedHeight: Math.round(rSel.height),
        unselectedHeight: Math.round(rUns.height),
        shadow: sRow.boxShadow,
        artPointerEvents: sArt.pointerEvents,
        hitRowButton: hit?.closest("[data-thread-select]") === btn,
        imgBg: sImg.backgroundImage,
        imgOpacity: parseFloat(sImg.opacity),
        imgMask: sImg.maskImage || sImg.webkitMaskImage,
        imgLeft: rImg.left,
        imgRight: rImg.right,
        titleRight,
        buttonRight,
        workspaceLeft,
        imgWidth: Math.round(rImg.width),
        rowWidth: Math.round(rSel.width),
      };
    });
    assert.equal(metrics.artCount, 1);
    assert(Math.abs(metrics.selectedHeight - metrics.unselectedHeight) <= 1, `row height changed: ${JSON.stringify(metrics)}`);
    assert(/rgb\(204, 43, 34\) 4px 0px 0px 0px inset/.test(metrics.shadow), `4px vermilion edge bar missing: ${metrics.shadow}`);
    assert.equal(metrics.artPointerEvents, "none");
    assert(metrics.imgBg.includes("blob:"), `expected blob URL: ${metrics.imgBg}`);
    assert(metrics.imgMask.includes("linear-gradient"), `expected fade mask: ${metrics.imgMask}`);
    assert(metrics.imgWidth >= 30, `expected room for the portrait: ${JSON.stringify(metrics)}`);
    assert(metrics.workspaceLeft !== null, "expected a workspace label in recent view");
    assert(
      metrics.imgLeft + 1 >= metrics.titleRight &&
        metrics.imgRight <= Math.min(metrics.buttonRight, metrics.workspaceLeft) + 1,
      `expected the portrait between the title and workspace label: ${JSON.stringify(metrics)}`,
    );
    assert.equal(metrics.hitRowButton, true, "portrait area is part of the row's click target");
    check("geometry & layering", metrics);

    await shot(page, `sidebar-${themeMode}.png`, page.locator("aside"));
    await shot(page, `row-between-${themeMode}.png`, page.locator("[data-sidebar-thread-row][data-selected]"));

    // Keyboard focus stroke must stay visible and inset -2px
    await page.keyboard.press("Tab");
    await page.evaluate(() =>
      document.querySelector("[data-sidebar-thread-row][data-selected] [data-thread-select]").focus(),
    );
    await page.waitForTimeout(150);
    const focus = await page.evaluate(() => {
      const s = getComputedStyle(document.querySelector("[data-sidebar-thread-row][data-selected]"));
      return { style: s.outlineStyle, width: s.outlineWidth, offset: s.outlineOffset };
    });
    assert.equal(focus.style, "solid");
    assert.equal(focus.offset, "-2px");
    check("focus stroke", focus);
    await shot(page, `row-focus-${themeMode}.png`, page.locator("[data-sidebar-thread-row][data-selected]"));

    // Hover state shows hover actions clearly
    await page.locator("[data-sidebar-thread-row][data-selected]").hover();
    await page.waitForTimeout(150);
    await shot(page, `row-hover-${themeMode}.png`, page.locator("[data-sidebar-thread-row][data-selected]"));

    // Streaming + time tick stability (no re-roll, no extra IPC read)
    const beforeStable = await page.evaluate(() => ({
      bg: getComputedStyle(document.querySelector("[data-sidebar-row-art-image]")).backgroundImage,
      reads: window.__rowArtFixture.readCalls.length,
      path: window.__rowArtFixture.readCalls[0],
    }));
    await page.evaluate(() => {
      window.__rowArtFixture.setStreaming(true);
      window.__rowArtFixture.tickTime();
      window.__rowArtFixture.tickTime();
    });
    await page.waitForTimeout(200);
    const afterStable = await page.evaluate(() => ({
      bg: getComputedStyle(document.querySelector("[data-sidebar-row-art-image]")).backgroundImage,
      reads: window.__rowArtFixture.readCalls.length,
    }));
    assert.equal(afterStable.bg, beforeStable.bg, "streaming/time updates must not change active art");
    assert.equal(afterStable.reads, beforeStable.reads, "streaming/time updates must not re-read disk");
    check("streaming/time stability", { beforeStable, afterStable });

    // These two fixture conversations have different cards. Returning to
    // the first conversation must restore its assigned image.
    const secondBtn = page.locator("[data-thread-select]").filter({ hasText: "选中任务行随机怪盗背景" });
    await secondBtn.click();
    await page.waitForFunction((initial) => {
      const image = document.querySelector("[data-sidebar-row-art-image]");
      return image && getComputedStyle(image).backgroundImage !== initial;
    }, beforeStable.bg);
    await shot(page, `sidebar-switched-${themeMode}.png`, page.locator("aside"));
    const firstBtn = page.locator("[data-thread-select]").filter({ hasText: "全面改为P5R风格" });
    await firstBtn.click();
    await page.waitForFunction((initial) => {
      const image = document.querySelector("[data-sidebar-row-art-image]");
      return image && getComputedStyle(image).backgroundImage === initial;
    }, beforeStable.bg);
    check("switching away and back restores the assigned card");

    if (themeMode === "light") {
      await page.reload();
      await page.waitForSelector("[data-sidebar-thread-row][data-selected] [data-sidebar-row-art-image]");
      const pathAfterReload = await page.evaluate(() => window.__rowArtFixture.readCalls[0]);
      assert.equal(pathAfterReload, beforeStable.path, "fresh page instance must use the same assignment");
      check("a fresh page instance keeps the conversation's card");
    }

    await page.context().close();
  }

  // ---- 2. Async race: slow old task MUST NOT bleed onto newly selected task ----
  {
    const check = scenario("async-race-isolation");
    const paths = ["C:/Fixture/a.png", "C:/Fixture/b.png", "C:/Fixture/c.png"];
    const slowPath = paths[2];
    const fastPath = paths[1];
    const sample = payloads[images[0]];
    const racePayloads = {
      [paths[0]]: sample,
      [slowPath]: { ...sample, delayMs: 750 },
      [fastPath]: { ...sample, delayMs: 20 },
    };
    const page = await open("async-race", "theme=dark", {
      images: paths,
      payloads: racePayloads,
    });
    assert.equal(await page.evaluate(() => window.__rowArtFixture.readCalls[0]), slowPath);
    await page.evaluate(() => window.__rowArtFixture.selectThread("claude/black-red-row"));
    await page.waitForSelector("[data-sidebar-row-art='ready']", { state: "attached" });
    assert.equal(await page.evaluate(() => window.__rowArtFixture.readCalls[1]), fastPath);
    const immediateBg = await page.evaluate(() =>
      getComputedStyle(document.querySelector("[data-sidebar-row-art-image]")).backgroundImage,
    );
    // Confirm the earlier load cannot replace the second row's card.
    await page.waitForTimeout(850);
    const settledBg = await page.evaluate(() =>
      getComputedStyle(document.querySelector("[data-sidebar-row-art-image]")).backgroundImage,
    );
    assert.equal(settledBg, immediateBg, "stale slow task load must never bleed onto new task");
    check("stale load rejected", { immediateBg, settledBg });
    await page.context().close();
  }

  // ---- 3. Narrow sidebar (196px) & narrow window (390px) ----
  {
    const check = scenario("narrow-layout");
    const page = await open("narrow", "theme=light&width=196", { images, payloads }, { width: 390, height: 700 });
    await page.waitForSelector("[data-sidebar-row-art='ready']", { state: "attached" });
    const measureNarrow = () => page.evaluate(() => {
      const img = document.querySelector("[data-sidebar-row-art-image]");
      const row = document.querySelector("[data-sidebar-thread-row][data-selected]");
      const title = row.querySelector("[data-thread-title]");
      return {
        overflow: document.documentElement.scrollWidth > window.innerWidth + 1,
        artVisible: img !== null && getComputedStyle(img).display !== "none",
        titleWidth: title.getBoundingClientRect().width,
      };
    });
    const narrow = await measureNarrow();
    assert.equal(narrow.overflow, false, `horizontal overflow in narrow viewport: ${JSON.stringify(narrow)}`);
    assert.equal(narrow.artVisible, false, "a narrow sidebar hides the portrait to keep room for text");
    await shot(page, "narrow-light.png", page.locator("aside"));

    // At 196 px, the existing metadata can already use all of the title area.
    // Compare title widths where a truncated title is still visible.
    await page.evaluate(() => window.__rowArtFixture.setSidebarWidth(260));
    await page.waitForFunction(() => document.querySelector("aside")?.getBoundingClientRect().width === 260);
    const compact = await measureNarrow();
    assert(compact.titleWidth > 0, "expected a visible title in the 260 px sidebar");
    assert.equal(compact.artVisible, false, "portrait stays hidden while the title needs the available width");
    await page.evaluate(() => window.__rowArtFixture.setImages([]));
    await page.waitForSelector("[data-sidebar-row-art]", { state: "detached" });
    const titleWidthWithoutArt = (await measureNarrow()).titleWidth;
    assert(Math.abs(compact.titleWidth - titleWidthWithoutArt) <= 1, "a hidden portrait must not take width from the title");
    check("narrow sidebar/window fallback", { narrow, compact, titleWidthWithoutArt });
    await page.context().close();
  }

  // ---- 4. Settings Import (mixed valid/invalid) / Remove / Clear + Preset Switch ----
  {
    const check = scenario("settings-import-clear-preset");
    const invalidPath = "C:/Fixture/spoof.svg";
    const settingPayloads = {
      [images[0]]: payloads[images[0]],
      [images[1]]: payloads[images[1]],
      [invalidPath]: { mime: "image/png", dataBase64: "", error: "backdrop.err.unsupported" },
    };
    const page = await open("settings-flow", "theme=dark", {
      images: [],
      payloads: settingPayloads,
      dialogPickQueue: [[images[0], invalidPath, images[1]]],
    });
    // Initially empty -> no art layer
    assert.equal(await page.locator("[data-sidebar-row-art]").count(), 0);
    await page.evaluate(() => window.__rowArtFixture.openSettings(true));
    const settingsPane = page.locator("[data-fixture-settings]");
    await settingsPane.locator("[data-black-red-row-images-setting]").waitFor();
    await settingsPane.getByRole("button", { name: "导入图片" }).click();
    await settingsPane.locator("[data-black-red-row-images-list]").waitFor();
    await page.waitForSelector("[data-sidebar-row-art='ready']", { state: "attached" });
    const afterImport = await page.evaluate(() => ({
      saved: window.__rowArtFixture.getAppSettings().blackRedSelectedRowImages,
      notice: document.querySelector("[data-black-red-row-images-setting]")?.textContent ?? "",
      artCount: document.querySelectorAll("[data-sidebar-row-art='ready']").length,
    }));
    assert.equal(afterImport.saved.length, 2);
    assert(afterImport.notice.includes("已跳过 1 张"), `expected skip notice: ${afterImport.notice}`);
    assert.equal(afterImport.artCount, 1);
    check("import valid + skip unsupported", afterImport);
    await shot(page, "settings-black-red-dark.png", settingsPane);

    // Switch to mist -> row art and setting row disappear, config retained
    await settingsPane.getByRole("button", { name: /清透云雾/ }).click();
    await page.waitForFunction(() => document.documentElement.dataset.themePreset === "mist");
    assert.equal(await page.locator("[data-sidebar-row-art]").count(), 0);
    assert.equal(await settingsPane.locator("[data-black-red-row-images-setting]").count(), 0);
    check("preset switch to mist hides row art & setting cleanly");

    // Switch back to black-red -> restored automatically
    await settingsPane.getByRole("button", { name: /黑红剪贴/ }).click();
    await page.waitForSelector("[data-sidebar-row-art='ready']", { state: "attached" });
    check("preset switch back restores row art");

    // Clear all -> art removed immediately
    await settingsPane.getByRole("button", { name: "清空" }).click();
    await page.waitForFunction(() => document.querySelectorAll("[data-sidebar-row-art]").length === 0);
    const afterClear = await page.evaluate(() => window.__rowArtFixture.getAppSettings().blackRedSelectedRowImages);
    assert.deepEqual(afterClear, []);
    check("clear removes art & persists empty list");
    await page.context().close();
  }

  // ---- 5. Missing files graceful degradation ----
  {
    const check = scenario("missing-files-fallback");
    const page = await open("missing-files", "theme=dark", {
      images: ["C:/Fixture/gone-1.png", "C:/Fixture/gone-2.png"],
      payloads: {},
    });
    await page.waitForTimeout(300);
    assert.equal(await page.locator("[data-sidebar-row-art]").count(), 0);
    const barOk = await page.evaluate(() =>
      /rgb\(204, 43, 34\) 4px 0px 0px 0px inset/.test(
        getComputedStyle(document.querySelector("[data-sidebar-thread-row][data-selected]")).boxShadow,
      ),
    );
    assert.equal(barOk, true);
    check("all missing files degrade cleanly to solid selected row");
    await page.context().close();
  }

  // ---- 6. Reduced motion & Forced colors ----
  {
    const check = scenario("reduced-motion-and-forced-colors");
    let page = await open("reduced-motion", "theme=dark&width=460", { images, payloads }, { reducedMotion: "reduce" });
    await page.waitForSelector("[data-sidebar-row-art-image]");
    const anim = await page.evaluate(() => getComputedStyle(document.querySelector("[data-sidebar-row-art-image]")).animationName);
    assert.equal(anim, "none");
    check("prefers-reduced-motion disables row art fade animation", { anim });
    await page.context().close();

    page = await open("forced-colors", "theme=dark", { images, payloads }, { forcedColors: "active" });
    await page.waitForTimeout(250);
    const forced = await page.evaluate(() => {
      const art = document.querySelector("[data-sidebar-row-art]");
      const row = document.querySelector("[data-sidebar-thread-row][data-selected]");
      return {
        artDisplay: art ? getComputedStyle(art).display : "none",
        rowOutline: getComputedStyle(row).outlineStyle,
      };
    });
    assert.equal(forced.artDisplay, "none");
    assert.equal(forced.rowOutline, "solid");
    check("forced-colors hides art and keeps system outline", forced);
    await page.context().close();
  }

  // ---- 7. Visual contact sheet of all 10 official Phantom Thieves rows (if present) ----
  if (report.realArtCount >= 10) {
    const check = scenario("phantom-thieves-10-visual");
    for (const [tag, query] of [
      ["light-workspace", "theme=light&width=460&listMode=workspace"],
      ["dark-workspace", "theme=dark&width=460&listMode=workspace"],
    ]) {
      const page = await open(`pt-${tag}`, query, {
        images: [images[0]],
        payloads,
      });
      for (let i = 0; i < Math.min(images.length, 10); i += 1) {
        await page.evaluate((imgPath) => {
          window.__rowArtFixture.setImages([imgPath]);
        }, images[i]);
        await page.waitForSelector("[data-sidebar-row-art-image]");
        await page.waitForTimeout(120);
        await shot(
          page,
          `pt-${String(i + 1).padStart(2, "0")}-${tag}.png`,
          page.locator("[data-sidebar-thread-row][data-selected]"),
        );
      }
      await page.context().close();
    }
    check("captured 10 real Phantom Thieves light & dark workspace row strips");
  }

  assert.equal(report.pageErrors.length, 0, JSON.stringify(report.pageErrors));
  assert.equal(report.console.length, 0, JSON.stringify(report.console));
  assert.equal(report.externalRequests.length, 0, JSON.stringify(report.externalRequests));
  report.passed = true;
} catch (error) {
  report.passed = false;
  report.failure = String(error?.stack || error);
  process.exitCode = 1;
} finally {
  await browser?.close();
  if (server?.pid) {
    if (process.platform === "win32") {
      await new Promise((resolve) => {
        const stop = spawn("taskkill", ["/PID", String(server.pid), "/T", "/F"], {
          windowsHide: true,
          stdio: "ignore",
        });
        stop.once("exit", resolve);
      });
    } else {
      server.kill("SIGTERM");
    }
    for (let attempt = 0; attempt < 30; attempt += 1) {
      try {
        process.kill(server.pid, 0);
      } catch {
        report.cleanup = true;
        break;
      }
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  await writeFile(path.join(output, "report.json"), JSON.stringify(report, null, 2));
  console.log(
    JSON.stringify(
      {
        passed: report.passed,
        realArtCount: report.realArtCount,
        output: report.output,
        scenarios: report.scenarios.map((s) => s.name),
        failure: report.failure,
        console: report.console,
        pageErrors: report.pageErrors,
        externalRequests: report.externalRequests,
        cleanup: report.cleanup,
      },
      null,
      2,
    ),
  );
}
