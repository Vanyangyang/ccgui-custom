import { beforeEach, describe, expect, it, vi } from "vitest";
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

describe("Sidechat isolated lifecycle", () => {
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
});
