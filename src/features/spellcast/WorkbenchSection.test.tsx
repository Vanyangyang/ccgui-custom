import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ApiReply, WorkbenchStatus } from "./workbench-api";

const { invoke, listen, legacyMount, transport } = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), legacyMount: vi.fn(), transport: { web: false } }));
vi.mock("@/lib/transport", () => ({ invoke, listen, get isWeb() { return transport.web; } }));
vi.mock("./SpellcastSection", () => ({
  SpellcastSection: () => { legacyMount(); return <div>legacy reader</div>; },
  ProjectWorkbench: () => <div>project reader</div>,
}));
vi.mock("./CanvasWorkbench", () => ({ default: ({ mutation }: { mutation: {
  blocked: boolean; send: (request: unknown) => Promise<unknown>;
} }) => <button data-editor disabled={mutation.blocked} onClick={() => void mutation.send({ op: "canvas_batch", reads: [], operations: [] })}>mock Canvas editor</button> }));

import i18n from "@/lib/i18n";
import { SpellcastSection } from "./WorkbenchSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const PENDING_KEY = "ccgui.spellcast.pending:v1";
const success = (data: WorkbenchStatus): ApiReply<WorkbenchStatus> => ({ ok: true, data });
const failure = (code: string) => ({ ok: false, error: { code, retryable: false, outcomeUnknown: false } });
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
let container: HTMLDivElement;
let root: Root;
let status: WorkbenchStatus;
let listeners: Set<() => void>;
const toggle = () => container.querySelector<HTMLInputElement>('input[role="switch"]')!;
const editor = () => container.querySelector("[data-editor]");
const button = (key: string) => Array.from(container.querySelectorAll("button")).find(node => node.textContent?.includes(i18n.t(key)))!;
const mount = async () => { await act(async () => root.render(<SpellcastSection />)); };
const click = async (node: HTMLElement) => { await act(async () => node.click()); };
const notifySettings = async () => { await act(async () => { for (const callback of listeners) callback(); }); };

