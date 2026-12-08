import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import i18n from "@/lib/i18n";
import HtmlAnswer, { HTML_ANSWER_SANDBOX } from "./HtmlAnswer";
import { HTML_ANSWER_LIMIT_BYTES } from "./document";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("HtmlAnswer", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  const render = (source: string, complete: boolean, streaming: boolean) =>
    act(() => root.render(<HtmlAnswer source={source} complete={complete} streaming={streaming} />));

  it("never grants script execution to the view", () => {
    expect(HTML_ANSWER_SANDBOX.split(/\s+/)).toEqual(["allow-same-origin"]);
    render("<p>ok</p>", true, false);
    const frame = container.querySelector("iframe")!;
    expect(frame.getAttribute("sandbox")).toBe("allow-same-origin");
    expect(frame.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(frame.getAttribute("srcdoc")).toContain("<p>ok</p>");
  });

  it("shows progress while streaming and an alert when the fence never closed", () => {
    render("<p>par", false, true);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="status"]')?.textContent).toContain("正在生成 HTML 视图");
    render("<p>par", false, false);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("没有生成完整");
  });

  it("refuses oversized views but keeps the source reachable", () => {
    const big = `<p>${"x".repeat(HTML_ANSWER_LIMIT_BYTES)}</p>`;
    render(big, true, false);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("256 KB");
    const toggle = Array.from(container.querySelectorAll("button")).find(button => button.textContent?.includes("查看源码"))!;
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
  });

  it("opens the full-screen view in a modal dialog and closes it again", () => {
    render("<h2>计划</h2>", true, false);
    const open = Array.from(container.querySelectorAll("button")).find(button => button.textContent?.includes("全屏"))!;
    act(() => open.click());
    const dialog = container.querySelector("dialog")!;
    expect(dialog.hasAttribute("open")).toBe(true);
    expect(dialog.querySelector("iframe")?.getAttribute("sandbox")).toBe("allow-same-origin");
    const exit = Array.from(dialog.querySelectorAll("button")).find(button => button.textContent?.includes("退出全屏"))!;
    act(() => exit.click());
    expect(container.querySelector("dialog")).toBeNull();
  });
});
