// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "@/lib/i18n";
import type { SwarmMemberDetail, SwarmSnapshot } from "@/lib/ipc";
import { ipc } from "@/lib/ipc";
import { useChatStore } from "@/features/chat/store";
import { RunStatusStrip } from "@/features/chat/components/RunStatusStrip";
import { hasSwarmBoardCue, useSwarmBoardStore, useSwarmSnapshotCache } from "./store";
import { SwarmBoardModal } from "./SwarmBoardModal";
import { SwarmMessageBanner } from "./SwarmMessageBanner";
import {
  formatSwarmPostPreview,
  getMemberStateLabelKey,
  getMemberUnreadInfo,
  shouldShowSwarmStatusPill,
} from "./presentation";

vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  return {
    ...actual,
    ipc: {
      ...actual.ipc,
      agySwarmSnapshot: vi.fn(),
      agySwarmMemberTranscript: vi.fn(),
      gitStatus: vi.fn(async () => ({ staged: [], unstaged: [], untracked: [], branch: "main", ahead: 0, behind: 0 })),
    },
  };
});

vi.mock("@/features/chat/components/Markdown", () => ({
  default: ({ text }: { text: string }) => <div data-testid="mock-markdown">{text}</div>,
}));

const SAMPLE_SNAPSHOT: SwarmSnapshot = {
  swarmId: "102b8046-29af-46b5-97c3-240e59cc27fc",
  coordinatorSessionId: "102b8046-29af-46b5-97c3-240e59cc27fc",
  title: "发掘与演进项目记忆系统潜力",
  backend: "local",
  createdAt: "2026-11-24T23:15:32Z",
  updatedAtMs: 1795562780000,
  plan: {
    goal: {
      title: "发掘与演进项目记忆系统潜力",
      line: "三路只读深挖，经红队交锋收敛演进路线。",
    },
    tasks: {
      "retrieval-lab": "深挖多区 Hindsight 与中文召回",
      verifier: "红队挑刺并收敛路线",
    },
    threads: [
      {
        id: "t-1",
        title: "三路源码深挖",
        goal: "输出源码实证提案",
        tasks: ["retrieval-lab", "verifier"],
      },
    ],
  },
  channels: [
    { name: "main", topic: null, archived: false, postCount: 2, subscriberCount: 3 },
  ],
  members: [
    {
      name: "coordinator",
      conversationId: "102b8046-29af-46b5-97c3-240e59cc27fc",
      role: "coordinator",
      state: "waiting",
      wakeMode: "mentions",
      phase: "RUNNING",
      killed: false,
      model: "gemini-4-neon-xhigh",
      modelDisplayName: "Gemini 4 Neon (XHigh)",
      workspaceMode: "inherit",
      workspacePath: null,
      channels: ["main"],
      lastReadSeq: 2,
      waitSince: 2,
      postCount: 1,
      lastPostSeq: 1,
      lastPostTime: "2026-11-25 07:15:34",
      isDone: false,
      isAuxiliaryRole: false,
      taskSummary: null,
      currentAction: null,
      stepCount: 0,
    },
    {
      name: "retrieval-lab",
      conversationId: "164c600a-ccc6-4fa5-83c3-3b4921918647",
      role: "worker",
      state: "working",
      wakeMode: "working",
      phase: "RUNNING",
      killed: false,
      model: "gemini-4-neon-xhigh",
      modelDisplayName: "Gemini 4 Neon (XHigh)",
      workspaceMode: "inherit",
      workspacePath: null,
      channels: ["main"],
      lastReadSeq: 2,
      waitSince: 1,
      postCount: 1,
      lastPostSeq: 2,
      lastPostTime: "2026-11-25 07:22:28",
      isDone: false,
      isAuxiliaryRole: false,
      taskSummary: "深挖多区 Hindsight 与中文召回",
      currentAction: "read_file (store.mjs)",
      stepCount: 12,
    },
    {
      name: "verifier",
      conversationId: "02fdfbe7-c9c3-4fec-8427-81fcb1688f02",
      role: "worker",
      state: "waiting",
      wakeMode: "mentions",
      phase: "RUNNING",
      killed: false,
      model: "gemini-4-neon-xhigh",
      modelDisplayName: "Gemini 4 Neon (XHigh)",
      workspaceMode: "inherit",
      workspacePath: null,
      channels: ["main"],
      lastReadSeq: 2,
      waitSince: 2,
      postCount: 0,
      lastPostSeq: null,
      lastPostTime: null,
      isDone: false,
      isAuxiliaryRole: false,
      taskSummary: "红队挑刺并收敛路线",
      currentAction: null,
      stepCount: 4,
    },
  ],
  posts: [
    {
      seq: 1,
      agent: "coordinator",
      text: "@retrieval-lab 负责检索与召回调研",
      time: "2026-11-25 07:15:34",
      kind: "brief",
      channel: "main",
      mentions: ["retrieval-lab"],
      isDone: false,
      isStall: false,
      screenshots: [],
    },
    {
      seq: 2,
      agent: "retrieval-lab",
      text: "@verifier 已核实 store.mjs 与 gateway.mjs",
      time: "2026-11-25 07:22:28",
      kind: null,
      channel: "main",
      mentions: ["verifier"],
      isDone: false,
      isStall: false,
      screenshots: [],
    },
  ],
  postsTruncated: false,
  summary: {
    activeWorkers: 1,
    waitingWorkers: 1,
    stoppedWorkers: 0,
    killedWorkers: 0,
    totalWorkers: 2,
    postCount: 2,
    latestSeq: 2,
    latestAgent: "retrieval-lab",
    latestTime: "2026-11-25 07:22:28",
    latestPreview: "@verifier 已核实 store.mjs 与 gateway.mjs",
    completedTasks: 0,
    totalTasks: 2,
    stalled: false,
    isActive: true,
    isDone: false,
  },
};

