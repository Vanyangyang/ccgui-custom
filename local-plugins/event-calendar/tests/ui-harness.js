// 浏览器内的 SDK mock：只提供本插件用到的能力，不接触真实插件存储。
// 默认存储为页面内存；?store=shared 时改走测试进程暴露的 evcalShared（多个页面共用一个后端，模拟宿主的同一 KV）。
import activate from "/main.js";

const params = new URLSearchParams(location.search);
const shared = params.get("store") === "shared" && typeof window.evcalShared === "function";
const kv = new Map();
const registrations = { center: null, status: null, sidebar: null, updateClose: null };
let tabOpen = false;

const storage = shared
  ? {
      get: (key) => window.evcalShared("get", key),
      set: (key, value) => window.evcalShared("set", key, value),
      delete: (key) => window.evcalShared("delete", key),
    }
  : {
      async get(key) { return kv.has(key) ? JSON.parse(kv.get(key)) : null; },
      async set(key, value) { kv.set(key, JSON.stringify(value)); },
      async delete(key) { kv.delete(key); },
    };

const ctx = {
  pluginId: "event-calendar",
  version: "0.1.0",
  react: window.React,
  host: { appVersion: "1.0.3", sdkVersion: "0.3.56", locale: "zh-CN", isWeb: false, whenReady: async () => {} },
  storage,
  ui: {
    registerCenterTab(def) { registrations.center = def; return () => {}; },
    openCenterTab() { tabOpen = true; render(); },
    registerSidebarNav(def) { registrations.sidebar = def; return () => {}; },
    registerStatusBarItem(def) { registrations.status = def; return () => {}; },
    registerUpdateCloseHandler(def) { registrations.updateClose = def; return () => {}; },
  },
};

activate(ctx);

const h = window.React.createElement;
const centerRoot = window.ReactDOM.createRoot(document.getElementById("center"));
const chipRoot = window.ReactDOM.createRoot(document.getElementById("chip"));
function render() {
  chipRoot.render(h(registrations.status.component));
  centerRoot.render(tabOpen ? h(registrations.center.component) : null);
}
render();

// 记录本页发出的主动提示：状态栏开始闪烁的次数与读屏播报内容（重载后从零计）。
const prompts = { pulses: 0, announcements: [] };
let wasPulsing = false;
let lastAnnounce = "";
const chipHost = document.getElementById("chip");
function readChip() {
  const chip = chipHost.querySelector(".evcal-chip");
  return {
    tone: chip?.getAttribute("data-event-calendar-status") ?? "",
    text: chip?.querySelector(".evcal-chip__text")?.textContent ?? "",
    pulse: Boolean(chip?.classList.contains("evcal-chip--pulse")),
    announce: chip?.querySelector('[role="status"]')?.textContent ?? "",
  };
}
new MutationObserver(() => {
  const chip = readChip();
  if (chip.pulse && !wasPulsing) prompts.pulses += 1;
  wasPulsing = chip.pulse;
  if (chip.announce && chip.announce !== lastAnnounce) prompts.announcements.push(chip.announce);
  lastAnnounce = chip.announce;
}).observe(chipHost, { subtree: true, childList: true, attributes: true, characterData: true });

window.__evcal = {
  openFromSidebar: () => registrations.sidebar.onOpen(),
  storage: (key) => (kv.has(key) ? JSON.parse(kv.get(key)) : null),
  setTheme: (theme) => document.documentElement.classList.toggle("dark", theme === "dark"),
  chip: readChip,
  prompts: () => ({ pulses: prompts.pulses, announcements: [...prompts.announcements] }),
  environment: () => ({
    secureContext: window.isSecureContext,
    webLocks: Boolean(navigator.locks && typeof navigator.locks.request === "function"),
    broadcastChannel: typeof BroadcastChannel === "function",
    visibility: document.visibilityState,
    sharedStorage: shared,
  }),
};
