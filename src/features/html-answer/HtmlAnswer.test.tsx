import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { sessionKey, useChatStore } from "@/features/chat/store";
import HtmlAnswer, { HTML_ANSWER_SANDBOX } from "./HtmlAnswer";
import { HtmlAnswerSidePanel } from "./HtmlAnswerSidePanel";
import { subscribeTheme } from "./HtmlFrame";
import { HTML_ANSWER_LIMIT_BYTES } from "./document";
import { registerSidePanelOpener, useHtmlWorkbenchStore } from "./workbench-store";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TEST_SESSION = {
  engine: "claude" as const,
  sessionId: "plan-session-1",
  workspacePath: "/repo/plan-demo",
};
const TEST_SESSION_KEY = sessionKey(
  TEST_SESSION.engine,
  TEST_SESSION.sessionId,
  TEST_SESSION.workspacePath,
);

const RICH_PLAN_HTML = `
<h1>分批提交与治理方案</h1>
<div class="cc-tldr">
  <p>建议先推 1–6 批（101.0 MB），并对 D1 采用 Git LFS、D2 采用精简基线。</p>
</div>
<h2>方案对比</h2>
<p id="quote-para">需要压测验证内存峰值与冷启动延迟表现</p>
<div class="cc-decision" data-decision="D1" data-decision-title="PoC 资产托管">
  <div data-option="lfs" data-option-label="启用 Git LFS 托管" data-recommended="true">启用 Git LFS 托管</div>
  <div data-option="direct" data-option-label="直接普通 Git 提交">直接普通 Git 提交</div>
</div>
<div class="cc-decision" data-decision="D2" data-decision-title="基准包策略">
  <div data-option="prune" data-option-label="保留近 2 版基线" data-recommended="true">保留近 2 版基线</div>
  <div data-option="full" data-option-label="保留全量快照">保留全量快照</div>
</div>
<h3>实施与回滚</h3>
<details id="d-steps"><summary>执行步骤</summary><p>按批次顺序推送并校验 CI。</p></details>
<details id="d-rollback"><summary>回滚预案</summary><p>使用 git revert 安全回退。</p></details>
<figure>
  <img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=" alt="存储架构示意" />
</figure>
`;

/** Populate a jsdom iframe's contentDocument from its srcdoc attribute and fire load. */
function hydrateIframe(frame: HTMLIFrameElement): Document {
  const srcDoc = frame.getAttribute("srcdoc") ?? "";
  const doc = frame.contentDocument;
  if (!doc) throw new Error("iframe contentDocument is unavailable in test environment");
  const parsed = new DOMParser().parseFromString(srcDoc, "text/html");
  doc.head.innerHTML = parsed.head.innerHTML;
  doc.body.innerHTML = parsed.body.innerHTML;
  for (const attr of Array.from(doc.documentElement.attributes)) {
    doc.documentElement.removeAttribute(attr.name);
  }
  for (const attr of Array.from(parsed.documentElement.attributes)) {
    doc.documentElement.setAttribute(attr.name, attr.value);
  }
  act(() => {
    frame.dispatchEvent(new Event("load"));
  });
  return doc;
}

