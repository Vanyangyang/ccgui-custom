// 层 C：真实浏览器界面验证（无头 Chrome + 仓库已有 playwright-core，不安装任何东西）。
// 核心与样式取自唯一一份 src/features/plugins/builtin/event-calendar/（与内置入口同源）；
// 用宿主构建产物 dist/assets/index-*.css 的真实主题 token，按内置入口的方式把 styles.css 包进 @layer ccgui-plugins；
// 时区固定 Asia/Singapore，时钟受控。所有请求由本脚本本地应答，外部请求一律拒绝并记录。
// 源为 http://evcal.localhost：Chromium 把 *.localhost 视为安全上下文（与 Tauri 的 http://tauri.localhost 同类），
// 因而页面里有真实的 Web Locks 与 BroadcastChannel。第二部分「联合场景」用两个同源页面共用一个后端验证多实例协调。
// 运行（仓库根目录）：node local-plugins/event-calendar/tests/ui-browser.mjs
// 输出：local-plugins/event-calendar/tests/output/browser/{report.json,*.png}（每次运行覆盖）。
// 这是浏览器布局与交互验证，不等同于 Tauri/WebView2 中的真实宿主验收。
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const pluginDir = path.resolve(here, "..");
const repoRoot = path.resolve(pluginDir, "../..");
const coreDir = path.join(repoRoot, "src/features/plugins/builtin/event-calendar");
const pnpmDir = path.join(repoRoot, "node_modules/.pnpm");
const playwright = readdirSync(pnpmDir).find((name) => name.startsWith("playwright-core@"));
assert(playwright, "需要仓库已安装的 playwright-core；本脚本不会安装依赖");
const { chromium } = await import(pathToFileURL(path.join(pnpmDir, playwright, "node_modules/playwright-core/index.mjs")).href);
const executablePath = process.env.EVCAL_BROWSER || "C:/Program Files/Google/Chrome/Application/chrome.exe";
const distAssets = path.join(repoRoot, "dist/assets");
const hostCss = existsSync(distAssets) ? readdirSync(distAssets).find((name) => /^index-.*\.css$/.test(name)) : undefined;
assert(hostCss, "需要宿主构建产物 dist/assets/index-*.css（仓库内 pnpm build 生成）");

// EVCAL_JOINT_CONTROL=no-lock：对照实验，联合场景的页面换成不互斥的 navigator.locks，预期检出覆盖（运行应失败）。
// EVCAL_OUT_DIR：把输出写到别处（对照实验用，避免覆盖正式结果；不会清空该目录）。
const control = process.env.EVCAL_JOINT_CONTROL || "";
const outDir = process.env.EVCAL_OUT_DIR ? path.resolve(process.env.EVCAL_OUT_DIR) : path.join(here, "output", "browser");
if (!process.env.EVCAL_OUT_DIR) rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });

const js = "text/javascript; charset=utf-8";
const files = {
  "/index.html": [readFileSync(path.join(here, "ui-harness.html")), "text/html; charset=utf-8"],
  "/harness.js": [readFileSync(path.join(here, "ui-harness.js")), js],
  "/main.js": [readFileSync(path.join(coreDir, "main.js")), js],
  "/plugin-layered.css": [Buffer.from(`@layer ccgui-plugins {\n${readFileSync(path.join(coreDir, "styles.css"), "utf8")}\n}`), "text/css; charset=utf-8"],
  "/host.css": [readFileSync(path.join(distAssets, hostCss)), "text/css; charset=utf-8"],
  "/react.js": [readFileSync(path.join(repoRoot, "node_modules/react/umd/react.production.min.js")), js],
  "/react-dom.js": [readFileSync(path.join(repoRoot, "node_modules/react-dom/umd/react-dom.production.min.js")), js],
};

const report = {
  passed: false, hostCss, browser: executablePath, timezone: "Asia/Singapore",
  checks: [], screenshots: [], consoleErrors: [], pageErrors: [], externalRequests: [], missing: [], cleanup: false,
};
const check = (name, ok, detail) => {
  report.checks.push({ name, ok: Boolean(ok), ...(detail === undefined ? {} : { detail }) });
  if (!ok) throw new Error(`检查失败：${name}${detail === undefined ? "" : ` — ${JSON.stringify(detail)}`}`);
};

