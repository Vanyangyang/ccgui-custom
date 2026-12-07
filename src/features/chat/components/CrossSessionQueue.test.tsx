import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { CrossSessionQueue } from "./CrossSessionQueue";
import { useCrossSessionActivityStore, type CrossSessionCommunicationRecord } from "../cross-session";
import { usePeerReplyOutboxStore, usePeerThreadStore, type PeerReplyNotice } from "../peer-reply-wakeup";
import type { ActiveSession } from "../store";

const actions = vi.hoisted(() => ({
  send: vi.fn(async () => {}),
  cancel: vi.fn(async () => {}),
  dispose: vi.fn(async () => {}),
  peerAttach: vi.fn(async () => {}),
  peerDetach: vi.fn(async () => {}),
  peerWake: vi.fn(async () => {}),
  peerDismiss: vi.fn(async () => {}),
  threadBudget: vi.fn(async () => null),
  peerMute: vi.fn(async () => {}),
  resumeSuspended: vi.fn(async () => {}),
}));
vi.mock("../cross-session", async (original) => ({
  ...await original<typeof import("../cross-session")>(),
  sendCrossSessionMessageNow: actions.send,
  cancelCrossSessionMessage: actions.cancel,
  disposeCrossSessionInboxMessage: actions.dispose,
}));
vi.mock("../peer-reply-wakeup", async (original) => ({
  ...await original<typeof import("../peer-reply-wakeup")>(),
  attachPeerReplyToNextMessage: actions.peerAttach,
  detachPeerReplyFromNextMessage: actions.peerDetach,
  approvePeerReplyWake: actions.peerWake,
  dismissPeerReplyNotice: actions.peerDismiss,
  adjustPeerThreadBudget: actions.threadBudget,
  setPeerMuted: actions.peerMute,
  resumeSuspendedTaskAnchor: actions.resumeSuspended,
}));
const chat = vi.hoisted(() => ({ sessions: [], bySession: {} as Record<string, any>, drafts: {} as Record<string, string>, setSessionError: vi.fn() }));
vi.mock("../store", () => ({
  useChatStore: Object.assign((selector: (state: typeof chat) => unknown) => selector(chat), { getState: () => chat }),
  sessionKey: (engine: string, id: string, workspace: string) => JSON.stringify([engine, id, workspace]),
}));
// The approval component's own tests verify approval actions; this sentinel verifies routing.
vi.mock("./CrossSessionCostApproval", () => ({ CrossSessionCostApproval: () => <div data-testid="approval-card" /> }));
const target = { engine: "claude", sessionId: "target", workspacePath: "/ws" };
const record = (overrides: Partial<CrossSessionCommunicationRecord> = {}): CrossSessionCommunicationRecord => ({
  scopedId: "message", requestId: "request", sender: { ...target, sessionId: "sender", title: "来源会话" }, target,
  message: "完整原文 👩🏽‍💻\n```ts\nconst x = 1;\n```\n".repeat(10), status: "received", acceptedAt: 1, updatedAt: 2,
  mailbox: { phase: "received", relation: "update", parentRequestId: "parent", kind: "correction", waitReason: "target_busy" }, ...overrides,
});
let node: HTMLDivElement;
let root: Root;
const store = useCrossSessionActivityStore;
const render = () => act(async () => root.render(<CrossSessionQueue active={target as ActiveSession} />));
beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  store.getState().reset();
  usePeerReplyOutboxStore.getState().reset();
  usePeerThreadStore.getState().reset();
  chat.bySession = {};
  chat.drafts = {};
  vi.clearAllMocks();
  await i18n.changeLanguage("zh");
  node = document.createElement("div"); document.body.append(node); root = createRoot(node);
});
afterEach(async () => { await act(async () => root.unmount()); node.remove(); });

it("receives related messages quietly and expands verbatim originals with explicit interrupt controls", async () => {
  await render(); expect(node.textContent).toBe("");
  const item = record(); await act(async () => store.getState().upsertRecord(item));
  expect(node.textContent).toContain(i18n.t("crossSession.inboxTitle"));
  expect(node.textContent).toContain("来源会话");
  expect(node.textContent).toContain(i18n.t("crossSession.mailboxKind.correction"));
  expect(node.textContent).toContain(i18n.t("crossSession.mailboxWait.target_busy"));
  const disclosure = node.querySelector("details")!;
  expect(disclosure.open).toBe(false);
  await act(async () => node.querySelector("summary")!.click());
  expect(disclosure.open).toBe(true); expect(disclosure.querySelector("p")!.textContent).toBe(item.message);
  const button = Array.from(node.querySelectorAll("button")).find((b) => b.textContent === i18n.t("crossSession.inboxInterrupt"))!;
  expect(button.title).toBe(i18n.t("crossSession.inboxInterruptTooltip"));
  await act(async () => button.click()); expect(actions.send).toHaveBeenCalledWith("message");
});

