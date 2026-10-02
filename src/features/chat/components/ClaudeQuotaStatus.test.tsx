import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { ClaudeQuotaStatus } from "./ClaudeQuotaStatus";
import type { ClaudeQuotaSnapshot } from "@/lib/ipc";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const NOW = 1_900_000_000;

describe("composer subscription quota status", () => {
  let container: HTMLDivElement;
  let root: Root;
  const refresh = vi.fn(async () => {});
  beforeEach(async () => {
    await i18n.changeLanguage("en");
    refresh.mockClear();
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  async function render(snapshot?: ClaudeQuotaSnapshot, loading = false) {
    await act(async () => root.render(<ClaudeQuotaStatus snapshot={snapshot} loading={loading} refresh={refresh} now={NOW} />));
  }
  async function openDetails() {
    const trigger = container.querySelector("button")!;
    await act(async () => trigger.click());
    return document.querySelector('[role="dialog"]')!;
  }
  it("shows real zero, fractional percent, and a missing window without false zeros", async () => {
    await render({ status: "ready", collectedAt: NOW, windows: { fiveHour: { usedPercentage: 0 } } });
    expect(container.textContent).toBe("5h 0% · 7d —");
    expect(container.querySelector("button")?.getAttribute("aria-label")).toContain("Claude subscription · 5h 0% · 7d —");
    await render({ status: "ready", collectedAt: NOW, windows: { fiveHour: { usedPercentage: 0.8 }, sevenDay: { usedPercentage: 62 } } });
    expect(container.textContent).toBe("5h 0.8% · 7d 62%");
    await render(); expect(container.textContent).toBe("5h — · 7d —");
    expect(refresh).not.toHaveBeenCalled();
  });
  it("opens independent details with exact local reset, countdown and collection time", async () => {
    await render({ status: "ready", collectedAt: NOW - 30, windows: { fiveHour: { usedPercentage: 35, resetsAt: NOW + 3660 }, sevenDay: { usedPercentage: 62 } } });
    const details = await openDetails();
    expect(details).not.toBeNull();
    expect(details.textContent).toContain("5-hour usage");
    expect(details.textContent).toContain("7-day usage");
    expect(details.textContent).toContain(new Date((NOW + 3660) * 1000).toLocaleString("en"));
    expect(details.textContent).toContain("in 1h 1m");
    expect(details.textContent).toContain(new Date((NOW - 30) * 1000).toLocaleString("en"));
    expect(details.textContent).toContain("Reset time unavailable");
    expect(refresh).not.toHaveBeenCalled();
    const button = [...details.querySelectorAll("button")].find(button => button.textContent?.includes("Refresh usage"))!;
    await act(async () => button.click());
    expect(refresh).toHaveBeenCalledOnce();
  });
  it("exposes stale status accessibly and hides malformed or expired values", async () => {
    await render({ status: "ready", collectedAt: NOW - 120, windows: { fiveHour: { usedPercentage: 35 }, sevenDay: { usedPercentage: Infinity } } });
    expect(container.querySelector("button")?.getAttribute("aria-label")).toContain("Stale");
    const details = await openDetails();
    expect(details.textContent).toContain("Last known usage");
    expect(details.textContent).not.toContain("Infinity");
    await render({ status: "ready", collectedAt: NOW - 601, windows: { fiveHour: { usedPercentage: 35 } } });
    expect(container.textContent).toContain("5h 35%");
    expect(details.textContent).toContain("Last usage received");
    await render({ status: "ready", collectedAt: NOW - 3600, windows: { fiveHour: { usedPercentage: 35 } } });
    expect(container.textContent).toBe("5h — · 7d —");
    expect(details.textContent).toContain("over an hour old");
  });
  it("shows the CLI account and plan only inside details and clears them with a changed account", async () => {
    const account = { email: "long-account-name.with-extra-characters@example.com", plan: "Claude Team" };
    await render({ status: "ready", collectedAt: NOW, account, windows: { fiveHour: { usedPercentage: 0 } } });
    expect(container.textContent).toBe("5h 0% · 7d —");
    const details = await openDetails();
    expect(details.textContent).toContain(account.email);
    expect(details.textContent).toContain("Claude Team");
    expect(details.querySelector("dd")?.className).toContain("break-all");
    expect(refresh).not.toHaveBeenCalled();
    await render({ status: "unavailable", windows: {}, errorCode: "auth_changed" });
    expect(details.textContent).not.toContain(account.email);
    expect(details.textContent).not.toContain("Claude Team");
    expect([...details.querySelectorAll("dd")].slice(0, 2).map(node => node.textContent)).toEqual(["Not available", "Not available"]);
    await render({ status: "ready", collectedAt: NOW, account: { email: "other@example.com", plan: "Claude Max" }, windows: { fiveHour: { usedPercentage: 12 } } });
    expect(details.textContent).toContain("other@example.com");
    expect(details.textContent).toContain("Claude Max");
    expect(details.textContent).not.toContain(account.email);
  });
  it("can show a known plan without inventing an account or quota and renders labels as text", async () => {
    await render({ status: "unavailable", account: { plan: "Claude Pro" }, windows: {} });
    const details = await openDetails();
    expect(details.textContent).toContain("Claude Pro");
    expect(details.querySelector("dd")?.textContent).toBe("Not available");
    expect(container.textContent).toBe("5h — · 7d —");
    await render({ status: "unavailable", account: { email: "<img src=x onerror=alert(1)>", plan: "Claude Team" }, windows: {} });
    expect(details.textContent).toContain("<img src=x onerror=alert(1)>");
    expect(details.querySelector("img")).toBeNull();
  });
  it("supports keyboard opening and Escape closing, and prevents refresh while busy", async () => {
    await render({ status: "ready", collectedAt: NOW, windows: {} }, true);
    const trigger = container.querySelector("button")!;
    await act(async () => {
      trigger.focus();
      trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      trigger.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", bubbles: true, cancelable: true }));
    });
    const details = document.querySelector('[role="dialog"]')!;
    expect(details).not.toBeNull();
    expect(details.querySelector("button")?.disabled).toBe(true);
    await act(async () => details.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(refresh).not.toHaveBeenCalled();
  });
  it("localizes details in Chinese", async () => {
    await i18n.changeLanguage("zh");
    await render({ status: "stale", collectedAt: NOW - 150, account: { email: "reader@example.com", plan: "Claude Team" }, windows: { fiveHour: { usedPercentage: 35, resetsAt: NOW + 3660 } } });
    const details = await openDetails();
    expect(details.textContent).toContain("Claude 订阅");
    expect(details.textContent).toContain("账号");
    expect(details.textContent).toContain("订阅计划");
    expect(details.textContent).toContain("reader@example.com");
    expect(details.textContent).toContain("5 小时额度");
    expect(details.textContent).toContain("1 小时 1 分钟后");
    expect(details.textContent).toContain("旧数据");
  });
});
