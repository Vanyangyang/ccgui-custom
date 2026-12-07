import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ComposerInputHandle } from "@/components/application/ai-chat/ai-chat-composer";
import { computeComposerExpanded } from "@/components/application/ai-chat/composer-auto-width";
import { ChatConversation } from "./ChatConversation";
import { useChatStore, sessionKey, type ActiveSession } from "../store";
import { EMPTY_SESSION } from "../store/stream";
import type { Workspace } from "@/lib/ipc";

const mockSlots = vi.hoisted(() => ({
  crossSession: false,
  costApproval: false,
  dispatch: false,
  btw: false,
  handoff: false,
  aside: false,
}));

vi.mock("@/lib/transport", () => ({
  isWeb: false,
  invoke: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => {}),
  webToken: null,
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("react-router-dom", () => ({ useNavigate: () => () => {} }));
vi.mock("@/components/application/ai-chat/cli-menu", () => ({ CliMenu: () => null }));
vi.mock("@/components/application/ai-chat/add-menu", () => ({ AddMenu: () => null }));
vi.mock("@/components/application/ai-chat/permission-menu", () => ({ PermissionMenu: () => null }));
vi.mock("./use-branch-switcher", () => ({ useBranchSwitcher: () => ({}) }));
vi.mock("./use-engine-models", () => ({
  useEngineModels: () => ({
    catalogs: {},
    modelsByEngine: {},
    channelsByEngine: {},
    pendingEngines: {},
    refresh: () => {},
  }),
}));
vi.mock("./MessageTimeline", () => ({
  MessageTimeline: () => <div data-testid="mock-timeline" />,
}));
vi.mock("./ConversationBackdrop", () => ({ ConversationBackdrop: () => null }));
vi.mock("./RunStatusStrip", () => ({ RunStatusStrip: () => null }));
vi.mock("./CrossSessionQueue", () => ({
  CrossSessionQueue: () =>
    mockSlots.crossSession ? <div data-testid="mock-cross-session-queue" /> : null,
}));
vi.mock("./CrossSessionCostApproval", () => ({
  SessionSendCostApproval: () =>
    mockSlots.costApproval ? <div data-testid="mock-cost-approval" /> : null,
}));
vi.mock("@/features/leader/CollaborationDispatchCards", () => ({
  CollaborationDispatchCards: () => mockSlots.dispatch ? <div data-testid="mock-dispatch-card" /> : null,
}));
vi.mock("@/features/sidechat/BtwOverlayCard", () => ({
  BtwOverlayCard: () => (mockSlots.btw ? <div data-testid="mock-btw-card" /> : null),
}));
vi.mock("./HandoffOverlayCard", () => ({
  HandoffOverlayCard: () =>
    mockSlots.handoff ? <div data-testid="mock-handoff-card" /> : null,
}));
vi.mock("@/features/assistant-notices/InlineAside", () => ({
  InlineAside: () => (mockSlots.aside ? <div data-testid="mock-inline-aside" /> : null),
}));
vi.mock("@/features/sidechat/SidechatPanel", () => ({ SidechatPanel: () => null }));
vi.mock("@/features/sidechat/SidechatToggle", () => ({ SidechatToggle: () => null }));
vi.mock("./use-claude-quota", () => ({ useClaudeQuota: () => ({ enabled: false }) }));
vi.mock("./use-codex-quota", () => ({ useCodexQuota: () => ({ enabled: false }) }));
vi.mock("./use-agy-quota", () => ({ useAgyQuota: () => ({ enabled: false }) }));
vi.mock("./use-cursor-quota", () => ({ useCursorQuota: () => ({ enabled: false }) }));
vi.mock("./use-claude-context-window", () => ({
  useClaudeContextWindow: () => ({ window: null, refresh: () => {}, save: () => {} }),
}));
vi.mock("./use-codex-context-window", () => ({
  useCodexContextWindow: () => ({ window: null, refresh: () => {}, save: () => {} }),
}));

const workspace: Workspace = {
  id: "rail-ws",
  path: "G:/conversation-rail-fixture",
  name: "Rail fixture",
  lastOpenedAt: null,
  sortOrder: null,
  groupId: null,
};
const tab: ActiveSession = {
  engine: "codex",
  sessionId: "rail-session",
  workspacePath: workspace.path,
};
const key = sessionKey(tab.engine, tab.sessionId, tab.workspacePath);
const original = useChatStore.getState();
let host: HTMLDivElement;
let root: Root;
const inputRef = createRef<ComposerInputHandle>();

function renderConversation() {
  return (
    <ChatConversation
      active={useChatStore.getState().active}
      engines={useChatStore.getState().engines}
      workspaces={[workspace]}
      startNewChat={useChatStore.getState().startNewChat}
      composerInputRef={inputRef}
    />
  );
}

beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  localStorage.clear();
  mockSlots.crossSession = false;
  mockSlots.costApproval = false;
  mockSlots.dispatch = false;
  mockSlots.btw = false;
  mockSlots.handoff = false;
  mockSlots.aside = false;
  useChatStore.setState({
    ...original,
    initialized: true,
    active: tab,
    openTabs: [tab],
    activeEngine: "codex",
    workspaces: [workspace],
    sessions: [],
    drafts: { [key]: "" },
    bySession: { [key]: { ...EMPTY_SESSION, streaming: false, messages: [], queue: [] } },
    streamingByKey: {},
    engines: [
      { id: "codex", enabled: true, available: true, supportsImages: true, permissions: ["manual"] },
    ],
  });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root.render(renderConversation()));
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  useChatStore.setState(original, true);
  vi.restoreAllMocks();
});

