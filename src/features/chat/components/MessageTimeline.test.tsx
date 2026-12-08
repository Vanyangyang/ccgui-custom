import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { formatDuration } from "./format-duration";
import { MessageRow, MessageTimeline } from "./MessageTimeline";
import type { Message, SessionMeta } from "@/lib/ipc";
import { EMPTY_SESSION } from "../store/stream";
import { useChatStore } from "../store";
import { buildAgentBlock } from "./agent-block";
import i18n from "@/lib/i18n";

const searchHarness = vi.hoisted(() => ({
  handlers: new Map<string, () => void>(),
  scrollToIndex: vi.fn(),
  scrollToOffset: vi.fn(),
}));

vi.mock("@/features/shortcuts/runtime", () => ({
  registerShortcutHandler: (name: string, handler: () => void) => {
    searchHarness.handlers.set(name, handler);
    return () => searchHarness.handlers.delete(name);
  },
}));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: (options: { count: number }) => ({
    getVirtualItems: () => Array.from({ length: options.count }, (_, index) => ({ index, key: index, start: index * 72 })),
    getTotalSize: () => options.count * 72,
    measureElement: () => {},
    scrollToIndex: searchHarness.scrollToIndex,
    scrollToOffset: searchHarness.scrollToOffset,
  }),
}));

// React's act() environment flag — same setup as Markdown.test.tsx.
const actEnvironment = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
actEnvironment.IS_REACT_ACT_ENVIRONMENT = true;

// jsdom has no ResizeObserver (CollapsibleMessage measures with it); stub
// it the same way CollapsibleMessage.test.tsx does.
class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal("ResizeObserver", ResizeObserverStub);
vi.stubGlobal("IntersectionObserver", ResizeObserverStub);