const ORIGIN = "http://evcal.localhost";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const round = (ms) => Math.round(ms * 10) / 10;

function routeTo(context) {
  return context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== ORIGIN) {
      report.externalRequests.push(url.href);
      return route.abort();
    }
    const entry = files[url.pathname];
    if (entry) return route.fulfill({ status: 200, body: entry[0], contentType: entry[1] });
    const asset = path.join(distAssets, path.basename(url.pathname));
    if (/\.woff2?$/.test(url.pathname) && existsSync(asset)) return route.fulfill({ status: 200, body: readFileSync(asset), contentType: "font/woff2" });
    report.missing.push(url.pathname);
    return route.fulfill({ status: 404, body: "" });
  });
}

async function until(predicate, label, timeout = 10_000) {
  const start = performance.now();
  for (;;) {
    const value = await predicate();
    if (value) return value;
    if (performance.now() - start > timeout) throw new Error(`等待超时：${label}`);
    await sleep(5);
  }
}

/**
 * 联合场景：同一 Chromium 上下文里两个同源页面（相互隔离的 JS 环境，各自激活一次插件），
 * 共用测试进程里的一个 KV 后端（模拟宿主按插件 id 隔离的同一 KV），使用页面真实的 Web Locks 与 BroadcastChannel。
 * 这不是 Tauri/WebView2 真机：桌面宿主单实例且只有主窗口激活插件，真实的多实例来自 Web 远程页面。
 * 时延用测试进程的 performance.now() 测：「重读」= 写入完成 → 对方发出读取；「可见」= 写入完成 → 对方页面 DOM 变化被观察到
 * （含 10ms 轮询与 CDP 往返）。页面内时钟被假时钟暂停，不参与测时。
 */