describe("Conversation margin rail & composer auto-grow layout", () => {
  it("mounts body, rail, and footer as direct children of [data-conversation-file-drop] and leaves rail strictly empty when idle", () => {
    const grid = host.querySelector<HTMLElement>("[data-conversation-file-drop]")!;
    const body = host.querySelector<HTMLElement>("[data-conversation-body]")!;
    const rail = host.querySelector<HTMLElement>("[data-conversation-rail]")!;
    const footer = host.querySelector<HTMLElement>("[data-conversation-footer]")!;

    expect(grid.classList.contains("conversation-layout")).toBe(true);
    expect(body.parentElement).toBe(grid);
    expect(rail.parentElement).toBe(grid);
    expect(footer.parentElement).toBe(grid);
    expect(rail.classList.contains("conversation-rail")).toBe(true);
    expect(footer.classList.contains("conversation-footer")).toBe(true);

    // Strictly empty so CSS `.conversation-rail:empty { display: none }` hides it without phantom gaps.
    expect(rail.childNodes.length).toBe(0);

    // Composer auto-grow cap is raised beyond the old 160px (`max-h-40`) ceiling.
    const editable = footer.querySelector<HTMLElement>(".composer-editable")!;
    expect(editable.className).toContain("max-h-[min(36dvh,320px)]");
    expect(editable.className).not.toContain("max-h-40");
  });

  it("routes queue/cross-session/cost-approval/btw into [data-conversation-rail] while keeping InlineAside and HandoffOverlayCard in [data-conversation-footer]", async () => {
    const railBefore = host.querySelector<HTMLElement>("[data-conversation-rail]")!;
    const footerBefore = host.querySelector<HTMLElement>("[data-conversation-footer]")!;

    mockSlots.crossSession = true;
    mockSlots.costApproval = true;
    mockSlots.dispatch = true;
    mockSlots.btw = true;
    mockSlots.handoff = true;
    mockSlots.aside = true;
    await act(async () => {
      useChatStore.setState((s) => ({
        bySession: {
          ...s.bySession,
          [key]: {
            ...s.bySession[key],
            queue: [{ id: "q1", text: "queued task", images: [], queuedAt: 1 }],
          },
        },
      }));
      root.render(renderConversation());
    });

    const railAfter = host.querySelector<HTMLElement>("[data-conversation-rail]")!;
    const footerAfter = host.querySelector<HTMLElement>("[data-conversation-footer]")!;
    expect(railAfter).toBe(railBefore);
    expect(footerAfter).toBe(footerBefore);

    // Rail owns the dynamic composer-adjacent stack cards.
    expect(railAfter.textContent).toContain("queued task");
    expect(railAfter.querySelector("[data-testid='mock-cross-session-queue']")).not.toBeNull();
    expect(railAfter.querySelector("[data-testid='mock-cost-approval']")).not.toBeNull();
    expect(railAfter.querySelector("[data-testid='mock-dispatch-card']")).not.toBeNull();
    expect(railAfter.querySelector("[data-testid='mock-btw-card']")).not.toBeNull();

    // InlineAside and HandoffOverlayCard remain untouched inside footer.
    expect(railAfter.querySelector("[data-testid='mock-inline-aside']")).toBeNull();
    expect(railAfter.querySelector("[data-testid='mock-handoff-card']")).toBeNull();
    expect(footerAfter.querySelector("[data-testid='mock-inline-aside']")).not.toBeNull();
    expect(footerAfter.querySelector("[data-testid='mock-handoff-card']")).not.toBeNull();
  });

  it("auto-widens on long pasted or programmatically filled drafts and shrinks back on clear without remounting", async () => {
    // Pure hysteresis checks
    expect(computeComposerExpanded("短指令", false)).toBe(false);
    expect(computeComposerExpanded("中".repeat(85), false)).toBe(true); // 170 weighted >= 160
    expect(computeComposerExpanded("行1\n行2\n行3\n行4", false)).toBe(true);
    expect(computeComposerExpanded("中".repeat(60), true)).toBe(true); // 120 weighted in hysteresis band
    expect(computeComposerExpanded("中".repeat(40), true)).toBe(false); // 80 weighted <= 100 && 1 line
    expect(computeComposerExpanded("   ", true)).toBe(false);

    const composerBefore = host.querySelector<HTMLElement>("[data-onboarding-target='composer']")!;
    const editableBefore = host.querySelector<HTMLElement>(".composer-editable")!;
    expect(composerBefore.hasAttribute("data-composer-expanded")).toBe(false);

    // Simulate external programmatic fill (e.g. aside adopt into draft store)
    const longDraft =
      "请结合当前任务考虑这条旁白观点：\n\n先确认终端由哪一方执行：若 CCGUI 在 initialize 中声明了 terminal 能力，目录回退逻辑在客户端；否则排查默认工作目录映射与工具可见性。";
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: longDraft } }));
    });
    expect(host.querySelector("[data-onboarding-target='composer']")).toBe(composerBefore);
    expect(host.querySelector(".composer-editable")).toBe(editableBefore);
    expect(composerBefore.getAttribute("data-composer-expanded")).toBe("true");

    // Simulate clearing / post-submit reset -> shrinks back immediately
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: "" } }));
    });
    expect(composerBefore.hasAttribute("data-composer-expanded")).toBe(false);

    // Mid-IME composition holds current expansion state until compositionend
    await act(async () => {
      editableBefore.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: longDraft } }));
    });
    expect(composerBefore.hasAttribute("data-composer-expanded")).toBe(false);
    await act(async () => {
      editableBefore.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
    });
    expect(composerBefore.getAttribute("data-composer-expanded")).toBe("true");
  });

  it("keeps manual resize height ephemeral: ignores stale persisted height, preserves across rewrite-clear, and clears on submit/switch/double-click", async () => {
    // Stale persisted wrapperHeightPx from older versions must not lock auto-grow on mount.
    localStorage.setItem(
      "composer:size-v1",
      JSON.stringify({ wrapperHeightPx: 120, isCollapsed: false }),
    );
    await act(async () => root.unmount());
    root = createRoot(host);
    await act(async () => root.render(renderConversation()));

    const editable = host.querySelector<HTMLElement>(".composer-editable")!;
    expect(editable.style.height).toBe("");
    expect(editable.className).toContain("max-h-[min(36dvh,320px)]");

    // Nudging up sets a temporary manual height without persisting wrapperHeightPx.
    const grip = host.querySelector<HTMLElement>(
      "[role='separator'][aria-orientation='horizontal']",
    )!;
    await act(async () => {
      grip.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", shiftKey: true, bubbles: true }));
    });
    expect(editable.style.height).not.toBe("");
    const stored = JSON.parse(localStorage.getItem("composer:size-v1") ?? "{}");
    expect(stored.wrapperHeightPx).toBeUndefined();
    expect(stored.isCollapsed).toBe(false);

    // Clearing draft text (e.g. Ctrl+A + Backspace to rewrite) keeps the explicitly dragged height.
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: "一段临时长文本" } }));
    });
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: "" } }));
    });
    expect(editable.style.height).not.toBe("");

    // Submitting a message clears the manual height so the composer shrinks back automatically.
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: "提交这条消息" } }));
    });
    await act(async () => {
      editable.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(editable.style.height).toBe("");

    // Switching sessions also clears manual height so it never leaks across tabs.
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [key]: "草稿 A" } }));
      grip.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", shiftKey: true, bubbles: true }));
    });
    expect(editable.style.height).not.toBe("");
    const otherTab: ActiveSession = {
      engine: "codex",
      sessionId: "other-session",
      workspacePath: workspace.path,
    };
    const otherKey = sessionKey(otherTab.engine, otherTab.sessionId, otherTab.workspacePath);
    await act(async () => {
      useChatStore.setState((s) => ({
        active: otherTab,
        drafts: { ...s.drafts, [otherKey]: "" },
        bySession: { ...s.bySession, [otherKey]: { ...EMPTY_SESSION } },
      }));
      root.render(renderConversation());
    });
    expect(host.querySelector<HTMLElement>(".composer-editable")!.style.height).toBe("");

    // Double-click remains available as a mid-draft shortcut.
    await act(async () => {
      useChatStore.setState((s) => ({ drafts: { ...s.drafts, [otherKey]: "编辑中" } }));
      grip.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", shiftKey: true, bubbles: true }));
    });
    expect(host.querySelector<HTMLElement>(".composer-editable")!.style.height).not.toBe("");
    await act(async () => {
      grip.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    expect(host.querySelector<HTMLElement>(".composer-editable")!.style.height).toBe("");
  });

  it("defines pure-CSS @container 3-column grid and elastic composer rules in globals.css", () => {
    const css = readFileSync(resolve(process.cwd(), "src/styles/globals.css"), "utf8");
    expect(css).toContain("container-name: conversation-pane;");
    expect(css).toContain("container-type: inline-size;");
    expect(css).toContain("grid-template-columns: 1fr minmax(0, 50rem) 1fr;");
    expect(css).toContain(".conversation-rail:empty");
    expect(css).toContain('.conversation-footer:has([data-composer-expanded="true"])');
    expect(css).toContain("--conversation-composer-max-w: 72rem;");
    expect(css).toContain(".conversation-composer-slot");
    expect(css).toContain("@container conversation-pane (min-width: 1420px)");
    expect(css).toContain(".conversation-rail:not(:empty) + .conversation-footer");
    expect(css).toContain(".conversation-scroll-control");
  });
});
