import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AiChatSidebar } from "@/components/application/ai-chat/ai-chat-sidebar";
import { ThreadContextMenu } from "@/components/application/ai-chat/thread-context-menu";
import type { ComposerInputHandle } from "@/components/application/ai-chat/ai-chat-composer";
import { useChatSidebar } from "@/features/chat/use-chat-sidebar";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { handleEngineEvents, settledRuns, upsertSessionMetaInto } from "@/features/chat/store/engine-events";
import { EMPTY_SESSION, runRouting } from "@/features/chat/store/stream";
import { ipc, type ResolvedBuiltInAgent, type SendResult, type Workspace } from "@/lib/ipc";
import { invoke } from "@/lib/transport";
import { getSelectedAgent } from "@/features/agents/selected-agent";
import { useLeaderStore } from "./store";

const runtime = vi.hoisted(() => ({ web: false }));
vi.mock("@/lib/transport", () => ({ get isWeb() { return runtime.web; }, invoke: vi.fn(), listen: vi.fn(async () => () => {}), webToken: null }));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }), initReactI18next: { type: "3rdParty", init: () => {} } }));
vi.mock("@/features/agents/selected-agent", () => ({ getSelectedAgent: vi.fn(), clearSelectedAgent: vi.fn(), migrateSelectedAgent: vi.fn() }));

const workspace: Workspace = { id: "ws", path: "G:/draft", name: "Draft workspace", lastOpenedAt: null, sortOrder: null, groupId: null };
const tab = { engine: "claude", sessionId: null, workspacePath: workspace.path };
const key = sessionKey(tab.engine, null, tab.workspacePath);
let node: HTMLDivElement, root: Root;
function menu(id = key) { return <ThreadContextMenu menu={{ x: 0, y: 0, threadId: id }} onClose={() => {}} onThreadAction={() => {}} />; }
function buttons() { return [...document.body.querySelectorAll<HTMLButtonElement>("button")]; }
function mode() { return buttons().find((b) => b.textContent === "leader.enable" || b.textContent === "leader.disable"); }
function Sidebar() {
  const sidebar = useChatSidebar({ sessionById: new Map(), threadStreaming: [], threadRetrying: [], collapseSidebarOnMobile: () => {},
    composerInputRef: createRef<ComposerInputHandle>(), setDialog: () => {} });
  return <AiChatSidebar repos={sidebar.repos} />;
}
function events() { return { set: useChatStore.setState, get: useChatStore.getState, drainQueue: () => {}, markUnseenIfBackground: () => {}, upsertSessionMeta: (meta: Parameters<typeof upsertSessionMetaInto>[1]) => upsertSessionMetaInto(useChatStore.setState, meta) }; }
function state() { return useChatStore.getState(); }
function nativeSends() { return vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "send_message" || cmd === "send_leader_message"); }
function deferred<T>() { let resolve!: (value: T) => void, reject!: (reason: Error) => void; const promise = new Promise<T>((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; }

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  runtime.web = false; vi.clearAllMocks(); localStorage.clear(); runRouting.clear(); settledRuns.clear();
  vi.mocked(getSelectedAgent).mockReturnValue(null);
  vi.mocked(invoke).mockImplementation(async (command, args) => command === "send_message" || command === "send_leader_message"
    ? { runId: args!.runId, sessionId: null } : command === "leader_snapshot" ? { leaders: [], branches: [] }
    : command === "load_session_page" ? { messages: [], subagentHistory: [], nextBefore: null } : undefined);
  useLeaderStore.setState({ snapshot: { leaders: [], branches: [] }, error: null, busy: false, managing: null });
  useChatStore.setState({ initialized: true, workspaces: [workspace], sessions: [], active: tab, openTabs: [tab], activeEngine: "claude",
    bySession: {}, streamingByKey: {}, retryingByKey: {}, drafts: {}, unseen: {}, archivedSessionKeys: {}, workspaceGroups: [], workspaceAliases: {}, archivedWorkspaces: [],
    engines: [{ id: "claude", available: true, enabled: true, supportsImages: true, supportsComputerUse: true, permissions: ["manual", "bypass"] }],
    models: { claude: "default-model" }, efforts: { claude: "low" }, providers: { claude: "default-provider" }, permission: "manual" });
  node = document.createElement("div"); document.body.append(node); root = createRoot(node);
});
afterEach(async () => { await act(async () => root.unmount()); node.remove(); vi.restoreAllMocks(); });

