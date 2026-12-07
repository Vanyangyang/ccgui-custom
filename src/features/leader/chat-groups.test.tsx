import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AiChatThread } from "@/components/application/ai-chat/ai-chat-sidebar";
import { ThreadContextMenu } from "@/components/application/ai-chat/thread-context-menu";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { ArchivedSessionsSection } from "@/features/settings/ArchivedSessionsSection";
import { ipc, type SessionMeta } from "@/lib/ipc";
import { invoke, listen } from "@/lib/transport";
import {
  EMPTY_CHAT_GROUPS,
  startChatGroupRuntime,
  useChatGroupStore,
  type ChatGroupSnapshot,
} from "./chat-groups";
import { LeaderManagementHost } from "./LeaderManagementHost";
import { useLeaderStore } from "./store";
import { flattenLeaderThreads, groupLeaderThreads } from "./tree";
import { useLeaderTreeUI } from "./tree-ui";
import type { LeaderBranch, LeaderSnapshot } from "./types";

vi.mock("./parent-wakeup", () => ({ startParentWakeupRuntime: () => ({ refresh: async () => {}, dispose() {} }) }));
vi.mock("@/lib/transport", () => ({ isWeb: false, invoke: vi.fn(), listen: vi.fn(async () => () => {}) }));
vi.mock("@/lib/ipc", () => ({
  ipc: {
    loadSessionPage: vi.fn(async () => ({ messages: [], subagentHistory: [], nextBefore: null })),
    officialConfigRead: vi.fn(async () => []),
    listArchivedSessions: vi.fn(async () => []),
    restoreSession: vi.fn(async () => {}),
    deleteSession: vi.fn(async () => {}),
    deleteRemoteSession: vi.fn(async () => {}),
    grantScope: vi.fn(async () => "/granted"),
    rescanSessions: vi.fn(async () => {}),
    usageRecord: vi.fn(async () => {}),
    computerUseSetActive: vi.fn(async () => {}),
    remoteControlActive: vi.fn(async () => false),
    listPlanReviews: vi.fn(async () => []),
  },
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { count?: number; attached?: number; title?: string }) =>
      options?.count !== undefined
        ? `${key}:${options.count}${options.attached !== undefined ? `:${options.attached}` : ""}`
        : key,
    i18n: { language: "en" },
  }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));

const sessionMeta = (engine: string, sessionId: string, workspacePath: string, title: string): SessionMeta => ({
  engine,
  sessionId,
  workspacePath,
  filePath: `${workspacePath}/${sessionId}.jsonl`,
  fileSize: 10,
  fileMtimeMs: 10,
  title,
  preview: "",
  createdAt: 1,
  updatedAt: 2,
  messageCount: 1,
  pinned: false,
  customTitle: null,
  model: null,
  effort: null,
  provider: null,
});

const branch = (
  id: string,
  parent: { engine: string; sessionId: string; workspacePath: string },
  child: { engine: string; sessionId: string; workspacePath: string },
  state: LeaderBranch["state"] = "completed",
): LeaderBranch => ({
  id,
  parentEngine: parent.engine,
  parentSessionId: parent.sessionId,
  parentWorkspacePath: parent.workspacePath,
  workspacePath: child.workspacePath,
  engine: child.engine,
  sessionId: child.sessionId,
  title: `Branch ${id}`,
  task: "work",
  model: null,
  effort: null,
  runId: `run-${id}`,
  state,
  createdAt: 1,
  updatedAt: 2,
  lastActivityAt: 2,
  deadlineAt: Date.now() + 60_000,
  expired: false,
  result: "",
  resultTruncated: false,
  error: null,
});

