// 事件日历 · Web 远程前端聚焦测试（jsdom 隔离环境）：transport 固定为 Web（isWeb=true），
// 走真实的插件管理 store、加载器与 PluginContext，只把原生 IPC 换成内存实现。
import { describe, expect, it, vi } from "vitest";
import { centerTabRegistry, sidebarNavRegistry, statusBarRegistry } from "@ccgui/plugin-sdk";

const host = vi.hoisted(() => ({
  records: new Map<string, unknown>(),
  kv: new Map<string, string>(),
  storageCalls: [] as string[],
}));

vi.mock("@/lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/transport")>()),
  isWeb: true,
  listen: vi.fn(async () => () => {}),
}));

vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  return {
    ...actual,
    ipc: {
      ...actual.ipc,
      developmentProfileActive: async () => false,
      pluginList: async () => [...host.records.values()].map((record) => ({ ...(record as object) })),
      pluginReadFile: async (id: string, name: string) => {
        throw new Error(`unexpected plugin file read (${id}/${name})`);
      },
      pluginStorageGet: async (id: string, key: string) => {
        host.storageCalls.push(`get:${id}:${key}`);
        return null;
      },
      pluginStorageSet: async (id: string, key: string) => {
        host.storageCalls.push(`set:${id}:${key}`);
      },
      pluginStorageDelete: async (id: string, key: string) => {
        host.storageCalls.push(`delete:${id}:${key}`);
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
import { getPluginState } from "../../runtime/loader";
import { stopPluginSync, usePluginsStore } from "../../manager/usePlugins";

const ID = "event-calendar";
const TAB_ID = `plugin:${ID}`;

describe("事件日历 · Web 远程前端", () => {
  it("不登记内置项；桌面端留下的状态记录既不激活也不在管理页显示；全程不读写日历存储、不启动计时器", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
    try {
      expect(BUILTIN_PLUGINS).toEqual([]);
      // 桌面端停用/启用后由后端写下的内置状态记录（source "builtin"、无 manifest 字段），Web 端同样会列出。
      host.records.set(ID, {
        id: ID, name: ID, version: "", description: "", author: "", tier: "", source: "builtin",
        enabled: true, quarantined: false, lastError: null, permissions: [], installedAt: 0,
        minAppVersion: null, icon: null, screenshots: [],
      });
      const timersBefore = vi.getTimerCount();
      await usePluginsStore.getState().refresh();
      expect(usePluginsStore.getState().error).toBeNull();
      expect(usePluginsStore.getState().loaded).toBe(true);
      expect(usePluginsStore.getState().installed.map((row) => row.id)).not.toContain(ID);
      expect(getPluginState(ID)).toBeUndefined();
      expect([statusBarRegistry.get(TAB_ID), centerTabRegistry.get(TAB_ID), sidebarNavRegistry.get(TAB_ID)]).toEqual([undefined, undefined, undefined]);
      expect(document.head.querySelector(`style[data-plugin="${ID}"]`)).toBeNull();

      vi.advanceTimersByTime(3 * 60_000);
      await usePluginsStore.getState().refresh();
      expect(host.storageCalls).toEqual([]);
      expect(vi.getTimerCount()).toBe(timersBefore);
    } finally {
      stopPluginSync();
      vi.useRealTimers();
    }
  });
});
