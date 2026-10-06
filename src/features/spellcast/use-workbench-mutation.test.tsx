import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@/lib/transport", () => ({ invoke }));
import { useWorkbenchMutation } from "./use-workbench-mutation";
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
describe("controlled writes", () => {
  let root: Root; let container: HTMLDivElement; let actions: ReturnType<typeof useWorkbenchMutation>; const applied = vi.fn();
  function Host() { actions = useWorkbenchMutation(applied); return <div>{actions.pending}{actions.error?.code}</div>; }
  beforeEach(() => { invoke.mockReset(); applied.mockReset(); localStorage.clear(); container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container); });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); localStorage.clear(); });
  async function mount() { await act(async () => root.render(<Host />)); }
  const bubble = { op: "bubble_create" as const, fields: { tease: "显式测试" } };
  it("one request ID is preserved before a write and concurrent clicks cannot duplicate it", async () => {
    let resolve: (value: unknown) => void = () => {};
    invoke.mockReturnValue(new Promise(value => { resolve = value; })); await mount();
    await act(async () => { void actions.send(bubble); void actions.send(bubble); });
    expect(invoke).toHaveBeenCalledTimes(1);
    const id = invoke.mock.calls[0][1].request.requestId;
    expect(localStorage.getItem("ccgui.spellcast.pending:v1")).toBe(id);
    await act(async () => resolve({ ok: true, data: { outcome: "accepted" } }));
    expect(applied).toHaveBeenCalledOnce(); expect(localStorage.getItem("ccgui.spellcast.pending:v1")).toBeNull();
  });
  it("lost response, navigation and reload never resend an uncertain bubble", async () => {
    invoke.mockRejectedValue(new Error("synthetic upstream secret")); await mount(); await act(async () => actions.send(bubble));
    expect(actions.error?.outcomeUnknown).toBe(true); const retained = actions.pending;
    await act(async () => { root.unmount(); root = createRoot(container); root.render(<Host />); });
    expect(actions.pending).toBe(retained); expect(invoke).toHaveBeenCalledTimes(1);
    await act(async () => actions.send(bubble)); expect(invoke).toHaveBeenCalledTimes(1); expect(container.textContent).not.toContain("synthetic upstream secret");
  });
  it("an oversized Canvas response retains pending across reload and receipt lookup without resending", async () => {
    const canvas = { op: "canvas_batch" as const, reads: [], operations: [{ op: "create" as const, id: "synthetic-text", content: { type: "text" as const, title: "Synthetic", text: "Synthetic" } }] };
    invoke.mockImplementation(async (_command, args) => ({ ok: false, error: {
      code: "response_too_large", requestId: args.request.requestId, retryable: false, outcomeUnknown: true,
    } }));
    await mount();
    await act(async () => actions.send(canvas));
    const id = actions.pending;
    expect(id).toBeTruthy();
    expect(actions.error?.code).toBe("response_too_large");
    expect(applied).not.toHaveBeenCalled();
    await act(async () => { root.unmount(); root = createRoot(container); root.render(<Host />); });
    expect(actions.pending).toBe(id);
    expect(actions.blocked).toBe(true);
    expect(localStorage.getItem("ccgui.spellcast.pending:v1")).toBe(id);
    invoke.mockResolvedValue({ ok: false, error: { code: "outcome_unknown", requestId: id, retryable: false, outcomeUnknown: true } });
    await act(async () => actions.check());
    await act(async () => actions.send(canvas));
    expect(actions.pending).toBe(id);
    expect(localStorage.getItem("ccgui.spellcast.pending:v1")).toBe(id);
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "spellcast_workbench_mutate")).toHaveLength(1);
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "spellcast_workbench_read")).toHaveLength(1);
    expect(applied).not.toHaveBeenCalled();
  });
  it("a revoked device during receipt lookup cannot clear an earlier uncertain write", async () => {
    invoke.mockRejectedValueOnce(new Error("disconnected")); await mount(); await act(async () => actions.send(bubble)); const id = actions.pending;
    invoke.mockResolvedValue({ ok: false, error: { code: "device_unauthorized", retryable: false, outcomeUnknown: false } });
    await act(async () => actions.check()); expect(actions.pending).toBe(id); expect(actions.error?.outcomeUnknown).toBe(true);
  });
  it("receipt storage failure keeps the pending ID even if an older server incorrectly labels it known", async () => {
    invoke.mockRejectedValueOnce(new Error("disconnected")); await mount(); await act(async () => actions.send(bubble)); const id = actions.pending;
    invoke.mockResolvedValue({ ok: false, error: { code: "ledger_unavailable", requestId: id, retryable: false, outcomeUnknown: false } });
    await act(async () => actions.check());
    expect(actions.pending).toBe(id); expect(actions.error?.outcomeUnknown).toBe(true);
    expect(localStorage.getItem("ccgui.spellcast.pending:v1")).toBe(id);
    await act(async () => actions.send(bubble));
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "spellcast_workbench_mutate")).toHaveLength(1);
  });
  it("a confirmed receipt clears the pending ID without another mutation", async () => {
    invoke.mockRejectedValueOnce(new Error("disconnected")); await mount(); await act(async () => actions.send(bubble));
    invoke.mockResolvedValue({ ok: true, data: { created: true } }); await act(async () => actions.check());
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "spellcast_workbench_mutate")).toHaveLength(1);
    expect(actions.pending).toBeNull(); expect(applied).toHaveBeenCalledOnce();
  });
  it("saving a Sigil plan submits only the edit operation, without freeze/start/dispatch", async () => {
    invoke.mockResolvedValue({ ok: true, data: {} }); await mount();
    await act(async () => actions.send({ op: "sigil_put_plan", sigilId: "plan-1", expectedRevision: 3, plan: { title: "Plan", goal: "Goal", repository: "C:/synthetic", base_ref: "", location: "in_place", worktree_path: "", materials: [], open_questions: [], steps: [] } }));
    expect(invoke).toHaveBeenCalledOnce(); expect(invoke.mock.calls[0][1].request.op).toBe("sigil_put_plan");
  });
});