const SAMPLE_DETAIL: SwarmMemberDetail = {
  swarmId: SAMPLE_SNAPSHOT.swarmId,
  name: "retrieval-lab",
  conversationId: "164c600a-ccc6-4fa5-83c3-3b4921918647",
  role: "worker",
  state: "working",
  model: "gemini-4-neon-xhigh",
  workspaceMode: "inherit",
  workspacePath: null,
  taskSummary: "深挖多区 Hindsight 与中文召回",
  steps: [
    {
      stepIndex: 11,
      kind: "tool",
      status: "DONE",
      createdAt: "2026-11-24T23:20:00Z",
      summary: "read_file (store.mjs)",
      tools: ["read_file (store.mjs)"],
    },
  ],
  totalStepsSeen: 12,
};

describe("hasSwarmBoardCue", () => {
  it("detects AGY open_board prompt line without false positives", () => {
    expect(
      hasSwarmBoardCue(
        "已拉起 4 个岗位。\n\nRun /swarm board (default shortcut alt+s) to open the live board.",
      ),
    ).toBe(true);
    expect(hasSwarmBoardCue("Run `/swarm board` to open the live board.")).toBe(true);
    expect(hasSwarmBoardCue("Ordinary discussion about /swarm workers")).toBe(false);
  });
});

