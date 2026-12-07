import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import type { SessionMeta } from "@/lib/ipc";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { EMPTY_SESSION } from "@/features/chat/store/stream";
import { useLeaderStore } from "@/features/leader/store";
import { useChatGroupStore } from "@/features/leader/chat-groups";
import { ThreadContextMenu } from "./thread-context-menu";

vi.mock("@/lib/transport", () => ({
  invoke: vi.fn(),
  isWeb: false,
  listen: vi.fn(async () => () => {}),
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const LOCAL_SESSION: SessionMeta = {
  engine: "claude",
  sessionId: "s-handoff",
  workspacePath: "/ws/app",
  filePath: "/local/s-handoff.jsonl",
  fileSize: 120,
  fileMtimeMs: 1,
  title: "Handoff candidate",
  preview: "",
  createdAt: null,
  updatedAt: 1,
  messageCount: 4,
  pinned: false,
  customTitle: null,
};

function findMenuItem(label: string): HTMLButtonElement | undefined {
  return [...document.body.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find(
    (btn) => btn.textContent?.includes(label),
  );
}

describe("ThreadContextMenu handoff entry", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    useLeaderStore.setState({ snapshot: { branches: [], archivedGroups: [] } as unknown as ReturnType<typeof useLeaderStore.getState>["snapshot"], busy: false });
    useChatGroupStore.setState({ snapshot: { groups: [] } as unknown as ReturnType<typeof useChatGroupStore.getState>["snapshot"], busy: false });
    useChatStore.setState({
      sessions: [LOCAL_SESSION],
      workspaces: [],
      bySession: {},
      streamingByKey: {},
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    useChatStore.setState({ sessions: [], bySession: {}, streamingByKey: {} });
  });

  it("shows handoff action for idle local sessions and dispatches 'handoff'", async () => {
    const onThreadAction = vi.fn();
    const onClose = vi.fn();
    await act(async () => {
      root.render(
        <ThreadContextMenu
          menu={{ x: 10, y: 10, threadId: "claude/s-handoff", workspacePath: "/ws/app" }}
          onClose={onClose}
          onThreadAction={onThreadAction}
        />,
      );
    });

    const btn = findMenuItem(i18n.t("chat.sidebarHandoffSession"));
    expect(btn).toBeTruthy();
    expect(btn?.disabled).toBe(false);

    await act(async () => {
      btn!.click();
    });
    expect(onThreadAction).toHaveBeenCalledExactlyOnceWith("claude/s-handoff", "handoff");
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("disables handoff action with streaming tooltip when the session is actively streaming", async () => {
    const key = sessionKey("claude", "s-handoff", "/ws/app");
    useChatStore.setState({
      bySession: { [key]: { ...EMPTY_SESSION, streaming: true } },
      streamingByKey: { [key]: true },
    });
    const onThreadAction = vi.fn();
    await act(async () => {
      root.render(
        <ThreadContextMenu
          menu={{ x: 10, y: 10, threadId: "claude/s-handoff", workspacePath: "/ws/app" }}
          onClose={vi.fn()}
          onThreadAction={onThreadAction}
        />,
      );
    });

    const btn = findMenuItem(i18n.t("chat.sidebarHandoffSession"));
    expect(btn).toBeTruthy();
    expect(btn?.disabled).toBe(true);
    expect(btn?.title).toBe(i18n.t("chat.handoffWhileStreaming"));

    await act(async () => {
      btn!.click();
    });
    expect(onThreadAction).not.toHaveBeenCalled();
  });

  it("omits handoff action for draft tabs and remote sessions", async () => {
    const remoteSession: SessionMeta = {
      ...LOCAL_SESSION,
      sessionId: "s-remote",
      remote: true,
      remotePath: "/remote/s-remote.jsonl",
    };
    useChatStore.setState({ sessions: [LOCAL_SESSION, remoteSession] });

    await act(async () => {
      root.render(
        <ThreadContextMenu
          menu={{ x: 10, y: 10, threadId: "new:claude:/ws/app" }}
          onClose={vi.fn()}
          onThreadAction={vi.fn()}
        />,
      );
    });
    expect(findMenuItem(i18n.t("chat.sidebarHandoffSession"))).toBeUndefined();

    await act(async () => {
      root.render(
        <ThreadContextMenu
          menu={{ x: 10, y: 10, threadId: "claude/s-remote", workspacePath: "/ws/app" }}
          onClose={vi.fn()}
          onThreadAction={vi.fn()}
        />,
      );
    });
    expect(findMenuItem(i18n.t("chat.sidebarHandoffSession"))).toBeUndefined();
  });
});