function setNativeTextareaValue(textarea: HTMLTextAreaElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  setter?.call(textarea, value);
  textarea.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("HtmlAnswer", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    useHtmlWorkbenchStore.getState().resetForTests();
    useChatStore.setState({
      active: null,
      drafts: {},
    });
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    document.documentElement.removeAttribute("data-theme-preset");
    document.documentElement.removeAttribute("data-accent");
    document.documentElement.classList.remove("dark");
    useHtmlWorkbenchStore.getState().resetForTests();
    vi.restoreAllMocks();
  });

  const render = (
    source: string,
    complete: boolean,
    streaming: boolean,
    extra?: { sessionKey?: string; workspacePath?: string },
  ) =>
    act(() =>
      root.render(
        <HtmlAnswer
          source={source}
          complete={complete}
          streaming={streaming}
          sessionKey={extra?.sessionKey}
          workspacePath={extra?.workspacePath}
        />,
      ),
    );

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

  it("refuses oversized views and toggles source preview cleanly", () => {
    const big = `<p>${"x".repeat(HTML_ANSWER_LIMIT_BYTES)}</p>`;
    render(big, true, false);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("256 KB");
    const toggle = Array.from(container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("查看源码"),
    )!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.textContent).toContain(i18n.t("htmlAnswer.hideSource"));
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  });

  it("opens full-screen in a document.body Portal and closes on button click or Escape inside iframe", () => {
    render("<h2>计划总览</h2><p>正文</p>", true, false);
    const open = Array.from(container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("全屏"),
    )!;
    act(() => open.click());

    const dialog = document.body.querySelector('[role="dialog"][aria-modal="true"]')!;
    expect(dialog).not.toBeNull();
    expect(container.contains(dialog)).toBe(false);
    expect(dialog.querySelector("iframe")?.getAttribute("sandbox")).toBe("allow-same-origin");

    const exit = Array.from(dialog.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("退出全屏"),
    )!;
    act(() => exit.click());
    expect(document.body.querySelector('[role="dialog"][aria-modal="true"]')).toBeNull();

    // Re-open and verify Escape dispatched inside the iframe exits full-screen.
    act(() => open.click());
    const reopened = document.body.querySelector('[role="dialog"][aria-modal="true"]')!;
    expect(reopened).not.toBeNull();
    const portalFrame = reopened.querySelector("iframe")!;
    const frameDoc = hydrateIframe(portalFrame);
    const FrameKeyboardEvent = frameDoc.defaultView?.KeyboardEvent ?? KeyboardEvent;
    act(() => {
      frameDoc.body.dispatchEvent(
        new FrameKeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    expect(document.body.querySelector('[role="dialog"][aria-modal="true"]')).toBeNull();
  });

  it("displays title and decision badges inline and switches active plan via openInSidePanel", () => {
    const opener = vi.fn();
    const unregister = registerSidePanelOpener(opener);
    try {
      act(() =>
        root.render(
          <>
            <HtmlAnswer
              source={RICH_PLAN_HTML}
              complete
              streaming={false}
              sessionKey={TEST_SESSION_KEY}
              workspacePath={TEST_SESSION.workspacePath}
            />
            <HtmlAnswer
              source="<h1>备选方案 B</h1><p>简要内容</p>"
              complete
              streaming={false}
              sessionKey={TEST_SESSION_KEY}
              workspacePath={TEST_SESSION.workspacePath}
            />
          </>,
        ),
      );

      const sections = container.querySelectorAll("section.html-answer");
      expect(sections).toHaveLength(2);
      expect(sections[0].textContent).toContain("分批提交与治理方案");
      expect(sections[0].textContent).toContain(i18n.t("htmlAnswer.decisionCount", { count: 2 }));

      const openFirst = Array.from(sections[0].querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes(i18n.t("htmlAnswer.openSidePanel")),
      )!;
      act(() => openFirst.click());

      expect(opener).toHaveBeenCalledTimes(1);
      const firstActiveId = useHtmlWorkbenchStore.getState().activeViewId;
      expect(firstActiveId).toBeTruthy();
      expect(sections[0].textContent).toContain(i18n.t("htmlAnswer.activeInSidePanel"));

      const openSecond = Array.from(sections[1].querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes(i18n.t("htmlAnswer.openSidePanel")),
      )!;
      act(() => openSecond.click());

      const secondActiveId = useHtmlWorkbenchStore.getState().activeViewId;
      expect(secondActiveId).toBeTruthy();
      expect(secondActiveId).not.toBe(firstActiveId);
      expect(opener).toHaveBeenCalledTimes(2);
      expect(sections[1].textContent).toContain(i18n.t("htmlAnswer.activeInSidePanel"));
    } finally {
      unregister();
    }
  });

  it("shrinks inline iframe height from #ccgui-doc-root when <details> collapses", () => {
    vi.useFakeTimers();
    try {
      render(
        "<details open id='box'><summary>细节</summary><p>展开内容</p></details>",
        true,
        false,
      );
      const frame = container.querySelector("iframe")!;
      const doc = frame.contentDocument!;
      const parsed = new DOMParser().parseFromString(frame.getAttribute("srcdoc") ?? "", "text/html");
      doc.head.innerHTML = parsed.head.innerHTML;
      doc.body.innerHTML = parsed.body.innerHTML;

      const docRoot = doc.getElementById("ccgui-doc-root")!;
      expect(docRoot).not.toBeNull();

      let currentHeight = 520;
      vi.spyOn(docRoot, "getBoundingClientRect").mockImplementation(
        () =>
          ({
            top: 0,
            left: 0,
            right: 600,
            bottom: currentHeight,
            width: 600,
            height: currentHeight,
            x: 0,
            y: 0,
            toJSON: () => ({}),
          }) as DOMRect,
      );

      act(() => {
        frame.dispatchEvent(new Event("load"));
        vi.runOnlyPendingTimers();
      });
      const expandedHeight = Number.parseInt(frame.style.height, 10);
      expect(expandedHeight).toBeGreaterThanOrEqual(520);

      // Collapse <details> and simulate #ccgui-doc-root shrinking back down.
      const details = doc.getElementById("box") as HTMLDetailsElement;
      details.open = false;
      currentHeight = 160;
      act(() => {
        details.dispatchEvent(new Event("toggle"));
        vi.runOnlyPendingTimers();
      });
      const collapsedHeight = Number.parseInt(frame.style.height, 10);
      expect(collapsedHeight).toBeLessThan(expandedHeight);
      expect(expandedHeight - collapsedHeight).toBe(520 - 160);
    } finally {
      vi.useRealTimers();
    }
  });

  it("subscribes to data-theme-preset and data-accent changes and refreshes rendered theme", async () => {
    const onThemeChange = vi.fn();
    const unsubscribe = subscribeTheme(onThemeChange);

    // Verify HtmlAnswer re-builds srcdoc when data-theme-preset / data-accent changes resolved tokens.
    const originalGetComputedStyle = window.getComputedStyle.bind(window);
    vi.spyOn(window, "getComputedStyle").mockImplementation((el, pseudo) => {
      const base = originalGetComputedStyle(el, pseudo);
      if (el !== document.documentElement) return base;
      const preset = document.documentElement.getAttribute("data-theme-preset");
      const accent = document.documentElement.getAttribute("data-accent");
      return new Proxy(base, {
        get(target, prop, receiver) {
          if (prop === "getPropertyValue") {
            return (name: string) => {
              if (name.startsWith("--") && !/font|mono/i.test(name)) {
                if (accent === "emerald") return "#10b981";
                if (preset === "black-red") return "#dc2626";
              }
              return target.getPropertyValue(name);
            };
          }
          const value = Reflect.get(target, prop, receiver);
          return typeof value === "function" ? value.bind(target) : value;
        },
      });
    });

    try {
      render("<h2>主题响应</h2>", true, false);
      const initialSrcDoc = container.querySelector("iframe")!.getAttribute("srcdoc") ?? "";

      await act(async () => {
        document.documentElement.setAttribute("data-theme-preset", "black-red");
        await Promise.resolve();
      });
      expect(onThemeChange).toHaveBeenCalledTimes(1);
      const presetSrcDoc = container.querySelector("iframe")!.getAttribute("srcdoc") ?? "";
      expect(presetSrcDoc).toContain("#dc2626");
      expect(presetSrcDoc).not.toBe(initialSrcDoc);

      await act(async () => {
        document.documentElement.setAttribute("data-accent", "emerald");
        await Promise.resolve();
      });
      expect(onThemeChange).toHaveBeenCalledTimes(2);
      const updatedSrcDoc = container.querySelector("iframe")!.getAttribute("srcdoc") ?? "";
      expect(updatedSrcDoc).toContain("#10b981");
      expect(updatedSrcDoc).not.toBe(presetSrcDoc);
    } finally {
      unsubscribe();
    }
  });

  it("supports TOC, details bulk toggle, width/zoom, decision toggle, selection annotation to draft without sending, and image lightbox in HtmlAnswerSidePanel", async () => {
    vi.useFakeTimers();
    const sendSpy = vi.fn();
    useChatStore.setState({
      active: TEST_SESSION,
      drafts: {},
      send: sendSpy as unknown as ReturnType<typeof useChatStore.getState>["send"],
    });

    const viewId = `${TEST_SESSION_KEY}:plan-1`;
    useHtmlWorkbenchStore.getState().registerView({
      id: viewId,
      sessionKey: TEST_SESSION_KEY,
      workspacePath: TEST_SESSION.workspacePath,
      source: RICH_PLAN_HTML,
      title: "分批提交与治理方案",
      summary: "建议先推 1–6 批",
      decisionCount: 2,
      headingCount: 3,
      updatedAt: Date.now(),
    });
    useHtmlWorkbenchStore.getState().openInSidePanel(viewId);

    try {
      act(() => {
        root.render(<HtmlAnswerSidePanel />);
      });

      const frame = container.querySelector("iframe")!;
      expect(frame.getAttribute("sandbox")).toBe("allow-same-origin");
      const doc = hydrateIframe(frame);

      // 1. Auto-extracted h1-h3 TOC
      const tocButton = Array.from(container.querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes(i18n.t("htmlAnswer.toc")),
      )!;
      expect(tocButton.textContent).toContain("(3)");
      act(() => tocButton.click());

      const tocNav = container.querySelector(`nav[aria-label="${i18n.t("htmlAnswer.toc")}"]`)!;
      expect(tocNav).not.toBeNull();
      expect(tocNav.textContent).toContain("分批提交与治理方案");
      expect(tocNav.textContent).toContain("方案对比");
      expect(tocNav.textContent).toContain("实施与回滚");

      const h2 = doc.querySelector("h2")!;
      const scrollSpy = vi.fn();
      h2.scrollIntoView = scrollSpy;
      const tocH2Btn = Array.from(tocNav.querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes("方案对比"),
      )!;
      act(() => tocH2Btn.click());
      expect(scrollSpy).toHaveBeenCalledTimes(1);

      // 2. Bulk expand / collapse <details>
      const detailsEls = Array.from(doc.querySelectorAll("details")) as HTMLDetailsElement[];
      expect(detailsEls).toHaveLength(2);
      expect(detailsEls.every((d) => !d.open)).toBe(true);

      const expandAllBtn = container.querySelector<HTMLButtonElement>(
        `button[aria-label="${i18n.t("htmlAnswer.expandAllDetails")}"]`,
      )!;
      act(() => expandAllBtn.click());
      expect(detailsEls.every((d) => d.open)).toBe(true);

      const collapseAllBtn = container.querySelector<HTMLButtonElement>(
        `button[aria-label="${i18n.t("htmlAnswer.collapseAllDetails")}"]`,
      )!;
      act(() => collapseAllBtn.click());
      expect(detailsEls.every((d) => !d.open)).toBe(true);

      // 3. Width mode and zoom controls
      expect(doc.documentElement.dataset.width).toBe("measure");
      expect(doc.documentElement.style.getPropertyValue("--ccgui-zoom")).toBe("1");

      const fullWidthBtn = Array.from(container.querySelectorAll("button")).find(
        (btn) => btn.textContent?.trim() === i18n.t("htmlAnswer.widthFull"),
      )!;
      act(() => fullWidthBtn.click());
      expect(doc.documentElement.dataset.width).toBe("full");

      const zoomInBtn = container.querySelector<HTMLButtonElement>(
        `button[aria-label="${i18n.t("htmlAnswer.zoomIn")}"]`,
      )!;
      act(() => zoomInBtn.click());
      expect(doc.documentElement.style.getPropertyValue("--ccgui-zoom")).toBe("1.1");
      expect(container.textContent).toContain("110%");

      const zoomResetBtn = container.querySelector<HTMLButtonElement>(
        `button[aria-label="${i18n.t("htmlAnswer.zoomReset")}"]`,
      )!;
      act(() => zoomResetBtn.click());
      expect(doc.documentElement.style.getPropertyValue("--ccgui-zoom")).toBe("1");

      // 4. Decision option selection toggles data-cc-selected="true" and updates footer
      const optionLfs = doc.querySelector<HTMLElement>('[data-decision="D1"] [data-option="lfs"]')!;
      const optionDirect = doc.querySelector<HTMLElement>(
        '[data-decision="D1"] [data-option="direct"]',
      )!;
      act(() => optionLfs.click());
      expect(optionLfs.getAttribute("data-cc-selected")).toBe("true");
      expect(optionDirect.hasAttribute("data-cc-selected")).toBe(false);
      expect(container.textContent).toContain(
        i18n.t("htmlAnswer.decisionsSelectedCount", { count: 1 }),
      );

      // Clicking the same option again toggles it off, then re-select for backfill
      act(() => optionLfs.click());
      expect(optionLfs.hasAttribute("data-cc-selected")).toBe(false);
      act(() => optionLfs.click());
      expect(optionLfs.getAttribute("data-cc-selected")).toBe("true");

      // 5. Text selection -> inline annotation -> structured Markdown written to drafts[sessionKey], never sent
      const quotePara = doc.getElementById("quote-para")!;
      const textNode = quotePara.firstChild!;
      vi.spyOn(doc, "getSelection").mockReturnValue({
        isCollapsed: false,
        rangeCount: 1,
        toString: () => "需要压测验证内存峰值",
        getRangeAt: () =>
          ({
            startContainer: textNode,
            getBoundingClientRect: () => ({
              top: 24,
              left: 16,
              bottom: 44,
              right: 180,
              width: 164,
              height: 20,
            }),
          }) as unknown as Range,
      } as unknown as Selection);

      const FrameMouseEvent = doc.defaultView?.MouseEvent ?? MouseEvent;
      act(() => {
        doc.dispatchEvent(new FrameMouseEvent("mouseup", { bubbles: true }));
        vi.runOnlyPendingTimers();
      });

      const annotateRegion = container.querySelector(
        `[role="region"][aria-label="${i18n.t("htmlAnswer.annotateTitle")}"]`,
      )!;
      expect(annotateRegion).not.toBeNull();
      expect(annotateRegion.textContent).toContain("需要压测验证内存峰值");
      expect(annotateRegion.textContent).toContain("方案对比");

      const changeKindBtn = Array.from(annotateRegion.querySelectorAll("button")).find(
        (btn) => btn.textContent?.trim() === i18n.t("htmlAnswer.kindChange"),
      )!;
      act(() => changeKindBtn.click());

      const noteTextarea = annotateRegion.querySelector("textarea")!;
      act(() => setNativeTextareaValue(noteTextarea, "请补充峰值内存与回滚耗时压测数据"));

      const addBtn = Array.from(annotateRegion.querySelectorAll("button")).find(
        (btn) => btn.textContent?.trim() === i18n.t("htmlAnswer.annotateAdd"),
      )!;
      act(() => addBtn.click());

      expect(container.textContent).toContain(i18n.t("htmlAnswer.annotationsCount", { count: 1 }));

      const submitBtn = Array.from(container.querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes(i18n.t("htmlAnswer.verdictApproveWithNotes")),
      )!;
      act(() => submitBtn.click());

      const writtenDraft = useChatStore.getState().drafts[TEST_SESSION_KEY] ?? "";
      expect(writtenDraft).toContain("分批提交与治理方案");
      expect(writtenDraft).toContain("D1");
      expect(writtenDraft).toContain("启用 Git LFS 托管");
      expect(writtenDraft).toContain(i18n.t("htmlAnswer.kindChange"));
      expect(writtenDraft).toContain("需要压测验证内存峰值");
      expect(writtenDraft).toContain("请补充峰值内存与回滚耗时压测数据");
      expect(sendSpy).not.toHaveBeenCalled();
      expect(container.textContent).toContain(i18n.t("htmlAnswer.insertedToDraft"));

      // 6. Click <img> inside iframe opens native ImageLightbox in document.body
      const img = doc.querySelector("img")!;
      act(() => img.click());
      const lightboxImg = Array.from(document.body.querySelectorAll("img")).find(
        (el) => !container.contains(el) && el.getAttribute("alt") === "存储架构示意",
      );
      expect(lightboxImg).toBeTruthy();

      act(() => {
        vi.runOnlyPendingTimers();
      });
    } finally {
      vi.useRealTimers();
    }
  });
});
