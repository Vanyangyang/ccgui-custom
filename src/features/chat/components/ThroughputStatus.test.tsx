import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { ThroughputStatus } from "./ThroughputStatus";
import { beginThroughput, type ThroughputSample } from "../throughput";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const sample: ThroughputSample = { version: 1, source: "codex_app_server", status: "complete", outputTokens: 100, elapsedMs: 10_000,
  generation: { outputTokens: 100, elapsedMs: 2000 }, generationReason: null };

describe("composer throughput status", () => {
  let container: HTMLDivElement; let root: Root;
  beforeEach(async () => {
    await i18n.changeLanguage("en");
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); vi.restoreAllMocks(); });
  const render = async (value?: ThroughputSample) => {
    await act(async () => root.render(<ThroughputStatus throughput={value ? { ...beginThroughput("run"), sample: value } : null} />));
  };
  const open = async () => { await act(async () => container.querySelector("button")!.click()); return document.querySelector('[role="dialog"]')!; };
  it("shows the whole-turn average and accessible distinct generation details", async () => {
    await render(sample);
    expect(container.textContent).toBe("Average TPS 10");
    expect(container.querySelector("button")?.getAttribute("aria-label")).toContain("Turn complete");
    expect(container.querySelector("button span")?.getAttribute("title")).toContain("including waiting, tools and thinking");
    const dialog = await open();
    expect(dialog.textContent).toContain("49.5");
    expect(dialog.textContent).toContain("first-to-last output span");
    expect(dialog.textContent).toContain("first packet as one token");
    expect(dialog.textContent).toContain("not a GPU benchmark");
    expect(dialog.textContent).toContain("not live token-by-token");
    expect(dialog.textContent).toContain("Codex");
  });
  it("keeps partial and unavailable values missing, including generation reasons", async () => {
    await render({ ...sample, status: "partial" });
    expect(container.textContent).toBe("Average TPS —");
    const dialog = await open();
    expect(dialog.textContent).toContain("interrupted or failed");
    expect(dialog.textContent).not.toContain("49.5");
    await render({ ...sample, generation: null, generationReason: "reasoning" });
    expect(dialog.textContent).toContain("output includes reasoning");
    await render();
    expect(container.textContent).toBe("Average TPS —");
    expect(dialog.textContent).toContain("historical messages have no throughput data");
    expect(dialog.textContent).toContain("unsupported engines show no rate");
  });
  it("uses Chinese labels and report-driven updates without a polling timer", async () => {
    await i18n.changeLanguage("zh");
    // JSDOM implements requestAnimationFrame with a 60Hz interval. Isolate
    // frame scheduling so this assertion measures component-owned polling.
    vi.spyOn(window, "requestAnimationFrame").mockImplementation(() => 1);
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});
    const polling = vi.spyOn(window, "setInterval");
    await render({ ...sample, status: "running" });
    expect(container.textContent).toBe("平均 TPS 10");
    expect(container.querySelector("button span")?.getAttribute("title")).toContain("按引擎用量报告更新");
    await render({ ...sample, outputTokens: 200 });
    expect(container.textContent).toBe("平均 TPS 20");
    expect(polling).not.toHaveBeenCalled();
  });
  it("provides wrapping and viewport-bounded details for narrow layouts", async () => {
    container.style.width = "240px";
    await render(sample);
    const button = container.querySelector("button")!;
    expect(button.classList.contains("flex-wrap")).toBe(true);
    expect(button.classList.contains("max-w-full")).toBe(true);
    const dialog = await open();
    expect(dialog.closest('[data-rac]')?.parentElement?.className || dialog.parentElement?.className).toContain("max-w-[calc(100vw-2rem)]");
  });
});
