import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AiChatSidebar } from "@/components/application/ai-chat/ai-chat-sidebar";
import { ThreadContextMenu } from "@/components/application/ai-chat/thread-context-menu";
import { paginateThreads } from "@/components/application/ai-chat/repo-pagination";
import { useChatStore } from "@/features/chat/store";
import { handleEngineEvents, settledRuns, upsertSessionMetaInto, type EngineEventDeps } from "@/features/chat/store/engine-events";
import { EMPTY_SESSION, runRouting } from "@/features/chat/store/stream";
import { createSessionActions } from "@/features/chat/store/sessions";
import type { ChatStore } from "@/features/chat/store/types";
import type { SessionPage } from "@/lib/ipc";
import { ipc } from "@/lib/ipc";
import { pluginBus, resetPluginBusForTests, SESSION_ACTIVATED_TOPIC } from "@/features/plugins/runtime/events";
import { leaderHistoryLoaded } from "./event-state";
import { invoke, listen } from "@/lib/transport";
import { groupLeaderThreads } from "./tree";
import { useLeaderStore } from "./store";
import { useLeaderTreeUI } from "./tree-ui";
import { startLeaderRuntime } from "./runtime";
import { LeaderManagementHost } from "./LeaderManagementHost";
import type { LeaderBranch, LeaderSnapshot } from "./types";

vi.mock("@/lib/transport", () => ({ isWeb: false, invoke: vi.fn(), listen: vi.fn(async () => () => {}) }));
vi.mock("@/lib/ipc", () => ({ ipc: { loadSessionPage: vi.fn(), rescanSessions: vi.fn(async () => {}), usageRecord: vi.fn(async () => {}), computerUseSetActive: vi.fn(async () => {}), remoteControlActive: vi.fn(async () => false), listPlanReviews: vi.fn(async () => []) } }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));

const parent = { engine: "claude", sessionId: "root", workspacePath: "/branches" };
function branch(id: string, engine = "codex", parentSessionId = "root", parentEngine = "claude"): LeaderBranch {
  return { id, engine, sessionId: id, parentEngine, parentSessionId, workspacePath: "/branches", title: `task-${id}`, task: `assignment-${id}`,
    model: null, effort: null, runId: `run-${id}`, state: "running", createdAt: 1, updatedAt: 2, lastActivityAt: 2, deadlineAt: Date.now() + 1800000,
    expired: false, result: "", resultTruncated: false, error: null };
}
function snapshot(): LeaderSnapshot { return { leaders: [parent], branches: [branch("child"), branch("grandchild", "claude", "child", "codex")] }; }
function rows() { return [{ id: "claude/root", label: "root conversation", engine: "claude", time: "" }, { id: "codex/child", label: "child conversation", time: "" }, { id: "claude/grandchild", label: "grandchild conversation", time: "" }]; }
let node: HTMLDivElement, root: Root;
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.clearAllMocks(); localStorage.clear(); runRouting.clear(); settledRuns.clear();
  resetPluginBusForTests();
  vi.mocked(ipc.loadSessionPage).mockReset().mockResolvedValue({ messages: [], subagentHistory: [], nextBefore: null });
  vi.mocked(invoke).mockReset().mockResolvedValue(snapshot());
  useLeaderTreeUI.setState({ expanded: new Set() });
  useLeaderStore.setState({ snapshot: snapshot(), error: null, busy: false, managing: null });
  useChatStore.setState({ sessions: [], bySession: {}, drafts: {}, unseen: {}, openTabs: [], active: null, activeEngine: "codex", streamingByKey: {}, retryingByKey: {}, archivedSessionKeys: {} });
  node = document.createElement("div"); document.body.append(node); root = createRoot(node);
});
afterEach(async () => { await act(async () => root.unmount()); node.remove(); });

