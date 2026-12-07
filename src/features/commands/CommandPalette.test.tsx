import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commandRegistry } from "@ccgui/plugin-sdk";
import type { CommandDef, Disposer } from "@ccgui/plugin-sdk";
import { CommandPalette } from "./CommandPalette";
import { startShortcutRuntime } from "@/features/shortcuts/runtime";
import { useShortcutsStore } from "@/features/shortcuts/store";

// The palette toggle key lives in the shortcut runtime; its settings load
// and backend listener are mocked so defaults (⌘K) apply.
vi.mock("@/lib/ipc", () => ({
  ipc: { getAppSettings: vi.fn(async () => ({})) },
}));
vi.mock("@/lib/events", () => ({
  listenSettingsChanged: vi.fn(async () => () => {}),
}));

const pinPlatform = (platform: string) => {
  Object.defineProperty(window.navigator, "platform", {
    value: platform,
    configurable: true,
  });
};

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// jsdom implements <dialog> but not its modal methods; the palette drives
// showModal()/close() to keep the element in sync with React state.
if (typeof HTMLDialogElement.prototype.showModal !== "function") {
  HTMLDialogElement.prototype.showModal = function showModal(this: HTMLDialogElement) {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function close(this: HTMLDialogElement) {
    this.open = false;
  };
}

const keydown = (init: KeyboardEventInit) => {
  act(() => {
    window.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
  });
};

const typeQuery = (input: HTMLInputElement, value: string) => {
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(
      window.HTMLInputElement.prototype,
      "value",
    )!.set!;
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

const openPalette = () => keydown({ key: "k", metaKey: true });
// The native <dialog> stays mounted across open/close; its `open` property
// is the observable open state.
const dialog = () => document.querySelector("dialog");
const optionTexts = () =>
  [...document.querySelectorAll('[role="option"]')].map((el) => el.textContent);

describe("CommandPalette", () => {
  let container: HTMLDivElement;
  let root: Root;
  let disposers: Disposer[];
  let stopRuntime: () => void;

  const register = (def: CommandDef) => {
    act(() => {
      disposers.push(commandRegistry.register(def));
    });
  };

  beforeEach(() => {
    disposers = [];
    container = document.createElement("div");
    document.body.appendChild(container);
    // Dispatch resolves the ⌘K default per-platform; pin macOS.
    pinPlatform("MacIntel");
    stopRuntime = startShortcutRuntime();
    root = createRoot(container);
    act(() => root.render(<CommandPalette />));
  });

  afterEach(() => {
    act(() => {
      for (const dispose of disposers.splice(0)) dispose();
    });
    act(() => root.unmount());
    stopRuntime();
    container.remove();
  });

  it("⌘K opens the palette listing builtin and registered commands; Esc closes it", () => {
    expect(dialog()!.open).toBe(false);
    register({ id: "test:hello", title: () => "Hello Command", run: () => {} });

    openPalette();
    expect(dialog()!.open).toBe(true);
    // Builtin dogfood commands register at module scope via ./builtins.
    expect(optionTexts()).toContain("打开设置");
    expect(optionTexts()).toContain("Hello Command");

    keydown({ key: "Escape" });
    expect(dialog()!.open).toBe(false);
  });

  it("Ctrl+K also toggles the palette (non-macOS)", () => {
    pinPlatform("Win32");
    keydown({ key: "k", ctrlKey: true });
    expect(dialog()!.open).toBe(true);
    keydown({ key: "k", ctrlKey: true });
    expect(dialog()!.open).toBe(false);
  });

  it("filters by case-insensitive substring over title and keywords", () => {
    register({
      id: "test:deploy",
      title: () => "Deploy Production",
      keywords: () => ["Ship It"],
      run: () => {},
    });
    openPalette();
    const input = document.querySelector("input")!;

    typeQuery(input, "ship");
    expect(optionTexts()).toEqual(["Deploy Production"]);

    typeQuery(input, "DEPLOY");
    expect(optionTexts()).toEqual(["Deploy Production"]);

    typeQuery(input, "nothing-matches-this");
    expect(optionTexts()).toEqual([]);
    expect(dialog()!.textContent).toContain("没有匹配的命令");
  });

  it("Enter runs the active command and closes the palette", () => {
    const run = vi.fn();
    register({ id: "test:run", title: () => "Runnable", run });
    openPalette();
    typeQuery(document.querySelector("input")!, "runnable");

    keydown({ key: "Enter" });
    expect(run).toHaveBeenCalledTimes(1);
    expect(dialog()!.open).toBe(false);
  });

  it("arrow keys move the active row before Enter runs it", () => {
    const first = vi.fn();
    const second = vi.fn();
    register({ id: "test:first", title: () => "Pair First", run: first });
    register({ id: "test:second", title: () => "Pair Second", run: second });
    openPalette();
    typeQuery(document.querySelector("input")!, "pair");

    keydown({ key: "ArrowDown" });
    keydown({ key: "Enter" });
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();
  });

  it("keeps focus in the combobox and points aria-activedescendant at the highlighted row", () => {
    register({ id: "test:alpha", title: () => "Combo Alpha", run: () => {} });
    register({ id: "test:beta", title: () => "Combo Beta", run: () => {} });
    openPalette();
    const input = document.querySelector("input")!;
    typeQuery(input, "combo");

    expect(input.getAttribute("role")).toBe("combobox");
    const listbox = document.querySelector('[role="listbox"]')!;
    expect(input.getAttribute("aria-controls")).toBe(listbox.id);
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
    // Rows are pointer targets, not tab stops.
    expect(options.map((option) => option.tabIndex)).toEqual([-1, -1]);
    expect(input.getAttribute("aria-activedescendant")).toBe(options[0].id);

    keydown({ key: "ArrowDown" });
    expect(input.getAttribute("aria-activedescendant")).toBe(options[1].id);
    expect(options[1].getAttribute("aria-selected")).toBe("true");
    expect(options[0].getAttribute("aria-selected")).toBe("false");

    typeQuery(input, "nothing-matches-this");
    expect(input.hasAttribute("aria-activedescendant")).toBe(false);
  });

  it("reopens with an empty field before the dialog shows (no stale query to type into)", () => {
    openPalette();
    typeQuery(document.querySelector("input")!, "previous query");
    keydown({ key: "Escape" });

    // showModal() focuses the field; whatever it holds then is what keys
    // typed right after the shortcut get appended to.
    const original = HTMLDialogElement.prototype.showModal;
    let valueWhenShown: string | undefined;
    HTMLDialogElement.prototype.showModal = function showModal(this: HTMLDialogElement) {
      valueWhenShown = this.querySelector("input")?.value;
      original.call(this);
    };
    try {
      openPalette();
    } finally {
      HTMLDialogElement.prototype.showModal = original;
    }
    expect(valueWhenShown).toBe("");
    expect(document.querySelector("input")!.value).toBe("");
  });

  it("Tab stays in the search field instead of leaving the modal", () => {
    openPalette();
    const input = document.querySelector("input")!;
    for (const shiftKey of [false, true]) {
      const event = new KeyboardEvent("keydown", { key: "Tab", shiftKey, bubbles: true, cancelable: true });
      act(() => {
        window.dispatchEvent(event);
      });
      expect(event.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(input);
    }
    expect(dialog()!.open).toBe(true);
  });

  it("a pointer click runs that row's command and closes the palette", () => {
    const first = vi.fn();
    const second = vi.fn();
    register({ id: "test:click-first", title: () => "Click First", run: first });
    register({ id: "test:click-second", title: () => "Click Second", run: second });
    openPalette();
    typeQuery(document.querySelector("input")!, "click");

    const target = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find(
      (option) => option.textContent === "Click Second",
    )!;
    act(() => target.click());
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();
    expect(dialog()!.open).toBe(false);
  });

  it("header keycaps follow the configured palette shortcut", () => {
    const keycaps = () =>
      [...document.querySelectorAll("[data-command-palette-header] kbd")].map((el) => el.textContent);
    pinPlatform("Win32");
    keydown({ key: "k", ctrlKey: true });
    expect(keycaps()).toEqual(["Ctrl", "K"]);
    keydown({ key: "Escape" });

    act(() => useShortcutsStore.setState({ values: { commandPaletteShortcut: "ctrl+shift+p" } }));
    try {
      keydown({ key: "p", ctrlKey: true, shiftKey: true });
      expect(dialog()!.open).toBe(true);
      expect(keycaps()).toEqual(["Ctrl", "Shift", "P"]);
    } finally {
      act(() => useShortcutsStore.setState({ values: {} }));
    }
  });

  it("a throwing command is logged and the palette stays alive", () => {
    const error = new Error("boom");
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    register({
      id: "test:broken",
      title: () => "Broken Command",
      run: () => {
        throw error;
      },
    });
    openPalette();
    typeQuery(document.querySelector("input")!, "broken");

    keydown({ key: "Enter" });
    expect(spy).toHaveBeenCalledWith('[commands] "test:broken" failed', error);
    expect(dialog()!.open).toBe(true);
    spy.mockRestore();
  });
});
