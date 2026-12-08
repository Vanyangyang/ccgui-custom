import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ipc } from "@/lib/ipc";
import { handleSideRunEvent, migrateSidechatSessionKey, useSidechatStore } from "./store";

vi.mock("@/lib/ipc", () => ({ ipc: {
  sendSideMessage: vi.fn(), interruptSession: vi.fn(), cleanupSideSession: vi.fn(), promoteSideSession: vi.fn(),
} }));

const args = { sessionKey: "claude:parent", engine: "claude", workspacePath: "G:/workspace", parentSessionId: "parent", parentMessages: [] };
const state = () => useSidechatStore.getState();
function event(runId: string, seq: number, kind: string, data: unknown) {
  handleSideRunEvent({ runId, seq, kind, data, engine: "claude", sessionId: null });
}
beforeEach(() => {
  vi.resetAllMocks();
  useSidechatStore.setState({ btwBySession: {}, sidechatBySession: {} });
  vi.mocked(ipc.sendSideMessage).mockResolvedValue({ runId: "unused", sessionId: "side" });
  vi.mocked(ipc.interruptSession).mockResolvedValue(true);
  vi.mocked(ipc.cleanupSideSession).mockResolvedValue(undefined);
  vi.mocked(ipc.promoteSideSession).mockResolvedValue(undefined);
});
afterEach(() => vi.restoreAllMocks());

describe("controlled host discussions", () => {
  it("dispatches AGY as a controlled read-only discussion with its exact model and provider", async () => {
    const runId = "sidechat-controlled-agy";
    await state().sendSidechatMessage({ ...args, engine: "agy", sessionKey: "host-agy", parentSessionId: null,
      strictBusy: true, requestedRunId: runId, prompt: "inspect only", model: "gemini-4-argon-high", providerId: "agy-channel" });
    expect(ipc.sendSideMessage).toHaveBeenCalledWith(expect.objectContaining({ engine: "agy", model: "gemini-4-argon-high",
      providerId: "agy-channel", effort: null, permission: null, parentSessionId: null, runId }));
    expect(state().sidechatBySession["host-agy"].mode).toBe("read-only");
    handleSideRunEvent({ runId, seq: 100, kind: "done", data: { sessionId: "side" }, engine: "agy", sessionId: null });
    expect(state().sidechatBySession["host-agy"].streaming).toBe(false);
  });
  it("keeps a controlled uncertain delivery routed until its exact native terminal event", async () => {
    const runId = "sidechat-controlled-uncertain";
    vi.mocked(ipc.sendSideMessage).mockRejectedValueOnce({ outcomeUnknown: true, code: "request-uncertain" });
    await expect(state().sendSidechatMessage({ ...args, sessionKey: "host-uncertain", parentSessionId: null, strictBusy: true, requestedRunId: runId, prompt: "keep this" })).rejects.toMatchObject({ outcomeUnknown: true });
    expect(state().sidechatBySession["host-uncertain"]).toMatchObject({ streaming: true, runId });
    event(runId, 100, "delta", "late native reply");
    expect(state().sidechatBySession["host-uncertain"].messages.at(-1)?.text).toBe("late native reply");
    event(runId, 101, "done", { sessionId: "side" });
    expect(state().sidechatBySession["host-uncertain"].streaming).toBe(false);
    expect(ipc.sendSideMessage).toHaveBeenCalledTimes(1);
  });
  it("uses the requested run id and never interrupts a busy branch", async () => {
    const controlled = { ...args, sessionKey: "host-discussion", parentSessionId: null, strictBusy: true };
    await state().sendSidechatMessage({ ...controlled, prompt: "first", requestedRunId: "sidechat-controlled-first" });
    expect(ipc.sendSideMessage).toHaveBeenCalledWith(expect.objectContaining({ runId: "sidechat-controlled-first", parentSessionId: null, permission: null, ephemeral: false }));
    await expect(state().sendSidechatMessage({ ...controlled, prompt: "second", requestedRunId: "sidechat-controlled-second" })).rejects.toThrow("busy");
    expect(ipc.interruptSession).not.toHaveBeenCalled();
    expect(ipc.sendSideMessage).toHaveBeenCalledTimes(1);
    event("sidechat-controlled-first", 100, "done", { sessionId: "side" });
  });
  it("rejects execute, unsupported engines and mismatched owner before invoking", async () => {
    await expect(state().sendSidechatMessage({ ...args, prompt: "bad", strictBusy: true })).rejects.toThrow("identity");
    await expect(state().sendSidechatMessage({ ...args, parentSessionId: null, engine: "cursor", prompt: "bad", strictBusy: true })).rejects.toThrow("identity");
    expect(ipc.sendSideMessage).not.toHaveBeenCalled();
  });
});