describe("timeline search within bounded process history", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    searchHarness.scrollToIndex.mockClear();
    searchHarness.scrollToOffset.mockClear();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  async function renderTimeline(extraMatches = false) {
    const messages: Message[] = Array.from({ length: 500 }, (_, index) => ({
      seq: index + 1,
      role: "tool",
      text: `工具 ${index} ${[0, 80, 499].includes(index) ? "目标🙂" : "普通"}${extraMatches && index === 0 ? " 目标🙂" : ""}`,
      ts: null,
    }));
    if (extraMatches) messages.unshift({ seq: 0, role: "user", text: "目标🙂", ts: null });
    await act(async () => {
      root.render(<MessageTimeline session={{ ...EMPTY_SESSION, messages }} streaming={false} onLoadEarlier={() => {}} workspacePath="/ws" />);
    });
  }

  async function click(label: string) {
    const button = [...container.querySelectorAll<HTMLButtonElement>("button")].find((element) => element.getAttribute("aria-label") === label || element.textContent === label);
    expect(button, label).toBeTruthy();
    await act(async () => button!.click());
  }

  async function search(query: string) {
    if (!container.querySelector("search input")) await act(async () => searchHarness.handlers.get("chatSearch")!());
    const input = container.querySelector<HTMLInputElement>("search input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }

  it("centers each selected occurrence within the same mounted message", async () => {
    const message: Message = { seq: 1, role: "user", text: "第一处焚石\n\n第二处焚石", ts: null };
    await act(async () => root.render(<MessageTimeline session={{ ...EMPTY_SESSION, messages: [message] }} streaming={false} onLoadEarlier={() => {}} workspacePath="/ws" />));
    const viewport = container.querySelector("[data-virtual-inner]")!.parentElement!;
    Object.defineProperty(viewport, "clientHeight", { value: 400 });
    const rangeRects = Object.getOwnPropertyDescriptor(Range.prototype, "getClientRects");
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value(this: Range) { return [new DOMRect(120, this.startOffset === 3 ? 600 : 1600, 20, 16)]; },
    });
    const nextFrame = () => act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    try {
      await search("焚石");
      await nextFrame();
      expect(searchHarness.scrollToOffset).toHaveBeenLastCalledWith(408);
      expect(container.querySelector("[data-timeline-search-current]")).toBeTruthy();
      await click(i18n.t("chat.searchNextMatch"));
      await nextFrame();
      expect(searchHarness.scrollToOffset).toHaveBeenLastCalledWith(1408);
      expect(searchHarness.scrollToIndex).not.toHaveBeenCalled();
      await click(i18n.t("chat.searchClose"));
      expect(container.querySelector("[data-timeline-search-current]")).toBeNull();
    } finally {
      if (rangeRects) Object.defineProperty(Range.prototype, "getClientRects", rangeRects);
      else Reflect.deleteProperty(Range.prototype, "getClientRects");
    }
  });

  it("opens a manually collapsed group and navigates matches across its pages", async () => {
    await renderTimeline();
    await click("工具调用 500 次");
    await search("目标🙂");
    expect(container.querySelector("button[aria-expanded]")!.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("工具 0 目标🙂");
    expect(container.textContent).toContain("1/3");
    expect(container.querySelectorAll("li").length).toBeLessThanOrEqual(40);
    await click(i18n.t("chat.searchNextMatch"));
    expect(container.textContent).toContain("工具 80 目标🙂");
    expect(container.textContent).toContain("2/3");
    await click(i18n.t("chat.searchNextMatch"));
    expect(container.textContent).toContain("工具 499 目标🙂");
    await click(i18n.t("chat.searchPrevMatch"));
    expect(container.textContent).toContain("工具 80 目标🙂");
    expect(container.querySelectorAll("li").length).toBeLessThanOrEqual(40);
  });

  it("reopens the same single hit after a manual collapse and handles a changed query", async () => {
    await renderTimeline();
    await search("工具 80 目标🙂");
    expect(container.textContent).toContain("工具 80 目标🙂");
    await click("工具调用 500 次");
    await click(i18n.t("chat.searchNextMatch"));
    expect(container.querySelector("button[aria-expanded]")!.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("工具 80 目标🙂");
    await search("工具 0 目标🙂");
    expect(container.textContent).toContain("工具 0 目标🙂");
    await click(i18n.t("chat.searchClose"));
    await search("工具 499 目标🙂");
    expect(container.textContent).toContain("工具 499 目标🙂");
  });

  it.each(["codex", "claude", "agy"])("renders a completed ccgui-html fence as a script-less view for %s, including history reload", async (engine) => {
    await import("./Markdown");
    await import("@/features/html-answer/HtmlAnswer");
    const source = "```ccgui-html\n<h2>分批计划</h2><script>window.parent.hacked = true</script><p onclick=\"x()\">第 2 批待确认</p>\n```";
    const render = async (text: string, live: boolean) => {
      await act(async () => root.render(<MessageRow engine={engine} message={{ seq: 2, role: "assistant", text, ts: null, live }} workspacePath="/ws" turnFinal={!live} />));
    };
    await render(source.slice(0, -3), true);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("[role=status]")?.textContent).toContain("KB");
    await render(source, false);
    const frame = container.querySelector("iframe")!;
    expect(frame).not.toBeNull();
    expect(frame.getAttribute("sandbox")).toBe("allow-same-origin");
    const doc = frame.getAttribute("srcdoc")!;
    expect(doc).toContain("分批计划");
    expect(doc).not.toContain("<script");
    expect(doc).not.toContain("onclick");
    await act(async () => root.render(null));
    await render(source, false);
    expect(container.querySelector("iframe")?.getAttribute("srcdoc")).toContain("第 2 批待确认");
  });

  it("keeps ccgui-html fences as code for engines without the view guidance", async () => {
    await import("./Markdown");
    await act(async () => root.render(<MessageRow engine="cursor" message={{ seq: 2, role: "assistant", text: "```ccgui-html\n<h2>x</h2>\n```", ts: null, live: false }} workspacePath="/ws" turnFinal />));
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.textContent).toContain("<h2>x</h2>");
  });
  it("shows a Codex Desktop turn's stage and Desktop's own model in the tail", async () => {
    const messages: Message[] = [{ seq: 1, role: "user", text: "好的", ts: null }];
    const render = async (stage: "running" | "approval") => {
      await act(async () => {
        root.render(
          <MessageTimeline
            session={{
              ...EMPTY_SESSION,
              messages,
              streaming: true,
              activeModel: "gpt-tab-pick",
              handoff: { stage, model: "gpt-6.1-sol", effort: null },
            }}
            streaming
            onLoadEarlier={() => {}}
            workspacePath="/ws"
          />,
        );
      });
    };
    await render("running");
    const status = () => container.querySelector('[role="status"]')!;
    expect(status().textContent).toContain(i18n.t("chat.handoff.running"));
    expect(status().textContent).toContain("gpt-6.1-sol");
    expect(status().textContent).not.toContain("gpt-tab-pick");
    expect(status().textContent).not.toContain(i18n.t("chat.handoff.attention"));
    await render("approval");
    expect(status().textContent).toContain(i18n.t("chat.handoff.approval"));
    expect(status().textContent).toContain(i18n.t("chat.handoff.attention"));
  });

  it.each(["waiting", "requires_action"] as const)("shows native %s activity after the response seals", async (nativeActivity) => {
    await act(async () => root.render(<MessageTimeline
      session={{ ...EMPTY_SESSION, streaming: true, nativeActivity, messages: [
        { seq: 1, role: "user", text: "Build", ts: null },
        { seq: 2, role: "assistant", text: "Background work started", ts: null, live: false },
      ] }} streaming onLoadEarlier={() => {}} workspacePath="/ws"
    />));
    expect(container.querySelector('[role="status"]')?.textContent).toContain(i18n.t(nativeActivity === "waiting" ? "chat.nativeWaiting" : "chat.nativeRequiresAction"));
    expect(container.textContent).toContain("Background work started");
  });

  it.each(["complete", "interrupted", "error"] as const)("keeps earlier turn summaries visible through sending, streaming and %s", async (outcome) => {
    const completed: Message[] = [
      { seq: 1, role: "user", text: "第一轮", ts: null },
      { seq: 2, role: "tool", text: "读取文件", ts: null },
      { seq: 3, role: "assistant", text: "第一轮回答🙂", ts: null, durationMs: 10_000,
        usage: { input_tokens: 100, cache_read_input_tokens: 900, output_tokens: 200 } },
    ];
    const summaries = () => [...container.querySelectorAll(`[role="group"][aria-label="${i18n.t("chat.turnSummaryLabel")}"]`)];
    const render = async (messages: Message[], streaming: boolean) => {
      await act(async () => root.render(<MessageTimeline
        session={{ ...EMPTY_SESSION, messages, streaming,
          interrupted: !streaming && outcome === "interrupted",
          error: !streaming && outcome === "error" ? "运行失败" : null,
        }} streaming={streaming} onLoadEarlier={() => {}} workspacePath="/ws"
      />));
    };
    await render(completed, false);
    const summary = summaries()[0];
    expect(summary.textContent).toContain("↑1k ↓200");
    expect(summary.textContent).toContain("90%");
    expect(summary.textContent).toContain("20 tok/s");
    const content = summary.textContent;

    // A new prompt makes the timeline live before any assistant row arrives.
    const nextTurn: Message[] = [...completed, { seq: 4, role: "user", text: "下一轮", ts: null }];
    await render(nextTurn, true);
    expect(summaries()).toEqual([summary]);
    expect(summary.textContent).toBe(content);

    // A sealed segment and a steering message still belong to
    // the active turn; none of them should expose its provisional footer.
    const inFlight: Message[] = [...nextTurn,
      { seq: 5, role: "assistant", text: "处理中", ts: null, live: false },
      { seq: 6, role: "user", text: "补充要求", ts: null, steer: true },
      { seq: 7, role: "tool", text: "继续读取", ts: null, live: true },
      { seq: 8, role: "assistant", text: "正在生成🙂", ts: null, live: true },
    ];
    await render(inFlight, true);
    expect(summaries()).toEqual([summary]);
    expect(summary.textContent).toBe(content);
    await render(inFlight.map((message) => message.seq === 8 ? { ...message, live: false } : message), true);
    expect(summaries()).toEqual([summary]);

    await render(inFlight.map((message) => message.seq === 8
      ? { ...message, live: false, durationMs: 2_000 }
      : message.live ? { ...message, live: false } : message), false);
    expect(summaries()).toHaveLength(2);
    expect(summaries()[0]).toBe(summary);
    expect(summary.textContent).toBe(content);
  });

  it.each(["waiting", "running"] as const)("shows an unconfirmed stop and restores native %s without losing the reply", async (nativeActivity) => {
    const messages: Message[] = [
      { seq: 1, role: "user", text: "Build", ts: null },
      { seq: 2, role: "assistant", text: "已生成的回复内容🙂", ts: null, live: false },
    ];
    const render = async (interruptRequestedAt: number | null) => {
      await act(async () => root.render(<MessageTimeline
        session={{ ...EMPTY_SESSION, streaming: true, nativeActivity, interruptRequestedAt, messages }}
        streaming onLoadEarlier={() => {}} workspacePath="/ws"
      />));
    };
    const status = () => container.querySelector('[role="status"]')!;
    const activeLabel = i18n.t(nativeActivity === "waiting" ? "chat.nativeWaiting" : "chat.thinking");

    await render(null);
    expect(status().textContent).toContain(activeLabel);
    expect(container.textContent).toContain(messages[1].text);

    await render(1);
    expect(status().textContent).toContain(i18n.t("chat.stopping"));
    expect(status().textContent).toContain(i18n.t("chat.stoppingAttention"));
    expect(status().textContent).not.toContain(activeLabel);
    expect(container.textContent).toContain(messages[1].text);

    await render(null);
    expect(status().textContent).toContain(activeLabel);
    expect(status().textContent).not.toContain(i18n.t("chat.stopping"));
    expect(status().textContent).not.toContain(i18n.t("chat.stoppingAttention"));
    expect(container.textContent).toContain(messages[1].text);
  });

  it("maps occurrences rather than item counts after matches in an earlier row", async () => {
    await renderTimeline(true);
    await search("目标🙂");
    expect(container.textContent).toContain("1/5");
    await click(i18n.t("chat.searchNextMatch"));
    expect(container.textContent).toContain("2/5");
    expect(container.textContent).toContain("工具 0 目标🙂 目标🙂");
    await click(i18n.t("chat.searchNextMatch"));
    expect(container.textContent).toContain("3/5");
    expect(container.textContent).toContain("工具 0 目标🙂 目标🙂");
    await click(i18n.t("chat.searchNextMatch"));
    expect(container.textContent).toContain("4/5");
    expect(container.textContent).toContain("工具 80 目标🙂");
    expect(container.querySelectorAll("li").length).toBeLessThanOrEqual(40);
  });
});

