import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { ChildPendingQuestionsBar } from "./ChildPendingQuestionsBar";
import { useLeaderStore } from "../store";
import type { LeaderBranch } from "../types";
import type { ActiveSession } from "@/features/chat/store";

const mocks = vi.hoisted(() => ({
  answerQuestion: vi.fn(async () => {}),
  selectSession: vi.fn(async () => {}),
  refreshLeader: vi.fn(async () => {}),
}));

vi.mock("@/lib/ipc", async (original) => ({
  ...await original<typeof import("@/lib/ipc")>(),
  ipc: {
    ...(await original<typeof import("@/lib/ipc")>()).ipc,
    answerQuestion: mocks.answerQuestion,
  },
}));

vi.mock("@/features/chat/store", async (original) => ({
  ...await original<typeof import("@/features/chat/store")>(),
  useChatStore: (selector: (s: { selectSession: typeof mocks.selectSession }) => unknown) =>
    selector({ selectSession: mocks.selectSession }),
}));

const parent: ActiveSession = {
  engine: "claude",
  sessionId: "parent-1",
  workspacePath: "G:/workspace",
} as ActiveSession;

function makeBranch(overrides: Partial<LeaderBranch> = {}): LeaderBranch {
  return {
    id: "branch-1",
    parentEngine: parent.engine,
    parentSessionId: parent.sessionId!,
    workspacePath: parent.workspacePath,
    engine: "claude",
    sessionId: "child-session-1",
    title: "子任务 A",
    task: "do work",
    model: null,
    effort: null,
    runId: "child-run-1",
    state: "waiting",
    createdAt: 1,
    updatedAt: 2,
    lastActivityAt: 2,
    deadlineAt: 999999,
    expired: false,
    result: "",
    resultTruncated: false,
    error: null,
    pendingQuestions: [
      {
        requestId: "q-1",
        askedAt: 100,
        isApproval: false,
        questions: [
          {
            question: "选择哪个目标环境？",
            options: [{ label: "staging" }, { label: "prod" }],
            multiSelect: false,
          },
        ],
      },
    ],
    ...overrides,
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.clearAllMocks();
  await i18n.changeLanguage("zh");
  useLeaderStore.setState({
    snapshot: { leaders: [], branches: [] },
    error: null,
    refresh: mocks.refreshLeader,
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe("ChildPendingQuestionsBar", () => {
  it("renders inline answer flow for non-approval child questions and submits via ipc.answerQuestion", async () => {
    useLeaderStore.setState({ snapshot: { leaders: [], branches: [makeBranch()] } });
    await act(async () => root.render(<ChildPendingQuestionsBar active={parent} />));
    expect(container.querySelector('[data-testid="child-pending-questions-bar"]')).not.toBeNull();
    expect(container.textContent).toContain("子任务 A");
    expect(container.textContent).toContain("选择哪个目标环境？");

    const expandBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t("leader.childQuestionAnswerInline"),
    )!;
    await act(async () => expandBtn.click());

    const stagingBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "staging",
    )!;
    await act(async () => stagingBtn.click());

    const submitBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t("leader.childQuestionSubmit"),
    )!;
    await act(async () => submitBtn.click());

    expect(mocks.answerQuestion).toHaveBeenCalledWith("child-run-1", "q-1", {
      "选择哪个目标环境？": "staging",
    });
    expect(mocks.refreshLeader).toHaveBeenCalledTimes(1);
  });

  it("never exposes inline answer controls for approval cards and only navigates to the child session", async () => {
    useLeaderStore.setState({
      snapshot: {
        leaders: [],
        branches: [
          makeBranch({
            id: "branch-approval",
            title: "权限审批子任务",
            pendingQuestions: [
              {
                requestId: "apr-1",
                askedAt: 200,
                isApproval: true,
                questions: [{ question: "Codex permission approval", options: [] }],
              },
            ],
          }),
        ],
      },
    });
    await act(async () => root.render(<ChildPendingQuestionsBar active={parent} />));
    expect(container.textContent).toContain(i18n.t("leader.childApprovalBadge"));
    const buttons = Array.from(container.querySelectorAll("button"));
    expect(buttons.some((b) => b.textContent === i18n.t("leader.childQuestionAnswerInline"))).toBe(false);
    const navBtn = buttons.find((b) => b.textContent === i18n.t("leader.childOpenForApproval"))!;
    await act(async () => navBtn.click());
    expect(mocks.selectSession).toHaveBeenCalledWith("claude", "child-session-1", parent.workspacePath);
    expect(mocks.answerQuestion).not.toHaveBeenCalled();
  });

  it("hides stale pendingQuestions on terminal branches and refreshes leader state on submit errors", async () => {
    useLeaderStore.setState({
      snapshot: {
        leaders: [],
        branches: [makeBranch({ id: "branch-done", state: "completed" })],
      },
    });
    await act(async () => root.render(<ChildPendingQuestionsBar active={parent} />));
    expect(container.querySelector('[data-testid="child-pending-questions-bar"]')).toBeNull();

    mocks.answerQuestion.mockRejectedValueOnce(new Error("The task has completed"));
    useLeaderStore.setState({
      snapshot: { leaders: [], branches: [makeBranch({ id: "branch-err", state: "waiting" })] },
    });
    await act(async () => root.render(<ChildPendingQuestionsBar active={parent} />));
    const expandBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t("leader.childQuestionAnswerInline"),
    )!;
    await act(async () => expandBtn.click());
    const skipBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t("leader.childQuestionDismiss"),
    )!;
    await act(async () => skipBtn.click());
    expect(container.textContent).toContain("The task has completed");
    expect(mocks.refreshLeader).toHaveBeenCalledTimes(1);
  });

  it("bubbles grandchild approvals and questions with lineage breadcrumbs and guards cycles", async () => {
    const child = makeBranch({
      id: "branch-child-1",
      parentWorkspacePath: parent.workspacePath,
      title: "游戏实现",
      engine: "codex",
      sessionId: "child-1-session",
      workspacePath: "G:/project/game",
      state: "running",
      pendingQuestions: [],
    });
    const grandchild = makeBranch({
      id: "branch-grandchild-1",
      parentEngine: "codex",
      parentSessionId: "child-1-session",
      parentWorkspacePath: "G:/project/game",
      workspacePath: "G:/project/creative/images",
      engine: "agy",
      sessionId: "grandchild-1-session",
      title: "立绘出图",
      state: "waiting",
      pendingQuestions: [
        {
          requestId: "grand-apr-1",
          askedAt: 300,
          isApproval: true,
          questions: [{ question: "Approve image generation command?", options: [] }],
        },
      ],
    });
    // Malformed cycle back to parent must never infinite-loop.
    const cyclic = makeBranch({
      id: "branch-cyclic",
      parentEngine: "agy",
      parentSessionId: "grandchild-1-session",
      parentWorkspacePath: "G:/project/creative/images",
      workspacePath: parent.workspacePath,
      engine: parent.engine,
      sessionId: parent.sessionId,
      title: "循环节点",
      state: "running",
      pendingQuestions: [],
    });
    useLeaderStore.setState({
      snapshot: { leaders: [], branches: [child, grandchild, cyclic] },
    });
    await act(async () => root.render(<ChildPendingQuestionsBar active={parent} />));
    expect(container.textContent).toContain("游戏实现 › 立绘出图");
    expect(container.textContent).toContain("Approve image generation command?");
    const navBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t("leader.childOpenForApproval"),
    )!;
    await act(async () => navBtn.click());
    expect(mocks.selectSession).toHaveBeenCalledWith("agy", "grandchild-1-session", "G:/project/creative/images");
  });
});