let node: HTMLDivElement;
let root: Root;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.clearAllMocks();
  localStorage.clear();
  vi.mocked(listen).mockResolvedValue(() => {});
  vi.mocked(invoke).mockResolvedValue(EMPTY_CHAT_GROUPS);
  vi.mocked(ipc.listArchivedSessions).mockResolvedValue([]);
  useLeaderTreeUI.setState({ expanded: new Set(), manuallyCollapsed: new Set() });
  useLeaderStore.setState({ snapshot: { leaders: [], branches: [] }, error: null, busy: false, managing: null, deletingBranch: null });
  useChatGroupStore.setState({ snapshot: EMPTY_CHAT_GROUPS, busy: false, error: null });
  useChatStore.setState({
    sessions: [],
    bySession: {},
    drafts: {},
    unseen: {},
    openTabs: [],
    active: null,
    activeEngine: "claude",
    workspaces: [
      { id: "w1", path: "G:/Main", name: "Main", lastOpenedAt: null, sortOrder: null, groupId: null },
      { id: "w2", path: "G:/Other", name: "Other", lastOpenedAt: null, sortOrder: null, groupId: null },
    ],
    streamingByKey: {},
    retryingByKey: {},
    archivedSessionKeys: {},
  });
  node = document.createElement("div");
  document.body.append(node);
  root = createRoot(node);
});

afterEach(async () => {
  await act(async () => root.unmount());
  node.remove();
  vi.restoreAllMocks();
});