describe("formatDuration", () => {
  it("returns null for null, undefined, 0, or negative values", () => {
    expect(formatDuration(null)).toBeNull();
    expect(formatDuration(undefined)).toBeNull();
    expect(formatDuration(0)).toBeNull();
    expect(formatDuration(-100)).toBeNull();
  });

  it("formats seconds under 60 with 1 decimal place", () => {
    expect(formatDuration(500)).toBe("0.5s");
    expect(formatDuration(12340)).toBe("12.3s");
    expect(formatDuration(59900)).toBe("59.9s");
  });

  it("formats minutes and seconds for values >= 60s and < 1h", () => {
    expect(formatDuration(60000)).toBe("1m");
    expect(formatDuration(84000)).toBe("1m24s");
    expect(formatDuration(125000)).toBe("2m5s");
  });

  it("formats hours and minutes for values >= 1h", () => {
    expect(formatDuration(3600000)).toBe("1h");
    expect(formatDuration(3720000)).toBe("1h2m");
    expect(formatDuration(7380000)).toBe("2h3m");
  });
});

describe("internal cross-session messages", () => {
  let container: HTMLDivElement;
  let root: Root;
  let originalSessions: SessionMeta[];
  const source = { engine: "agy", session_id: "source-session" };
  const body = "请核对中文🙂与代码块\n```ts\nconst value = 1;\n```";
  const incoming: Message = { seq: 1, role: "user", text: `[Message from CC GUI ${JSON.stringify(source)}]\n\n${body}`, ts: null };
  const sender = (workspacePath = "/source", customTitle = "多渠道 TPS") => ({
    engine: source.engine, sessionId: source.session_id, workspacePath, customTitle, title: "自动标题",
  }) as SessionMeta;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    originalSessions = useChatStore.getState().sessions;
    useChatStore.setState({ sessions: [sender()] });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    useChatStore.setState({ sessions: originalSessions });
    container.remove();
  });

  it("labels the sender separately from human input and preserves the full message", async () => {
    await act(async () => root.render(<MessageRow message={incoming} workspacePath="/ws" turnFinal />));
    expect(container.textContent).toContain("内部消息 · 来自「多渠道 TPS」");
    expect(container.querySelector(".bg-bubble-user")).toBeNull();
    expect(container.querySelector("[data-internal-message]")?.textContent).toContain(body);
    expect(container.textContent).not.toContain("[Message from CC GUI");
    expect(incoming.text).toBe(`[Message from CC GUI ${JSON.stringify(source)}]\n\n${body}`);

    await act(async () => useChatStore.setState({ sessions: [sender("/source", "已改名")] }));
    expect(container.textContent).toContain("内部消息 · 来自「已改名」");
  });

  it("uses an exact source identity when the title is missing or ambiguous", async () => {
    useChatStore.setState({ sessions: [sender(), sender("/other", "另一同 ID 会话")] });
    await act(async () => root.render(<MessageRow message={incoming} workspacePath="/ws" turnFinal />));
    expect(container.textContent).toContain("agy · source-s");
    expect(container.textContent).not.toContain("多渠道 TPS");
    const badge = container.querySelector<HTMLElement>("[data-internal-message] [title]");
    expect(badge?.title).toContain(source.session_id);
  });

  it("keeps images and the selected agent badge on internal input", async () => {
    const image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
    const text = incoming.text + buildAgentBlock({ name: "审查助手", icon: "🔍", prompt: "agent instructions" });
    await act(async () => root.render(<MessageRow message={{ ...incoming, text, images: [image] }} workspacePath="/ws" turnFinal />));
    expect(container.textContent).toContain("内部消息 · 来自「多渠道 TPS」");
    expect(container.querySelector('[aria-label="智能体：审查助手"]')?.textContent).toContain("🔍审查助手");
    expect(container.querySelector("img")?.getAttribute("src")).toBe(image);
    expect(container.textContent).toContain(body);
    expect(container.textContent).not.toContain("agent instructions");
  });

  it("shows host-attested parent input without changing its prompt text", async () => {
    await act(async () => root.render(<MessageRow message={{ ...incoming, text: body,
      internalSource: { engine: source.engine, sessionId: source.session_id, workspacePath: "/source" },
    }} workspacePath="/ws" turnFinal />));
    expect(container.textContent).toContain("内部消息 · 来自「多渠道 TPS」");
    expect(container.querySelector(".bg-bubble-user")).toBeNull();
    expect(container.querySelector("[data-internal-message]")?.textContent).toContain(body);
  });

  it("uses readable long-message controls and copies the complete displayed body", async () => {
    const height = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(600);
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      await act(async () => root.render(<MessageRow message={incoming} workspacePath="/ws" turnFinal />));
      const toggle = () => container.querySelector<HTMLButtonElement>("button[aria-expanded]")!;
      expect(toggle().getAttribute("aria-expanded")).toBe("false");
      expect(toggle().className).toContain("text-text-secondary");
      const fade = container.querySelector("div[aria-hidden]")!;
      expect(fade.className).toContain("from-background-secondary-default");
      expect(fade.className).not.toContain("from-bubble-user");
      await act(async () => toggle().click());
      expect(toggle().getAttribute("aria-expanded")).toBe("true");
      expect(toggle().className).toContain("text-text-secondary");
      expect(container.textContent).toContain(body);
      const copy = [...container.querySelectorAll<HTMLButtonElement>("button")].find(button => button.getAttribute("aria-label") === i18n.t("chat.copy"))!;
      await act(async () => copy.click());
      expect(writeText).toHaveBeenCalledWith(body);
      await act(async () => toggle().click());
      expect(toggle().getAttribute("aria-expanded")).toBe("false");
      expect(container.textContent).toContain(body);
    } finally {
      height.mockRestore();
      if (originalClipboard) Object.defineProperty(navigator, "clipboard", originalClipboard);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it.each(["普通用户消息", `引用示例：\n${incoming.text}`, "[Message from CC GUI {bad json}]\n\n原文", '[Message from CC GUI {"engine":"agy"}]\n\n缺少来源'])
    ("keeps ordinary or malformed input as a human bubble: %s", async text => {
      await act(async () => root.render(<MessageRow message={{ ...incoming, text }} workspacePath="/ws" turnFinal />));
      expect(container.querySelector(".bg-bubble-user")?.textContent).toBe(text);
      expect(container.querySelector("[data-internal-message]")).toBeNull();
    });

  it.each(["completed", "interrupted", "error"])("keeps incoming text, tools and assistant output visible while streaming and after %s", async outcome => {
    const messages: Message[] = [incoming,
      { seq: 2, role: "thinking", text: "检查内部通信过程", ts: null },
      { seq: 3, role: "tool", text: "read_file", args: { path: "sample.ts" }, result: "读取结果🙂", ts: null },
      { seq: 4, role: "assistant", text: "内部咨询的回复🙂", ts: null },
    ];
    const render = async (streaming: boolean) => act(async () => root.render(<MessageTimeline engine="agy"
      session={{ ...EMPTY_SESSION, messages, streaming, interrupted: outcome === "interrupted", error: outcome === "error" ? "运行失败" : null }}
      streaming={streaming} onLoadEarlier={() => {}} workspacePath="/ws" />));
    await render(true);
    expect(container.textContent).toContain("内部消息 · 来自「多渠道 TPS」");
    expect(container.textContent).toContain(body);
    expect(container.textContent).toContain("工具调用 1 次");
    expect(container.textContent).toContain("检查内部通信过程");
    expect(container.textContent).toContain("read_file");
    expect(container.textContent).toContain("内部咨询的回复🙂");
    await render(false);
    expect(container.textContent).toContain(body);
    expect(container.textContent).toContain("工具调用 1 次");
    expect(container.textContent).toContain("内部咨询的回复🙂");
    const payload = [...container.querySelectorAll<HTMLButtonElement>("button")].find(button => button.getAttribute("aria-label") === i18n.t("chat.toolCallExpand"));
    expect(payload).toBeTruthy();
    await act(async () => payload!.click());
    expect(container.textContent).toContain("读取结果🙂");
  });
});

