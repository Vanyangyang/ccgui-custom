import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings, EngineCatalog } from "@/lib/ipc";

const { refreshAppSettings, updateAppSettings, listEngineModels } = vi.hoisted(() => ({
  refreshAppSettings: vi.fn(), updateAppSettings: vi.fn(), listEngineModels: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ({ ipc: { refreshAppSettings, updateAppSettings, listEngineModels } }));
import i18n from "@/lib/i18n";
import { LeaderSection } from "./LeaderSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: Root;
let unmounted: boolean;
let stored: AppSettings;
const makeSettings = (fields: Partial<AppSettings> = {}) => ({
  theme: "light", defaultModels: { claude: "default-claude" }, customModels: { claude: ["custom-claude"] }, ...fields,
}) as AppSettings;
const catalog = (ids: string[]): EngineCatalog => ({ authoritative: true, models: ids.map((id) => ({ id, provider: "test" })) });
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
async function render() { await act(async () => { root.render(<LeaderSection />); }); }
async function click(element: HTMLElement) { await act(async () => { element.click(); }); }
function toggle(engine: string) {
  const element = container.querySelector<HTMLInputElement>(`input[role="switch"][aria-label="${i18n.t("settings.leaderRestrictEngine", { engine: engine === "claude" ? "Claude Code" : "Codex CLI" })}"]`);
  if (!element) throw new Error(`missing ${engine} switch`);
  return element;
}
function choice(id: string) {
  const element = [...container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')].find((input) => input.getAttribute("aria-label")?.endsWith(`: ${id}`));
  if (!element) throw new Error(`missing choice ${id}`);
  return element;
}
function button(label: string) {
  const element = [...container.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.textContent === label);
  if (!element) throw new Error(`missing button ${label}`);
  return element;
}
const save = () => click(button(i18n.t("common.save")));
function unmount() { act(() => root.unmount()); unmounted = true; }

beforeEach(() => {
  stored = makeSettings();
  refreshAppSettings.mockReset().mockImplementation(async () => stored);
  updateAppSettings.mockReset().mockImplementation(async (settings: AppSettings) => { stored = settings; });
  listEngineModels.mockReset().mockImplementation(async (engine: string) => catalog(engine === "claude" ? ["catalog-first", "default-claude"] : ["codex-first", "codex-second"]));
  container = document.createElement("div"); document.body.appendChild(container);
  root = createRoot(container); unmounted = false;
});
afterEach(() => { if (!unmounted) unmount(); container.remove(); vi.useRealTimers(); });

describe("LeaderSection", () => {
  it("defaults to unrestricted without writing and toggles each engine independently", async () => {
    await render();
    expect(toggle("claude").checked).toBe(false);
    expect(toggle("codex").checked).toBe(false);
    await click(toggle("claude"));
    expect(choice("default-claude").checked).toBe(true);
    expect(toggle("codex").checked).toBe(false);
    await click(toggle("codex"));
    expect(choice("codex-first").checked).toBe(true);
    expect(updateAppSettings).not.toHaveBeenCalled();
  });

  it("retains custom, default and stale saved IDs even for an authoritative catalog", async () => {
    stored = makeSettings({ leaderAllowedModels: { claude: ["stale-selected"] } });
    await render();
    expect(choice("custom-claude").checked).toBe(false);
    expect(choice("default-claude").checked).toBe(false);
    expect(choice("stale-selected").checked).toBe(true);
    expect(container.textContent).toContain(i18n.t("settings.leaderModelFallback", { model: "stale-selected" }));
  });

  it("normalizes saved and catalog IDs before comparison while preserving invalid entries", async () => {
    stored = makeSettings({ defaultModels: { claude: " default-claude\n" }, customModels: { claude: [" custom-claude "] }, leaderAllowedModels: { claude: [" default-claude\n", "default-claude", " ", "bad\u0001id"] } });
    await render();
    expect(choice("default-claude").checked).toBe(true);
    expect(choice(" ").checked).toBe(true);
    expect(choice("bad\u0001id").checked).toBe(true);
    expect(container.textContent).toContain('" "');
    await click(choice(" ")); await click(choice("bad\u0001id")); await click(choice("custom-claude"));
    await save();
    expect(stored.leaderAllowedModels?.claude).toEqual(["default-claude", "custom-claude"]);
    expect(container.textContent).toContain(i18n.t("settings.leaderSaved"));
  });

  it("persists empty restrictions and warns that new children are blocked", async () => {
    stored = makeSettings({ leaderAllowedModels: { claude: [] } });
    await render();
    expect(toggle("claude").checked).toBe(true);
    expect(container.textContent).toContain(i18n.t("settings.leaderEmptyPolicy"));
    await click(toggle("codex")); await click(choice("codex-first")); await save();
    expect(stored.leaderAllowedModels).toEqual({ claude: [], codex: [] });
  });

  it("matches native Unicode whitespace without rewriting a valid BOM-prefixed ID", async () => {
    stored = makeSettings({ defaultModels: { claude: "sonnet\u0085" }, leaderAllowedModels: { claude: ["\uFEFFsonnet", "sonnet\u0085"] } });
    await render();
    expect(choice("\uFEFFsonnet").checked).toBe(true);
    expect(choice("sonnet").checked).toBe(true);
    expect(container.textContent).toContain(i18n.t("settings.leaderModelFallback", { model: "sonnet" }));
    await click(choice("custom-claude"));
    await save();
    expect(stored.leaderAllowedModels?.claude).toEqual(["\uFEFFsonnet", "sonnet", "custom-claude"]);
    expect(container.textContent).toContain(i18n.t("settings.leaderSaved"));
  });

  it("uses selected order for fallback and app default takes priority when selected", async () => {
    stored = makeSettings({ leaderAllowedModels: { claude: ["custom-claude", "catalog-first"] } });
    await render();
    expect(container.textContent).toContain(i18n.t("settings.leaderModelFallback", { model: "custom-claude" }));
    await click(choice("default-claude"));
    expect(container.textContent).toContain(i18n.t("settings.leaderModelFallback", { model: "default-claude" }));
    await click(choice("default-claude")); await click(choice("catalog-first")); await click(choice("catalog-first")); await save();
    expect(stored.leaderAllowedModels?.claude).toEqual(["custom-claude", "catalog-first"]);
  });

  it("merges fresh settings and preserves concurrently changed untouched engine policy", async () => {
    await render(); await click(toggle("claude"));
    stored = makeSettings({ theme: "dark", defaultEfforts: { codex: "high" }, leaderAllowedModels: { codex: ["concurrent"] } });
    await save();
    expect(updateAppSettings).toHaveBeenCalledWith(expect.objectContaining({ theme: "dark", defaultEfforts: { codex: "high" }, leaderAllowedModels: { claude: ["default-claude"], codex: ["concurrent"] } }));
    expect(refreshAppSettings).toHaveBeenCalledTimes(3);
    expect(choice("concurrent").checked).toBe(true);
    expect(container.textContent).toContain(i18n.t("settings.leaderSaved"));
  });

  it("removes the engine key when unrestricted is saved", async () => {
    stored = makeSettings({ leaderAllowedModels: { claude: ["default-claude"], codex: [] } });
    await render(); await click(toggle("claude")); await save();
    expect(stored.leaderAllowedModels).toEqual({ codex: [] });
  });

  it("keeps configured choices on catalog error and recovers with retry", async () => {
    stored = makeSettings({ leaderAllowedModels: { claude: ["missing-from-cli"] } });
    listEngineModels.mockImplementation(async (engine: string) => { if (engine === "claude") throw new Error("channel offline"); return catalog([]); });
    await render();
    expect(container.textContent).toContain(i18n.t("settings.leaderCatalogError", { error: "channel offline" }));
    expect(choice("missing-from-cli").checked).toBe(true);
    const next = deferred<EngineCatalog>();
    listEngineModels.mockReturnValue(next.promise);
    await click(button(i18n.t("settings.leaderRetry")));
    expect(toggle("claude").disabled).toBe(true);
    await act(async () => next.resolve(catalog(["recovered"])));
    expect(choice("recovered").checked).toBe(false);
    expect(choice("missing-from-cli").checked).toBe(true);
    expect(container.textContent).not.toContain("channel offline");
  });

  it.each(["read", "write", "confirm"])("retains draft and shows no success on %s failure", async (stage) => {
    await render(); await click(toggle("claude"));
    if (stage === "read") refreshAppSettings.mockRejectedValueOnce(new Error("read failed"));
    if (stage === "write") updateAppSettings.mockRejectedValueOnce(new Error("write failed"));
    if (stage === "confirm") refreshAppSettings.mockResolvedValueOnce(stored).mockRejectedValueOnce(new Error("confirm failed"));
    await save();
    expect(choice("default-claude").checked).toBe(true);
    expect(container.textContent).toContain(`${stage} failed`);
    expect(container.textContent).not.toContain(i18n.t("settings.leaderSaved"));
    expect(button(i18n.t("common.save")).disabled).toBe(false);
    await save();
    expect(container.textContent).toContain(i18n.t("settings.leaderSaved"));
  });

  it("does not claim success when backend readback did not retain the policy", async () => {
    updateAppSettings.mockResolvedValue(undefined);
    await render(); await click(toggle("claude")); await save();
    expect(container.textContent).toContain(i18n.t("settings.leaderSaveMismatch"));
    expect(choice("default-claude").checked).toBe(true);
    expect(container.textContent).not.toContain(i18n.t("settings.leaderSaved"));
  });

  it("disables edits during save and waits for confirmed values", async () => {
    await render(); await click(toggle("claude"));
    const write = deferred<void>();
    updateAppSettings.mockImplementation((value: AppSettings) => { stored = value; return write.promise; });
    await save();
    expect(toggle("claude").disabled).toBe(true);
    expect(choice("default-claude").disabled).toBe(true);
    expect(button(i18n.t("settings.leaderSaving")).disabled).toBe(true);
    expect(container.textContent).not.toContain(i18n.t("settings.leaderSaved"));
    await act(async () => write.resolve());
    expect(container.textContent).toContain(i18n.t("settings.leaderSaved"));
  });

  it("recovers failed initial settings read without allowing accidental writes", async () => {
    refreshAppSettings.mockRejectedValueOnce(new Error("settings unavailable"));
    await render();
    expect(toggle("claude").disabled).toBe(true);
    expect(button(i18n.t("common.save")).disabled).toBe(true);
    await click(button(i18n.t("settings.leaderRetry")));
    expect(toggle("claude").disabled).toBe(false);
    expect(container.textContent).not.toContain("settings unavailable");
  });

  it("ignores settings and catalog completions after unmount", async () => {
    const read = deferred<AppSettings>(); const models = deferred<EngineCatalog>();
    refreshAppSettings.mockReturnValue(read.promise); listEngineModels.mockReturnValue(models.promise);
    await render(); unmount();
    await act(async () => { read.resolve(stored); models.reject(new Error("late catalog")); });
    expect(updateAppSettings).not.toHaveBeenCalled();
    expect(container.textContent).toBe("");
  });

  it("does not accept stale initial reads when StrictMode restarts effects", async () => {
    const oldRead = deferred<AppSettings>(); const oldCatalog = deferred<EngineCatalog>();
    refreshAppSettings.mockReturnValueOnce(oldRead.promise).mockResolvedValue(stored);
    listEngineModels.mockImplementationOnce(() => oldCatalog.promise);
    await act(async () => root.render(<StrictMode><LeaderSection /></StrictMode>));
    await click(toggle("claude"));
    await act(async () => {
      oldRead.resolve(makeSettings({ leaderAllowedModels: { claude: ["old-policy"] } }));
      oldCatalog.resolve(catalog(["old-catalog"]));
    });
    expect(choice("default-claude").checked).toBe(true);
    expect(container.textContent).not.toContain("old-policy");
    expect(container.textContent).not.toContain("old-catalog");
  });

  it("shows spinning retry feedback and no success check on catalog retry failure", async () => {
    listEngineModels.mockRejectedValue(new Error("offline"));
    await render();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const retryButton = button(i18n.t("settings.leaderRetry"));
    await click(retryButton);
    expect(retryButton.disabled).toBe(true);
    expect(retryButton.querySelector(".animate-refresh-spin")).not.toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(600));
    expect(retryButton.disabled).toBe(false);
    expect(retryButton.querySelector(".animate-refresh-spin")).toBeNull();
    expect(retryButton.querySelector(".text-notification-success-foreground")?.classList.contains("opacity-0")).toBe(true);
    expect(container.textContent).toContain("offline");
  });

  it("does not write after leaving the page during the fresh save read", async () => {
    await render(); await click(toggle("claude"));
    const read = deferred<AppSettings>(); refreshAppSettings.mockReturnValueOnce(read.promise);
    await save(); unmount();
    await act(async () => read.resolve(stored));
    expect(updateAppSettings).not.toHaveBeenCalled();
  });
});