async function runJointScenario(browser, joint) {
  joint.kind = "同源 Chromium 双页面（headless Chrome，两个独立 JS 环境，共用测试进程内的 KV 后端；非 Tauri/WebView2 真机）";
  joint.latencyMs = {};
  joint.consoleWarnings = [];
  joint.pageErrors = [];
  const jcheck = (name, ok, detail) => {
    joint.checks.push({ name, ok: Boolean(ok), ...(detail === undefined ? {} : { detail }) });
    if (!ok) throw new Error(`联合场景检查失败：${name}${detail === undefined ? "" : ` — ${JSON.stringify(detail)}`}`);
  };
  const backend = { map: new Map(), log: [], failSets: false, holdSet: null };
  const t0 = performance.now();
  const record = (entry) => backend.log.push({ at: performance.now(), t: round(performance.now() - t0), ...entry });
  const calendar = () => {
    const raw = backend.map.get("calendar");
    return raw === undefined ? null : JSON.parse(raw);
  };
  const storedTitles = () => (calendar()?.events ?? []).map((ev) => ev.title).sort();
  const shownCount = () => Object.keys(calendar()?.shown ?? {}).length;
  const latency = (writer, observer, fromIndex, seenAt) => {
    const written = backend.log.slice(fromIndex).filter((e) => e.op === "set" && e.who === writer && e.key === "calendar").at(-1);
    const reread = backend.log.find((e) => e.at > written.at && e.op === "get" && e.who === observer && e.key === "calendar");
    return { rereadMs: reread ? round(reread.at - written.at) : null, visibleMs: round(seenAt - written.at) };
  };

  const context = await browser.newContext({ timezoneId: "Asia/Singapore", locale: "zh-CN", viewport: { width: 1100, height: 760 }, deviceScaleFactor: 1 });
  try {
    await context.exposeBinding("evcalShared", async (source, op, key, value) => {
      const who = new URL(source.page.url()).searchParams.get("who") ?? "?";
      if (op === "get") {
        record({ who, op, key });
        const raw = backend.map.get(key);
        return raw === undefined ? null : JSON.parse(raw);
      }
      if (op === "set") {
        record({ who, op: "set-start", key });
        if (key === "calendar" && backend.failSets) {
          record({ who, op: "set-failed", key });
          throw new Error("模拟存储写入失败");
        }
        if (key === "calendar" && backend.holdSet) {
          const gate = backend.holdSet;
          backend.holdSet = null;
          gate.holding = who;
          await gate.promise;
        }
        backend.map.set(key, JSON.stringify(value));
        record({ who, op: "set", key });
        return null;
      }
      if (op === "delete") {
        backend.map.delete(key);
        record({ who, op, key });
        return null;
      }
      throw new Error(`unknown storage op ${op}`);
    });
    await routeTo(context);
    if (control === "no-lock") {
      joint.control = "no-lock：页面 navigator.locks 被替换为不互斥的实现";
      await context.addInitScript(() => {
        const request = (_name, options, callback) => Promise.resolve().then(() => (typeof options === "function" ? options : callback)());
        Object.defineProperty(navigator, "locks", { configurable: true, value: { request } });
      });
    }
    await context.clock.install({ time: new Date("2026-12-07T09:59:00+08:00") });

    const pages = {};
    const chip = (who) => pages[who].evaluate(() => window.__evcal.chip());
    const prompts = (who) => pages[who].evaluate(() => window.__evcal.prompts());
    const openPage = async (who) => {
      const page = await context.newPage();
      page.on("console", (msg) => {
        if (msg.type() === "error" || msg.type() === "warning") joint.consoleWarnings.push(`${who} ${msg.type()}: ${msg.text()}`);
      });
      page.on("pageerror", (error) => joint.pageErrors.push(`${who}: ${error.message}`));
      await page.goto(`${ORIGIN}/index.html?store=shared&who=${who}`);
      await page.waitForFunction(() => {
        const text = document.querySelector(".evcal-chip__text")?.textContent;
        return Boolean(text) && text !== "日历加载中…";
      });
      await page.evaluate(() => window.__evcal.openFromSidebar());
      await page.waitForSelector(".evcal-root");
      pages[who] = page;
      return page;
    };
    const fillForm = async (page, f) => {
      await page.getByRole("button", { name: "新建事件" }).click();
      await page.fill("#evcal-title", f.title);
      await page.fill("#evcal-date", f.date);
      await page.fill("#evcal-startTime", f.start);
      await page.fill("#evcal-endTime", f.end);
      await page.selectOption("#evcal-remind", "15");
    };
    const saveButton = (page) => page.locator(".evcal-editor").getByRole("button", { name: "保存" });
    const seen = (page, predicate, arg) => page.waitForFunction(predicate, arg, { polling: 10, timeout: 10_000 }).then(() => performance.now());
    const upcomingHas = ([title]) => Boolean(document.querySelector(".evcal-upcoming")?.textContent.includes(title));
    const shot = async (who, name) => {
      const file = path.join(outDir, `${name}.png`);
      await pages[who].screenshot({ path: file, animations: "disabled" });
      report.screenshots.push(path.relative(pluginDir, file).split(path.sep).join("/"));
    };

    const A = await openPage("A");
    const B = await openPage("B");
    await context.clock.pauseAt(new Date("2026-12-07T10:00:00+08:00"));
    joint.environment = { A: await A.evaluate(() => window.__evcal.environment()), B: await B.evaluate(() => window.__evcal.environment()) };
    jcheck("两个页面都是安全上下文，具备 Web Locks、BroadcastChannel 并共用后端",
      ["A", "B"].every((w) => joint.environment[w].secureContext && joint.environment[w].webLocks && joint.environment[w].broadcastChannel && joint.environment[w].sharedStorage),
      joint.environment);

    // 1. 两边同时新建不同事件：A 的写入在后端被挂起时点 B 的保存，B 必须等同一把锁，不能基于旧快照写入。
    await fillForm(A, { title: "MLH 项目测试工作坊", date: "2026-12-08", start: "09:00", end: "11:00" });
    await fillForm(B, { title: "复盘会", date: "2026-12-09", start: "14:00", end: "15:00" });
    let releaseHold;
    const hold = { promise: new Promise((resolve) => { releaseHold = resolve; }), holding: null };
    backend.holdSet = hold;
    const mark1 = backend.log.length;
    await saveButton(A).click();
    await until(() => hold.holding === "A", "A 的写入到达后端并被挂起");
    await saveButton(B).click();
    await sleep(400); // 给无互斥实现把 B 的读-写插进来的机会；有互斥时这段等待不影响结果。
    const bWritesDuringHold = backend.log.slice(mark1).filter((e) => e.who === "B" && e.key === "calendar" && e.op.startsWith("set"));
    jcheck("A 持锁写入期间，B 的保存没有写入（在等同一把锁）", bWritesDuringHold.length === 0, bWritesDuringHold);
    const aSeesReview = seen(A, upcomingHas, ["复盘会"]);
    releaseHold();
    await until(() => backend.log.slice(mark1).some((e) => e.op === "set" && e.who === "B" && e.key === "calendar"), "B 的写入完成");
    const aSeesReviewAt = await aSeesReview;
    jcheck("同时新建的两条都持久化", JSON.stringify(storedTitles()) === JSON.stringify(["MLH 项目测试工作坊", "复盘会"]), storedTitles());
    jcheck("B 显示 A 新建的事件", await B.evaluate(upcomingHas, ["MLH 项目测试工作坊"]));
    joint.latencyMs.create = latency("B", "A", mark1, aSeesReviewAt);

    // 2. A 修改 B 建的事件，B 看到修改。
    await A.locator(".evcal-upcoming__item", { hasText: "复盘会" }).click();
    await A.locator(".evcal-card", { hasText: "复盘会" }).getByRole("button", { name: "编辑" }).click();
    await A.fill("#evcal-title", "复盘会（改）");
    const mark2 = backend.log.length;
    const bSeesEdit = seen(B, upcomingHas, ["复盘会（改）"]);
    await saveButton(A).click();
    joint.latencyMs.edit = latency("A", "B", mark2, await bSeesEdit);
    jcheck("另一窗口显示修改", JSON.stringify(storedTitles()) === JSON.stringify(["MLH 项目测试工作坊", "复盘会（改）"]), storedTitles());

    // 3. B 删除该事件，A 看到删除。
    await B.locator(".evcal-upcoming__item", { hasText: "复盘会（改）" }).click();
    const card = B.locator(".evcal-card", { hasText: "复盘会（改）" });
    await card.getByRole("button", { name: "删除" }).click();
    const mark3 = backend.log.length;
    const aSeesDelete = seen(A, ([title]) => !document.querySelector(".evcal-root")?.textContent.includes(title), ["复盘会（改）"]);
    await card.locator(".evcal-confirm").getByRole("button", { name: "删除" }).click();
    joint.latencyMs.delete = latency("B", "A", mark3, await aSeesDelete);
    jcheck("另一窗口显示删除", JSON.stringify(storedTitles()) === JSON.stringify(["MLH 项目测试工作坊"]), storedTitles());

    // 4. 两边同时到期（同一假时钟）：只有成功领取的一个页面闪烁/播报。
    const mark4 = backend.log.length;
    await context.clock.fastForward("22:45:00");
    await until(async () => (await chip("A")).tone === "alert" && (await chip("B")).tone === "alert", "两边进入到期提醒");
    await until(() => shownCount() === 1, "提醒被领取并写入后端");
    await sleep(500);
    const due = { A: await prompts("A"), B: await prompts("B") };
    jcheck("两边同时到期只有一次闪烁", due.A.pulses + due.B.pulses === 1, due);
    jcheck("两边同时到期只有一次读屏播报", [...due.A.announcements, ...due.B.announcements].join("|") === "事件提醒：MLH 项目测试工作坊", due);
    const claimer = due.A.pulses === 1 ? "A" : "B";
    const other = claimer === "A" ? "B" : "A";
    const claimWrites = backend.log.slice(mark4).filter((e) => e.op === "set" && e.key === "calendar").map((e) => e.who);
    jcheck("共享存储只写入一次领取", claimWrites.length === 1 && claimWrites[0] === claimer, claimWrites);
    joint.claims = [{ reminder: "MLH 08:45", claimer, writes: claimWrites }];
    await shot(claimer, "09-joint-due-claimer");
    await shot(other, "10-joint-due-other");

    // 5. 重载领取的页面：提醒仍待确认，但不再闪烁/播报；另一页面也不重复提示。
    await pages[claimer].reload();
    await pages[claimer].waitForFunction(() => window.__evcal?.chip().tone === "alert");
    await pages[claimer].evaluate(() => window.__evcal.openFromSidebar());
    await sleep(500);
    const afterReload = { [claimer]: await prompts(claimer), [other]: await prompts(other) };
    jcheck("重载领取页面后提醒仍在、不再提示", afterReload[claimer].pulses === 0 && afterReload[claimer].announcements.length === 0 && (await chip(claimer)).tone === "alert", afterReload);
    jcheck("另一页面没有重复提示", afterReload[other].pulses === due[other].pulses && afterReload[other].announcements.length === due[other].announcements.length, afterReload);

    // 6. 在另一页面确认：两边都消除。
    const mark6 = backend.log.length;
    const claimerCleared = seen(pages[claimer], () => window.__evcal.chip().tone !== "alert");
    await pages[other].locator(".evcal-chip__ack").click();
    joint.latencyMs.acknowledge = latency(other, claimer, mark6, await claimerCleared);
    jcheck("任一页面确认后两边消除", (await chip(other)).tone !== "alert" && (await chip(claimer)).tone !== "alert");
    jcheck("确认已持久化", Object.keys(calendar().acks).length === 1);

    // 7. 失败路径：领取写入失败时不提示、不吞提醒；恢复后重试只领取一次。
    await fillForm(A, { title: "故障演练", date: "2026-12-08", start: "10:00", end: "10:30" });
    await saveButton(A).click();
    await until(() => storedTitles().includes("故障演练"), "故障演练已保存");
    await B.waitForFunction(upcomingHas, ["故障演练"], { polling: 10, timeout: 10_000 });
    const before7 = { A: await prompts("A"), B: await prompts("B") };
    backend.failSets = true;
    const mark7 = backend.log.length;
    await context.clock.fastForward("01:00:00");
    await until(async () => (await chip("A")).tone === "alert" && (await chip("B")).tone === "alert", "两边进入第二个提醒");
    await until(() => backend.log.slice(mark7).some((e) => e.op === "set-failed"), "领取写入失败");
    await sleep(500);
    const failing = { A: await prompts("A"), B: await prompts("B") };
    const delta = (now, then) => (now.A.pulses - then.A.pulses) + (now.B.pulses - then.B.pulses);
    const deltaAnn = (now, then) => (now.A.announcements.length - then.A.announcements.length) + (now.B.announcements.length - then.B.announcements.length);
    jcheck("领取写入失败时不闪烁、不播报", delta(failing, before7) === 0 && deltaAnn(failing, before7) === 0, failing);
    jcheck("领取失败时提醒仍在两边显示", (await chip("A")).tone === "alert" && (await chip("B")).tone === "alert");
    jcheck("领取失败没有留下领取记录", shownCount() === 1);
    backend.failSets = false;
    const mark8 = backend.log.length;
    await context.clock.runFor(30_000);
    await until(() => shownCount() === 2, "恢复后重新领取");
    await sleep(500);
    const recovered = { A: await prompts("A"), B: await prompts("B") };
    jcheck("恢复后重试只提示一次", delta(recovered, failing) === 1 && deltaAnn(recovered, failing) === 1, recovered);
    const claimer2 = recovered.A.pulses > failing.A.pulses ? "A" : "B";
    const other2 = claimer2 === "A" ? "B" : "A";
    joint.claims.push({
      reminder: "故障演练 09:45（先失败后恢复）", claimer: claimer2,
      failedWrites: backend.log.slice(mark7, mark8).filter((e) => e.op === "set-failed").map((e) => e.who),
      writes: backend.log.slice(mark8).filter((e) => e.op === "set" && e.key === "calendar").map((e) => e.who),
    });
    jcheck("页面警告只有领取失败的重试提示", joint.consoleWarnings.every((line) => line.includes("reminder claim failed; will retry")), joint.consoleWarnings);

    // 8. 关闭领取的页面：另一页面继续显示并可确认；重新打开的页面不再提示。
    await pages[claimer2].close();
    jcheck("关闭一边后另一边仍显示待确认提醒", (await chip(other2)).tone === "alert");
    await pages[other2].locator(".evcal-chip__ack").click();
    await until(() => Object.keys(calendar().acks).length === 2, "另一页面确认已持久化");
    await openPage(claimer2);
    await sleep(500);
    const reopened = { chip: await chip(claimer2), prompts: await prompts(claimer2) };
    jcheck("重新打开的页面：已确认的提醒不再出现，也不提示", reopened.chip.tone !== "alert" && reopened.prompts.pulses === 0 && reopened.prompts.announcements.length === 0, reopened);
    jcheck("联合场景无页面异常", joint.pageErrors.length === 0, joint.pageErrors);
    joint.passed = true;
  } catch (error) {
    joint.passed = false;
    joint.error = error instanceof Error ? error.message : String(error);
  } finally {
    joint.backendLog = backend.log.map(({ at, ...rest }) => rest);
    await context.close();
  }
}

