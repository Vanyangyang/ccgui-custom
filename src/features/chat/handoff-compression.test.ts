import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ipc } from "@/lib/ipc";
import { runtimeCheckpoint } from "@/lib/runtime-checkpoint";
import { useChatStore, sessionKey } from "./store";
import { EMPTY_SESSION } from "./store/stream";
import { replaceHandoffDraftSummary, useHandoffStore } from "./session-cleanup";
import {
  DEFAULT_HANDOFF_COMPRESSION_MODEL,
  HANDOFF_PREFERENCES_KEY,
  LEGACY_HANDOFF_PREFERENCES_KEY,
  readHandoffCompressionPreferences,
  recommendHandoffCompressionSelection,
} from "./handoff-preferences";

const original = useChatStore.getState();
const workspacePath = "/handoff-compression";
const key = sessionKey("codex", null, workspacePath);
const args = {
  workspacePath, sourceEngine: "codex", sourceSessionId: "source", sourceTitle: "Source",
  sourceState: { ...EMPTY_SESSION, messages: [{ seq: 1, ts: "1", role: "assistant" as const, text: "Local conclusion 中文 😀" }] },
};
const entry = () => useHandoffStore.getState().byWorkspace[workspacePath];
const draft = () => useChatStore.getState().drafts[key];
const nativeStarted = (count = 1) => vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledTimes(count));
const settled = () => vi.waitFor(() => expect(entry()?.compressionRunning ?? false).toBe(false));
const pending: Array<() => void> = [];
function deferred() {
  let resolve!: (value: string) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<string>((yes, no) => { resolve = yes; reject = no; });
  pending.push(() => resolve("test cleanup"));
  return { promise, resolve, reject };
}

beforeEach(() => {
  vi.spyOn(ipc, "taskSnapshot").mockResolvedValue({ leaders: [], branches: [] });
  vi.spyOn(ipc, "handoffFullHistorySupported").mockResolvedValue(true);
  localStorage.removeItem(HANDOFF_PREFERENCES_KEY);
  localStorage.removeItem(LEGACY_HANDOFF_PREFERENCES_KEY);
  useHandoffStore.setState({ byWorkspace: {} });
  useChatStore.setState({ ...original, activeEngine: "codex", active: null, openTabs: [], drafts: {}, sessions: [], archivedSessionKeys: {}, streamingByKey: {} });
});
afterEach(async () => {
  runtimeCheckpoint.abort();
  for (const finish of pending.splice(0)) finish();
  await settled();
  vi.restoreAllMocks();
  localStorage.removeItem(HANDOFF_PREFERENCES_KEY);
  localStorage.removeItem(LEGACY_HANDOFF_PREFERENCES_KEY);
  useHandoffStore.setState({ byWorkspace: {} });
  useChatStore.setState(original);
});