describe("side run event progress", () => {
  it.each(["sidechat", "btw"] as const)("keeps %s alive across empty-usage response boundaries and approval waits", async (kind) => {
    const clock = vi.spyOn(Date, "now").mockReturnValue(100);
    if (kind === "btw") await state().askBtw({ ...args, question: "check" });
    else await state().sendSidechatMessage({ ...args, prompt: "check" });
    const current = () => kind === "btw" ? state().btwBySession[args.sessionKey] : state().sidechatBySession[args.sessionKey];
    const run = current().runId!;
    event(run, 1, "delta", "原文😀");
    const content = () => kind === "btw" ? state().btwBySession[args.sessionKey].answer : state().sidechatBySession[args.sessionKey].messages;
    const before = content();
    clock.mockReturnValue(200);
    event(run, 2, "turn_complete", { usage: null });
    expect(current()).toMatchObject({ streaming: true, runId: run, progress: { phase: "waiting", lastEventAt: 200 } });
    expect(content()).toBe(before);
    event(run, 3, "question", { requestId: "approval-1", input: { codexApproval: { kind: "command", canApprove: true, grantScope: "once", details: { command: "echo hello" } } } });
    expect(current().progress?.phase).toBe("waiting_user");
    clock.mockReturnValue(300);
    event(run, 4, "turn_complete", { usage: null });
    expect(current().progress).toEqual({ phase: "waiting_user", lastEventAt: 300 });
    event(run, 5, "question_settled", { requestId: "approval-1" });
    expect(current().progress?.phase).toBe("waiting");
    event(run, 6, "activity", { state: "waiting" });
    clock.mockReturnValue(400);
    event(run, 7, "turn_complete", { usage: null });
    expect(current().progress).toEqual({ phase: "waiting_task", lastEventAt: 400 });
    event(run, 8, "delta", "继续");
    expect(current()).toMatchObject({ streaming: true, runId: run, progress: { phase: "responding" } });
  });

  it.each(["sidechat", "btw"] as const)("tracks %s activity and ignores duplicate, other-run and terminal-late events", async (kind) => {
    const clock = vi.spyOn(Date, "now").mockReturnValue(100);
    if (kind === "btw") await state().askBtw({ ...args, question: "check" });
    else await state().sendSidechatMessage({ ...args, prompt: "check" });
    const current = () => kind === "btw" ? state().btwBySession[args.sessionKey] : state().sidechatBySession[args.sessionKey];
    const run = current().runId!;
    expect(current().progress).toEqual({ phase: "starting", lastEventAt: null });
    clock.mockReturnValue(200);
    event(run, 1, "session", "side");
    expect(current().progress).toEqual({ phase: "waiting", lastEventAt: 200 });
    clock.mockReturnValue(300);
    event(run, 2, "thinking", "思考😀");
    expect(current().progress).toEqual({ phase: "thinking", lastEventAt: 300 });
    clock.mockReturnValue(400);
    event(run, 1, "delta", "out of order");
    event(run, 2, "delta", "duplicate");
    event("sidechat-other", 99, "delta", "other");
    expect(current().progress?.lastEventAt).toBe(300);
    event(run, 3, "message", { role: "tool", text: "Read" });
    expect(current().progress).toEqual({ phase: "tool", toolName: "Read", lastEventAt: 400 });
    event(run, 4, "message", { role: "tool", text: "Read", patch: true, result: "ok" });
    expect(current().progress?.phase).toBe("waiting");
    event(run, 5, "retry", { attempt: 1, max: 2, message: "retrying" });
    expect(current().progress?.phase).toBe("retrying");
    event(run, 6, "warn", "busy");
    expect(current().progress?.detail).toBe("busy");
    event(run, 7, "compaction", { active: true });
    expect(current().progress?.phase).toBe("compacting");
    event(run, 8, "activity", { state: "waiting" });
    expect(current().progress?.phase).toBe("waiting_task");
    const notify = vi.fn();
    const unsubscribe = useSidechatStore.subscribe(notify);
    event(run, 9, "delta", "回答😀");
    expect(notify).toHaveBeenCalledTimes(1);
    unsubscribe();
    expect(current().progress?.phase).toBe("responding");
    clock.mockReturnValue(500);
    event(run, 10, "usage", { input_tokens: 12, output_tokens: 4 });
    expect(current().progress).toEqual({ phase: "responding", lastEventAt: 500 });
    event(run, 11, "done", {});
    const finished = current();
    clock.mockReturnValue(600);
    event(run, 12, "thinking", "late");
    expect(current()).toBe(finished);
    if (kind === "btw") await state().askBtw({ ...args, question: "again" });
    else await state().sendSidechatMessage({ ...args, prompt: "again" });
    expect(current().progress).toEqual({ phase: "starting", lastEventAt: null });
    expect(current().runId).not.toBe(run);
    event(run, 13, "warn", "old run");
    expect(current().progress).toEqual({ phase: "starting", lastEventAt: null });
  });

  it.each(["stop", "error"] as const)("does not refresh progress after %s and clears progress on reset", async (end) => {
    await state().sendSidechatMessage({ ...args, prompt: "check" });
    const run = state().sidechatBySession[args.sessionKey].runId!;
    event(run, 1, "delta", "answer");
    if (end === "stop") await state().stopSidechat(args.sessionKey);
    else event(run, 2, "error", "failed");
    const finished = state().sidechatBySession[args.sessionKey];
    event(run, 3, "activity", { state: "running" });
    expect(state().sidechatBySession[args.sessionKey]).toBe(finished);
    await state().resetSidechat(args.sessionKey);
    expect(state().sidechatBySession[args.sessionKey].progress).toBeUndefined();
  });
});