it("immediately hides normally retrieved executing messages from the floating inbox card", async () => {
  const item = record({
    status: "executing",
    mailbox: { phase: "retrieved", relation: "reply", parentRequestId: "parent", kind: "information", retrievedAt: 10 },
  });
  store.getState().upsertRecord(item);
  await render();
  expect(node.querySelector('[data-testid="cross-session-inbox"]')).toBeNull();
  expect(node.textContent).toBe("");
});

it("keeps managed parent input out of ordinary consultation queue and never offers interrupt", async () => {
  store.getState().upsertRecord(record({ mailbox: { phase: "received", relation: "task", parentRequestId: "question", kind: "information", waitReason: "target_busy" } }));
  await render();
  expect(node.textContent).toContain(i18n.t("crossSession.managedParentTitle"));
  expect(node.textContent).not.toContain(i18n.t("crossSession.queueTitle"));
  expect(Array.from(node.querySelectorAll("button")).some(button => button.textContent === i18n.t("crossSession.inboxInterrupt"))).toBe(false);
  const cancel = Array.from(node.querySelectorAll("button")).find(button => button.textContent === i18n.t("crossSession.costCancel"))!;
  await act(async () => cancel.click());
  expect(actions.cancel).toHaveBeenCalledWith("message");
  expect(actions.send).not.toHaveBeenCalled();
});

it.each(["retrieved", "uncertain"] as const)("offers safe human disposition controls without dangerous resend for unsettled %s", async (phase) => {
  const item = record(); item.mailbox = { ...item.mailbox!, phase, waitReason: "processing_unconfirmed" }; item.status = "unknown";
  store.getState().upsertRecord(item); await render();
  expect(node.textContent).toContain(i18n.t(`crossSession.mailboxPhase.${phase}`));
  const labels = Array.from(node.querySelectorAll("button"), (b) => b.textContent);
  expect(labels).toEqual([
    i18n.t("crossSession.inboxVerify"),
    i18n.t("crossSession.inboxDrop"),
    i18n.t("crossSession.inboxDismissReminder"),
  ]);
  expect(labels).not.toContain(i18n.t("crossSession.inboxInterrupt"));
  const verifyBtn = Array.from(node.querySelectorAll("button")).find((b) => b.textContent === i18n.t("crossSession.inboxVerify"))!;
  await act(async () => verifyBtn.click());
  expect(actions.dispose).toHaveBeenCalledWith("message", "verified");
  expect(actions.send).not.toHaveBeenCalled();
});

it("separates deferred messages with move-to-deferred and drop actions and supports local dismissal", async () => {
  const item = record({
    status: "unknown",
    mailbox: { phase: "deferred", relation: "update", parentRequestId: "parent", kind: "constraint" },
  });
  store.getState().upsertRecord(item); await render();
  const labels = Array.from(node.querySelectorAll("button"), (b) => b.textContent);
  expect(labels).toEqual([
    i18n.t("crossSession.inboxMoveDeferred"),
    i18n.t("crossSession.inboxDrop"),
  ]);
  const moveBtn = Array.from(node.querySelectorAll("button")).find((b) => b.textContent === i18n.t("crossSession.inboxMoveDeferred"))!;
  await act(async () => moveBtn.click());
  expect(node.querySelector('[data-testid="cross-session-inbox"]')).toBeNull();
  expect(actions.send).not.toHaveBeenCalled();
});

it.each(["permission", "cost_approval", "stopped", "target_unavailable"] as const)("explains a held %s message without starting it", async (waitReason) => {
  const item = record(); item.mailbox = { ...item.mailbox!, waitReason }; store.getState().upsertRecord(item); await render();
  expect(node.textContent).toContain(i18n.t(`crossSession.mailboxWait.${waitReason}`));
  expect(node.querySelectorAll("button")).toHaveLength(0);
});

it("preserves the ordinary consultation queue", async () => {
  store.getState().upsertRecord(record({ mailbox: undefined })); await render();
  expect(node.textContent).toContain(i18n.t("crossSession.queueTitle"));
  expect(node.querySelector('[data-testid="cross-session-inbox"]')).toBeNull();
  const button = node.querySelector<HTMLButtonElement>(`button[title="${i18n.t("crossSession.sendNowTooltip")}"]`)!;
  await act(async () => button.click()); expect(actions.send).toHaveBeenCalledWith("message");
});

it("routes cost approval through the existing human card without an interrupt bypass", async () => {
  store.getState().upsertRecord(record({ status: "awaiting_cost_approval" })); await render();
  expect(node.querySelector('[data-testid="approval-card"]')).not.toBeNull();
  expect(node.querySelector('[data-testid="cross-session-inbox"]')).toBeNull();
  expect(node.querySelectorAll("button")).toHaveLength(0); expect(actions.send).not.toHaveBeenCalled();
});