let browser;
try {
  browser = await chromium.launch({ headless: true, executablePath });
  const context = await browser.newContext({ timezoneId: "Asia/Singapore", locale: "zh-CN", viewport: { width: 1280, height: 820 }, deviceScaleFactor: 1 });
  await routeTo(context);
  // 先装假时钟再暂停在 10:00:00：之后只有 runFor/fastForward 推进时间，倒计时文案可精确断言。
  await context.clock.install({ time: new Date("2026-12-07T09:59:00+08:00") });
  const page = await context.newPage();
  await page.clock.pauseAt(new Date("2026-12-07T10:00:00+08:00"));
  page.on("console", (msg) => { if (msg.type() === "error" || msg.type() === "warning") report.consoleErrors.push(`${msg.type()}: ${msg.text()}`); });
  page.on("pageerror", (error) => report.pageErrors.push(error.message));

  const shot = async (name) => {
    const file = path.join(outDir, `${name}.png`);
    // 主题切换等 150ms 过渡快进到终态，截图反映稳定外观而非过渡中间帧。
    await page.screenshot({ path: file, animations: "disabled" });
    report.screenshots.push(path.relative(pluginDir, file).split(path.sep).join("/"));
  };
  const chipText = () => page.locator(".evcal-chip__text").textContent();
  const noHorizontalOverflow = () => page.evaluate(() => {
    const root = document.querySelector(".evcal-root");
    const offenders = [...root.querySelectorAll("*")].filter((el) => el.getBoundingClientRect().right > root.getBoundingClientRect().right + 1).map((el) => el.className).slice(0, 5);
    return { scroll: root.scrollWidth, client: root.clientWidth, offenders };
  });

  await page.goto(`${ORIGIN}/index.html`);
  await page.waitForFunction(() => document.querySelector(".evcal-chip__text")?.textContent === "暂无安排");
  check("加载后状态栏显示「暂无安排」", true);
  report.environment = await page.evaluate(() => window.__evcal.environment());
  check("页面为安全上下文，具备 Web Locks 与 BroadcastChannel", report.environment.secureContext && report.environment.webLocks && report.environment.broadcastChannel, report.environment);

  await page.evaluate(() => window.__evcal.openFromSidebar());
  await page.waitForSelector(".evcal-root");
  check("副标题显示本地时区", (await page.locator(".evcal-subtitle").textContent()).includes("Asia/Singapore（UTC+08:00）"));
  await shot("01-empty-light");

  await page.getByRole("button", { name: "新建事件" }).click();
  await page.fill("#evcal-title", "MLH 项目测试工作坊");
  await page.fill("#evcal-date", "2026-12-08");
  await page.fill("#evcal-startTime", "09:00");
  await page.fill("#evcal-endTime", "11:00");
  await page.selectOption("#evcal-remind", "15");
  const preview = await page.locator(".evcal-preview").textContent();
  check("表单预览：UTC 01:00–03:00", preview.includes("UTC 2026-12-08 01:00 – 03:00"), preview);
  check("表单预览：08:45 提醒", preview.includes("将在 12月8日 周二 08:45 提醒"), preview);
  check("时区下拉默认本地时区", (await page.locator("#evcal-timeZone").inputValue()) === "Asia/Singapore");
  await shot("02-form-light");

  await page.getByRole("button", { name: "保存" }).click();
  await page.waitForFunction(() => document.querySelector(".evcal-chip__text")?.textContent === "MLH 项目测试工作坊 · 23 小时后");
  const saved = await page.evaluate(() => window.__evcal.storage("calendar"));
  check("存储绝对时间", saved.events[0].start === "2026-12-08T01:00:00.000Z" && saved.events[0].end === "2026-12-08T03:00:00.000Z", saved.events[0]);
  check("保存后定位到事件卡", (await page.locator(".evcal-card--focused").count()) === 1);
  await page.clock.runFor(3000);
  await page.waitForFunction(() => document.querySelector(".evcal-chip__text")?.textContent === "MLH 项目测试工作坊 · 22 小时 59 分后");
  const cardBadge = await page.locator(".evcal-card .evcal-badge").first().textContent();
  check("分钟中段页签卡片与状态栏取整一致", cardBadge === "22 小时 59 分后开始", cardBadge);
  await shot("03-saved-light");

  await page.clock.fastForward("22:46:00");
  await page.waitForFunction(() => document.querySelector("[data-event-calendar-status]")?.getAttribute("data-event-calendar-status") === "alert");
  await page.clock.runFor(5000);
  check("08:46 状态栏到期提醒", (await chipText()).startsWith("MLH 项目测试工作坊 · 13 分"), await chipText());
  check("页签内到期提醒横幅", (await page.locator(".evcal-reminders").textContent()).includes("到期提醒（1）"));
  await shot("04-reminder-light");

  await page.evaluate(() => window.__evcal.setTheme("dark"));
  await shot("05-reminder-dark");

  await page.setViewportSize({ width: 420, height: 860 });
  let overflow = await noHorizontalOverflow();
  check("420px 宽无横向溢出（日历）", overflow.scroll <= overflow.client + 1 && overflow.offenders.length === 0, overflow);
  await shot("06-narrow-dark");

  await page.getByRole("button", { name: "新建事件" }).click();
  await page.fill("#evcal-title", "结束早于开始");
  await page.fill("#evcal-startTime", "10:00");
  await page.fill("#evcal-endTime", "09:30");
  await page.getByRole("button", { name: "保存" }).click();
  check("结束早于开始显示行内错误", (await page.locator("#evcal-endTime-error").textContent()) === "结束时间早于开始时间");
  check("非法输入未写入存储", (await page.evaluate(() => window.__evcal.storage("calendar").events.length)) === 1);
  overflow = await noHorizontalOverflow();
  check("420px 宽无横向溢出（表单）", overflow.scroll <= overflow.client + 1 && overflow.offenders.length === 0, overflow);
  await page.locator(".evcal-editor").scrollIntoViewIfNeeded();
  await shot("07-narrow-form-error-dark");
  await page.getByRole("button", { name: "取消" }).click();

  await page.setViewportSize({ width: 1280, height: 820 });
  await page.locator(".evcal-chip__ack").click();
  await page.waitForFunction(() => document.querySelector("[data-event-calendar-status]")?.getAttribute("data-event-calendar-status") === "normal");
  check("状态栏 ✓ 确认后横幅消失", (await page.locator(".evcal-reminders").count()) === 0);
  check("确认写入存储", Object.keys((await page.evaluate(() => window.__evcal.storage("calendar"))).acks).length === 1);
  await page.evaluate(() => window.__evcal.setTheme("light"));
  await shot("08-acknowledged-light");

  check("无控制台错误/警告", report.consoleErrors.length === 0, report.consoleErrors);
  check("无页面异常", report.pageErrors.length === 0, report.pageErrors);
  check("无外部请求", report.externalRequests.length === 0, report.externalRequests);
  check("无缺失资源", report.missing.length === 0, report.missing);

  report.joint = { checks: [] };
  await runJointScenario(browser, report.joint);
  check("联合场景（两个同源页面共用一个后端）全部通过", report.joint.passed === true, report.joint.error);
  check("联合场景无外部请求与缺失资源", report.externalRequests.length === 0 && report.missing.length === 0, { external: report.externalRequests, missing: report.missing });
  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? error.message : String(error);
} finally {
  if (browser) await browser.close();
  report.cleanup = true;
  writeFileSync(path.join(outDir, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  console.log(JSON.stringify({
    passed: report.passed, checks: report.checks.length, failed: report.checks.filter((c) => !c.ok).map((c) => c.name), error: report.error,
    joint: report.joint && { passed: report.joint.passed, checks: report.joint.checks.length, failed: report.joint.checks.filter((c) => !c.ok).map((c) => c.name), error: report.joint.error, latencyMs: report.joint.latencyMs, claims: report.joint.claims },
    screenshots: report.screenshots,
  }, null, 2));
  process.exitCode = report.passed ? 0 : 1;
}
