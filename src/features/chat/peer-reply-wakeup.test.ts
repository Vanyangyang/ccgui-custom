import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostChatSession, HostChatTarget } from "@ccgui/plugin-sdk";
import type { EngineEventPayload } from "@/lib/events";
import type { SessionMeta, Workspace } from "@/lib/ipc";
import { createRuntimeCheckpointCoordinator } from "@/lib/runtime-checkpoint";
import { createHostChatBridge, type HostChatFacade } from "@/features/plugins/runtime/chat-bridge";
import { TaskPreSpawnError, type TaskSessionRef } from "@/features/plugins/runtime/task-facade";
import {
  createPeerReplyWakeupRuntime,
  formatAttachedPeerRepliesPrefix,
  usePeerReplyOutboxStore,
  type PeerReplyNotice,
  type PeerReplyWakeResolveOutcome,
} from "./peer-reply-wakeup";
import { createCrossSessionHandler, useCrossSessionActivityStore, type CrossSessionRequest } from "./cross-session";
import { EMPTY_SESSION } from "./store/stream";
import { sessionKey } from "./store/persistence";
import type { ChatStore } from "./store/types";

vi.mock("@/lib/transport", () => ({ isWeb: false, invoke: vi.fn(), listen: vi.fn(async () => () => {}) }));
vi.mock("./store", async () => ({
  useChatStore: { getState: vi.fn(), subscribe: vi.fn(() => () => {}) },
  sessionKey: (await import("./store/persistence")).sessionKey,
}));

const senderRef: TaskSessionRef = { engine: "codex", sessionId: "sender-a", workspacePath: "G:/ws" };
const targetRef: TaskSessionRef = { engine: "agy", sessionId: "target-b", workspacePath: "G:/ws" };
const scoped = (digit: string) => `cross:${digit.repeat(64)}`;

function makeNotice(overrides: Partial<PeerReplyNotice> = {}): PeerReplyNotice {
  return {
    id: scoped("1"),
    requestId: "req-handoff",
    sender: { ...senderRef, title: "发送会话 A" },
    target: { ...targetRef, title: "接收会话 B" },
    state: "pending",
    outcome: "completed",
    replyText: "交接已完成，UI 文件已冻结",
    truncated: false,
    createdAt: 100,
    updatedAt: 200,
    ...overrides,
  };
}