describe("user bubble copy affordance", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  function userMessage(text: string): Message {
    return { seq: 1, role: "user", text, ts: null };
  }

  it("renders the copy button as a footer after the bubble, not at its left edge", async () => {
    await act(async () => {
      root.render(
        <MessageRow message={userMessage("hello")} workspacePath="/ws" turnFinal />,
      );
    });
    // The user row's only button is the copy affordance (short text does not
    // trigger CollapsibleMessage's expand toggle). aria-label is localized,
    // so don't match on its value.
    const button = container.querySelector<HTMLButtonElement>("button");
    expect(button).not.toBeNull();
    expect(button!.getAttribute("aria-label")).toBeTruthy();
    const bubble = container.querySelector<HTMLDivElement>(".bg-bubble-user");
    expect(bubble).not.toBeNull();
    // Footer placement: the button follows the bubble in document order and
    // is not nested inside it (the old layout sat it in a left side-slot).
    expect(bubble!.compareDocumentPosition(button!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(bubble!.contains(button)).toBe(false);
  });

  it("keeps the button hover-revealed and keyboard-reachable", async () => {
    await act(async () => {
      root.render(
        <MessageRow message={userMessage("hello")} workspacePath="/ws" turnFinal />,
      );
    });
    const button = container.querySelector<HTMLButtonElement>("button")!;
    expect(button.className).toContain("group-hover:opacity-100");
    expect(button.className).toContain("focus-visible:opacity-100");
  });

  it("keeps long unbroken user content inside the conversation width", async () => {
    await act(async () => {
      root.render(
        <MessageRow message={userMessage("x".repeat(2_000))} workspacePath="/ws" turnFinal />,
      );
    });
    const bubble = container.querySelector<HTMLDivElement>(".bg-bubble-user")!;
    expect(bubble.className).toContain("w-fit");
    expect(bubble.className).toContain("max-w-[72%]");
    expect(bubble.className).toContain("max-md:max-w-[85%]");
    expect(bubble.className).toContain("[overflow-wrap:anywhere]");
    expect(bubble.parentElement?.className).toContain("min-w-0");
    expect(bubble.parentElement?.className).toContain("w-full");
    expect(bubble.firstElementChild?.className).toContain("max-w-full");
  });

  it("omits the button for a whitespace-only message", async () => {
    await act(async () => {
      root.render(
        <MessageRow message={userMessage("   ")} workspacePath="/ws" turnFinal />,
      );
    });
    expect(container.querySelector("button")).toBeNull();
  });

  /// The readout is the first thing that shows a huge prompt side (cache-heavy
  /// turns run into the millions), and it used to stop at "k": 1.5M tokens
  /// rendered as "1503.9k". It shares `formatTokens` now, so the unit rolls.
  it("rolls the per-message token readout past k into M", async () => {
    const heavy: Message = {
      seq: 2,
      role: "assistant",
      text: "done",
      ts: null,
      usage: { input: 1_503_900, output: 2_200 },
    };
    await act(async () => {
      root.render(<MessageRow message={heavy} workspacePath="/ws" turnFinal />);
    });
    const shown = container.textContent ?? "";
    expect(shown).toContain("↑1.5M");
    expect(shown).toContain("↓2.2k");
  });

  it.each(["gemini-4-argon-high", "gemini-4-hydrogen-xhigh", "gemini-pro-orchestrator", "gemini-pro-orchestrator-neon"])("hides unsupported independent effort readout for %s", async (model) => {
    await i18n.changeLanguage("zh");
    const messages: Message[] = [
      { seq: 1, role: "user", text: "你好", ts: null },
      {
        seq: 2,
        role: "assistant",
        text: "已完成",
        ts: null,
        model,
        effort: "medium",
      },
    ];
    await act(async () => {
      root.render(
        <MessageTimeline
          engine="agy"
          session={{
            ...EMPTY_SESSION,
            messages,
            streaming: true,
            activeModel: model,
            activeEffort: "medium",
          }}
          streaming
          onLoadEarlier={() => {}}
          workspacePath="/ws"
        />,
      );
    });
    const statusText = container.querySelector('[role="status"]')?.textContent ?? "";
    expect(statusText).toContain(`模型 ${model}`);
    expect(statusText).not.toContain("推理档位");

    await act(async () => {
      root.render(
        <MessageRow
          engine="agy"
          message={messages[1]}
          workspacePath="/ws"
          turnFinal
        />,
      );
    });
    const rowText = container.textContent ?? "";
    expect(rowText).toContain(`模型 ${model}`);
    expect(rowText).not.toContain("推理档位");
  });
});
