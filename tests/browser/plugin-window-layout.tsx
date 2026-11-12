import * as React from "react";
import { createRoot } from "react-dom/client";
import { PluginWindow } from "../../src/features/plugins/windows/bootstrap";
import type { DetachedSurfaceClient } from "../../src/features/plugins/windows/client";
import type { DetachedInit, DetachedStatus } from "../../src/features/plugins/windows/protocol";

// Exercise the production shell and renderer loader, with an isolated synthetic
// plugin. The out-of-flow probe reproduces document overflow through an
// unpositioned shell; it is not production conversation or project data.
const params = new URLSearchParams(location.search);
const dark = params.get("dark") === "1";
const calls: string[] = [];
const listeners = new Set<() => void>();
let status: DetachedStatus = { phase: "detached" };
const snapshot = { revision: 1, state: { probe: params.get("probe") !== "0" } };
const info: DetachedInit = {
  windowId: "layout-fixture", registrationId: "layout-registration", label: "layout-fixture",
  pluginId: "layout-fixture", tabId: "main", title: "游戏工作台布局回归（合成数据）",
  rendererExport: "createFixtureWindow", snapshot, dark, nextSequence: 1, unresolvedSequences: [],
  labels: { returnToMain: "返回主窗口", ownerUnavailable: "合成连接不可用", actionFailed: "合成操作失败", loading: "载入合成工作台" },
  css: `
    .layout-fixture { display:flex; flex-direction:column; flex:1; height:100%; min-height:0; min-width:0; gap:12px; padding:12px; }
    .layout-fixture-header, .layout-composer { flex-shrink:0; }
    .layout-panes { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); grid-template-rows:minmax(0,1fr); flex:1; min-height:0; min-width:0; gap:12px; }
    .layout-pane { display:flex; flex-direction:column; gap:8px; min-height:0; min-width:0; }
    .layout-scroll { flex:1; min-height:0; min-width:0; overflow:auto; overscroll-behavior:contain; padding:12px; border:1px solid var(--color-border-primary); background:var(--color-background-secondary-default); }
    .layout-scroll article { min-height:72px; padding-block:8px; border-bottom:1px solid var(--color-border-primary); }
    .layout-composer textarea { display:block; width:100%; height:64px; resize:none; padding:8px; border:1px solid var(--color-border-primary); }
    .layout-overflow-probe { position:absolute; top:0; left:0; width:1px; height:4000px; opacity:0; pointer-events:none; }
    @media (max-width:680px) { .layout-panes { grid-template-columns:minmax(0,1fr); grid-template-rows:repeat(2,minmax(0,1fr)); } }
  `,
  code: `export function createFixtureWindow({ react: R }) {
    const h = R.createElement;
    const rows = title => Array.from({ length:80 }, (_, i) => h("article", { key:i }, title + " " + (i + 1) + " · 中文与 emoji 🙂"));
    return function Fixture({ snapshot }) {
      return h("section", { className:"layout-fixture" },
        h("header", { className:"layout-fixture-header" }, "VESPERIX 游戏工作台 · 合成布局"),
        h("div", { className:"layout-panes" },
          h("section", { className:"layout-pane" },
            h("h2", null, "协作"),
            h("div", { className:"layout-scroll", "data-layout-scroll":"conversation", tabIndex:0, "aria-label":"协作对话" }, rows("对话原文")),
            h("footer", { className:"layout-composer" }, h("textarea", { "aria-label":"下一条消息", defaultValue:"保留未发送草稿🙂" }))),
          h("section", { className:"layout-pane" }, h("h2", null, "项目记忆"),
            h("div", { className:"layout-scroll", "data-layout-scroll":"records", tabIndex:0, "aria-label":"项目记忆列表" }, rows("记忆记录")))),
        snapshot.probe && h("div", { className:"layout-overflow-probe", "aria-hidden":true }));
    };
  }`,
};
const forbidden = async () => { throw new Error("No native operation is authorized by this layout fixture"); };
const client: DetachedSurfaceClient = {
  init: async () => info,
  subscribe: listener => { listeners.add(listener); return () => { listeners.delete(listener); }; },
  getSnapshot: () => snapshot,
  getStatus: () => status,
  getDark: () => dark,
  registerReturnGuard: () => () => {},
  dispatch: forbidden,
  requestReturn: async () => { calls.push("return"); },
  discardAndReturn: forbidden,
  flush: async () => {},
  reconcile: async () => true,
  focusOwner: async () => {},
  status: async () => ({ ownerAvailable: true, closing: false }),
  dispose: () => { listeners.clear(); },
};
let root = createRoot(document.getElementById("root")!);
const render = () => root.render(<PluginWindow client={client} />);
render();
Object.assign(window, { pluginWindowLayoutFixture: {
  calls,
  setRecovering(value: boolean) { status = { phase: value ? "recovering" : "detached" }; listeners.forEach(listener => listener()); },
  remount() { root.unmount(); root = createRoot(document.getElementById("root")!); render(); },
} });
