import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ipc } from "@/lib/ipc";
import { useChatStore } from "./store";
import { handleEngineEvents, settledRuns, startThroughput, type ChatEngineEvent, type EngineEventDeps } from "./store/engine-events";
import { bufferStreamPart, drainPending, EMPTY_SESSION, runRouting } from "./store/stream";
import { sessionKey } from "./store/persistence";
import { createSessionActions } from "./store/sessions";
import { averageTps, beginThroughput, type ThroughputSample } from "./throughput";
import { buildTurnSummary } from "./turn-summary";
import { parseUsage } from "./usage";

vi.mock("@/lib/ipc", () => ({ ipc: {
  rescanSessions: vi.fn(async () => {}), usageRecord: vi.fn(async () => {}), listPlanReviews: vi.fn(async () => []),
  sendMessage: vi.fn(async (args: { runId: string }) => ({ runId: args.runId, sessionId: null })),
  sendFollowUp: vi.fn(async () => true), interruptTurn: vi.fn(async () => true), interruptSession: vi.fn(async () => true),
  rememberSessionModel: vi.fn(async () => {}), loadSessionPage: vi.fn(async () => ({ messages: [], nextBefore: null, subagentHistory: [] })),
} }));
vi.mock("@/lib/events", () => ({ listenEngineEvents: vi.fn(async () => () => {}), listenSessionsChanged: vi.fn(async () => () => {}), listenComputerUseEscape: vi.fn(async () => () => {}) }));

const tab = { engine: "claude", sessionId: "tps-session", workspacePath: "/tmp/tps" };
const key = sessionKey(tab.engine, tab.sessionId, tab.workspacePath);
const sample: ThroughputSample = { version: 1, source: "claude", status: "running", outputTokens: 100, elapsedMs: 10_000, generation: null, generationReason: "reasoning" };
let run = ""; let runNumber = 0;
const event = (kind: ChatEngineEvent["kind"], seq: number, data: unknown, runId = run): ChatEngineEvent => ({ ...tab, runId, seq, kind, data });
const deps = (): EngineEventDeps => ({ set: useChatStore.setState, get: useChatStore.getState, drainQueue: vi.fn(), upsertSessionMeta: vi.fn(), markUnseenIfBackground: vi.fn() });
const emit = (...events: ChatEngineEvent[]) => handleEngineEvents(events, deps());
const session = () => useChatStore.getState().bySession[key];
const patch = (data: Partial<ReturnType<typeof session>>) => useChatStore.setState(s => ({ bySession: { ...s.bySession, [key]: { ...s.bySession[key], ...data } } }));
beforeEach(() => {
  run = `tps-run-${++runNumber}`;
  localStorage.clear(); vi.clearAllMocks(); runRouting.clear(); settledRuns.clear();
  runRouting.set(run, key);
  useChatStore.setState({ initialized: true, active: tab, activeEngine: "claude", openTabs: [tab], models: {}, efforts: {}, providers: {}, sessions: [], archivedSessionKeys: {},
    engines: [{ id: "claude", available: true, enabled: true, permissions: ["auto"] } as never], permission: "auto",
    streamingByKey: { [key]: true }, retryingByKey: {}, bySession: { [key]: { ...EMPTY_SESSION, streaming: true, nativeTaskRunId: run,
      nativeActivity: "running", throughput: beginThroughput(run), messages: [{ role: "user", text: "hello", seq: 1, ts: null }] } } });
});
afterEach(() => { drainPending(key); });

