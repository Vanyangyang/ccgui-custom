// 层 A：SDK mock 验证（node:test，受控时钟 + 隔离内存存储）。核心（唯一一份）在 src/features/plugins/builtin/event-calendar/。
// 运行（仓库根目录）：node --test local-plugins/event-calendar/tests/sdk-mock.test.mjs
// 不触碰真实插件存储；ctx 按 references/sdk-api.md 的权限表门禁，未声明的能力调用即抛错。
import { after, afterEach, beforeEach, describe, mock, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

process.env.TZ = "Asia/Singapore";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../../..");
const pluginDir = path.join(repoRoot, "src/features/plugins/builtin/event-calendar");
const mod = await import(pathToFileURL(path.join(pluginDir, "main.js")).href);
const activate = mod.default;
const T = mod.__testing;
const manifest = JSON.parse(readFileSync(path.join(pluginDir, "manifest.json"), "utf8"));
const spec = JSON.parse(readFileSync(path.join(repoRoot, "packages/plugin-sdk/spec/permissions.json"), "utf8"));
const { SDK_VERSION, satisfiesSdkRange } = await import(pathToFileURL(path.join(repoRoot, "packages/plugin-sdk/src/version.ts")).href);

const sgt = (local) => Date.parse(`${local}+08:00`);
const MLH = {
  title: "MLH 项目测试工作坊", date: "2026-12-08", startTime: "09:00", endDate: "2026-12-08", endTime: "11:00",
  timeZone: "Asia/Singapore", remind: "15", note: "", link: "",
};
const settle = async () => {
  for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setImmediate(resolve));
};

function createKv() {
  const map = new Map();
  const log = [];
  return {
    map,
    log,
    scope(id, permissions) {
      const need = () => {
        if (!permissions.includes("storage")) throw new Error(`[plugins] "${id}" used storage without declaring it in permissions`);
      };
      // 值经 JSON 往返，模拟 IPC 序列化；插件拿不到存储内对象的引用。
      return {
        async get(key) { need(); log.push(["get", id, key]); const raw = map.get(`${id}\u0000${key}`); return raw === undefined ? null : JSON.parse(raw); },
        async set(key, value) { need(); log.push(["set", id, key]); map.set(`${id}\u0000${key}`, JSON.stringify(value)); },
        async delete(key) { need(); log.push(["delete", id, key]); map.delete(`${id}\u0000${key}`); },
      };
    },
    read(id, key) {
      const raw = map.get(`${id}\u0000${key}`);
      return raw === undefined ? null : JSON.parse(raw);
    },
  };
}

function createMockCtx({ permissions = manifest.permissions, kv = createKv(), id = manifest.id, isWeb = false } = {}) {
  const used = new Set();
  const regs = { centerTabs: [], sidebar: [], status: [], updateClose: [] };
  const opened = [];
  const disposers = [];
  const gate = (permission) => {
    if (!permissions.includes(permission)) throw new Error(`[plugins] "${id}" used ${permission} without declaring it in permissions`);
    used.add(permission);
  };
  const register = (list, def) => {
    list.push(def);
    let alive = true;
    const dispose = () => {
      if (!alive) return;
      alive = false;
      list.splice(list.indexOf(def), 1);
    };
    disposers.push(dispose);
    return dispose;
  };
  const storage = kv.scope(id, permissions);
  const strict = (name, target) => new Proxy(target, {
    get(obj, prop) {
      if (prop in obj) return obj[prop];
      throw new Error(`unexpected ctx.${name}.${String(prop)}`);
    },
  });
  const ctx = {
    pluginId: id,
    version: manifest.version,
    react: React,
    host: { appVersion: "test", sdkVersion: SDK_VERSION, locale: "zh-CN", isWeb, whenReady: async () => {} },
    storage: {
      get: (key) => { used.add("storage"); return storage.get(key); },
      set: (key, value) => { used.add("storage"); return storage.set(key, value); },
      delete: (key) => { used.add("storage"); return storage.delete(key); },
    },
    ui: strict("ui", {
      registerCenterTab(def) { gate("ui:center-tab"); return register(regs.centerTabs, def); },
      openCenterTab(key) {
        gate("ui:center-tab");
        if (regs.centerTabs.length === 0) throw new Error("opened unregistered center tab");
        opened.push(key ?? null);
      },
      registerUpdateCloseHandler(def) {
        gate("ui:center-tab");
        if (regs.updateClose.length) throw new Error("Duplicate update close handler");
        return register(regs.updateClose, def);
      },
      registerSidebarNav(def) { gate("ui:sidebar-entry"); return register(regs.sidebar, def); },
      registerStatusBarItem(def) { gate("ui:status-bar"); return register(regs.status, def); },
    }),
  };
  for (const ns of ["theme", "i18n", "events", "composer", "workspaces", "sessions", "chat", "tasks", "agent", "bridge", "conversations", "handoff", "images", "memoryExtraction"]) {
    ctx[ns] = strict(ns, {});
  }
  return { ctx, regs, opened, used, kv, disposeRegistrations: () => { for (const d of [...disposers].reverse()) d(); } };
}

function activatePlugin(options) {
  const mocked = createMockCtx(options);
  const cleanup = activate(mocked.ctx);
  return {
    ...mocked,
    unload() {
      if (typeof cleanup === "function") cleanup();
      mocked.disposeRegistrations();
    },
    chip() {
      const html = renderToStaticMarkup(React.createElement(mocked.regs.status[0].component));
      const text = /evcal-chip__text">([^<]*)</.exec(html)?.[1] ?? "";
      const tone = /data-event-calendar-status="([a-z]+)"/.exec(html)?.[1] ?? "";
      return { text, tone, html };
    },
    tab() {
      return renderToStaticMarkup(React.createElement(mocked.regs.centerTabs[0].component));
    },
  };
}