describe("peer reply wakeup runtime", () => {
  beforeEach(() => {
    usePeerReplyOutboxStore.getState().reset();
  });

  it("auto-wakes a hot-cache idle sender after debounce, claims atomically, and resolves delivered", async () => {
    const notice = makeNotice();
    let notices = [notice];
    const claimed: Array<[string, string]> = [];
    const resolved: Array<[string, string, PeerReplyWakeResolveOutcome]> = [];
    const prompts: string[] = [];

    const runtime = createPeerReplyWakeupRuntime({
      host: async () => ({
        ready: async () => {},
        known: () => true,
        inspect: () => "idle",
        idleForContinuation: () => true,
        openBackground: async () => {},
        wasInterrupted: () => false,
        continueMessage: async (_ref, prompt, _images, runId, beforeDelivery) => {
          await beforeDelivery("turn", runId);
          prompts.push(prompt);
          return { delivery: "turn", runId };
        },
      }),
      list: async () => notices,
      claim: async (id, runId) => {
        claimed.push([id, runId]);
        notices = notices.map((n) => (n.id === id ? { ...n, state: "starting", deliveryRunId: runId } : n));
        return true;
      },
      resolve: async (id, runId, outcome) => {
        resolved.push([id, runId, outcome]);
        notices = outcome === "delivered" ? [] : notices;
        return true;
      },
      consumeSync: async () => true,
      userAction: async () => null,
      blocked: () => false,
      paused: () => false,
      runId: () => "run-wake-1",
      debounceMs: 0,
    });

    await runtime.refresh();
    expect(claimed).toEqual([[notice.id, "run-wake-1"]]);
    expect(resolved).toEqual([[notice.id, "run-wake-1", "delivered"]]);
    expect(prompts).toHaveLength(1);
    expect(prompts[0]).toContain("交接已完成，UI 文件已冻结");
    expect(prompts[0]).toContain("req-handoff");
    expect(usePeerReplyOutboxStore.getState().notices).toEqual([]);
    runtime.dispose();
  });

  it("auto-wakes even without cost bypasses, silently attaches pending replies on user send, and never auto-attaches unknown replies", async () => {
    let pendingNotice = makeNotice();
    const unknownNotice = makeNotice({ id: scoped("2"), requestId: "req-unknown", state: "unknown", replyText: "未确认唤醒原文" });
    const continueMessage = vi.fn(async (_ref, _prompt, _images, runId, beforeDelivery) => {
      await beforeDelivery("turn", runId);
      return { delivery: "turn" as const, runId };
    });
    let blockedMode: "held" | false = false;
    const consumed: string[] = [];
    const runtime = createPeerReplyWakeupRuntime({
      host: async () => ({
        ready: async () => {},
        known: () => true,
        inspect: () => "idle",
        idleForContinuation: () => true,
        openBackground: async () => {},
        wasInterrupted: () => false,
        continueMessage,
      }),
      list: async () => (pendingNotice.state === "consumed" || pendingNotice.state === "delivered" ? [unknownNotice] : [pendingNotice, unknownNotice]),
      claim: async (id, runId) => {
        if (pendingNotice.id !== id || pendingNotice.state !== "pending") return false;
        pendingNotice = { ...pendingNotice, state: "starting", deliveryRunId: runId };
        return true;
      },
      resolve: async (_id, _runId, outcome) => {
        pendingNotice = { ...pendingNotice, state: outcome === "delivered" ? "delivered" : "pending" };
        return true;
      },
      consumeSync: async (id) => {
        consumed.push(id);
        pendingNotice = { ...pendingNotice, state: "consumed" };
        return true;
      },
      userAction: async () => null,
      blocked: () => blockedMode,
      paused: () => false,
      runId: () => "run-wake-auto",
      debounceMs: 0,
    });

    // When idle (regardless of cold cache / token count), auto-wakeup proceeds directly without blocking on a manual card.
    await runtime.refresh();
    expect(continueMessage).toHaveBeenCalledTimes(1);
    expect(pendingNotice.state).toBe("delivered");

    // When held in pending (e.g. user typing a draft or session busy), user's next send silently attaches & consumes pending,
    // while strictly leaving "unknown" notices untouched.
    blockedMode = "held";
    pendingNotice = makeNotice({ id: scoped("3"), requestId: "req-held", state: "pending", replyText: "待附着的跨会话回复" });
    await runtime.refresh();
    expect(continueMessage).toHaveBeenCalledTimes(1);
    const attached = await runtime.consumeAttachedForSession(pendingNotice.sender);
    expect(attached).toHaveLength(1);
    expect(attached[0].id).toBe(pendingNotice.id);
    expect(consumed).toEqual([pendingNotice.id]);
    expect(formatAttachedPeerRepliesPrefix(attached)).toContain("待附着的跨会话回复");
    expect(usePeerReplyOutboxStore.getState().notices.map((n) => n.id)).toEqual([unknownNotice.id]);
    runtime.dispose();
  });

  it("never replays an uncertain transport error after claim and marks it unknown", async () => {
    let notice = makeNotice();
    const outcomes: PeerReplyWakeResolveOutcome[] = [];
    const runtime = createPeerReplyWakeupRuntime({
      host: async () => ({
        ready: async () => {},
        known: () => true,
        inspect: () => "idle",
        idleForContinuation: () => true,
        openBackground: async () => {},
        wasInterrupted: () => false,
        continueMessage: async (_ref, _prompt, _images, runId, beforeDelivery) => {
          await beforeDelivery("turn", runId);
          throw new Error("transport dropped after native write");
        },
      }),
      list: async () => [notice],
      claim: async (_id, runId) => {
        notice = { ...notice, state: "starting", deliveryRunId: runId };
        return true;
      },
      resolve: async (_id, _runId, outcome) => {
        outcomes.push(outcome);
        notice = { ...notice, state: outcome === "unknown" ? "unknown" : "pending" };
        return true;
      },
      consumeSync: async () => true,
      userAction: async () => null,
      blocked: () => false,
      paused: () => false,
      runId: () => "run-uncertain",
      debounceMs: 0,
    });

    await runtime.refresh();
    expect(outcomes).toEqual(["unknown"]);
    expect(usePeerReplyOutboxStore.getState().notices[0]?.state).toBe("unknown");
    runtime.dispose();
  });

  it("retries pre-spawn TaskPreSpawnError without losing the pending notice", async () => {
    let notice = makeNotice();
    const outcomes: PeerReplyWakeResolveOutcome[] = [];
    const runtime = createPeerReplyWakeupRuntime({
      host: async () => ({
        ready: async () => {},
        known: () => true,
        inspect: () => "idle",
        idleForContinuation: () => true,
        openBackground: async () => {},
        wasInterrupted: () => false,
        continueMessage: async (_ref, _prompt, _images, runId, beforeDelivery) => {
          await beforeDelivery("turn", runId);
          throw new TaskPreSpawnError("target became busy before spawn");
        },
      }),
      list: async () => [notice],
      claim: async (_id, runId) => {
        notice = { ...notice, state: "starting", deliveryRunId: runId };
        return true;
      },
      resolve: async (_id, _runId, outcome) => {
        outcomes.push(outcome);
        notice = { ...notice, state: "pending", deliveryRunId: null };
        return true;
      },
      consumeSync: async () => true,
      userAction: async () => null,
      blocked: () => false,
      paused: () => false,
      runId: () => "run-retry",
      debounceMs: 0,
    });

    await runtime.refresh();
    expect(outcomes).toEqual(["retry"]);
    expect(notice.state).toBe("pending");
    runtime.dispose();
  });
});

