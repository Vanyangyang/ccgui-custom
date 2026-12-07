import { act, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { ipc } from "@/lib/ipc";
import { runtimeCheckpoint } from "@/lib/runtime-checkpoint";
import { useChatStore, sessionKey } from "./store";
import { adoptedDraftKeys, EMPTY_SESSION } from "./store/stream";
import { firstLineTitle } from "./store/engine-events";
import { claudeUltracodeWriteVersion } from "./store/claude-ultracode";
import {
  HANDOFF_LINEAGE_RECORDED_EVENT,
  HANDOFF_PENDING_STORAGE_KEY,
  replaceHandoffDraftSummary,
  useHandoffStore,
} from "./session-cleanup";
import { HANDOFF_PREFERENCES_KEY } from "./handoff-preferences";
import { useComposerActions } from "./components/use-composer-actions";
import type { ComposerInputHandle } from "@/components/application/ai-chat/ai-chat-composer";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const original = useChatStore.getState();
const workspacePath = "/handoff-test";
const key = sessionKey("codex", null, workspacePath);
const state = { ...EMPTY_SESSION, messages: [{ seq: 1, ts: "1", role: "assistant" as const, text: "original conclusion" }] };
const sourceMeta = { engine: "codex", sessionId: "source-session", workspacePath } as Parameters<typeof ipc.archiveSession>[0];
const args = { workspacePath, sourceEngine: "codex", sourceSessionId: "source-session", sourceTitle: "Source", sourceState: state, sourceMeta, initialMode: "grok" as const };
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function draft() { return useChatStore.getState().drafts[key]; }

beforeEach(() => {
  vi.spyOn(ipc, "taskSnapshot").mockResolvedValue({ leaders: [], branches: [] });
  vi.spyOn(ipc, "handoffFullHistorySupported").mockResolvedValue(true);
  vi.spyOn(ipc, "cancelSessionHandoff").mockResolvedValue(true);
  localStorage.removeItem(HANDOFF_PREFERENCES_KEY);
  useHandoffStore.setState({ byWorkspace: {} });
  useChatStore.setState({ ...original, activeEngine: "codex", active: null, openTabs: [], drafts: {}, sessions: [], archivedSessionKeys: {}, streamingByKey: {} });
});
afterEach(() => { vi.restoreAllMocks(); useHandoffStore.setState({ byWorkspace: {} }); useChatStore.setState(original); });

describe("handoff lifecycle ownership", () => {
  it("replaces only the summary and preserves user additions before and after it", () => {
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local" });
    const edited = draft().replace("\n\n上一会话", "\n用户补充：不要改 API\n\n上一会话").replace("\n\n接下来", "\n用户备注：先检查测试\n\n接下来") + "继续验证";
    const next = replaceHandoffDraftSummary(edited, "compressed")!;
    expect(next).toContain("用户补充：不要改 API");
    expect(next).toContain("用户备注：先检查测试");
    expect(next).toContain("接下来请继续：继续验证");
    expect(next).not.toContain("original conclusion");
  });

  it("does not rebuild a plain draft when history arrives or modes change", async () => {
    const history = deferred<Awaited<ReturnType<typeof ipc.loadSessionPage>>>();
    vi.spyOn(ipc, "loadSessionPage").mockReturnValue(history.promise);
    useHandoffStore.getState().startHandoff({ ...args, sourceState: undefined, initialMode: "local" });
    useChatStore.getState().setDraft(key, "ordinary chat, 用户已替换");
    history.resolve({ messages: state.messages } as Awaited<ReturnType<typeof ipc.loadSessionPage>>);
    await history.promise;
    useHandoffStore.getState().setCompressionMode(workspacePath, "detailed");
    expect(draft()).toBe("ordinary chat, 用户已替换");
  });

  it("preserves manual summary edits when Grok finishes", async () => {
    const summary = deferred<string>();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    useHandoffStore.getState().startHandoff(args);
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce());
    const edited = draft().replace("original conclusion", "用户手工核实的结论，不可覆盖");
    useChatStore.getState().setDraft(key, edited);
    summary.resolve("background generated summary");
    await summary.promise;
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));
    expect(draft()).toBe(edited);
    expect(useHandoffStore.getState().byWorkspace[workspacePath].grokStatus).toBe("done");
  });

  it("preserves a user-authored summary while source history loads", async () => {
    const history = deferred<Awaited<ReturnType<typeof ipc.loadSessionPage>>>();
    vi.spyOn(ipc, "loadSessionPage").mockReturnValue(history.promise);
    useHandoffStore.getState().startHandoff({ ...args, sourceState: undefined, initialMode: "local" });
    const edited = replaceHandoffDraftSummary(draft(), "用户自行补充的摘要")!;
    useChatStore.getState().setDraft(key, edited);
    history.resolve({ messages: state.messages } as Awaited<ReturnType<typeof ipc.loadSessionPage>>);
    await history.promise;
    expect(draft()).toBe(edited);
  });

  it.each([false, true])("distinguishes history hydration from manual summary edits=%s before Grok completes", async (manualEdit) => {
    const history = deferred<Awaited<ReturnType<typeof ipc.loadSessionPage>>>();
    const summary = deferred<string>();
    vi.spyOn(ipc, "loadSessionPage").mockReturnValue(history.promise);
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    useHandoffStore.getState().startHandoff({ ...args, sourceState: undefined });
    history.resolve({ messages: state.messages } as Awaited<ReturnType<typeof ipc.loadSessionPage>>);
    await history.promise;
    expect(draft()).toContain("original conclusion");
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce());
    if (manualEdit) useChatStore.getState().setDraft(key, draft().replace("original conclusion", "历史读入后的人工修改"));
    summary.resolve("new Grok summary");
    await summary.promise;
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));
    expect(draft()).toContain(manualEdit ? "历史读入后的人工修改" : "new Grok summary");
    expect(useHandoffStore.getState().byWorkspace[workspacePath].grokStatus).toBe("done");
  });

  it.each([false, true])("ignores a superseded Grok result (failure=%s), keeps local mode, and permits a later request", async (failure) => {
    const first = deferred<string>(); const second = deferred<string>();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff(args);
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce());
    useHandoffStore.getState().retryGrok(workspacePath);
    expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce(); // The source remains single-flight.
    useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    expect(ipc.cancelSessionHandoff).toHaveBeenCalledOnce();
    if (failure) first.reject(new Error("stale failure"));
    else first.resolve("stale summary");
    await first.promise.catch(() => {});
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toMatchObject({ mode: "local", grokStatus: "idle", grokError: null });
    expect(draft()).toContain("original conclusion");
    expect(draft()).not.toContain("stale summary");
    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledTimes(2));
    second.resolve("latest summary"); await second.promise;
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));
    expect(useHandoffStore.getState().byWorkspace[workspacePath].grokStatus).toBe("done");
    expect(draft()).toContain("latest summary");
    useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    expect(draft()).toContain("original conclusion");
  });

  it("leaves dismissed, submitting, and other-workspace drafts untouched by late completion", async () => {
    const first = deferred<string>(); const second = deferred<string>();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    useHandoffStore.getState().startHandoff(args);
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce());
    const before = draft();
    useHandoffStore.getState().dismissHandoff(workspacePath);
    first.resolve("dismissed result"); await first.promise;
    expect(draft()).toBe(before);
    useHandoffStore.getState().startHandoff(args);
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledTimes(2));
    const entry = useHandoffStore.getState().byWorkspace[workspacePath];
    useHandoffStore.getState().setSending(workspacePath, entry.id, true);
    useHandoffStore.getState().setCompressionMode(workspacePath, "detailed");
    useHandoffStore.getState().retryGrok(workspacePath);
    expect(useHandoffStore.getState().byWorkspace[workspacePath].mode).toBe("grok");
    expect(ipc.summarizeSessionHandoff).toHaveBeenCalledTimes(2);
    useChatStore.getState().setDraft(key, before + " during send");
    const otherKey = sessionKey("claude", null, "/other");
    useChatStore.setState({ activeEngine: "claude", active: { engine: "claude", sessionId: null, workspacePath: "/other" }, drafts: { ...useChatStore.getState().drafts, [otherKey]: "other workspace" } });
    second.resolve("submitted result"); await second.promise;
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));
    expect(draft()).toBe(before + " during send");
    expect(useChatStore.getState().drafts[otherKey]).toBe("other workspace");
  });

  it("does not claim an archive or restore succeeded when the store reports failure", async () => {
    const meta = { engine: "codex", sessionId: args.sourceSessionId, workspacePath } as Parameters<typeof ipc.archiveSession>[0];
    vi.spyOn(ipc, "archiveSession").mockRejectedValue(new Error("archive failed"));
    useHandoffStore.getState().startHandoff({ ...args, sourceMeta: meta, initialMode: "local" });
    await useHandoffStore.getState().archiveSourceNow(workspacePath);
    expect(useHandoffStore.getState().byWorkspace[workspacePath].sourceArchived).toBe(false);
    expect(useChatStore.getState().actionError).toContain("archive failed");
    vi.mocked(ipc.archiveSession).mockResolvedValue();
    await useHandoffStore.getState().archiveSourceNow(workspacePath);
    vi.spyOn(ipc, "restoreSession").mockRejectedValue(new Error("restore failed"));
    await useHandoffStore.getState().restoreSourceNow(workspacePath);
    expect(useHandoffStore.getState().byWorkspace[workspacePath].sourceArchived).toBe(true);
    expect(useChatStore.getState().actionError).toContain("restore failed");
  });

  it.each([false, true])("binds completion to the submitted handoff, including a dismissed successor=%s", async (dismissSuccessor) => {
    const archive = vi.spyOn(ipc, "archiveSession").mockResolvedValue();
    const sending = deferred<void>();
    let started: (() => void) | undefined;
    const send = vi.fn<typeof original.send>((_text, _images, options) => {
      options?.onCommitted?.();
      started = () => options?.onRunStarted?.({ runId: "run", sessionId: null });
      return sending.promise;
    });
    useChatStore.setState({ send });
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local", archiveSourceOnSend: true });
    const oldId = useHandoffStore.getState().byWorkspace[workspacePath].id;
    let submit!: (value: string) => void;
    function Harness() {
      const ref = useRef<ComposerInputHandle>(null);
      const actions = useComposerActions({ active: { engine: "codex", sessionId: null, workspacePath }, sessionKey: key, streaming: false, images: [], clearImages: vi.fn(), captureImageSubmission: () => vi.fn(), importImageFiles: vi.fn(), supportsImages: true, composerInputRef: ref });
      submit = actions.submit;
      return null;
    }
    const container = document.createElement("div"); const root = createRoot(container);
    await act(async () => root.render(<Harness />));
    await act(async () => submit(draft()));
    expect(useHandoffStore.getState().byWorkspace[workspacePath].sending).toBe(true);
    expect(archive).not.toHaveBeenCalled();
    await act(async () => useHandoffStore.getState().startHandoff({ ...args, initialMode: "local", archiveSourceOnSend: true }));
    const newId = useHandoffStore.getState().byWorkspace[workspacePath].id;
    expect(newId).not.toBe(oldId);
    const successorDraft = draft();
    if (dismissSuccessor) useHandoffStore.getState().dismissHandoff(workspacePath);
    await act(async () => { started?.(); sending.resolve(); await sending.promise; });
    expect(draft()).toBe(successorDraft);
    if (dismissSuccessor) {
      expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
      expect(archive).not.toHaveBeenCalled();
      await act(async () => root.unmount());
      return;
    }
    expect(useHandoffStore.getState().byWorkspace[workspacePath].id).toBe(newId);
    expect(archive).not.toHaveBeenCalled();
    // Local commit happens even when the native launch subsequently fails.
    send.mockImplementation(async (_text, _images, options) => { options?.onCommitted?.(); useChatStore.setState({ actionError: "launch failed" }); });
    await act(async () => submit(draft()));
    expect(useHandoffStore.getState().byWorkspace[workspacePath].sending).toBe(false);
    expect(archive).not.toHaveBeenCalled();
    expect(draft()).toContain("original conclusion");
    send.mockImplementation(async (_text, _images, options) => { options?.onCommitted?.(); options?.onRunStarted?.({ runId: "run", sessionId: null }); });
    await act(async () => submit(draft()));
    expect(archive).toHaveBeenCalledExactlyOnceWith(sourceMeta);
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
    await act(async () => root.unmount());
  });

  it.each([
    { success: false, crossWorkspace: false }, { success: true, crossWorkspace: false },
    { success: false, crossWorkspace: true }, { success: true, crossWorkspace: true },
  ])("uses real store.send: success=$success crossWorkspace=$crossWorkspace controls completion after local commit", async ({ success, crossWorkspace }) => {
    const native = deferred<Awaited<ReturnType<typeof ipc.sendMessage>>>();
    const launch = vi.spyOn(ipc, "sendMessage").mockReturnValue(native.promise);
    const archive = vi.spyOn(ipc, "archiveSession").mockResolvedValue();
    useChatStore.setState({ refreshSessionUsage: vi.fn().mockResolvedValue(undefined) });
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local", archiveSourceOnSend: true });
    if (!success) useChatStore.getState().setDraft(key, draft().replace("original conclusion", "用户发送前手写摘要"));
    const destination = crossWorkspace ? "/handoff-target" : workspacePath;
    const targetKey = sessionKey("codex", null, destination);
    const targetDraft = () => useChatStore.getState().drafts[targetKey];
    if (crossWorkspace) {
      useChatStore.setState({ workspaces: [{ id: "target", path: destination, name: "target", sortOrder: 0, lastOpenedAt: 1, groupId: null }] });
      expect(useHandoffStore.getState().moveHandoffToWorkspace(workspacePath, destination)).toBe(true);
    }
    const submitted = targetDraft();
    const id = useHandoffStore.getState().byWorkspace[destination].id;
    let submit!: (value: string) => void;
    function Harness() {
      const ref = useRef<ComposerInputHandle>(null);
      submit = useComposerActions({ active: { engine: "codex", sessionId: null, workspacePath: destination }, sessionKey: targetKey, streaming: false, images: [], clearImages: vi.fn(), captureImageSubmission: () => vi.fn(), importImageFiles: vi.fn(), supportsImages: true, composerInputRef: ref }).submit;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    try {
      await act(async () => submit(submitted));
      expect(launch).toHaveBeenCalledOnce();
      expect(launch.mock.calls[0][0].workspacePath).toBe(destination);
      if (crossWorkspace) {
        expect(submitted).toContain(workspacePath);
        expect(submitted).toContain(destination);
      }
      // This is the actual store's optimistic commit, before IPC acceptance.
      expect(useChatStore.getState().bySession[targetKey].messages.some((message) => message.role === "user" && message.text === submitted)).toBe(true);
      expect(archive).not.toHaveBeenCalled();
      expect(targetDraft()).toBe(submitted);
      expect(useHandoffStore.getState().byWorkspace[destination].id).toBe(id);
      if (success) {
        await act(async () => { native.resolve({ runId: "native-handoff-run", sessionId: null }); await native.promise; });
        expect(archive).toHaveBeenCalledExactlyOnceWith(sourceMeta);
        expect(targetDraft()).toBe("");
        expect(useHandoffStore.getState().byWorkspace[destination]).toBeUndefined();
      } else {
        const editedWhileWaiting = submitted.replace("用户发送前手写摘要", "用户在等待时继续修改摘要") + "\n用户在等待时补充";
        await act(async () => useChatStore.getState().setDraft(targetKey, editedWhileWaiting));
        await act(async () => { native.reject(new Error("native launch failed")); await native.promise.catch(() => {}); });
        expect(archive).not.toHaveBeenCalled();
        expect(targetDraft()).toBe(editedWhileWaiting);
        expect(useHandoffStore.getState().byWorkspace[destination]).toMatchObject({ id, sending: false });
        expect(useChatStore.getState().bySession[targetKey].error).toContain("native launch failed");
      }
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("handles chained handoffs, CRLF blank quote lines, and empty-summary mode toggles without duplicating sections", async () => {
    const summary = deferred<string>();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    const chainedState = {
      ...EMPTY_SESSION,
      messages: [
        {
          seq: 1,
          ts: "1",
          role: "user" as const,
          text: [
            "承接上一会话「🧩 自更新队列」（codex/01a14d49）：",
            "",
            "上一会话交接摘要（Grok 4.7 提炼）：",
            "> - **目标与背景**：核查自更新状态",
            "",
            "接下来请继续：帮我测试handoff的可靠性",
          ].join("\n"),
        },
        {
          seq: 2,
          ts: "2",
          role: "assistant" as const,
          text: "第一段结论\r\n\r\n第二段结论（含承接上一会话「旧会话」字样）",
        },
      ],
    };
    useHandoffStore.getState().startHandoff({
      ...args,
      sourceSessionId: "chained-session-02",
      sourceTitle: "二次交接会话",
      sourceState: chainedState,
      nextTask: "继续检查\n接下来请继续：不要截断用户后续行",
      initialMode: "detailed",
    });
    expect(draft()).toContain("上一会话多轮对话摘录：");

    // Normalize to CRLF with bare `>\r\n` blank quote line and switch modes
    const crlfDraft = draft().replace(/\r?\n/g, "\r\n").replace(/> \r\n/g, ">\r\n");
    useChatStore.getState().setDraft(key, crlfDraft);
    useHandoffStore.getState().setCompressionMode(workspacePath, "local");
    expect(draft()).toContain("上一会话最后结论摘要：");
    expect(draft()).not.toContain("上一会话多轮对话摘录：");
    expect(draft()).toContain("接下来请继续：继续检查\r\n接下来请继续：不要截断用户后续行");

    useHandoffStore.getState().setCompressionMode(workspacePath, "grok");
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce());
    summary.resolve("- **目标与背景**：二次交接提炼完成");
    await summary.promise;
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));
    expect(draft()).toContain("上一会话交接摘要（模型提炼）：\n> - **目标与背景**：二次交接提炼完成");
    expect(draft()).not.toContain("上一会话最后结论摘要：");
    expect(replaceHandoffDraftSummary(draft(), "")).not.toContain("\n\n\n接下来请继续：");
  });

  it("updates the actual handoff pending tab when viewing the source session with multiple pending tabs open", async () => {
    const summary = deferred<string>();
    vi.spyOn(ipc, "summarizeSessionHandoff").mockReturnValue(summary.promise);
    const claudeDraftKey = sessionKey("claude", null, workspacePath);
    useChatStore.setState({
      activeEngine: "codex",
      openTabs: [
        { engine: "claude", sessionId: null, workspacePath },
        { engine: "codex", sessionId: "source-session", workspacePath },
      ],
      active: { engine: "codex", sessionId: "source-session", workspacePath },
      drafts: { [claudeDraftKey]: "unrelated claude draft" },
    });

    useHandoffStore.getState().startHandoff(args);
    await vi.waitFor(() => expect(ipc.summarizeSessionHandoff).toHaveBeenCalledOnce());
    // Simulate user clicking "View Source" while Grok distillation is still running
    useChatStore.setState({
      active: { engine: "codex", sessionId: "source-session", workspacePath },
    });

    summary.resolve("Grok summary while viewing source");
    await summary.promise;
    await vi.waitFor(() => expect(useHandoffStore.getState().byWorkspace[workspacePath].compressionRunning).toBe(false));

    expect(draft()).toContain("Grok summary while viewing source");
    expect(useChatStore.getState().drafts[claudeDraftKey]).toBe("unrelated claude draft");
  });

  it("clears draft and completes handoff on send when the user deletes the trailing colon or edits the handoff draft, without inheriting into new chats", async () => {
    const archive = vi.spyOn(ipc, "archiveSession").mockResolvedValue();
    vi.spyOn(ipc, "sendMessage").mockResolvedValue({ runId: "run-edited-handoff", sessionId: "new-agy-session" });
    useChatStore.setState({ refreshSessionUsage: vi.fn().mockResolvedValue(undefined) });
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local", archiveSourceOnSend: true });

    // User deletes the trailing fullwidth colon on `接下来请继续：`
    const withoutColon = draft().replace(/接下来请继续：$/, "接下来请继续");
    useChatStore.getState().setDraft(key, withoutColon);
    expect(replaceHandoffDraftSummary(withoutColon, "updated summary")).toContain("> updated summary\n\n接下来请继续");

    let submit!: (value: string) => void;
    function Harness() {
      const ref = useRef<ComposerInputHandle>(null);
      submit = useComposerActions({
        active: { engine: "codex", sessionId: null, workspacePath },
        sessionKey: key,
        streaming: false,
        images: [],
        clearImages: vi.fn(),
        captureImageSubmission: () => vi.fn(),
        importImageFiles: vi.fn(),
        supportsImages: true,
        composerInputRef: ref,
      }).submit;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    try {
      await act(async () => submit(withoutColon));
      const migratedKey = sessionKey("codex", "new-agy-session", workspacePath);
      expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
      expect(archive).toHaveBeenCalledExactlyOnceWith(sourceMeta);
      expect(useChatStore.getState().drafts[key] ?? "").toBe("");
      expect(useChatStore.getState().drafts[migratedKey] ?? "").toBe("");

      // Opening a brand new chat afterwards must not inherit any stale handoff UI or draft
      act(() => useChatStore.getState().startNewChat(workspacePath));
      expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
      expect(useChatStore.getState().drafts[key] ?? "").toBe("");
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("clears a non-handoff pending tab draft on send when another pending tab in the same workspace owns the handoff", async () => {
    vi.spyOn(ipc, "sendMessage").mockResolvedValue({ runId: "run-claude", sessionId: null });
    useChatStore.setState({ refreshSessionUsage: vi.fn().mockResolvedValue(undefined) });
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local" });
    const handoffId = useHandoffStore.getState().byWorkspace[workspacePath].id;
    const claudeTab = { engine: "claude", sessionId: null, workspacePath };
    const claudeKey = sessionKey("claude", null, workspacePath);
    useChatStore.setState((s) => ({
      openTabs: [...s.openTabs, claudeTab],
      active: claudeTab,
      drafts: { ...s.drafts, [claudeKey]: "plain claude question" },
    }));

    let submit!: (value: string) => void;
    function Harness() {
      const ref = useRef<ComposerInputHandle>(null);
      submit = useComposerActions({
        active: claudeTab,
        sessionKey: claudeKey,
        streaming: false,
        images: [],
        clearImages: vi.fn(),
        captureImageSubmission: () => vi.fn(),
        importImageFiles: vi.fn(),
        supportsImages: true,
        composerInputRef: ref,
      }).submit;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    try {
      await act(async () => submit("plain claude question"));
      expect(useChatStore.getState().drafts[claudeKey]).toBe("");
      expect(useHandoffStore.getState().byWorkspace[workspacePath]?.id).toBe(handoffId);
      expect(draft()).toContain("original conclusion");
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("dismisses the pending handoff and clears its draft when the handoff pending tab is closed, so a new chat starts clean", () => {
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local" });
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeDefined();
    expect(draft()).toContain("original conclusion");

    useChatStore.getState().closeTab("codex", null, workspacePath);
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
    expect(draft()).toBe("");

    useChatStore.getState().startNewChat(workspacePath);
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
    expect(draft() ?? "").toBe("");
  });

  it("rolls back unaccepted optimistic user message and nativeTaskRunId on pre-launch error so workspace move remains unlocked", async () => {
    vi.spyOn(ipc, "sendMessage").mockRejectedValue(new Error("CLI binary missing"));
    useChatStore.setState({
      workspaces: [
        { id: "src", path: workspacePath, name: "src", sortOrder: 0, lastOpenedAt: 1, groupId: null },
        { id: "dst", path: "/handoff-moved", name: "dst", sortOrder: 1, lastOpenedAt: 2, groupId: null },
      ],
    });
    const claudeKey = sessionKey("claude", null, workspacePath);
    useHandoffStore.getState().startHandoff({ ...args, targetEngine: "claude", initialMode: "local" });
    const submitted = useChatStore.getState().drafts[claudeKey];
    let submit!: (value: string) => void;
    function Harness() {
      const ref = useRef<ComposerInputHandle>(null);
      submit = useComposerActions({
        active: { engine: "claude", sessionId: null, workspacePath },
        sessionKey: claudeKey,
        streaming: false,
        images: [],
        clearImages: vi.fn(),
        captureImageSubmission: () => vi.fn(),
        importImageFiles: vi.fn(),
        supportsImages: true,
        composerInputRef: ref,
      }).submit;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    try {
      await act(async () => submit(submitted));
      const session = useChatStore.getState().bySession[claudeKey];
      expect(session?.messages ?? []).toEqual([]);
      expect(session?.failedTurn ?? null).toBeNull();
      expect(session?.nativeTaskRunId).toBeUndefined();
      expect(session?.nativeTasks).toBeUndefined();
      expect(session?.liveLaunch).toBeUndefined();
      expect(session?.error).toContain("CLI binary missing");
      expect(useChatStore.getState().drafts[claudeKey]).toBe(submitted);
      expect(useHandoffStore.getState().moveHandoffToWorkspace(workspacePath, "/handoff-moved")).toBe(true);
      expect(useHandoffStore.getState().byWorkspace["/handoff-moved"]).toBeDefined();
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("inherits source permissionOverride into a fresh pending handoff tab even when bySession had no entry", () => {
    expect(useChatStore.getState().bySession[key]).toBeUndefined();
    useHandoffStore.getState().startHandoff({
      ...args,
      sourceState: { ...state, permissionOverride: "plan" },
      initialMode: "local",
    });
    expect(useChatStore.getState().bySession[key]?.permissionOverride).toBe("plan");
  });

  it("tracks draftStructureDetached and restores summary via reinsertSummary and fallbackToDetailed", () => {
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local" });
    expect(useHandoffStore.getState().byWorkspace[workspacePath].draftStructureDetached).toBe(false);

    useChatStore.getState().setDraft(key, "completely custom user note");
    expect(useHandoffStore.getState().byWorkspace[workspacePath].draftStructureDetached).toBe(true);

    useHandoffStore.getState().reinsertSummary(workspacePath);
    expect(draft()).toContain("original conclusion");
    expect(draft()).toContain("completely custom user note");
    expect(useHandoffStore.getState().byWorkspace[workspacePath].draftStructureDetached).toBe(false);

    useHandoffStore.getState().fallbackToDetailed(workspacePath);
    expect(useHandoffStore.getState().byWorkspace[workspacePath].mode).toBe("detailed");
    expect(draft()).toContain("上一会话多轮对话摘录：");
  });

  it("inherits source Claude Ultracode and isolates pending handoff Ultracode toggles from global defaults", () => {
    const initialWriteVersion = claudeUltracodeWriteVersion();
    useChatStore.setState({ defaultClaudeUltracode: true });
    // 1. Cross-engine (codex -> claude) does NOT inherit global defaultClaudeUltracode=true.
    useHandoffStore.getState().startHandoff({
      ...args,
      sourceEngine: "codex",
      targetEngine: "claude",
      initialMode: "local",
    });
    expect(useHandoffStore.getState().byWorkspace[workspacePath].targetClaudeUltracode).toBe(false);
    expect(useChatStore.getState().active?.claudeUltracode).toBe(false);

    // Toggling via chat store setClaudeUltracode on a pending handoff tab must NOT touch defaultClaudeUltracode.
    useChatStore.setState({ defaultClaudeUltracode: false });
    useChatStore.getState().setClaudeUltracode(true);
    expect(useChatStore.getState().active?.claudeUltracode).toBe(true);
    expect(useChatStore.getState().defaultClaudeUltracode).toBe(false);
    expect(claudeUltracodeWriteVersion()).toBe(initialWriteVersion);
    expect(useHandoffStore.getState().byWorkspace[workspacePath].targetClaudeUltracode).toBe(true);

    // 2. Claude -> Claude inherits source session's claudeUltracode=true.
    useHandoffStore.getState().dismissHandoff(workspacePath);
    useHandoffStore.getState().startHandoff({
      ...args,
      sourceEngine: "claude",
      targetEngine: "claude",
      sourceState: { ...state, claudeUltracode: true },
      initialMode: "local",
    });
    expect(useHandoffStore.getState().byWorkspace[workspacePath].targetClaudeUltracode).toBe(true);
    expect(useChatStore.getState().active?.claudeUltracode).toBe(true);
  });

  it("extracts readable session titles from Chinese and English handoff prompts", () => {
    const zhWithNotice = [
      "【交接目录说明】源会话目录为 /a，当前目录为 /b。",
      "",
      "承接上一会话「修复认证流程」（claude/s-1）：",
      "",
      "上一会话最后结论摘要：",
      "> 已完成排查",
      "",
      "接下来请继续：补充集成测试并推送",
    ].join("\n");
    expect(firstLineTitle(zhWithNotice)).toBe("补充集成测试并推送");

    const zhNoTask = "承接上一会话「修复认证流程」（claude/s-1）：\n\n上一会话最后结论摘要：\n> 已完成\n\n接下来请继续：";
    expect(firstLineTitle(zhNoTask)).toBe("承接：修复认证流程");

    const enWithNotice = [
      "[Handoff Directory Notice] Source workspace /a -> /b.",
      "",
      'Continuing from previous session "Fix Auth" (codex/s-2):',
      "",
      "Next task: ship regression suite",
    ].join("\n");
    expect(firstLineTitle(enWithNotice)).toBe("ship regression suite");

    const enNoTask = 'Continuing from previous session "Fix Auth" (codex/s-2):\n\nNext task: ';
    expect(firstLineTitle(enNoTask)).toBe("Handoff: Fix Auth");
  });

  it("generates English handoff drafts and sanitizes <recovery> and <task-notification> frames", async () => {
    const origLang = i18n.language;
    await i18n.changeLanguage("en");
    try {
      const messyState = {
        ...EMPTY_SESSION,
        messages: [
          {
            seq: 1,
            ts: "1",
            role: "user" as const,
            text: "<recovery>internal state dump</recovery>\n<task-notification><status>completed</status><summary>build green</summary></task-notification>",
          },
          {
            seq: 2,
            ts: "2",
            role: "assistant" as const,
            text: "Ready for release <recovery>secret</recovery>.",
          },
        ],
      };
      useHandoffStore.getState().startHandoff({
        ...args,
        sourceState: messyState,
        initialMode: "detailed",
        nextTask: "deploy release",
      });
      expect(draft()).toContain('Continuing from previous session "Source"');
      expect(draft()).toContain("Next task: deploy release");
      expect(draft()).not.toContain("<recovery>");
      expect(draft()).not.toContain("internal state dump");
      expect(draft()).toContain("[Workflow Result]");
      expect(draft()).toContain("build green");
    } finally {
      await i18n.changeLanguage(origLang);
    }
  });

  it("records handoff lineage immediately or deferred when native sessionId arrives later", async () => {
    const recordLineage = vi.spyOn(ipc, "recordSessionHandoffLineage").mockResolvedValue();
    vi.spyOn(ipc, "sendMessage").mockResolvedValueOnce({ runId: "run-async", sessionId: null });
    useChatStore.setState({ refreshSessionUsage: vi.fn().mockResolvedValue(undefined) });
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local" });
    const submitted = draft();
    let submit!: (value: string) => void;
    function Harness() {
      const ref = useRef<ComposerInputHandle>(null);
      submit = useComposerActions({
        active: { engine: "codex", sessionId: null, workspacePath },
        sessionKey: key,
        streaming: false,
        images: [],
        clearImages: vi.fn(),
        captureImageSubmission: () => vi.fn(),
        importImageFiles: vi.fn(),
        supportsImages: true,
        composerInputRef: ref,
      }).submit;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Harness />));
    try {
      await act(async () => submit(submitted));
      expect(recordLineage).not.toHaveBeenCalled();

      // Simulate native sessionId adoption
      const lineageEvents: Array<{ sourceSessionId: string; targetSessionId: string }> = [];
      const onLineageRecorded = (ev: Event) => {
        lineageEvents.push((ev as CustomEvent<{ sourceSessionId: string; targetSessionId: string }>).detail);
      };
      window.addEventListener(HANDOFF_LINEAGE_RECORDED_EVENT, onLineageRecorded);
      try {
        adoptedDraftKeys.set(key, "codex/adopted-sess-9");
        act(() => {
          useChatStore.setState({
            openTabs: [{ engine: "codex", sessionId: "adopted-sess-9", workspacePath }],
            active: { engine: "codex", sessionId: "adopted-sess-9", workspacePath },
          });
        });
        await vi.waitFor(() => {
          expect(recordLineage).toHaveBeenCalledWith(expect.objectContaining({
            sourceSessionId: "source-session",
            sourceEngine: "codex",
            targetSessionId: "adopted-sess-9",
            targetEngine: "codex",
            targetWorkspacePath: workspacePath,
          }));
          expect(lineageEvents).toEqual([
            { sourceSessionId: "source-session", targetSessionId: "adopted-sess-9" },
          ]);
        });
      } finally {
        window.removeEventListener(HANDOFF_LINEAGE_RECORDED_EVENT, onLineageRecorded);
      }
    } finally {
      adoptedDraftKeys.delete(key);
      await act(async () => root.unmount());
    }
  });

  it("validates /handoff preconditions, parses flags, flags active workflows, and preserves attached images", async () => {
    const sourceKey = sessionKey("codex", "source-session", workspacePath);
    const clearImages = vi.fn();
    let submit!: (value: string) => void;
    function Harness({ images }: { images: { id: string; path: string; previewUrl: string }[] }) {
      const ref = useRef<ComposerInputHandle>(null);
      submit = useComposerActions({
        active: { engine: "codex", sessionId: "source-session", workspacePath },
        sessionKey: sourceKey,
        streaming: false,
        images: images as never,
        clearImages,
        captureImageSubmission: () => vi.fn(),
        importImageFiles: vi.fn(),
        supportsImages: true,
        composerInputRef: ref,
      }).submit;
      return null;
    }
    const root = createRoot(document.createElement("div"));

    // 1. Rejects empty loaded session
    await act(async () => {
      useChatStore.setState({
        active: { engine: "codex", sessionId: "source-session", workspacePath },
        openTabs: [{ engine: "codex", sessionId: "source-session", workspacePath }],
        bySession: { [sourceKey]: { ...EMPTY_SESSION, messages: [], loading: false } },
      });
      root.render(<Harness images={[]} />);
    });
    await act(async () => submit("/handoff continue"));
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
    expect(useChatStore.getState().bySession[sourceKey]?.error).toBeTruthy();

    // 2. Rejects session with pending approval/question
    await act(async () => {
      useChatStore.setState({
        bySession: {
          [sourceKey]: {
            ...state,
            error: null,
            messages: [
              ...state.messages,
              { seq: 2, ts: "2", role: "assistant", text: "", question: { id: "q1", status: "pending", questions: [] } } as never,
            ],
          },
        },
      });
    });
    await act(async () => submit("/handoff continue"));
    expect(useHandoffStore.getState().byWorkspace[workspacePath]).toBeUndefined();
    expect(useChatStore.getState().bySession[sourceKey]?.error).toBeTruthy();

    // 3. Succeeds with flags + attached images preserved + activeWorkflowWarning detected
    await act(async () => {
      useChatStore.setState({
        bySession: {
          [sourceKey]: {
            ...state,
            error: null,
            nativeTasks: [{ id: "wf-1", kind: "local_workflow", status: "running", description: "nightly" }],
          },
        },
      });
      root.render(<Harness images={[{ id: "img-1", path: "/tmp/a.png", previewUrl: "blob:1" }]} />);
    });
    await act(async () => submit("/handoff --mode detailed --to claude --archive review diff"));
    const pending = useHandoffStore.getState().byWorkspace[workspacePath];
    expect(pending).toMatchObject({
      mode: "detailed",
      targetEngine: "claude",
      archiveSourceOnSend: true,
      activeWorkflowWarning: true,
    });
    expect(clearImages).not.toHaveBeenCalled();
    expect(useChatStore.getState().drafts[sessionKey("claude", null, workspacePath)]).toContain("review diff");
    await act(async () => root.unmount());
  });

  it("persists pending handoff metadata to sessionStorage and exposes a clean runtimeCheckpoint projection", async () => {
    sessionStorage.removeItem(HANDOFF_PENDING_STORAGE_KEY);
    useHandoffStore.getState().startHandoff({ ...args, initialMode: "local" });
    const raw = sessionStorage.getItem(HANDOFF_PENDING_STORAGE_KEY);
    expect(raw).toBeTruthy();
    expect(JSON.parse(raw!)[workspacePath]).toMatchObject({
      sourceSessionId: "source-session",
      mode: "local",
    });

    const captured = runtimeCheckpoint.captureParticipant("session-handoff") as {
      version: number;
      byWorkspace: Record<string, { sourceSessionId: string; mode: string; grokStatus: string; compressionRunning: boolean; sourceState?: unknown }>;
    };
    expect(captured.version).toBe(1);
    expect(captured.byWorkspace[workspacePath]).toMatchObject({
      sourceSessionId: "source-session",
      mode: "local",
      grokStatus: "idle",
      compressionRunning: false,
    });
    expect(captured.byWorkspace[workspacePath].sourceState).toBeUndefined();
    sessionStorage.removeItem(HANDOFF_PENDING_STORAGE_KEY);
  });
});