describe("SwarmBoardModal, SwarmMessageBanner & RunStatusStrip integration", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.clearAllMocks();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    Element.prototype.scrollIntoView = vi.fn();
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    useSwarmBoardStore.setState({
      open: false,
      targetSessionId: null,
      targetWorkspacePath: null,
      targetEngine: null,
    });
    useSwarmSnapshotCache.setState({ bySessionId: {} });
    useChatStore.setState({
      active: {
        engine: "agy",
        sessionId: SAMPLE_SNAPSHOT.coordinatorSessionId,
        workspacePath: "G:/VibeProj/ccgui-custom",
      },
      bySession: {},
      sessions: [],
    });
    vi.mocked(ipc.agySwarmSnapshot).mockResolvedValue(SAMPLE_SNAPSHOT);
    vi.mocked(ipc.agySwarmMemberTranscript).mockResolvedValue(SAMPLE_DETAIL);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
  });

  it("renders live Swarm overview, roster, posts, member filter and member transcript inspector", async () => {
    useSwarmBoardStore.getState().openBoard({
      sessionId: SAMPLE_SNAPSHOT.coordinatorSessionId,
      workspacePath: "G:/VibeProj/ccgui-custom",
      engine: "agy",
    });

    await act(async () => {
      root.render(<SwarmBoardModal />);
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(document.body.querySelector('[data-testid="swarm-overview"]')).not.toBeNull();
    expect(document.body.querySelector('[data-testid="swarm-roster"]')?.textContent).toContain("@retrieval-lab");
    expect(document.body.querySelector('[data-testid="swarm-detail-pane"]')?.textContent).toContain(
      "@verifier 已核实 store.mjs 与 gateway.mjs",
    );

    // Click inspect button on retrieval-lab to load live member transcript.
    const inspectButtons = Array.from(
      document.body.querySelectorAll<HTMLButtonElement>('button[title*="O"]'),
    );
    expect(inspectButtons.length).toBeGreaterThan(1);
    await act(async () => {
      inspectButtons[1].click();
      await Promise.resolve();
    });

    expect(ipc.agySwarmMemberTranscript).toHaveBeenCalledWith(
      SAMPLE_SNAPSHOT.coordinatorSessionId,
      "164c600a-ccc6-4fa5-83c3-3b4921918647",
      60,
    );
    expect(document.body.querySelector('[data-testid="swarm-member-detail"]')?.textContent).toContain(
      "read_file (store.mjs)",
    );
  });

  it("opens the board from SwarmMessageBanner and RunStatusStrip Swarm pill", async () => {
    await act(async () => {
      root.render(
        <>
          <SwarmMessageBanner
            sessionId={SAMPLE_SNAPSHOT.coordinatorSessionId}
            workspacePath="G:/VibeProj/ccgui-custom"
          />
          <RunStatusStrip
            sessionKey={`agy/${SAMPLE_SNAPSHOT.coordinatorSessionId}`}
            engine="agy"
            workspacePath="G:/VibeProj/ccgui-custom"
            sessionId={SAMPLE_SNAPSHOT.coordinatorSessionId}
          />
        </>,
      );
    });
    await act(async () => {
      await Promise.resolve();
    });

    const banner = host.querySelector('[data-testid="swarm-message-banner"]');
    expect(banner?.textContent).toContain(SAMPLE_SNAPSHOT.title);
    const strip = host.querySelector('[data-testid="run-status-strip"]');
    expect(strip?.textContent).toContain("Swarm");

    const stripTab = strip?.querySelector<HTMLButtonElement>('button[role="tab"]');
    expect(stripTab).not.toBeNull();
    await act(async () => {
      stripTab!.click();
    });
    expect(useSwarmBoardStore.getState().open).toBe(true);
    expect(useSwarmBoardStore.getState().targetSessionId).toBe(
      SAMPLE_SNAPSHOT.coordinatorSessionId,
    );
  });

  it("hides RunStatusStrip for an idle historical completed swarm alone, but keeps the pill for current-turn completion or alongside other pills", async () => {
    const completedSnapshot: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      members: SAMPLE_SNAPSHOT.members.map((m) => ({
        ...m,
        state: "waiting",
        isDone: !m.isAuxiliaryRole,
      })),
      summary: {
        ...SAMPLE_SNAPSHOT.summary,
        activeWorkers: 0,
        waitingWorkers: 2,
        completedTasks: 2,
        totalTasks: 2,
        stalled: false,
        isActive: false,
        isDone: true,
      },
    };
    vi.mocked(ipc.agySwarmSnapshot).mockResolvedValue(completedSnapshot);

    const key = `agy/${completedSnapshot.coordinatorSessionId}`;
    // 1) Historical completed idle swarm with no other RunStatusStrip items -> do not render empty row.
    await act(async () => {
      root.render(
        <RunStatusStrip
          sessionKey={key}
          engine="agy"
          workspacePath="G:/VibeProj/ccgui-custom"
          sessionId={completedSnapshot.coordinatorSessionId}
        />,
      );
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(host.querySelector('[data-testid="run-status-strip"]')).toBeNull();

    // 2) Same completed swarm when tracked as the current turn's native swarm task -> show pill.
    await act(async () => {
      useChatStore.setState({
        bySession: {
          [key]: {
            messages: [],
            streaming: false,
            nativeTasks: [
              {
                id: `swarm:${completedSnapshot.coordinatorSessionId}`,
                kind: "swarm",
                description: completedSnapshot.title,
                status: "completed",
              },
            ],
          } as never,
        },
      });
    });
    expect(host.querySelector('[data-testid="run-status-strip"]')?.textContent).toContain("Swarm");

    // 3) Historical completed swarm (no nativeTask) riding alongside another pill (e.g. edited files) -> show pill.
    await act(async () => {
      useChatStore.setState({
        bySession: {
          [key]: {
            messages: [
              {
                seq: 1,
                role: "tool",
                text: "edit_file",
                path: "G:/VibeProj/ccgui-custom/src/App.tsx",
                ts: null,
              },
            ],
            streaming: false,
          } as never,
        },
      });
    });
    const stripWithFiles = host.querySelector('[data-testid="run-status-strip"]');
    expect(stripWithFiles).not.toBeNull();
    expect(stripWithFiles?.textContent).toContain("Swarm");
  });

  it("suppresses stale unread alerts when done, distinguishes auxiliary monitor, deduplicates previews, and adapts single-thread layout", async () => {
    const completedSnapshot: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      title: "Swarm Board UI Smoke Test",
      plan: {
        goal: {
          title: "Verify Swarm Board UI rendering",
          line: "Run a read-only probe worker and confirm board UI appears.",
        },
        tasks: {
          probe: "Read git branch and latest commit subject",
          monitor: "Watch swarm board for stalls",
        },
        threads: [
          {
            id: "t-smoke",
            title: "Swarm Board Smoke Test",
            goal: "Confirm overview, roster, and messages render.",
            tasks: ["probe", "monitor"],
          },
        ],
      },
      members: [
        {
          ...SAMPLE_SNAPSHOT.members[0],
          lastReadSeq: 4,
          postCount: 3,
          isDone: true,
        },
        {
          ...SAMPLE_SNAPSHOT.members[1],
          name: "probe",
          state: "waiting",
          wakeMode: "mentions",
          lastReadSeq: 3,
          postCount: 1,
          isDone: true,
          isAuxiliaryRole: false,
          taskSummary: "Read git branch and latest commit subject",
          currentAction: null,
          stepCount: 8,
        },
        {
          ...SAMPLE_SNAPSHOT.members[2],
          name: "monitor",
          state: "waiting",
          wakeMode: "mentions",
          lastReadSeq: 2,
          postCount: 0,
          isDone: false,
          isAuxiliaryRole: true,
          taskSummary: "Watch swarm board for stalls",
          currentAction: null,
          stepCount: 19,
        },
      ],
      posts: [
        {
          seq: 1,
          agent: "coordinator",
          text: "@probe 只读检查分支并回复 `@coordinator [done]`",
          time: "2026-11-25 17:13:44",
          kind: "brief",
          channel: "main",
          mentions: ["probe"],
          isDone: false,
          isStall: false,
          screenshots: [],
        },
        {
          seq: 2,
          agent: "probe",
          text: "@coordinator [done] 分支: custom/protected | 最新提交: feat(chat)",
          time: "2026-11-25 17:14:03",
          kind: null,
          channel: "main",
          mentions: ["coordinator"],
          isDone: true,
          isStall: false,
          screenshots: [],
        },
        {
          seq: 3,
          agent: "coordinator",
          text: "[done] Swarm Board 只读烟雾测试完成。",
          time: "2026-11-25 17:14:34",
          kind: null,
          channel: "main",
          mentions: [],
          isDone: true,
          isStall: false,
          screenshots: [],
        },
      ],
      summary: {
        ...SAMPLE_SNAPSHOT.summary,
        activeWorkers: 0,
        waitingWorkers: 1,
        totalWorkers: 1,
        postCount: 3,
        latestSeq: 4,
        completedTasks: 1,
        totalTasks: 1,
        isActive: false,
        isDone: true,
      },
    };
    vi.mocked(ipc.agySwarmSnapshot).mockResolvedValue(completedSnapshot);

    useSwarmBoardStore.getState().openBoard({
      sessionId: completedSnapshot.coordinatorSessionId,
      workspacePath: "G:/VibeProj/ccgui-custom",
      engine: "agy",
    });

    await act(async () => {
      root.render(<SwarmBoardModal />);
    });
    await act(async () => {
      await Promise.resolve();
    });

    // Single thread uses full-width single-column grid instead of 3-column empty gap.
    const threadsGrid = document.body.querySelector('[data-testid="swarm-overview-threads"]');
    expect(threadsGrid?.className).toContain("grid-cols-1");
    expect(threadsGrid?.className).not.toContain("lg:grid-cols-3");

    // Completed probe does not show stale unread warning when swarm is done without direct mention.
    const probeRow = document.body.querySelector('[data-swarm-member="probe"]');
    expect(probeRow?.querySelector('[data-swarm-member-unread="probe"]')).toBeNull();
    expect(probeRow?.querySelector('[data-member-indicator="done"]')).not.toBeNull();

    // Auxiliary monitor uses neutral auxiliary icon instead of pending amber dot.
    const monitorRow = document.body.querySelector('[data-swarm-member="monitor"]');
    expect(monitorRow?.querySelector('[data-member-indicator="auxiliary"]')).not.toBeNull();
    expect(monitorRow?.querySelector('[data-member-indicator="waiting"]')).toBeNull();

    // Feed preview strips redundant leading @mentions and [done], while detail pane keeps raw Markdown.
    const post2Preview = document.body.querySelector('[data-swarm-post-preview="2"]')?.textContent;
    expect(post2Preview).toBe("分支: custom/protected | 最新提交: feat(chat)");
    expect(post2Preview).not.toContain("@coordinator");
    expect(post2Preview).not.toContain("[done]");

    // Filtering by @coordinator displays filtered/total ratio and marks mention-matched posts.
    const coordFilterButton = document.body.querySelector<HTMLButtonElement>(
      '[data-swarm-member="coordinator"] button',
    );
    await act(async () => {
      coordFilterButton?.click();
    });
    expect(document.body.querySelector('[data-testid="swarm-posts-count"]')?.textContent).toBe(
      "3 / 3",
    );
    expect(document.body.querySelector('[data-swarm-mention-match="2"]')).not.toBeNull();
    expect(document.body.querySelector('[data-swarm-mention-match="1"]')).toBeNull();
  });

  it("shows accurate unread count and read-to tooltip when an active member has direct unread mentions", async () => {
    const activeUnreadSnapshot: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      members: SAMPLE_SNAPSHOT.members.map((m) =>
        m.name === "verifier" ? { ...m, lastReadSeq: 1 } : m,
      ),
    };
    vi.mocked(ipc.agySwarmSnapshot).mockResolvedValue(activeUnreadSnapshot);

    useSwarmBoardStore.getState().openBoard({
      sessionId: activeUnreadSnapshot.coordinatorSessionId,
      workspacePath: "G:/VibeProj/ccgui-custom",
      engine: "agy",
    });

    await act(async () => {
      root.render(<SwarmBoardModal />);
    });
    await act(async () => {
      await Promise.resolve();
    });

    const unreadEl = document.body.querySelector('[data-swarm-member-unread="verifier"]');
    expect(unreadEl).not.toBeNull();
    expect(unreadEl?.getAttribute("data-unread-tone")).toBe("warning");
    expect(unreadEl?.textContent).toContain("1");
    expect(unreadEl?.getAttribute("title")).toContain("#1");
  });
});