async function startStore(kv, id = manifest.id, options = {}) {
  const store = T.createCalendarStore(kv.scope(id, manifest.permissions), options);
  store.start();
  await settle();
  return store;
}

async function createEvent(store, fields) {
  assert.equal(store.openEditor(null), true);
  store.updateEditor(fields);
  return store.submitEditor();
}

const stored = (kv) => kv.read(manifest.id, T.STORAGE_KEY);

function useClock(startMs) {
  mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: startMs });
}
afterEach(() => mock.timers.reset());

// ---------------------------------------------------------------------------

describe("manifest 与入口文件", () => {
  test("manifest 可安装：字段合法、SDK 区间匹配宿主、权限全部已知且最小", () => {
    assert.match(manifest.id, /^[a-z0-9][a-z0-9-]{1,63}$/);
    assert.match(manifest.version, /^\d+\.\d+\.\d+$/);
    assert.equal(manifest.tier, "js");
    assert.ok(manifest.name.trim());
    assert.equal(satisfiesSdkRange(manifest.sdkVersion, SDK_VERSION), true, `${manifest.sdkVersion} vs host ${SDK_VERSION}`);
    for (const permission of manifest.permissions) assert.ok(spec.knownPermissions.includes(permission), permission);
    assert.deepEqual([...manifest.permissions].sort(), ["network:none", "storage", "ui:center-tab", "ui:sidebar-entry", "ui:status-bar"]);
  });

  test("main.js 自包含：无 import/require/eval，不碰 Tauri、网络或浏览器存储", () => {
    const code = readFileSync(path.join(pluginDir, "main.js"), "utf8");
    assert.doesNotMatch(code, /^\s*import\s/m);
    assert.doesNotMatch(code, /\bimport\s*\(/);
    for (const banned of [/\brequire\s*\(/, /\beval\s*\(/, /new\s+Function\s*\(/, /__TAURI/, /\bfetch\s*\(/, /XMLHttpRequest/, /localStorage/, /sessionStorage/, /indexedDB/, /WebSocket/]) {
      assert.doesNotMatch(code, banned, String(banned));
    }
    assert.match(code, /export default function activate\(ctx\)/);
  });

  test("styles.css 无远程引用，只使用宿主公开的语义 token", () => {
    const css = readFileSync(path.join(pluginDir, "styles.css"), "utf8");
    assert.doesNotMatch(css, /@import|url\(/i);
    const contract = new Set([...readFileSync(path.join(repoRoot, "packages/plugin-ui/src/tokens.ts"), "utf8").matchAll(/"(--[a-z0-9-]+)"/g)].map((m) => m[1]));
    const used = new Set([...css.matchAll(/var\((--[a-z0-9-]+)/g)].map((m) => m[1]));
    assert.ok(used.size > 10);
    assert.deepEqual([...used].filter((token) => !contract.has(token)), []);
  });

  test("每个声明的权限都被实际使用；缺少任一 UI 权限时激活即失败", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const full = activatePlugin();
    await settle();
    assert.deepEqual([...full.used].sort(), ["storage", "ui:center-tab", "ui:sidebar-entry", "ui:status-bar"]);
    full.unload();
    for (const missing of ["ui:center-tab", "ui:sidebar-entry", "ui:status-bar"]) {
      const permissions = manifest.permissions.filter((p) => p !== missing);
      assert.throws(() => activatePlugin({ permissions }), new RegExp(missing));
    }
    const noStorage = activatePlugin({ permissions: manifest.permissions.filter((p) => p !== "storage") });
    await settle();
    assert.equal(noStorage.chip().text, "日历读取失败");
    noStorage.unload();
  });
});

describe("日期与时区", () => {
  after(() => {
    process.env.TZ = "Asia/Singapore";
  });

  test("验收样例：2026-12-08 09:00–11:00 Asia/Singapore = 01:00–03:00 UTC（与本机时区无关）", () => {
    for (const zone of ["Asia/Singapore", "America/New_York", "UTC", "Europe/Berlin"]) {
      process.env.TZ = zone;
      const result = T.validateForm(MLH, sgt("2026-12-07T10:00:00"));
      assert.equal(result.ok, true, zone);
      assert.equal(new Date(result.value.startMs).toISOString(), "2026-12-08T01:00:00.000Z", zone);
      assert.equal(new Date(result.value.endMs).toISOString(), "2026-12-08T03:00:00.000Z", zone);
    }
  });

  test("本地时区表单：本机为 Asia/Singapore 时按本地 09:00 解释", () => {
    process.env.TZ = "Asia/Singapore";
    assert.equal(Intl.DateTimeFormat().resolvedOptions().timeZone, "Asia/Singapore");
    const result = T.validateForm({ ...MLH, timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone }, 0);
    assert.equal(new Date(result.value.startMs).toISOString(), "2026-12-08T01:00:00.000Z");
  });

  test("拒绝无效时间、结束早于开始、无效链接和空标题", () => {
    const now = sgt("2026-12-07T10:00:00");
    const cases = [
      [{ date: "2026-02-30" }, "date", "请选择有效的日期"],
      [{ date: "1969-12-31" }, "date", "日期需在 1970–2100 年之间"],
      [{ date: "" }, "date", "请选择有效的日期"],
      [{ startTime: "25:00" }, "startTime", "请填写有效的开始时间"],
      [{ startTime: "9am" }, "startTime", "请填写有效的开始时间"],
      [{ endTime: "08:59" }, "endTime", "结束时间早于开始时间"],
      [{ endTime: "09:00" }, "endTime", "结束时间必须晚于开始时间"],
      [{ endDate: "2026-12-07", endTime: "11:00" }, "endTime", "结束时间早于开始时间"],
      [{ endTime: "99:00" }, "endTime", "请填写有效的结束时间"],
      [{ endDate: "2026-12-09", endTime: "" }, "endTime", "设置了不同的结束日期时，请填写结束时间"],
      [{ title: "   " }, "title", "请填写标题"],
      [{ title: "x".repeat(121) }, "title", "标题最多 120 个字符"],
      [{ link: "javascript:alert(1)" }, "link", "链接需以 http:// 或 https:// 开头"],
      [{ link: "ftp://example.com" }, "link", "链接需以 http:// 或 https:// 开头"],
      [{ timeZone: "Mars/Olympus" }, "timeZone", "请选择有效的时区"],
    ];
    for (const [patch, field, message] of cases) {
      const result = T.validateForm({ ...MLH, ...patch }, now);
      assert.equal(result.ok, false, JSON.stringify(patch));
      assert.equal(result.errors[field], message, JSON.stringify(patch));
      assert.equal(result.value, null);
    }
    const overnight = T.validateForm({ ...MLH, startTime: "23:00", endDate: "2026-12-09", endTime: "01:00" }, now);
    assert.equal(overnight.ok, true);
    assert.equal(overnight.value.endMs - overnight.value.startMs, 2 * 3600_000);
    const link = T.validateForm({ ...MLH, link: "https://mlh.io/events" }, now);
    assert.equal(link.ok, true);
  });

  test("夏令时：跳过的时间被拒绝，回拨重复的时间取较早一次", () => {
    const gap = T.validateForm({ ...MLH, timeZone: "America/New_York", date: "2026-03-08", startTime: "02:30", endDate: "2026-03-08", endTime: "" }, 0);
    assert.equal(gap.errors.startTime, "该时间在所选时区不存在（夏令时跳变），请调整");
    const overlap = T.zonedWallToUtc({ y: 2026, mo: 11, d: 1, h: 1, mi: 30 }, "America/New_York");
    assert.equal(new Date(overlap).toISOString(), "2026-11-01T05:30:00.000Z");
  });

  test("月历以周一开头共 42 格；跨午夜事件同时出现在两天", () => {
    const cells = T.buildMonthCells(2026, 12);
    assert.equal(cells.length, 42);
    assert.deepEqual([cells[0].y, cells[0].mo, cells[0].d, cells[0].wd], [2026, 11, 30, 1]);
    const ev = { id: "x", startMs: sgt("2026-12-08T23:00:00"), endMs: sgt("2026-12-09T01:00:00") };
    const day8 = cells.find((c) => c.mo === 12 && c.d === 8);
    const day9 = cells.find((c) => c.mo === 12 && c.d === 9);
    const day10 = cells.find((c) => c.mo === 12 && c.d === 10);
    assert.equal(T.eventsBetween([ev], day8.start, day8.end).length, 1);
    assert.equal(T.eventsBetween([ev], day9.start, day9.end).length, 1);
    assert.equal(T.eventsBetween([ev], day10.start, day10.end).length, 0);
  });

  test("倒计时文案：一小时内到秒，超过一小时到分钟", () => {
    assert.equal(T.formatDuration(26 * 3600_000 + 59 * 60_000, "second"), "1 天 2 小时");
    assert.equal(T.formatDuration(3600_000 + 30 * 60_000 + 59_000, "second"), "1 小时 30 分");
    assert.equal(T.formatDuration(14 * 60_000 + 5_000, "second"), "14 分 05 秒");
    assert.equal(T.formatDuration(14 * 60_000 + 5_000), "14 分钟");
    assert.equal(T.formatDuration(30_000), "不到 1 分钟");
    // 定时器对齐：等待 wait-1 毫秒时文案不变，恰好等待 wait 毫秒时文案已变化，
    // 即不会漏掉跨单位（天→小时→分→秒）的变化，也不会逐帧轮询。
    for (const diff of [3600_500, 3600_000, 86_400_000, 86_400_001, 59_999, 61_000, 25 * 3600_000 + 1, 1_000]) {
      const wait = T.msUntilLabelChange(diff, 0, "second");
      assert.ok(wait >= 1 && wait <= 3600_000, `wait ${wait} for ${diff}`);
      const before = T.formatDuration(diff, "second");
      assert.equal(T.formatDuration(diff - (wait - 1), "second"), before, `stable before change (${diff})`);
      if (diff - wait > 0) assert.notEqual(T.formatDuration(diff - wait, "second"), before, `changed exactly at wait (${diff})`);
    }
  });
});

describe("增改删与持久化（隔离存储）", () => {
  test("新建写入绝对 UTC 时间；编辑保持同一 id；删除留下删除标记", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const store = await startStore(kv);
    assert.equal(await createEvent(store, MLH), true);
    await settle();
    let data = stored(kv);
    assert.equal(data.schema, 1);
    assert.equal(data.events.length, 1);
    const [ev] = data.events;
    assert.deepEqual(
      { title: ev.title, start: ev.start, end: ev.end, timeZone: ev.timeZone, remindMinutes: ev.remindMinutes },
      { title: "MLH 项目测试工作坊", start: "2026-12-08T01:00:00.000Z", end: "2026-12-08T03:00:00.000Z", timeZone: "Asia/Singapore", remindMinutes: 15 },
    );
    assert.equal(store.getView().ui.editor, null);
    assert.equal(store.getView().ui.focusId, ev.id, "保存后定位到该事件");

    assert.equal(store.openEditor(ev.id), true);
    assert.equal(store.getView().ui.editor.fields.startTime, "09:00", "编辑表单按事件时区回显");
    store.updateEditor({ title: "MLH 项目测试工作坊（改）", note: "带电脑", link: "https://mlh.io" });
    assert.equal(await store.submitEditor(), true);
    data = stored(kv);
    assert.equal(data.events.length, 1);
    assert.equal(data.events[0].id, ev.id);
    assert.equal(data.events[0].title, "MLH 项目测试工作坊（改）");
    assert.equal(data.events[0].link, "https://mlh.io");
    assert.ok(data.events[0].updatedAt > ev.updatedAt);

    await store.deleteEvent(ev.id);
    data = stored(kv);
    assert.equal(data.events.length, 0);
    assert.ok(Number.isFinite(data.tombstones[ev.id]));
    store.dispose();
  });

  test("校验失败（结束早于开始）不写存储，表单保留并显示错误", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const store = await startStore(kv);
    const writesBefore = kv.log.filter((entry) => entry[0] === "set").length;
    assert.equal(await createEvent(store, { ...MLH, endTime: "08:00" }), false);
    const editor = store.getView().ui.editor;
    assert.ok(editor, "表单仍打开");
    assert.equal(editor.submitted, true);
    assert.equal(kv.log.filter((entry) => entry[0] === "set").length, writesBefore);
    assert.equal(stored(kv), null);
    store.cancelEditor();
    assert.equal(store.getView().ui.editor, null);
    store.dispose();
  });

  test("不同插件 id 的存储互不可见", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const store = await startStore(kv);
    await createEvent(store, MLH);
    assert.equal(kv.read("other-plugin", T.STORAGE_KEY), null);
    const other = await startStore(kv, "other-plugin");
    assert.equal(other.getView().data.events.length, 0);
    store.dispose();
    other.dispose();
  });
});

describe("提醒与倒计时（受控时钟）", () => {
  test("状态栏：倒计时 → 提前 15 分钟到期 → 确认 → 进行中 → 结束；页签从未打开", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const seed = await startStore(kv);
    await createEvent(seed, MLH);
    seed.dispose();

    const plugin = activatePlugin({ kv });
    await settle();
    assert.equal(plugin.opened.length, 0, "页签未打开");
    assert.equal(plugin.chip().text, "MLH 项目测试工作坊 · 23 小时后");

    mock.timers.tick(sgt("2026-12-08T08:30:00") - Date.now());
    await settle();
    assert.equal(plugin.chip().text, "MLH 项目测试工作坊 · 30 分 00 秒后");
    mock.timers.tick(1_000);
    await settle();
    assert.equal(plugin.chip().text, "MLH 项目测试工作坊 · 29 分 59 秒后");

    mock.timers.tick(sgt("2026-12-08T08:45:00") - Date.now());
    await settle();
    let chip = plugin.chip();
    assert.equal(chip.tone, "alert");
    assert.equal(chip.text, "MLH 项目测试工作坊 · 15 分 00 秒后开始");
    assert.match(chip.html, /evcal-chip--pulse/, "首次到期时闪烁");
    const key = Object.keys(stored(kv).shown)[0];
    assert.ok(key, "首次提示已持久化");

    mock.timers.tick(5_000);
    await settle();
    assert.doesNotMatch(plugin.chip().html, /evcal-chip--pulse/, "闪烁只持续数秒");

    // 点击状态栏：打开页签并定位事件。
    const html = renderToStaticMarkup(React.createElement(plugin.regs.status[0].component));
    assert.match(html, /aria-label="确认提醒：/);
    plugin.regs.sidebar[0].onOpen();
    assert.equal(plugin.opened.length, 1);
    assert.match(plugin.tab(), /到期提醒（1）/);

    // 确认提醒（与状态栏 ✓ 按钮相同的入口）。
    plugin.unload();
    const again = activatePlugin({ kv });
    await settle();
    assert.equal(again.chip().tone, "alert", "未确认的提醒在重载后保持待确认");
    assert.doesNotMatch(again.chip().html, /evcal-chip--pulse/, "重载后不重复闪烁");
    again.unload();

    const store = await startStore(kv);
    await store.acknowledge(store.getView().agenda.due[0].key);
    assert.ok(stored(kv).acks[key]);
    store.dispose();

    const reloaded = activatePlugin({ kv });
    await settle();
    chip = reloaded.chip();
    assert.equal(chip.tone, "normal", "已确认的提醒重载后不再出现");
    assert.equal(chip.text, "MLH 项目测试工作坊 · 14 分 55 秒后");

    mock.timers.tick(sgt("2026-12-08T09:30:00") - Date.now());
    await settle();
    assert.equal(reloaded.chip().text, "进行中 · MLH 项目测试工作坊 · 剩余 1 小时 30 分");
    mock.timers.tick(sgt("2026-12-08T11:00:00") - Date.now());
    await settle();
    assert.equal(reloaded.chip().text, "暂无安排");
    reloaded.unload();
  });

  test("应用关闭期间错过的提醒：结束后 12 小时内补显示一次，超过后不再显示", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const seed = await startStore(kv);
    await createEvent(seed, MLH);
    seed.dispose();

    mock.timers.setTime(sgt("2026-12-08T13:00:00"));
    const late = activatePlugin({ kv });
    await settle();
    let chip = late.chip();
    assert.equal(chip.tone, "alert");
    assert.equal(chip.text, "MLH 项目测试工作坊 · 已结束 · 错过提醒");
    assert.match(chip.html, /evcal-chip--pulse/);
    late.unload();

    mock.timers.setTime(sgt("2026-12-08T23:00:01"));
    const expired = activatePlugin({ kv });
    await settle();
    chip = expired.chip();
    assert.equal(chip.tone, "muted");
    assert.equal(chip.text, "暂无安排");
    expired.unload();
  });

  test("只改标题不重复提醒；改开始时间重新安排；保存时提醒时间已过则不补发", async () => {
    useClock(sgt("2026-12-08T08:50:00"));
    const kv = createKv();
    const store = await startStore(kv);
    await createEvent(store, MLH);
    assert.equal(store.getView().agenda.due.length, 0, "保存时提醒时间（08:45）已过：不补发");
    const id = stored(kv).events[0].id;

    store.openEditor(id);
    store.updateEditor({ title: "MLH 工作坊" });
    await store.submitEditor();
    assert.equal(store.getView().agenda.due.length, 0, "只改标题：提醒键不变");

    store.openEditor(id);
    store.updateEditor({ startTime: "10:00", endTime: "12:00" });
    await store.submitEditor();
    const data = stored(kv);
    assert.equal(data.events[0].start, "2026-12-08T02:00:00.000Z");
    assert.deepEqual(Object.keys(data.acks), [], "旧提醒键的确认已清理");
    mock.timers.tick(sgt("2026-12-08T09:45:00") - Date.now());
    await settle();
    assert.equal(store.getView().agenda.due.length, 1, "新的提醒时间（09:45）到期");
    store.dispose();
  });

  test("系统时钟跳变（休眠/改时间）后 30 秒内按真实时钟重算", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const seed = await startStore(kv);
    await createEvent(seed, MLH);
    seed.dispose();
    const plugin = activatePlugin({ kv });
    await settle();
    assert.equal(plugin.chip().tone, "normal");
    mock.timers.setTime(sgt("2026-12-08T08:50:00"));
    mock.timers.tick(30_100);
    await settle();
    assert.equal(plugin.chip().tone, "alert");
    plugin.unload();
  });
});

describe("多窗口与重载交错", () => {
  test("两个实例交替写入不互相覆盖；删除不会被复活；确认会同步", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    // 关闭变更广播：这里专门覆盖没有同源信号时的周期重读兜底（广播路径见「多实例协调」）。
    const a = await startStore(kv, manifest.id, { broadcast: false });
    const b = await startStore(kv, manifest.id, { broadcast: false });
    await createEvent(a, MLH);
    await createEvent(b, { ...MLH, title: "复盘会", date: "2026-12-09", endDate: "2026-12-09", startTime: "14:00", endTime: "15:00" });
    assert.deepEqual(stored(kv).events.map((ev) => ev.title).sort(), ["MLH 项目测试工作坊", "复盘会"]);

    const mlhId = stored(kv).events.find((ev) => ev.title === "MLH 项目测试工作坊").id;
    await b.sync();
    await b.deleteEvent(mlhId);
    // a 的内存里仍有该事件；a 的下一次写入不能把它写回来。
    await createEvent(a, { ...MLH, title: "第三件事", date: "2026-12-10", endDate: "2026-12-10" });
    assert.deepEqual(stored(kv).events.map((ev) => ev.title).sort(), ["复盘会", "第三件事"]);
    await a.sync();
    assert.equal(a.getView().data.events.some((ev) => ev.id === mlhId), false);

    mock.timers.tick(sgt("2026-12-09T13:45:00") - Date.now());
    await settle();
    assert.equal(a.getView().agenda.due.length, 1);
    await b.sync();
    await b.acknowledge(b.getView().agenda.due[0].key);
    mock.timers.tick(60_000);
    await settle();
    assert.equal(a.getView().agenda.due.length, 0, "无广播时，周期同步后另一实例的确认生效");
    a.dispose();
    b.dispose();
  });

  test("存储里出现无法识别的数据时只读，不覆盖", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    await kv.scope(manifest.id, manifest.permissions).set(T.STORAGE_KEY, { schema: 2, events: [] });
    const store = await startStore(kv);
    assert.match(store.getView().meta.readOnly, /更新版本/);
    assert.equal(await createEvent(store, MLH), false);
    assert.deepEqual(stored(kv), { schema: 2, events: [] });
    store.dispose();
  });

  test("单条无法识别的事件原样保留，写入时不丢弃", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const odd = { id: "future", title: "新版本字段", start: "not-a-date" };
    await kv.scope(manifest.id, manifest.permissions).set(T.STORAGE_KEY, { schema: 1, events: [odd] });
    const store = await startStore(kv);
    assert.equal(store.getView().meta.foreignCount, 1);
    await createEvent(store, MLH);
    assert.deepEqual(stored(kv).events.find((ev) => ev.id === "future"), odd);
    store.dispose();
  });
});

