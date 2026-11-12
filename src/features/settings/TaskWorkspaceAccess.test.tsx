import { act, StrictMode, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TaskWorkspaceAccessCatalog } from "@/lib/task-workspace-access";

const transport = vi.hoisted(() => ({ invoke: vi.fn(), isWeb: false }));
vi.mock("@/lib/transport", () => transport);
// Keep selection semantics deterministic while testing the feature, not RAC's portal.
vi.mock("@/components/base/select/select", () => ({
  Select: (props: { children: ReactNode; selectedKey: string | null; onSelectionChange: (key: string) => void;
    isDisabled: boolean; disabledKeys: string[]; "aria-label": string }) =>
    <select aria-label={props["aria-label"]} value={props.selectedKey ?? ""} disabled={props.isDisabled}
      onChange={event => props.onSelectionChange(event.target.value)} data-disabled={props.disabledKeys.join(",")}>
      <option value="" />{props.children}
    </select>,
  SelectItem: ({ id, textValue }: { id: string; textValue: string }) => <option value={id}>{textValue}</option>,
}));
import i18n from "@/lib/i18n";
import { TaskWorkspaceAccess } from "./TaskWorkspaceAccess";
import { taskWorkspaceAccess } from "@/lib/task-workspace-access";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: Root;
let unmounted: boolean;
const workspace = (id: string, fields = {}) => ({
  id, path: `G:/${id}`, label: id, available: true, reason: null,
  targetAllowed: true, targetReason: null, ...fields,
});
const pair = { id: "grant", parentWorkspaceId: "a", parentPath: "G:/a", targetWorkspaceId: "b",
  targetPath: "G:/b", createdAt: 1, available: true, reason: null };
