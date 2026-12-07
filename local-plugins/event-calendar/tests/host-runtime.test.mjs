// 层 B：宿主运行时集成验证（vitest + jsdom）。
// 按桌面内置方式加载：真实的 loadPlugin / createPluginContext（内置 manifest 校验、权限门禁、注册表、
// ctx.theme.injectCss 样式注入）、PluginBoundary、中央页签 store 与 update-close 维护流程；
// 只把原生 IPC（KV 存储）换成内存实现，并把 transport 的 isWeb 固定为桌面（jsdom 没有 __TAURI_INTERNALS__）。
// 这不是 Tauri/WebView2 中的真实宿主验证。
// 运行（仓库根目录）：pnpm exec vitest run --config local-plugins/event-calendar/tests/vitest.config.mjs
import { act, createElement as h } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { centerTabRegistry, sidebarNavRegistry, statusBarRegistry, useRegistry } from "@ccgui/plugin-sdk";
import { getPluginState, loadPlugin, reloadPlugin, unloadPlugin } from "@/features/plugins/runtime/loader";
import { usePluginTabsStore } from "@/features/plugins/runtime/center-tabs";
import { preparePluginForMaintenance } from "@/features/plugins/runtime/update-close";
import { PluginBoundary } from "@/features/plugins/boundary/PluginBoundary";
import { EVENT_CALENDAR_MANIFEST, eventCalendarBuiltin } from "@/features/plugins/builtin/event-calendar";

vi.mock("@/lib/transport", async (importOriginal) => ({ ...(await importOriginal()), isWeb: false }));

process.env.TZ = "Asia/Singapore";
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const ID = "event-calendar";
const TAB_ID = `plugin:${ID}`;
const sgt = (local) => Date.parse(`${local}+08:00`);

function createBackend() {
  const kv = new Map();
  const quarantined = [];
  const backend = {
    kv,
    quarantined,
    list: async () => [],
    // 内置插件不读安装目录：任何文件读取都说明走错了加载路径。
    readFile: async (_id, name) => {
      throw new Error(`builtin must not read plugin files (${name})`);
    },
    quarantine: async (id, error) => { quarantined.push([id, error]); },
    setEnabled: async () => {},
    appVersion: async () => "1.0.3",
    get: async (id, key) => (kv.has(`${id}\u0000${key}`) ? JSON.parse(kv.get(`${id}\u0000${key}`)) : null),
    set: async (id, key, value) => { kv.set(`${id}\u0000${key}`, JSON.stringify(value)); },
    delete: async (id, key) => { kv.delete(`${id}\u0000${key}`); },
    bridgeInvoke: async (command) => { throw new Error(`unexpected bridge command ${command}`); },
    read: (key) => (kv.has(`${ID}\u0000${key}`) ? JSON.parse(kv.get(`${ID}\u0000${key}`)) : null),
  };
  return backend;
}

/** 去掉某个权限的内置变体，用于验证真实权限门禁。 */
function builtinWithout(permission) {
  const permissions = EVENT_CALENDAR_MANIFEST.permissions.filter((p) => p !== permission);
  return {
    ...eventCalendarBuiltin,
    info: { ...eventCalendarBuiltin.info, permissions },
    manifest: { ...EVENT_CALENDAR_MANIFEST, permissions },
  };
}

const settle = async () => {
  for (let i = 0; i < 25; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setImmediate(resolve));
    });
  }
};

async function load(backend, plugin = eventCalendarBuiltin) {
  await loadPlugin(plugin, backend);
  await settle();
}

function StatusBarHarness() {
  const items = useRegistry(statusBarRegistry);
  return h("div", { "data-testid": "status-bar" }, ...items.map((def) => h(PluginBoundary, { key: def.id, pluginId: ID }, h(def.component))));
}

function CenterHarness() {
  const tabs = usePluginTabsStore((s) => s.tabs);
  const defs = useRegistry(centerTabRegistry);
  return h("div", { "data-testid": "center" }, ...tabs.map((tabId) => {
    const def = defs.find((d) => d.id === tabId);
    return def ? h(PluginBoundary, { key: tabId, pluginId: ID }, h(def.component)) : null;
  }));
}

let root;
let container;
async function mount() {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root.render(h("div", null, h(StatusBarHarness), h(CenterHarness)));
  });
}

const $ = (selector) => container.querySelector(selector);
const $$ = (selector) => [...container.querySelectorAll(selector)];
const chipText = () => $(".evcal-chip__text")?.textContent ?? "";
const chipTone = () => $("[data-event-calendar-status]")?.getAttribute("data-event-calendar-status") ?? "";
const center = () => $('[data-testid="center"]');
const buttonByText = (text, scope = container) => [...scope.querySelectorAll("button")].find((b) => b.textContent.trim() === text);

async function click(el) {
  expect(el, "element to click").toBeTruthy();
  await act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
  await settle();
}

async function type(el, value) {
  expect(el, "field").toBeTruthy();
  const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : el.tagName === "SELECT" ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
  await act(async () => {
    Object.getOwnPropertyDescriptor(proto, "value").set.call(el, value);
    el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  });
}

