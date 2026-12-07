import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearSentSlashActivationsForTest, recordSentSlashActivation } from "@/components/application/ai-chat/slash-activation";
import { useSlashCommandStore } from "@/components/application/ai-chat/slash-commands";
import type { Message } from "@/lib/ipc";
import i18n from "@/lib/i18n";
import { MessageTimeline } from "./components/MessageTimeline";
import { buildRows } from "./components/timeline-rows";
import { findTimelineMatches, paintSearchHighlights } from "./components/timeline-search";
import { SessionScope } from "./split/session-scope";
import { sessionKey, useChatStore } from "./store";
import { EMPTY_SESSION } from "./store/stream";

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: (options: { count: number }) => ({
    getVirtualItems: () =>
      Array.from({ length: options.count }, (_, index) => ({
        index,
        key: index,
        start: index * 72,
      })),
    getTotalSize: () => options.count * 72,
    measureElement: () => {},
    scrollToIndex: vi.fn(),
  }),
}));

vi.mock("@/features/shortcuts/runtime", () => ({
  registerShortcutHandler: () => () => {},
}));

vi.mock("./components/Markdown", () => ({
  default: ({ text }: { text: string }) => <div data-markdown="">{text}</div>,
}));

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal("ResizeObserver", ResizeObserverStub);
vi.stubGlobal("IntersectionObserver", ResizeObserverStub);

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TAB = {
  engine: "agy",
  sessionId: "sess-swarm",
  workspacePath: "G:/VibeProj/ccgui-custom",
} as const;
const KEY = sessionKey(TAB.engine, TAB.sessionId, TAB.workspacePath);

describe("UserMessageRow slash command pill", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    clearSentSlashActivationsForTest();
    useSlashCommandStore.setState({ byRoot: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  async function renderTimeline(messages: Message[]) {
    useChatStore.setState({
      initialized: true,
      active: { ...TAB },
      openTabs: [{ ...TAB }],
      bySession: {
        [KEY]: {
          ...EMPTY_SESSION,
          messages,
        },
      },
    });
    const session = useChatStore.getState().bySession[KEY]!;
    await act(async () => {
      root.render(
        <SessionScope session={{ ...TAB }}>
          <MessageTimeline
            engine={TAB.engine}
            sessionIdentity={KEY}
            session={session}
            streaming={false}
            onLoadEarlier={() => {}}
            workspacePath={TAB.workspacePath}
          />
        </SessionScope>,
      );
    });
  }

  it("renders a highlighted bubble pill for active /swarm while keeping raw text and Cmd+F ranges intact", async () => {
    useSlashCommandStore.setState({
      byRoot: {
        [TAB.workspacePath]: {
          entries: [
            { name: "swarm", source: "global", kind: "skill", engine: "agy" },
          ],
          status: "ready",
          fetchedAt: Date.now(),
        },
      },
    });

    const promptText = "/swarm Audit all unstructured agent-facing text in this repo";
    const messages: Message[] = [
      { seq: 1, role: "user", text: promptText, ts: "2026-12-07T06:00:00Z" },
    ];
    await renderTimeline(messages);

    const pill = container.querySelector<HTMLElement>(
      '[data-slash-pill][data-surface="bubble"]',
    );
    expect(pill).not.toBeNull();
    expect(pill?.getAttribute("data-slash-kind")).toBe("skill");
    expect(pill?.textContent).toBe("/swarm");

    const searchBody = container.querySelector<HTMLElement>(
      "[data-timeline-search-text]",
    );
    expect(searchBody?.textContent).toBe(promptText);

    // Verify timeline search (`Cmd+F`) range alignment across the pill + body text.
    const scroller = container.querySelector<HTMLElement>("[data-virtual-inner]")
      ?.parentElement as HTMLElement;
    const rows = buildRows(messages);
    const matches = findTimelineMatches(rows, "/swarm Audit");
    expect(matches).toHaveLength(1);
    const painted = paintSearchHighlights(scroller, "/swarm Audit", matches[0]);
    expect(painted.activeRange?.toString()).toBe("/swarm Audit");
    painted.clear();
  });

  it("retains the bubble pill from persisted send-time snapshots even after the skill is removed from catalog", async () => {
    const promptText = "/swarm Keep historical activation stable";
    recordSentSlashActivation(TAB.engine, TAB.workspacePath, promptText, {
      name: "swarm",
      kind: "skill",
      rawToken: "/swarm",
    });
    // Catalog is empty (skill removed later).
    useSlashCommandStore.setState({
      byRoot: {
        [TAB.workspacePath]: {
          entries: [],
          status: "ready",
          fetchedAt: Date.now(),
        },
      },
    });

    await renderTimeline([
      { seq: 1, role: "user", text: promptText, ts: "2026-12-07T06:01:00Z" },
    ]);

    const pill = container.querySelector('[data-slash-pill][data-surface="bubble"]');
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toBe("/swarm");
  });
});
