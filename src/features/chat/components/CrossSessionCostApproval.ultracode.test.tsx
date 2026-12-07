import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import type { SessionMeta } from "@/lib/ipc";
import type { HostTaskSelection } from "@ccgui/plugin-sdk";
import type { CodexServiceTier } from "@/lib/codex-service-tier";
import { useChatStore } from "../store";
import type { CrossSessionCommunicationRecord } from "../cross-session";
import { CrossSessionCostApproval } from "./CrossSessionCostApproval";

const mocks = vi.hoisted(() => ({
  handoffLeaderCostApproval: vi.fn(),
  resolveLeaderCostApproval: vi.fn(),
  approveCrossSessionMessage: vi.fn(),
  cancelCrossSessionMessage: vi.fn(),
  prepareCrossSessionHandoff: vi.fn(),
  canPrepareCrossSessionHandoff: vi.fn(() => true),
}));

vi.mock("@/lib/transport", () => ({
  invoke: vi.fn(),
  isWeb: false,
  listen: vi.fn(async () => () => {}),
}));

vi.mock("@/features/leader/cost-approval", () => ({
  handoffLeaderCostApproval: mocks.handoffLeaderCostApproval,
  resolveLeaderCostApproval: mocks.resolveLeaderCostApproval,
}));

vi.mock("../cross-session", async (original) => ({
  ...(await original<typeof import("../cross-session")>()),
  approveCrossSessionMessage: mocks.approveCrossSessionMessage,
  cancelCrossSessionMessage: mocks.cancelCrossSessionMessage,
}));

vi.mock("../cross-session-cost", async (original) => ({
  ...(await original<typeof import("../cross-session-cost")>()),
  canPrepareCrossSessionHandoff: mocks.canPrepareCrossSessionHandoff,
  prepareCrossSessionHandoff: mocks.prepareCrossSessionHandoff,
}));

vi.mock("./ManagedChildHandoff", () => ({
  ManagedChildHandoff: ({
    onSubmit,
  }: {
    onSubmit: (
      summary: string,
      targetSelection?: HostTaskSelection,
      codexServiceTier?: CodexServiceTier,
      claudeUltracode?: boolean,
    ) => Promise<void>;
  }) => (
    <div>
      <button
        type="button"
        data-testid="mock-submit-ultracode-true"
        onClick={() => void onSubmit("summary-with-ultracode", { engine: "claude", model: "claude-opus-4-6", providerId: "__local__" }, undefined, true)}
      >
        submit-ultracode-true
      </button>
      <button
        type="button"
        data-testid="mock-submit-plain"
        onClick={() => void onSubmit("summary-plain")}
      >
        submit-plain
      </button>
    </div>
  ),
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const TARGET_META: SessionMeta = {
  engine: "claude",
  sessionId: "child-1",
  workspacePath: "/ws/app",
  filePath: "/local/child-1.jsonl",
  fileSize: 50,
  fileMtimeMs: 1,
  title: "Child",
  preview: "",
  createdAt: null,
  updatedAt: 1,
  messageCount: 3,
  pinned: false,
  customTitle: null,
};

function makeRecord(): CrossSessionCommunicationRecord {
  return {
    scopedId: "rec-1",
    requestId: "req-1",
    sender: { engine: "claude", sessionId: "parent-1", workspacePath: "/ws/app", title: "Parent" },
    target: { engine: "claude", sessionId: "child-1", workspacePath: "/ws/app", title: "Child" },
    message: "Please continue the audit",
    status: "awaiting_cost_approval",
    acceptedAt: 1,
    updatedAt: 1,
    leaderCostApproval: { branchId: "b-1", requestId: "ap-1", model: "claude-opus-4-6" },
  };
}

describe("CrossSessionCostApproval claudeUltracode forwarding", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    vi.clearAllMocks();
    mocks.handoffLeaderCostApproval.mockResolvedValue(undefined);
    mocks.canPrepareCrossSessionHandoff.mockReturnValue(true);
    await i18n.changeLanguage("en");
    useChatStore.setState({
      sessions: [TARGET_META],
      openTabs: [],
      bySession: {},
      drafts: {},
      models: {},
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("forwards ManagedChildHandoff's 4th claudeUltracode arg as the 6th arg to handoffLeaderCostApproval", async () => {
    const rec = makeRecord();
    await act(async () => {
      root.render(<CrossSessionCostApproval record={rec} />);
    });

    const openBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === i18n.t("crossSession.managedHandoffOpen"),
    )!;
    expect(openBtn).toBeTruthy();
    await act(async () => openBtn.click());

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="mock-submit-ultracode-true"]')!.click();
    });
    expect(mocks.handoffLeaderCostApproval).toHaveBeenCalledTimes(1);
    const call = mocks.handoffLeaderCostApproval.mock.calls[0];
    expect(call[0]).toMatchObject({ scopedId: "rec-1" });
    expect(call[1]).toBe("summary-with-ultracode");
    expect(typeof call[2]).toBe("string");
    expect(call[3]).toEqual({ engine: "claude", model: "claude-opus-4-6", providerId: "__local__" });
    expect(call[4]).toBeUndefined();
    expect(call[5]).toBe(true);
  });

  it("preserves exact 3-arg call arity when claudeUltracode, tier, and targetSelection are omitted", async () => {
    const rec = makeRecord();
    await act(async () => {
      root.render(<CrossSessionCostApproval record={rec} />);
    });

    const openBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === i18n.t("crossSession.managedHandoffOpen"),
    )!;
    await act(async () => openBtn.click());

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="mock-submit-plain"]')!.click();
    });
    expect(mocks.handoffLeaderCostApproval).toHaveBeenCalledTimes(1);
    expect(mocks.handoffLeaderCostApproval.mock.calls[0]).toHaveLength(3);
  });
});