describe("manual unsent Leader draft", () => {
  it("enables a draft when its registered Windows workspace uses the other separator", async () => {
    useChatStore.setState({ workspaces: [{ ...workspace, path: "G:\\draft" }] });
    await act(async () => root.render(<>{menu()}<Sidebar /></>));
    expect(mode()?.textContent).toBe("leader.enable");
    await act(async () => mode()!.click());
    expect(state().bySession[key].leaderOnStart).toBe(true);
    expect(node.textContent).toContain("leader.badge");
  });
  it.each([false, true])("toggles through the actual menu and shows the sidebar badge while preserving ordinary delete (web=%s)", async (web) => {
    runtime.web = web;
    await act(async () => root.render(<>{menu()}<Sidebar /></>));
    expect(mode()?.textContent).toBe("leader.enable");
    expect(buttons().some((b) => b.textContent === "chat.deleteSession")).toBe(true);
    await act(async () => mode()!.click());
    expect(state().bySession[key].leaderOnStart).toBe(true);
    expect(mode()?.textContent).toBe("leader.disable");
    expect(node.textContent).toContain("leader.badge");
    expect(nativeSends()).toHaveLength(0);
    expect(invoke).not.toHaveBeenCalledWith("leader_set_mode", expect.anything());
    await act(async () => mode()!.click());
    expect(state().bySession[key].leaderOnStart).toBeUndefined();
    expect(node.textContent).not.toContain("leader.badge");
  });

  it.each(["loading", "streaming", "draftLaunching"] as const)("locks the toggle during %s", async (flag) => {
    useChatStore.setState({ bySession: { [key]: { ...EMPTY_SESSION, leaderOnStart: true, [flag]: flag === "draftLaunching" ? "launch" : true } } });
    await act(async () => root.render(menu()));
    expect(mode()?.disabled).toBe(true);
    state().setDraftLeader("claude", workspace.path, false);
    expect(state().bySession[key].leaderOnStart).toBe(true);
  });

  it.each(["remote", "unsupported", "unregistered", "pending-child"])("does not offer mode for %s", async (kind) => {
    runtime.web = true;
    let id = key;
    if (kind === "remote") useChatStore.setState({ workspaces: [{ ...workspace, meta: { wsl: null } }] });
    if (kind === "unsupported") { id = sessionKey("pi", null, workspace.path); useChatStore.setState({ openTabs: [{ ...tab, engine: "pi" }] }); }
    if (kind === "unregistered") useChatStore.setState({ workspaces: [] });
    if (kind === "pending-child") id = "leader-branch:pending";
    await act(async () => root.render(menu(id)));
    expect(mode()).toBeUndefined();
    state().setDraftLeader(kind === "unsupported" ? "pi" : "claude", workspace.path, true);
    if (kind !== "pending-child") expect(state().bySession[id]?.leaderOnStart).toBeUndefined();
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([["claude", false], ["codex", false], ["agy", false], ["claude", true], ["codex", true], ["agy", true]] as const)("sends one first %s Leader command with all task settings and preserves adoption (web=%s)", async (engine, web) => {
    runtime.web = web;
    const selected = { ...tab, engine, model: "picked-model", effort: "xhigh" as const, provider: "picked-provider" };
    const expectedEffort = engine === "agy" ? "high" : "xhigh";
    const draftKey = sessionKey(engine, null, workspace.path);
    useChatStore.setState({ active: selected, openTabs: [selected], activeEngine: engine, drafts: { [draftKey]: "unsent next text" },
      engines: [{ id: engine, available: true, enabled: true, supportsImages: true, supportsComputerUse: true, permissions: ["bypass"] }], permission: "bypass" });
    state().setDraftLeader(engine, workspace.path, true);
    const launch = deferred<SendResult>();
    vi.mocked(invoke).mockImplementation(async (cmd, args) => cmd === "send_leader_message" ? launch.promise : cmd === "send_message" ? { runId: args!.runId, sessionId: args!.sessionId }
      : cmd === "load_session_page" ? { messages: [], subagentHistory: [], nextBefore: null } : undefined);
    const sending = state().send("任务 中文 🚀", ["image.png"], { computerUse: true });
    expect(nativeSends()).toHaveLength(1);
    const [command, payload] = nativeSends()[0];
    expect(command).toBe("send_leader_message");
    expect(payload).toMatchObject({ sessionId: null, engine, workspacePath: workspace.path, prompt: "任务 中文 🚀", imagePaths: ["image.png"], model: "picked-model", effort: expectedEffort, providerId: "picked-provider", permission: "bypass", computerUse: true });
    expect(payload).not.toHaveProperty("leaderOnStart");
    state().queueMessage("next", ["next.png"]);
    const queued = state().bySession[draftKey].queue;
    launch.resolve({ runId: payload!.runId as string, sessionId: "actual" }); await sending;
    const actual = state().bySession[`${engine}/actual`];
    expect(actual).toMatchObject({ activeModel: "picked-model", activeEffort: expectedEffort, activeProvider: "picked-provider", queue: queued });
    expect(actual.messages).toMatchObject([{ text: "任务 中文 🚀", images: ["image.png"] }]);
    expect(actual.leaderOnStart).toBeUndefined(); expect(actual.draftLaunching).toBeUndefined();
    expect(state().bySession[draftKey]).toBeUndefined();
    expect(state().drafts[`${engine}/actual`]).toBe("unsent next text");
    expect(state().active).toMatchObject({ engine, sessionId: "actual", model: "picked-model" });
    expect(nativeSends()).toHaveLength(1);
    useChatStore.setState({ bySession: { ...state().bySession, [`${engine}/actual`]: { ...actual, streaming: false, queue: [] } } });
    await state().send("ordinary continuation", []);
    expect(nativeSends()).toHaveLength(2); expect(nativeSends()[1][0]).toBe("send_message");
  });

  it("adopts the first native session event without replay while invoke is pending", async () => {
    state().setDraftLeader("claude", workspace.path, true);
    const launch = deferred<SendResult>(); vi.mocked(invoke).mockImplementation(async (cmd) => cmd === "send_leader_message" ? launch.promise : undefined);
    const sending = state().send("first task", []); const payload = nativeSends()[0][1]!;
    state().queueMessage("queued", []);
    handleEngineEvents([{ engine: "claude", sessionId: "native", runId: payload.runId as string, seq: 1, kind: "session", data: "native" }], events());
    expect(state().active?.sessionId).toBe("native");
    expect(state().bySession["claude/native"].leaderOnStart).toBeUndefined();
    expect(state().bySession["claude/native"].queue).toHaveLength(1);
    launch.resolve({ runId: payload.runId as string, sessionId: null }); await sending;
    expect(nativeSends()).toHaveLength(1);
    expect(state().bySession["claude/native"].messages.filter((m) => m.role === "user")).toHaveLength(1);
    expect(invoke).not.toHaveBeenCalledWith("leader_set_mode", expect.anything());
  });

  it("keeps failed launch intent for retry and exposes native authority errors", async () => {
    state().setDraftLeader("claude", workspace.path, true);
    vi.mocked(invoke).mockImplementation(async (cmd) => { if (cmd === "send_leader_message") throw new Error("Leader caller authority rejected"); });
    await state().send("task", []);
    expect(state().bySession[key]).toMatchObject({ leaderOnStart: true, streaming: false, error: "Error: Leader caller authority rejected" });
    expect(state().bySession[key].draftLaunching).toBeUndefined();
    await state().send("task retry", []);
    expect(nativeSends().map(([cmd]) => cmd)).toEqual(["send_leader_message", "send_leader_message"]);
  });

  it("leaves ordinary off sends compatible, including a prompt mentioning Leader", async () => {
    await state().send("leader模式 please", []);
    expect(nativeSends()).toHaveLength(1); expect(nativeSends()[0][0]).toBe("send_message");
    expect(nativeSends()[0][1]).not.toHaveProperty("leaderOnStart");
    expect(state().bySession[key].messages).toMatchObject([{ text: "leader模式 please" }]);
  });

  it.each(["remote", "unregistered"])("refuses visibly when a selected Leader draft becomes %s instead of downgrading", async (kind) => {
    useChatStore.setState({ active: { ...tab, model: "chosen", effort: "high", provider: "provider" }, drafts: { [key]: "preserved text" } });
    state().setDraftLeader("claude", workspace.path, true);
    useChatStore.setState({ workspaces: kind === "remote" ? [{ ...workspace, meta: { wsl: null } }] : [] });
    await state().send("preserved text", ["image.png"]);
    expect(nativeSends()).toHaveLength(0);
    expect(state().bySession[key]).toMatchObject({ leaderOnStart: true, messages: [] });
    expect(state().bySession[key].error).toContain("Leader");
    expect(state().drafts[key]).toBe("preserved text");
    expect(state().active).toMatchObject({ model: "chosen", effort: "high", provider: "provider" });
    useChatStore.setState({ workspaces: [workspace] });
    await state().send("preserved text", ["image.png"]);
    expect(nativeSends()).toHaveLength(1); expect(nativeSends()[0][0]).toBe("send_leader_message");
    expect(nativeSends()[0][1]).toMatchObject({ prompt: "preserved text", imagePaths: ["image.png"] });
  });

  it("resets intent on close, start-new and engine retarget while isolating another workspace", () => {
    const other = { ...workspace, id: "other", path: "G:/other" };
    const otherTab = { ...tab, workspacePath: other.path }; const otherKey = sessionKey("claude", null, other.path);
    useChatStore.setState({ workspaces: [workspace, other], openTabs: [tab, otherTab] });
    state().setDraftLeader("claude", workspace.path, true);
    expect(state().bySession[otherKey]?.leaderOnStart).toBeUndefined();
    state().startNewChat(workspace.path); expect(state().bySession[key].leaderOnStart).toBeUndefined();
    state().setDraftLeader("claude", workspace.path, true); state().closeTab("claude", null, workspace.path);
    expect(state().bySession[key].leaderOnStart).toBeUndefined();
    state().startNewChat(workspace.path); expect(state().bySession[key].leaderOnStart).toBeUndefined();
    state().setDraftLeader("claude", workspace.path, true); state().setActiveEngine("codex");
    expect(state().bySession[sessionKey("codex", null, workspace.path)].leaderOnStart).toBeUndefined();
    expect(state().bySession[key]).toBeUndefined();
  });

  it("routes false/omitted IPC opt-in unchanged and never downgrades a rejected true opt-in", async () => {
    const payload = { engine: "claude", workspacePath: workspace.path, sessionId: null, prompt: "task", imagePaths: null, model: null, effort: null, permission: null, providerId: null };
    await ipc.sendMessage(payload); await ipc.sendMessage({ ...payload, leaderOnStart: false });
    expect(nativeSends()).toEqual([["send_message", payload], ["send_message", payload]]);
    vi.mocked(invoke).mockRejectedValueOnce(new Error("not main window"));
    await expect(ipc.sendMessage({ ...payload, leaderOnStart: true })).rejects.toThrow("not main window");
    expect(nativeSends().map(([cmd]) => cmd)).toEqual(["send_message", "send_message", "send_leader_message"]);
  });

  it.each(["stop", "close"])("cancels preparation on %s without running a dummy task, then allows retry", async (action) => {
    state().setDraftLeader("claude", workspace.path, true);
    vi.mocked(getSelectedAgent).mockReturnValue({ source: "builtIn", id: "agent", name: "Agent", icon: "", prompt: "" });
    const agent = deferred<ResolvedBuiltInAgent>();
    vi.spyOn(ipc, "resolveEnabledBuiltInAgent").mockReturnValueOnce(agent.promise);
    const sending = state().send("prepared task", []);
    expect(state().bySession[key].draftLaunching).toBeTruthy();
    await act(async () => root.render(menu())); expect(mode()?.disabled).toBe(true);
    if (action === "stop") await act(async () => state().interrupt());
    else await act(async () => { state().closeTab("claude", null, workspace.path); state().startNewChat(workspace.path); });
    agent.resolve({ id: "agent", name: "Agent", prompt: "Instructions", icon: null, promptHash: "hash" }); await act(async () => sending);
    expect(nativeSends()).toHaveLength(0);
    expect(state().bySession[key].leaderOnStart).toBe(action === "stop" ? true : undefined);
    vi.mocked(getSelectedAgent).mockReturnValue(null);
    await act(async () => state().send("retry task", []));
    expect(nativeSends()).toHaveLength(1);
    expect(nativeSends()[0][0]).toBe(action === "stop" ? "send_leader_message" : "send_message");
  });

  it("rechecks eligibility after asynchronous preparation and preserves the queue on refusal", async () => {
    state().setDraftLeader("claude", workspace.path, true);
    vi.mocked(getSelectedAgent).mockReturnValue({ source: "builtIn", id: "agent", name: "Agent", icon: "", prompt: "" });
    const agent = deferred<ResolvedBuiltInAgent>();
    vi.spyOn(ipc, "resolveEnabledBuiltInAgent").mockReturnValueOnce(agent.promise);
    const sending = state().send("first task", ["first.png"]);
    state().queueMessage("queued task", ["queued.png"]); const queued = state().bySession[key].queue;
    useChatStore.setState({ workspaces: [{ ...workspace, meta: { wsl: {} } }] });
    agent.resolve({ id: "agent", name: "Agent", prompt: "Instructions", icon: null, promptHash: "hash" }); await sending;
    expect(nativeSends()).toHaveLength(0);
    expect(state().bySession[key]).toMatchObject({ leaderOnStart: true, messages: [], queue: queued });
    expect(state().bySession[key].draftLaunching).toBeUndefined();
    expect(state().bySession[key].error).toContain("Leader");
  });

  it("does not replay overlapping first sends or let a late preparation mutate a reopened draft", async () => {
    state().setDraftLeader("claude", workspace.path, true);
    vi.mocked(getSelectedAgent).mockReturnValue({ source: "builtIn", id: "agent", name: "Agent", icon: "", prompt: "" });
    const agent = deferred<ResolvedBuiltInAgent>();
    vi.spyOn(ipc, "resolveEnabledBuiltInAgent").mockReturnValueOnce(agent.promise);
    const oldSend = state().send("old task", []);
    await state().send("overlap", []); expect(nativeSends()).toHaveLength(0);
    state().closeTab("claude", null, workspace.path); state().startNewChat(workspace.path); state().setDraftLeader("claude", workspace.path, true);
    vi.mocked(getSelectedAgent).mockReturnValue(null);
    const launch = deferred<SendResult>(); vi.mocked(invoke).mockImplementation(async (cmd) => cmd === "send_leader_message" ? launch.promise : undefined);
    const newSend = state().send("new task", []); const marker = state().bySession[key].draftLaunching;
    agent.resolve({ id: "agent", name: "Agent", prompt: "Instructions", icon: null, promptHash: "hash" }); await oldSend;
    expect(nativeSends()).toHaveLength(1); expect(nativeSends()[0][1]?.prompt).toBe("new task");
    expect(state().bySession[key].draftLaunching).toBe(marker);
    launch.resolve({ runId: nativeSends()[0][1]!.runId as string, sessionId: null }); await newSend;
  });
});
