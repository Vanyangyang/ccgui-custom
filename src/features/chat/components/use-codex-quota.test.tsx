import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ipc, type CodexQuotaSnapshot } from "@/lib/ipc";
import { listenCodexQuotaChanged, listenTransportConnected } from "@/lib/events";
import { useCodexQuota } from "./use-codex-quota";
vi.mock("@/lib/ipc", () => ({ ipc: { codexQuotaRead: vi.fn() } }));
vi.mock("@/lib/events", () => ({ listenCodexQuotaChanged: vi.fn(), listenTransportConnected: vi.fn() }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let controls: ReturnType<typeof useCodexQuota>;
function Probe({ provider, path = "C:/project", engine = "codex" }: { provider?: string; path?: string; engine?: string }) {
  controls = useCodexQuota(engine, provider, path);
  return <span>{controls.snapshot?.windows.fiveHour?.usedPercentage ?? "unknown"} {controls.snapshot?.status}</span>;
}
const NOW = 1_900_000_000;
const quota = (usedPercentage = 20): CodexQuotaSnapshot => ({ status: "ready", collectedAt: NOW, account: { email: "reader@example.com", plan: "Codex Team" }, windows: { fiveHour: { usedPercentage }, sevenDay: { usedPercentage: 29 } } });
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (reason: Error) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
describe("Codex quota route isolation", () => {
  let container: HTMLDivElement;
  let root: Root;
  let changed: () => void;
  let connected: () => void;
  let stop: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    vi.resetAllMocks();
    vi.useFakeTimers(); vi.setSystemTime(NOW * 1000);
    stop = vi.fn();
    vi.mocked(listenCodexQuotaChanged).mockImplementation(async callback => { changed = callback; return stop; });
    vi.mocked(listenTransportConnected).mockImplementation(async callback => { connected = callback; return vi.fn(); });
    vi.mocked(ipc.codexQuotaRead).mockResolvedValue(quota());
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); vi.useRealTimers(); });
  async function render(provider?: string, path?: string, engine?: string) { await act(async () => root.render(<Probe provider={provider} path={path} engine={engine} />)); }
  it("subscribes before its popup-independent initial cache read", async () => {
    const subscription = deferred<() => void>();
    vi.mocked(listenCodexQuotaChanged).mockReturnValueOnce(subscription.promise);
    await render();
    expect(ipc.codexQuotaRead).not.toHaveBeenCalled();
    await act(async () => subscription.resolve(stop));
    expect(ipc.codexQuotaRead).toHaveBeenCalledWith({ cacheOnly: true, force: false, providerId: undefined, workspacePath: "C:/project" });
    expect(container.textContent).toBe("20 ready");
  });
  it("never actively polls: event, focus and minute refresh are cache-only", async () => {
    await render();
    await act(async () => changed());
    await act(async () => window.dispatchEvent(new Event("focus")));
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(ipc.codexQuotaRead).toHaveBeenCalledTimes(4);
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.every(([options]) => options?.cacheOnly === true && options.force === false)).toBe(true);
    await act(async () => controls.refresh());
    expect(ipc.codexQuotaRead).toHaveBeenLastCalledWith({ cacheOnly: false, force: true, providerId: undefined, workspacePath: "C:/project" });
  });
  it("bootstraps only an explicitly missing initial cache once", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValue({ status: "unavailable", windows: {}, errorCode: "not_loaded" });
    await render();
    expect(ipc.codexQuotaRead).toHaveBeenCalledTimes(2);
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.map(([options]) => options?.cacheOnly)).toEqual([true, false]);
    await act(async () => { changed(); window.dispatchEvent(new Event("focus")); });
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
  });
  it("retries one transient startup query failure after the native cooldown", async () => {
    let activeReads = 0;
    let saved: CodexQuotaSnapshot | undefined;
    vi.mocked(ipc.codexQuotaRead).mockImplementation(async options => {
      if (options?.cacheOnly) return saved ?? { status: "unavailable", windows: {}, errorCode: "not_loaded" };
      activeReads += 1;
      if (activeReads === 1) return { status: "unavailable", windows: {}, errorCode: "query_failed" };
      saved = { ...quota(37), collectedAt: Date.now() / 1000 };
      return saved;
    });
    await render();
    expect(activeReads).toBe(1);
    await act(async () => vi.advanceTimersByTimeAsync(121_000));
    expect(activeReads).toBe(2);
    expect(container.textContent).toBe("37 ready");
    await act(async () => vi.advanceTimersByTimeAsync(180_000));
    expect(activeReads).toBe(2);
  });
  it("does not bootstrap authentication failures", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ status: "unavailable", windows: {}, errorCode: "auth_metadata_unavailable" });
    await render();
    expect(ipc.codexQuotaRead).toHaveBeenCalledOnce();
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.every(([options]) => options?.cacheOnly)).toBe(true);
  });
  it("retries startup after temporarily unavailable authentication metadata", async () => {
    vi.mocked(ipc.codexQuotaRead)
      .mockResolvedValueOnce({ status: "unavailable", windows: {}, errorCode: "auth_metadata_unavailable" })
      .mockResolvedValueOnce({ ...quota(45), status: "stale" })
      .mockResolvedValueOnce({ ...quota(55), collectedAt: NOW + 60 });
    await render();
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.map(([options]) => options?.cacheOnly)).toEqual([true, true, false]);
    expect(container.textContent).toBe("55 ready");
  });
  it("cancels a scheduled startup retry when the route changes", async () => {
    vi.mocked(ipc.codexQuotaRead)
      .mockResolvedValueOnce({ status: "unavailable", windows: {}, errorCode: "not_loaded" })
      .mockResolvedValueOnce({ status: "unavailable", windows: {}, errorCode: "query_failed" });
    await render();
    await render("custom-api");
    await act(async () => vi.advanceTimersByTimeAsync(180_000));
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
  });
  it("shows the restored sample while refreshing once without opening a popup", async () => {
    const fresh = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(45), status: "stale", collectedAt: NOW - 3600 }).mockReturnValueOnce(fresh.promise);
    await render();
    expect(container.textContent).toBe("45 stale");
    expect(controls.loading).toBe(true);
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.map(([options]) => options?.cacheOnly)).toEqual([true, false]);
    await act(async () => fresh.resolve(quota(55)));
    expect(container.textContent).toBe("55 ready");
    expect(controls.loading).toBe(false);
  });
  it("revalidates a partial initial snapshot once and fills the missing 5h window", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(), windows: { sevenDay: { usedPercentage: 29 } } }).mockResolvedValueOnce(quota(35));
    await render();
    expect(container.textContent).toBe("35 ready");
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.map(([options]) => options?.cacheOnly)).toEqual([true, false]);
  });
  it("does not loop account queries if the initial refresh stays partial or fails", async () => {
    const partial: CodexQuotaSnapshot = { ...quota(), windows: { sevenDay: { usedPercentage: 29 } } };
    vi.mocked(ipc.codexQuotaRead).mockResolvedValue(partial).mockRejectedValueOnce(new Error("disconnected"));
    await render();
    // First successful cache read after a reconnect can still bootstrap.
    await act(async () => connected());
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
    await act(async () => { changed(); connected(); window.dispatchEvent(new Event("focus")); });
    await act(async () => vi.advanceTimersByTimeAsync(180_000));
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
  });
  it("keeps restored data after a failed initial refresh and never queries an invalid account", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(), status: "stale" }).mockRejectedValueOnce(new Error("offline"));
    await render();
    expect(container.textContent).toBe("20 stale");
    expect(controls.snapshot?.errorCode).toBe("read_failed");
    await render("custom-api");
    vi.mocked(ipc.codexQuotaRead).mockResolvedValue({ ...quota(), status: "stale", errorCode: "auth_changed" });
    await render(undefined);
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
  });
  it("ignores a late startup refresh after changing the account route", async () => {
    const fresh = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(), status: "stale" }).mockReturnValueOnce(fresh.promise);
    await render();
    await render("custom-api");
    await act(async () => fresh.resolve(quota(90)));
    expect(controls.snapshot).toBeUndefined();
    expect(controls.loading).toBe(false);
  });
  it("revalidates a newly missing native cache after a previously successful session without polling", async () => {
    await render();
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({status:"unavailable",windows:{},errorCode:"not_loaded"}).mockResolvedValueOnce(quota(45));
    await act(async()=>changed());
    expect(container.textContent).toBe("45 ready");
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.map(([options])=>options?.cacheOnly)).toEqual([true,true,false]);
    await act(async()=>changed());
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options])=>options?.cacheOnly===false)).toHaveLength(1);
  });
  it("reconciles validated cache on reconnect after an IPC failure", async () => {
    await render();
    vi.mocked(ipc.codexQuotaRead).mockRejectedValueOnce(new Error("disconnected"));
    await act(async()=>changed());
    expect(controls.snapshot).toMatchObject({ status: "stale", account: quota().account, collectedAt: NOW, errorCode: "read_failed" });
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce(quota(45));
    await act(async()=>connected());
    expect(container.textContent).toBe("45 ready");
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.every(([options])=>options?.cacheOnly)).toBe(true);
  });
  it("does not query custom channels, remote accounts or other engines", async () => {
    for (const path of ["wsl://Ubuntu/project", "ssh://host/project", "\\\\wsl.localhost\\Ubuntu\\project"]) await render(undefined, path);
    await render("custom-api"); await render(undefined, undefined, "claude");
    expect(ipc.codexQuotaRead).not.toHaveBeenCalled();
    expect(listenCodexQuotaChanged).not.toHaveBeenCalled();
  });
  it("clears on a provider switch and reads fresh cache after resetting to native", async () => {
    await render(); expect(container.textContent).toBe("20 ready");
    await render("custom-api"); expect(controls.snapshot).toBeUndefined();
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce(quota(45));
    await render("__local_settings_json__"); expect(container.textContent).toBe("45 ready");
    expect(ipc.codexQuotaRead).toHaveBeenLastCalledWith({ cacheOnly: true, force: false, providerId: "__local_settings_json__", workspacePath: "C:/project" });
  });
  it("rejects a late native response after selecting a custom channel", async () => {
    const pending = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockReturnValueOnce(pending.promise);
    await render(); await render("custom-api");
    await act(async () => pending.resolve(quota(80)));
    expect(controls.snapshot).toBeUndefined();
    expect(controls.loading).toBe(false);
    expect(stop).toHaveBeenCalledOnce();
  });
  it("ignores old-route failures and new-route late successes after unmount", async () => {
    const old = deferred<CodexQuotaSnapshot>();
    const fresh = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockReturnValueOnce(old.promise).mockResolvedValueOnce(quota(40));
    await render(); await render(undefined, "D:/other");
    await act(async () => old.reject(new Error("old failure")));
    expect(container.textContent).toBe("40 ready");
    vi.mocked(ipc.codexQuotaRead).mockReturnValueOnce(fresh.promise);
    await act(async () => changed());
    await act(async () => root.unmount());
    await act(async () => fresh.resolve(quota(90)));
    expect(container.textContent).toBe("");
  });
  it("cleans up a late event subscription", async () => {
    const subscription = deferred<() => void>();
    vi.mocked(listenCodexQuotaChanged).mockReturnValueOnce(subscription.promise);
    await render(); await render("custom-api");
    await act(async () => subscription.resolve(stop));
    expect(stop).toHaveBeenCalledOnce();
    expect(ipc.codexQuotaRead).not.toHaveBeenCalled();
  });
  it("coalesces invalidations during both cache reads and active queries", async () => {
    const first = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockReturnValueOnce(first.promise).mockResolvedValueOnce(quota(50));
    await render();
    await act(async () => { changed(); changed(); });
    await act(async () => first.resolve(quota(10)));
    expect(ipc.codexQuotaRead).toHaveBeenCalledTimes(2);
    expect(container.textContent).toBe("50 ready");
    const manual = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockReturnValueOnce(manual.promise).mockResolvedValueOnce(quota(75));
    let refresh!: Promise<void>;
    await act(async () => { refresh = controls.refresh(); });
    await act(async () => { changed(); changed(); });
    await act(async () => { manual.resolve(quota(60)); await refresh; });
    expect(ipc.codexQuotaRead).toHaveBeenCalledTimes(4);
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls[2][0]?.cacheOnly).toBe(false);
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls[3][0]?.cacheOnly).toBe(true);
    expect(container.textContent).toBe("75 ready");
  });
  it("keeps a missing window unavailable and uses a real zero when provided", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ status: "unavailable", windows: {} });
    await render(); expect(container.textContent).toBe("unknown unavailable");
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce(quota(0));
    await act(async () => controls.refresh()); expect(container.textContent).toBe("0 ready");
  });
  it("keeps the last sample stale on IPC failure, then clears on confirmed identity change", async () => {
    await render(); expect(container.textContent).toBe("20 ready");
    expect(controls.snapshot?.account?.email).toBe("reader@example.com");
    vi.mocked(ipc.codexQuotaRead).mockRejectedValueOnce(new Error("transport unavailable"));
    await act(async () => controls.refresh());
    expect(container.textContent).toBe("20 stale");
    expect(controls.snapshot?.collectedAt).toBe(NOW);
    expect(controls.snapshot?.account).toEqual(quota().account);
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ status: "unavailable", windows: {}, errorCode: "auth_changed" });
    await act(async () => changed());
    expect(container.textContent).toBe("unknown unavailable");
    expect(controls.snapshot?.account).toBeUndefined();
  });
  it("does not postpone a reset when the streaming parent rerenders", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(), windows: { ...quota().windows, fiveHour: { usedPercentage: 20, resetsAt: NOW + 5 } } });
    await render();
    await act(async () => vi.advanceTimersByTimeAsync(4_000));
    await render();
    expect(container.textContent).toBe("20 ready");
    await act(async () => vi.advanceTimersByTimeAsync(1_000));
    expect(container.textContent).toBe("20 stale");
    expect(ipc.codexQuotaRead).toHaveBeenCalledOnce();
  });
  it("retains native-validated stale data across reset boundaries", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(), windows: { ...quota().windows, fiveHour: { usedPercentage: 20, resetsAt: NOW + 5 } } });
    await render();
    vi.mocked(ipc.codexQuotaRead).mockResolvedValue({ ...quota(), status: "stale", errorCode: "protection_unavailable", windows: { ...quota().windows, fiveHour: { usedPercentage: 20, resetsAt: NOW + 5 } } });
    await act(async () => controls.refresh());
    expect(container.textContent).toBe("20 stale");
    await act(async () => vi.advanceTimersByTimeAsync(5_000));
    expect(container.textContent).toBe("20 stale");
    await act(async () => vi.advanceTimersByTimeAsync(595_000));
    expect(container.textContent).toBe("20 stale");
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
  });
  it("keeps idle usage past one hour and revalidates the old cache once on remount", async () => {
    await render();
    await act(async () => vi.advanceTimersByTimeAsync(601_000));
    expect(container.textContent).toBe("20 stale");
    await act(async () => vi.advanceTimersByTimeAsync(2_998_000));
    expect(container.textContent).toBe("20 stale");
    await act(async () => vi.advanceTimersByTimeAsync(1_000));
    expect(container.textContent).toBe("20 stale");
    expect(controls.snapshot?.collectedAt).toBe(NOW);
    await act(async () => root.render(null));
    await render();
    expect(container.textContent).toBe("20 stale");
    expect(vi.mocked(ipc.codexQuotaRead).mock.calls.filter(([options]) => options?.cacheOnly === false)).toHaveLength(1);
  });
  it("keeps shared quota visible across local Codex workspaces and silently refreshes stale or reset cache on focus", async () => {
    vi.mocked(ipc.codexQuotaRead).mockResolvedValueOnce({ ...quota(30), windows: { fiveHour: { usedPercentage: 30, resetsAt: NOW + 60 }, sevenDay: { usedPercentage: 25 } } });
    await render(undefined, "C:/project-a");
    expect(container.textContent).toBe("30 ready");

    // Switching to another local Codex workspace keeps 30 visible without flashing blanks.
    const nextCache = deferred<CodexQuotaSnapshot>();
    vi.mocked(ipc.codexQuotaRead).mockReturnValueOnce(nextCache.promise);
    await render(undefined, "D:/project-b");
    expect(container.textContent).toBe("30 ready");
    await act(async () => nextCache.resolve({ ...quota(30), windows: { fiveHour: { usedPercentage: 30, resetsAt: NOW + 60 }, sevenDay: { usedPercentage: 25 } } }));

    // Focusing after reset boundary passed triggers one silent refresh without spinner.
    const expiredSample: CodexQuotaSnapshot = { ...quota(30), windows: { fiveHour: { usedPercentage: 30, resetsAt: NOW + 60 }, sevenDay: { usedPercentage: 25 } } };
    const refreshedSample: CodexQuotaSnapshot = { ...quota(5), collectedAt: NOW + 60, windows: { fiveHour: { usedPercentage: 5, resetsAt: NOW + 18_060 }, sevenDay: { usedPercentage: 25 } } };
    vi.mocked(ipc.codexQuotaRead).mockImplementation(async (options) =>
      options?.cacheOnly ? expiredSample : refreshedSample,
    );
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    // Minute timer stays passive even after reset; returning focus refreshes silently.
    expect(ipc.codexQuotaRead).toHaveBeenLastCalledWith({ cacheOnly: true, force: false, providerId: undefined, workspacePath: "D:/project-b" });
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(ipc.codexQuotaRead).toHaveBeenLastCalledWith({ cacheOnly: false, force: true, providerId: undefined, workspacePath: "D:/project-b" });
    expect(container.textContent).toBe("5 ready");
    expect(controls.loading).toBe(false);

    // Focusing again 5 minutes later silently refreshes stale cache.
    const agedSample: CodexQuotaSnapshot = { ...quota(12), collectedAt: NOW + 360, windows: { fiveHour: { usedPercentage: 12, resetsAt: NOW + 18_060 }, sevenDay: { usedPercentage: 25 } } };
    vi.mocked(ipc.codexQuotaRead).mockImplementation(async (options) =>
      options?.cacheOnly ? refreshedSample : agedSample,
    );
    await act(async () => vi.advanceTimersByTimeAsync(300_000));
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(ipc.codexQuotaRead).toHaveBeenLastCalledWith({ cacheOnly: false, force: true, providerId: undefined, workspacePath: "D:/project-b" });
    expect(container.textContent).toBe("12 ready");
  });
});
