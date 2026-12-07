import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostChatSession, HostChatTarget } from "@ccgui/plugin-sdk";
import type { EngineEventPayload } from "@/lib/events";
import type { SessionMeta, Workspace } from "@/lib/ipc";
import { createRuntimeCheckpointCoordinator } from "@/lib/runtime-checkpoint";
import { createHostChatBridge, type HostChatFacade } from "@/features/plugins/runtime/chat-bridge";
import { createPeerLiveDelivery, type PeerLiveDeliveryFacade } from "./peer-live-delivery";
import { createCrossSessionHandler, useCrossSessionActivityStore, type CrossSessionRequest } from "./cross-session";
import {
  formatSuspendedTaskResumePrompt,
  recordSuspendedTaskAnchor,
  tryAutoResumeSuspendedAnchors,
  usePeerThreadStore,
  type PeerThreadAdmitResult,
} from "./peer-reply-wakeup";
import { EMPTY_SESSION, runRouting } from "./store/stream";
import { sessionKey } from "./store/persistence";
import type { ChatStore } from "./store/types";

vi.mock("@/lib/transport", () => ({ isWeb: false, invoke: vi.fn(), listen: vi.fn(async () => () => {}) }));
vi.mock("./store", async () => ({
  useChatStore: { getState: vi.fn(), subscribe: vi.fn(() => () => {}) },
  sessionKey: (await import("./store/persistence")).sessionKey,
}));

const a = { engine: "claude", sessionId: "sender-12345678", workspacePath: "G:/source" };
const b = { engine: "codex", sessionId: "target-12345678", workspacePath: "G:/target" };
const identity = { clientInstanceId: "p1p2-desktop", windowId: "p1p2-window" };
const targetOf = (p: typeof a): HostChatTarget => ({
  client: "ccgui",
  ...identity,
  ...p,
  nativeSessionId: p.sessionId,
  guiSessionId: p.sessionId,
});

