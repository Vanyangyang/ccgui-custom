import { beforeEach, describe, expect, it, vi } from "vitest";
import { PANEL_TAB_KEY } from "./use-layout-panels";

describe("side panel active tab persistence", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("persists selected panel tab and restores it on reload", async () => {
    vi.resetModules();
    const first = await import("./use-layout-panels");
    expect(first.captureLayoutPanelRuntime()).toEqual({ panelTab: "files" });

    first.setLayoutPanelRuntime("changes");
    expect(localStorage.getItem(PANEL_TAB_KEY)).toBe("changes");

    vi.resetModules();
    const second = await import("./use-layout-panels");
    expect(second.captureLayoutPanelRuntime()).toEqual({ panelTab: "changes" });
  });

  it("falls back to files when persisted panel tab is blank", async () => {
    localStorage.setItem(PANEL_TAB_KEY, "   ");
    vi.resetModules();
    const mod = await import("./use-layout-panels");
    expect(mod.captureLayoutPanelRuntime()).toEqual({ panelTab: "files" });
  });
});