describe("first-text timing", () => {
  it("measures the first non-blank text from send and stamps the final assistant row", async () => {
    patch({ streaming: false, messages: [] });
    const clock = vi.spyOn(Date, "now");
    try {
      clock.mockReturnValue(10_000);
      await useChatStore.getState().send("prompt", [], { requestedRunId: run }, tab);
      clock.mockReturnValue(10_250);
      emit(event("thinking", 1, "model reasoning"), event("delta", 2, " \n"),
        event("message", 3, { role: "tool", text: "tool output" }),
        event("message", 4, { role: "assistant", text: "", images: ["image.png"] }));
      expect(session().firstTextTiming).toEqual({ runId: run });
      clock.mockReturnValue(11_500);
      emit(event("delta", 5, "答"));
      clock.mockReturnValue(12_000);
      emit(event("delta", 6, "案"), event("message", 7, { role: "assistant", text: "最终回复" }),
        event("done", 8, { usage: null }));
      expect(session().messages.at(-1)).toMatchObject({ text: "最终回复", firstTextMs: 1_500, durationMs: 2_000 });
      expect(session().firstTextTiming).toBeUndefined();
    } finally {
      clock.mockRestore();
    }
  });

  it("leaves observed turns without a locally measured send time unmarked", () => {
    patch({ turnStartedAt: Date.now() - 1_000 });
    emit(event("delta", 1, "observed reply"), event("done", 2, { usage: null }));
    expect(session().messages.at(-1)).toMatchObject({ text: "observed reply" });
    expect(session().messages.at(-1)).not.toHaveProperty("firstTextMs");
  });

  it("starts fresh for a same-process follow-up and accepts full assistant messages", async () => {
    patch({ turnStartedAt: 10_000, firstTextTiming: { runId: run }, liveLaunch: { model: null, effort: null, provider: null, permission: "auto" } });
    const clock = vi.spyOn(Date, "now");
    try {
      clock.mockReturnValue(11_000);
      emit(event("delta", 1, "first response"), event("turn_complete", 2, { usage: null }), event("activity", 3, { state: "waiting" }));
      clock.mockReturnValue(40_000);
      await useChatStore.getState().sendWhileBusy("follow-up", [], undefined, tab);
      expect(ipc.sendFollowUp).toHaveBeenCalledOnce();
      clock.mockReturnValue(40_300);
      emit(event("message", 4, { role: "assistant", text: "second response" }), event("turn_complete", 5, { usage: null, interrupted: true }));
      expect(session().messages.filter(row => row.role === "assistant").map(row => row.firstTextMs)).toEqual([1_000, 300]);
      expect(session().firstTextTiming).toBeUndefined();
    } finally {
      clock.mockRestore();
    }
  });
});