describe("P1/P2 bounded threads, live peer interjection, and suspended resume anchors", () => {
  const disposers: Array<() => void> = [];
  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
    useCrossSessionActivityStore.getState().reset();
    usePeerThreadStore.getState().reset();
  });
  afterEach(() => {
    disposers.splice(0).forEach((d) => d());
    vi.unstubAllGlobals();
  });

  function setup(options: { canInterject?: boolean; muted?: boolean } = {}) {
    const metas = [a, b].map((p) => ({ ...p, title: p.sessionId, model: "gpt-6.2-astra", promptCache: null }) as SessionMeta);
    const state = {
      initialized: true,
      bySession: {},
      sessions: metas,
      archivedSessionKeys: {},
      openTabs: metas.map((m) => ({ engine: m.engine, sessionId: m.sessionId, workspacePath: m.workspacePath, model: m.model })),
      active: a,
      permission: "manual",
    } as unknown as ChatStore;
    for (const m of metas) {
      state.bySession[sessionKey(m.engine, m.sessionId, m.workspacePath)] = {
        ...EMPTY_SESSION,
        messages: [],
        activeModel: m.model,
        usage: { input_tokens: 100 },
      };
    }
    state.selectSession = vi.fn(async () => {});

    const sessions = new Map<string, HostChatSession>([
      [a.sessionId, { ...targetOf(a), status: "idle" }],
      [b.sessionId, { ...targetOf(b), status: "busy" }],
    ]);
    const subscribers = new Set<() => void>();
    let receive: (events: EngineEventPayload[]) => void = () => {};
    const host: HostChatFacade = {
      identity,
      current: () => sessions.get(a.sessionId)!,
      model: () => "gpt-6.2-astra",
      inspect: (t) => sessions.get(t.nativeSessionId) ?? null,
      send: vi.fn(async (t, _prompt, runId) => {
        sessions.set(t.nativeSessionId, { ...t, status: "busy" });
        return { runId, sessionId: t.nativeSessionId };
      }),
      subscribe: (cb) => {
        subscribers.add(cb);
        return () => { subscribers.delete(cb); };
      },
      wasInterrupted: () => false,
    };

    const deliveredLivePrompts: string[] = [];
    const peerLive: PeerLiveDeliveryFacade = {
      inspect: (t) =>
        t.nativeSessionId === b.sessionId
          ? {
              status: "busy",
              canInterject: options.canInterject !== false,
              runId: "live-run-b",
              deliveryMode: options.canInterject !== false ? "steer" : null,
            }
          : null,
      deliver: vi.fn(async (_target, prompt, expectedRunId, beforeDelivery) => {
        await beforeDelivery("steer", expectedRunId);
        deliveredLivePrompts.push(prompt);
        return { delivery: "steer" as const, runId: expectedRunId };
      }),
    };

    const data = new Map<string, unknown>();
    const checkpoint = createRuntimeCheckpointCoordinator();
    checkpoint.initialize(undefined, { requiredParticipants: [] });
    const bridge = createHostChatBridge(
      "p1p2-bridge-test",
      {
        get: async (_id, k) => data.get(k) ?? null,
        set: async (_id, k, v) => { data.set(k, structuredClone(v)); },
        delete: async () => {},
      },
      {
        host: async () => host,
        peerLive: async () => peerLive,
        isPeerMuted: () => options.muted === true,
        listen: async (cb) => { receive = cb; return () => {}; },
        checkpoint,
      },
    );
    disposers.push(bridge.dispose);

    const peerReply = {
      register: vi.fn(async () => {}),
      commit: vi.fn(async () => {}),
      consumeSync: vi.fn(async () => true),
    };
    const peerThread = {
      admit: vi.fn(async (args): Promise<PeerThreadAdmitResult> => ({
        thread: {
          threadId: args.requestedThreadId ?? args.scopedId,
          rootRequestId: args.requestId,
          initiator: args.sender,
          peer: args.target,
          state: "open",
          questionsUsed: 1,
          maxQuestions: args.requestedMaxRounds ?? 1,
          pendingAnswerFor: args.scopedId,
          infoMessagesUsed: 0,
          totalBytesUsed: args.payloadBytes,
          autoWakeupsUsed: 0,
          expiresAt: Date.now() + 7_200_000,
          createdAt: Date.now(),
          updatedAt: Date.now(),
          admittedRequests: [args.scopedId],
        },
        questionConsumed: args.expectsReply,
        remainingQuestions: Math.max(0, (args.requestedMaxRounds ?? 1) - 1),
        isFinalRound: (args.requestedMaxRounds ?? 1) <= 1,
        peerOriginatedTurn: false,
      })),
    };
    const handler = createCrossSessionHandler({
      bridge,
      store: { getState: () => state },
      peerReply,
      peerThread,
      catalog: async () => ({
        sessions: metas,
        archived: [],
        workspaces: [a, b].map(({ workspacePath }) => ({ path: workspacePath }) as Workspace),
      }),
    });

    const call = (participant: typeof a, method: string, args: Record<string, unknown>, runId = `run-${participant.sessionId}`) =>
      handler({ requestId: "req", sender: { ...participant, runId }, method, arguments: args } as CrossSessionRequest) as Promise<any>;

    return { bridge, host, peerLive, peerReply, peerThread, deliveredLivePrompts, call, emit: (events: EngineEventPayload[]) => receive(events) };
  }

  it("interjects a live peer question on Codex steer, settles immediately via ACK with continuationReminder, and limits 1 active interjection per run", async () => {
    const f = setup();
    const q1 = await f.call(a, "send_message", {
      request_id: "q-live-1",
      session_id: b.sessionId,
      intent: "question",
      max_rounds: 16,
      message: "接口字段名是 systemMap 还是 overview？",
      wait_seconds: 0,
    });
    expect(q1.thread).toMatchObject({ questions_used: 1, max_questions: 16, remaining_questions: 15, is_final_round: false });
    await vi.waitFor(() => expect(f.peerLive.deliver).toHaveBeenCalledTimes(1));
    expect(f.deliveredLivePrompts[0]).toContain("acknowledge_message");
    expect(f.deliveredLivePrompts[0]).toContain("round 1/16");
    expect(f.host.send).not.toHaveBeenCalled();

    // A second concurrent question to the same active run must NOT overlap; it stays queued.
    const q2 = await f.call(a, "send_message", {
      request_id: "q-live-2",
      session_id: b.sessionId,
      intent: "question",
      message: "第二个并行问题",
      wait_seconds: 0,
    });
    expect(q2.status).toBe("queued");
    expect(f.peerLive.deliver).toHaveBeenCalledTimes(1);

    // B answers q1 immediately via acknowledge_message while its primary turn keeps running!
    const ackRes = await f.call(
      b,
      "acknowledge_message",
      { message_id: q1.message_id, outcome: "handled", response: "字段名统一叫 systemMap。" },
      "live-run-b",
    );
    expect(ackRes.receipt).toMatchObject({ status: "completed", text: "字段名统一叫 systemMap。", mailbox: { phase: "handled" } });
    expect(ackRes.continuationReminder).toContain("Resume and complete your original primary task");
    expect(f.peerReply.commit).toHaveBeenCalledWith(expect.objectContaining({
      id: q1.message_id,
      outcome: "completed",
      replyText: "字段名统一叫 systemMap。",
    }));
  });

  it("never guesses answer on missed ACK and attaches host-observed tools as delivered_unconfirmed", async () => {
    const f = setup();
    const q1 = await f.call(a, "send_message", {
      request_id: "q-missed-ack",
      session_id: b.sessionId,
      intent: "question",
      message: "确认状态",
      wait_seconds: 0,
    });
    await vi.waitFor(() => expect(f.peerLive.deliver).toHaveBeenCalledTimes(1));

    // Target runs tools and finishes turn without calling acknowledge_message.
    f.emit([
      { runId: "live-run-b", engine: b.engine, sessionId: b.sessionId, kind: "tool_start" as any, seq: 1, data: { name: "edit_file" } },
      { runId: "live-run-b", engine: b.engine, sessionId: b.sessionId, kind: "delta", seq: 2, data: "这是原任务的普通输出，不是回答插话的" },
      { runId: "live-run-b", engine: b.engine, sessionId: b.sessionId, kind: "done", seq: 3, data: {} },
    ]);

    await vi.waitFor(async () => {
      const receipt = await f.bridge.receipt(q1.message_id) as any;
      expect(receipt).toMatchObject({
        status: "unknown",
        mailbox: {
          phase: "uncertain",
          waitReason: "processing_unconfirmed",
          observedTools: ["edit_file"],
          turnEndKind: "done",
        },
      });
      expect(receipt.text).toBeUndefined();
      expect(receipt.error).toContain("delivered_unconfirmed");
      expect(receipt.error).toContain("edit_file");
    });
  });

  it("never live-interjects handoff requests or muted senders and falls back to FIFO queue", async () => {
    const f = setup();
    const handoff = await f.call(a, "send_message", {
      request_id: "handoff-work",
      session_id: b.sessionId,
      intent: "handoff",
      message: "请接手改造整个工作台 UI",
      wait_seconds: 0,
    });
    expect(handoff.status).toBe("queued");
    expect(f.peerLive.deliver).not.toHaveBeenCalled();

    const mutedFixture = setup({ muted: true });
    const mutedQ = await mutedFixture.call(a, "send_message", {
      request_id: "q-muted",
      session_id: b.sessionId,
      intent: "question",
      message: "静音期间不插话",
      wait_seconds: 0,
    });
    expect(mutedQ.status).toBe("queued");
    expect(mutedFixture.peerLive.deliver).not.toHaveBeenCalled();
  });

  it("records a factual suspended task anchor with AGY background-task notice on manual interrupt", () => {
    const key = sessionKey("agy", "agy-1", "G:/ws");
    const mockStore = {
      getState: () => ({
        bySession: {
          [key]: {
            ...EMPTY_SESSION,
            streaming: true,
            nativeTaskRunId: "run-agy-1",
            messages: [
              { seq: 1, role: "user", text: "帮我重构音频管线并补齐测试", ts: "1" },
              { seq: 2, role: "tool", text: "edit_file", ts: "2" },
              { seq: 3, role: "tool", text: "run_command", ts: "3" },
            ],
          },
        },
      }),
    } as any;

    const anchor = recordSuspendedTaskAnchor({ engine: "agy", sessionId: "agy-1", workspacePath: "G:/ws" }, "cross:req", mockStore);
    expect(anchor).not.toBeNull();
    expect(anchor!.backgroundTasksTerminated).toBe(true);
    expect(anchor!.observedTools).toEqual(["edit_file", "run_command"]);
    expect(anchor!.originalPromptExcerpt).toContain("重构音频管线");
    const prompt = formatSuspendedTaskResumePrompt(anchor!);
    expect(prompt).toContain("AGY");
    expect(prompt).toContain("edit_file, run_command");
    expect(prompt).toContain("do not blindly repeat completed side effects");
  });

  it("proactively live-interjects omitted intent and request, bypasses queued handoff, and immediately kicks the next interjection after ACK", async () => {
    const f = setup();
    // Queue a handoff first — must NOT block subsequent interjectable peer messages.
    const handoff = await f.call(a, "send_message", {
      request_id: "handoff-first",
      session_id: b.sessionId,
      intent: "handoff",
      message: "稍后有空时重构整个模块",
      wait_seconds: 0,
    });
    expect(handoff.status).toBe("queued");
    expect(f.peerLive.deliver).not.toHaveBeenCalled();

    // Omitted intent defaults to proactive interjection and jumps past queued handoff!
    const q1 = await f.call(a, "send_message", {
      request_id: "default-intent-1",
      session_id: b.sessionId,
      message: "请确认导出字段名",
      wait_seconds: 0,
    });
    await vi.waitFor(() => expect(f.peerLive.deliver).toHaveBeenCalledTimes(1));

    // Second request arrives while q1 is active -> waits cleanly in queue.
    const q2 = await f.call(a, "send_message", {
      request_id: "request-intent-2",
      session_id: b.sessionId,
      intent: "request",
      message: "顺便核对下版本号",
      wait_seconds: 0,
    });
    expect(q2.status).toBe("queued");
    expect(f.peerLive.deliver).toHaveBeenCalledTimes(1);

    // Settling q1 via acknowledge_message immediately kicks q2 onto the same live turn!
    await f.call(
      b,
      "acknowledge_message",
      { message_id: q1.message_id, outcome: "handled", response: "导出字段名是 systemMap。" },
      "live-run-b",
    );
    await vi.waitFor(() => expect(f.deliveredLivePrompts).toHaveLength(2));
    expect(f.deliveredLivePrompts[1]).toContain("顺便核对下版本号");
  });

  it("allows same-thread multi-round follow-ups from peer-originated wakeup turns to live-interject back", async () => {
    const f = setup();
    f.peerThread.admit.mockResolvedValueOnce({
      thread: {
        threadId: "cross:thread-multi",
        rootRequestId: "r1",
        initiator: a,
        peer: b,
        state: "open",
        questionsUsed: 2,
        maxQuestions: 4,
        pendingAnswerFor: "cross:r2",
        infoMessagesUsed: 0,
        totalBytesUsed: 256,
        autoWakeupsUsed: 1,
        expiresAt: Date.now() + 7_200_000,
        createdAt: Date.now(),
        updatedAt: Date.now(),
        admittedRequests: ["cross:r1", "cross:r2"],
      },
      questionConsumed: true,
      remainingQuestions: 2,
      isFinalRound: false,
      peerOriginatedTurn: true,
    });

    await f.call(a, "send_message", {
      request_id: "round-2",
      session_id: b.sessionId,
      thread_id: "cross:thread-multi",
      intent: "question",
      message: "第 2 轮追问：是否还要兼容旧版配置？",
      wait_seconds: 0,
    });
    await vi.waitFor(() => expect(f.peerLive.deliver).toHaveBeenCalledTimes(1));
    expect(f.deliveredLivePrompts[0]).toContain("round 2/4");
  });

  it("enforces quality-safe preemption rules across Codex, Claude running, AGY (with/without bg tasks), and Cursor", () => {
    runRouting.clear();
    const mkTarget = (engine: string, sessionId: string): HostChatTarget => ({
      client: "ccgui",
      ...identity,
      engine,
      nativeSessionId: sessionId,
      guiSessionId: sessionId,
      workspacePath: "G:/ws",
    });
    const codexKey = sessionKey("codex", "c1", "G:/ws");
    const claudeKey = sessionKey("claude", "11111111-1111-1111-1111-111111111111", "G:/ws");
    const agyCleanKey = sessionKey("agy", "a-clean", "G:/ws");
    const agyBgKey = sessionKey("agy", "a-bg", "G:/ws");
    const cursorKey = sessionKey("cursor", "cur-1", "G:/ws");
    runRouting.set("run-codex", codexKey);
    runRouting.set("run-claude", claudeKey);
    runRouting.set("run-agy-clean", agyCleanKey);
    runRouting.set("run-agy-bg", agyBgKey);

    const launch = { model: "m", effort: null, provider: null, permission: "manual" };
    const state = {
      initialized: true,
      permission: "manual",
      engines: [
        { id: "codex", permissions: ["manual"] },
        { id: "claude", permissions: ["manual"] },
        { id: "agy", permissions: ["manual"] },
        { id: "cursor", permissions: ["manual"] },
      ],
      models: { codex: "m", claude: "m", agy: "m", cursor: "m" },
      efforts: {},
      providers: {},
      archivedSessionKeys: {},
      drafts: { [codexKey]: "用户草稿箱里未发出的文字不应挡住 Codex steer" },
      openTabs: [
        { engine: "codex", sessionId: "c1", workspacePath: "G:/ws" },
        { engine: "claude", sessionId: "11111111-1111-1111-1111-111111111111", workspacePath: "G:/ws" },
        { engine: "agy", sessionId: "a-clean", workspacePath: "G:/ws" },
        { engine: "agy", sessionId: "a-bg", workspacePath: "G:/ws" },
        { engine: "cursor", sessionId: "cur-1", workspacePath: "G:/ws" },
      ],
      sessions: [],
      bySession: {
        [codexKey]: { ...EMPTY_SESSION, streaming: true, codexRunId: "run-codex", liveLaunch: launch },
        [claudeKey]: { ...EMPTY_SESSION, streaming: true, nativeTaskRunId: "run-claude", nativeActivity: "running", liveLaunch: launch },
        [agyCleanKey]: { ...EMPTY_SESSION, streaming: true, nativeTaskRunId: "run-agy-clean", nativeTasks: [] },
        [agyBgKey]: { ...EMPTY_SESSION, streaming: true, nativeTaskRunId: "run-agy-bg", nativeTasks: [{ id: "bg-1", status: "running" }] },
        [cursorKey]: { ...EMPTY_SESSION, streaming: true, nativeTaskRunId: "run-cursor" },
      },
    } as unknown as ChatStore;

    const live = createPeerLiveDelivery({ store: { getState: () => state } });
    // Codex steers even when user has unrelated text in the composer draft.
    expect(live.inspect(mkTarget("codex", "c1"))).toMatchObject({ canInterject: true, deliveryMode: "steer" });
    // Claude running supports non-destructive Esc preempt + auto-resume.
    expect(live.inspect(mkTarget("claude", "11111111-1111-1111-1111-111111111111"))).toMatchObject({
      canInterject: false,
      canPreempt: true,
      preemptReason: "claude_running_esc",
    });
    // AGY with zero active background tasks supports safe preempt + auto-resume.
    expect(live.inspect(mkTarget("agy", "a-clean"))).toMatchObject({
      canInterject: false,
      canPreempt: true,
      preemptReason: "agy_no_bg_tasks",
    });
    // AGY with active running background tasks refuses preemption to protect session quality.
    expect(live.inspect(mkTarget("agy", "a-bg"))).toMatchObject({
      canInterject: false,
      canPreempt: false,
    });
    // Cursor stays queued cleanly.
    expect(live.inspect(mkTarget("cursor", "cur-1"))).toMatchObject({
      canInterject: false,
      canPreempt: false,
    });
  });

  it("preempts cleanly, delivers interjection, returns reply, automatically resumes original task, and preserves root task prompt across re-preemption", async () => {
    const key = sessionKey(b.engine, b.sessionId, b.workspacePath);
    const sendSpy = vi.fn(async () => {});
    const mockStoreState = {
      initialized: true,
      archivedSessionKeys: {},
      drafts: {},
      openTabs: [{ engine: b.engine, sessionId: b.sessionId, workspacePath: b.workspacePath }],
      bySession: {
        [key]: {
          ...EMPTY_SESSION,
          streaming: true,
          nativeTaskRunId: "orig-run-1",
          messages: [
            { seq: 1, role: "user", text: "重构渲染管线并运行完整基准", ts: "1" },
            { seq: 2, role: "tool", text: "edit_file", ts: "2" },
            { seq: 3, role: "assistant", text: "已完成第 1 步着色器拆分，准备跑基准。", ts: "3" },
          ],
        },
      },
      send: sendSpy,
      sendWhileBusy: vi.fn(async () => {}),
    } as unknown as ChatStore;
    const mockStore = { getState: () => mockStoreState };

    const anchor1 = recordSuspendedTaskAnchor(b, "cross:int-1", mockStore, {
      autoResume: true,
      backgroundTasksTerminated: false,
      activeInterjectionId: "cross:int-1",
    });
    expect(anchor1).toMatchObject({
      autoResume: true,
      preemptCount: 1,
      originalPromptExcerpt: "重构渲染管线并运行完整基准",
      lastProgressExcerpt: "已完成第 1 步着色器拆分，准备跑基准。",
      observedTools: ["edit_file"],
      backgroundTasksTerminated: false,
    });

    // While interjection is still pending, auto-resume waits.
    expect(await tryAutoResumeSuspendedAnchors({ store: mockStore, hasPendingInterjectionForTarget: () => true })).toBe(0);
    expect(sendSpy).not.toHaveBeenCalled();

    // Target finishes interjection and becomes idle -> auto-resume fires immediately!
    mockStoreState.bySession[key] = { ...mockStoreState.bySession[key], streaming: false };
    expect(await tryAutoResumeSuspendedAnchors({ store: mockStore, hasPendingInterjectionForTarget: () => false })).toBe(1);
    expect(sendSpy).toHaveBeenCalledTimes(1);
    const resumedPrompt = (sendSpy.mock.calls[0] as unknown[])[0] as string;
    expect(resumedPrompt).toContain("[Automatic task resume after cross-chat interjection]");
    expect(resumedPrompt).toContain("重构渲染管线并运行完整基准");
    expect(resumedPrompt).toContain("已完成第 1 步着色器拆分");

    // If re-preempted after auto-resume prompt landed in messages, root user prompt is preserved!
    mockStoreState.bySession[key] = {
      ...mockStoreState.bySession[key],
      streaming: true,
      messages: [
        ...mockStoreState.bySession[key].messages,
        { seq: 4, role: "user", text: resumedPrompt, ts: "4" },
        { seq: 5, role: "tool", text: "run_command", ts: "5" },
      ],
    };
    const anchor2 = recordSuspendedTaskAnchor(b, "cross:int-2", mockStore, {
      autoResume: true,
      backgroundTasksTerminated: false,
    });
    expect(anchor2!.originalPromptExcerpt).toBe("重构渲染管线并运行完整基准");
    expect(anchor2!.observedTools).toEqual(["edit_file", "run_command"]);

    // If human starts typing in composer draft before auto-resume fires, degrade to manual card instead of fighting user!
    mockStoreState.bySession[key] = { ...mockStoreState.bySession[key], streaming: false };
    mockStoreState.drafts = { [key]: "先别继续了，我改下需求" };
    expect(await tryAutoResumeSuspendedAnchors({ store: mockStore, hasPendingInterjectionForTarget: () => false })).toBe(0);
    expect(usePeerThreadStore.getState().suspendedAnchors[key]?.autoResume).toBe(false);
    expect(sendSpy).toHaveBeenCalledTimes(1);
  });

  it("bridge preemptPeerTurn yields a user turn, delivers prioritized interjection on idle, and never preempts an in-flight peer turn", async () => {
    const f = setup({ canInterject: false });
    let busyRunId = "user-orig-run";
    const preemptSpy = vi.fn(async () => true);
    f.peerLive.inspect = (t) =>
      t.nativeSessionId === b.sessionId
        ? {
            status: "busy",
            canInterject: false,
            canPreempt: true,
            preemptReason: "claude_running_esc" as const,
            runId: busyRunId,
            deliveryMode: null,
          }
        : null;
    f.peerLive.preempt = preemptSpy;

    const q1 = await f.call(a, "send_message", {
      request_id: "preempt-1",
      session_id: b.sessionId,
      message: "请快速核对一下端口配置",
      wait_seconds: 0,
    });
    await vi.waitFor(() => expect(preemptSpy).toHaveBeenCalledTimes(1));
    expect(preemptSpy).toHaveBeenCalledWith(expect.objectContaining({ nativeSessionId: b.sessionId }), "user-orig-run", q1.message_id);
    // Still running while waiting for yield; host.send has not fired yet.
    expect(f.host.send).not.toHaveBeenCalled();

    // Target yields cleanly -> becomes idle -> bridge delivers prioritized interjection immediately!
    const origInspect = f.host.inspect;
    f.host.inspect = (t, opts) =>
      t.nativeSessionId === b.sessionId
        ? { ...targetOf(b), status: "idle" }
        : origInspect(t, opts);
    // Notify bridge via host.subscribe callback by triggering a new status check (or sending a second message while peer turn runs).
    // Re-trigger kick by advancing turn state via host.send mock capturing the interjection's runId.
    f.emit([{ runId: "user-orig-run", engine: b.engine, sessionId: b.sessionId, kind: "done", seq: 1, data: {} }]);
    await vi.waitFor(() => expect(f.host.send).toHaveBeenCalledTimes(1));
    const peerRunId = (f.host.send as ReturnType<typeof vi.fn>).mock.calls[0][2] as string;
    expect(f.bridge.isRunServingPeerOrInterjection(peerRunId)).toBe(true);

    // Now B is busy serving q1's peerRunId; another incoming peer message must NOT preempt q1!
    busyRunId = peerRunId;
    f.host.inspect = (t, opts) =>
      t.nativeSessionId === b.sessionId
        ? { ...targetOf(b), status: "busy" }
        : origInspect(t, opts);
    const q2 = await f.call(a, "send_message", {
      request_id: "preempt-2",
      session_id: b.sessionId,
      message: "不要打断正在进行的插队任务",
      wait_seconds: 0,
    });
    expect(q2.status).toBe("queued");
    expect(preemptSpy).toHaveBeenCalledTimes(1);
  });
});
