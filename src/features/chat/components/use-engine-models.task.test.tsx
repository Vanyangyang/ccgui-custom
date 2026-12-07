import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "@/lib/i18n";
import type { EngineInfo } from "@/lib/ipc";
import { useEngineModels, type EngineModelsState } from "./use-engine-models";
import { publishedCursorCatalog, publishCursorCatalog } from "@/components/application/ai-chat/cursor-models";

const mocks = vi.hoisted(() => ({ getCliConfig: vi.fn(), getAppSettings: vi.fn(), listEngineModels: vi.fn(), cursorModelCatalog: vi.fn() }));
vi.mock("@/lib/ipc", () => ({ ipc: mocks }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const engines = ["cursor", "codex", "claude"].map(id => ({ id, enabled: true, available: true })) as EngineInfo[];
const models = { cursor: "opus-high", codex: "missing-codex" };
const providers = {};

describe("useEngineModels task isolation", () => {
  let container: HTMLDivElement;
  let root: Root;
  let state: EngineModelsState;
  const pinModels = vi.fn(async (_updates: Record<string, string>) => {});
  function Harness({ scope = "task", engineList = engines }: { scope?: "task" | "chat"; engineList?: EngineInfo[] }) {
    state = useEngineModels(engineList, models, pinModels, providers, undefined, scope);
    return null;
  }
  beforeEach(() => {
    vi.resetAllMocks();
    mocks.getCliConfig.mockResolvedValue({});
    mocks.getAppSettings.mockResolvedValue({});
    mocks.listEngineModels.mockImplementation(async (engine: string) => ({ authoritative: true, models: [
      { id: engine === "cursor" ? "opus-high" : `${engine}-default`, name: "Catalog model" },
    ] }));
    mocks.cursorModelCatalog.mockResolvedValue([{ id: "opus", name: "Opus", parameters: [
      { id: "effort", name: "Effort", options: [{ value: "low", label: "Low" }, { value: "high", label: "High" }] },
    ] }]);
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(() => { act(() => root.unmount()); container.remove(); });

  it.each(["disabled", "unavailable"])("never probes Cursor automatically or on refresh when %s", async condition => {
    const engineList = engines.map(engine => engine.id === "cursor"
      ? { ...engine, enabled: condition !== "disabled", available: condition !== "unavailable" } : engine);
    await act(async () => root.render(<Harness scope="chat" engineList={engineList} />));
    await act(async () => state.refresh());
    expect(mocks.cursorModelCatalog).not.toHaveBeenCalled();
    expect(mocks.listEngineModels.mock.calls.some(([engine]) => engine === "cursor")).toBe(false);
    expect(state.cursorPickerModels).toEqual([]);
    expect(pinModels.mock.calls.some(([updates]) => "cursor" in updates)).toBe(false);
  });

  it("loads the Grok Build model list when enabled in CLI Management", async () => {
    const grok = { id: "grok", available: true, enabled: false } as EngineInfo;
    await act(async () => root.render(<Harness scope="chat" engineList={[grok]} />));
    await act(async () => state.refresh());
    expect(mocks.listEngineModels).not.toHaveBeenCalled();

    mocks.listEngineModels.mockResolvedValueOnce({
      authoritative: true,
      models: [{ id: "grok-4.7", name: "Grok 4.7", provider: "grok" }],
    });
    await act(async () => root.render(<Harness scope="chat" engineList={[{ ...grok, enabled: true }]} />));
    expect(mocks.listEngineModels).toHaveBeenCalledWith("grok", undefined);
    expect(state.modelsByEngine.grok.map(model => model.id)).toContain("grok-4.7");
  });

  it("reports a Grok Build refresh failure without discarding its last catalog", async () => {
    const grok = { id: "grok", available: true, enabled: true } as EngineInfo;
    await act(async () => root.render(<Harness scope="chat" engineList={[grok]} />));
    mocks.listEngineModels.mockRejectedValueOnce(new Error("grok_auth_required"));

    await act(async () => {
      await expect(state.refresh()).rejects.toThrow("grok_auth_required");
    });
    expect(state.failedEngines.grok).toBe(true);
    expect(state.modelsByEngine.grok.map(model => model.id)).toContain("grok-default");
  });

  it("ignores both late Cursor catalog responses after disabling without publishing or pinning", async () => {
    const priorCatalog = publishedCursorCatalog();
    const priorParams = localStorage.getItem("ccgui.cursor.model-parameters");
    const acp = Promise.withResolvers<unknown>();
    const text = Promise.withResolvers<unknown>();
    mocks.cursorModelCatalog.mockReturnValue(acp.promise);
    mocks.listEngineModels.mockImplementation((engine: string) => engine === "cursor" ? text.promise : Promise.resolve({ models: [] }));
    try {
      await act(async () => root.render(<Harness scope="chat" />));
      expect(mocks.cursorModelCatalog).toHaveBeenCalledOnce();
      const disabled = engines.map(engine => engine.id === "cursor" ? { ...engine, enabled: false } : engine);
      await act(async () => root.render(<Harness scope="chat" engineList={disabled} />));
      const publishedBeforeReply = publishedCursorCatalog();
      pinModels.mockClear();
      await act(async () => {
        acp.resolve([{ id: "opus", name: "Late model", parameters: [] }]);
        text.resolve({ authoritative: true, models: [{ id: "late-default", name: "Late default" }] });
      });
      expect(state.catalogs.cursor).toBeUndefined();
      expect(state.cursorPickerModels).toEqual([]);
      expect(state.pendingEngines.cursor).toBeUndefined();
      expect(pinModels).not.toHaveBeenCalled();
      expect(publishedCursorCatalog()).toEqual(publishedBeforeReply);
      expect(localStorage.getItem("ccgui.cursor.model-parameters")).toBe(priorParams);
      await act(async () => state.refresh());
      expect(mocks.cursorModelCatalog).toHaveBeenCalledOnce();
      expect(mocks.listEngineModels.mock.calls.filter(([engine]) => engine === "cursor")).toHaveLength(1);
    } finally { publishCursorCatalog(priorCatalog); }
  });

  it("loads and explicitly refreshes enabled Cursor and rejects an older response after re-enabling", async () => {
    const priorCatalog = publishedCursorCatalog();
    const priorParams = localStorage.getItem("ccgui.cursor.model-parameters");
    const older = Promise.withResolvers<unknown>();
    mocks.cursorModelCatalog.mockReturnValueOnce(older.promise);
    try {
      await act(async () => root.render(<Harness scope="chat" />));
      const disabled = engines.map(engine => engine.id === "cursor" ? { ...engine, enabled: false } : engine);
      await act(async () => root.render(<Harness scope="chat" engineList={disabled} />));
      mocks.cursorModelCatalog.mockResolvedValue([{ id: "fresh", name: "Fresh", parameters: [] }]);
      await act(async () => root.render(<Harness scope="chat" />));
      expect(state.cursorPickerModels.map(model => model.id)).toEqual(["fresh"]);
      await act(async () => older.resolve([{ id: "old", name: "Old", parameters: [] }]));
      expect(state.cursorPickerModels.map(model => model.id)).toEqual(["fresh"]);
      mocks.cursorModelCatalog.mockResolvedValue([{ id: "refreshed", name: "Refreshed", parameters: [] }]);
      await act(async () => state.refresh());
      expect(state.cursorPickerModels.map(model => model.id)).toEqual(["refreshed"]);
      expect(mocks.cursorModelCatalog).toHaveBeenCalledTimes(3);
    } finally {
      publishCursorCatalog(priorCatalog);
      if (priorParams === null) localStorage.removeItem("ccgui.cursor.model-parameters"); else localStorage.setItem("ccgui.cursor.model-parameters", priorParams);
    }
  });

  it("does not pin unset or stale models, collapse slugs, seed parameters, or publish a catalog", async () => {
    const previousParams = localStorage.getItem("ccgui.cursor.model-parameters");
    const previousCatalog = publishedCursorCatalog();
    const existingParams = JSON.stringify({ opus: { effort: "low" } });
    const existingCatalog = [{ id: "existing-chat-model", name: "Chat model", parameters: [] }];
    try {
      localStorage.setItem("ccgui.cursor.model-parameters", existingParams);
      publishCursorCatalog(existingCatalog);
      await act(async () => root.render(<Harness />));
      expect(state!.modelsByEngine.cursor.map(model => model.id)).toEqual(["opus-high"]);
      expect(state!.modelsByEngine.codex.map(model => model.id)).toEqual(["codex-default"]);
      expect(state!.cursorPickerModels).toEqual([]);
      expect(pinModels).not.toHaveBeenCalled();
      expect(mocks.cursorModelCatalog).not.toHaveBeenCalled();
      await act(async () => state!.refresh());
      expect(mocks.listEngineModels).toHaveBeenCalledTimes(6);
      expect(pinModels).not.toHaveBeenCalled();
      expect(mocks.cursorModelCatalog).not.toHaveBeenCalled();
      expect(localStorage.getItem("ccgui.cursor.model-parameters")).toBe(existingParams);
      expect(publishedCursorCatalog()).toEqual(existingCatalog);
    } finally {
      if (previousParams === null) localStorage.removeItem("ccgui.cursor.model-parameters"); else localStorage.setItem("ccgui.cursor.model-parameters", previousParams);
      publishCursorCatalog(previousCatalog);
    }
  });

  it.each(["config", "catalog"])("rejects failed %s refresh and retains the previous catalog without repairing selections", async (failure) => {
    await act(async () => root.render(<Harness />));
    const priorCatalog = state!.catalogs;
    if (failure === "config") mocks.getCliConfig.mockRejectedValue(new Error("config offline"));
    else mocks.listEngineModels.mockRejectedValue(new Error("catalog offline"));
    await act(async () => { await expect(state!.refresh()).rejects.toThrow(); });
    expect(state!.catalogs.cursor).toEqual(priorCatalog.cursor);
    expect(state!.modelsByEngine.cursor.map(model => model.id)).toEqual(["opus-high"]);
    if (failure === "config") expect(state!.configStatus).toBe("error");
    else expect(state!.failedEngines.cursor).toBeTruthy();
    expect(pinModels).not.toHaveBeenCalled();
    expect(mocks.cursorModelCatalog).not.toHaveBeenCalled();
  });

  it("keeps the normal chat default repair behavior", async () => {
    const previousParams = localStorage.getItem("ccgui.cursor.model-parameters");
    const previousCatalog = publishedCursorCatalog();
    try {
      await act(async () => root.render(<Harness scope="chat" />));
      expect(mocks.cursorModelCatalog).toHaveBeenCalled();
      expect(pinModels.mock.calls.some(([updates]) => updates.codex === "codex-default" && updates.claude === "claude-default")).toBe(true);
    } finally {
      if (previousParams === null) localStorage.removeItem("ccgui.cursor.model-parameters"); else localStorage.setItem("ccgui.cursor.model-parameters", previousParams);
      publishCursorCatalog(previousCatalog);
    }
  });

  it("surfaces Cursor auth-required error, ignores dev-profile guard, and clears on forced refresh", async () => {
    const previousCatalog = publishedCursorCatalog();
    try {
      mocks.cursorModelCatalog.mockRejectedValueOnce("cursor_auth_required: Sign in to Cursor explicitly before refreshing models");
      await act(async () => root.render(<Harness scope="chat" />));
      expect(state.cursorCatalogError).toBe("auth");
      mocks.cursorModelCatalog.mockResolvedValueOnce([{ id: "grok-4.7", name: "Grok 4.7", parameters: [] }]);
      await act(async () => state.refresh());
      expect(mocks.cursorModelCatalog).toHaveBeenLastCalledWith(true);
      expect(state.cursorCatalogError).toBeNull();
      expect(state.cursorPickerModels.map(model => model.id)).toEqual(["grok-4.7"]);

      mocks.cursorModelCatalog.mockRejectedValueOnce("Cursor automatic model discovery is disabled in development profiles");
      await act(async () => state.refresh());
      expect(state.cursorCatalogError).toBeNull();
    } finally {
      publishCursorCatalog(previousCatalog);
    }
  });
});
