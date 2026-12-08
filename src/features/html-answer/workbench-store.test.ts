// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  HTML_ZOOM_LEVELS,
  registerSidePanelOpener,
  useHtmlWorkbenchStore,
  type HtmlAnswerEntry,
} from "./workbench-store";
import { downloadStandaloneHtml, sanitizeHtmlFilename } from "./export-html";

function makeEntry(overrides: Partial<HtmlAnswerEntry> & { id: string }): HtmlAnswerEntry {
  return {
    sessionKey: "session-1",
    workspacePath: "/workspace/demo",
    source: "<section><h1>Plan</h1></section>",
    title: `Plan ${overrides.id}`,
    summary: "Summary",
    decisionCount: 1,
    headingCount: 2,
    updatedAt: 1000,
    ...overrides,
  };
}

describe("useHtmlWorkbenchStore", () => {
  beforeEach(() => {
    useHtmlWorkbenchStore.getState().resetForTests();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("registers views idempotently, preserves order, and caps 50 views per session", () => {
    const store = useHtmlWorkbenchStore.getState();

    store.registerView(makeEntry({ id: "v1", title: "First" }));
    store.registerView(makeEntry({ id: "v2", title: "Second" }));
    store.registerView(makeEntry({ id: "v1", title: "First Updated", updatedAt: 2000 }));

    let state = useHtmlWorkbenchStore.getState();
    expect(state.sessionOrder["session-1"]).toEqual(["v1", "v2"]);
    expect(state.views["v1"]?.title).toBe("First Updated");

    // Moving a view to another session cleans up the previous session bucket.
    store.registerView(makeEntry({ id: "v2", sessionKey: "session-2" }));
    state = useHtmlWorkbenchStore.getState();
    expect(state.sessionOrder["session-1"]).toEqual(["v1"]);
    expect(state.sessionOrder["session-2"]).toEqual(["v2"]);

    // Eviction above 50 entries cleans views, annotations, decisions, and stale activeViewId.
    store.addAnnotation("v1", { quote: "old", kind: "comment", note: "old note" });
    store.setDecisionChoice("v1", {
      decisionId: "D1",
      optionId: "a",
      optionLabel: "Option A",
    });
    store.selectView("v1");

    for (let i = 3; i <= 55; i += 1) {
      store.registerView(makeEntry({ id: `v${i}`, sessionKey: "session-1" }));
    }

    state = useHtmlWorkbenchStore.getState();
    expect(state.sessionOrder["session-1"]).toHaveLength(50);
    expect(state.sessionOrder["session-1"]?.[0]).toBe("v6");
    expect(state.sessionOrder["session-1"]?.[49]).toBe("v55");
    expect(state.views["v1"]).toBeUndefined();
    expect(state.annotationsByView["v1"]).toBeUndefined();
    expect(state.decisionsByView["v1"]).toBeUndefined();
    expect(state.activeViewId).toBeNull();
  });

  it("opens side panel via registered openers safely while selectView stays silent", () => {
    const store = useHtmlWorkbenchStore.getState();
    const brokenOpener = vi.fn(() => {
      throw new Error("boom");
    });
    const healthyOpener = vi.fn();

    const unsubBroken = registerSidePanelOpener(brokenOpener);
    const unsubHealthy = registerSidePanelOpener(healthyOpener);

    store.openInSidePanel("view-a");
    expect(useHtmlWorkbenchStore.getState().activeViewId).toBe("view-a");
    expect(brokenOpener).toHaveBeenCalledTimes(1);
    expect(healthyOpener).toHaveBeenCalledTimes(1);

    // selectView changes selection without triggering openers.
    store.selectView("view-b");
    expect(useHtmlWorkbenchStore.getState().activeViewId).toBe("view-b");
    expect(healthyOpener).toHaveBeenCalledTimes(1);

    unsubBroken();
    store.openInSidePanel("view-c");
    expect(brokenOpener).toHaveBeenCalledTimes(1);
    expect(healthyOpener).toHaveBeenCalledTimes(2);

    unsubHealthy();
    store.closeSidePanel();
    expect(useHtmlWorkbenchStore.getState().activeViewId).toBeNull();
  });

  it("sanitizes, bounds, removes, and clears annotations without splitting emoji", () => {
    const store = useHtmlWorkbenchStore.getState();

    // Whitespace-only note is ignored.
    expect(
      store.addAnnotation("v1", { quote: "hello", kind: "comment", note: "   \n\t " }),
    ).toBeNull();
    expect(useHtmlWorkbenchStore.getState().annotationsByView["v1"]).toBeUndefined();

    // Long quote (>240 emoji) and note (>2000 chars) are safely truncated by code points.
    const longEmojiQuote = `  ${"🚀".repeat(250)}  \n  tail  `;
    const longNote = `  ${"注".repeat(2050)}  `;
    const added = store.addAnnotation("v1", {
      sectionId: " cc-sec-1 ",
      sectionTitle: "  核心   方案  ",
      quote: longEmojiQuote,
      kind: "change",
      note: longNote,
    });
    expect(added).not.toBeNull();
    expect(Array.from(added!.quote)).toHaveLength(240);
    expect(added!.quote).toBe("🚀".repeat(240));
    expect(Array.from(added!.note)).toHaveLength(2000);
    expect(added!.sectionId).toBe("cc-sec-1");
    expect(added!.sectionTitle).toBe("核心 方案");

    // Cap at 100 annotations per view with unique IDs.
    const seenIds = new Set<string>([added!.id]);
    for (let i = 0; i < 105; i += 1) {
      const next = store.addAnnotation("v1", {
        quote: `q-${i}`,
        kind: "question",
        note: `note-${i}`,
      });
      expect(next).not.toBeNull();
      expect(seenIds.has(next!.id)).toBe(false);
      seenIds.add(next!.id);
    }

    let list = useHtmlWorkbenchStore.getState().annotationsByView["v1"] ?? [];
    expect(list).toHaveLength(100);
    expect(list.at(-1)?.note).toBe("note-104");

    // Remove one and clear remaining.
    const targetId = list[0]!.id;
    store.removeAnnotation("v1", targetId);
    list = useHtmlWorkbenchStore.getState().annotationsByView["v1"] ?? [];
    expect(list).toHaveLength(99);
    expect(list.some((item) => item.id === targetId)).toBe(false);

    store.clearAnnotations("v1");
    expect(useHtmlWorkbenchStore.getState().annotationsByView["v1"]).toBeUndefined();
  });

  it("stores, replaces, toggles off, and clears decision choices", () => {
    const store = useHtmlWorkbenchStore.getState();

    store.setDecisionChoice("v1", {
      decisionId: "D1",
      decisionTitle: "缓存策略",
      optionId: "redis",
      optionLabel: "Redis 集群",
    });
    expect(useHtmlWorkbenchStore.getState().decisionsByView["v1"]?.["D1"]).toEqual({
      decisionId: "D1",
      decisionTitle: "缓存策略",
      optionId: "redis",
      optionLabel: "Redis 集群",
    });

    // Picking a different option for D1 replaces it.
    store.setDecisionChoice("v1", {
      decisionId: "D1",
      decisionTitle: "缓存策略",
      optionId: "local",
      optionLabel: "本地 LRU",
    });
    expect(useHtmlWorkbenchStore.getState().decisionsByView["v1"]?.["D1"]?.optionId).toBe(
      "local",
    );

    // Picking the same optionId again toggles it off and cleans up empty bucket.
    store.setDecisionChoice("v1", {
      decisionId: "D1",
      decisionTitle: "缓存策略",
      optionId: "local",
      optionLabel: "本地 LRU",
    });
    expect(useHtmlWorkbenchStore.getState().decisionsByView["v1"]).toBeUndefined();

    // Clear removes all decisions for the view.
    store.setDecisionChoice("v1", {
      decisionId: "D1",
      optionId: "a",
      optionLabel: "A",
    });
    store.setDecisionChoice("v1", {
      decisionId: "D2",
      optionId: "b",
      optionLabel: "B",
    });
    store.clearDecisions("v1");
    expect(useHtmlWorkbenchStore.getState().decisionsByView["v1"]).toBeUndefined();
  });

  it("normalizes and persists zoom and widthMode and handles tocOpen", async () => {
    const store = useHtmlWorkbenchStore.getState();
    expect(store.zoom).toBe(1);
    expect(store.widthMode).toBe("measure");
    expect(store.tocOpen).toBe(false);

    for (const level of HTML_ZOOM_LEVELS) {
      store.setZoom(level);
      expect(useHtmlWorkbenchStore.getState().zoom).toBe(level);
      expect(localStorage.getItem("ccgui.htmlAnswer.zoom")).toBe(String(level));
    }

    // Clamping and float snapping.
    store.setZoom(0.5);
    expect(useHtmlWorkbenchStore.getState().zoom).toBe(0.9);
    store.setZoom(1.0999999999);
    expect(useHtmlWorkbenchStore.getState().zoom).toBe(1.1);
    store.setZoom(2);
    expect(useHtmlWorkbenchStore.getState().zoom).toBe(1.25);
    store.setZoom(Number.NaN);
    expect(useHtmlWorkbenchStore.getState().zoom).toBe(1);

    store.setZoom(1.1);
    store.setWidthMode("full");
    expect(useHtmlWorkbenchStore.getState().widthMode).toBe("full");
    expect(localStorage.getItem("ccgui.htmlAnswer.widthMode")).toBe("full");

    store.setTocOpen(true);
    expect(useHtmlWorkbenchStore.getState().tocOpen).toBe(true);

    // Re-importing the module hydrates persisted zoom & widthMode.
    vi.resetModules();
    const rehydrated = await import("./workbench-store");
    expect(rehydrated.useHtmlWorkbenchStore.getState().zoom).toBe(1.1);
    expect(rehydrated.useHtmlWorkbenchStore.getState().widthMode).toBe("full");
    expect(rehydrated.useHtmlWorkbenchStore.getState().tocOpen).toBe(false);

    // Corrupt localStorage falls back safely to defaults.
    localStorage.setItem("ccgui.htmlAnswer.zoom", "invalid");
    localStorage.setItem("ccgui.htmlAnswer.widthMode", "wide-unknown");
    vi.resetModules();
    const fallback = await import("./workbench-store");
    expect(fallback.useHtmlWorkbenchStore.getState().zoom).toBe(1);
    expect(fallback.useHtmlWorkbenchStore.getState().widthMode).toBe("measure");
  });
});

describe("export-html helpers", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("sanitizes filenames across invalid chars, reserved names, and duplicate extensions", () => {
    expect(sanitizeHtmlFilename("架构方案: v2/最终版?.html")).toBe("架构方案-v2-最终版.html");
    expect(sanitizeHtmlFilename("CON")).toBe("plan.html");
    expect(sanitizeHtmlFilename("   ...   ")).toBe("plan.html");
    expect(sanitizeHtmlFilename()).toBe("plan.html");
  });

  it("triggers an anchor download with sanitized filename and schedules object URL revoke", () => {
    const createUrl = vi.fn(() => "blob:test-url");
    const revokeUrl = vi.fn();
    Object.defineProperty(URL, "createObjectURL", {
      value: createUrl,
      configurable: true,
      writable: true,
    });
    Object.defineProperty(URL, "revokeObjectURL", {
      value: revokeUrl,
      configurable: true,
      writable: true,
    });

    const clickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});
    vi.useFakeTimers();

    try {
      downloadStandaloneHtml("<!doctype html><html></html>", "支付改造: 方案 A");
      expect(createUrl).toHaveBeenCalledTimes(1);
      expect(clickSpy).toHaveBeenCalledTimes(1);
      expect(document.querySelector("a[download]")).toBeNull();

      vi.advanceTimersByTime(10_000);
      expect(revokeUrl).toHaveBeenCalledWith("blob:test-url");
    } finally {
      vi.useRealTimers();
    }
  });
});