describe("Sidechat isolated lifecycle", () => {
  it("forks using native parent history and keeps its initial launch selection on follow-up", async () => {
    const initial = {
      model: "sonnet",
      effort: "high",
      providerId: "parent-channel",
      parentPermission: "bypass" as const,
      claudeUltracode: true,
      codexServiceTierOverride: "priority" as const,
    };
    await state().sendSidechatMessage({
      ...args,
      ...initial,
      parentMessages: [{ seq: 1, role: "user", text: "parent context", ts: null }],
      prompt: "inspect",
    });
    expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({
      ...initial, parentSessionId: "parent", sideSessionId: null, fallbackTranscript: null,
    }));
    event(state().sidechatBySession[args.sessionKey].runId!, 1, "done", { sessionId: "side" });

    await state().sendSidechatMessage({
      ...args,
      model: "opus",
      effort: "max",
      providerId: "changed-parent-channel",
      parentPermission: "plan",
      claudeUltracode: false,
      codexServiceTierOverride: "default",
      prompt: "continue",
    });
    expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({
      ...initial, sideSessionId: "side", fallbackTranscript: null,
    }));
  });

  it("forwards parent prefix parameters on /btw and omits fallback transcript when parent exists", async () => {
    await state().askBtw({
      ...args,
      parentMessages: [{ seq: 1, role: "user", text: "secret parent turn", ts: null }],
      question: "quick prefix check",
      model: "opus",
      effort: "high",
      providerId: "parent-channel",
      parentPermission: "bypass",
      claudeUltracode: true,
      codexServiceTierOverride: "priority",
    });
    expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({
      parentSessionId: "parent",
      ephemeral: true,
      fallbackTranscript: null,
      model: "opus",
      effort: "high",
      providerId: "parent-channel",
      parentPermission: "bypass",
      claudeUltracode: true,
      codexServiceTierOverride: "priority",
    }));
    expect(vi.mocked(ipc.sendSideMessage).mock.lastCall?.[0].permission ?? null).toBeNull();
  });

  it("defaults to read-only and never grants BTW the Sidechat execution mode", async () => {
    await state().sendSidechatMessage({ ...args, prompt: "inspect", parentPermission: "bypass" });
    expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({ permission: null }));
    event(state().sidechatBySession[args.sessionKey].runId!, 1, "done", {});
    state().setSidechatMode(args.sessionKey, "execute");
    await state().askBtw({ ...args, question: "quick question" });
    const sent = vi.mocked(ipc.sendSideMessage).mock.lastCall![0];
    expect(sent.ephemeral).toBe(true);
    expect(sent.permission ?? null).toBeNull();
  });

  it("inherits each new parent permission, preserves the branch, and can return to read-only", async () => {
    await state().openSidechat(args);
    state().setSidechatMode(args.sessionKey, "execute");
    for (const parentPermission of ["auto", "manual", "plan", "bypass"] as const) {
      await state().openSidechat({ ...args, initialQuestion: parentPermission, parentPermission });
      expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({ permission: parentPermission, ephemeral: false }));
      const current = state().sidechatBySession[args.sessionKey];
      state().setSidechatMode(args.sessionKey, "read-only");
      expect(state().sidechatBySession[args.sessionKey].mode).toBe("execute");
      event(current.runId!, 1, "done", {});
    }
    state().setSidechatMode(args.sessionKey, "read-only");
    await state().sendSidechatMessage({ ...args, prompt: "inspect again", parentPermission: "bypass" });
    expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({ permission: null, sideSessionId: "side" }));
    expect(state().sidechatBySession[args.sessionKey].messages.filter(m => m.role === "user")).toHaveLength(5);
  });

  it("keeps mode per parent across close, reset, migration and failed sends", async () => {
    await state().openSidechat(args);
    state().setSidechatMode(args.sessionKey, "execute");
    state().closeSidechat(args.sessionKey);
    await state().openSidechat(args);
    await state().openSidechat({ ...args, sessionKey: "claude:other", parentSessionId: "other" });
    expect(state().sidechatBySession[args.sessionKey].mode).toBe("execute");
    expect(state().sidechatBySession["claude:other"].mode ?? "read-only").toBe("read-only");
    vi.mocked(ipc.sendSideMessage).mockRejectedValueOnce(new Error("launch failed"));
    await state().sendSidechatMessage({ ...args, prompt: "retry me", parentPermission: "auto" });
    expect(state().sidechatBySession[args.sessionKey]).toMatchObject({ mode: "execute", draft: "retry me", streaming: false });
    await state().resetSidechat(args.sessionKey);
    expect(state().sidechatBySession[args.sessionKey].mode).toBe("execute");
    migrateSidechatSessionKey(args.sessionKey, "claude:new-parent", "new-parent");
    expect(state().sidechatBySession["claude:new-parent"].mode).toBe("execute");
  });

  it("refuses an executable send without the current parent permission", async () => {
    await state().openSidechat(args);
    state().setSidechatMode(args.sessionKey, "execute");
    state().setSidechatDraft(args.sessionKey, "keep draft");
    await state().sendSidechatMessage({ ...args, prompt: "keep draft" });
    expect(ipc.sendSideMessage).not.toHaveBeenCalled();
    expect(state().sidechatBySession[args.sessionKey]).toMatchObject({ draft: "keep draft", streaming: false });
    expect(state().sidechatBySession[args.sessionKey].error).toBeTruthy();
  });

  it("sends image-only attachments and clears only the accepted draft images", async () => {
    await state().openSidechat(args);
    state().updateSidechatImages(args.sessionKey, () => ["/shot.png"]);
    let resolve!: (value: { runId: string; sessionId: string }) => void;
    vi.mocked(ipc.sendSideMessage).mockImplementationOnce(() => new Promise((yes) => { resolve = yes; }));
    const accepted = vi.fn();
    const sending = state().sendSidechatMessage({ ...args, prompt: "", images: ["/shot.png"], onAccepted: accepted });
    expect(ipc.sendSideMessage).toHaveBeenCalledWith(expect.objectContaining({ prompt: "", imagePaths: ["/shot.png"], ephemeral: false }));
    state().updateSidechatImages(args.sessionKey, (paths) => [...paths, "/later.png"]);
    expect(accepted).not.toHaveBeenCalled();
    resolve({ runId: "unused", sessionId: "side" }); await sending;
    expect(accepted).toHaveBeenCalledOnce();
    expect(state().sidechatBySession[args.sessionKey].draftImages).toEqual(["/later.png"]);
    expect(state().sidechatBySession[args.sessionKey].messages[0].images).toEqual(["/shot.png"]);
  });

  it("retains a failed screenshot draft and does not acknowledge failed btw sends", async () => {
    vi.mocked(ipc.sendSideMessage).mockRejectedValue(new Error("launch failed"));
    const accepted = vi.fn();
    await state().sendSidechatMessage({ ...args, prompt: "看图 🙂", images: ["/shot.png"], onAccepted: accepted });
    expect(state().sidechatBySession[args.sessionKey]).toMatchObject({ draft: "看图 🙂", draftImages: ["/shot.png"], error: "launch failed" });
    await state().askBtw({ ...args, question: "", images: ["/btw.png"], onAccepted: accepted });
    expect(ipc.sendSideMessage).toHaveBeenLastCalledWith(expect.objectContaining({ prompt: "", imagePaths: ["/btw.png"], ephemeral: true }));
    expect(state().btwBySession[args.sessionKey].images).toEqual(["/btw.png"]);
    expect(accepted).not.toHaveBeenCalled();
  });

  it("keeps authoritative snapshots, later assistant blocks and duplicate events ordered", async () => {
    await state().sendSidechatMessage({ ...args, prompt: "explain" });
    const run = state().sidechatBySession[args.sessionKey].runId!;
    event(run, 1, "delta", "partial");
    event(run, 1, "delta", "duplicate");
    event(run, 2, "message", { role: "assistant", text: "partial complete 中文😀" });
    event(run, 3, "message", { role: "tool", text: "Read" });
    event(run, 4, "delta", "second");
    event(run, 5, "message", { role: "assistant", text: "second complete" });
    event(run, 6, "done", {});
    expect(state().sidechatBySession[args.sessionKey].messages.filter(m => m.role === "assistant").map(m => m.text))
      .toEqual(["partial complete 中文😀", "second complete"]);
    expect(state().sidechatBySession[args.sessionKey].streaming).toBe(false);
  });

  it("sends imported btw context to an existing native side branch exactly once", async () => {
    await state().sendSidechatMessage({ ...args, prompt: "first" });
    event(state().sidechatBySession[args.sessionKey].runId!, 1, "done", { sessionId: "side" });
    await state().askBtw({ ...args, question: "btw question" });
    const btwRun = state().btwBySession[args.sessionKey].runId;
    event(btwRun, 1, "message", { role: "assistant", text: "btw answer" });
    event(btwRun, 2, "done", {});
    state().continueBtwInSidechat(args.sessionKey);
    await state().sendSidechatMessage({ ...args, prompt: "follow up" });
    expect(vi.mocked(ipc.sendSideMessage).mock.lastCall?.[0]).toMatchObject({ sideSessionId: "side", fallbackTranscript: null });
    expect(vi.mocked(ipc.sendSideMessage).mock.lastCall?.[0].prompt).toContain("btw answer");
    event(state().sidechatBySession[args.sessionKey].runId!, 1, "done", {});
    await state().sendSidechatMessage({ ...args, prompt: "next" });
    expect(vi.mocked(ipc.sendSideMessage).mock.lastCall?.[0].prompt).toBe("next");
  });

  it("does not duplicate seeded history when the parent requires transcript fallback", async () => {
    await state().askBtw({ ...args, question: "seed question" });
    event(state().btwBySession[args.sessionKey].runId, 1, "done", {});
    state().continueBtwInSidechat(args.sessionKey);
    await state().sendSidechatMessage({ ...args, prompt: "follow up" });
    const sent = vi.mocked(ipc.sendSideMessage).mock.lastCall![0];
    expect(sent.prompt).toContain("seed question");
    expect(sent.fallbackTranscript ?? "").not.toContain("seed question");
  });

  it("keeps the previous btw and its event route when interruption fails", async () => {
    await state().askBtw({ ...args, question: "old" });
    const run = state().btwBySession[args.sessionKey].runId;
    vi.mocked(ipc.interruptSession).mockRejectedValueOnce(new Error("stop failed"));
    await state().askBtw({ ...args, question: "new" });
    event(run, 1, "delta", "still live");
    expect(ipc.sendSideMessage).toHaveBeenCalledTimes(1);
    expect(state().btwBySession[args.sessionKey]).toMatchObject({ question: "old", answer: "still live", error: "stop failed" });
  });

  it("retains the branch and reports reset/promote failures", async () => {
    await state().sendSidechatMessage({ ...args, prompt: "keep this" });
    event(state().sidechatBySession[args.sessionKey].runId!, 1, "done", {});
    vi.mocked(ipc.cleanupSideSession).mockRejectedValueOnce(new Error("file busy"));
    await state().resetSidechat(args.sessionKey);
    expect(state().sidechatBySession[args.sessionKey]).toMatchObject({ sideSessionId: "side", error: "file busy" });
    expect(state().sidechatBySession[args.sessionKey].messages[0].text).toBe("keep this");
    vi.mocked(ipc.promoteSideSession).mockRejectedValueOnce(new Error("promote failed"));
    expect(await state().promoteSidechatToTab(args.sessionKey)).toBeNull();
    expect(state().sidechatBySession[args.sessionKey].error).toBe("promote failed");
    expect(ipc.promoteSideSession).toHaveBeenCalledWith("claude", "side", "G:/workspace", "parent");
  });

  it("does not roll back text arriving while a failed stop is pending", async () => {
    await state().askBtw({ ...args, question: "old" });
    const run = state().btwBySession[args.sessionKey].runId;
    let reject!: (error: Error) => void;
    vi.mocked(ipc.interruptSession).mockImplementationOnce(() => new Promise((_, no) => { reject = no; }));
    const stopping = state().stopBtw(args.sessionKey);
    event(run, 1, "delta", "arrived during stop 中文😀");
    reject(new Error("transport lost"));
    await stopping;
    expect(state().btwBySession[args.sessionKey]).toMatchObject({ answer: "arrived during stop 中文😀", streaming: true, error: "transport lost" });
  });

  it("settles a launch failure after the parent tab migrates", async () => {
    let reject!: (error: Error) => void;
    vi.mocked(ipc.sendSideMessage).mockImplementationOnce(() => new Promise((_, no) => { reject = no; }));
    const pending = state().sendSidechatMessage({ ...args, parentSessionId: null, prompt: "new parent" });
    migrateSidechatSessionKey(args.sessionKey, "claude:real", "real");
    reject(new Error("launch failed"));
    await pending;
    expect(state().sidechatBySession["claude:real"]).toMatchObject({ streaming: false, error: "launch failed", parentSessionId: null });
  });

  it("interrupts an in-flight sidechat run and settles parallel same-name tools when sending a follow-up", async () => {
    await state().sendSidechatMessage({ ...args, prompt: "first question" });
    const firstRun = state().sidechatBySession[args.sessionKey].runId!;
    event(firstRun, 1, "message", { role: "tool", text: "view_file", path: "a.rs" });
    event(firstRun, 2, "message", { role: "tool", text: "view_file", path: "b.rs" });
    event(firstRun, 3, "message", { role: "tool", text: "view_file", patch: true, result: "ok-b" });
    event(firstRun, 4, "message", { role: "tool", text: "view_file", patch: true, result: "ok-a" });
    event(firstRun, 5, "delta", "partial reply");
    const tools = state().sidechatBySession[args.sessionKey].messages.filter((m) => m.role === "tool");
    expect(tools.map((m) => m.live)).toEqual([false, false]);

    await state().sendSidechatMessage({ ...args, prompt: "啥情况了？" });
    expect(ipc.interruptSession).toHaveBeenCalledWith(firstRun);
    const secondRun = state().sidechatBySession[args.sessionKey].runId!;
    expect(secondRun).not.toBe(firstRun);
    event(firstRun, 6, "delta", "late from interrupted run");
    const messages = state().sidechatBySession[args.sessionKey].messages;
    expect(messages.filter((m) => m.role === "user").map((m) => m.text)).toEqual(["first question", "啥情况了？"]);
    expect(messages.find((m) => m.role === "assistant")?.text).toBe("partial reply");
    expect(messages.find((m) => m.role === "assistant")?.live).toBe(false);
    expect(state().sidechatBySession[args.sessionKey].streaming).toBe(true);
  });
});
