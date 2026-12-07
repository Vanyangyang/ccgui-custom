// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { readBackdropImageMock, setWindowThemeMock, listenMock } = vi.hoisted(() => ({
  readBackdropImageMock: vi.fn(),
  setWindowThemeMock: vi.fn(async () => {}),
  listenMock: vi.fn(async () => () => {}),
}));

vi.mock("@/lib/ipc", () => ({
  ipc: {
    readBackdropImage: readBackdropImageMock,
    setWindowTheme: setWindowThemeMock,
    getAppSettings: vi.fn(async () => ({})),
    refreshAppSettings: vi.fn(async () => ({})),
    updateAppSettings: vi.fn(async () => {}),
  },
}));

vi.mock("@/lib/transport", () => ({
  isWeb: false,
  listen: listenMock,
}));

import {
  applyBackdropPreferences,
  applyBackdropRecipe,
  beginBackdropPersist,
  CHAT_BACKDROP_PALETTES,
  CHAT_BACKDROP_RECIPES,
  CHAT_BACKDROP_STORAGE_KEY,
  corridorAttenuation,
  DEFAULT_CHAT_BACKDROP,
  effectiveBackdropPreset,
  endBackdropPersist,
  matchesBackdropRecipe,
  normalizeChatBackdrop,
  notifyBackdropRouteChanged,
  readCachedBackdropPreferences,
  resolveBackdropRgb,
} from "./backdrop";
import { applyAppearanceFromSettings, bindCachedAppearanceSync } from "./theme";
import { ConversationBackdrop } from "@/features/chat/components/ConversationBackdrop";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function createMockContext2D() {
  const gradient = () => ({ addColorStop: vi.fn() });
  return {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textAlign: "left",
    textBaseline: "alphabetic",
    save: vi.fn(),
    restore: vi.fn(),
    setTransform: vi.fn(),
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    strokeRect: vi.fn(),
    fillText: vi.fn(),
    rect: vi.fn(),
    beginPath: vi.fn(),
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    quadraticCurveTo: vi.fn(),
    bezierCurveTo: vi.fn(),
    arc: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    createLinearGradient: vi.fn(gradient),
    createRadialGradient: vi.fn(gradient),
  } as unknown as CanvasRenderingContext2D;
}