describe("throughput sidecar lifecycle", () => {
  it("accepts AGY measurements only for their own engine and run", () => {
    const agy = { ...tab, engine: "agy" };
    const agyKey = sessionKey(agy.engine, agy.sessionId, agy.workspacePath);
    useChatStore.setState({ active: agy, openTabs: [agy], activeEngine: "agy", bySession: { [agyKey]: { ...EMPTY_SESSION, streaming: true, throughput: beginThroughput(run) } } });
    runRouting.set(run, agyKey);
    const reported = (seq: number, data: unknown): ChatEngineEvent => ({ ...agy, runId: run, seq, kind: "throughput", data });
    emit(reported(2, sample));
    expect(useChatStore.getState().bySession[agyKey].throughput?.sample).toBeNull();
    emit(reported(3, { ...sample, source: "agy", status: "complete", generationReason: "unsupported" }));
    expect(averageTps(useChatStore.getState().bySession[agyKey].throughput?.sample)).toBe(10);
    emit({ ...agy, runId: run, seq: 4, kind: "done", data: { usage: null } });
    const settled = useChatStore.getState().bySession[agyKey].throughput;
    emit(reported(5, { ...sample, source: "agy", status: "running" }));
    expect(useChatStore.getState().bySession[agyKey].throughput).toBe(settled);
    drainPending(agyKey);
  });
  it("changes only the sidecar, leaving text buffers, tools, routing and streaming untouched", () => {
    const tasks = [{ id: "tool", kind: "local_bash", description: "tool", status: "running" as const }];
    patch({ nativeTasks: tasks });
    bufferStreamPart(key, "delta", "unflushed正文🙂", null);
    const before = session(); const flags = useChatStore.getState().streamingByKey;
    emit(event("throughput", 2, sample));
    expect(session().messages).toBe(before.messages);
    expect(session().nativeTasks).toBe(tasks);
    expect(session().nativeTaskRunId).toBe(run);
    expect(session().streaming).toBe(true);
    expect(useChatStore.getState().streamingByKey).toBe(flags);
    expect(runRouting.get(run)).toBe(key);
    expect(drainPending(key)?.parts).toEqual([{ kind: "delta", text: "unflushed正文🙂" }]);
    expect(averageTps(session().throughput?.sample)).toBe(10);
  });
  it("keeps completion and drops all reports after its terminal sequence", () => {
    emit(event("throughput", 2, { ...sample, status: "complete" }), event("done", 3, { usage: null }));
    const final = session().throughput;
    expect(final).toMatchObject({ seq: 3, ended: true, sample: { status: "complete" } });
    emit(event("throughput", 4, { ...sample, outputTokens: 999 }), event("throughput", 2, sample));
    expect(session().throughput).toBe(final);
    expect(session().streaming).toBe(false);
    expect(runRouting.has(run)).toBe(false);
  });
  it.each(["error", "turn_complete"] as const)("marks %s interruption as partial without manufacturing a full rate", kind => {
    emit(event("throughput", 2, sample));
    emit(event(kind, 3, kind === "error" ? "failure" : { usage: null, interrupted: true }));
    expect(session().throughput?.sample?.status).toBe("partial");
    expect(averageTps(session().throughput?.sample)).toBeNull();
    emit(event("throughput", 4, { ...sample, status: "complete" }));
    expect(session().throughput?.sample?.status).toBe("partial");
  });
  it("ignores old-run reports and old completion after a different observed run starts", () => {
    emit(event("throughput", 2, { ...sample, status: "complete" }), event("done", 3, { usage: null }));
    emit(event("thinking", 4, "next", "new-run"));
    expect(session().throughput).toMatchObject({ runId: "new-run", sample: null });
    emit(event("throughput", 5, sample, "new-run"));
    const current = session().throughput;
    emit(event("throughput", 6, { ...sample, status: "complete" }), event("done", 7, { usage: null }));
    expect(session().throughput).toBe(current);
    expect(session().streaming).toBe(true);
  });
  it("starts no run from unsupported, malformed or historical sidecar events", () => {
    runRouting.clear(); patch({ streaming: false, throughput: null, nativeTaskRunId: undefined, usage: { output_tokens: 100 } });
    const before = session();
    emit(event("throughput", 2, sample), event("throughput", 3, { ...sample, source: "pi" }));
    expect(session()).toBe(before);
    expect(session().streaming).toBe(false);
    expect(session().throughput).toBeNull();
  });
  it("preserves a same-run early native sample when the pending session migrates", () => {
    const pending = { ...tab, sessionId: null };
    const pendingKey = sessionKey(tab.engine, null, tab.workspacePath);
    useChatStore.setState(s => ({ active: pending, openTabs: [pending], bySession: { ...s.bySession,
      [pendingKey]: { ...EMPTY_SESSION, streaming: true, throughput: beginThroughput(run) },
      [key]: { ...s.bySession[key], throughput: { runId: run, seq: 4, ended: false, sample } } } }));
    runRouting.set(run, pendingKey);
    emit(event("session", 5, tab.sessionId));
    expect(useChatStore.getState().bySession[pendingKey]).toBeUndefined();
    expect(session().throughput).toMatchObject({ runId: run, seq: 4, sample });
  });
  it("resets the metric for a native same-process continuation and rejects preceding sequences", () => {
    emit(event("throughput", 2, { ...sample, status: "complete" }), event("turn_complete", 3, { usage: null }));
    expect(session().throughput?.ended).toBe(true);
    emit(event("delta", 4, "next reply"));
    expect(session().throughput).toMatchObject({ runId: run, seq: 4, sample: null, ended: false });
    emit(event("throughput", 2, { ...sample, status: "complete" }));
    expect(session().throughput?.sample).toBeNull();
    emit(event("throughput", 5, sample));
    expect(averageTps(session().throughput?.sample)).toBe(10);
  });
  it("clears on local new send, and seals partial when Stop does not receive final telemetry", async () => {
    patch({ streaming: false, throughput: { ...beginThroughput("old"), sample: { ...sample, status: "complete" }, ended: true } });
    await useChatStore.getState().send("next", [], { requestedRunId: run }, tab);
    expect(session().throughput).toMatchObject({ runId: run, sample: null, ended: false });
    emit(event("throughput", 2, sample));
    await useChatStore.getState().interrupt(tab);
    // Native reply-only Stop remains pending until its acknowledgement.
    emit(event("turn_complete", 3, { usage: null, interrupted: true }));
    expect(session().throughput?.sample?.status).toBe("partial");
  });
  it("accepts only Codex App Server measurements for Codex and seals a locally killed run immediately", async () => {
    const codex = { ...tab, engine: "codex" };
    const codexKey = sessionKey(codex.engine, codex.sessionId, codex.workspacePath);
    useChatStore.setState({ active: codex, openTabs: [codex], activeEngine: "codex", bySession: { [codexKey]: { ...EMPTY_SESSION, streaming: true, throughput: beginThroughput(run) } } });
    runRouting.set(run, codexKey);
    const reported = (seq: number, data: unknown): ChatEngineEvent => ({ ...codex, runId: run, seq, kind: "throughput", data });
    emit(reported(2, sample));
    expect(useChatStore.getState().bySession[codexKey].throughput?.sample).toBeNull();
    emit(reported(3, { ...sample, source: "codex_app_server" }));
    expect(averageTps(useChatStore.getState().bySession[codexKey].throughput?.sample)).toBe(10);
    await useChatStore.getState().interrupt(codex);
    const stopped = useChatStore.getState().bySession[codexKey];
    expect(stopped.streaming).toBe(false);
    expect(stopped.throughput?.sample?.status).toBe("partial");
    expect(runRouting.has(run)).toBe(false);
    emit(reported(4, { ...sample, source: "codex_app_server", status: "complete" }));
    expect(useChatStore.getState().bySession[codexKey].throughput).toBe(stopped.throughput);
    drainPending(codexKey);
  });
  it("clears on a follow-up delivered into the same run and rolls back a failed delivery", async () => {
    patch({ liveLaunch: { model: null, effort: null, provider: null, permission: "auto" } });
    emit(event("throughput", 2, { ...sample, status: "complete" }), event("turn_complete", 3, { usage: null }), event("activity", 4, { state: "waiting" }));
    await useChatStore.getState().sendWhileBusy("follow-up", [], undefined, tab);
    expect(ipc.sendFollowUp).toHaveBeenCalledOnce();
    expect(session().throughput).toMatchObject({ runId: run, seq: 4, sample: null, ended: false });
    emit(event("throughput", 2, sample)); expect(session().throughput?.sample).toBeNull();
    emit(event("delta", 5, "reply"), event("throughput", 6, { ...sample, status: "complete" }), event("turn_complete", 7, { usage: null }), event("activity", 8, { state: "waiting" }));
    const complete = session().throughput;
    vi.mocked(ipc.sendFollowUp).mockRejectedValueOnce(new Error("pipe closed"));
    await useChatStore.getState().sendWhileBusy("failed follow-up", [], undefined, tab);
    expect(session().throughput).toBe(complete);
  });
  it("history reads restore usage without inferring throughput or overwriting a new sample", async () => {
    runRouting.clear(); patch({ messages: [], streaming: false, throughput: null, nativeTaskRunId: undefined });
    const page = { messages: [{ role: "assistant", text: "history", seq: 1, ts: null, usage: { output_tokens: 100 }, durationMs: 1000 }], nextBefore: null, subagentHistory: [] };
    const load = vi.fn(async () => page);
    const actions = createSessionActions({ set: useChatStore.setState, get: useChatStore.getState, subscribe: useChatStore.subscribe,
      loadHistoryPage: load, eventTeardowns: [], activateTab: vi.fn(), removeTab: vi.fn(), forgetClosedTab: vi.fn(), drainQueue: vi.fn(), markUnseenIfBackground: vi.fn() });
    await actions.selectSession(tab.engine, tab.sessionId, tab.workspacePath, { background: true });
    expect(session().usage).toEqual({ output_tokens: 100 });
    expect(session().throughput).toBeNull();
    // A same-session cold reload owns a read in flight; a new sidecar sample
    // must survive its eventual history-page patch.
    patch({ messages: [] });
    const otherActions = createSessionActions({ set: useChatStore.setState, get: useChatStore.getState, subscribe: useChatStore.subscribe,
      loadHistoryPage: async () => { patch({ throughput: { ...startThroughput(run), sample } }); return page; },
      eventTeardowns: [], activateTab: vi.fn(), removeTab: vi.fn(), forgetClosedTab: vi.fn(), drainQueue: vi.fn(), markUnseenIfBackground: vi.fn() });
    await otherActions.selectSession(tab.engine, tab.sessionId, tab.workspacePath, { background: true });
    expect(session().throughput?.sample).toBe(sample);
    expect(session().streaming).toBe(false);
  });

  it("stamps verified Codex whole-turn throughput onto the settled assistant row while keeping session occupancy on last request", () => {
    // 【Codex页脚与状态栏一致性回归】last output 90、本轮 output 6000 / 300000ms => 页脚整轮效率 20，会话 occupancy 仍为 last 请求。
    const codex = { ...tab, engine: "codex" };
    const codexKey = sessionKey(codex.engine, codex.sessionId, codex.workspacePath);
    useChatStore.setState({
      active: codex,
      openTabs: [codex],
      activeEngine: "codex",
      bySession: {
        [codexKey]: {
          ...EMPTY_SESSION,
          streaming: true,
          turnStartedAt: Date.now() - 300_000,
          throughput: beginThroughput(run),
          messages: [{ role: "user", text: "refactor", seq: 1, ts: null }],
        },
      },
    });
    runRouting.set(run, codexKey);
    const codexEv = (kind: ChatEngineEvent["kind"], seq: number, data: unknown, runId = run): ChatEngineEvent => ({
      ...codex,
      runId,
      seq,
      kind,
      data,
    });
    emit(
      codexEv("delta", 2, "已完成多步工具调用"),
      codexEv("throughput", 3, {
        version: 1,
        source: "codex_app_server",
        status: "complete",
        outputTokens: 6_000,
        elapsedMs: 300_000,
        generation: null,
        generationReason: "unavailable_timing",
        turnReason: null,
      }),
      codexEv("done", 4, {
        usage: {
          usage_scope: "last_request",
          input_tokens: 45_000,
          cached_input_tokens: 36_000,
          output_tokens: 90,
          total_tokens: 45_090,
          model_context_window: 258_400,
        },
      }),
    );
    const settled = useChatStore.getState().bySession[codexKey];
    const assistant = settled.messages.findLast((m) => m.role === "assistant")!;
    // 会话级 occupancy 保持为 last 请求，不含 turn_throughput
    expect(parseUsage(settled.usage)).toMatchObject({ input: 9_000, cacheRead: 36_000, output: 90, total: 45_090 });
    expect((settled.usage as Record<string, unknown>).turn_throughput).toBeUndefined();
    // 回答页脚从可信终态样本读取整轮输出和速度，输入和缓存仍属于末次请求。
    const summary = buildTurnSummary(assistant, 5);
    expect(summary).toMatchObject({
      input: 45_000,
      output: 6_000,
      usageComplete: false,
      cacheHitPercent: 80,
      cacheHitScope: "last_request",
      tools: 5,
      outputTps: 20,
    });
    expect(averageTps(settled.throughput?.sample)).toBe(20);
  });

  it("does not leak previous Codex turn throughput into a subsequent turn, follow-up, missing-baseline turn, or interrupted turn", () => {
    // 【Codex多回合与异常边界回归】第一轮有可信样本（20 tok/s），第二轮缺基线或仅 running 结束时不得复用第一轮样本。
    const codex = { ...tab, engine: "codex" };
    const codexKey = sessionKey(codex.engine, codex.sessionId, codex.workspacePath);
    useChatStore.setState({
      active: codex,
      openTabs: [codex],
      activeEngine: "codex",
      bySession: {
        [codexKey]: {
          ...EMPTY_SESSION,
          streaming: true,
          turnStartedAt: Date.now() - 300_000,
          throughput: beginThroughput("run-1"),
          messages: [{ role: "user", text: "turn 1", seq: 1, ts: null }],
        },
      },
    });
    runRouting.set("run-1", codexKey);
    const codexEv = (runId: string, kind: ChatEngineEvent["kind"], seq: number, data: unknown): ChatEngineEvent => ({
      ...codex,
      runId,
      seq,
      kind,
      data,
    });
    emit(
      codexEv("run-1", "delta", 1, "first reply"),
      codexEv("run-1", "throughput", 2, {
        version: 1,
        source: "codex_app_server",
        status: "complete",
        outputTokens: 6_000,
        elapsedMs: 300_000,
        generation: null,
        generationReason: "unavailable_timing",
        turnReason: null,
      }),
      codexEv("run-1", "done", 3, {
        usage: { input_tokens: 10_000, output_tokens: 90, total_tokens: 10_090 },
      }),
    );
    // 迟到的重复 done 或 throughput 不能覆盖已结算的第一轮
    emit(
      codexEv("run-1", "throughput", 4, {
        version: 1,
        source: "codex_app_server",
        status: "complete",
        outputTokens: 99_000,
        elapsedMs: 1_000,
        generation: null,
        generationReason: "unavailable_timing",
        turnReason: null,
      }),
      codexEv("run-1", "done", 5, { usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2 } }),
    );
    const afterTurn1 = useChatStore.getState().bySession[codexKey];
    const firstReply = afterTurn1.messages.find((m) => m.role === "assistant")!;
    expect(buildTurnSummary(firstReply)?.outputTps).toBe(20);

    // 第二轮恢复会话缺少 baseline：不应串用第一轮 sample，也不应回落到 90 / 300s = 0.3
    useChatStore.setState((s) => ({
      bySession: {
        ...s.bySession,
        [codexKey]: {
          ...s.bySession[codexKey],
          streaming: true,
          turnStartedAt: Date.now() - 300_000,
          messages: [...s.bySession[codexKey].messages, { role: "user", text: "turn 2", seq: 10, ts: null }],
        },
      },
    }));
    runRouting.set("run-2", codexKey);
    emit(
      codexEv("run-2", "delta", 1, "second reply"),
      codexEv("run-2", "throughput", 2, {
        version: 1,
        source: "codex_app_server",
        status: "complete",
        outputTokens: null,
        elapsedMs: 300_000,
        generation: null,
        generationReason: "unavailable_timing",
        turnReason: "missing_baseline",
      }),
      codexEv("run-2", "done", 3, {
        usage: { input_tokens: 12_000, output_tokens: 90, total_tokens: 12_090 },
      }),
    );
    const afterTurn2 = useChatStore.getState().bySession[codexKey];
    const replies = afterTurn2.messages.filter((m) => m.role === "assistant");
    expect(replies).toHaveLength(2);
    expect(buildTurnSummary(replies[0])?.outputTps).toBe(20);
    expect(buildTurnSummary(replies[1])).toMatchObject({
      input: 12_000,
      output: 90,
      usageComplete: false,
      cacheHitPercent: null,
      outputTps: null,
    });
  });

  it.each([
    ["grok", { usage_scope: "last_request", inputTokens: 100, outputTokens: 12,
      cached_input_tokens: 80, totalTokens: 113 }, 100, 80, "last_request"],
    ["omp", { inputTokens: 10, outputTokens: 12, cacheRead: 80, cacheWrite: 10, totalTokens: 112 }, 100, 80, "turn"],
    ["opencode", { input: 10, output: 12, cache: { read: 80, write: 10 } }, 100, 80, "turn"],
    ["omp", { outputTokens: 12, cacheRead: 80, totalTokens: 112 }, 80, null, null],
    ["omp", { inputTokens: 100, outputTokens: 12, cacheRead: 0, totalTokens: 112 }, 100, 0, "turn"],
    ["omp", { inputTokens: 100, outputTokens: 12, totalTokens: 112 }, 100, null, null],
  ])("preserves %s cache evidence through Usage and Done", (engine, usage, input, percent, scope) => {
    const channel = { ...tab, engine };
    const channelKey = sessionKey(engine, channel.sessionId, channel.workspacePath);
    useChatStore.setState({ active: channel, openTabs: [channel], activeEngine: engine,
      bySession: { [channelKey]: { ...session() } } });
    runRouting.set(run, channelKey);
    emit(
      { ...event("delta", 2, "cached reply"), engine },
      { ...event("usage", 3, usage), engine },
      { ...event("done", 4, { usage }), engine },
    );
    const reply = useChatStore.getState().bySession[channelKey].messages.findLast(m => m.role === "assistant")!;
    expect(buildTurnSummary(reply, 0, engine)).toMatchObject({ input, output: 12,
      cacheHitPercent: percent, cacheHitScope: scope });
    if (engine === "omp" && !("cacheRead" in usage)) {
      expect(reply.usage).toMatchObject({ cache_counts_complete: false });
      expect(reply.usage).not.toHaveProperty("cache_read_input_tokens");
    }
    drainPending(channelKey);
  });

  it("retains valid input and output while propagating an invalid cache count across reports and restore", () => {
    const channel = { ...tab, engine: "opencode" };
    const channelKey = sessionKey(channel.engine, channel.sessionId, channel.workspacePath);
    const first = { input: 20, output: 5, cache: { read: 80 } };
    const last = { input: 100, output: 12, cache: { read: Number.NaN } };
    useChatStore.setState({ active: channel, openTabs: [channel], activeEngine: channel.engine,
      bySession: { [channelKey]: { ...session() } } });
    runRouting.set(run, channelKey);
    emit(
      { ...event("delta", 2, "cached reply"), engine: channel.engine },
      { ...event("usage", 3, first), engine: channel.engine },
      { ...event("usage", 4, last), engine: channel.engine },
      { ...event("done", 5, { usage: last }), engine: channel.engine },
    );
    const reply = useChatStore.getState().bySession[channelKey].messages.findLast(m => m.role === "assistant")!;
    const restored = JSON.parse(JSON.stringify(reply));
    expect(restored.usage).toMatchObject({ input_tokens: 120, output_tokens: 17,
      cache_read_input_tokens: 80, cache_counts_complete: false });
    expect(buildTurnSummary(restored, 0, channel.engine)).toMatchObject({ input: 200, output: 17,
      cacheHitPercent: null, cacheHitScope: null });
    drainPending(channelKey);
  });

  it("stamps Cursor active-time breakdown onto TurnSummaryBar and suppresses Claude subagent_mixed fallback", () => {
    const cursor = { ...tab, engine: "cursor" };
    const cursorKey = sessionKey(cursor.engine, cursor.sessionId, cursor.workspacePath);
    useChatStore.setState({
      active: cursor,
      openTabs: [cursor],
      activeEngine: "cursor",
      bySession: {
        [cursorKey]: {
          ...EMPTY_SESSION,
          streaming: true,
          turnStartedAt: Date.now() - 25_000,
          throughput: beginThroughput(run),
          messages: [{ role: "user", text: "audit", seq: 1, ts: null }],
        },
      },
    });
    runRouting.set(run, cursorKey);
    const cursorEv = (kind: ChatEngineEvent["kind"], seq: number, data: unknown): ChatEngineEvent => ({
      ...cursor,
      runId: run,
      seq,
      kind,
      data,
    });
    emit(
      cursorEv("delta", 2, "Cursor active-time reply"),
      cursorEv("throughput", 3, {
        version: 1,
        source: "cursor",
        status: "complete",
        outputTokens: 200,
        elapsedMs: 4_000,
        generation: null,
        generationReason: "unsupported",
        turnReason: null,
        breakdown: { modelMs: 4_000, toolMs: 3_300, waitMs: 0, startupMs: 17_700, wallMs: 25_000 },
      }),
      cursorEv("done", 4, {
        usage: { usage_scope: "turn", input_tokens: 800, cache_read_input_tokens: 200, output_tokens: 200 },
      }),
    );
    const settledCursor = useChatStore.getState().bySession[cursorKey];
    const cursorReply = settledCursor.messages.findLast((m) => m.role === "assistant")!;
    expect(buildTurnSummary(cursorReply, 1)).toMatchObject({
      input: 1_000,
      output: 200,
      outputTps: 50,
      speedBasis: "model",
      breakdown: { modelMs: 4_000, toolMs: 3_300, waitMs: 0, startupMs: 17_700, wallMs: 25_000 },
    });
    expect((settledCursor.usage as Record<string, unknown>).turn_throughput).toBeUndefined();
    drainPending(cursorKey);

    // Claude subagent_mixed exclusion prevents falling back to output_tokens / durationMs
    const subRun = run + "-sub";
    useChatStore.setState({
      active: tab,
      openTabs: [tab],
      activeEngine: "claude",
      bySession: {
        [key]: {
          ...EMPTY_SESSION,
          streaming: true,
          turnStartedAt: Date.now() - 10_000,
          throughput: beginThroughput(subRun),
          messages: [{ role: "user", text: "delegate", seq: 1, ts: null }],
        },
      },
    });
    runRouting.set(subRun, key);
    emit(
      event("delta", 2, "Subagent reply", subRun),
      event("throughput", 3, {
        version: 1,
        source: "claude",
        status: "complete",
        outputTokens: null,
        elapsedMs: 2_000,
        generation: null,
        generationReason: "tools",
        turnReason: "subagent_mixed",
      }, subRun),
      event("done", 4, {
        usage: { input_tokens: 1_000, output_tokens: 5_000 },
      }, subRun),
    );
    const claudeReply = session().messages.findLast((m) => m.role === "assistant")!;
    expect(buildTurnSummary(claudeReply)).toMatchObject({
      input: 1_000,
      output: 5_000,
      usageComplete: true,
      outputTps: null,
      speedBasis: null,
    });
    expect((session().usage as Record<string, unknown>).turn_throughput_reason).toBeUndefined();
  });
});
