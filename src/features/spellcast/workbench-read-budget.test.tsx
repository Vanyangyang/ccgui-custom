import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@/lib/transport", () => ({ invoke, listen: vi.fn() }));
vi.mock("./CanvasWorkbench", () => ({ default: () => null }));
import i18n from "@/lib/i18n";
import { ReadFeedback, useWorkbenchRead } from "./WorkbenchSection";
import type { WorkbenchRead } from "./workbench-api";

globalThis.IS_REACT_ACT_ENVIRONMENT = true;
describe("read budget feedback", () => {
  let root: Root; let container: HTMLDivElement;
  const rejected = (code: string) => ({ ok: false, error: { code, retryable: false, outcomeUnknown: false } });
  function Host({ request }: { request: WorkbenchRead }) {
    const read = useWorkbenchRead<{ marker: string }>(request);
    return <><ReadFeedback {...read} />{read.data && <p data-snapshot>{read.data.marker}</p>}</>;
  }
  beforeEach(() => {
    invoke.mockReset(); container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  it.each(["zh", "en"])("Canvas oversize reports the exact 8 MiB limit without a nonexistent filter suggestion (%s)", async language => {
    await i18n.changeLanguage(language); invoke.mockResolvedValue(rejected("response_too_large"));
    await act(async () => root.render(<Host request={{ op: "canvas" }} />));
    const message = container.querySelector('[role="alert"]')?.textContent;
    expect(message).toContain("8 MiB"); expect(message).toContain("8,388,608");
    expect(message).not.toMatch(/缩小检索|narrow|search range|reduce.*search/i);
    expect(container.querySelector("[data-snapshot]")).toBeNull();
    expect(invoke).toHaveBeenCalledExactlyOnceWith("spellcast_workbench_read", { request: { op: "canvas" } });
  });
  it.each(["projects", "sigils"] as const)("%s retains the existing non-Canvas error", async op => {
    await i18n.changeLanguage("zh"); invoke.mockResolvedValue(rejected("response_too_large"));
    await act(async () => root.render(<Host request={{ op }} />));
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(i18n.t("spellcast.errors.response_too_large"));
    expect(container.textContent).not.toContain("8 MiB");
  });
  it("a failed Canvas refresh clears the previous snapshot and cannot expose partial content", async () => {
    await i18n.changeLanguage("zh"); invoke.mockResolvedValueOnce({ ok: true, data: { marker: "accepted synthetic snapshot" } }).mockResolvedValue(rejected("response_too_large"));
    await act(async () => root.render(<Host request={{ op: "canvas" }} />));
    expect(container.querySelector("[data-snapshot]")?.textContent).toBe("accepted synthetic snapshot");
    await act(async () => container.querySelector("button")!.click());
    expect(container.querySelector("[data-snapshot]")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("8 MiB");
    expect(invoke).toHaveBeenCalledTimes(2);
  });
});
