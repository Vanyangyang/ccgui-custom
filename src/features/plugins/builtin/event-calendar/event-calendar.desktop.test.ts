// 事件日历 · 桌面内置聚焦测试（jsdom 隔离环境，不是 Tauri/WebView2 真机）。
// 真实的插件管理 store（usePluginsStore：bootstrap、同步、管理页合并）、加载器、PluginContext、权限门禁与注册表；
// 只把原生 IPC（插件状态记录、按插件隔离的 KV、应用版本）换成内存实现，transport 固定为桌面（isWeb=false）。
import { act, createElement as h } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SDK_VERSION,
  centerTabRegistry,
  satisfiesSdkRange,
  sidebarNavRegistry,
  statusBarRegistry,
  useRegistry,
} from "@ccgui/plugin-sdk";

const host = vi.hoisted(() => ({
  records: new Map<string, unknown>(),
  kv: new Map<string, string>(),
  storageCalls: [] as string[],
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("@/lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/transport")>()),
  isWeb: false,
  listen: vi.fn(async (name: string, cb: (event: { payload: unknown }) => void) => {
    host.listeners.set(name, cb);
    return () => {
      host.listeners.delete(name);
    };
  }),
}));

vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  const slot = (id: string, key: string) => `${id}\u0000${key}`;
  return {
    ...actual,
    ipc: {
      ...actual.ipc,
      developmentProfileActive: async () => false,
      pluginList: async () => [...host.records.values()].map((record) => ({ ...(record as object) })),
      pluginReadFile: async (id: string, name: string) => {
        throw new Error(`builtin must not read plugin files (${id}/${name})`);
      },
      pluginQuarantine: async () => {},
      // 与后端 plugin_set_enabled 对内置 id 的行为一致：只写一条 source "builtin" 的状态记录（无 manifest 字段）。
      pluginSetEnabled: async (id: string, enabled: boolean) => {
        const record = {
          id, name: id, version: "", description: "", author: "", tier: "", source: "builtin",
          enabled, quarantined: false, lastError: null, permissions: [], installedAt: 0,
          minAppVersion: null, icon: null, screenshots: [],
        };
        host.records.set(id, record);
        return record;
      },
      pluginStorageGet: async (id: string, key: string) => {
        host.storageCalls.push(`get:${id}:${key}`);
        const raw = host.kv.get(slot(id, key));
        return raw === undefined ? null : JSON.parse(raw);
      },
      pluginStorageSet: async (id: string, key: string, value: unknown) => {
        host.storageCalls.push(`set:${id}:${key}`);
        host.kv.set(slot(id, key), JSON.stringify(value));
      },
      pluginStorageDelete: async (id: string, key: string) => {
        host.storageCalls.push(`delete:${id}:${key}`);
        host.kv.delete(slot(id, key));
      },
    },
  };
});

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  getAppVersion: async () => "1.0.3",
}));

vi.mock("../../marketplace/store", () => ({
  useMarketplaceStore: { getState: () => ({ checkUpdates: vi.fn() }) },
}));

import { BUILTIN_PLUGINS } from "..";
import { EVENT_CALENDAR_MANIFEST, eventCalendarBuiltin } from ".";
import { getPluginState, reloadPlugin, unloadPlugin } from "../../runtime/loader";
import { validateManifest } from "../../runtime/permissions";
import { usePluginTabsStore } from "../../runtime/center-tabs";
import { stopPluginSync, usePluginsStore } from "../../manager/usePlugins";
import { PluginBoundary } from "../../boundary/PluginBoundary";

process.env.TZ = "Asia/Singapore";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ID = "event-calendar";
const TAB_ID = `plugin:${ID}`;
const LOCK_NAME = `ccgui-plugin:${ID}:calendar`;
const sgt = (local: string) => Date.parse(`${local}+08:00`);

const settle = async () => {
  for (let i = 0; i < 25; i += 1) {
    await act(async () => {
      await new Promise<void>((resolve) => setImmediate(resolve));
    });
  }
};

const stored = (key: string) => {
  const raw = host.kv.get(`${ID}\u0000${key}`);
  return raw === undefined ? null : JSON.parse(raw);
};
const styleTags = () => document.head.querySelectorAll(`style[data-plugin="${ID}"]`);
const managerRow = () => usePluginsStore.getState().installed.find((row) => row.id === ID);
const registered = () => [statusBarRegistry.get(TAB_ID), centerTabRegistry.get(TAB_ID), sidebarNavRegistry.get(TAB_ID)];

function StatusBarHarness() {
  const items = useRegistry(statusBarRegistry);
  return h("div", { "data-testid": "status-bar" }, ...items.map((def) => h(PluginBoundary, { key: def.id, pluginId: ID, children: h(def.component) })));
}