async function advanceTo(ms) {
  await act(async () => {
    vi.advanceTimersByTime(ms - Date.now());
  });
  await settle();
}

async function fillMlh() {
  await type($("#evcal-title"), "MLH 项目测试工作坊");
  await type($("#evcal-date"), "2026-12-08");
  await type($("#evcal-startTime"), "09:00");
  await type($("#evcal-endTime"), "11:00");
  await type($("#evcal-remind"), "15");
}

beforeEach(() => {
  vi.useFakeTimers({ now: sgt("2026-12-07T10:00:00"), toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  usePluginTabsStore.setState({ tabs: [], activeId: null });
});

afterEach(async () => {
  if (root) {
    await act(async () => root.unmount());
    root = undefined;
  }
  container?.remove();
  unloadPlugin(ID);
  vi.useRealTimers();
});

describe("事件日历 · 宿主运行时集成", () => {
  it("真实加载器（内置）：manifest 通过校验，入口注册到宿主注册表，样式经 theme.injectCss 注入插件层；卸载全部回收", async () => {
    const baselineTimers = vi.getTimerCount();
    const backend = createBackend();
    await load(backend);
    expect(getPluginState(ID)).toBe("active");
    expect(backend.quarantined).toEqual([]);
    expect(statusBarRegistry.get(TAB_ID)).toBeTruthy();
    expect(centerTabRegistry.get(TAB_ID)).toBeTruthy();
    expect(sidebarNavRegistry.get(TAB_ID)).toBeTruthy();
    expect(sidebarNavRegistry.get(TAB_ID).label()).toBe("事件日历");
    const style = document.head.querySelector(`style[data-plugin="${ID}"]`);
    expect(style?.textContent).toMatch(/^@layer ccgui-plugins \{/);
    expect(vi.getTimerCount()).toBeGreaterThan(baselineTimers);

    unloadPlugin(ID);
    expect(getPluginState(ID)).toBe("installed");
    expect(statusBarRegistry.get(TAB_ID)).toBeUndefined();
    expect(centerTabRegistry.get(TAB_ID)).toBeUndefined();
    expect(sidebarNavRegistry.get(TAB_ID)).toBeUndefined();
    expect(document.head.querySelector(`style[data-plugin="${ID}"]`)).toBeNull();
    expect(vi.getTimerCount()).toBe(baselineTimers);
    const reads = backend.kv.size;
    await act(async () => { vi.advanceTimersByTime(3 * 60_000); });
    expect(backend.kv.size).toBe(reads);
  });

  it("真实权限门禁：去掉 ui:status-bar 即激活失败并隔离，已做的注册与样式被回滚", async () => {
    const backend = createBackend();
    await load(backend, builtinWithout("ui:status-bar"));
    expect(getPluginState(ID)).toBe("quarantined");
    expect(backend.quarantined[0][1]).toMatch(/ui:status-bar without declaring it/);
    expect(centerTabRegistry.get(TAB_ID)).toBeUndefined();
    expect(sidebarNavRegistry.get(TAB_ID)).toBeUndefined();
    expect(document.head.querySelector(`style[data-plugin="${ID}"]`)).toBeNull();
  });

  it("去掉 theme 权限时内置样式无法挂载，激活失败并隔离（theme 是内置入口唯一额外需要的权限）", async () => {
    const backend = createBackend();
    await load(backend, builtinWithout("theme"));
    expect(getPluginState(ID)).toBe("quarantined");
    expect(backend.quarantined[0][1]).toMatch(/theme without declaring it/);
    expect(statusBarRegistry.get(TAB_ID)).toBeUndefined();
  });

  it("完整流程：表单新建 → 页签关闭时状态栏倒计时与到期提醒 → 点状态栏定位 → 确认 → 重载不重复 → 删除", async () => {
    const backend = createBackend();
    await load(backend);
    await mount();
    expect(chipText()).toBe("暂无安排");

    // 侧栏入口打开中央页签。
    await act(async () => { sidebarNavRegistry.get(TAB_ID).onOpen(); });
    await settle();
    expect(usePluginTabsStore.getState().tabs).toEqual([TAB_ID]);
    expect(center().textContent).toContain("本地时区：Asia/Singapore（UTC+08:00）");

    await click(buttonByText("新建事件"));
    await fillMlh();
    const preview = $(".evcal-preview").textContent;
    expect(preview).toContain("本地：12月8日 周二 09:00 – 11:00（Asia/Singapore UTC+08:00）");
    expect(preview).toContain("UTC 2026-12-08 01:00 – 03:00");
    expect(preview).toContain("将在 12月8日 周二 08:45 提醒");
    await click(buttonByText("保存"));
    const saved = backend.read("calendar");
    expect(saved.events).toHaveLength(1);
    expect(saved.events[0]).toMatchObject({ title: "MLH 项目测试工作坊", start: "2026-12-08T01:00:00.000Z", end: "2026-12-08T03:00:00.000Z", timeZone: "Asia/Singapore", remindMinutes: 15 });
    expect(chipText()).toBe("MLH 项目测试工作坊 · 23 小时后");
    expect($(".evcal-card--focused .evcal-card__meta").textContent).toContain("UTC 2026-12-08 01:00 – 03:00");

    // 编辑：结束早于开始被拒绝，存储不变。
    await click(buttonByText("编辑"));
    await type($("#evcal-endTime"), "08:00");
    await click(buttonByText("保存"));
    expect($("#evcal-endTime-error").textContent).toBe("结束时间早于开始时间");
    expect(backend.read("calendar")).toEqual(saved);
    await click(buttonByText("取消"));

    // 关闭页签：状态栏仍按时钟更新并在提前 15 分钟时提醒。
    await act(async () => { usePluginTabsStore.getState().closeTab(TAB_ID); });
    await settle();
    expect($(".evcal-root")).toBeNull();
    await advanceTo(sgt("2026-12-08T08:30:00"));
    expect(chipText()).toBe("MLH 项目测试工作坊 · 30 分 00 秒后");
    await advanceTo(sgt("2026-12-08T08:30:01"));
    expect(chipText()).toBe("MLH 项目测试工作坊 · 29 分 59 秒后");
    await advanceTo(sgt("2026-12-08T08:45:00"));
    expect(chipTone()).toBe("alert");
    expect(chipText()).toBe("MLH 项目测试工作坊 · 15 分 00 秒后开始");
    expect($(".evcal-chip").className).toContain("evcal-chip--pulse");
    expect($('[role="status"]').textContent).toBe("事件提醒：MLH 项目测试工作坊");

    // 点状态栏：重新打开页签并定位到该事件。
    await click($(".evcal-chip__main"));
    expect(usePluginTabsStore.getState().tabs).toEqual([TAB_ID]);
    expect($(".evcal-reminders").textContent).toContain("到期提醒（1）");
    const focused = $(".evcal-card--focused");
    expect(focused?.getAttribute("data-event-id")).toBe(saved.events[0].id);
    expect(focused.textContent).toContain("待确认");

    // 状态栏 ✓ 确认。
    await click($(".evcal-chip__ack"));
    expect(Object.keys(backend.read("calendar").acks)).toHaveLength(1);
    expect(chipTone()).toBe("normal");
    expect($(".evcal-reminders")).toBeNull();

    // 重载插件（同一存储）：已确认的提醒不再出现。
    await act(async () => { await reloadPlugin(eventCalendarBuiltin, backend); });
    await settle();
    expect(getPluginState(ID)).toBe("active");
    expect(chipTone()).toBe("normal");
    expect(chipText()).toBe("MLH 项目测试工作坊 · 15 分 00 秒后");

    // 删除需要二次确认。
    await act(async () => { sidebarNavRegistry.get(TAB_ID).onOpen(); });
    await settle();
    await click($(".evcal-upcoming__item"));
    await click(buttonByText("删除"));
    expect($(".evcal-confirm__text").textContent).toBe("删除「MLH 项目测试工作坊」？删除后无法恢复。");
    expect(backend.read("calendar").events).toHaveLength(1);
    await click(buttonByText("删除", $(".evcal-confirm")));
    expect(backend.read("calendar").events).toHaveLength(0);
    expect(chipText()).toBe("暂无安排");
  });

  it("宿主维护流程：页签打开且表单未保存时，prepare 保存草稿并关闭页签；重新加载后恢复", async () => {
    const backend = createBackend();
    await load(backend);
    await mount();
    await act(async () => { sidebarNavRegistry.get(TAB_ID).onOpen(); });
    await settle();
    await click(buttonByText("新建事件"));
    await type($("#evcal-title"), "还没保存的安排");

    let finish;
    await act(async () => {
      finish = await preparePluginForMaintenance(ID, new AbortController().signal);
    });
    await settle();
    expect(backend.read("draft").fields.title).toBe("还没保存的安排");
    expect(usePluginTabsStore.getState().tabs).toEqual([]);
    finish(true);

    await act(async () => { await reloadPlugin(eventCalendarBuiltin, backend); });
    await settle();
    await act(async () => { sidebarNavRegistry.get(TAB_ID).onOpen(); });
    await settle();
    expect($("#evcal-title").value).toBe("还没保存的安排");
    expect(center().textContent).toContain("已恢复插件更新前未保存的内容。");
    expect(backend.read("draft")).toBeNull();
  });

  it("维护被取消时 resume 解冻，页签可继续编辑", async () => {
    const backend = createBackend();
    await load(backend);
    await mount();
    await act(async () => { sidebarNavRegistry.get(TAB_ID).onOpen(); });
    await settle();
    let finish;
    await act(async () => {
      finish = await preparePluginForMaintenance(ID, new AbortController().signal);
    });
    await settle();
    await act(async () => { finish(false); });
    await settle();
    await act(async () => { sidebarNavRegistry.get(TAB_ID).onOpen(); });
    await settle();
    expect(center().textContent).not.toContain("暂时只读");
    expect(buttonByText("新建事件").disabled).toBe(false);
  });
});