const catalog = (grants: TaskWorkspaceAccessCatalog["grants"] = []): TaskWorkspaceAccessCatalog => ({
  workspaces: [workspace("a"), workspace("b"), workspace("reference", { targetAllowed: false, targetReason: "reference" }),
    workspace("missing", { available: false, reason: "missing" })], grants,
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const label = (key: string) => i18n.t(`settings.taskAccess${key}`);
const button = (key: string) => [...container.querySelectorAll<HTMLButtonElement>("button")].find(item => item.textContent === label(key))!;
const select = (key: string) => container.querySelector<HTMLSelectElement>(`select[aria-label="${label(key)}"]`)!;
async function choose(key: string, value: string) {
  await act(async () => { const element = select(key); element.value = value; element.dispatchEvent(new Event("change", { bubbles: true })); });
}
async function click(key: string) { await act(async () => button(key).click()); }
async function render(strict = false) { await act(async () => root.render(strict ? <StrictMode><TaskWorkspaceAccess /></StrictMode> : <TaskWorkspaceAccess />)); }
async function choosePair() { await choose("Source", "a"); await choose("Target", "b"); }
function unmount() { act(() => root.unmount()); unmounted = true; }
beforeEach(() => {
  transport.isWeb = false;
  transport.invoke.mockReset().mockResolvedValue(catalog());
  container = document.createElement("div"); document.body.appendChild(container);
  root = createRoot(container); unmounted = false;
});
afterEach(() => { if (!unmounted) unmount(); container.remove(); vi.useRealTimers(); });

describe("TaskWorkspaceAccess", () => {
  it("loads registered choices and disables unavailable, reference and same-source targets", async () => {
    await render();
    expect(transport.invoke).toHaveBeenCalledWith("list_task_workspace_access", undefined);
    expect(select("Source").dataset.disabled).toBe("missing");
    await choose("Source", "a");
    expect(select("Target").dataset.disabled).toBe("a,reference,missing");
    expect(container.textContent).toContain(label("Reference"));
    expect(container.textContent).toContain(label("Missing"));
    await choose("Target", "a");
    expect(button("Grant").disabled).toBe(true);
    await choose("Target", "reference");
    expect(button("Grant").disabled).toBe(true);
    await choose("Target", "missing");
    expect(button("Grant").disabled).toBe(true);
    await click("Grant");
    expect(transport.invoke).toHaveBeenCalledTimes(1);
  });
  it("keeps selections on native cancellation without a success check or extra read", async () => {
    await render(); await choosePair();
    vi.useFakeTimers();
    transport.invoke.mockResolvedValueOnce({ granted: false, catalog: catalog() });
    await click("Grant");
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(select("Source").value).toBe("a"); expect(select("Target").value).toBe("b");
    expect(container.textContent).toContain(label("Cancelled"));
    expect(container.textContent).not.toContain(label("Granted"));
    expect(button("Grant").querySelector(".text-notification-success-foreground")?.classList.contains("opacity-0")).toBe(true);
    expect(transport.invoke).toHaveBeenCalledTimes(2);
    expect(transport.invoke).toHaveBeenLastCalledWith("grant_task_workspace_access", { request: { parentWorkspaceId: "a", targetWorkspaceId: "b" } });
  });
  it("reads back successful grants and prevents duplicate valid pairs", async () => {
    await render(); await choosePair();
    transport.invoke.mockResolvedValueOnce({ granted: true, catalog: catalog([pair]) }).mockResolvedValueOnce(catalog([pair]));
    await click("Grant");
    expect(transport.invoke).toHaveBeenLastCalledWith("list_task_workspace_access", undefined);
    expect(container.textContent).toContain("G:/a → G:/b");
    expect(container.textContent).toContain(label("Granted"));
    expect(button("Grant").disabled).toBe(true);
  });
  it.each(["read failure", "missing grant"])("does not claim verified success on %s", async failure => {
    await render(); await choosePair();
    transport.invoke.mockResolvedValueOnce({ granted: true, catalog: catalog([pair]) });
    if (failure === "read failure") transport.invoke.mockRejectedValueOnce(new Error("read failed"));
    else transport.invoke.mockResolvedValueOnce(catalog());
    await click("Grant");
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(container.textContent).not.toContain(label("Granted"));
    expect(select("Target").value).toBe("b");
  });
  it("revokes expired grants and replaces the catalog with the native result", async () => {
    transport.invoke.mockResolvedValueOnce(catalog([{ ...pair, available: false, reason: "changed" }]));
    await render();
    expect(container.textContent).toContain(label("Changed"));
    transport.invoke.mockResolvedValueOnce(catalog());
    await click("Revoke");
    expect(transport.invoke).toHaveBeenLastCalledWith("revoke_task_workspace_access", { grantId: "grant" });
    expect(container.textContent).not.toContain("G:/a → G:/b");
    expect(container.textContent).toContain(label("Revoked"));
  });
  it("deduplicates grants, revokes and refreshes while requests are pending", async () => {
    await render(); await choosePair();
    const grant = deferred<{ granted: boolean; catalog: TaskWorkspaceAccessCatalog }>();
    transport.invoke.mockReturnValueOnce(grant.promise);
    await act(async () => { button("Grant").click(); button("Grant").click(); button("Refresh").click(); });
    expect(transport.invoke).toHaveBeenCalledTimes(2);
    await act(async () => grant.resolve({ granted: false, catalog: catalog([pair]) }));
    const revoke = deferred<TaskWorkspaceAccessCatalog>();
    transport.invoke.mockReturnValueOnce(revoke.promise);
    await act(async () => { button("Revoke").click(); button("Revoke").click(); });
    expect(transport.invoke).toHaveBeenCalledTimes(3);
    await act(async () => revoke.resolve(catalog()));
    const refresh = deferred<TaskWorkspaceAccessCatalog>();
    transport.invoke.mockReturnValueOnce(refresh.promise);
    await act(async () => { button("Refresh").click(); button("Refresh").click(); });
    expect(transport.invoke).toHaveBeenCalledTimes(4);
    await act(async () => refresh.resolve(catalog()));
  });
  it("renders only known reason text and reports catalog errors with retry", async () => {
    transport.invoke.mockRejectedValueOnce(new Error("catalog failed"));
    await render(); expect(container.textContent).toContain("catalog failed");
    transport.invoke.mockResolvedValueOnce({ workspaces: [workspace("x", { available: false, reason: "raw-secret-code" })], grants: [] });
    await click("Refresh");
    expect(container.textContent).not.toContain("catalog failed");
    expect(container.textContent).not.toContain("raw-secret-code");
    expect(container.textContent).toContain(label("Unavailable"));
  });
  it("ignores stale effect reads after StrictMode restarts", async () => {
    const old = deferred<TaskWorkspaceAccessCatalog>();
    transport.invoke.mockReturnValueOnce(old.promise).mockResolvedValue(catalog([pair]));
    await render(true);
    await act(async () => old.resolve(catalog()));
    expect(container.textContent).toContain("G:/a → G:/b");
  });
  it.each(["list", "grant", "refresh", "revoke"])("ignores late %s completion after unmount and cleans feedback timers", async stage => {
    vi.useFakeTimers();
    const late = deferred<unknown>();
    if (stage === "list") transport.invoke.mockReturnValueOnce(late.promise);
    else transport.invoke.mockResolvedValueOnce(catalog(stage === "revoke" ? [pair] : []));
    await render();
    if (stage !== "list") {
      if (stage === "grant") await choosePair();
      transport.invoke.mockReturnValueOnce(late.promise);
      await click(stage === "grant" ? "Grant" : stage === "revoke" ? "Revoke" : "Refresh");
    }
    const calls = transport.invoke.mock.calls.length;
    unmount();
    await act(async () => late.resolve(stage === "grant" ? { granted: true, catalog: catalog([pair]) } : catalog()));
    expect(container.textContent).toBe("");
    expect(transport.invoke).toHaveBeenCalledTimes(calls);
    expect(vi.getTimerCount()).toBe(0);
  });
  it("does not call permission IPC on the web, including through the wrapper", async () => {
    transport.isWeb = true;
    await render();
    expect(container.textContent).toContain(label("LocalOnly"));
    expect(container.querySelector("select")).toBeNull();
    await expect(taskWorkspaceAccess.list()).rejects.toThrow("local desktop");
    await expect(taskWorkspaceAccess.grant("a", "b")).rejects.toThrow("local desktop");
    await expect(taskWorkspaceAccess.revoke("grant")).rejects.toThrow("local desktop");
    expect(transport.invoke).not.toHaveBeenCalled();
  });
});
