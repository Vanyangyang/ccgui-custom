import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import Markdown from "./Markdown";
import i18n from "@/lib/i18n";
import { ipc, type SessionMeta } from "@/lib/ipc";
import { useChatStore } from "@/features/chat/store";
import { subscribeChatLinkReveal } from "@/features/chat/chat-link-navigation";
import { markdownRegistry } from "@ccgui/plugin-sdk";

const mocks = vi.hoisted(() => ({
  dismissCenterSurfaces: vi.fn(),
  openSessionBeside: vi.fn(),
  openExternal: vi.fn(),
}));

vi.mock("@/features/chat/center-surfaces", () => ({
  dismissCenterSurfaces: mocks.dismissCenterSurfaces,
}));
vi.mock("@/features/chat/split/store", () => ({
  openSessionBeside: mocks.openSessionBeside,
}));
vi.mock("@/lib/platform", () => ({
  openExternal: mocks.openExternal,
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeSession(
  engine: string,
  sessionId: string,
  workspacePath: string,
  title: string,
  customTitle?: string,
): SessionMeta {
  return {
    engine,
    sessionId,
    workspacePath,
    filePath: "",
    fileSize: 0,
    fileMtimeMs: 0,
    title,
    customTitle: customTitle ?? null,
    preview: "",
    createdAt: null,
    updatedAt: null,
    messageCount: 2,
    pinned: false,
  };
}

let container: HTMLDivElement;
let root: Root;
const originalSelectSession = useChatStore.getState().selectSession;
const originalRefreshSessions = useChatStore.getState().refreshSessions;

beforeEach(() => {
  vi.clearAllMocks();
  useChatStore.setState({
    sessions: [],
    archivedSessionKeys: {},
    actionError: null,
    selectSession: vi.fn().mockResolvedValue(undefined),
    refreshSessions: vi.fn().mockResolvedValue(undefined),
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  useChatStore.setState({
    sessions: [],
    archivedSessionKeys: {},
    actionError: null,
    selectSession: originalSelectSession,
    refreshSessions: originalRefreshSessions,
  });
  vi.restoreAllMocks();
});

describe("Markdown CC GUI internal chat links", () => {
  it("renders clickable chat links in markdown tables and jumps to the target session on click", async () => {
    const target = makeSession(
      "claude",
      "cc3a5d69-1111-2222-3333-444444444444",
      "G:/VibeProj/ai-studio-collab",
      "fallback",
      "Google AI Studio | VESPERIX 战斗方案协作",
    );
    useChatStore.setState({ sessions: [target] });
    const revealed: string[] = [];
    const offReveal = subscribeChatLinkReveal((threadId) => revealed.push(threadId));
    try {
      const md = [
        "| 对应对话标题 | 引擎 |",
        "| --- | --- |",
        `| [Google AI Studio \\| VESPERIX 战斗方案协作](ccgui://chat/claude/${target.sessionId}) | Claude |`,
      ].join("\n");
      await act(async () => root.render(<Markdown text={md} workspacePath="G:/workspace" />));

      const link = container.querySelector<HTMLAnchorElement>("a.md-chat-link");
      expect(link).not.toBeNull();
      expect(link!.getAttribute("href")).toBe(`ccgui://chat/claude/${target.sessionId}`);
      expect(link!.title).toBe(i18n.t("chat.chatLinkTooltip", { title: target.customTitle }));
      expect(link!.textContent).toContain("Google AI Studio | VESPERIX 战斗方案协作");

      const click = new MouseEvent("click", { bubbles: true, cancelable: true });
      await act(async () => {
        link!.dispatchEvent(click);
      });
      expect(click.defaultPrevented).toBe(true);
      expect(mocks.dismissCenterSurfaces).toHaveBeenCalledTimes(1);
      expect(useChatStore.getState().selectSession).toHaveBeenCalledWith(
        target.engine,
        target.sessionId,
        target.workspacePath,
        { meta: target },
      );
      expect(revealed).toEqual([`claude/${target.sessionId}`]);
      expect(useChatStore.getState().actionError).toBeNull();
      expect(mocks.openExternal).not.toHaveBeenCalled();
    } finally {
      offReveal();
    }
  });

  it("supports autolinks and inline code while leaving fenced code blocks untouched", async () => {
    const url = "ccgui://chat/codex/01a2098c-1111-2222-3333-444444444444";
    await act(async () =>
      root.render(
        <Markdown
          text={`<${url}>\n\n\`${url}\`\n\n\`\`\`\n${url}\n\`\`\`\n\n\`\`\`text\n${url}\n\`\`\``}
          workspacePath="G:/workspace"
        />,
      ),
    );
    expect(container.querySelectorAll("a.md-chat-link")).toHaveLength(2);
    expect(container.querySelector("pre a")).toBeNull();
  });

  it.each([
    "ccgui://settings/general",
    "ccgui://chat/",
    "ccgui://chat/claude/a%00b",
    "ccgui://chat/claude/a/b",
  ])("keeps unsupported or malformed %s inert", async (url) => {
    await act(async () => root.render(<Markdown text={`[会话](<${url}>)`} workspacePath="G:/workspace" />));
    expect(container.textContent).toBe("会话");
    expect(container.querySelector("a")).toBeNull();
    expect(mocks.openExternal).not.toHaveBeenCalled();
  });

  it("reports clear localized actionError for archived, missing, and ambiguous targets", async () => {
    const s1 = makeSession("codex", "01a2098c-aaaa-0000-0000-000000000001", "G:/ws", "一");
    const s2 = makeSession("codex", "01a2098c-bbbb-0000-0000-000000000002", "G:/ws", "二");
    const archived = makeSession("claude", "arch1234-0000-0000-0000-000000000003", "G:/ws", "归档会话");
    useChatStore.setState({ sessions: [s1, s2] });
    vi.spyOn(ipc, "listArchivedSessions").mockResolvedValue([archived]);

    // Ambiguous 8-char prefix
    await act(async () => root.render(<Markdown text="[模糊](ccgui://chat/codex/01a2098c)" workspacePath="G:/ws" />));
    await act(async () => {
      container.querySelector<HTMLAnchorElement>("a.md-chat-link")!.click();
    });
    expect(useChatStore.getState().actionError).toBe(i18n.t("chat.chatLinkAmbiguous"));
    expect(useChatStore.getState().selectSession).not.toHaveBeenCalled();

    // Archived target
    await act(async () => root.render(<Markdown text={`[归档](ccgui://chat/claude/${archived.sessionId})`} workspacePath="G:/ws" />));
    await act(async () => {
      container.querySelector<HTMLAnchorElement>("a.md-chat-link")!.click();
    });
    expect(useChatStore.getState().actionError).toBe(i18n.t("chat.chatLinkArchived"));
    expect(useChatStore.getState().selectSession).not.toHaveBeenCalled();

    // Missing target
    await act(async () => root.render(<Markdown text="[不存在](ccgui://chat/claude/deadbeef-0000-0000-0000-000000000000)" workspacePath="G:/ws" />));
    await act(async () => {
      container.querySelector<HTMLAnchorElement>("a.md-chat-link")!.click();
    });
    expect(useChatStore.getState().actionError).toBe(i18n.t("chat.chatLinkNotFound"));
    expect(useChatStore.getState().selectSession).not.toHaveBeenCalled();
  });

  it("opens split-right and copies canonical link/ID via right-click context menu", async () => {
    const target = makeSession("claude", "c1cc53be-1111-2222-3333-444444444444", "G:/ws", "全景图");
    useChatStore.setState({ sessions: [target] });
    const previousClipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      await act(async () =>
        root.render(<Markdown text="[全景图](ccgui://chat/claude/c1cc53be)" workspacePath="G:/ws" />),
      );

      // Copy canonical full chat link
      await act(async () => {
        container.querySelector("a.md-chat-link")!.dispatchEvent(
          new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
        );
      });
      const copyLink = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
        (item) => item.textContent === i18n.t("chat.copySessionLink"),
      );
      expect(copyLink).toBeDefined();
      await act(async () => { copyLink!.click(); });
      expect(writeText).toHaveBeenCalledWith(`ccgui://chat/claude/${target.sessionId}`);

      // Open in split right
      await act(async () => {
        container.querySelector("a.md-chat-link")!.dispatchEvent(
          new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
        );
      });
      const splitRight = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
        (item) => item.textContent === i18n.t("chat.splitRight"),
      );
      expect(splitRight).toBeDefined();
      await act(async () => { splitRight!.click(); });
      expect(mocks.dismissCenterSurfaces).toHaveBeenCalled();
      expect(mocks.openSessionBeside).toHaveBeenCalledWith(
        { engine: target.engine, sessionId: target.sessionId, workspacePath: target.workspacePath },
        "right",
      );
    } finally {
      if (previousClipboard) Object.defineProperty(navigator, "clipboard", previousClipboard);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("supports onOpenChat override and passes sanitized ccgui:// URL to plugin link renderers", async () => {
    const onOpenChat = vi.fn();
    const url = "ccgui://chat/claude/c1cc53be-1111-2222-3333-444444444444";
    await act(async () =>
      root.render(<Markdown text={`[全景图](${url})`} workspacePath="G:/ws" onOpenChat={onOpenChat} />),
    );
    await act(async () => {
      container.querySelector<HTMLAnchorElement>("a.md-chat-link")!.click();
    });
    expect(onOpenChat).toHaveBeenCalledWith(url);
    expect(useChatStore.getState().selectSession).not.toHaveBeenCalled();

    let dispose!: () => void;
    await act(async () => {
      dispose = markdownRegistry.register({
        id: "test:chat-link-override",
        components: {
          a: ({ href, children }) => <a data-plugin-chat-link="" href={href}>{children}</a>,
        },
      });
    });
    try {
      await act(async () =>
        root.render(<Markdown text="[全景图](CCGUI://session/Claude/c1cc53be)" workspacePath="G:/ws" />),
      );
      expect(container.querySelector("[data-plugin-chat-link]")?.getAttribute("href")).toBe(
        "ccgui://chat/claude/c1cc53be",
      );
    } finally {
      await act(async () => dispose());
    }
  });
});