it("keeps unconfirmed consumed constraints visible while hiding settled consumed information and human-disposed items", async () => {
  store.getState().upsertRecord(record({
    scopedId: "info-settled",
    status: "completed",
    mailbox: { phase: "consumed", relation: "update", parentRequestId: "parent", kind: "information", consumedAt: 10 },
  }));
  store.getState().upsertRecord(record({
    scopedId: "human-verified",
    status: "unknown",
    mailbox: {
      phase: "uncertain", relation: "update", parentRequestId: "parent", kind: "correction",
      waitReason: "processing_unconfirmed", disposition: { by: "human", action: "verified", at: 12 },
    },
  }));
  store.getState().upsertRecord(record({
    scopedId: "constraint-warn",
    status: "unknown",
    mailbox: { phase: "consumed", relation: "update", parentRequestId: "parent", kind: "constraint", consumedAt: 11, waitReason: "constraint_unconfirmed" },
  }));
  await render();
  const items = node.querySelectorAll('[data-testid="cross-session-inbox-message"]');
  expect(items).toHaveLength(1);
  expect(node.textContent).toContain(i18n.t("crossSession.mailboxPhase.consumed"));
  expect(node.textContent).toContain(i18n.t("crossSession.mailboxWait.constraint_unconfirmed"));
});

it("hides manual peer-thread and peer-reply choice cards while keeping manual suspended-task resume card only when autoResume is false", async () => {
  const notice: PeerReplyNotice = {
    id: `cross:${"a".repeat(64)}`,
    requestId: "handoff-req",
    sender: { ...target, title: "发送方" },
    target: { engine: "agy", sessionId: "peer-b", workspacePath: "/ws", title: "游戏工作台" },
    state: "pending",
    outcome: "completed",
    replyText: "交接已完成，接口如下",
    truncated: false,
    createdAt: 100,
    updatedAt: 200,
  };
  usePeerReplyOutboxStore.getState().setNotices([notice]);
  const other = { engine: "codex", sessionId: "peer-codex", workspacePath: "/ws", title: "架构对话" };
  usePeerThreadStore.getState().setThreads([{
    threadId: `cross:${"b".repeat(64)}`,
    rootRequestId: "root-1",
    initiator: other,
    peer: target,
    state: "closed_budget",
    questionsUsed: 2,
    maxQuestions: 2,
    infoMessagesUsed: 0,
    totalBytesUsed: 256,
    autoWakeupsUsed: 1,
    expiresAt: Date.now() + 60_000,
    createdAt: 100,
    updatedAt: 200,
    admittedRequests: [],
  }]);
  const key = JSON.stringify([target.engine, target.sessionId, target.workspacePath]);
  usePeerThreadStore.getState().setSuspendedAnchor({
    sessionKey: key,
    engine: target.engine,
    sessionId: target.sessionId,
    workspacePath: target.workspacePath,
    interruptedAt: 300,
    originalPromptExcerpt: "继续完善构建脚本",
    observedTools: ["edit_file"],
    backgroundTasksTerminated: false,
    autoResume: true,
  });

  await render();
  expect(node.querySelector('[data-testid="peer-thread-bar"]')).toBeNull();
  expect(node.querySelector('[data-testid="peer-reply-outbox"]')).toBeNull();
  expect(node.querySelector('[data-testid="suspended-task-anchor"]')).toBeNull();

  // Manual interrupted/degraded anchor (autoResume: false) still shows resume controls.
  await act(async () => {
    usePeerThreadStore.getState().setSuspendedAnchor({
      sessionKey: key,
      engine: target.engine,
      sessionId: target.sessionId,
      workspacePath: target.workspacePath,
      interruptedAt: 300,
      originalPromptExcerpt: "继续完善构建脚本",
      observedTools: ["edit_file"],
      backgroundTasksTerminated: true,
      autoResume: false,
    });
  });

  expect(node.querySelector('[data-testid="peer-thread-bar"]')).toBeNull();
  expect(node.querySelector('[data-testid="peer-reply-outbox"]')).toBeNull();
  const resumeCard = node.querySelector('[data-testid="suspended-task-anchor"]')!;
  expect(resumeCard).not.toBeNull();
  expect(resumeCard.textContent).toContain("继续完善构建脚本");
  expect(resumeCard.textContent).toContain(i18n.t("crossSession.suspendedTaskAgyBgNotice"));
  const resumeBtn = Array.from(resumeCard.querySelectorAll("button")).find((b) => b.textContent === i18n.t("crossSession.suspendedTaskResume"))!;
  await act(async () => resumeBtn.click());
  expect(actions.resumeSuspended).toHaveBeenCalledTimes(1);
});