describe("多实例协调（同一后端上的两个 createCalendarStore）", () => {
  const REVIEW = { ...MLH, title: "复盘会", date: "2026-12-09", endDate: "2026-12-09", startTime: "14:00", endTime: "15:00" };
  const titles = (state) => (state?.events ?? []).map((ev) => ev.title).sort();

  /**
   * 受控后端：开启闸门后，每次读取 calendar 在「发出时」取快照，然后挂起直到测试放行。
   * 这样无互斥的实现会出现「两次读取都在任一次写入之前完成」的交错；有互斥的实现第二次读取根本发不出来。
   */
  function createRaceBackend() {
    const kv = createKv();
    const base = kv.scope(manifest.id, manifest.permissions);
    const held = [];
    const trace = [];
    let gated = false;
    return {
      kv, held, trace,
      gate(on) { gated = on; },
      storageFor: (who) => ({
        async get(key) {
          const value = await base.get(key);
          if (gated && key === T.STORAGE_KEY) {
            trace.push(`get:${who}`);
            await new Promise((resolve) => held.push(resolve));
          }
          return value;
        },
        async set(key, value) {
          await base.set(key, value);
          if (gated && key === T.STORAGE_KEY) trace.push(`set:${who}`);
        },
        delete: (key) => base.delete(key),
      }),
    };
  }

  async function raceTwoSaves(storeOptions) {
    useClock(sgt("2026-12-07T10:00:00"));
    const backend = createRaceBackend();
    const options = { broadcast: false, ...storeOptions };
    const a = T.createCalendarStore(backend.storageFor("A"), options);
    const b = T.createCalendarStore(backend.storageFor("B"), options);
    a.start();
    b.start();
    await settle();
    assert.equal(a.getView().meta.phase, "ready");
    assert.equal(b.getView().meta.phase, "ready");
    backend.gate(true);
    a.openEditor(null);
    a.updateEditor(MLH);
    b.openEditor(null);
    b.updateEditor(REVIEW);
    const results = {};
    const done = Promise.all([
      a.submitEditor().then((ok) => { results.A = ok; }),
      b.submitEditor().then((ok) => { results.B = ok; }),
    ]);
    // 每轮先让异步链跑完，再放行一个已挂起的读取。不要求两边同时等待或同时拿锁，有界循环保证不挂死。
    let maxHeld = 0;
    for (let round = 0; round < 50 && Object.keys(results).length < 2; round += 1) {
      await settle();
      maxHeld = Math.max(maxHeld, backend.held.length);
      backend.held.shift()?.();
    }
    await done;
    backend.gate(false);
    const reloaded = await startStore(backend.kv, manifest.id, { broadcast: false });
    const outcome = {
      results, maxHeld, trace: [...backend.trace],
      persisted: titles(stored(backend.kv)),
      reloaded: titles(reloaded.getView().data),
      lock: a.coordination().lock,
    };
    for (const store of [a, b, reloaded]) store.dispose();
    return outcome;
  }

  test("对照（复现原问题）：没有互斥时两次读取拿到同一快照，两次保存都返回成功但只剩后写的一条", async () => {
    const noExclusion = { request: (_name, _options, callback) => Promise.resolve().then(() => callback()) };
    const outcome = await raceTwoSaves({ locks: noExclusion, name: "evcal-test:race-control" });
    assert.deepEqual(outcome.results, { A: true, B: true });
    assert.equal(outcome.maxHeld, 2, "两次读取同时挂起 = 都在任一次写入之前完成");
    assert.deepEqual(outcome.persisted, ["复盘会"], "先写的 MLH 被覆盖");
    assert.deepEqual(outcome.reloaded, ["复盘会"]);
  });

  test("Web Locks（navigator.locks）：读-合并-写整段互斥，两条都持久化，重载仍在", { skip: !globalThis.navigator?.locks && "当前 Node 没有 navigator.locks" }, async () => {
    const outcome = await raceTwoSaves({ name: "evcal-test:race-web-locks" });
    assert.equal(outcome.lock, "web-locks");
    assert.deepEqual(outcome.results, { A: true, B: true });
    assert.equal(outcome.maxHeld, 1, "第二个实例在第一个写完前不发出读取");
    assert.deepEqual(outcome.trace, ["get:A", "set:A", "get:B", "set:B"]);
    assert.deepEqual(outcome.persisted, ["MLH 项目测试工作坊", "复盘会"]);
    assert.deepEqual(outcome.reloaded, ["MLH 项目测试工作坊", "复盘会"]);
  });

  test("没有 Web Locks 时退回模块内队列：同一 JS 环境里的两个实例同样串行", async () => {
    const outcome = await raceTwoSaves({ locks: null, name: "evcal-test:race-module-queue" });
    assert.equal(outcome.lock, "module-queue");
    assert.deepEqual(outcome.results, { A: true, B: true });
    assert.equal(outcome.maxHeld, 1);
    assert.deepEqual(outcome.trace, ["get:A", "set:A", "get:B", "set:B"]);
    assert.deepEqual(outcome.persisted, ["MLH 项目测试工作坊", "复盘会"]);
    assert.deepEqual(outcome.reloaded, ["MLH 项目测试工作坊", "复盘会"]);
  });

  test("同一提醒两实例同时到期：只有成功领取的一个闪烁/播报；重载不重复；任一确认后两边经广播消除", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const options = { name: "evcal-test:claim" };
    const a = await startStore(kv, manifest.id, options);
    const b = await startStore(kv, manifest.id, options);
    assert.equal(b.coordination().broadcast, true);
    await createEvent(a, MLH);
    await settle();
    assert.deepEqual(titles(b.getView().data), ["MLH 项目测试工作坊"], "变更广播后另一实例重读到新事件");

    mock.timers.tick(sgt("2026-12-08T08:45:00") - Date.now());
    await settle();
    const both = [a.getStatus(), b.getStatus()];
    assert.deepEqual(both.map((s) => s.tone), ["alert", "alert"], "两边都显示同一待确认提醒");
    assert.equal(both.filter((s) => s.pulse).length, 1, "只有一个实例闪烁");
    assert.equal(both.filter((s) => s.announce).length, 1, "只有一个实例播报");
    assert.equal(Object.keys(stored(kv).shown).length, 1, "共享存储里只领取一次");
    const [claimer, other] = both[0].pulse ? [a, b] : [b, a];

    claimer.dispose();
    const reopened = await startStore(kv, manifest.id, options);
    mock.timers.tick(1000);
    await settle();
    assert.equal(reopened.getStatus().tone, "alert", "重载后提醒仍待确认");
    assert.equal(reopened.getStatus().pulse, false, "重载后不再闪烁");
    assert.equal(reopened.getStatus().announce, "");
    assert.equal(other.getStatus().pulse, false);

    await other.acknowledge(other.getView().agenda.due[0].key);
    await settle();
    assert.equal(other.getView().agenda.due.length, 0);
    assert.equal(reopened.getView().agenda.due.length, 0, "另一实例经变更广播重读后提醒消除");
    other.dispose();
    reopened.dispose();
  });

  test("领取或确认写入失败不吞提醒：不闪烁、不改本地状态，恢复后重试只领取一次", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const warn = mock.method(console, "warn", () => {});
    const kv = createKv();
    const base = kv.scope(manifest.id, manifest.permissions);
    let failSets = false;
    const flaky = {
      get: (key) => base.get(key),
      async set(key, value) {
        if (failSets && key === T.STORAGE_KEY) throw new Error("磁盘已满");
        return base.set(key, value);
      },
      delete: (key) => base.delete(key),
    };
    const store = T.createCalendarStore(flaky, { name: "evcal-test:flaky" });
    store.start();
    await settle();
    await createEvent(store, MLH);

    failSets = true;
    mock.timers.tick(sgt("2026-12-08T08:45:00") - Date.now());
    await settle();
    let status = store.getStatus();
    assert.equal(status.tone, "alert", "提醒照常显示");
    assert.equal(status.pulse, false, "领取未持久化，不主动提示");
    assert.equal(status.announce, "");
    assert.deepEqual(Object.keys(stored(kv).shown), []);
    assert.equal(store.getView().meta.writeError, null, "后台领取失败不弹保存错误条");
    assert.ok(warn.mock.calls.some((call) => String(call.arguments[0]).includes("claim failed")));

    await assert.rejects(store.acknowledge(status.reminderKey), /磁盘已满/);
    assert.equal(store.getView().agenda.due.length, 1, "确认写入失败，提醒仍在");

    failSets = false;
    mock.timers.tick(T.CLAIM_RETRY_MS);
    await settle();
    status = store.getStatus();
    assert.equal(status.pulse, true, "恢复后重试领取并提示一次");
    assert.equal(status.announce, "事件提醒：MLH 项目测试工作坊");
    assert.equal(Object.keys(stored(kv).shown).length, 1);
    mock.timers.tick(5000);
    await settle();
    assert.equal(store.getStatus().pulse, false);
    store.dispose();

    const reopened = await startStore(kv, manifest.id, { name: "evcal-test:flaky" });
    mock.timers.tick(1000);
    await settle();
    assert.equal(reopened.getStatus().tone, "alert");
    assert.equal(reopened.getStatus().pulse, false, "已领取的提醒重载后不再闪烁");
    reopened.dispose();
  });
});