beforeEach(() => {
  transport.web = false;
  vi.useRealTimers();
  localStorage.clear();
  status = { enabled: true, connected: true, environmentDisabled: false, recordWriteAvailable: false, sigilWriteAvailable: false };
  listeners = new Set();
  legacyMount.mockReset();
  listen.mockReset().mockImplementation(async (_name: string, callback: () => void) => {
    listeners.add(callback);
    return () => listeners.delete(callback);
  });
  invoke.mockReset().mockImplementation(async (command: string, args?: { enabled: boolean }) => {
    if (command === "spellcast_workbench_status") return success({ ...status });
    if (command === "spellcast_workbench_set_enabled") {
      status = { ...status, enabled: args!.enabled, connected: args!.enabled && status.connected, environmentDisabled: false };
      return success({ ...status });
    }
    if (command === "spellcast_workbench_mutate" || command === "spellcast_workbench_read") return { ok: true, data: {} };
    throw new Error(`Unexpected command: ${command}`);
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
});

describe("Spellcast connection manager", () => {
  it.each(["running", "paused"])("carries the displayed executor epoch and respects %s state", async state => {
    status.sigilClaimAvailable=true; status.sigilRunAvailable=true;
    const original=invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command,args) => {
      if(command==="spellcast_workbench_read") {
        if(args.request.op==="sigils") return {ok:true,data:{sigils:[{id:"transfer",title:"Synthetic transfer",state,revision:8,steps:1}]}};
        if(args.request.op==="sigil") return {ok:true,data:{sigil:{id:"transfer",state,revision:8,executor_epoch:9,plan:{title:"Synthetic transfer",steps:[{id:"next",title:"Next"}]}},lights:{next:"ready"}}};
      }
      return original(command,args);
    });
    await mount(); await click(button("spellcast.workbench.sigils"));
    await click(Array.from(container.querySelectorAll("button")).find(node=>node.textContent?.includes("Synthetic transfer"))!);
    expect(button("spellcast.workbench.claimSigil")).toBeTruthy();
    const advance=button("spellcast.workbench.advanceStep");
    if(state==="paused") {expect(advance).toBeUndefined();return;}
    await click(advance);
    const sent=invoke.mock.calls.find(([command])=>command==="spellcast_workbench_mutate")!;
    expect(sent[1].request).toMatchObject({op:"sigil_start_step",sigilId:"transfer",stepId:"next",executorEpoch:9});
  });
  it("keeps native pin and unpin controls outside the web UI", async () => {
    transport.web = true; status.pinned = true; status.writeState = "grant_required";
    await mount();
    expect(button("spellcast.workbench.pinInstallation")).toBeUndefined();
    expect(button("spellcast.workbench.unpinInstallation")).toBeUndefined();
    expect(invoke.mock.calls).toEqual([["spellcast_workbench_status"]]);
    expect(container.textContent).toContain(i18n.t("spellcast.workbenchErrors.grant_required"));
  });

  it("shows remote claim/advance capability copy when scopes are granted over web", async () => {
    transport.web = true;
    status = { ...status, recordWriteAvailable: false, sigilWriteAvailable: false, sigilClaimAvailable: true, sigilRunAvailable: true, pinned: true, writeState: "granted" };
    await mount();
    expect(button("spellcast.workbench.pinInstallation")).toBeUndefined();
    expect(container.textContent).toContain(i18n.t("spellcast.workbench.remoteLifecycle"));
    expect(container.textContent).not.toContain(i18n.t("spellcast.workbench.noExecution"));
  });

  it("native confirmation cancellation reloads availability without granting or saving", async () => {
    status.pinned = true; status.writeState = "grant_required";
    invoke.mockImplementation(async command => command === "spellcast_workbench_status" ? success({ ...status }) : false);
    await mount();
    await click(button("spellcast.workbench.pinInstallation"));
    await click(button("spellcast.workbench.unpinInstallation"));
    expect(invoke.mock.calls.map(([command]) => command)).toEqual(["spellcast_workbench_status", "spellcast_native_pin", "spellcast_workbench_status", "spellcast_native_unpin", "spellcast_workbench_status"]);
    expect(status.recordWriteAvailable).toBe(false);
    expect(status.sigilWriteAvailable).toBe(false);
  });

  it("discarded native confirmation cannot reload after unmount", async () => {
    const confirmation = deferred<boolean>();
    invoke.mockImplementation(command => command === "spellcast_workbench_status" ? Promise.resolve(success({ ...status })) : confirmation.promise);
    await mount(); await click(button("spellcast.workbench.pinInstallation"));
    await act(async () => root.unmount()); root = createRoot(container);
    await act(async () => confirmation.resolve(true));
    expect(invoke.mock.calls.map(([command]) => command)).toEqual(["spellcast_workbench_status", "spellcast_native_pin"]);
  });
  it("uses the backend default enabled preference and only reads status at mount", async () => {
    await mount();
    expect(toggle().checked).toBe(true);
    expect(editor()).not.toBeNull();
    expect(invoke.mock.calls).toEqual([["spellcast_workbench_status"]]);
    expect(listen).toHaveBeenCalledWith("settings://changed", expect.any(Function));
    expect(container.textContent).toContain(i18n.t("spellcast.workbench.connectionLifecycle"));
  });

  it("persists close and reopen, restores after remount, and never mounts the legacy fallback", async () => {
    await mount();
    await click(toggle());
    expect(invoke).toHaveBeenLastCalledWith("spellcast_workbench_set_enabled", { enabled: false });
    expect(toggle().checked).toBe(false);
    expect(editor()).toBeNull();
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount();
    expect(toggle().checked).toBe(false);
    status.connected = true;
    await click(toggle());
    expect(invoke).toHaveBeenLastCalledWith("spellcast_workbench_set_enabled", { enabled: true });
    expect(toggle().checked).toBe(true);
    expect(editor()).not.toBeNull();
    expect(legacyMount).not.toHaveBeenCalled();
    expect(invoke.mock.calls.every(([command]) => ["spellcast_workbench_status", "spellcast_workbench_set_enabled"].includes(command))).toBe(true);
  });

  it("keeps the switch usable offline and reconnects without service or model commands", async () => {
    status.connected = false;
    status.connectionError = "unavailable";
    await mount();
    expect(toggle().disabled).toBe(false);
    expect(toggle().checked).toBe(true);
    expect(editor()).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(i18n.t("spellcast.errors.unavailable"));
    status.connected = true;
    status.connectionError = undefined;
    await click(button("spellcast.workbench.reconnect"));
    expect(editor()).not.toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    await click(toggle());
    expect(toggle().checked).toBe(false);
    expect(invoke.mock.calls.map(([command]) => command)).toEqual(["spellcast_workbench_status", "spellcast_workbench_status", "spellcast_workbench_set_enabled"]);
  });

  it("does not show a reconnect success check when the service remains offline", async () => {
    vi.useFakeTimers();
    status.connected = false;
    await mount();
    await click(button("spellcast.workbench.reconnect"));
    await act(async () => vi.advanceTimersByTime(650));
    expect(button("spellcast.workbench.reconnect").querySelector(".lucide-check")?.getAttribute("class")).toContain("opacity-0");
    expect(editor()).toBeNull();
  });

  it("allows an explicit on preference to override the legacy environment disable", async () => {
    status = { ...status, enabled: false, connected: false, environmentDisabled: true };
    await mount();
    expect(toggle().disabled).toBe(false);
    expect(container.textContent).toContain(i18n.t("spellcast.workbench.environmentDisabled"));
    await click(toggle());
    expect(toggle().checked).toBe(true);
    expect(container.textContent).not.toContain(i18n.t("spellcast.workbench.environmentDisabled"));
    expect(editor()).toBeNull();
  });

  it("keeps the saved selection until persistence finishes and blocks duplicate saves", async () => {
    await mount();
    const save = deferred<ApiReply<WorkbenchStatus>>();
    invoke.mockReturnValueOnce(save.promise);
    await click(toggle());
    expect(toggle().checked).toBe(true);
    expect(toggle().disabled).toBe(true);
    expect(editor()).toBeNull();
    await click(toggle());
    expect(invoke.mock.calls.filter(([command]) => command === "spellcast_workbench_set_enabled")).toHaveLength(1);
    await act(async () => save.resolve(success({ ...status, enabled: false, connected: false })));
    expect(toggle().checked).toBe(false);
    expect(toggle().disabled).toBe(false);
  });

  it("preserves the saved selection after failure and localizes errors without upstream text", async () => {
    await mount();
    invoke.mockRejectedValueOnce(new Error("sensitive upstream body"));
    await click(toggle());
    expect(toggle().checked).toBe(true);
    expect(editor()).not.toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(i18n.t("spellcast.workbench.connectionSaveFailed"));
    expect(container.textContent).not.toContain("sensitive upstream body");
    invoke.mockResolvedValueOnce(failure("invalid_config"));
    await click(toggle());
    expect(toggle().disabled).toBe(true);
    expect(editor()).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(i18n.t("spellcast.errors.invalid_config"));
  });

  it("shows an unavailable switch on corrupt configuration without falling back or writing", async () => {
    invoke.mockResolvedValueOnce(failure("invalid_config"));
    await mount();
    expect(toggle().disabled).toBe(true);
    expect(editor()).toBeNull();
    expect(legacyMount).not.toHaveBeenCalled();
    expect(invoke.mock.calls).toEqual([["spellcast_workbench_status"]]);
  });

  it("ignores a late status reply after an explicit close", async () => {
    await mount();
    const read = deferred<ApiReply<WorkbenchStatus>>();
    invoke.mockReturnValueOnce(read.promise);
    await click(button("spellcast.workbench.reconnect"));
    expect(toggle().disabled).toBe(false);
    await click(toggle());
    expect(toggle().checked).toBe(false);
    await act(async () => read.resolve(success({ ...status, enabled: true, connected: true })));
    expect(toggle().checked).toBe(false);
    expect(editor()).toBeNull();
  });

  it("reflects settings changes and postpones refresh until an active save finishes", async () => {
    await mount();
    const save = deferred<ApiReply<WorkbenchStatus>>();
    invoke.mockReturnValueOnce(save.promise);
    await click(toggle());
    await notifySettings();
    expect(invoke.mock.calls).toHaveLength(2);
    status = { ...status, enabled: false, connected: false };
    await act(async () => save.resolve(success(status)));
    expect(invoke.mock.calls).toHaveLength(3);
    expect(toggle().checked).toBe(false);
    status = { ...status, enabled: true, connected: true };
    await notifySettings();
    expect(toggle().checked).toBe(true);
    expect(editor()).not.toBeNull();
  });

  it("cleans subscriptions and ignores a save arriving after unmount", async () => {
    await mount();
    const save = deferred<ApiReply<WorkbenchStatus>>();
    invoke.mockReturnValueOnce(save.promise);
    await click(toggle());
    await act(async () => root.unmount());
    expect(listeners.size).toBe(0);
    root = createRoot(container);
    await mount();
    await act(async () => save.resolve(success({ ...status, enabled: false, connected: false })));
    expect(toggle().checked).toBe(true);
    expect(editor()).not.toBeNull();
  });

  it("unsubscribes even if listener registration finishes after unmount", async () => {
    const registration = deferred<() => void>();
    const stop = vi.fn();
    listen.mockReturnValueOnce(registration.promise);
    await mount();
    await act(async () => root.unmount());
    await act(async () => registration.resolve(stop));
    expect(stop).toHaveBeenCalledOnce();
  });

  it("retains an already sent pending write on close and offers receipt recovery after reopening", async () => {
    await mount();
    const write = deferred<ApiReply<unknown>>();
    invoke.mockReturnValueOnce(write.promise);
    await click(editor() as HTMLElement);
    const requestId = localStorage.getItem(PENDING_KEY);
    expect(requestId).toBeTruthy();
    await click(toggle());
    expect(localStorage.getItem(PENDING_KEY)).toBe(requestId);
    await act(async () => write.resolve({ ok: true, data: {} }));
    expect(localStorage.getItem(PENDING_KEY)).toBe(requestId);
    status.connected = true;
    await click(toggle());
    expect((editor() as HTMLButtonElement).disabled).toBe(true);
    expect(container.textContent).toContain(i18n.t("spellcast.workbench.pending"));
    expect(invoke.mock.calls.filter(([command]) => command === "spellcast_workbench_mutate")).toHaveLength(1);
    await click(button("spellcast.workbench.checkReceipt"));
    expect(invoke).toHaveBeenLastCalledWith("spellcast_workbench_read", { request: { op: "mutation_status", requestId } });
    expect(localStorage.getItem(PENDING_KEY)).toBeNull();
  });
});