describe("Swarm presentation helpers", () => {
  it("strips leading mentions and done/stall tags from previews with safe fallback", () => {
    expect(
      formatSwarmPostPreview({
        text: "@coordinator @verifier [done] 分支: custom/protected\n第二行补充",
        mentions: ["coordinator", "verifier"],
        isDone: true,
        isStall: false,
      }),
    ).toBe("分支: custom/protected 第二行补充");

    expect(
      formatSwarmPostPreview({
        text: "@coordinator [done]",
        mentions: ["coordinator"],
        isDone: true,
        isStall: false,
      }),
    ).toBe("@coordinator [done]");
  });

  it("maps member state label keys cleanly across done, standby, and standard states", () => {
    expect(
      getMemberStateLabelKey({ state: "waiting", isDone: true, isAuxiliaryRole: false }),
    ).toBe("done");
    expect(
      getMemberStateLabelKey({ state: "waiting", isDone: false, isAuxiliaryRole: true }),
    ).toBe("standby");
    expect(
      getMemberStateLabelKey({ state: "waiting", isDone: false, isAuxiliaryRole: false }),
    ).toBe("waiting");
    expect(
      getMemberStateLabelKey({ state: "working", isDone: true, isAuxiliaryRole: false }),
    ).toBe("working");
  });

  it("computes unread tones accurately across direct mentions, self posts, and completed swarms", () => {
    const verifier = { ...SAMPLE_SNAPSHOT.members[2], lastReadSeq: 1 };
    const directUnread = getMemberUnreadInfo(verifier, SAMPLE_SNAPSHOT);
    expect(directUnread).toEqual({ count: 1, readToSeq: 1, tone: "warning" });

    // Self-authored newer post does not count as unread for its own author.
    const author = { ...SAMPLE_SNAPSHOT.members[1], lastReadSeq: 1 };
    expect(getMemberUnreadInfo(author, SAMPLE_SNAPSHOT)).toEqual({
      count: 0,
      readToSeq: 1,
      tone: "none",
    });

    // Completed swarm suppresses non-mention lag, but still warns on a direct mention.
    const doneWithDirectMention: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      posts: [
        ...SAMPLE_SNAPSHOT.posts,
        {
          seq: 3,
          agent: "coordinator",
          text: "@verifier 请再复核一次",
          time: "2026-11-25 07:25:00",
          kind: null,
          channel: "main",
          mentions: ["verifier"],
          isDone: false,
          isStall: false,
          screenshots: [],
        },
      ],
      summary: { ...SAMPLE_SNAPSHOT.summary, latestSeq: 3, isActive: false, isDone: true },
    };
    const doneVerifier = { ...verifier, lastReadSeq: 2, isDone: true };
    expect(getMemberUnreadInfo(doneVerifier, doneWithDirectMention)).toEqual({
      count: 1,
      readToSeq: 2,
      tone: "warning",
    });

    // Completed swarm suppresses @all and @#channel broadcast announcements so done workers stay quiet.
    const doneWithBroadcast: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      posts: [
        ...SAMPLE_SNAPSHOT.posts,
        {
          seq: 3,
          agent: "coordinator",
          text: "@all @#parser [done] 全部任务已收尾，感谢配合",
          time: "2026-11-25 07:26:00",
          kind: null,
          channel: "main",
          mentions: ["all", "#parser"],
          isDone: true,
          isStall: false,
          screenshots: [],
        },
      ],
      summary: { ...SAMPLE_SNAPSHOT.summary, latestSeq: 3, isActive: false, isDone: true },
    };
    const doneParserMember = {
      ...verifier,
      channels: ["main", "parser"],
      lastReadSeq: 2,
      isDone: true,
    };
    expect(getMemberUnreadInfo(doneParserMember, doneWithBroadcast)).toEqual({
      count: 0,
      readToSeq: 2,
      tone: "none",
    });

    // Active swarm: @#channel broadcast warns unfinished subscribers, downgrades already-done workers to muted,
    // and keeps auxiliary monitor silent unless directly addressed.
    const activeWithChannelBroadcast: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      posts: [
        ...SAMPLE_SNAPSHOT.posts,
        {
          seq: 3,
          agent: "coordinator",
          text: "@#parser 同步一下接口冻结边界",
          time: "2026-11-25 07:24:00",
          kind: null,
          channel: "parser",
          mentions: ["#parser"],
          isDone: false,
          isStall: false,
          screenshots: [],
        },
      ],
      summary: { ...SAMPLE_SNAPSHOT.summary, latestSeq: 3, isActive: true, isDone: false },
    };
    const activeParserMember = {
      ...verifier,
      channels: ["main", "parser"],
      lastReadSeq: 2,
      isDone: false,
    };
    const doneParserDuringActive = { ...activeParserMember, isDone: true };
    const monitorDuringActive = {
      ...verifier,
      name: "monitor",
      channels: ["main", "parser"],
      lastReadSeq: 2,
      isDone: false,
      isAuxiliaryRole: true,
    };
    expect(getMemberUnreadInfo(activeParserMember, activeWithChannelBroadcast)).toEqual({
      count: 1,
      readToSeq: 2,
      tone: "warning",
    });
    expect(getMemberUnreadInfo(doneParserDuringActive, activeWithChannelBroadcast)).toEqual({
      count: 1,
      readToSeq: 2,
      tone: "muted",
    });
    expect(getMemberUnreadInfo(monitorDuringActive, activeWithChannelBroadcast)).toEqual({
      count: 0,
      readToSeq: 2,
      tone: "none",
    });

    // Auxiliary monitor still warns when explicitly addressed point-to-point (e.g. `@monitor resume`).
    const activeWithDirectMonitor: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      posts: [
        ...SAMPLE_SNAPSHOT.posts,
        {
          seq: 3,
          agent: "coordinator",
          text: "@monitor resume",
          time: "2026-11-25 07:24:30",
          kind: null,
          channel: "main",
          mentions: ["monitor"],
          isDone: false,
          isStall: false,
          screenshots: [],
        },
      ],
      summary: { ...SAMPLE_SNAPSHOT.summary, latestSeq: 3, isActive: true, isDone: false },
    };
    expect(getMemberUnreadInfo(monitorDuringActive, activeWithDirectMonitor)).toEqual({
      count: 1,
      readToSeq: 2,
      tone: "warning",
    });
  });

  it("evaluates Option A RunStatusStrip Swarm pill visibility across active, stalled, historical, and companion states", () => {
    const doneIdleSnapshot: SwarmSnapshot = {
      ...SAMPLE_SNAPSHOT,
      summary: {
        ...SAMPLE_SNAPSHOT.summary,
        isActive: false,
        stalled: false,
        isDone: true,
      },
    };
    expect(
      shouldShowSwarmStatusPill({
        swarmSnapshot: doneIdleSnapshot,
        hasCurrentTurnSwarmTask: false,
        hasOtherStripItems: false,
      }),
    ).toBe(false);
    expect(
      shouldShowSwarmStatusPill({
        swarmSnapshot: doneIdleSnapshot,
        hasCurrentTurnSwarmTask: true,
        hasOtherStripItems: false,
      }),
    ).toBe(true);
    expect(
      shouldShowSwarmStatusPill({
        swarmSnapshot: doneIdleSnapshot,
        hasCurrentTurnSwarmTask: false,
        hasOtherStripItems: true,
      }),
    ).toBe(true);
    expect(
      shouldShowSwarmStatusPill({
        swarmSnapshot: {
          ...doneIdleSnapshot,
          summary: { ...doneIdleSnapshot.summary, stalled: true, isDone: false },
        },
        hasCurrentTurnSwarmTask: false,
        hasOtherStripItems: false,
      }),
    ).toBe(true);
    expect(
      shouldShowSwarmStatusPill({
        swarmSnapshot: null,
        hasCurrentTurnSwarmTask: true,
        hasOtherStripItems: true,
      }),
    ).toBe(false);
  });
});