describe("Leader sidebar tree", () => {
  it("groups recursive mixed-engine children once and paginates whole roots", () => {
    const grouped = groupLeaderThreads(rows(), snapshot(), "/branches");
    expect(grouped).toHaveLength(1);
    expect(grouped[0].children?.[0].children?.[0].id).toBe("claude/grandchild");
    expect(paginateThreads(grouped, 1, 0).visibleThreads[0].children).toHaveLength(1);
    const flat = rows(); expect(groupLeaderThreads(flat, snapshot(), "/other")).toBe(flat);
    expect(paginateThreads(flat, 1, 0).hiddenCount).toBe(2);
  });
  it("reconstitutes a missing parent and keeps pending branches unopenable", () => {
    const pending = { ...branch("pending"), sessionId: null, state: "starting" as const };
    const grouped = groupLeaderThreads([], { leaders: [parent], branches: [pending] }, "/branches");
    expect(grouped[0].id).toBe("claude/root");
    expect(grouped[0].leaderParentFallback).toBe(true);
    expect(grouped[0].children?.[0].selectable).toBe(false);
  });
  it("reveals ancestors and the workspace on child selection, preserves manual collapse and hides delete", async () => {
    const select = vi.fn(), action = vi.fn();
    const repos = [{ id: "ws", label: "workspace", threads: groupLeaderThreads(rows(), snapshot(), "/branches") }];
    await act(async () => root.render(<AiChatSidebar repos={repos} activeThreadId="claude/grandchild" onThreadSelect={select} onThreadAction={action} />));
    const toggles = [...node.querySelectorAll<HTMLButtonElement>('button[aria-label="leader.toggleChildren"]')];
    expect(toggles).toHaveLength(2);
    expect(toggles.every((b) => b.getAttribute("aria-expanded") === "true")).toBe(true);
    expect(node.textContent).toContain("grandchild conversation");
    expect(node.querySelector('button[aria-label="chat.deleteSession"]')).toBeNull();
    const child = [...node.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("grandchild conversation"))!;
    await act(async () => child.click()); expect(select).toHaveBeenCalledWith("claude/grandchild");
    await act(async () => toggles[0].click());
    expect(toggles[0].getAttribute("aria-expanded")).toBe("false");
    expect(JSON.parse(localStorage.getItem("ccgui.leader.expanded.v1")!)).toHaveLength(1);
    // Native status refresh recreates child objects; it must not fight a
    // user who just collapsed the currently selected branch's ancestor.
    const refreshed = [{ ...repos[0], threads: groupLeaderThreads(rows(), snapshot(), "/branches") }];
    await act(async () => root.render(<AiChatSidebar repos={refreshed} activeThreadId="claude/grandchild" onThreadSelect={select} onThreadAction={action} />));
    expect(node.querySelector('button[aria-label="leader.toggleChildren"]')?.getAttribute("aria-expanded")).toBe("false");
  });
  it("child menu routes management to its own children and offers no archive/delete", async () => {
    await act(async () => root.render(<ThreadContextMenu menu={{ x: 0, y: 0, threadId: "codex/child" }} onClose={() => {}} onThreadAction={vi.fn()} />));
    const menu = document.body.querySelector('[role="menu"]')!;
    expect(menu.textContent).toContain("leader.goParent"); expect(menu.textContent).toContain("leader.manage");
    expect(menu.textContent).not.toContain("chat.deleteSession"); expect(menu.textContent).not.toContain("chat.archiveSession");
    const manage = [...menu.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("leader.manage"))!;
    await act(async () => manage.click());
    expect(useLeaderStore.getState().managing).toEqual({ engine: "codex", sessionId: "child", workspacePath: "/branches" });
  });
});