describe("提醒领取与页面可见性（等锁期间转后台）", () => {
  const LOCK = "evcal-test:visibility";

  /** 受控 LockManager：同名请求严格 FIFO 互斥；测试自己可以先占住锁，模拟其它实例正在写。 */
  function createManualLocks() {
    const tails = new Map();
    return {
      request(name, _options, callback) {
        const run = (tails.get(name) ?? Promise.resolve()).then(() => callback());
        tails.set(name, run.then(() => {}, () => {}));
        return run;
      },
      hold(name) {
        let release;
        const held = new Promise((resolve) => { release = resolve; });
        void this.request(name, {}, () => held);
        return () => release();
      },
    };
  }

  /** 可切换可见性的假 document（核心只用 visibilityState 与 visibilitychange）。 */
  function installDocument() {
    const doc = new EventTarget();
    let state = "visible";
    Object.defineProperty(doc, "visibilityState", { get: () => state });
    globalThis.document = doc;
    return {
      set(next) {
        state = next;
        doc.dispatchEvent(new Event("visibilitychange"));
      },
      restore() { delete globalThis.document; },
    };
  }

  const calendarSets = (kv) => kv.log.filter(([op, , key]) => op === "set" && key === T.STORAGE_KEY).length;

  async function dueWhileLockHeld(kv, locks, page) {
    useClock(sgt("2026-12-07T10:00:00"));
    const store = T.createCalendarStore(kv.scope(manifest.id, manifest.permissions), { name: LOCK, locks, broadcast: false });
    store.start();
    await settle();
    await createEvent(store, MLH);
    const release = locks.hold(LOCK);
    mock.timers.tick(sgt("2026-12-08T08:45:00") - Date.now());
    await settle();
    const status = store.getStatus();
    assert.equal(status.tone, "alert", "到期提醒立即显示");
    assert.equal(status.pulse, false, "领取还在等锁，尚未提示");
    assert.deepEqual(Object.keys(stored(kv).shown), []);
    assert.equal(page.isVisible?.() ?? true, true);
    return { store, release, key: status.reminderKey };
  }

  test("可见时等锁 → 转后台 → 拿到锁：不写 shown、不闪烁；回前台后只提示一次；确认后重载不再出现", async () => {
    const page = installDocument();
    try {
      const kv = createKv();
      const locks = createManualLocks();
      const { store, release, key } = await dueWhileLockHeld(kv, locks, page);
      const setsBefore = calendarSets(kv);

      page.set("hidden");
      release();
      await settle();
      assert.equal(calendarSets(kv), setsBefore, "后台拿到锁后不写入领取记录");
      assert.deepEqual(Object.keys(stored(kv).shown), []);
      let status = store.getStatus();
      assert.equal(status.tone, "alert", "提醒仍待确认");
      assert.equal(status.pulse, false, "后台不闪烁");
      assert.equal(status.announce, "", "后台不播报");

      mock.timers.tick(T.CLAIM_RETRY_MS + 5000);
      await settle();
      assert.deepEqual(Object.keys(stored(kv).shown), [], "后台期间的计时重算也不领取");

      page.set("visible");
      await settle();
      status = store.getStatus();
      assert.equal(status.pulse, true, "回前台后首次主动提示");
      assert.equal(status.announce, "事件提醒：MLH 项目测试工作坊");
      assert.deepEqual(Object.keys(stored(kv).shown), [key]);

      mock.timers.tick(5000);
      await settle();
      page.set("hidden");
      page.set("visible");
      await settle();
      assert.equal(store.getStatus().pulse, false, "已领取后再切前后台不重复提示");
      assert.equal(calendarSets(kv), setsBefore + 1, "整个过程只写一次领取");

      await store.acknowledge(key);
      await settle();
      assert.equal(store.getView().agenda.due.length, 0);
      store.dispose();
      const reopened = await startStore(kv, manifest.id, { name: LOCK, locks, broadcast: false });
      mock.timers.tick(1000);
      await settle();
      assert.equal(reopened.getStatus().tone, "normal", "已确认的提醒重载后不再出现");
      assert.equal(reopened.getView().agenda.due.length, 0);
      reopened.dispose();
    } finally {
      page.restore();
    }
  });

  test("等锁期间提醒已被其它实例确认：拿到锁后不领取、不提示，提醒随之消除", async () => {
    const page = installDocument();
    try {
      const kv = createKv();
      const locks = createManualLocks();
      const { store, release, key } = await dueWhileLockHeld(kv, locks, page);
      // 持锁的「其它实例」在锁内写入确认，然后释放。
      const other = kv.scope(manifest.id, manifest.permissions);
      const state = await other.get(T.STORAGE_KEY);
      await other.set(T.STORAGE_KEY, { ...state, acks: { ...state.acks, [key]: Date.now() } });
      release();
      await settle();
      const status = store.getStatus();
      assert.equal(status.pulse, false);
      assert.equal(status.announce, "");
      assert.deepEqual(Object.keys(stored(kv).shown), [], "已确认的提醒不再领取");
      assert.equal(store.getView().agenda.due.length, 0, "锁内重读合并了确认");
      store.dispose();
    } finally {
      page.restore();
    }
  });
});