describe("Phase B collaboration group frontend integration", () => {
  it("merges explicit attached members and managed trees under anchor once without folding or locking attached peers", () => {
    const anchor = { engine: "claude", sessionId: "anchor", workspacePath: "G:/Main" };
    const managed = { engine: "codex", sessionId: "managed-1", workspacePath: "G:/Other" };
    const peer = { engine: "agy", sessionId: "peer-1", workspacePath: "G:/Other" };
    const done1 = { engine: "claude", sessionId: "done-1", workspacePath: "G:/Main" };
    const done2 = { engine: "claude", sessionId: "done-2", workspacePath: "G:/Main" };
    const done3 = { engine: "claude", sessionId: "done-3", workspacePath: "G:/Main" };
    const done4 = { engine: "claude", sessionId: "done-4", workspacePath: "G:/Main" };

    const leaderSnapshot: LeaderSnapshot = {
      leaders: [],
      branches: [
        branch("b-live", anchor, managed, "running"),
        branch("b-1", anchor, done1, "completed"),
        branch("b-2", anchor, done2, "completed"),
        branch("b-3", anchor, done3, "completed"),
        branch("b-4", anchor, done4, "completed"),
      ],
    };
    const chatGroups: ChatGroupSnapshot = {
      groups: [
        {
          id: "grp-1",
          title: "Feature Group",
          anchor,
          members: [peer],
          createdAt: 1,
          updatedAt: 2,
        },
      ],
      archivedGroups: [],
    };
    const allThreads: AiChatThread[] = [
      { id: "claude/anchor", engine: "claude", workspacePath: "G:/Main", label: "Anchor Chat", time: "" },
      { id: "codex/managed-1", engine: "codex", workspacePath: "G:/Other", label: "Managed Child", time: "" },
      { id: "agy/peer-1", engine: "agy", workspacePath: "G:/Other", label: "Attached Peer", time: "" },
      { id: "claude/done-1", engine: "claude", workspacePath: "G:/Main", label: "Done 1", time: "" },
      { id: "claude/done-2", engine: "claude", workspacePath: "G:/Main", label: "Done 2", time: "" },
      { id: "claude/done-3", engine: "claude", workspacePath: "G:/Main", label: "Done 3", time: "" },
      { id: "claude/done-4", engine: "claude", workspacePath: "G:/Main", label: "Done 4", time: "" },
      { id: "claude/solo-other", engine: "claude", workspacePath: "G:/Other", label: "Other Solo", time: "" },
    ];

    const mainRows = groupLeaderThreads(
      allThreads.filter((t) => t.workspacePath === "G:/Main"),
      leaderSnapshot,
      "G:/Main",
      allThreads,
      chatGroups,
    );
    expect(mainRows).toHaveLength(1);
    const rootThread = mainRows[0];
    expect(rootThread.id).toBe("claude/anchor");
    // Attached independent peer stays above the settled fold and remains deletable independently.
    const topIds = rootThread.children?.filter((c) => !c.settledHistory).map((c) => c.id);
    expect(topIds).toEqual(["agy/peer-1", "codex/managed-1"]);
    const peerRow = rootThread.children?.find((c) => c.id === "agy/peer-1")!;
    expect(peerRow.protectedFromDeletion).not.toBe(true);
    expect(rootThread.children?.find((c) => c.settledHistory)?.children).toHaveLength(4);

    // Other workspace deduplicates both managed and explicit peers, leaving only solo chats.
    const otherRows = groupLeaderThreads(
      allThreads.filter((t) => t.workspacePath === "G:/Other"),
      leaderSnapshot,
      "G:/Other",
      allThreads,
      chatGroups,
    );
    expect(otherRows.map((r) => r.id)).toEqual(["claude/solo-other"]);

    // When a managed collaboration session inside an explicit group chooses its own sidebar workspace,
    // it leaves the group's workspace row and renders as a top-level collaboration item in the target workspace.
    const reassignedThreads = allThreads.map((t) =>
      t.id === "codex/managed-1" ? { ...t, sidebarWorkspacePath: "G:/Other" } : t,
    );
    const mainAfterReassign = groupLeaderThreads(
      reassignedThreads.filter((t) => (t.sidebarWorkspacePath ?? t.workspacePath) === "G:/Main"),
      leaderSnapshot,
      "G:/Main",
      reassignedThreads,
      chatGroups,
    );
    expect(mainAfterReassign[0].children?.filter((c) => !c.settledHistory).map((c) => c.id)).toEqual(["agy/peer-1"]);

    const otherAfterReassign = groupLeaderThreads(
      reassignedThreads.filter((t) => (t.sidebarWorkspacePath ?? t.workspacePath) === "G:/Other"),
      leaderSnapshot,
      "G:/Other",
      reassignedThreads,
      chatGroups,
    );
    expect(otherAfterReassign.map((r) => r.id)).toEqual(["codex/managed-1", "claude/solo-other"]);
    expect(otherAfterReassign[0]).toMatchObject({
      id: "codex/managed-1",
      protectedFromDeletion: true,
      selectable: true,
    });
    expect(otherAfterReassign[0].leaderBranch?.id).toBe("b-live");
  });

  it("re-roots without cycles when a managed descendant becomes the group anchor", () => {
    const origRoot = { engine: "claude", sessionId: "orig-root", workspacePath: "G:/Main" };
    const midChild = { engine: "codex", sessionId: "mid-child", workspacePath: "G:/Main" };
    const grandchild = { engine: "agy", sessionId: "grandchild", workspacePath: "G:/Main" };
    const peer = { engine: "cursor", sessionId: "peer", workspacePath: "G:/Main" };

    const leaderSnapshot: LeaderSnapshot = {
      leaders: [],
      branches: [
        branch("b-mid", origRoot, midChild, "completed"),
        branch("b-grand", midChild, grandchild, "completed"),
      ],
    };
    const chatGroups: ChatGroupSnapshot = {
      groups: [
        {
          id: "grp-transfer",
          title: "Transferred",
          anchor: grandchild,
          members: [origRoot, peer],
          createdAt: 1,
          updatedAt: 2,
        },
      ],
      archivedGroups: [],
    };
    const threads: AiChatThread[] = [
      { id: "claude/orig-root", engine: "claude", workspacePath: "G:/Main", label: "Original Root", time: "" },
      { id: "codex/mid-child", engine: "codex", workspacePath: "G:/Main", label: "Middle Child", time: "" },
      { id: "agy/grandchild", engine: "agy", workspacePath: "G:/Main", label: "New Anchor", time: "" },
      { id: "cursor/peer", engine: "cursor", workspacePath: "G:/Main", label: "Peer", time: "" },
    ];

    const grouped = groupLeaderThreads(threads, leaderSnapshot, "G:/Main", threads, chatGroups);
    expect(grouped).toHaveLength(1);
    expect(grouped[0].id).toBe("agy/grandchild");
    expect(flattenLeaderThreads(grouped).map((r) => r.id)).toEqual([
      "agy/grandchild",
      "claude/orig-root",
      "codex/mid-child",
      "cursor/peer",
    ]);
  });

  it("guards setAsAnchor in context menu while delegations are active and limits removeMember to attached independent peers", async () => {
    const anchor = { engine: "claude", sessionId: "anchor", workspacePath: "G:/Main" };
    const child = { engine: "codex", sessionId: "child", workspacePath: "G:/Main" };
    const peer = { engine: "agy", sessionId: "peer", workspacePath: "G:/Main" };
    useChatStore.setState({
      sessions: [
        sessionMeta("claude", "anchor", "G:/Main", "Anchor"),
        sessionMeta("codex", "child", "G:/Main", "Child"),
        sessionMeta("agy", "peer", "G:/Main", "Peer"),
        sessionMeta("cursor", "solo", "G:/Main", "Solo"),
      ],
    });
    useChatGroupStore.setState({
      snapshot: {
        groups: [{ id: "grp-1", title: "Group", anchor, members: [peer], createdAt: 1, updatedAt: 2 }],
        archivedGroups: [],
      },
    });
    useLeaderStore.setState({
      snapshot: { leaders: [], branches: [branch("b-live", anchor, child, "running")] },
    });

    // Independent member while delegation active -> setAsAnchor is disabled; removeMember & ordinary delete stay available.
    await act(async () => root.render(<ThreadContextMenu menu={{ x: 0, y: 0, threadId: "agy/peer" }} onClose={() => {}} onThreadAction={vi.fn()} />));
    let menu = document.body.querySelector('[role="menu"]')!;
    const setAnchorBtn = [...menu.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "leader.setAsAnchor")!;
    expect(setAnchorBtn.disabled).toBe(true);
    expect(menu.textContent).toContain("leader.removeMember");
    expect(menu.textContent).toContain("chat.deleteSession");

    // Managed branch -> no removeMember, setAsAnchor still blocked while running, and sidebar workspace selection is enabled.
    await act(async () => root.render(<ThreadContextMenu menu={{ x: 0, y: 0, threadId: "codex/child" }} onClose={() => {}} onThreadAction={vi.fn()} onSidebarWorkspace={vi.fn()} />));
    menu = document.body.querySelector('[role="menu"]')!;
    expect(menu.textContent).toContain("chat.sidebarWorkspace");
    expect(menu.textContent).not.toContain("leader.removeMember");
    expect([...menu.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "leader.setAsAnchor")!.disabled).toBe(true);

    // Once delegation settles, setAsAnchor enables cleanly for members.
    await act(async () => {
      useLeaderStore.setState({ snapshot: { leaders: [], branches: [branch("b-live", anchor, child, "completed")] } });
    });
    await act(async () => root.render(<ThreadContextMenu menu={{ x: 0, y: 0, threadId: "agy/peer" }} onClose={() => {}} onThreadAction={vi.fn()} />));
    menu = document.body.querySelector('[role="menu"]')!;
    expect([...menu.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "leader.setAsAnchor")!.disabled).toBe(false);

    // Solo session outside group gets "createGroup", without triggering managed actions.
    await act(async () => root.render(<ThreadContextMenu menu={{ x: 0, y: 0, threadId: "cursor/solo" }} onClose={() => {}} onThreadAction={vi.fn()} />));
    menu = document.body.querySelector('[role="menu"]')!;
    expect(menu.textContent).toContain("leader.createGroup");
    expect(menu.textContent).not.toContain("leader.manage");
  });

  it("adds peers via management modal, hides archived groups from sidebar, and restores entire archived group in Settings", async () => {
    const anchor = { engine: "claude", sessionId: "anchor", workspacePath: "G:/Main" };
    const peer = { engine: "codex", sessionId: "peer", workspacePath: "G:/Main" };
    useChatStore.setState({
      sessions: [
        sessionMeta("claude", "anchor", "G:/Main", "Anchor Chat"),
        sessionMeta("codex", "peer", "G:/Main", "Peer Chat"),
      ],
    });
    useLeaderStore.setState({ managing: anchor });
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "chat_group_add_member") {
        return {
          groups: [{ id: "grp-1", title: "Anchor Chat", anchor, members: [peer], createdAt: 1, updatedAt: 2 }],
          archivedGroups: [],
        } satisfies ChatGroupSnapshot;
      }
      return EMPTY_CHAT_GROUPS;
    });

    await act(async () => root.render(<LeaderManagementHost />));
    const addBtn = document.body.querySelector<HTMLButtonElement>('[data-testid="chat-group-add-codex-peer"]')!;
    expect(addBtn).not.toBeNull();
    await act(async () => addBtn.click());
    expect(invoke).toHaveBeenCalledWith("chat_group_add_member", {
      groupId: null,
      anchor,
      member: peer,
    });

    // Archived group hides from sidebar and deduplicates inside Settings -> Archive Management.
    const archivedSnap: ChatGroupSnapshot = {
      groups: [],
      archivedGroups: [
        {
          groupId: "grp-1",
          title: "Archived Duo",
          anchor,
          members: [peer],
          leaderGroupRoots: [],
          archivedAt: 1_700_000_000_000,
        },
      ],
    };
    const groupedWhenArchived = groupLeaderThreads(
      [
        { id: "claude/anchor", engine: "claude", workspacePath: "G:/Main", label: "Anchor Chat", time: "" },
        { id: "codex/peer", engine: "codex", workspacePath: "G:/Main", label: "Peer Chat", time: "" },
      ],
      { leaders: [], branches: [] },
      "G:/Main",
      undefined,
      archivedSnap,
    );
    expect(groupedWhenArchived).toEqual([]);

    vi.mocked(ipc.listArchivedSessions).mockResolvedValue([
      sessionMeta("claude", "anchor", "G:/Main", "Anchor Chat"),
      sessionMeta("codex", "peer", "G:/Main", "Peer Chat"),
    ]);
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "chat_group_snapshot" || command === "chat_group_restore") {
        return command === "chat_group_restore" ? EMPTY_CHAT_GROUPS : archivedSnap;
      }
      return { leaders: [], branches: [] };
    });

    await act(async () => root.render(<ArchivedSessionsSection />));
    await vi.waitFor(() => expect(node.querySelector('[data-chat-archived-group="grp-1"]')).not.toBeNull());
    // Individual archived cards for members covered by the group must be deduplicated away.
    expect(node.textContent).toContain("Archived Duo");
    expect(node.textContent).not.toContain("settings.restoreSession");

    const restoreBtn = [...node.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === "leader.restoreChatGroup",
    )!;
    await act(async () => restoreBtn.click());
    expect(invoke).toHaveBeenCalledWith("chat_group_restore", { groupId: "grp-1" });
  });

  it("runs decoupled startChatGroupRuntime lifecycle and updates tabs/drafts/keys on archive & restore", async () => {
    const anchor = { engine: "claude", sessionId: "anchor", workspacePath: "G:/Main" };
    const peer = { engine: "codex", sessionId: "peer", workspacePath: "G:/Main" };
    const initial: ChatGroupSnapshot = {
      groups: [{ id: "grp-rt", title: "Runtime Group", anchor, members: [peer], createdAt: 1, updatedAt: 2 }],
      archivedGroups: [],
    };
    const changed: ChatGroupSnapshot = {
      groups: [{ ...initial.groups[0], title: "Updated Runtime Group", updatedAt: 3 }],
      archivedGroups: [],
    };
    const reconnected: ChatGroupSnapshot = EMPTY_CHAT_GROUPS;

    const callbacks = new Map<string, (ev: { payload: unknown }) => void>();
    const unlisteners = [vi.fn(), vi.fn()];
    vi.mocked(listen).mockImplementation(async (name, cb) => {
      callbacks.set(name, cb);
      return unlisteners[callbacks.size - 1];
    });
    vi.mocked(invoke).mockResolvedValueOnce(initial);

    const stop = startChatGroupRuntime();
    try {
      await vi.waitFor(() => expect(useChatGroupStore.getState().snapshot).toEqual(initial));
      expect([...callbacks.keys()]).toEqual(["chat_groups://changed", "transport://connected"]);
      expect(invoke).toHaveBeenCalledExactlyOnceWith("chat_group_snapshot", {});

      vi.mocked(invoke).mockResolvedValueOnce(changed);
      callbacks.get("chat_groups://changed")!({ payload: null });
      await vi.waitFor(() => expect(useChatGroupStore.getState().snapshot).toEqual(changed));

      vi.mocked(invoke).mockResolvedValueOnce(reconnected);
      callbacks.get("transport://connected")!({ payload: "1.0.0" });
      await vi.waitFor(() => expect(useChatGroupStore.getState().snapshot).toEqual(reconnected));
    } finally {
      stop();
    }
    unlisteners.forEach((fn) => expect(fn).toHaveBeenCalledOnce());
    vi.mocked(invoke).mockClear();
    callbacks.forEach((cb) => cb({ payload: null }));
    expect(invoke).not.toHaveBeenCalled();

    // Async disposal cleans pending subscriptions without firing chat_group_snapshot.
    const pending: Array<(off: () => void) => void> = [];
    vi.mocked(listen).mockImplementation(() => new Promise((resolve) => { pending.push(resolve); }));
    const asyncUnlisteners = [vi.fn(), vi.fn()];
    const stopEarly = startChatGroupRuntime();
    stopEarly();
    pending.forEach((resolve, idx) => resolve(asyncUnlisteners[idx]));
    await Promise.resolve();
    asyncUnlisteners.forEach((fn) => expect(fn).toHaveBeenCalledOnce());
    expect(invoke).not.toHaveBeenCalled();

    // archiveGroup closes member tabs while preserving drafts; restoreGroup clears archivedSessionKeys & rescans.
    const anchorKey = sessionKey(anchor.engine, anchor.sessionId, anchor.workspacePath);
    const peerKey = sessionKey(peer.engine, peer.sessionId, peer.workspacePath);
    useChatGroupStore.setState({ snapshot: initial, busy: false, error: null });
    useChatStore.setState({
      openTabs: [anchor, peer],
      active: anchor,
      drafts: { [anchorKey]: "draft-a", [peerKey]: "draft-p" },
      sessions: [
        sessionMeta("claude", "anchor", "G:/Main", "Anchor"),
        sessionMeta("codex", "peer", "G:/Main", "Peer"),
      ],
      archivedSessionKeys: {},
    });
    const archivedSnap: ChatGroupSnapshot = {
      groups: [],
      archivedGroups: [
        {
          groupId: "grp-rt",
          title: "Runtime Group",
          anchor,
          members: [peer],
          leaderGroupRoots: [],
          archivedAt: 100,
        },
      ],
    };
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === "chat_group_archive") return archivedSnap;
      if (cmd === "chat_group_restore") return EMPTY_CHAT_GROUPS;
      return { leaders: [], branches: [] };
    });

    await useChatGroupStore.getState().archiveGroup("grp-rt");
    expect(useChatStore.getState().openTabs).toEqual([]);
    expect(useChatStore.getState().active).toBeNull();
    expect(useChatStore.getState().drafts[anchorKey]).toBe("draft-a");
    expect(useChatStore.getState().drafts[peerKey]).toBe("draft-p");
    expect(useChatStore.getState().archivedSessionKeys[anchorKey]).toBe(true);
    expect(useChatStore.getState().archivedSessionKeys[peerKey]).toBe(true);

    await useChatGroupStore.getState().restoreGroup("grp-rt");
    expect(useChatStore.getState().archivedSessionKeys[anchorKey]).toBeUndefined();
    expect(useChatStore.getState().archivedSessionKeys[peerKey]).toBeUndefined();
    expect(ipc.rescanSessions).toHaveBeenCalledOnce();
  });
});