describe("optional handoff model compression", () => {
  it("defaults to a local summary and issues no model request, including retry while off", async () => {
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff");
    useHandoffStore.getState().startHandoff(args);
    useHandoffStore.getState().retryGrok(workspacePath);
    expect(entry()).toMatchObject({ mode: "local", compressionModel: DEFAULT_HANDOFF_COMPRESSION_MODEL, grokStatus: "idle" });
    expect(draft()).toContain("Local conclusion 中文 😀");
    expect(summarize).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(entry().childrenStatus).toBe("ready");
    expect(ipc.taskSnapshot).toHaveBeenCalledTimes(1);
    expect(summarize).not.toHaveBeenCalled();
  });

  it("lets a model be selected before enabling without changing the destination chat", async () => {
    const summary = deferred();
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    useHandoffStore.getState().startHandoff(args);
    const active = useChatStore.getState().active;
    useHandoffStore.getState().setCompressionModel(workspacePath, "gemini-3.1-pro");
    expect(summarize).not.toHaveBeenCalled();
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    expect(summarize).not.toHaveBeenCalled();
    await nativeStarted(); // Wait for child discovery and the capability probe.
    expect(summarize).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ compressionModel: "gemini-3.1-pro", engine: "codex", sessionId: "source" }));
    expect(summarize.mock.calls[0][0]).toMatchObject({ historyScope: "full" });
    expect(summarize.mock.calls[0][0]).not.toHaveProperty("transcriptExcerpt");
    summary.resolve("Selected model summary"); await settled();
    expect(draft()).toContain("上一会话交接摘要（模型提炼）：");
    expect(draft()).not.toContain("Grok 4.7");
    expect(useChatStore.getState().active).toEqual(active);
    expect(useChatStore.getState().activeEngine).toBe("codex");
  });

  it("remembers the explicit model and enabled choice for subsequent handoffs", async () => {
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff").mockResolvedValue("Persisted selected model summary");
    useHandoffStore.getState().startHandoff(args);
    useHandoffStore.getState().setCompressionModel(workspacePath, "opus-4.6");
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    await nativeStarted(); await settled();
    useHandoffStore.getState().startHandoff({ ...args, sourceSessionId: "second" });
    await nativeStarted(2); await settled();
    expect(summarize).toHaveBeenCalledTimes(2);
    expect(summarize).toHaveBeenLastCalledWith(expect.objectContaining({ compressionModel: "opus-4.6" }));
    useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    useHandoffStore.getState().startHandoff({ ...args, sourceSessionId: "third" });
    await Promise.resolve();
    expect(summarize).toHaveBeenCalledTimes(2);
    expect(entry()).toMatchObject({ mode: "local", compressionModel: "opus-4.6" });
  });

  it("ignores a completion after compression is disabled", async () => {
    const summary = deferred();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
    await nativeStarted();
    useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    const local = draft();
    summary.resolve("Old request must not appear"); await settled();
    expect(draft()).toBe(local);
    expect(entry()).toMatchObject({ mode: "local", grokStatus: "idle", grokSummary: null });
  });

  it.each(["disabled", "dismissed"] as const)("preserves single-flight while %s call is alive and auto-starts queued rerun on dismissed restart", async abandoned => {
    const first = deferred(), second = deferred();
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" }); await nativeStarted();
    if (abandoned === "disabled") useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    else {
      useHandoffStore.getState().dismissHandoff(workspacePath);
      useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
      await vi.waitFor(() => expect(entry().childrenStatus).toBe("ready"));
      expect(entry().queuedRerunPending).toBe(true);
    }
    expect(entry().compressionRunning).toBe(true);
    useHandoffStore.getState().setCompressionModel(workspacePath, "opus-4.6");
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    useHandoffStore.getState().retryGrok(workspacePath);
    expect(summarize).toHaveBeenCalledTimes(1);
    expect(entry().compressionModel).toBe(DEFAULT_HANDOFF_COMPRESSION_MODEL);
    const untouched = draft();
    first.resolve("abandoned late summary");
    if (abandoned === "disabled") {
      await settled();
      expect(draft()).toBe(untouched); expect(entry().grokSummary).toBeNull();
      expect(summarize).toHaveBeenCalledTimes(1);
      useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
      await nativeStarted(2);
    } else {
      // Dismissed -> immediate restart automatically drains the queued rerun once the cancelled flight settles.
      await nativeStarted(2);
      expect(draft()).toBe(untouched);
      expect(entry().queuedRerunPending).toBe(false);
    }
    second.resolve("explicit replacement summary"); await settled();
    expect(draft()).toContain("explicit replacement summary");
  });

  it.each([false, "error"] as const)("keeps the local draft and never falls back to excerpt compression when full-history probe returns %s", async probe => {
    if (probe === false) vi.mocked(ipc.handoffFullHistorySupported).mockResolvedValue(false);
    else vi.mocked(ipc.handoffFullHistorySupported).mockRejectedValue(new Error("old native"));
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff");
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
    const local = draft();
    await vi.waitFor(() => expect(entry().grokStatus).toBe("error")); await settled();
    expect(entry().grokError).toContain("Full-history");
    expect(draft()).toBe(local); expect(summarize).not.toHaveBeenCalled();
  });

  it.each(["disabled", "dismissed"] as const)("blocks runtime checkpoints until native settles even when the draft is %s", async abandoned => {
    const summary = deferred();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    const blocker = { participant: "session-handoff-compression", reason: "handoff-native-submission" };
    expect(runtimeCheckpoint.readiness()).not.toContainEqual(blocker);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" }); await nativeStarted();
    expect(runtimeCheckpoint.readiness()).toContainEqual(blocker);
    if (abandoned === "disabled") useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    else useHandoffStore.getState().dismissHandoff(workspacePath);
    expect(runtimeCheckpoint.readiness()).toContainEqual(blocker);
    await expect(runtimeCheckpoint.prepare()).rejects.toThrow("session-handoff-compression:handoff-native-submission");
    runtimeCheckpoint.abort();
    summary.resolve("late discarded result");
    await vi.waitFor(() => expect(runtimeCheckpoint.readiness()).not.toContainEqual(blocker));
  });

  it("keeps native failure diagnostics and the editable local draft until an explicit retry succeeds", async () => {
    const first = deferred(); const retry = deferred();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(retry.promise);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
    await nativeStarted();
    useChatStore.getState().setDraft(key, draft() + "保留下一步任务 😀");
    const local = draft();
    const diagnostic = "codex returned invalid summary [stage=final_json; http_status=200; diagnostic_id=fixture-call]";
    first.reject(new Error(diagnostic)); await settled();
    expect(entry()).toMatchObject({ grokStatus: "error", grokError: diagnostic, grokSummary: null });
    expect(draft()).toBe(local);
    useHandoffStore.getState().retryGrok(workspacePath);
    await nativeStarted(2);
    retry.resolve("有效的模型提炼摘要，保留所有待办。"); await settled();
    expect(entry()).toMatchObject({ grokStatus: "done", grokError: null });
    expect(draft()).toContain("有效的模型提炼摘要，保留所有待办。");
    expect(draft()).toContain("保留下一步任务 😀");
  });

  it("locks model changes and retries until the active call settles, preserving text after the summary", async () => {
    const first = deferred(); const second = deferred();
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
    await nativeStarted();
    useChatStore.getState().setDraft(key, draft() + "保留后续任务 😀");
    useHandoffStore.getState().setCompressionModel(workspacePath, "gemini-3.1-pro");
    useHandoffStore.getState().retryGrok(workspacePath);
    expect(summarize).toHaveBeenCalledTimes(1);
    expect(entry().compressionModel).toBe(DEFAULT_HANDOFF_COMPRESSION_MODEL);
    first.resolve("Old model summary"); await settled();
    useHandoffStore.getState().setCompressionModel(workspacePath, "gemini-3.1-pro");
    expect(summarize).toHaveBeenCalledTimes(1);
    useHandoffStore.getState().retryGrok(workspacePath); await nativeStarted(2);
    expect(summarize).toHaveBeenLastCalledWith(expect.objectContaining({ compressionModel: "gemini-3.1-pro" }));
    second.resolve("New selected-model summary"); await settled();
    expect(draft()).toContain("New selected-model summary");
    expect(draft()).not.toContain("Old model summary");
    expect(draft()).toContain("接下来请继续：保留后续任务 😀");
  });

  it.each(["toggle", "model"] as const)("preserves manual summary edits across a %s change and its late result", async (change) => {
    const first = deferred(); const second = deferred();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
    await nativeStarted();
    const edited = draft().replace("Local conclusion 中文 😀", "人工核实：保留这个结论 😀");
    useChatStore.getState().setDraft(key, edited);
    if (change === "toggle") {
      useHandoffStore.getState().setCompressionMode(workspacePath, "local");
      expect(draft()).toBe(edited);
      useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
      expect(entry().mode).toBe("local");
    } else {
      useHandoffStore.getState().setCompressionModel(workspacePath, "opus-4.6");
    }
    first.reject(new Error("old error")); await settled();
    // Model/toggle changes preserve manual ownership; explicit retry is tested
    // separately because it intentionally authorizes replacing the summary.
    useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    if (change === "model") useHandoffStore.getState().setCompressionModel(workspacePath, "opus-4.6");
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok"); await nativeStarted(2);
    second.resolve("New background summary"); await settled();
    expect(entry().grokStatus).toBe("done");
    expect(draft()).toBe(edited);
  });

  it("keeps model selection and enable state locked during submission", () => {
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff");
    useHandoffStore.getState().startHandoff(args);
    useHandoffStore.getState().setSending(workspacePath, entry().id, true);
    useHandoffStore.getState().setCompressionModel(workspacePath, "opus-4.6");
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    expect(entry()).toMatchObject({ mode: "local", compressionModel: DEFAULT_HANDOFF_COMPRESSION_MODEL });
    expect(summarize).not.toHaveBeenCalled();
  });

  it.each(["broken json", '{"enabled":true}', '{"enabled":true,"model":"--flag"}', '{"enabled":true,"model":"model\\n"}'])("does not enable compression from corrupt saved preferences: %s", (stored) => {
    localStorage.setItem(HANDOFF_PREFERENCES_KEY, stored);
    expect(readHandoffCompressionPreferences()).toEqual({ enabled: false, model: DEFAULT_HANDOFF_COMPRESSION_MODEL,
      selection: { engine: "cursor", model: DEFAULT_HANDOFF_COMPRESSION_MODEL } });
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff");
    useHandoffStore.getState().startHandoff(args);
    expect(summarize).not.toHaveBeenCalled();
  });

  it("reports failed preference persistence while retaining this handoff's explicit selection", () => {
    useHandoffStore.getState().startHandoff(args);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("storage blocked"); });
    useHandoffStore.getState().setCompressionModel(workspacePath, "opus-4.6");
    expect(entry()).toMatchObject({ compressionModel: "opus-4.6", compressionPreferenceError: true, mode: "local" });
  });

  it("can still replace a legacy Grok heading without duplicating the old summary", () => {
    const old = "承接上一会话「Source」（codex/source）：\n\n上一会话交接摘要（Grok 4.7 提炼）：\n> old\n\n接下来请继续：keep";
    const updated = replaceHandoffDraftSummary(old, "new");
    expect(updated).toContain("上一会话交接摘要（模型提炼）：\n> new");
    expect(updated).not.toContain("> old");
    expect(updated).toContain("接下来请继续：keep");
  });

  it("migrates old Cursor preferences without changing their model or enabling extra requests", () => {
    localStorage.setItem(LEGACY_HANDOFF_PREFERENCES_KEY, JSON.stringify({ enabled: false, model: "grok-4.7-low-fast" }));
    expect(readHandoffCompressionPreferences().selection).toEqual({ engine: "cursor", model: "grok-4.7-low-fast" });
    useHandoffStore.getState().startHandoff(args);
    useHandoffStore.getState().setCompressionSelection(workspacePath, { engine: "claude", model: "opus", providerId: "relay" });
    expect(JSON.parse(localStorage.getItem(LEGACY_HANDOFF_PREFERENCES_KEY)!)).toEqual({ enabled: false, model: "grok-4.7-low-fast" });
    expect(JSON.parse(localStorage.getItem(HANDOFF_PREFERENCES_KEY)!).selection.engine).toBe("claude");
  });

  it.each([
    { engine: "claude" as const, model: "relay/opus[1m]", providerId: "custom-relay", effort: "high" },
    { engine: "agy" as const, model: "gemini-4-neon-medium", providerId: "__local_settings_json__" },
  ])("persists $engine routing without changing the destination settings", async selection => {
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff").mockResolvedValue("Selected provider summary");
    useHandoffStore.getState().startHandoff(args);
    const chat = useChatStore.getState();
    useHandoffStore.getState().setCompressionSelection(workspacePath, selection);
    expect(summarize).not.toHaveBeenCalled();
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    expect(summarize).not.toHaveBeenCalled();
    await nativeStarted();
    expect(summarize).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ compressionSelection: selection, engine: "codex" }));
    await settled();
    useHandoffStore.getState().startHandoff({ ...args, sourceSessionId: "second" });
    await nativeStarted(2); await settled();
    expect(summarize).toHaveBeenLastCalledWith(expect.objectContaining({ compressionSelection: selection }));
    expect(entry().compressionSelection).toEqual(selection);
    expect(useChatStore.getState().models).toBe(chat.models);
    expect(useChatStore.getState().providers).toBe(chat.providers);
    expect(useChatStore.getState().efforts).toBe(chat.efforts);
    expect(useChatStore.getState().activeEngine).toBe(chat.activeEngine);
  });

  it.each(["providerId", "engine", "effort"] as const)("locks %s during a call and freezes the new route on explicit retry", async (field) => {
    const first = deferred(); const second = deferred();
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const selection = { engine: "claude" as const, model: "same-model", providerId: "one", effort: "medium" };
    useHandoffStore.getState().startHandoff(args);
    useHandoffStore.getState().setCompressionSelection(workspacePath, selection);
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    await nativeStarted();
    const next = { ...selection, [field]: field === "engine" ? "codex" : field === "providerId" ? "two" : "high" };
    useHandoffStore.getState().setCompressionSelection(workspacePath, next);
    expect(summarize).toHaveBeenCalledTimes(1);
    expect(entry().compressionSelection).toEqual(selection);
    first.resolve("Old route summary"); await settled();
    useHandoffStore.getState().setCompressionSelection(workspacePath, next);
    expect(summarize).toHaveBeenCalledTimes(1);
    useHandoffStore.getState().retryGrok(workspacePath); await nativeStarted(2);
    expect(summarize).toHaveBeenLastCalledWith(expect.objectContaining({ compressionSelection: next }));
    second.resolve("New route summary"); await settled();
    expect(draft()).toContain("New route summary");
    expect(draft()).not.toContain("Old route summary");
    useHandoffStore.getState().setSending(workspacePath, entry().id, true);
    useHandoffStore.getState().setCompressionSelection(workspacePath, selection);
    expect(entry().compressionSelection).toEqual(next);
  });

  it("rejects corrupt structured preferences instead of enabling an unintended route", () => {
    localStorage.setItem(HANDOFF_PREFERENCES_KEY, JSON.stringify({ enabled: true, model: "old-cursor", selection: { engine: "unknown", model: "valid" } }));
    expect(readHandoffCompressionPreferences().enabled).toBe(false);
  });

  it("allows changing model after stopCompression and queues explicit retry with bypassCache", async () => {
    const first = deferred(); const second = deferred();
    const cancel = vi.spyOn(ipc, "cancelSessionHandoff").mockResolvedValue(true);
    const summarize = vi.spyOn(ipc, "summarizeSessionHandoff")
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "grok" });
    await nativeStarted(1);

    useHandoffStore.getState().stopCompression(workspacePath);
    expect(cancel).toHaveBeenCalledOnce();
    expect(entry().compressionStopped).toBe(true);

    // After stopCompression, switching model is unlocked even while the cancelled flight winds down.
    const nextSelection = { engine: "claude" as const, model: "sonnet", providerId: "__local_settings_json__", effort: "low" };
    useHandoffStore.getState().setCompressionSelection(workspacePath, nextSelection);
    expect(entry().compressionSelection).toEqual(nextSelection);

    // Explicit retry while old flight is winding down queues a rerun instead of silently dropping.
    useHandoffStore.getState().retryGrok(workspacePath);
    expect(entry().queuedRerunPending).toBe(true);
    expect(summarize).toHaveBeenCalledTimes(1);

    first.resolve("abandoned summary");
    await nativeStarted(2);
    expect(summarize).toHaveBeenLastCalledWith(expect.objectContaining({
      compressionSelection: nextSelection,
      bypassCache: true,
    }));
    second.resolve("fresh retried summary");
    await settled();
    expect(entry()).toMatchObject({ grokStatus: "done", queuedRerunPending: false });
    expect(draft()).toContain("fresh retried summary");
  });

  it("cancels the previous workspace source flight when overwriting with a different source session", async () => {
    const first = deferred(); const second = deferred();
    const cancel = vi.spyOn(ipc, "cancelSessionHandoff").mockResolvedValue(true);
    vi.spyOn(ipc, "summarizeSessionHandoff")
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff({ ...args, sourceSessionId: "source-a", initialMode: "grok" });
    await nativeStarted(1);

    useHandoffStore.getState().startHandoff({ ...args, sourceSessionId: "source-b", initialMode: "grok" });
    expect(cancel).toHaveBeenCalledOnce();
    await nativeStarted(2);
    first.resolve("stale source-a summary");
    second.resolve("fresh source-b summary");
    await settled();
    expect(entry().sourceSessionId).toBe("source-b");
    expect(draft()).toContain("fresh source-b summary");
    expect(draft()).not.toContain("stale source-a summary");
  });

  it("recommends an installed non-Cursor compression engine without mutating saved preferences", () => {
    const engines = [
      { id: "cursor", available: false, enabled: true },
      { id: "claude", available: true, enabled: true },
      { id: "codex", available: true, enabled: true },
    ];
    const rec = recommendHandoffCompressionSelection(engines, {
      claude: [{ id: "claude-opus-4-6" }, { id: "claude-sonnet-4-6" }],
    });
    expect(rec).toEqual({
      engine: "claude",
      model: "claude-sonnet-4-6",
      providerId: "__local_settings_json__",
      effort: "medium",
    });
    expect(localStorage.getItem(HANDOFF_PREFERENCES_KEY)).toBeNull();

    // startHandoff picks up the recommendation automatically when Cursor is absent and no explicit pref exists.
    useChatStore.setState({
      engines: [
        { id: "cursor", available: false, enabled: true, name: "Cursor", binary: "cursor" } as never,
        { id: "claude", available: true, enabled: true, name: "Claude", binary: "claude" } as never,
      ],
    });
    useHandoffStore.getState().startHandoff(args);
    expect(entry().mode).toBe("local");
    expect(entry().compressionSelection?.engine).toBe("claude");
    expect(localStorage.getItem(HANDOFF_PREFERENCES_KEY)).toBeNull();
  });
});