describe("生命周期", () => {
  test("Web 远程前端（ctx.host.isWeb）：不注册入口、不启动计时器、不读写存储", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const plugin = activatePlugin({ kv, isWeb: true });
    await settle();
    mock.timers.tick(2 * 24 * 3600_000);
    await settle();
    assert.deepEqual(plugin.regs, { centerTabs: [], sidebar: [], status: [], updateClose: [] });
    assert.deepEqual(kv.log, [], "没有任何存储访问");
    assert.deepEqual([...plugin.used], []);
    plugin.unload();
  });

  test("注册中央页签、侧栏入口、状态栏与更新收尾；侧栏打开页签", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const plugin = activatePlugin();
    assert.equal(plugin.chip().text, "日历加载中…");
    await settle();
    assert.equal(plugin.regs.centerTabs.length, 1);
    assert.equal(plugin.regs.centerTabs[0].title(), "事件日历");
    assert.equal(plugin.regs.sidebar[0].label(), "事件日历");
    assert.equal(plugin.regs.updateClose.length, 1);
    assert.equal(plugin.chip().text, "暂无安排");
    plugin.regs.sidebar[0].onOpen();
    assert.deepEqual(plugin.opened, [null]);
    const tab = plugin.tab();
    assert.match(tab, /本地时区：Asia\/Singapore（UTC\+08:00）/);
    assert.match(tab, /2026 年 12 月/);
    plugin.unload();
  });

  test("更新前冻结并保存未提交表单；取消后解冻；重新激活恢复草稿", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const store = await startStore(kv);
    store.openEditor(null);
    store.updateEditor({ title: "未保存的安排" });
    const controller = new AbortController();
    await store.prepareForUpdate(controller.signal);
    assert.equal(store.getView().meta.frozen, true);
    assert.equal(await store.submitEditor(), false, "冻结期间不接受新的写入");
    assert.equal(kv.read(manifest.id, T.DRAFT_KEY).fields.title, "未保存的安排");
    store.resumeAfterUpdate();
    store.resumeAfterUpdate();
    assert.equal(store.getView().meta.frozen, false, "resume 幂等");
    store.dispose();

    const next = await startStore(kv);
    const editor = next.getView().ui.editor;
    assert.equal(editor.restored, true);
    assert.equal(editor.fields.title, "未保存的安排");
    assert.equal(kv.read(manifest.id, T.DRAFT_KEY), null, "恢复后删除草稿");
    // 恢复的草稿再次遇到更新仍会被保存。
    await next.prepareForUpdate(new AbortController().signal);
    assert.equal(kv.read(manifest.id, T.DRAFT_KEY).fields.title, "未保存的安排");
    next.resumeAfterUpdate();
    next.cancelEditor();
    await next.flush();
    assert.equal(kv.read(manifest.id, T.DRAFT_KEY), null, "取消编辑后清除草稿");
    next.dispose();
  });

  test("已中止的更新收尾会拒绝且不保存草稿", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const store = await startStore(kv);
    store.openEditor(null);
    store.updateEditor({ title: "x" });
    const controller = new AbortController();
    controller.abort(new Error("cancelled"));
    await assert.rejects(store.prepareForUpdate(controller.signal), /cancelled/);
    assert.equal(kv.read(manifest.id, T.DRAFT_KEY), null);
    store.dispose();
  });

  test("卸载后清理计时器与监听，之后不再访问存储", async () => {
    useClock(sgt("2026-12-07T10:00:00"));
    const kv = createKv();
    const store = await startStore(kv);
    await createEvent(store, MLH);
    let notified = 0;
    store.subscribe(() => { notified += 1; });
    assert.deepEqual(store.pendingTimers(), { tick: true, sync: true, channel: true });
    store.dispose();
    assert.deepEqual(store.pendingTimers(), { tick: false, sync: false, channel: false }, "计时器与变更频道都已释放");
    const reads = kv.log.length;
    notified = 0;
    mock.timers.tick(2 * 24 * 3600_000);
    await settle();
    assert.equal(kv.log.length, reads, "卸载后没有存储访问");
    assert.equal(notified, 0, "卸载后不再通知订阅者");
  });
});
