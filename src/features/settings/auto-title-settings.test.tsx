import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings } from "@/lib/ipc";

// GeneralSection reads settings on mount; updateAppSettings is the
// persistence assertion point.
const { getAppSettings, updateAppSettings } = vi.hoisted(() => ({
  getAppSettings: vi.fn(),
  updateAppSettings: vi.fn(async () => null),
}));
vi.mock("@/lib/ipc", () => ({
  ipc: new Proxy(
    { getAppSettings, updateAppSettings },
    {
      get: (target, prop) =>
        prop in target ? Reflect.get(target, prop) : async () => null,
    },
  ),
}));
vi.mock("@/lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/transport")>()),
  isWeb: false,
}));

import i18n from "@/lib/i18n";
import { GeneralSection } from "./GeneralSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
// jsdom lacks CSS.escape, which react-aria's listbox calls when a Select opens.
if (typeof window.CSS === "undefined" || typeof window.CSS.escape !== "function") {
  const css = (window.CSS ?? {}) as { escape?: (value: string) => string };
  css.escape = (value: string) => value.replace(/[^a-zA-Z0-9_-]/g, (ch) => `\\${ch}`);
  window.CSS = css as typeof CSS;
}

const SETTINGS = {
  theme: "light",
  titlebar: "native",
  language: "zh",
  sidebarThreadLimit: 5,
  fontFamily: "",
  fontFile: "",
  codeFontFamily: "",
  codeFontFile: "",
  composerSendShortcut: "enter",
  thinkingAutoCollapse: true,
  customModels: {},
} as unknown as AppSettings;

/** react-aria pairs pointerdown + click; dispatch the whole sequence. */
async function press(el: Element) {
  await act(async () => {
    for (const type of ["pointerdown", "mousedown", "mouseup", "click"]) {
      el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true }));
    }
  });
}

async function flush() {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

function row(anchor: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-setting-anchor="${anchor}"]`);
  if (!el) throw new Error(`row not rendered: ${anchor}`);
  return el;
}

function autoTitleSwitch(): HTMLInputElement {
  const el = row("autoTitle").querySelector<HTMLInputElement>('input[role="switch"]');
  if (!el) throw new Error("no auto-title switch");
  return el;
}

function modelTrigger(): HTMLButtonElement {
  const el = row("autoTitleModel").querySelector("button");
  if (!el) throw new Error("no naming-model select");
  return el;
}

describe("General → 行为 auto-naming rows", () => {
  let container: HTMLDivElement;
  let root: Root;

  async function mount(settings: AppSettings) {
    getAppSettings.mockResolvedValue(settings);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root.render(<GeneralSection />);
    });
    await flush();
  }

  beforeEach(() => {
    localStorage.clear();
    getAppSettings.mockReset();
    updateAppSettings.mockClear();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("defaults to off with Sonnet shown and the model select disabled", async () => {
    await mount(SETTINGS);
    expect(autoTitleSwitch().checked).toBe(false);
    expect(row("autoTitle").textContent).toContain(i18n.t("settings.autoTitleDesc"));
    expect(modelTrigger().disabled).toBe(true);
    expect(modelTrigger().textContent).toContain(i18n.t("settings.autoTitleModelSonnet"));
  });

  it("turning it on persists the switch and enables the model select", async () => {
    await mount(SETTINGS);
    await act(async () => autoTitleSwitch().click());
    await flush();

    expect(updateAppSettings).toHaveBeenCalledWith(
      expect.objectContaining({ autoTitleEnabled: true }),
    );
    expect(autoTitleSwitch().checked).toBe(true);
    expect(modelTrigger().disabled).toBe(false);
  });

  it("picking Haiku persists the naming model", async () => {
    await mount({ ...SETTINGS, autoTitleEnabled: true });
    await press(modelTrigger());
    const option = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].find(
      (el) => el.textContent?.trim() === i18n.t("settings.autoTitleModelHaiku"),
    );
    if (!option) throw new Error("Haiku option not rendered");
    await press(option);
    await flush();

    expect(updateAppSettings).toHaveBeenCalledWith(
      expect.objectContaining({ autoTitleModel: "haiku" }),
    );
    expect(modelTrigger().textContent).toContain(i18n.t("settings.autoTitleModelHaiku"));
  });
});
