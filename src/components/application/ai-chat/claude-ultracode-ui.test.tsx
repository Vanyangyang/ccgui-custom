import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { CliMenu } from "./cli-menu";
import { EngineModelPanel } from "./engine-model-panel";
import type { EffortLevel } from "./effort-levels";

// Verify when the slider requests the effect without invoking jsdom's canvas.
vi.mock("./effort-flame", () => ({ FlameOverlay: () => <span data-testid="effort-flame" /> }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const onEffortChange = vi.fn();
const onUltracodeChange = vi.fn();
const shared = {
  models: [], selectedModelId: "", query: "", onQueryChange: () => {}, onPickModel: () => {},
  ompServiceTier: null, onOmpServiceTierChange: async () => {},
  codexServiceTier: null, onCodexServiceTierChange: async () => {},
};

function PanelHarness({ engine = "claude", initialEffort = "medium" }: { engine?: string; initialEffort?: EffortLevel }) {
  const [effort, setEffort] = useState(initialEffort);
  const [ultracode, setUltracode] = useState(false);
  return <EngineModelPanel {...shared} option={{ id: engine, label: engine }} effort={effort}
    onEffortChange={(id, level) => { onEffortChange(id, level); setEffort(level); }}
    claudeUltracode={ultracode}
    onClaudeUltracodeChange={(enabled) => { onUltracodeChange(enabled); setUltracode(enabled); }} />;
}

function MenuHarness({ initialUltracode = false, initialEffort = "medium" }: { initialUltracode?: boolean; initialEffort?: EffortLevel }) {
  const [effort, setEffort] = useState(initialEffort);
  const [ultracode, setUltracode] = useState(initialUltracode);
  return <CliMenu options={[{ id: "claude", label: "Claude Code" }]} value="claude" onChange={() => {}}
    modelsByEngine={{ claude: [{ id: "default", label: "Default" }] }} models={{ claude: "default" }}
    onModelChange={() => {}} efforts={{ claude: effort }}
    onEffortChange={(id, level) => { onEffortChange(id, level); setEffort(level); }}
    claudeUltracode={ultracode}
    onClaudeUltracodeChange={(enabled) => { onUltracodeChange(enabled); setUltracode(enabled); }}
    ompServiceTier={null} onOmpServiceTierChange={async () => {}}
    codexServiceTier={null} onCodexServiceTierChange={async () => {}} />;
}

describe("Claude effort and independent Ultracode UI", () => {
  let container: HTMLDivElement;
  let root: Root;
  let mobile: boolean;

  beforeEach(() => {
    mobile = false;
    vi.clearAllMocks();
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: mobile && query === "(max-width: 767px)", media: query, onchange: null,
      addEventListener: () => {}, removeEventListener: () => {},
      addListener: () => {}, removeListener: () => {}, dispatchEvent: () => false,
    }));
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  });

  const render = async (node: React.ReactNode) => { await act(async () => root.render(node)); };
  const toggle = () => document.querySelector<HTMLInputElement>(`input[role="switch"][aria-label="${i18n.t("chat.ultracode")}"]`)!;
  const slider = () => document.querySelector<HTMLInputElement>('input[type="range"]')!;
  const key = async (value: string) => {
    await act(async () => {
      slider().focus();
      slider().dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true }));
      slider().dispatchEvent(new KeyboardEvent("keyup", { key: value, bubbles: true }));
    });
  };
  const click = async (element: HTMLElement) => { await act(async () => element.click()); };

  it("renders five Claude stops, with the highest stop igniting at max and legacy ultra displayed as max", async () => {
    await render(<PanelHarness initialEffort="ultra" />);
    expect(slider().max).toBe("4");
    expect(slider().value).toBe("4");
    expect(container.textContent).toContain(i18n.t("chat.effortMax"));
    expect([...container.querySelectorAll("span")].some((span) => span.textContent === i18n.t("chat.effortUltra"))).toBe(false);
    expect(container.querySelector('[data-testid="effort-flame"]')).toBeTruthy();
    expect([...container.querySelectorAll("span")].filter((span) => span.classList.contains("w-[3px]"))).toHaveLength(5);
    expect(onEffortChange).not.toHaveBeenCalled();
    await key("Home");
    await key("End");
    expect(onEffortChange).toHaveBeenLastCalledWith("claude", "max");
  });

  it.each(["codex", "omp", "kimi"])("keeps all six %s stops and ignites only at ultra", async (engine) => {
    await render(<PanelHarness engine={engine} initialEffort="max" />);
    expect(slider().max).toBe("5");
    expect(slider().value).toBe("4");
    expect(container.querySelector('[data-testid="effort-flame"]')).toBeNull();
    expect([...container.querySelectorAll("span")].filter((span) => span.classList.contains("w-[3px]"))).toHaveLength(6);
    expect(toggle()).toBeNull();
    await key("End");
    expect(onEffortChange).toHaveBeenLastCalledWith(engine, "ultra");
    expect(container.querySelector('[data-testid="effort-flame"]')).toBeTruthy();
  });

  it("keeps effort and Ultracode independent in both directions", async () => {
    await render(<PanelHarness />);
    expect(toggle().checked).toBe(false);
    const description = document.getElementById(toggle().getAttribute("aria-describedby")!);
    expect(description?.textContent).toBe(i18n.t("chat.ultracodeDescription"));
    await click(toggle());
    expect(onUltracodeChange).toHaveBeenLastCalledWith(true);
    expect(toggle().checked).toBe(true);
    expect(onEffortChange).not.toHaveBeenCalled();
    expect(slider().value).toBe("1");
    await key("End");
    expect(onEffortChange).toHaveBeenLastCalledWith("claude", "max");
    expect(toggle().checked).toBe(true);
    expect(onUltracodeChange).toHaveBeenCalledTimes(1);
    await click(toggle());
    expect(onUltracodeChange).toHaveBeenLastCalledWith(false);
    expect(slider().value).toBe("4");
    expect(onEffortChange).toHaveBeenCalledTimes(1);
    await key("Home");
    expect(toggle().checked).toBe(false);
    expect(onUltracodeChange).toHaveBeenCalledTimes(2);
  });

  it.each([false, true])("passes the independent setting through CliMenu on mobile=%s", async (isMobile) => {
    mobile = isMobile;
    await render(<MenuHarness initialUltracode initialEffort="ultra" />);
    const trigger = container.querySelector<HTMLButtonElement>("button")!;
    expect(trigger.getAttribute("aria-label")).toContain(i18n.t("chat.effortMax"));
    expect(trigger.getAttribute("aria-label")).toContain(i18n.t("chat.ultracode"));
    await click(trigger);
    if (isMobile) {
      expect(document.querySelector("[data-engine-flyout]")).toBeNull();
      const row = [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')]
        .find((button) => button.textContent?.trim() === "Claude Code")!;
      await click(row);
    } else {
      expect(document.querySelector("[data-engine-flyout]")).toBeTruthy();
    }
    expect(toggle().checked).toBe(true);
    expect(slider().max).toBe("4");
    await click(toggle());
    expect(toggle().checked).toBe(false);
    expect(onUltracodeChange).toHaveBeenLastCalledWith(false);
    expect(onEffortChange).not.toHaveBeenCalled();
    await key("Home");
    expect(onEffortChange).toHaveBeenLastCalledWith("claude", "low");
    expect(toggle().checked).toBe(false);
    expect(onUltracodeChange).toHaveBeenCalledTimes(1);
  });
});