function deps(): EngineEventDeps {
  return { set: useChatStore.setState, get: useChatStore.getState, drainQueue: () => {}, markUnseenIfBackground: () => {}, upsertSessionMeta: (meta) => upsertSessionMetaInto(useChatStore.setState, meta) };
}
describe("native-managed background events", () => {
  it("adopts two same-engine children without taking a foreground draft or opening tabs", () => {
    const draft = { ...EMPTY_SESSION, messages: [{ seq: 1, role: "user", text: "my unsent task", ts: null }] };
    const active = { engine: "codex", sessionId: null, workspacePath: "/foreground" };
    useChatStore.setState({ active, openTabs: [active], bySession: { "new:codex:/foreground": draft } });
    const events = ["one", "two"].map((id) => ({ engine: "codex", sessionId: id, runId: `background-${id}`, seq: 1, kind: "session" as const, data: id,
      leader: { branchId: `branch-${id}`, workspacePath: "/branches", title: id, assignment: `任务 ${id} 🚀` } }));
    handleEngineEvents(events, deps()); handleEngineEvents(events, deps());
    const state = useChatStore.getState();
    expect(state.active).toBe(active); expect(state.openTabs).toEqual([active]); expect(state.bySession["new:codex:/foreground"]).toBe(draft);
    expect(state.bySession["codex/one"].messages.map((m) => m.text)).toEqual(["任务 one 🚀"]);
    expect(state.bySession["codex/two"].messages.map((m) => m.text)).toEqual(["任务 two 🚀"]);
    expect(state.sessions.every((m) => m.workspacePath === "/branches")).toBe(true);
    handleEngineEvents([{ ...events[0], kind: "delta", data: "中文 👨‍👩‍👧‍👦" }, { ...events[0], kind: "done", data: { usage: null } }], deps());
    expect(useChatStore.getState().bySession["codex/one"].messages.at(-1)?.text).toBe("中文 👨‍👩‍👧‍👦");
    expect(useChatStore.getState().bySession["codex/one"].streaming).toBe(false);
  });
  it("adopts an early delta before the session event and retains it through assignment/error", () => {
    const event = { engine: "claude", sessionId: "early", runId: "early-run", seq: 1, kind: "delta" as const, data: "partial",
      leader: { branchId: "early-branch", workspacePath: "/branches", title: "early" } };
    handleEngineEvents([event, { ...event, kind: "session", data: "early", leader: { ...event.leader, assignment: "task" } }, { ...event, kind: "error", data: "failure" }], deps());
    expect(useChatStore.getState().bySession["claude/early"].messages.map((m) => m.text)).toContain("partial");
    expect(useChatStore.getState().bySession["claude/early"].error).toBe("failure");
  });
  it("rejects a native reclaimed event before touching a draft", () => {
    handleEngineEvents([{ engine: "codex", sessionId: "dead", runId: "dead-run", seq: 1, kind: "session", data: "dead", leader: { branchId: "dead", workspacePath: "/branches", title: "dead", reclaimed: true } }], deps());
    expect(useChatStore.getState().bySession).toEqual({}); expect(useChatStore.getState().sessions).toEqual([]);
  });
  it("ignores a native rejected identity without changing an unrelated draft", () => {
    const draft = { ...EMPTY_SESSION };
    useChatStore.setState({ bySession: { "new:codex:/foreground": draft } });
    handleEngineEvents([{ engine: "codex", sessionId: "forged", runId: "forged-run", seq: 1, kind: "session", data: "forged",
      leader: { branchId: "forged", workspacePath: "/branches", title: "forged", identityRejected: true } }], deps());
    expect(useChatStore.getState().bySession).toEqual({ "new:codex:/foreground": draft });
    expect(useChatStore.getState().sessions).toEqual([]);
  });
  it("hydrates managed optimistic history after stability without replacing deltas during a history race", async () => {
    const key = "codex/hydrating";
    leaderHistoryLoaded(key);
    handleEngineEvents([{ engine: "codex", sessionId: "hydrating", runId: "hydrating-run", seq: 1, kind: "session", data: "hydrating",
      leader: { branchId: "hydrating-branch", workspacePath: "/branches", title: "hydrating", assignment: "task" } }], deps());
    let state = useChatStore.getState();
    const observers = new Set<() => void>();
    const set = (patch: Partial<ChatStore> | ((s: ChatStore) => Partial<ChatStore>)) => { state = { ...state, ...(typeof patch === "function" ? patch(state) : patch) }; [...observers].forEach(fn => fn()); };
    const history: SessionPage = { messages: [{ seq: 1, role: "user", text: "task", ts: null }, { seq: 2, role: "assistant", text: "final", ts: null }], subagentHistory: [], nextBefore: null };
    const load = vi.fn(async () => history);
    const teardowns: Array<() => void> = [];
    const actions = createSessionActions({ get: () => state, set, subscribe: fn => { observers.add(fn); return () => { observers.delete(fn); }; },
      loadHistoryPage: load, eventTeardowns: teardowns, activateTab: () => {}, removeTab: () => {}, forgetClosedTab: () => {}, drainQueue: () => {}, markUnseenIfBackground: () => {} });
    try {
      await actions.selectSession("codex", "hydrating", "/branches", { background: true });
      expect(load).not.toHaveBeenCalled();
      expect(state.active).toBeNull();
      set(s => ({ bySession: { ...s.bySession, [key]: { ...s.bySession[key], streaming: false } } }));
      await vi.waitFor(() => expect(state.bySession[key].messages).toBe(history.messages));
      expect(state.bySession[key].messages.filter(m => m.role === "user")).toHaveLength(1);
    } finally { teardowns.forEach(off => off()); }
  });
});