function mockViewportRect() {
  return vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    () =>
      ({
        width: 1200,
        height: 720,
        top: 0,
        left: 0,
        right: 1200,
        bottom: 720,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect,
  );
}

describe("chat backdrop config, tri-tone palettes, contrast safety, and renderer", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    window.localStorage.clear();
    document.documentElement.classList.remove("dark");
    delete document.documentElement.dataset.accent;
    applyBackdropPreferences(DEFAULT_CHAT_BACKDROP, false);
    readBackdropImageMock.mockReset();
    host = document.createElement("div");
    host.style.width = "1200px";
    host.style.height = "720px";
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    applyBackdropPreferences(DEFAULT_CHAT_BACKDROP, false);
    vi.restoreAllMocks();
  });

  it("normalizes values, migrates legacy presets, and handles tri-tone/dual-custom fields", () => {
    const normalized = normalizeChatBackdrop({
      preset: " SYNTH-HORIZON ",
      opacity: 2,
      speed: 250,
      scale: -10,
      scrim: 37.6,
      colorMode: "CUSTOM",
      colorPalette: "CYBER-NEON",
      customColor: " #AABBCC ",
      customSecondaryColor: " #FF00AA ",
      imageFile: "G:/bg/bad\0.png",
      blur: 99,
      fit: "REPEAT",
      parallax: false,
    });
    expect(normalized).toEqual({
      preset: "synth-horizon",
      opacity: 10,
      speed: 200,
      scale: 20,
      scrim: 38,
      colorMode: "custom",
      colorPalette: "cyber-neon",
      customColor: "#aabbcc",
      customSecondaryColor: "#ff00aa",
      imageFile: "",
      blur: 24,
      fit: "repeat",
      parallax: false,
    });

    // Legacy preset names map cleanly to the curated 6-preset set
    expect(normalizeChatBackdrop({ preset: "pixel-wave" }).preset).toBe("bayer-wave");
    expect(normalizeChatBackdrop({ preset: "bayer-dither" }).preset).toBe("bayer-wave");
    expect(normalizeChatBackdrop({ preset: "aurora-mesh" }).preset).toBe("aurora-silk");
    expect(normalizeChatBackdrop({ preset: "silk-ribbons" }).preset).toBe("aurora-silk");
    expect(normalizeChatBackdrop({ preset: "blueprint-grid" }).preset).toBe("synth-horizon");
    expect(normalizeChatBackdrop({ preset: "dot-constellation" }).preset).toBe("starfield-nebula");

    const fallback = normalizeChatBackdrop({
      preset: "unknown-preset",
      colorMode: "rainbow",
      colorPalette: "missing-palette",
      customColor: "not-hex",
      customSecondaryColor: "bad-hex",
      imageFile: " D:/wallpapers/tech.webp ",
      fit: "stretch",
    });
    expect(fallback.preset).toBe("aurora-silk");
    expect(fallback.colorMode).toBe("palette");
    expect(fallback.colorPalette).toBe("aurora-borealis");
    expect(fallback.customColor).toBe("#06b6d4");
    expect(fallback.customSecondaryColor).toBe("#ec4899");
    expect(fallback.imageFile).toBe("D:/wallpapers/tech.webp");
    expect(fallback.fit).toBe("cover");
    expect(fallback.parallax).toBe(true);

    expect(
      effectiveBackdropPreset({ ...DEFAULT_CHAT_BACKDROP, preset: "custom-image" }, true),
    ).toBe("aurora-silk");
  });

  it("applies and matches all 6 curated mood recipes while clearing highlight on tweaks", () => {
    expect(CHAT_BACKDROP_RECIPES).toHaveLength(6);
    for (const recipe of CHAT_BACKDROP_RECIPES) {
      const base = { ...DEFAULT_CHAT_BACKDROP, customColor: "#ff00aa", opacity: 90 };
      const applied = applyBackdropRecipe(base, recipe);
      expect(matchesBackdropRecipe(applied, recipe)).toBe(true);

      const tweaked = normalizeChatBackdrop({ ...applied, opacity: applied.opacity + 1 });
      expect(matchesBackdropRecipe(tweaked, recipe)).toBe(false);
    }
  });

  it("resolves tri-tone palettes, accent modes, and dual custom colors with generous contrast bounds", () => {
    for (const pal of CHAT_BACKDROP_PALETTES) {
      const resolved = resolveBackdropRgb(
        { ...DEFAULT_CHAT_BACKDROP, colorMode: "palette", colorPalette: pal.id },
        "blue",
        true,
      );
      expect(resolved.primary).toEqual(pal.dark.primary);
      expect(resolved.secondary).toEqual(pal.dark.secondary);
      expect(resolved.tertiary).toEqual(pal.dark.tertiary);
    }

    const pureBlack = {
      ...DEFAULT_CHAT_BACKDROP,
      colorMode: "custom",
      customColor: "#000000",
      customSecondaryColor: "#ffffff",
    };
    const lightResolved = resolveBackdropRgb(pureBlack, "blue", false);
    expect(lightResolved.primary[0]).toBeGreaterThanOrEqual(65);
    expect(lightResolved.secondary[0]).toBeLessThanOrEqual(170);

    const darkResolved = resolveBackdropRgb(pureBlack, "blue", true);
    expect(darkResolved.primary[0]).toBeGreaterThanOrEqual(95);
    expect(darkResolved.secondary[0]).toBeLessThanOrEqual(222);

    const dualContrast = resolveBackdropRgb(
      {
        ...DEFAULT_CHAT_BACKDROP,
        colorMode: "custom",
        customColor: "#06b6d4",
        customSecondaryColor: "#ec4899",
      },
      "blue",
      true,
    );
    expect(dualContrast.primary).not.toEqual(dualContrast.secondary);
    expect(dualContrast.tertiary).not.toEqual(dualContrast.primary);

    const violetAccent = resolveBackdropRgb(
      { ...DEFAULT_CHAT_BACKDROP, colorMode: "accent" },
      "violet",
      false,
    );
    const tealAccent = resolveBackdropRgb(
      { ...DEFAULT_CHAT_BACKDROP, colorMode: "accent" },
      "teal",
      false,
    );
    expect(violetAccent.primary).not.toEqual(tealAccent.primary);
  });

  it("attenuates inside the reading corridor linearly while supporting full-bleed scrim=0", () => {
    expect(corridorAttenuation(700, 1400, 0)).toBe(1);
    expect(corridorAttenuation(60, 1400, 0)).toBe(1);

    const center = corridorAttenuation(700, 1400, 50, false);
    const midEdge = corridorAttenuation(1150, 1400, 50, false);
    const wing = corridorAttenuation(60, 1400, 50, false);
    expect(center).toBeCloseTo(1 - 0.5 * 0.9, 3);
    expect(midEdge).toBeGreaterThan(center);
    expect(wing).toBe(1);
  });

  it("persists to localStorage and syncs via cross-window storage events", () => {
    applyBackdropPreferences({
      ...DEFAULT_CHAT_BACKDROP,
      preset: "komorebi",
      opacity: 78,
      parallax: false,
    });
    expect(readCachedBackdropPreferences().preset).toBe("komorebi");
    expect(readCachedBackdropPreferences().opacity).toBe(78);
    expect(readCachedBackdropPreferences().parallax).toBe(false);

    const stop = bindCachedAppearanceSync();
    window.localStorage.setItem(
      CHAT_BACKDROP_STORAGE_KEY,
      JSON.stringify({ ...DEFAULT_CHAT_BACKDROP, preset: "matrix-rain", scrim: 40 }),
    );
    window.dispatchEvent(
      new StorageEvent("storage", {
        key: CHAT_BACKDROP_STORAGE_KEY,
      }),
    );
    expect(readCachedBackdropPreferences().preset).toBe("matrix-rain");
    stop();
  });

  it("renders all 6 curated procedural presets without double DOM corridor veil, and scales image veils to 0 at scrim=0", async () => {
    const mockCtx = createMockContext2D();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
      () => mockCtx as unknown as RenderingContext,
    );
    mockViewportRect();
    const rafMock = vi.spyOn(window, "requestAnimationFrame").mockImplementation(() => 42);
    const cafMock = vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});

    for (const preset of [
      "aurora-silk",
      "bayer-wave",
      "synth-horizon",
      "komorebi",
      "matrix-rain",
      "starfield-nebula",
    ] as const) {
      await act(async () => {
        applyBackdropPreferences({ ...DEFAULT_CHAT_BACKDROP, preset, speed: 65 }, false);
        root.render(createElement(ConversationBackdrop, { preview: true }));
      });
      const layer = host.querySelector(`[data-conversation-backdrop="${preset}"]`);
      expect(layer).not.toBeNull();
      // Procedural presets rely solely on Canvas corridorAttenuation — no double DOM veil.
      expect(host.querySelector('[data-backdrop-layer="corridor-veil"]')).toBeNull();
    }
    expect(vi.mocked(mockCtx.fillRect).mock.calls.length).toBeGreaterThan(0);
    expect(vi.mocked(mockCtx.fill).mock.calls.length).toBeGreaterThan(0);
    expect(vi.mocked(mockCtx.stroke).mock.calls.length).toBeGreaterThan(0);
    expect(vi.mocked(mockCtx.fillText).mock.calls.length).toBeGreaterThan(0);
    expect(rafMock).toHaveBeenCalled();

    await act(async () => {
      applyBackdropPreferences({ ...DEFAULT_CHAT_BACKDROP, preset: "none" }, false);
      root.render(createElement(ConversationBackdrop));
    });
    expect(host.querySelector("[data-conversation-backdrop]")).toBeNull();
    expect(cafMock).toHaveBeenCalled();

    readBackdropImageMock.mockResolvedValue({
      mime: "image/png",
      dataBase64: "iVBORw0KGgo=",
    });
    const origCreateUrl = URL.createObjectURL;
    const origRevokeUrl = URL.revokeObjectURL;
    const createUrlMock = vi.fn(() => "blob:mock-wallpaper");
    const revokeUrlMock = vi.fn();
    Object.defineProperty(URL, "createObjectURL", { configurable: true, writable: true, value: createUrlMock });
    Object.defineProperty(URL, "revokeObjectURL", { configurable: true, writable: true, value: revokeUrlMock });
    try {
      await act(async () => {
        applyBackdropPreferences(
          {
            ...DEFAULT_CHAT_BACKDROP,
            preset: "custom-image",
            imageFile: "G:/wallpapers/bg.png",
            blur: 10,
            scrim: 60,
          },
          false,
        );
        root.render(createElement(ConversationBackdrop));
      });
      await act(async () => {
        await Promise.resolve();
      });
      expect(createUrlMock).toHaveBeenCalledTimes(1);
      expect(host.querySelector('[data-backdrop-layer="custom-image"]')).not.toBeNull();
      expect(host.querySelector('[data-backdrop-layer="image-polarity-veil"]')).not.toBeNull();
      expect(host.querySelector('[data-backdrop-layer="corridor-veil"]')).not.toBeNull();

      // At scrim=0, custom wallpapers render full-bleed with zero fog veils.
      await act(async () => {
        applyBackdropPreferences(
          {
            ...DEFAULT_CHAT_BACKDROP,
            preset: "custom-image",
            imageFile: "G:/wallpapers/bg.png",
            scrim: 0,
          },
          false,
        );
      });
      expect(host.querySelector('[data-backdrop-layer="image-polarity-veil"]')).toBeNull();
      expect(host.querySelector('[data-backdrop-layer="corridor-veil"]')).toBeNull();
    } finally {
      Object.defineProperty(URL, "createObjectURL", { configurable: true, writable: true, value: origCreateUrl });
      Object.defineProperty(URL, "revokeObjectURL", { configurable: true, writable: true, value: origRevokeUrl });
    }
  });

  it("coalesces timeline scroll parallax in static mode and ignores nested code scrolls", async () => {
    const mockCtx = createMockContext2D();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
      () => mockCtx as unknown as RenderingContext,
    );
    mockViewportRect();
    let queuedTick: FrameRequestCallback | null = null;
    const rafMock = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      queuedTick = cb;
      return 77;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});

    await act(async () => {
      applyBackdropPreferences(
        { ...DEFAULT_CHAT_BACKDROP, preset: "starfield-nebula", speed: 0, parallax: true },
        false,
      );
      root.render(
        createElement(
          "div",
          null,
          createElement(ConversationBackdrop),
          createElement("div", { "data-backdrop-scroll-source": "", "data-testid": "timeline-scroller" }),
          createElement("pre", { "data-testid": "code-scroller" }),
        ),
      );
    });

    expect(rafMock).not.toHaveBeenCalled();

    const codeScroller = host.querySelector('[data-testid="code-scroller"]') as HTMLElement;
    const timelineScroller = host.querySelector('[data-testid="timeline-scroller"]') as HTMLElement;

    codeScroller.scrollTop = 120;
    codeScroller.dispatchEvent(new Event("scroll"));
    expect(rafMock).not.toHaveBeenCalled();

    const clearCallsBefore = vi.mocked(mockCtx.clearRect).mock.calls.length;
    timelineScroller.scrollTop = 480;
    timelineScroller.dispatchEvent(new Event("scroll"));
    expect(rafMock).toHaveBeenCalledTimes(1);

    expect(queuedTick).not.toBeNull();
    queuedTick!(performance.now() + 80);
    expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBeGreaterThan(clearCallsBefore);
    expect(rafMock).toHaveBeenCalledTimes(1);

    rafMock.mockClear();
    await act(async () => {
      applyBackdropPreferences(
        { ...DEFAULT_CHAT_BACKDROP, preset: "starfield-nebula", speed: 0, parallax: false },
        false,
      );
    });
    timelineScroller.scrollTop = 900;
    timelineScroller.dispatchEvent(new Event("scroll"));
    expect(rafMock).not.toHaveBeenCalled();
  });

  it("resumes main chat animation when leaving #/settings via pushState (without hashchange)", async () => {
    const mockCtx = createMockContext2D();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
      () => mockCtx as unknown as RenderingContext,
    );
    mockViewportRect();
    let queuedTick: FrameRequestCallback | null = null;
    const rafMock = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      queuedTick = cb;
      return 91;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});

    const origHash = window.location.hash;
    window.history.replaceState(null, "", "#/settings?page=general");
    try {
      await act(async () => {
        applyBackdropPreferences(
          { ...DEFAULT_CHAT_BACKDROP, preset: "matrix-rain", speed: 90 },
          false,
        );
        root.render(createElement(ConversationBackdrop));
      });
      // The settings overlay blocks the chat backdrop's frame loop.
      expect(rafMock).not.toHaveBeenCalled();
      const clearBeforeResume = vi.mocked(mockCtx.clearRect).mock.calls.length;

      // Simulate React Router HashRouter navigate("/") via history.pushState (fires no hashchange).
      window.history.pushState(null, "", "#/");
      notifyBackdropRouteChanged();

      expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBeGreaterThan(clearBeforeResume);
      expect(rafMock).toHaveBeenCalledTimes(1);
      expect(queuedTick).not.toBeNull();

      // Advance one animation frame and confirm continuous repainting.
      const clearBeforeTick = vi.mocked(mockCtx.clearRect).mock.calls.length;
      queuedTick!(performance.now() + 50);
      expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBeGreaterThan(clearBeforeTick);
      expect(rafMock).toHaveBeenCalledTimes(2);
    } finally {
      window.history.replaceState(null, "", origHash || "#/");
    }
  });

  it("ignores stale settings broadcasts while a local backdrop save is in flight", () => {
    applyBackdropPreferences(
      { ...DEFAULT_CHAT_BACKDROP, preset: "synth-horizon", opacity: 82 },
      true,
    );
    beginBackdropPersist();
    try {
      applyAppearanceFromSettings({
        theme: "light",
        themePreset: "mist",
        accentColor: "blue",
        chatBackdrop: { ...DEFAULT_CHAT_BACKDROP, preset: "komorebi", opacity: 50 },
      });
      // Stale snapshot must not overwrite the newer local choice while persisting.
      expect(readCachedBackdropPreferences().preset).toBe("synth-horizon");
    } finally {
      endBackdropPersist();
    }

    // Once persistence finishes, external settings sync applies normally.
    applyAppearanceFromSettings({
      theme: "light",
      themePreset: "mist",
      accentColor: "blue",
      chatBackdrop: { ...DEFAULT_CHAT_BACKDROP, preset: "komorebi", opacity: 78 },
    });
    expect(readCachedBackdropPreferences().preset).toBe("komorebi");
  });

  it("renders bayer-wave via a compact offscreen bitmap and single drawImage pass when supported", async () => {
    const mockCtx = {
      ...createMockContext2D(),
      imageSmoothingEnabled: true,
      drawImage: vi.fn(),
      createImageData: vi.fn((w: number, h: number) => ({
        width: w,
        height: h,
        data: new Uint8ClampedArray(w * h * 4),
      })),
      putImageData: vi.fn(),
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
      () => mockCtx as unknown as RenderingContext,
    );
    mockViewportRect();
    vi.spyOn(window, "requestAnimationFrame").mockImplementation(() => 51);
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});

    await act(async () => {
      applyBackdropPreferences(
        { ...DEFAULT_CHAT_BACKDROP, preset: "bayer-wave", speed: 75, scrim: 20 },
        false,
      );
      root.render(createElement(ConversationBackdrop));
    });

    expect(mockCtx.createImageData).toHaveBeenCalledTimes(1);
    expect(mockCtx.putImageData).toHaveBeenCalledTimes(1);
    expect(mockCtx.drawImage).toHaveBeenCalledTimes(1);
    expect(mockCtx.rect).not.toHaveBeenCalled();
    const [offW, offH] = mockCtx.createImageData.mock.calls[0];
    expect(offW).toBeLessThan(600);
    expect(offH).toBeLessThan(400);
  });

  it("keeps playing across window focus changes at the streaming frame rate", async () => {
    const mockCtx = createMockContext2D();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
      () => mockCtx as unknown as RenderingContext,
    );
    mockViewportRect();
    let queuedTick: FrameRequestCallback | null = null;
    const rafMock = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      queuedTick = cb;
      return 63;
    });
    const cafMock = vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});

    await act(async () => {
      applyBackdropPreferences({ ...DEFAULT_CHAT_BACKDROP, preset: "bayer-wave", speed: 75 }, false);
      root.render(createElement(ConversationBackdrop, { throttled: true }));
    });
    expect(rafMock).toHaveBeenCalledTimes(1);

    // While throttled (streaming), 50ms is below the 160ms streaming frame step so no repaint happens.
    const drawsAfterMount = vi.mocked(mockCtx.clearRect).mock.calls.length;
    const baseNow = performance.now();
    queuedTick!(baseNow + 50);
    expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBe(drawsAfterMount);
    queuedTick!(baseNow + 200);
    expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBe(drawsAfterMount + 1);

    cafMock.mockClear();
    rafMock.mockClear();
    window.dispatchEvent(new Event("blur"));
    expect(cafMock).not.toHaveBeenCalled();
    expect(rafMock).not.toHaveBeenCalled();
    queuedTick!(baseNow + 250);
    expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBe(drawsAfterMount + 1);
    queuedTick!(baseNow + 400);
    expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBe(drawsAfterMount + 2);

    window.dispatchEvent(new Event("focus"));
    expect(rafMock).toHaveBeenCalledTimes(2);
    queuedTick!(baseNow + 600);
    expect(vi.mocked(mockCtx.clearRect).mock.calls.length).toBe(drawsAfterMount + 3);
  });

  it("keeps playback scheduled when hidden and paints the elapsed phase when frames resume", async () => {
    const mockCtx = createMockContext2D();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => mockCtx);
    mockViewportRect();
    let now = 100;
    let hidden = false;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
    let queuedTick: FrameRequestCallback | undefined;
    vi.spyOn(window, "requestAnimationFrame").mockImplementation(callback => {
      queuedTick = callback;
      return 51;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => { queuedTick = undefined; });
    const lines = vi.mocked(mockCtx.lineTo);
    const geometry = () => lines.mock.calls.map(([x, y]) => [Math.round(x * 1e5), Math.round(y * 1e5)]);

    await act(async () => {
      applyBackdropPreferences({ ...DEFAULT_CHAT_BACKDROP, preset: "synth-horizon", speed: 75 }, false);
      root.render(createElement(ConversationBackdrop, { key: "continuous" }));
    });
    for (let frame = 150; frame <= 2100; frame += 50) {
      now = frame;
      lines.mockClear();
      queuedTick!(now);
    }
    const continuous = geometry();
    expect(continuous.length).toBeGreaterThan(0);

    now = 100;
    await act(async () => root.render(createElement(ConversationBackdrop, { key: "hidden" })));
    now = 150;
    queuedTick!(now);
    const pending = queuedTick;
    hidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(queuedTick).toBe(pending);

    lines.mockClear();
    now = 2100;
    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    queuedTick!(now);
    expect(geometry()).toEqual(continuous);
    expect(queuedTick).toBeDefined();
  });
});