describe("cross-session handler peer-reply outbox hooks", () => {
  const disposers: Array<() => void> = [];
  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
    useCrossSessionActivityStore.getState().reset();
  });
  afterEach(() => {
    disposers.splice(0).forEach((d) => d());
    vi.unstubAllGlobals();
  });

  it("returns next=end_turn_for_wakeup while queued, commits terminal reply, and consumes sync reads", async () => {
    const a = { engine: "codex", sessionId: "sender-12345678", workspacePath: "G:/source" };
    const b = { engine: "agy", sessionId: "target-12345678", workspacePath: "G:/target" };
    const identity = { clientInstanceId: "outbox-test", windowId: "outbox-win" };
    const targetOf = (p: typeof a): HostChatTarget => ({
      client: "ccgui", ...identity, ...p, nativeSessionId: p.sessionId, guiSessionId: p.sessionId,
    });
    const metas = [a, b].map((p) => ({ ...p, title: p.sessionId, model: "fixture-model", promptCache: null }) as SessionMeta);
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
        usage: m.engine === "agy"
          ? { context_usage_kind: "current_context", context_usage: { input_tokens: 100 } }
          : { input_tokens: 100 },
      };
    }
    state.selectSession = vi.fn(async () => {});

    const sessions = new Map<string, HostChatSession>([
      [a.sessionId, { ...targetOf(a), status: "busy" }],
      [b.sessionId, { ...targetOf(b), status: "busy" }],
    ]);
    const subscribers = new Set<() => void>();
    let receive: (events: EngineEventPayload[]) => void = () => {};
    const host: HostChatFacade = {
      identity,
      current: () => sessions.get(a.sessionId)!,
      model: () => "fixture-model",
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
    const data = new Map<string, unknown>();
    const checkpoint = createRuntimeCheckpointCoordinator();
    checkpoint.initialize(undefined, { requiredParticipants: [] });
    const bridge = createHostChatBridge(
      "peer-outbox-hook-test",
      { get: async (_id, k) => data.get(k) ?? null, set: async (_id, k, v) => { data.set(k, structuredClone(v)); }, delete: async () => {} },
      { host: async () => host, listen: async (cb) => { receive = cb; return () => {}; }, checkpoint },
    );
    disposers.push(bridge.dispose);

    const peerReply = {
      register: vi.fn(async () => {}),
      commit: vi.fn(async () => {}),
      consumeSync: vi.fn(async () => true),
    };
    const handler = createCrossSessionHandler({
      bridge,
      store: { getState: () => state },
      peerReply,
      catalog: async () => ({ sessions: metas, archived: [], workspaces: [a, b].map(({ workspacePath }) => ({ path: workspacePath }) as Workspace) }),
    });

    // B is busy -> send_message returns queued + next=end_turn_for_wakeup.
    const sent = await handler({
      requestId: "r1",
      sender: { ...a, runId: "run-a" },
      method: "send_message",
      arguments: { request_id: "handoff-1", session_id: b.sessionId, message: "请确认交接接口", wait_seconds: 0 },
    } as CrossSessionRequest) as any;
    expect(sent.status).toBe("queued");
    expect(sent.next).toBe("end_turn_for_wakeup");
    expect(peerReply.register).toHaveBeenCalledTimes(1);
    expect(peerReply.consumeSync).not.toHaveBeenCalled();

    // B becomes idle, runs, and finishes -> peerReply.commit persists the immutable reply.
    sessions.set(b.sessionId, { ...targetOf(b), status: "idle" });
    subscribers.forEach((cb) => cb());
    await vi.waitFor(() => expect(host.send).toHaveBeenCalledTimes(1));
    receive([
      { runId: sent.runId, engine: b.engine, sessionId: b.sessionId, kind: "delta", seq: 1, data: "这是完整交接方案" },
      { runId: sent.runId, engine: b.engine, sessionId: b.sessionId, kind: "done", seq: 2, data: {} },
    ]);
    await vi.waitFor(() => expect(peerReply.commit).toHaveBeenCalledWith(expect.objectContaining({
      id: sent.message_id,
      requestId: "handoff-1",
      outcome: "completed",
      replyText: "这是完整交接方案",
    })));

    // If A synchronously reads the completed status via get_message_status, consumeSync fires to avoid duplicate wakeup.
    const status = await handler({
      requestId: "r2",
      sender: { ...a, runId: "run-a" },
      method: "get_message_status",
      arguments: { request_id: "handoff-1", wait_seconds: 0 },
    } as CrossSessionRequest) as any;
    expect(status.receipt.status).toBe("completed");
    expect(status.receipt.next).toBeUndefined();
    expect(peerReply.consumeSync).toHaveBeenCalledWith(sent.message_id);
  });
});
