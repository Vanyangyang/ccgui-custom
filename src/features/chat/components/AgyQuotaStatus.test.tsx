import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import type { AgyQuotaSnapshot } from "@/lib/ipc";
import { AgyQuotaStatus } from "./AgyQuotaStatus";
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const NOW = 1_900_000_000;
const quota = (): AgyQuotaSnapshot => ({ status: "ready", source: "agy_usage", collectedAt: NOW, groups: [
  { id: "gemini", windows: { fiveHour: { usedPercentage: 0 }, sevenDay: { usedPercentage: 23.5 } } },
  { id: "third_party", windows: { fiveHour: { usedPercentage: 100 }, sevenDay: { usedPercentage: 40, resetsAt: NOW + 3660 } } },
] });
describe("AGY remaining usage status", () => {
  let container: HTMLDivElement, root: Root;
  const refresh = vi.fn(async () => {});
  beforeEach(async () => {
    await i18n.changeLanguage("en");
    i18n.addResourceBundle("en", "translation", { chat: {
      agyQuotaPlan: "AGY usage", agyQuotaDetails: "AGY usage details", agyQuotaViewUsage: "View usage",
      agyQuotaRemainingSummary: "5h {{fiveHour}} · Week {{sevenDay}} remaining",
      agyQuotaRemaining: "{{percentage}} remaining", agyQuotaGemini: "Gemini", agyQuotaThirdParty: "Third-party",
      agyQuotaSource: "Native AGY /usage", agyQuotaUnavailable: "AGY usage unavailable",
      agyQuotaCooldown: "Refresh cooldown", agyQuotaQueryFailed: "Could not update AGY usage",
    } }, true, true);
    refresh.mockClear();
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  async function render(snapshot?: AgyQuotaSnapshot, model = "gemini-pro", loading = false, now = NOW) {
    await act(async () => root.render(<AgyQuotaStatus snapshot={snapshot} model={model} loading={loading} refresh={refresh} now={now} />));
  }
  async function open() {
    await act(async () => container.querySelector("button")!.click());
    return document.querySelector('[role="dialog"]')!;
  }
  it("shows remaining = 100 - used and switches groups for known models", async () => {
    await render(quota());
    expect(container.textContent).toBe("5h 100% · Week 76.5% remaining");
    await render(quota(), "claude-sonnet-4");
    expect(container.textContent).toContain("5h 0% · Week 60% remaining");
    expect(container.querySelector("time")).toBeNull();
    expect(container.querySelector("button")?.getAttribute("aria-label")).toContain("reset");
    await render(quota(), "gpt-oss-120b");
    expect(container.textContent).toContain("Week 60% remaining");
  });
  it("does not guess an unknown model; details show both independent groups", async () => {
    await render(quota(), "unrecognized");
    expect(container.textContent).toBe("View usage");
    expect(container.querySelector("time")).toBeNull();
    const dialog = await open();
    const groups = dialog.querySelectorAll("section");
    expect(groups[0].textContent).toContain("100% remaining");
    expect(groups[0].textContent).toContain("76.5% remaining");
    expect(groups[1].textContent).toContain("0% remaining");
    expect(groups[1].textContent).toContain("60% remaining");
    const fills = [...dialog.querySelectorAll<HTMLElement>(".bg-chart-track > div")].map(node => node.style.width);
    expect(fills).toEqual(["100%", "76.5%", "0%", "60%"]);
    expect(dialog.textContent).toContain(new Date((NOW + 3660) * 1000).toLocaleString("en"));
    expect(dialog.textContent).toContain("in 1h 1m");
    expect(dialog.textContent).toContain(new Date(NOW * 1000).toLocaleString("en"));
    expect(dialog.textContent).toContain("Native AGY /usage");
    expect(dialog.textContent).not.toContain("Account");
    expect(refresh).not.toHaveBeenCalled();
    await act(async () => dialog.querySelector("button")!.click());
    expect(refresh).toHaveBeenCalledOnce();
  });
  it("uses missing dashes, expires percentages, and labels stale and query errors", async () => {
    await render();
    expect(container.textContent).toBe("5h — · Week — remaining");
    const dialog = await open();
    expect(dialog.textContent).toContain("AGY usage unavailable");
    await render({ ...quota(), status: "stale", errorCode: "query_timeout" });
    expect(container.querySelector("button")?.getAttribute("aria-label")).toContain("Stale");
    expect(dialog.textContent).toContain("Could not update AGY usage");
    await render({ ...quota(), status: "stale", errorCode: "refresh_cooldown" });
    expect(dialog.textContent).toContain("Refresh cooldown");
    await render(quota(), "gemini-pro", false, NOW + 3600);
    expect(container.textContent).toBe("5h — · Week — remaining");
    expect(dialog.textContent).toContain("over an hour old");
    expect(dialog.textContent).not.toContain("100%");
    expect(dialog.textContent).not.toContain(new Date(NOW * 1000).toLocaleString("en"));
    expect(dialog.textContent).not.toContain("$383.45");
    expect(dialog.textContent).not.toContain("$51.13");
  });
  it("supports keyboard dismissal and disables native refresh while loading", async () => {
    await render(quota(), "gemini-pro", true);
    const dialog = await open();
    expect(dialog.querySelector("button")?.disabled).toBe(true);
    await act(async () => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(refresh).not.toHaveBeenCalled();
  });
  it("shows AI credits only for a valid snapshot", async () => {
    await render({ ...quota(), credits: { remaining: 1250.5 } });
    const dialog = await open();
    expect(dialog.textContent).toContain("Credits");
    expect(dialog.textContent).toContain("1,250.5");
    await render({ status: "unavailable", groups: [], errorCode: "auth_changed", credits: { remaining: 9 } });
    expect(dialog.textContent).not.toContain("Credits");
    await render({ ...quota(), credits: { remaining: 0 } });
    expect(dialog.textContent).toMatch(/Credits\s*0/);
  });
});
