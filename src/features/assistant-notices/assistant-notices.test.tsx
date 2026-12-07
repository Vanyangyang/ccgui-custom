import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import type { AssistantNotice, AssistantNoticesStatus, CompletionAudioSettings, CompletionAudioView } from "./types";
import { defaultNoticeConfig, noticeConfig } from "./config";
const mock = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), models: vi.fn(), providers: vi.fn(), isWeb: false }));
vi.mock("@/lib/transport", () => mock);
vi.mock("@/lib/platform", () => ({ isWeb: false, IS_WINDOWS: true }));
vi.mock("@/lib/ipc", () => ({ ipc: { autoTitleModels: vi.fn(() => { throw new Error("autoTitleModels should not be used for assistant notices"); }), getCliConfig: mock.providers } }));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));
import { AssistantNoticesOverlay, NoticeCard } from "./AssistantNoticesOverlay";
import { AssistantNoticesControl } from "./AssistantNoticesControl";
import { ReminderPopover } from "./ReminderPopover";
import { InlineAside } from "./InlineAside";
import { AssistantNoticeDebateWindow } from "./AssistantNoticeDebateWindow";
import { builtinSearchEntries } from "@/features/settings/builtin-search";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const status: AssistantNoticesStatus = { ...defaultNoticeConfig, available: true, observerAvailable: true, adversarialAvailable: true, voiceAvailable: true, sourceEngines: ["codex", "cursor"], revision: 1, reason: "", model: "gemini-4-argon", effort: "medium", provider: "vertex" };
const notice: AssistantNotice = { id: "notice-exact", kind: "completion", source: { engine: "codex", sessionId: "session", workspacePath: "workspace", label: "Custom title" }, turnId: "turn", createdAtMs: 1, startedAtMs: 0, tease: "A thought", body: "Full body 中文 😀 <script>safe</script>", pinned: false, expiresAtMs: null, read: false };
const debate: AssistantNotice = { ...notice, kind: "aside", debatePrimarySlot: 1, entries: [
  { observer: { engine: "codex", model: "astra", effort: "high", persona: "minimalist" }, tease: "First view", body: "First argument 中文 😀" },
  { observer: { engine: "agy", model: "gemini", effort: "medium", persona: "architect" }, tease: "Second view", body: "Second argument" },
] };
const audioSettings: CompletionAudioSettings = { mode: "chimeAndVoice", chimeVolume: 40, voiceVolume: 80, quietHours: true, quietStart: 22, quietEnd: 8, engines: { codex: { chime: 1, voice: "", pitch: 100 }, cursor: { chime: 8, voice: "", pitch: 80 } } };
const audioView: CompletionAudioView = { settings: audioSettings, revision: 1, defaults: audioSettings, autoVoices: { codex: { zh: "Kangkang", en: "David" }, cursor: { zh: "Kangkang", en: "Mark" } }, chimeCount: 13 };
/** Completion audio IPC loads after status; answer it like native would. */
const audioResponse = (command: string) => command === "assistant_notices_audio_settings" ? audioView : command === "assistant_notices_audio_voices" ? [] : undefined;
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (reason: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
describe("built-in assistant notices", () => {
  let container: HTMLDivElement;
  let root: Root;
  let notices: AssistantNotice[];
  let history: AssistantNotice[];
  let callbacks: Record<string, (event: { payload: unknown }) => void>;
  beforeEach(() => {
    localStorage.clear();
    mock.isWeb = false;
    mock.models.mockReset().mockResolvedValue([]); mock.providers.mockReset().mockResolvedValue({});
    notices = [notice]; history = []; callbacks = {};
    mock.invoke.mockReset().mockImplementation(async (command: string) => audioResponse(command) ?? (command === "assistant_notices_models" ? mock.models() : command === "assistant_notices_list" ? notices : command === "assistant_notices_history" ? history : command === "assistant_notices_status" ? status : true));
    mock.listen.mockReset().mockImplementation(async (name: string, callback: (event: { payload: unknown }) => void) => { callbacks[name] = callback; return vi.fn(); });
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });
  const button = (text: string) => Array.from(container.querySelectorAll("button")).find(node => node.textContent === text)!;
  const expandDebate = () => act(async () => button("assistantNotices.expandDebate").click());
  it("loads only the bound comparison, counts visible summaries, and retains failed choices for retry", async () => {
    let observer!: IntersectionObserverCallback;
    const targets: Element[] = [];
    vi.stubGlobal("IntersectionObserver", class { constructor(cb: IntersectionObserverCallback) { observer = cb; } observe(target: Element) { targets.push(target); } disconnect() {} });
    const original = mock.invoke.getMockImplementation()!;
    mock.invoke.mockImplementation((command: string, args: unknown) => command === "assistant_notices_debate_current" ? Promise.resolve({ notice: debate, live: true, status }) : original(command, args));
    await act(async () => root.render(<AssistantNoticeDebateWindow />));
    expect(container.textContent).toContain("First argument 中文 😀");
    expect(container.textContent).toContain("Second argument");
    const readingPane = container.querySelector(".assistant-notice-debate-scroll")!;
    expect(readingPane.querySelectorAll(".assistant-notice-stance")).toHaveLength(2);
    const choices = container.querySelector(".assistant-notice-debate-actions")!;
    expect(readingPane.contains(choices)).toBe(false);
    expect(Array.from(choices.querySelectorAll(".assistant-notice-debate-choose"))).toEqual([
      button("assistantNotices.adoptStanceA"), button("assistantNotices.adoptStanceB"),
    ]);
    expect(button("assistantNotices.pin")).toBeUndefined();
    expect(button("assistantNotices.dismiss")).toBeUndefined();
    expect(button("assistantNotices.expandDebate")).toBeUndefined();
    expect(mock.invoke).not.toHaveBeenCalledWith("assistant_notices_list", expect.anything());
    await act(async () => observer(targets.map(target => ({ target, isIntersecting: true, intersectionRatio: 1 } as IntersectionObserverEntry)), {} as IntersectionObserver));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_debate_presented", { id: debate.id });
    mock.invoke.mockRejectedValueOnce(new Error("draft failed"));
    await act(async () => button("assistantNotices.adoptStanceB").click());
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(mock.invoke).not.toHaveBeenCalledWith("assistant_notices_debate_close");
    await act(async () => button("assistantNotices.adoptStanceB").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: debate.id, action: "draft", entryIndex: 1 });
    await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_debate_close", undefined);
  });
  it("retries comparison load, reveals read history, and discards a stale binding response", async () => {
    mock.invoke.mockRejectedValue(new Error("load failed"));
    await act(async () => root.render(<AssistantNoticeDebateWindow />));
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    mock.invoke.mockResolvedValue({ notice: { ...debate, read: true }, live: false, status });
    await act(async () => button("assistantNotices.retry").click());
    expect(container.textContent).toContain("astra · high");
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_debate_presented")).toBe(false);
    const stale = deferred<unknown>();
    mock.invoke.mockReturnValueOnce(stale.promise);
    await act(async () => callbacks["assistant-notices://debate-changed"]({ payload: null }));
    mock.invoke.mockResolvedValue(null);
    await act(async () => callbacks["assistant-notices://debate-changed"]({ payload: null }));
    await act(async () => stale.resolve({ notice: debate, live: true, status }));
    expect(container.querySelector("article")).toBeNull();
    expect(container.textContent).toContain("assistantNotices.debateUnavailable");
  });
  it("fits the bound comparison to its content and coalesces reflow while resizing", async () => {
    let resized!: () => void;
    const frames: FrameRequestCallback[] = [];
    const advanceFrame = () => { frames.shift()!(0); };
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
    const cancelFrame = vi.fn();
    vi.stubGlobal("cancelAnimationFrame", cancelFrame);
    const disconnect = vi.fn();
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { resized = callback; }
      observe() {}
      disconnect = disconnect;
    });
    const first = deferred<void>();
    const invoke = mock.invoke.getMockImplementation()!;
    mock.invoke.mockImplementation((command: string, args: unknown) => {
      if (command === "assistant_notices_debate_current") return Promise.resolve({ notice: debate, live: true, status });
      if (command === "assistant_notices_debate_size" && (args as { height: number }).height === 310) return first.promise;
      return invoke(command, args);
    });
    let visible = 310;
    let viewport = 200;
    let reading = 200;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const height = this.classList.contains("assistant-notice-debate-window") ? visible
        : this.classList.contains("assistant-notice-debate-scroll") ? viewport
        : this.classList.contains("assistant-notice-debate-reading") ? reading : 0;
      return { height } as DOMRect;
    });
    await act(async () => root.render(<AssistantNoticeDebateWindow />));
    const sizes = () => mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_debate_size").map(([, args]) => args);
    await act(async () => advanceFrame());
    await act(async () => {
      reading = 510;
      resized();
      reading = 730;
      resized();
      expect(sizes()).toEqual([{ id: debate.id, height: 310 }]);
      first.resolve();
    });
    await act(async () => advanceFrame());
    expect(sizes()).toEqual([{ id: debate.id, height: 310 }, { id: debate.id, height: 840 }]);
    await act(async () => {
      visible = 720;
      viewport = 610;
      resized();
      callbacks["tauri://move"]({ payload: null });
      expect(frames).toHaveLength(1);
      advanceFrame();
    });
    expect(sizes().slice(2)).toEqual([{ id: debate.id, height: 840 }]);
    await act(async () => {
      for (const toggle of container.querySelectorAll<HTMLButtonElement>(".assistant-notice-stance-toggle")) toggle.click();
    });
    expect(container.querySelector(".assistant-notice-stance-body")).toBeNull();
    await act(async () => {
      visible = 290;
      viewport = 180;
      reading = 180;
      resized();
      resized();
      advanceFrame();
    });
    expect(sizes().slice(3)).toEqual([{ id: debate.id, height: 290 }]);
    resized();
    await act(async () => root.render(null));
    expect(disconnect).toHaveBeenCalledOnce();
    expect(cancelFrame).toHaveBeenCalledOnce();
  });
  it("preserves safe full content and engine identity without auto-read or auto-send", async () => {
    await act(async () => root.render(<AssistantNoticesOverlay />));
    expect(container.querySelector(".assistant-notice-icon")?.getAttribute("title")).toBe("Codex CLI");
    expect(container.querySelector(".assistant-notice-session")?.textContent).toBe("Custom title");
    expect(container.textContent).not.toContain("Codex CLI");
    expect(container.textContent).toContain(notice.body);
    expect(container.querySelector("script")).toBeNull();
    expect(button("assistantNotices.expandDebate")).toBeUndefined();
    expect(mock.invoke.mock.calls.some(([command]) => /read|open|send/.test(command))).toBe(false);
    mock.invoke.mockRejectedValueOnce(new Error("focus failed"));
    await act(async () => button("assistantNotices.open").click());
    expect(container.querySelector("article")).not.toBeNull(); expect(container.querySelector('[role="alert"]')?.textContent).toContain("actionError");
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: notice.id, action: "open" });
  });
  it("pins, explicitly dismisses and drafts the exact aside; releases hover on cleanup", async () => {
    notices = [{ ...notice, kind: "aside", observer: { engine: "agy_vertex", model: "gemini-4-argon", effort: "medium" } }];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    expect(container.querySelector(".assistant-notice-session")?.textContent).toBe("Custom title");
    expect(container.querySelector(".assistant-notice-kind")?.textContent).toBe("Gemini 4 Argon · medium");
    expect(button("assistantNotices.expandDebate")).toBeUndefined();
    await act(async () => button("assistantNotices.pin").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_pin", { id: notice.id, pinned: true });
    await act(async () => button("assistantNotices.dismiss").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_read", { id: notice.id });
    await act(async () => button("assistantNotices.draft").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: notice.id, action: "draft" });
    await act(async () => container.querySelector("article")!.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_hold", { id: notice.id, held: true });
    await act(async () => root.render(null));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_hold", { id: notice.id, held: false });
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_pointer", { interactive: false });
  });
  it("unsubscribes late listeners and restores transparency styles", async () => {
    const delayed = deferred<() => void>(); const stop = vi.fn(); mock.listen.mockReturnValue(delayed.promise);
    document.body.style.background = "red";
    await act(async () => root.render(<AssistantNoticesOverlay />));
    expect(document.body.style.background).toBe("transparent");
    await act(async () => root.render(null));
    await act(async () => delayed.resolve(stop));
    expect(stop).toHaveBeenCalledTimes(2); expect(document.body.style.background).toBe("red"); document.body.style.background = "";
  });
  it("renews the native hold lease while hovered and stops on explicit dismiss", async () => {
    vi.useFakeTimers(); notices = [{ ...notice, kind: "aside" }];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    await act(async () => container.querySelector("article")!.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
    await act(async () => vi.advanceTimersByTimeAsync(15_000));
    const holds = () => mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_hold");
    expect(holds().map(([, args]) => args.held)).toEqual([true, true, true, true]);
    await act(async () => button("assistantNotices.dismiss").click());
    expect(holds().at(-1)?.[1]).toEqual({ id: notice.id, held: false });
    const count = holds().length;
    await act(async () => vi.advanceTimersByTimeAsync(20_000));
    expect(holds()).toHaveLength(count);
  });
  it("coalesces slow hold renewals and releases after the pending IPC on unmount", async () => {
    vi.useFakeTimers(); notices = [{ ...notice, kind: "aside" }];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    const delayed = deferred<void>();
    mock.invoke.mockImplementation((command: string) => command === "assistant_notices_hold" ? delayed.promise : Promise.resolve(true));
    await act(async () => container.querySelector("article")!.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
    await act(async () => vi.advanceTimersByTimeAsync(30_000));
    const holds = () => mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_hold");
    expect(holds()).toHaveLength(1);
    await act(async () => root.render(null));
    await act(async () => delayed.resolve());
    expect(holds().map(([, args]) => args.held)).toEqual([true, false]);
    await act(async () => vi.advanceTimersByTimeAsync(20_000));
    expect(holds()).toHaveLength(2);
  });
  it("allows explicit completion dismissal without opening its conversation", async () => {
    await act(async () => root.render(<AssistantNoticesOverlay />));
    await act(async () => button("assistantNotices.dismiss").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_read", { id: notice.id });
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_open")).toBe(false);
  });
  it("serializes event reloads and coalesces a burst", async () => {
    await act(async () => root.render(<AssistantNoticesOverlay />));
    const delayed = deferred<AssistantNotice[]>(); mock.invoke.mockClear(); mock.invoke.mockReturnValueOnce(delayed.promise);
    await act(async () => { for (let i = 0; i < 20; i++) callbacks["assistant-notices://changed"]({ payload: null }); });
    expect(mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_list")).toHaveLength(1);
    await act(async () => delayed.resolve(notices));
    expect(mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_list")).toHaveLength(2);
  });
  it("retains unsaved selections on failure and gives newer status events precedence over late save replies", async () => {
    await act(async () => root.render(<AssistantNoticesControl />));
    const input = () => container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.enabled"]')!;
    expect(input().checked).toBe(true);
    const failed = deferred<AssistantNoticesStatus>(); mock.invoke.mockReturnValueOnce(failed.promise);
    await act(async () => input().click()); await act(async () => button("assistantNotices.save").click()); await act(async () => failed.reject(new Error("save failed")));
    expect(input().checked).toBe(false); expect(container.querySelector('[role="alert"]')).not.toBeNull();
    const saving = deferred<AssistantNoticesStatus>(); mock.invoke.mockReturnValueOnce(saving.promise);
    await act(async () => button("assistantNotices.save").click());
    await act(async () => callbacks["assistant-notices://status"]({ payload: { ...status, enabled: true, paused: true, revision: 3 } }));
    expect(input().checked).toBe(false);
    await act(async () => saving.resolve({ ...status, enabled: false, revision: 2 }));
    expect(input().checked).toBe(true);
    expect(container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.paused"]')!.checked).toBe(true);
  });
  it("does not invoke IPC or subscribe on the Web", async () => {
    mock.isWeb = true;
    await act(async () => root.render(<><AssistantNoticesOverlay /><AssistantNoticesControl /><ReminderPopover /><InlineAside source={notice.source} /></>));
    expect(container.textContent).toBe(""); expect(mock.invoke).not.toHaveBeenCalled(); expect(mock.listen).not.toHaveBeenCalled();
  });
  it("shows provider names without secrets and selects a callable generator independently of source engines", async () => {
    mock.models.mockResolvedValue([{ engine: "codex", id: "astra", name: "Astra", provider: "Selected provider", supportsEffort: true, effortLevels: ["medium", "high"], resolvedModel: null }]);
    mock.providers.mockResolvedValue({ codex: { current: "custom", providers: { custom: { name: "Selected provider", apiKey: "private-token", env: { TOKEN: "secret-env" } } } }, cursor: { current: "__local_settings_json__", providers: {} } });
    if (!globalThis.CSS) vi.stubGlobal("CSS", {});
    if (!CSS.escape) CSS.escape = value => value.replace(/[^a-zA-Z0-9_-]/g, character => `\\${character}`);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("Selected provider");
    expect(container.textContent).not.toMatch(/private-token|secret-env|__local_settings_json__/);
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.hasAttribute("disabled")).toBe(true);
    const press = async (element: Element) => act(async () => { for (const type of ["pointerdown", "mousedown", "mouseup", "click"]) element.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true })); });
    await press(container.querySelector('[data-setting-anchor="observerModel"] button')!);
    const option = [...document.querySelectorAll('[role="option"]')].find(element => element.textContent?.includes("Astra"))!;
    expect(option).toBeDefined(); await press(option);
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.hasAttribute("disabled")).toBe(false);
    const response = { ...status, observerEngine: "codex", observerModel: "astra", revision: 2 };
    mock.invoke.mockResolvedValueOnce(response);
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", { config: { ...noticeConfig(status), observerEngine: "codex", observerModel: "astra" }, expectedRevision: 1 });
  });
  it("lists AGY models with channels, selects encoded model without effort contradiction, selects unencoded model with low/medium/high, and saves without inference", async () => {
    const encodedAgy = { engine: "agy", id: "gemini-3.8-flash-high", name: "Gemini 3.8 Flash (High)", provider: "Google Channel", supportsEffort: false, effortLevels: ["high"], resolvedModel: "gemini-3.8-flash-high" };
    const unencodedAgy = { engine: "agy", id: "gemini-3.8-pro", name: "Gemini 3.8 Pro", provider: "Google Channel", supportsEffort: true, effortLevels: ["low", "medium", "high"], resolvedModel: "gemini-3.8-pro" };
    mock.models.mockResolvedValue([encodedAgy, unencodedAgy]);
    mock.providers.mockResolvedValue({ agy: { current: "g-chan", providers: { "g-chan": { name: "Google Channel", apiKey: "secret-token" } } } });
    if (!globalThis.CSS) vi.stubGlobal("CSS", {});
    if (!CSS.escape) CSS.escape = value => value.replace(/[^a-zA-Z0-9_-]/g, character => `\\${character}`);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("Gemini 4 Argon · Vertex");
    expect(container.textContent).not.toContain("secret-token");
    const press = async (element: Element) => act(async () => { for (const type of ["pointerdown", "mousedown", "mouseup", "click"]) element.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true })); });
    await press(container.querySelector('[data-setting-anchor="observerModel"] button')!);
    const options = [...document.querySelectorAll('[role="option"]')];
    const encodedOption = options.find(element => element.textContent?.includes("Gemini 3.8 Flash (High)"));
    const unencodedOption = options.find(element => element.textContent?.includes("Gemini 3.8 Pro"));
    expect(encodedOption).toBeDefined();
    expect(encodedOption!.textContent).toContain("Antigravity CLI");
    expect(encodedOption!.textContent).toContain("Google Channel");
    expect(unencodedOption).toBeDefined();
    await press(encodedOption!);
    expect(container.textContent).toContain("assistantNotices.agyModelDescription");
    const effortButton = container.querySelector('[data-setting-anchor="observerEffort"] button')!;
    expect(effortButton.hasAttribute("disabled")).toBe(true);
    expect(effortButton.textContent).toContain("high");
    const savedResponse1 = { ...status, observerEngine: "agy", observerModel: "gemini-3.8-flash-high", observerEffort: "high", revision: 2 };
    mock.invoke.mockResolvedValueOnce(savedResponse1);
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", {
      config: { ...noticeConfig(status), observerEngine: "agy", observerModel: "gemini-3.8-flash-high", observerEffort: "high" },
      expectedRevision: 1,
    });
    expect(mock.invoke.mock.calls.some(([cmd]) => /infer|complete|prompt|predict|chat/.test(cmd))).toBe(false);
    await press(container.querySelector('[data-setting-anchor="observerModel"] button')!);
    const refreshedOptions = [...document.querySelectorAll('[role="option"]')];
    const unencodedChoice = refreshedOptions.find(element => element.textContent?.includes("Gemini 3.8 Pro"))!;
    await press(unencodedChoice);
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.hasAttribute("disabled")).toBe(false);
    await press(container.querySelector('[data-setting-anchor="observerEffort"] button')!);
    const effortOptions = [...document.querySelectorAll('[role="option"]')];
    expect(effortOptions.map(el => el.textContent?.trim())).toEqual(expect.arrayContaining(["low", "medium", "high"]));
    const lowOption = effortOptions.find(el => el.textContent?.trim() === "low")!;
    await press(lowOption);
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.textContent).toContain("low");
    const savedResponse2 = { ...savedResponse1, observerEngine: "agy", observerModel: "gemini-3.8-pro", observerEffort: "low", revision: 3 };
    mock.invoke.mockResolvedValueOnce(savedResponse2);
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", {
      config: { ...noticeConfig(savedResponse1), observerEngine: "agy", observerModel: "gemini-3.8-pro", observerEffort: "low" },
      expectedRevision: 2,
    });
    expect(mock.invoke.mock.calls.some(([cmd]) => /infer|complete|prompt|predict|chat/.test(cmd))).toBe(false);
  });
  it("selects and saves Orchestrator without an effort field or model inference", async () => {
    mock.models.mockResolvedValue([{ engine: "agy", id: "gemini-pro-orchestrator", name: "Orchestrator", provider: "Google Channel", supportsEffort: false, effortLevels: [], resolvedModel: "gemini-pro-orchestrator" }]);
    if (!globalThis.CSS) vi.stubGlobal("CSS", {});
    if (!CSS.escape) CSS.escape = value => value.replace(/[^a-zA-Z0-9_-]/g, character => `\\${character}`);
    await act(async () => root.render(<AssistantNoticesControl />));
    const press = async (element: Element) => act(async () => { for (const type of ["pointerdown", "mousedown", "mouseup", "click"]) element.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true })); });
    await press(container.querySelector('[data-setting-anchor="observerModel"] button')!);
    const choice = [...document.querySelectorAll('[role="option"]')].find(element => element.textContent?.includes("Orchestrator"))!;
    await press(choice);
    expect(container.querySelector('[data-setting-anchor="observerEffort"]')).toBeNull();
    mock.invoke.mockResolvedValueOnce({ ...status, observerEngine: "agy", observerModel: "gemini-pro-orchestrator", observerEffort: "", revision: 2 });
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", {
      config: { ...noticeConfig(status), observerEngine: "agy", observerModel: "gemini-pro-orchestrator", observerEffort: "" },
      expectedRevision: 1,
    });
    expect(mock.invoke.mock.calls.some(([cmd]) => /infer|complete|prompt|predict|chat/.test(cmd))).toBe(false);
  });

  it("hides a saved Orchestrator effort even when its catalog is unavailable", async () => {
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_status" ? {
      ...status, observerEngine: "agy", observerModel: "gemini-pro-orchestrator", observerEffort: "medium",
    } : []);
    mock.models.mockResolvedValue([]);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("gemini-pro-orchestrator");
    expect(container.querySelector('[data-setting-anchor="observerEffort"]')).toBeNull();
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "assistant_notices_configure")).toBe(false);
  });

  it("retains saved AGY selection when AGY catalog is disabled or removed without silently switching to Vertex", async () => {
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_status" ? {
      ...status,
      observerEngine: "agy",
      observerModel: "gemini-3.8-flash-high",
      observerEffort: "high",
    } : []);
    mock.models.mockResolvedValue([]);
    mock.providers.mockResolvedValue({ agy: { current: "chan", providers: { chan: { name: "Current AGY Channel" } } } });
    if (!globalThis.CSS) vi.stubGlobal("CSS", {});
    if (!CSS.escape) CSS.escape = value => value.replace(/[^a-zA-Z0-9_-]/g, character => `\\${character}`);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("gemini-3.8-flash-high");
    expect(container.textContent).toContain("assistantNotices.modelUnavailable");
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.textContent).toContain("high");
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.hasAttribute("disabled")).toBe(true);
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "assistant_notices_configure")).toBe(false);
    await act(async () => callbacks["engine-config://changed"]({ payload: null }));
    expect(container.textContent).toContain("gemini-3.8-flash-high");
    expect(container.textContent).toContain("assistantNotices.modelUnavailable");
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "assistant_notices_configure")).toBe(false);
  });
  it("saves all config fields with its revision, prevents duplicate saves and retains conflict drafts on reload", async () => {
    await act(async () => root.render(<AssistantNoticesControl />));
    const toggle = () => container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.voiceEnabled"]')!;
    await act(async () => toggle().click());
    const pending = deferred<AssistantNoticesStatus>();
    mock.invoke.mockReturnValueOnce(pending.promise);
    await act(async () => { button("assistantNotices.save").click(); button("assistantNotices.save").click(); });
    expect(mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_configure")).toEqual([["assistant_notices_configure", { config: { ...noticeConfig(status), voiceEnabled: false }, expectedRevision: 1 }]]);
    await act(async () => pending.reject("config_conflict"));
    expect(container.textContent).toContain("assistantNotices.configConflict");
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_status" ? { ...status, revision: 4 } : command === "assistant_notices_displays" ? [] : { ...status, voiceEnabled: false, revision: 5 });
    await act(async () => button("assistantNotices.reloadSettings").click());
    expect(toggle().checked).toBe(false);
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", { config: { ...noticeConfig(status), voiceEnabled: false }, expectedRevision: 4 });
  });
  it("keeps unavailable model and disconnected display choices while indexing every configuration row", async () => {
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_status" ? { ...status, observerEngine: "codex", observerModel: "saved-model", observerEffort: "high", displayTarget: { mode: "fixed", id: "gone", label: "Desk display" } } : []);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("saved-model");
    expect(container.textContent).toContain("Desk display");
    expect(container.textContent).toContain("assistantNotices.modelUnavailable");
    expect(container.textContent).toContain("assistantNotices.displayDisconnected");
    expect(container.textContent).toContain("Cursor");
    const anchors = [...container.querySelectorAll("[data-setting-anchor]")].map(node => node.getAttribute("data-setting-anchor")).sort();
    expect(anchors).toEqual(builtinSearchEntries.filter(entry => entry.page === "assistantNotices").map(entry => entry.anchor).sort());
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_configure")).toBe(false);
  });
  it("labels a saved empty model as the engine default and retains it when its engine becomes unavailable", async () => {
    mock.models.mockResolvedValue([{ engine: "codex", id: "astra", name: "Astra", provider: "Selected provider", supportsEffort: true, resolvedModel: null }]);
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_models" ? mock.models() : command === "assistant_notices_status" ? { ...status, observerEngine: "codex", observerModel: "", observerEffort: "high" } : []);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.querySelector('[data-setting-anchor="observerModel"] button')?.textContent).toContain("assistantNotices.engineDefaultModel");
    expect(container.textContent).not.toContain("assistantNotices.modelUnavailable");
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.textContent).toContain("high");
    expect(container.querySelector('[data-setting-anchor="observerEffort"] button')?.hasAttribute("disabled")).toBe(true);
    mock.models.mockResolvedValue([]);
    await act(async () => callbacks["engine-config://changed"]({ payload: null }));
    expect(container.textContent).toContain("assistantNotices.modelUnavailable");
    expect(container.querySelector('[data-setting-anchor="observerModel"] button')?.textContent).toContain("assistantNotices.engineDefaultModel");
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_configure")).toBe(false);
  });
  it.each(["overlay", "inline", "history"])("updates %s typography from status events", async surface => {
    notices = [{ ...notice, kind: "aside" }]; history = notices;
    await act(async () => root.render(surface === "overlay" ? <AssistantNoticesOverlay /> : surface === "inline" ? <InlineAside source={notice.source} /> : <ReminderPopover />));
    if (surface === "history") await act(async () => container.querySelector<HTMLButtonElement>("button")!.click());
    const selector = surface === "overlay" ? ".assistant-notices-overlay" : surface === "inline" ? ".assistant-notices-inline" : ".assistant-notices-inbox";
    await act(async () => callbacks["assistant-notices://status"]({ payload: { ...status, bodyTextPercent: 300, titleTextPercent: 200, interfaceTextPercent: 180, revision: 2 } }));
    const element = document.querySelector<HTMLElement>(selector)!;
    expect(element.style.getPropertyValue("--notice-body-scale")).toBe("3");
    expect(element.style.getPropertyValue("--notice-title-scale")).toBe("2");
    expect(element.style.getPropertyValue("--notice-interface-scale")).toBe("1.8");
  });
  it("expands only the newest completion and bounds other completion rows to ten per page", async () => {
    notices = Array.from({ length: 24 }, (_, index) => ({ ...notice, id: `completion-${index}`, createdAtMs: index, body: `Result ${index}` }));
    await act(async () => root.render(<AssistantNoticesOverlay />));
    expect(container.querySelectorAll("article")).toHaveLength(1);
    expect(container.textContent).toContain("Result 23");
    expect(container.textContent).not.toContain("Result 22");
    await act(async () => button("assistantNotices.moreCompletions").click());
    expect(container.querySelectorAll("article")).toHaveLength(11);
    expect(container.querySelectorAll(".assistant-notice-clamp")).toHaveLength(1);
    await act(async () => button("assistantNotices.next").click());
    expect(container.querySelectorAll("article")).toHaveLength(11);
    await act(async () => button("assistantNotices.next").click());
    expect(container.querySelectorAll("article")).toHaveLength(4);
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_read")).toBe(false);
  });
  it("shows only exact-source inline asides and releases focus when changing source", async () => {
    notices = [notice, { ...notice, kind: "aside", id: "same", tease: "Same source" }, { ...notice, kind: "aside", id: "wrong-workspace", tease: "Wrong workspace", source: { ...notice.source, workspacePath: "other" } }, { ...notice, kind: "aside", id: "wrong-engine", tease: "Wrong engine", source: { ...notice.source, engine: "claude" } }];
    await act(async () => root.render(<InlineAside source={notice.source} />));
    expect(container.querySelectorAll("article")).toHaveLength(1);
    expect(container.textContent).toContain("Same source"); expect(container.textContent).not.toContain("Wrong workspace"); expect(container.textContent).not.toContain("Wrong engine");
    await act(async () => button("assistantNotices.draft").dispatchEvent(new FocusEvent("focusin", { bubbles: true })));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_hold", { id: "same", held: true });
    await act(async () => root.render(<InlineAside source={{ ...notice.source, sessionId: "other-session" }} />));
    expect(container.textContent).toBe("");
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_hold", { id: "same", held: false });
  });
  it("never presents a late list result as an aside for a newly selected source", async () => {
    const delayed = deferred<AssistantNotice[]>();
    mock.invoke.mockImplementation(() => delayed.promise);
    await act(async () => root.render(<InlineAside source={notice.source} />));
    await act(async () => root.render(<InlineAside source={{ ...notice.source, sessionId: "new-session" }} />));
    await act(async () => delayed.resolve([{ ...notice, kind: "aside" }]));
    expect(container.textContent).toBe("");
  });
  it("loads bounded history and allows archived aside recovery without marking it unread or holding it", async () => {
    history = [notice, { ...notice, kind: "aside", id: "archived", read: true, expiresAtMs: 1, tease: "Archived thought" }];
    await act(async () => root.render(<ReminderPopover />));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_history", { limit: 10 });
    await act(async () => container.querySelector("button")!.click());
    const dialog = document.querySelector('[role="dialog"]')!;
    expect(dialog.textContent).toContain("assistantNotices.completions");
    expect(dialog.textContent).toContain("Archived thought");
    const aside = Array.from(dialog.querySelectorAll("article")).find(node => node.textContent?.includes("Archived thought"))!;
    await act(async () => aside.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
    const draft = Array.from(aside.querySelectorAll("button")).find(node => node.textContent === "assistantNotices.draft")!;
    await act(async () => draft.click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: "archived", action: "draft" });
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_read" || command === "assistant_notices_hold" || /send/.test(command))).toBe(false);
    expect(aside.textContent).not.toContain("assistantNotices.pin");
  });
  it("cleans up late main-window history subscriptions without updating after unmount", async () => {
    const delayed = deferred<() => void>(); const stop = vi.fn();
    mock.listen.mockReturnValue(delayed.promise);
    const result = deferred<AssistantNotice[]>(); mock.invoke.mockReturnValue(result.promise);
    await act(async () => root.render(<ReminderPopover />));
    await act(async () => root.render(null));
    await act(async () => { delayed.resolve(stop); result.resolve([notice]); });
    expect(stop).toHaveBeenCalledTimes(2); expect(container.textContent).toBe("");
    expect(mock.invoke).toHaveBeenCalledTimes(2);
  });
  it("keeps the disabled bell neutral and history actionable while hiding inline asides", async () => {
    history = [notice, { ...notice, kind: "aside", read: true, id: "old-aside", tease: "An old thought" }];
    notices = [{ ...notice, kind: "aside" }];
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_list" ? notices : command === "assistant_notices_history" ? history : command === "assistant_notices_status" ? { ...status, enabled: false } : true);
    await act(async () => root.render(<><ReminderPopover /><InlineAside source={notice.source} /></>));
    expect(container.querySelector("article")).toBeNull();
    expect(container.querySelector(".assistant-notices-count")).toBeNull();
    expect(container.querySelector("button")!.getAttribute("aria-label")).toBe("assistantNotices.disabledStatus");
    await act(async () => container.querySelector("button")!.click());
    const dialog = document.querySelector('[role="dialog"]')!;
    expect(dialog.textContent).toContain("An old thought");
    const enable = Array.from(dialog.querySelectorAll("button")).find(node => node.textContent === "assistantNotices.enabled")!;
    await act(async () => enable.click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_configure", { config: noticeConfig(status), expectedRevision: 1 });
  });
  it.each(["overlay", "history", "inline"] as const)("recovers %s data after an initial read failure without a native event", async surface => {
    let failed = true;
    const row = { ...notice, kind: surface === "overlay" ? "completion" as const : "aside" as const, tease: "Recovered aside" };
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "assistant_notices_list" || command === "assistant_notices_history") {
        if (failed) throw new Error("temporarily unavailable");
        return [row];
      }
      return command === "assistant_notices_status" ? status : true;
    });
    await act(async () => root.render(surface === "overlay" ? <AssistantNoticesOverlay /> : surface === "history" ? <ReminderPopover /> : <InlineAside source={notice.source} />));
    if (surface === "history") await act(async () => container.querySelector("button")!.click());
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("assistantNotices.loadError");
    const priorSubscriptions = mock.listen.mock.calls.length;
    failed = false;
    const retry = Array.from(document.querySelectorAll("button")).find(node => node.textContent === "assistantNotices.retry")!;
    await act(async () => retry.click());
    expect(document.querySelector("article")?.textContent).toContain(surface === "overlay" ? notice.body : "Recovered aside");
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(mock.listen.mock.calls.length).toBe(priorSubscriptions + 2);
  });
  it.each(["overlay", "history", "inline"] as const)("rebuilds failed %s subscriptions even when the initial read succeeds", async surface => {
    notices = [{ ...notice, kind: "aside" }]; history = notices;
    mock.listen.mockRejectedValue(new Error("listener unavailable"));
    await act(async () => root.render(surface === "overlay" ? <AssistantNoticesOverlay /> : surface === "history" ? <ReminderPopover /> : <InlineAside source={notice.source} />));
    if (surface === "history") await act(async () => container.querySelector("button")!.click());
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("assistantNotices.loadError");
    const stop = vi.fn();
    mock.listen.mockResolvedValue(stop);
    const retry = Array.from(document.querySelectorAll("button")).find(node => node.textContent === "assistantNotices.retry")!;
    await act(async () => retry.click());
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(document.querySelector("article")).not.toBeNull();
    expect(mock.listen).toHaveBeenCalledTimes(4);
    await act(async () => root.render(null));
    expect(stop).toHaveBeenCalledTimes(2);
  });
  it("isolates pre-retry requests and late listeners from the recovered feed", async () => {
    const oldRead = deferred<AssistantNotice[]>();
    const oldListener = deferred<() => void>(); const oldStop = vi.fn();
    mock.listen.mockRejectedValueOnce(new Error("listener failed")).mockReturnValueOnce(oldListener.promise);
    mock.invoke.mockImplementation((command: string) => command === "assistant_notices_list" ? oldRead.promise : Promise.resolve(command === "assistant_notices_status" ? status : true));
    await act(async () => root.render(<AssistantNoticesOverlay />));
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_list" ? [{ ...notice, body: "Fresh result" }] : command === "assistant_notices_status" ? status : true);
    await act(async () => button("assistantNotices.retry").click());
    expect(container.textContent).toContain("Fresh result");
    await act(async () => { oldRead.resolve([{ ...notice, body: "Stale result" }]); oldListener.resolve(oldStop); });
    expect(container.textContent).toContain("Fresh result"); expect(container.textContent).not.toContain("Stale result");
    expect(oldStop).toHaveBeenCalledOnce();
  });
  it("reports an unconfigured fixed observer without disabling completion preferences", async () => {
    mock.invoke.mockResolvedValue({ ...status, observerAvailable: false });
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("assistantNotices.observerUnavailable");
    expect(container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.enabled"]')!.disabled).toBe(false);
  });
  it("reports observer runtime failures independently and permits explicit new preferences after import failure", async () => {
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_status" ? { ...status, reason: "observer_timeout" } : []);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("assistantNotices.observerUnavailable");
    expect(container.textContent).not.toContain("assistantNotices.unavailable");
    await act(async () => callbacks["assistant-notices://status"]({ payload: { ...status, revision: 2, reason: "legacy_preferences_unavailable" } }));
    expect(container.textContent).toContain("assistantNotices.legacyPreferencesUnavailable");
    expect(button("assistantNotices.save").disabled).toBe(false);
    mock.invoke.mockResolvedValueOnce({ ...status, revision: 3 });
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", { config: noticeConfig(status), expectedRevision: 2 });
  });
  it.each(["status", "listen"] as const)("recovers settings after initial %s failure without events", async failure => {
    if (failure === "status") mock.invoke.mockRejectedValue(new Error("status unavailable"));
    else mock.listen.mockRejectedValue(new Error("listener unavailable"));
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("assistantNotices.settingsError");
    mock.invoke.mockImplementation(async (command: string) => audioResponse(command) ?? { ...status, paused: true });
    const stop = vi.fn(); mock.listen.mockResolvedValue(stop);
    await act(async () => button("assistantNotices.reloadSettings").click());
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.paused"]')!.checked).toBe(true);
    expect(mock.listen.mock.calls.filter(([event]) => event === "assistant-notices://status")).toHaveLength(2);
    await act(async () => root.render(null)); expect(stop).toHaveBeenCalledTimes(3);
  });
  it("ignores an old settings read after reconnect and does not expose native reason codes", async () => {
    const oldStatus = deferred<AssistantNoticesStatus>();
    mock.listen.mockRejectedValueOnce(new Error("subscription failed"));
    mock.invoke.mockReturnValueOnce(oldStatus.promise);
    await act(async () => root.render(<AssistantNoticesControl />));
    mock.invoke.mockResolvedValue({ ...status, available: false, paused: true, reason: "internal_sensitive_code" });
    await act(async () => button("assistantNotices.reloadSettings").click());
    await act(async () => oldStatus.resolve(status));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.paused"]')!.checked).toBe(true);
    expect(container.textContent).toContain("assistantNotices.unavailable");
    expect(container.textContent).not.toContain("internal_sensitive_code");
  });
  it("renders persona color styling on single asides and split debate UI on adversarial asides", async () => {
    notices = [
      {
        ...notice,
        id: "aside-single-persona",
        kind: "aside",
        createdAtMs: 10,
        observer: { engine: "agy_vertex", model: "gemini-4-argon", effort: "medium", persona: "red_team" },
        tease: "边界条件还没测",
        body: "超时取消分支尚未覆盖。",
      },
      {
        ...notice,
        id: "aside-adversarial",
        kind: "aside",
        createdAtMs: 20,
        observer: { engine: "agy_vertex", model: "gemini-4-argon", effort: "medium", persona: "architect" },
        entries: [
          {
            observer: { engine: "agy_vertex", model: "gemini-4-argon", effort: "medium", persona: "architect" },
            tease: "先拆独立边界再迭代",
            body: "长远看状态隔离更稳。",
          },
          {
            observer: { engine: "codex", model: "gpt-5.4", effort: "high", persona: "minimalist" },
            tease: "当前体量直接内聚更简明",
            body: "过早抽象徒增维护成本。",
          },
        ],
        tease: "先拆独立边界再迭代",
        body: "fallback",
      },
    ];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    const cards = Array.from(container.querySelectorAll("article"));
    expect(cards).toHaveLength(2);
    const [advCard, singleCard] = cards;
    expect(advCard.classList.contains("assistant-notice--adversarial")).toBe(true);
    const disclosure = button("assistantNotices.expandDebate");
    expect(disclosure.getAttribute("aria-haspopup")).toBe("dialog");
    expect(advCard.querySelectorAll(".assistant-notice-stance")).toHaveLength(2);
    expect(button("assistantNotices.adoptStanceA")).toBeDefined();
    expect(button("assistantNotices.adversarialDraft")).toBeDefined();
    await expandDebate();
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open_debate", { id: "aside-adversarial", liveDebate: true });
    expect(mock.invoke).not.toHaveBeenCalledWith("assistant_notices_open", expect.anything());
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_debate_presented")).toBe(false);
    expect(advCard.querySelector(".assistant-notice-vs")?.textContent).toBe("VS");
    const stances = Array.from(advCard.querySelectorAll(".assistant-notice-stance"));
    expect(stances).toHaveLength(2);
    expect(stances[0].getAttribute("data-persona")).toBe("architect");
    expect(stances[1].getAttribute("data-persona")).toBe("minimalist");
    expect(stances[0].textContent).toContain("Gemini 4 Argon · medium");
    expect(stances[1].textContent).toContain("gpt-5.4 · high");
    // Full reasoning belongs to the separate comparison window.
    expect(stances[0].textContent).not.toContain("长远看状态隔离更稳。");
    expect(stances[1].textContent).not.toContain("过早抽象徒增维护成本。");
    expect(advCard.textContent).toContain("assistantNotices.chooseStance");
    const chooseB = button("assistantNotices.adoptStanceB");
    expect(stances[1].compareDocumentPosition(chooseB) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await act(async () => chooseB.click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: "aside-adversarial", action: "draft", entryIndex: 1, liveDebate: true });
    const draftBoth = Array.from(advCard.querySelectorAll("button")).find(node => node.textContent === "assistantNotices.adversarialDraft")!;
    await act(async () => draftBoth.click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: "aside-adversarial", action: "draft", liveDebate: true });
    // Single aside keeps persona badge and model label distinct and omits degraded notice when healthy.
    expect(singleCard.classList.contains("assistant-notice--persona")).toBe(true);
    expect(singleCard.getAttribute("data-persona")).toBe("red_team");
    expect(singleCard.querySelector(".assistant-notice-persona")?.getAttribute("data-persona")).toBe("red_team");
    expect(singleCard.querySelector(".assistant-notice-kind")?.textContent).toBe("Gemini 4 Argon · medium");
    expect(singleCard.querySelector(".assistant-notice-degraded")).toBeNull();
  });
  it("keeps new desktop debates anonymous while revealing identities in history without counting history", async () => {
    await act(async () => root.render(<NoticeCard notice={debate} reload={() => {}} liveDebate />));
    await expandDebate();
    expect(container.textContent).toContain("assistantNotices.stanceA");
    expect(container.textContent).toContain("assistantNotices.stanceB");
    expect(container.textContent).toContain("assistantNotices.chooseBlindStance");
    expect(container.textContent).not.toContain("First argument 中文 😀");
    expect(container.textContent).not.toContain("Second argument");
    expect(container.querySelector("[data-persona]")).toBeNull();
    expect(container.querySelector(".assistant-notice-stance-model")).toBeNull();
    expect(container.querySelectorAll(".assistant-notice-stance-tease")[0].textContent).toBe("First view");
    await act(async () => root.render(<NoticeCard notice={debate} reload={() => {}} archived />));
    expect(container.querySelector(".assistant-notice-stance-model")).toBeNull();
    await act(async () => root.render(<NoticeCard notice={{ ...debate, read: true }} reload={() => {}} archived />));
    await expandDebate();
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open_debate", { id: debate.id });
    expect(container.textContent).toContain("astra · high");
    expect(container.querySelector('[data-persona="architect"]')).not.toBeNull();
    await act(async () => button("assistantNotices.adoptStanceA").click());
    await act(async () => button("assistantNotices.adversarialDraft").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: debate.id, action: "draft", entryIndex: 0 });
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: debate.id, action: "draft" });
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_debate_presented")).toBe(false);
  });
  it("counts only when both desktop summaries have appeared in a visible document, once across feed refreshes", async () => {
    let callback: IntersectionObserverCallback = () => {};
    const observe = vi.fn(); const disconnect = vi.fn();
    vi.stubGlobal("IntersectionObserver", class { constructor(cb: IntersectionObserverCallback) { callback = cb; } observe = observe; disconnect = disconnect; });
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    notices = [debate];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    expect(observe).toHaveBeenCalledTimes(2);
    await expandDebate();
    const targets = observe.mock.calls.map(([target]) => target);
    expect(targets).toHaveLength(2);
    const emit = async (target: Element) => act(async () => callback([{ target, isIntersecting: true, intersectionRatio: 1 } as IntersectionObserverEntry], {} as IntersectionObserver));
    await emit(targets[0]); await emit(targets[1]);
    const presented = () => mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_debate_presented");
    expect(presented()).toHaveLength(0);
    visibility.mockReturnValue("visible");
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    expect(presented()).toEqual([["assistant_notices_debate_presented", { id: debate.id }]]);
    await act(async () => callbacks["assistant-notices://changed"]({ payload: null }));
    await emit(targets[1]);
    expect(presented()).toHaveLength(1);
    await act(async () => root.render(null));
    expect(disconnect).toHaveBeenCalledOnce();
    expect(container.querySelector(".assistant-notice-stance")).toBeNull();
    expect(button("assistantNotices.adoptStanceA")).toBeUndefined();
  });
  it("waits for the second view and bounds retries while native overlay is hidden", async () => {
    vi.useFakeTimers();
    let callback: IntersectionObserverCallback = () => {};
    const targets: Element[] = [];
    vi.stubGlobal("IntersectionObserver", class { constructor(cb: IntersectionObserverCallback) { callback = cb; } observe(target: Element) { targets.push(target); } disconnect() {} });
    const original = mock.invoke.getMockImplementation()!;
    mock.invoke.mockImplementation((command: string, args: unknown) => command === "assistant_notices_debate_presented" ? Promise.resolve(false) : original(command, args));
    notices = [debate];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    await expandDebate();
    const emit = async (target: Element) => act(async () => callback([{ target, isIntersecting: true, intersectionRatio: 1 } as IntersectionObserverEntry], {} as IntersectionObserver));
    const presented = () => mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_debate_presented");
    await emit(targets[0]);
    expect(presented()).toHaveLength(0);
    await act(async () => callback([{ target: targets[0], isIntersecting: false, intersectionRatio: 0 } as IntersectionObserverEntry], {} as IntersectionObserver));
    await emit(targets[1]);
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(presented()).toHaveLength(3);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(presented()).toHaveLength(3);
  });
  it("keeps inline debates blind and waits for the pending presentation acknowledgement before drafting", async () => {
    const presented = deferred<boolean>();
    let callback: IntersectionObserverCallback = () => {};
    const targets: Element[] = [];
    vi.stubGlobal("IntersectionObserver", class { constructor(cb: IntersectionObserverCallback) { callback = cb; } observe(target: Element) { targets.push(target); } disconnect() {} });
    const original = mock.invoke.getMockImplementation()!;
    mock.invoke.mockImplementation((command: string, args: unknown) => command === "assistant_notices_debate_presented" ? presented.promise : original(command, args));
    notices = [debate];
    await act(async () => root.render(<InlineAside source={notice.source} />));
    await expandDebate();
    expect(container.textContent).toContain("assistantNotices.stanceA");
    expect(container.querySelector("[data-persona]")).toBeNull();
    await act(async () => callback(targets.map(target => ({ target, isIntersecting: true, intersectionRatio: 1 } as IntersectionObserverEntry)), {} as IntersectionObserver));
    await act(async () => button("assistantNotices.adoptStanceA").click());
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_open")).toBe(false);
    await act(async () => presented.resolve(true));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: debate.id, action: "draft", entryIndex: 0, liveDebate: true });
    expect(mock.invoke.mock.calls.filter(([command]) => command === "assistant_notices_debate_presented")).toHaveLength(1);
  });
  it("does not let a hung presentation request block drafting beyond 350ms", async () => {
    vi.useFakeTimers();
    let callback: IntersectionObserverCallback = () => {};
    const targets: Element[] = [];
    vi.stubGlobal("IntersectionObserver", class { constructor(cb: IntersectionObserverCallback) { callback = cb; } observe(target: Element) { targets.push(target); } disconnect() {} });
    mock.invoke.mockImplementation((command: string) => command === "assistant_notices_debate_presented" ? new Promise(() => {}) : Promise.resolve(true));
    await act(async () => root.render(<NoticeCard notice={debate} reload={() => {}} liveDebate />));
    await expandDebate();
    await act(async () => callback(targets.map(target => ({ target, isIntersecting: true, intersectionRatio: 1 } as IntersectionObserverEntry)), {} as IntersectionObserver));
    await act(async () => button("assistantNotices.adoptStanceA").click());
    await act(async () => vi.advanceTimersByTimeAsync(349));
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_open")).toBe(false);
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: debate.id, action: "draft", entryIndex: 0, liveDebate: true });
  });
  it("falls back to real geometry without IntersectionObserver and excludes zero-sized views", async () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const rect = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ x: 0, y: 0, left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON() {} });
    await act(async () => root.render(<NoticeCard notice={debate} reload={() => {}} liveDebate />));
    await expandDebate();
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_debate_presented")).toBe(false);
    rect.mockReturnValue({ x: 10, y: 10, left: 10, top: 10, right: 100, bottom: 30, width: 90, height: 20, toJSON() {} });
    await act(async () => window.dispatchEvent(new Event("resize")));
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_debate_presented", { id: debate.id });
  });
  it("still drafts a chosen view without claiming exposure when its counterpart has not appeared", async () => {
    vi.stubGlobal("IntersectionObserver", class { observe() {} disconnect() {} });
    await act(async () => root.render(<NoticeCard notice={debate} reload={() => {}} liveDebate />));
    await expandDebate();
    await act(async () => button("assistantNotices.adoptStanceA").click());
    expect(mock.invoke).toHaveBeenCalledWith("assistant_notices_open", { id: debate.id, action: "draft", entryIndex: 0, liveDebate: true });
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_debate_presented")).toBe(false);
  });
  it.each(["single", "degraded", "inactive", "history"])("does not count %s as a live debate", async surface => {
    const row = surface === "single" ? { ...debate, entries: undefined } : surface === "degraded" ? { ...debate, degraded: { stage: "primary" as const, engine: "agy", model: "gemini", effort: "high", reason: "observer_timeout" } } : debate;
    const observe = vi.fn();
    vi.stubGlobal("IntersectionObserver", class { observe = observe; disconnect() {} });
    await act(async () => root.render(<NoticeCard notice={row} reload={() => {}} liveDebate={surface !== "inactive"} archived={surface === "history"} />));
    if (surface !== "single") await expandDebate();
    expect(observe).not.toHaveBeenCalled();
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_debate_presented")).toBe(false);
  });
  it("shows explicit degraded reason on single-card adversarial fallback and surfaces invalid request in settings", async () => {
    notices = [{
      ...notice,
      id: "aside-degraded",
      kind: "aside",
      createdAtMs: 30,
      observer: { engine: "claude", model: "opus", effort: "xhigh", persona: "minimalist" },
      degraded: { stage: "primary", engine: "agy", model: "gemini-4-neon-xhigh", effort: "xhigh", reason: "observer_timeout" },
      tease: "极简单视角",
      body: "主来源超时后补位。",
    }];
    await act(async () => root.render(<AssistantNoticesOverlay />));
    const degraded = container.querySelector<HTMLElement>(".assistant-notice-degraded")!;
    expect(degraded).not.toBeNull();
    expect(degraded.getAttribute("data-degraded-stage")).toBe("primary");
    expect(degraded.getAttribute("data-degraded-reason")).toBe("observer_timeout");
    expect(degraded.textContent).toContain("assistantNotices.degradedBanner");
    expect(button("assistantNotices.expandDebate")).toBeUndefined();
    mock.invoke.mockImplementation(async (command: string) => command === "assistant_notices_status" ? { ...status, reason: "observer_invalid_request" } : []);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.textContent).toContain("assistantNotices.observerInvalidRequest");
  });
  it("enables adversarial mode, configures a second generator model, and reports secondary unavailability", async () => {
    mock.models.mockResolvedValue([{ engine: "codex", id: "astra", name: "Astra", provider: "Selected provider", supportsEffort: true, effortLevels: ["medium", "high"], resolvedModel: null }]);
    mock.providers.mockResolvedValue({ codex: { current: "custom", providers: { custom: { name: "Selected provider" } } } });
    if (!globalThis.CSS) vi.stubGlobal("CSS", {});
    if (!CSS.escape) CSS.escape = value => value.replace(/[^a-zA-Z0-9_-]/g, character => `\\${character}`);
    await act(async () => root.render(<AssistantNoticesControl />));
    const advModelButton = () => container.querySelector('[data-setting-anchor="adversarialModel"] button')!;
    expect(advModelButton().hasAttribute("disabled")).toBe(true);
    const advSwitch = container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.adversarialEnabled"]')!;
    await act(async () => advSwitch.click());
    expect(advModelButton().hasAttribute("disabled")).toBe(false);
    const press = async (element: Element) => act(async () => { for (const type of ["pointerdown", "mousedown", "mouseup", "click"]) element.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true })); });
    await press(advModelButton());
    const option = [...document.querySelectorAll('[role="option"]')].find(element => element.textContent?.includes("Astra"))!;
    expect(option).toBeDefined();
    await press(option);
    const saved = { ...status, adversarialEnabled: true, adversarialEngine: "codex", adversarialModel: "astra", adversarialEffort: "medium", adversarialAvailable: false, revision: 2 };
    mock.invoke.mockResolvedValueOnce(saved);
    await act(async () => button("assistantNotices.save").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("assistant_notices_configure", {
      config: { ...noticeConfig(status), adversarialEnabled: true, adversarialEngine: "codex", adversarialModel: "astra", adversarialEffort: "medium" },
      expectedRevision: 1,
    });
    expect(container.textContent).toContain("assistantNotices.adversarialUnavailable");
  });
  it("shows sticky unsaved-changes bar on edit and discards draft edits without invoking save", async () => {
    await act(async () => root.render(<AssistantNoticesControl />));
    const saveBar = () => container.querySelector<HTMLElement>(".assistant-notices-save-bar")!;
    expect(saveBar().getAttribute("data-dirty")).toBe("false");
    expect(button("assistantNotices.discardChanges")).toBeUndefined();
    const advSwitch = container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.adversarialEnabled"]')!;
    await act(async () => advSwitch.click());
    expect(advSwitch.checked).toBe(true);
    expect(saveBar().getAttribute("data-dirty")).toBe("true");
    expect(saveBar().textContent).toContain("assistantNotices.unsavedChanges");
    await act(async () => button("assistantNotices.discardChanges").click());
    expect(advSwitch.checked).toBe(false);
    expect(saveBar().getAttribute("data-dirty")).toBe("false");
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_configure")).toBe(false);
  });
  it("persists unsaved notice and audio edits across unmount/remount and clears them on save", async () => {
    await act(async () => root.render(<AssistantNoticesControl />));
    await act(async () => container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.adversarialEnabled"]')!.click());
    await act(async () => container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.quietHours"]')!.click());
    // Simulate switching settings sections or restarting the desktop shell without clicking Save.
    await act(async () => root.render(null));
    expect(mock.invoke.mock.calls.some(([command]) => command === "assistant_notices_configure" || command === "assistant_notices_audio_configure")).toBe(false);
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.adversarialEnabled"]')!.checked).toBe(true);
    expect(container.querySelector<HTMLInputElement>('input[aria-label="assistantNotices.quietHours"]')!.checked).toBe(false);
    expect(container.querySelector<HTMLElement>(".assistant-notices-save-bar")?.getAttribute("data-dirty")).toBe("true");
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "assistant_notices_configure") return { ...status, adversarialEnabled: true, revision: 2 };
      if (command === "assistant_notices_audio_configure") return { ...audioView, settings: { ...audioSettings, quietHours: false }, revision: 2 };
      return audioResponse(command) ?? (command === "assistant_notices_status" ? { ...status, adversarialEnabled: true, revision: 2 } : []);
    });
    await act(async () => button("assistantNotices.save").click());
    expect(container.querySelector<HTMLElement>(".assistant-notices-save-bar")?.getAttribute("data-dirty")).toBe("false");
    expect(localStorage.getItem("ccgui-next.assistantNoticesDraft:v1")).toBeNull();
    expect(localStorage.getItem("ccgui-next.completionAudioDraft:v1")).toBeNull();
    // Corrupt stored draft entries must be ignored safely without breaking the page.
    localStorage.setItem("ccgui-next.assistantNoticesDraft:v1", "{bad-json");
    await act(async () => root.render(null));
    await act(async () => root.render(<AssistantNoticesControl />));
    expect(container.querySelector<HTMLElement>(".assistant-notices-save-bar")?.getAttribute("data-dirty")).toBe("false");
  });
});