function CenterHarness() {
  const tabs = usePluginTabsStore((s) => s.tabs);
  const defs = useRegistry(centerTabRegistry);
  return h("div", { "data-testid": "center" }, ...tabs.map((tabId) => {
    const def = defs.find((d) => d.id === tabId);
    return def ? h(PluginBoundary, { key: tabId, pluginId: ID, children: h(def.component) }) : null;
  }));
}

let root: Root | undefined;
let container: HTMLDivElement | undefined;
async function mount() {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(h("div", null, h(StatusBarHarness), h(CenterHarness)));
  });
}
const $ = (selector: string) => container?.querySelector(selector) ?? null;
const chipText = () => $(".evcal-chip__text")?.textContent ?? "";
const chipTone = () => $("[data-event-calendar-status]")?.getAttribute("data-event-calendar-status") ?? "";
const pulsing = () => Boolean($(".evcal-chip")?.className.includes("evcal-chip--pulse"));
const announced = () => $('[role="status"]')?.textContent ?? "";

async function advanceTo(ms: number) {
  await act(async () => {
    vi.advanceTimersByTime(ms - Date.now());
  });
  await settle();
}

/** 受控 LockManager（装到 navigator.locks）：同名请求 FIFO 互斥，测试可先占锁模拟其它实例正在写。 */
function installManualLocks() {
  const tails = new Map<string, Promise<void>>();
  const locks = {
    request(name: string, _options: unknown, callback: () => unknown) {
      const run = (tails.get(name) ?? Promise.resolve()).then(() => callback());
      tails.set(name, run.then(() => {}, () => {}));
      return run;
    },
  };
  Object.defineProperty(navigator, "locks", { configurable: true, value: locks });
  return {
    hold(name: string) {
      let release!: () => void;
      const held = new Promise<void>((resolve) => { release = resolve; });
      void locks.request(name, {}, () => held);
      return release;
    },
    restore() {
      delete (navigator as { locks?: unknown }).locks;
    },
  };
}

/** jsdom 的 visibilityState 只读：在实例上遮蔽，并派发核心监听的 visibilitychange。 */
function controlVisibility() {
  let state: DocumentVisibilityState = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  return {
    async set(next: DocumentVisibilityState) {
      state = next;
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      await settle();
    },
    restore() {
      delete (document as { visibilityState?: unknown }).visibilityState;
    },
  };
}

