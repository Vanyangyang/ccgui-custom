import type { PluginManifest } from "@ccgui/plugin-sdk";
import type { PluginInfo } from "@/lib/ipc";
import type { LoadablePlugin } from "../../runtime/loader";
// 单一来源：核心逻辑（main.js）、manifest 与样式都只有本目录这一份。放在 src/ 下是因为宿主自更新构建
// 只把 src/ 等清单内目录复制进源码快照，仓库根下的 local-plugins/ 不在其中（那里只留说明与测试）。
import activateEventCalendar from "./main.js";
import eventCalendarManifest from "./manifest.json";
import eventCalendarCss from "./styles.css?raw";

export const EVENT_CALENDAR_ID = "event-calendar";

/**
 * 内置插件不经安装目录，加载器不会像目录插件那样注入 bundle 的 styles.css，
 * 所以改用公开的 ctx.theme.injectCss 挂载同一份样式——这是在 manifest 之外额外声明 `theme` 权限的唯一原因。
 */
export const EVENT_CALENDAR_MANIFEST: PluginManifest = {
  ...eventCalendarManifest,
  tier: "js",
  permissions: [...eventCalendarManifest.permissions, "theme"],
};

const info: PluginInfo = {
  id: EVENT_CALENDAR_MANIFEST.id,
  name: EVENT_CALENDAR_MANIFEST.name,
  version: EVENT_CALENDAR_MANIFEST.version,
  description: EVENT_CALENDAR_MANIFEST.description ?? "",
  author: "CC GUI",
  tier: "js",
  source: "builtin",
  // 默认启用；用户在插件管理页停用后，宿主以 source "builtin" 的状态记录覆盖此值。
  enabled: true,
  quarantined: false,
  lastError: null,
  permissions: EVENT_CALENDAR_MANIFEST.permissions,
  installedAt: 0,
  minAppVersion: null,
  icon: null,
  screenshots: [],
};

/** 与目录插件的 styles.css 一样包进 @layer ccgui-plugins，层序和覆盖关系不变。 */
const LAYERED_CSS = `@layer ccgui-plugins {\n${eventCalendarCss}\n}`;

export const eventCalendarBuiltin: LoadablePlugin = {
  info,
  manifest: EVENT_CALENDAR_MANIFEST,
  builtinActivate(ctx) {
    // injectCss 的移除函数同时登记在插件上下文里：停用、重载或激活失败回滚时都会清除样式。
    const removeStyles = ctx.theme.injectCss(LAYERED_CSS);
    let cleanup: (() => void) | undefined;
    try {
      cleanup = activateEventCalendar(ctx);
    } catch (error) {
      removeStyles();
      throw error;
    }
    return () => {
      try {
        cleanup?.();
      } finally {
        removeStyles();
      }
    };
  },
};