describe("parent management and lifecycle", () => {
  it("preserves pending fallback drafts and composer overrides through normal activation", async () => {
    const dead = branch("pending-fallback-child");
    const before = { leaders: [parent], branches: [dead] };
    useLeaderStore.setState({ snapshot: before });
    const survivor = { engine: "claude", sessionId: null, workspacePath: "/foreground", model: "draft-model", effort: "high" };
    const active = { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath };
    const cached = { ...EMPTY_SESSION, activeModel: "draft-model", activeEffort: "high" };
    useChatStore.setState({ active, openTabs: [survivor, active], bySession: { "new:claude:/foreground": cached }, drafts: { "new:claude:/foreground": "draft text" } });
    vi.mocked(invoke).mockResolvedValue(before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    const activated = vi.fn(); const offActivated = pluginBus.on(SESSION_ACTIVATED_TOPIC, activated);
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
      expect(useChatStore.getState().active).toBe(survivor);
      expect(useChatStore.getState().activeEngine).toBe("claude");
      expect(useChatStore.getState().bySession["new:claude:/foreground"]).toBe(cached);
      expect(useChatStore.getState().drafts["new:claude:/foreground"]).toBe("draft text");
      expect(activated).toHaveBeenCalledExactlyOnceWith({ engine: "claude", sessionId: null });
      expect(ipc.loadSessionPage).not.toHaveBeenCalled();
    } finally { offActivated(); off(); }
  });

  it("does not reload or announce a surviving active tab when reclaiming a background branch", async () => {
    const dead = branch("background-reclaim-child");
    const before = { leaders: [parent], branches: [dead] };
    useLeaderStore.setState({ snapshot: before });
    const survivor = { engine: "claude", sessionId: "active-survivor", workspacePath: "/branches" };
    const cached = { ...EMPTY_SESSION, messages: [{ seq: 1, role: "assistant", text: "cached history", ts: null }] };
    useChatStore.setState({ active: survivor, openTabs: [survivor, { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }], bySession: { "claude/active-survivor": cached } });
    vi.mocked(invoke).mockResolvedValue(before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    const activated = vi.fn(); const offActivated = pluginBus.on(SESSION_ACTIVATED_TOPIC, activated);
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
      expect(useChatStore.getState().active).toBe(survivor);
      expect(useChatStore.getState().bySession["claude/active-survivor"]).toBe(cached);
      expect(activated).not.toHaveBeenCalled();
      expect(ipc.loadSessionPage).not.toHaveBeenCalled();
    } finally { offActivated(); off(); }
  });

  it("activates a cold surviving tab once after reclaiming every generation", async () => {
    const dead = branch("cold-child"), grandchild = branch("cold-grandchild", "claude", dead.sessionId!, dead.engine);
    const before = { leaders: [parent], branches: [dead, grandchild] };
    useLeaderStore.setState({ snapshot: before });
    const survivor = { engine: "claude", sessionId: "cold-survivor", workspacePath: "/branches", model: "saved-model" };
    const active = { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath };
    useChatStore.setState({ active, openTabs: [survivor, active, { engine: grandchild.engine, sessionId: grandchild.sessionId, workspacePath: grandchild.workspacePath }], drafts: { "claude/cold-survivor": "unsent draft" } });
    let resolve!: (page: SessionPage) => void;
    vi.mocked(ipc.loadSessionPage).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    vi.mocked(invoke).mockResolvedValue(before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    const activated = vi.fn(); const offActivated = pluginBus.on(SESSION_ACTIVATED_TOPIC, activated);
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
      expect(ipc.loadSessionPage).toHaveBeenCalledExactlyOnceWith("claude", "cold-survivor", 100);
      expect(useChatStore.getState().active).toMatchObject(survivor);
      expect(useChatStore.getState().activeEngine).toBe("claude");
      expect(useChatStore.getState().openTabs).toHaveLength(1);
      expect(useChatStore.getState().bySession["claude/cold-survivor"].loading).toBe(true);
      expect(useChatStore.getState().drafts["claude/cold-survivor"]).toBe("unsent draft");
      expect(activated).toHaveBeenCalledExactlyOnceWith({ engine: "claude", sessionId: "cold-survivor" });
      const messages: SessionPage["messages"] = [{ seq: 1, role: "assistant", text: "restored 中文 🚀", ts: null }];
      resolve({ messages, subagentHistory: [], nextBefore: null });
      await vi.waitFor(() => expect(useChatStore.getState().bySession["claude/cold-survivor"].messages).toBe(messages));
      expect(useChatStore.getState().bySession["claude/cold-survivor"].loading).toBe(false);
    } finally { offActivated(); off(); }
  });

  it("does not resurrect a reclaimed fallback when its slow history resolves", async () => {
    const first = branch("slow-first"), fallback = branch("slow-fallback", "claude");
    const before = { leaders: [parent], branches: [first, fallback] };
    useLeaderStore.setState({ snapshot: before });
    const toTab = (b: LeaderBranch) => ({ engine: b.engine, sessionId: b.sessionId, workspacePath: b.workspacePath });
    useChatStore.setState({ active: toTab(first), openTabs: [toTab(first), toTab(fallback)] });
    let resolve!: (page: SessionPage) => void;
    vi.mocked(ipc.loadSessionPage).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    vi.mocked(invoke).mockResolvedValue(before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    const activated = vi.fn(); const offActivated = pluginBus.on(SESSION_ACTIVATED_TOPIC, activated);
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [fallback] } });
      expect(ipc.loadSessionPage).toHaveBeenCalledExactlyOnceWith("claude", "slow-fallback", 100);
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
      expect(useChatStore.getState().active).toBeNull();
      expect(activated).toHaveBeenLastCalledWith({ engine: null, sessionId: null });
      resolve({ messages: [{ seq: 1, role: "assistant", text: "late history", ts: null }], subagentHistory: [], nextBefore: null });
      await new Promise(done => setTimeout(done, 0));
      expect(useChatStore.getState().bySession["claude/slow-fallback"]).toBeUndefined();
      expect(useChatStore.getState().openTabs).toEqual([]);
      expect(useChatStore.getState().active).toBeNull();
    } finally { offActivated(); off(); }
  });

  it("keeps a later user selection while a fallback history read finishes", async () => {
    const dead = branch("switch-race-child");
    const before = { leaders: [parent], branches: [dead] };
    useLeaderStore.setState({ snapshot: before });
    const survivor = { engine: "claude", sessionId: "switch-race-survivor", workspacePath: "/branches" };
    useChatStore.setState({ active: { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }, openTabs: [survivor, { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }] });
    let resolve!: (page: SessionPage) => void;
    vi.mocked(ipc.loadSessionPage).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    vi.mocked(invoke).mockResolvedValue(before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
      useChatStore.getState().focusTab("codex", null, "/new-selection");
      const selected = useChatStore.getState().active;
      const messages: SessionPage["messages"] = [{ seq: 1, role: "assistant", text: "slow history", ts: null }];
      resolve({ messages, subagentHistory: [], nextBefore: null });
      await vi.waitFor(() => expect(useChatStore.getState().bySession["claude/switch-race-survivor"].messages).toBe(messages));
      expect(useChatStore.getState().active).toBe(selected);
      expect(useChatStore.getState().activeEngine).toBe("codex");
    } finally { off(); }
  });

  it("reuses warm history and preserved model metadata for an explicitly reclaimed branch", async () => {
    const dead = branch("warm-reclaim-child");
    const before = { leaders: [parent], branches: [dead] };
    useLeaderStore.setState({ snapshot: before });
    const survivor = { engine: "claude", sessionId: "warm-survivor", workspacePath: "/branches", model: "tab-model" };
    const cached = { ...EMPTY_SESSION, activeModel: "session-model", activeEffort: "high", messages: [{ seq: 1, role: "assistant", text: "warm history", ts: null }] };
    useChatStore.setState({ active: { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }, openTabs: [survivor, { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }], bySession: { "claude/warm-survivor": cached } });
    vi.mocked(invoke).mockResolvedValue(before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [{ ...dead, state: "reclaimed" }] } });
      expect(useChatStore.getState().active).toMatchObject(survivor);
      expect(useChatStore.getState().bySession["claude/warm-survivor"]).toBe(cached);
      expect(ipc.loadSessionPage).not.toHaveBeenCalled();
    } finally { off(); }
  });

  it("keeps a failed fallback history load visible and allows normal retry", async () => {
    const dead = branch("failed-fallback-child");
    const before = { leaders: [parent], branches: [dead] };
    useLeaderStore.setState({ snapshot: before });
    const survivor = { engine: "claude", sessionId: "failed-survivor", workspacePath: "/branches" };
    useChatStore.setState({ active: { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }, openTabs: [survivor, { engine: dead.engine, sessionId: dead.sessionId, workspacePath: dead.workspacePath }] });
    vi.mocked(ipc.loadSessionPage).mockRejectedValueOnce(new Error("history unavailable"));
    vi.mocked(invoke).mockImplementation(async command => command === "host_chat_is_running" ? false : before);
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    try {
      useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
      await vi.waitFor(() => expect(useChatStore.getState().bySession["claude/failed-survivor"].error).toContain("history unavailable"));
      expect(useChatStore.getState().active).toMatchObject(survivor);
      expect(useChatStore.getState().bySession["claude/failed-survivor"].loading).toBe(false);
      await useChatStore.getState().selectSession(survivor.engine, survivor.sessionId, survivor.workspacePath);
      expect(ipc.loadSessionPage).toHaveBeenCalledTimes(2);
      expect(useChatStore.getState().bySession["claude/failed-survivor"].error).toBeNull();
    } finally { off(); }
  });

  it("real parent management lists direct children only and renews with that parent", async () => {
    useLeaderStore.setState({ managing: parent });
    await act(async () => root.render(<LeaderManagementHost />));
    const dialog = document.body.querySelector('[role="dialog"]')!;
    expect(dialog.textContent).toContain("task-child");
    expect(dialog.textContent).not.toContain("task-grandchild");
    vi.mocked(invoke).mockResolvedValueOnce(branch("child")).mockResolvedValueOnce(snapshot());
    const renew = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("leader.renew"))!;
    await act(async () => renew.click());
    expect(invoke).toHaveBeenCalledWith("leader_branch_action", { parentEngine: "claude", parentSessionId: "root", workspacePath: "/branches", branchId: "child", action: "renew", ttlSeconds: 1800 });
  });
  it("rejects sibling/self branch actions before invoking IPC", async () => {
    await expect(useLeaderStore.getState().act({ engine: "codex", sessionId: "child", workspacePath: "/branches" }, "child", "reclaim")).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
  it("sends the chosen direct parent identity and configurable renewal", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(branch("child")).mockResolvedValueOnce(snapshot());
    await useLeaderStore.getState().act(parent, "child", "renew", 2400);
    expect(invoke).toHaveBeenNthCalledWith(1, "leader_branch_action", { parentEngine: "claude", parentSessionId: "root", workspacePath: "/branches", branchId: "child", action: "renew", ttlSeconds: 2400 });
  });
  it("keeps branch outcome and error after failed reclaim for retry", async () => {
    const before = useLeaderStore.getState().snapshot;
    vi.mocked(invoke).mockRejectedValueOnce(new Error("transcript deletion failed"));
    await expect(useLeaderStore.getState().act(parent, "child", "reclaim")).rejects.toThrow("transcript deletion failed");
    expect(useLeaderStore.getState().snapshot).toBe(before);
    expect(useLeaderStore.getState().error).toContain("transcript deletion failed");
    expect(useLeaderStore.getState().busy).toBe(false);
  });
  it("retires a successful reclaimed subtree even when its follow-up snapshot fails", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ ...branch("child"), state: "reclaimed" }).mockRejectedValueOnce(new Error("snapshot unavailable"));
    await useLeaderStore.getState().act(parent, "child", "reclaim");
    expect(useLeaderStore.getState().snapshot.branches.some(b => b.id === "grandchild")).toBe(false);
    expect(useLeaderStore.getState().error).toContain("snapshot unavailable");
  });
  it("cleans reclaimed cache/tabs and discards already buffered output plus generic late events", async () => {
    const dead = branch("retired");
    useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [dead] } });
    const tab = { engine: "codex", sessionId: "retired", workspacePath: "/branches" };
    useChatStore.setState({ active: tab, openTabs: [tab], bySession: { "codex/retired": { ...EMPTY_SESSION } } });
    vi.mocked(invoke).mockResolvedValue({ leaders: [parent], branches: [dead] });
    const off = startLeaderRuntime(); await Promise.resolve(); await Promise.resolve();
    handleEngineEvents([{ engine: "codex", sessionId: "retired", runId: "retired-run", seq: 1, kind: "delta", data: "buffer", leader: { branchId: "retired", workspacePath: "/branches", title: "retired" } }], deps());
    useLeaderStore.setState({ snapshot: { leaders: [parent], branches: [] } });
    handleEngineEvents([{ engine: "codex", sessionId: "retired", runId: "retired-run", seq: 2, kind: "delta", data: "late" }], deps());
    expect(useChatStore.getState().openTabs).toEqual([]); expect(useChatStore.getState().bySession["codex/retired"]).toBeUndefined();
    expect(runRouting.has("retired-run")).toBe(false); off();
  });
  it("removes a listener resolving after StrictMode cleanup", async () => {
    let resolve!: (off: () => void) => void;
    const lateOff = vi.fn();
    vi.mocked(listen).mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    const off = startLeaderRuntime(); off(); resolve(lateOff); await Promise.resolve();
    expect(lateOff).toHaveBeenCalledOnce(); expect(invoke).not.toHaveBeenCalled();
  });
});