beforeEach(() => {
  vi.useFakeTimers({ now: sgt("2026-12-07T10:00:00"), toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
});

afterEach(async () => {
  if (root) {
    await act(async () => root!.unmount());
    root = undefined;
  }
  container?.remove();
  container = undefined;
  usePluginTabsStore.setState({ tabs: [], activeId: null });
  vi.useRealTimers();
});

afterAll(() => {
  unloadPlugin(ID);
  stopPluginSync();
});

describe("事件日历 · 桌面内置", () => {
  it("桌面主界面登记且只登记一次：source builtin、默认启用、manifest 合法、SDK 区间匹配、权限只比目录版多 theme", () => {
    expect(BUILTIN_PLUGINS.filter((plugin) => plugin.info.id === ID)).toEqual([eventCalendarBuiltin]);
    expect(eventCalendarBuiltin.info).toMatchObject({ id: ID, name: "事件日历", tier: "js", source: "builtin", enabled: true, quarantined: false });
    expect(validateManifest(EVENT_CALENDAR_MANIFEST)).toEqual([]);
    expect(satisfiesSdkRange(EVENT_CALENDAR_MANIFEST.sdkVersion, SDK_VERSION)).toBe(true);
    expect([...EVENT_CALENDAR_MANIFEST.permissions].sort()).toEqual(
      ["network:none", "storage", "theme", "ui:center-tab", "ui:sidebar-entry", "ui:status-bar"],
    );
    expect(eventCalendarBuiltin.info.permissions).toEqual(EVENT_CALENDAR_MANIFEST.permissions);
  });

  it("管理页首次刷新完成启动：只激活一次、无状态记录即默认启用并合并为内置行；侧栏打开页签、状态栏常驻", async () => {
    const activate = vi.spyOn(eventCalendarBuiltin, "builtinActivate");
    await act(async () => { await usePluginsStore.getState().refresh(); });
    await settle();
    expect(activate).toHaveBeenCalledTimes(1);
    expect(getPluginState(ID)).toBe("active");
    expect(usePluginsStore.getState().installed.filter((row) => row.id === ID)).toHaveLength(1);
    expect(managerRow()).toMatchObject({ source: "builtin", enabled: true, name: "事件日历", version: EVENT_CALENDAR_MANIFEST.version });

    // 同一快照再次同步（插件变更事件、管理页重开）：不重复激活、不重复挂样式。
    await act(async () => { await usePluginsStore.getState().refresh(); });
    await settle();
    expect(activate).toHaveBeenCalledTimes(1);
    expect(styleTags()).toHaveLength(1);
    expect(styleTags()[0].textContent).toMatch(/^@layer ccgui-plugins \{/);
    expect(registered().every(Boolean)).toBe(true);

    await mount();
    expect(chipText()).toBe("暂无安排");
    await act(async () => { sidebarNavRegistry.get(TAB_ID)!.onOpen(); });
    await settle();
    expect(usePluginTabsStore.getState().tabs).toEqual([TAB_ID]);
    expect($('[data-testid="center"]')?.textContent).toContain("新建事件");
    expect(host.storageCalls).toContain(`get:${ID}:calendar`);
    expect(host.storageCalls.filter((call) => call.startsWith("set:"))).toEqual([]);
  });

  it("停用即卸载（注册、样式、计时器、存储访问全部停止，管理页仍是内置行）；重新启用、重载各只激活一次", async () => {
    const activate = vi.spyOn(eventCalendarBuiltin, "builtinActivate");
    await act(async () => { await usePluginsStore.getState().setEnabled(managerRow()!, false); });
    await settle();
    expect(getPluginState(ID)).toBe("installed");
    expect(registered()).toEqual([undefined, undefined, undefined]);
    expect(styleTags()).toHaveLength(0);
    expect(managerRow()).toMatchObject({ source: "builtin", enabled: false, name: "事件日历" });
    const calls = host.storageCalls.length;
    await act(async () => { vi.advanceTimersByTime(3 * 60_000); });
    await settle();
    expect(host.storageCalls).toHaveLength(calls);

    await act(async () => { await usePluginsStore.getState().setEnabled(managerRow()!, true); });
    await settle();
    expect(activate).toHaveBeenCalledTimes(1);
    expect(getPluginState(ID)).toBe("active");
    expect(styleTags()).toHaveLength(1);

    // 宿主广播 reload（重试、维护后重载走同一事件）：先完整卸载再激活一次。
    await act(async () => { host.listeners.get("plugins://changed")!({ payload: { id: ID, reload: true } }); });
    await settle();
    expect(activate).toHaveBeenCalledTimes(2);
    expect(getPluginState(ID)).toBe("active");
    expect(styleTags()).toHaveLength(1);
    expect(registered().every(Boolean)).toBe(true);
  });

  it("等锁期间转后台：拿到锁也不领取、不闪烁；回前台首次提示一次；状态栏确认后重载不再出现（MLH 仅为隔离存储样例）", async () => {
    unloadPlugin(ID);
    const locks = installManualLocks();
    const page = controlVisibility();
    try {
      host.kv.set(`${ID}\u0000calendar`, JSON.stringify({
        schema: 1,
        events: [{
          id: "mlh-sample", title: "MLH 项目测试工作坊", start: "2026-12-08T01:00:00.000Z", end: "2026-12-08T03:00:00.000Z",
          timeZone: "Asia/Singapore", remindMinutes: 15, note: "", link: "", createdAt: Date.now(), updatedAt: Date.now(),
        }],
        tombstones: {}, acks: {}, shown: {},
      }));
      await act(async () => { await reloadPlugin(eventCalendarBuiltin); });
      await settle();
      await mount();
      expect(chipText()).toBe("MLH 项目测试工作坊 · 23 小时后");

      const release = locks.hold(LOCK_NAME);
      await advanceTo(sgt("2026-12-08T08:45:00"));
      expect(chipTone()).toBe("alert");
      expect(pulsing()).toBe(false);
      expect(announced()).toBe("");

      await page.set("hidden");
      await act(async () => { release(); });
      await settle();
      expect(stored("calendar").shown).toEqual({});
      expect(chipTone()).toBe("alert");
      expect(pulsing()).toBe(false);
      expect(announced()).toBe("");
      await advanceTo(Date.now() + 35_000);
      expect(stored("calendar").shown).toEqual({});

      await page.set("visible");
      expect(Object.keys(stored("calendar").shown)).toHaveLength(1);
      expect(pulsing()).toBe(true);
      expect(announced()).toBe("事件提醒：MLH 项目测试工作坊");

      const ack = $(".evcal-chip__ack");
      expect(ack).toBeTruthy();
      await act(async () => { ack!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true })); });
      await settle();
      expect(Object.keys(stored("calendar").acks)).toHaveLength(1);
      expect(chipTone()).toBe("normal");

      await act(async () => { await reloadPlugin(eventCalendarBuiltin); });
      await settle();
      await advanceTo(Date.now() + 1000);
      expect(getPluginState(ID)).toBe("active");
      expect(chipTone()).toBe("normal");
      expect(pulsing()).toBe(false);
      expect(announced()).toBe("");
    } finally {
      page.restore();
      locks.restore();
    }
  });
});
