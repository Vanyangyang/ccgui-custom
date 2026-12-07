// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings, BackdropImageData } from "@/lib/ipc";

const { readBackdropImageMock, pickFilesMock, setWindowThemeMock, listenMock } = vi.hoisted(() => ({
  readBackdropImageMock: vi.fn<(path: string) => Promise<BackdropImageData>>(),
  pickFilesMock: vi.fn<() => Promise<string[]>>(),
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
    remoteControlActive: vi.fn(async () => false),
  },
}));

vi.mock("@/lib/transport", () => ({
  isWeb: false,
  invoke: vi.fn(async () => null),
  listen: listenMock,
}));

vi.mock("@/lib/platform", () => ({
  isWeb: false,
  pickFiles: pickFilesMock,
  pickFile: vi.fn(async () => null),
  IS_WINDOWS: true,
  IS_MAC: false,
}));

import {
  __getBlackRedRowArtCacheSizeForTest,
  __resetBlackRedRowArtForTest,
  activateBlackRedSelectedRow,
  applyBlackRedRowImages,
  BLACK_RED_ROW_ART_CACHE_MAX,
  BLACK_RED_ROW_IMAGES_MAX,
  BLACK_RED_ROW_IMAGES_STORAGE_KEY,
  normalizeBlackRedRowImages,
  readCachedBlackRedRowImages,
  validateAndImportBlackRedRowImages,
} from "./black-red-row-art";
import { applyAppearanceFromSettings, applyAppearanceTokens } from "./theme";
import { BlackRedRowImagesRow } from "./BlackRedRowImagesRow";
import { AiChatSidebar, type AiChatRepo } from "@/components/application/ai-chat/ai-chat-sidebar";
import i18n from "@/lib/i18n";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// 1x1 transparent PNG base64
const PNG_1X1_BASE64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("black-red selected row random local art", () => {
  let host: HTMLDivElement;
  let root: Root;
  const revokeObjectUrlMock = vi.fn<typeof URL.revokeObjectURL>();

  beforeEach(() => {
    window.localStorage.clear();
    delete document.documentElement.dataset.themePreset;
    delete document.documentElement.dataset.accent;
    document.documentElement.classList.remove("dark");
    readBackdropImageMock.mockReset();
    pickFilesMock.mockReset();
    setWindowThemeMock.mockClear();
    __resetBlackRedRowArtForTest();
    revokeObjectUrlMock.mockClear();

    // jsdom provides URL parsing but has no Blob URL methods.
    let nextBlobId = 0;
    vi.stubGlobal("URL", class extends URL {
      static createObjectURL(): string {
        return `blob:test-row-art-${++nextBlobId}`;
      }

      static revokeObjectURL = revokeObjectUrlMock;
    });

    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    __resetBlackRedRowArtForTest();
    vi.unstubAllGlobals();
  });

  it("normalizes local paths, rejects URLs/control chars, deduplicates Windows paths, and caps at 24", () => {
    const raw: string[] = [
      "  C:/Pictures/P5R/01-joker.png  ",
      "c:\\pictures\\p5r\\01-joker.png",
      "https://example.com/joker.png",
      "http://127.0.0.1/a.png",
      "data:image/png;base64,AAAA",
      "blob:http://localhost/123",
      "file:///C:/Pictures/P5R/02.png",
      "javascript:alert(1)",
      "C:/Pictures/P5R/bad\0.png",
      "   ",
    ];
    for (let i = 2; i <= 30; i += 1) {
      raw.push(`C:/Pictures/P5R/${String(i).padStart(2, "0")}-member.png`);
    }
    const normalized = normalizeBlackRedRowImages(raw);
    expect(normalized).toHaveLength(BLACK_RED_ROW_IMAGES_MAX);
    expect(normalized[0]).toBe("C:/Pictures/P5R/01-joker.png");
    expect(normalized[1]).toBe("C:/Pictures/P5R/02-member.png");
    expect(normalized.every((p) => !/^(?:https?|data|blob|file|javascript):/i.test(p))).toBe(true);
  });

  it("restores the same conversation artwork after a fresh start and gallery reorder", async () => {
    const images = ["C:/Pictures/P5R/01-joker.png", "C:/Pictures/P5R/02-kasumi.png"];
    readBackdropImageMock.mockResolvedValue({ mime: "image/png", dataBase64: PNG_1X1_BASE64 });
    const random = vi.spyOn(Math, "random").mockReturnValue(0);

    try {
      applyAppearanceTokens({ themePreset: "black-red", accentColor: "blue" });
      applyBlackRedRowImages(images);
      await act(async () => activateBlackRedSelectedRow("codex/task-a"));
      const firstPath = readBackdropImageMock.mock.lastCall?.[0];
      expect(images).toContain(firstPath);

      __resetBlackRedRowArtForTest();
      readBackdropImageMock.mockClear();
      applyBlackRedRowImages([...images].reverse());
      await act(async () => activateBlackRedSelectedRow("codex/task-a"));
      expect(readBackdropImageMock).toHaveBeenCalledExactlyOnceWith(firstPath);
    } finally {
      random.mockRestore();
    }
  });

  it("keeps the conversation image through task switches, streaming, and stale async reads", async () => {
    const images = [
      "C:/Pictures/P5R/01-joker.png",
      "C:/Pictures/P5R/02-kasumi.png",
      "C:/Pictures/P5R/03-ryuji.png",
    ];
    const taskAImage = images[2];
    const taskBImage = images[0];

    const loadA = deferred<BackdropImageData>();
    const loadB = deferred<BackdropImageData>();
    readBackdropImageMock.mockImplementation((path) => {
      if (path === taskAImage) return loadA.promise;
      if (path === taskBImage) return loadB.promise;
      return Promise.resolve({ mime: "image/png", dataBase64: PNG_1X1_BASE64 });
    });

    applyAppearanceFromSettings({
      theme: "dark",
      themePreset: "black-red",
      accentColor: "blue",
      blackRedSelectedRowImages: images,
    });
    expect(readCachedBlackRedRowImages()).toEqual(images);

    const makeRepos = (activeId: string, streaming = false, time = "1m"): AiChatRepo[] => [
      {
        id: "ws-1",
        label: "ccgui-custom",
        defaultOpen: true,
        threads: [
          {
            id: "codex/task-a",
            engine: "codex",
            label: "任务 A",
            time,
            streaming,
            isSelected: activeId === "codex/task-a",
          },
          {
            id: "claude/task-b",
            engine: "claude",
            label: "任务 B",
            time: "3m",
            isSelected: activeId === "claude/task-b",
          },
        ],
      },
    ];

    // Mount under StrictMode on task A, which has a different assignment from B.
    await act(async () => {
      root.render(
        <StrictMode>
          <div data-chat-shell="">
            <AiChatSidebar repos={makeRepos("codex/task-a")} activeThreadId="codex/task-a" />
          </div>
        </StrictMode>,
      );
    });
    expect(readBackdropImageMock).toHaveBeenCalledTimes(1);
    expect(readBackdropImageMock).toHaveBeenCalledWith(taskAImage);

    // Switch to task B BEFORE task A's slow load finishes!
    await act(async () => {
      root.render(
        <StrictMode>
          <div data-chat-shell="">
            <AiChatSidebar repos={makeRepos("claude/task-b")} activeThreadId="claude/task-b" />
          </div>
        </StrictMode>,
      );
    });
    expect(readBackdropImageMock).toHaveBeenCalledTimes(2);
    expect(readBackdropImageMock).toHaveBeenLastCalledWith(taskBImage);

    // Task B finishes first -> blob:test-row-art-1 on task B.
    await act(async () => {
      loadB.resolve({ mime: "image/png", dataBase64: PNG_1X1_BASE64 });
      await Promise.resolve();
    });
    const selectedRowB = host.querySelector<HTMLElement>(
      "[data-sidebar-thread-row][data-selected]",
    )!;
    const artB = selectedRowB.querySelector<HTMLElement>("[data-sidebar-row-art-image]")!;
    expect(artB).not.toBeNull();
    const urlOnB = artB.style.backgroundImage;
    expect(urlOnB).toContain("blob:test-row-art-1");
    // Unselected row A must NOT have an art layer.
    const allArtNodes = host.querySelectorAll("[data-sidebar-row-art]");
    expect(allArtNodes).toHaveLength(1);

    // Late-arriving load for old task A resolves AFTER task B is active -> MUST NOT bleed onto B!
    await act(async () => {
      loadA.resolve({ mime: "image/png", dataBase64: PNG_1X1_BASE64 });
      await Promise.resolve();
    });
    expect(
      host
        .querySelector<HTMLElement>("[data-sidebar-thread-row][data-selected] [data-sidebar-row-art-image]")!
        .style.backgroundImage,
    ).toBe(urlOnB);

    // Streaming & time updates on the same selected task B must NOT re-roll or re-fetch.
    await act(async () => {
      root.render(
        <StrictMode>
          <div data-chat-shell="">
            <AiChatSidebar
              repos={makeRepos("claude/task-b", true, "2m")}
              activeThreadId="claude/task-b"
            />
          </div>
        </StrictMode>,
      );
    });
    expect(readBackdropImageMock).toHaveBeenCalledTimes(2);
    expect(
      host
        .querySelector<HTMLElement>("[data-sidebar-thread-row][data-selected] [data-sidebar-row-art-image]")!
        .style.backgroundImage,
    ).toBe(urlOnB);

    await act(async () => {
      root.render(
        <StrictMode>
          <div data-chat-shell="">
            <AiChatSidebar repos={makeRepos("codex/task-a")} activeThreadId="codex/task-a" />
          </div>
        </StrictMode>,
      );
    });
    expect(readBackdropImageMock).toHaveBeenCalledTimes(2);
    expect(
      host.querySelector<HTMLElement>("[data-sidebar-thread-row][data-selected] [data-sidebar-row-art-image]")
        ?.style.backgroundImage,
    ).toContain("blob:test-row-art-2");
  });

  it("bounds Blob URL LRU cache at 10, revokes evicted entries, and cleans up on preset switch or clear", async () => {
    const manyImages = Array.from({ length: 14 }, (_, i) => `C:/Pictures/P5R/${i + 1}.png`);
    readBackdropImageMock.mockResolvedValue({ mime: "image/png", dataBase64: PNG_1X1_BASE64 });

    applyAppearanceTokens({ themePreset: "black-red", accentColor: "blue" });
    applyBlackRedRowImages(manyImages);

    // Use enough conversation keys to cover more than 10 distinct assignments.
    for (let i = 0; i < 50; i += 1) {
      activateBlackRedSelectedRow(`codex/s-${i}`);
      await Promise.resolve();
      await Promise.resolve();
    }
    const loadedImages = new Set(readBackdropImageMock.mock.calls.map(([path]) => path));
    expect(loadedImages.size).toBeGreaterThan(BLACK_RED_ROW_ART_CACHE_MAX);
    expect(__getBlackRedRowArtCacheSizeForTest()).toBeLessThanOrEqual(
      BLACK_RED_ROW_ART_CACHE_MAX,
    );
    expect(revokeObjectUrlMock).toHaveBeenCalled();

    // Switching off black-red immediately revokes cached blobs and stops reading.
    const callsBeforeSwitch = readBackdropImageMock.mock.calls.length;
    applyAppearanceTokens({ themePreset: "mist", accentColor: "blue" });
    expect(__getBlackRedRowArtCacheSizeForTest()).toBe(0);
    activateBlackRedSelectedRow("codex/s-under-mist");
    await Promise.resolve();
    expect(readBackdropImageMock.mock.calls.length).toBe(callsBeforeSwitch);

    // Returning to black-red and clearing wipes localStorage mirror and blobs.
    applyAppearanceTokens({ themePreset: "black-red", accentColor: "blue" });
    await Promise.resolve();
    applyBlackRedRowImages([]);
    expect(JSON.parse(window.localStorage.getItem(BLACK_RED_ROW_IMAGES_STORAGE_KEY) ?? "null")).toEqual([]);
    expect(__getBlackRedRowArtCacheSizeForTest()).toBe(0);
  });

  it("falls back to another registered image on read failure and degrades cleanly when all files are missing", async () => {
    const images = ["C:/Pictures/P5R/missing.png", "C:/Pictures/P5R/valid.png"];

    readBackdropImageMock.mockImplementation(async (path) => {
      if (path.includes("missing")) throw new Error("backdrop.err.read_failed");
      return { mime: "image/png", dataBase64: PNG_1X1_BASE64 };
    });

    applyAppearanceFromSettings({
      theme: "light",
      themePreset: "black-red",
      accentColor: "blue",
      blackRedSelectedRowImages: images,
    });

    await act(async () => {
      root.render(
        <div data-chat-shell="">
          <AiChatSidebar
            activeThreadId="codex/t1"
            repos={[
              {
                id: "ws",
                label: "ws",
                defaultOpen: true,
                threads: [{ id: "codex/t1", label: "Task 1", time: "1m", isSelected: true }],
              },
            ]}
          />
        </div>,
      );
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(readBackdropImageMock).toHaveBeenCalledWith("C:/Pictures/P5R/missing.png");
    expect(readBackdropImageMock).toHaveBeenCalledWith("C:/Pictures/P5R/valid.png");
    expect(host.querySelector("[data-sidebar-row-art='ready']")).not.toBeNull();

    // Now simulate ALL files failing -> row gracefully renders without art layer.
    readBackdropImageMock.mockRejectedValue(new Error("backdrop.err.read_failed"));
    await act(async () => {
      applyBlackRedRowImages(["C:/Pictures/P5R/gone-1.png", "C:/Pictures/P5R/gone-2.png"]);
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(host.querySelector("[data-sidebar-row-art]")).toBeNull();
    expect(host.querySelector("[data-sidebar-thread-row][data-selected]")).not.toBeNull();
  });

  it("validates imports through read_backdrop_image, skips unsupported files, and wires Settings UI import/remove/clear", async () => {
    await i18n.changeLanguage("zh");
    readBackdropImageMock.mockImplementation(async (path) => {
      if (path.endsWith(".svg")) throw new Error("backdrop.err.unsupported");
      return { mime: "image/png", dataBase64: PNG_1X1_BASE64 };
    });

    const direct = await validateAndImportBlackRedRowImages(
      ["C:/Pictures/P5R/01-joker.png"],
      [
        "C:/Pictures/P5R/01-joker.png", // duplicate
        "C:/Pictures/P5R/evil.svg", // unsupported
        "C:/Pictures/P5R/02-kasumi.png", // valid
      ],
    );
    expect(direct.images).toEqual([
      "C:/Pictures/P5R/01-joker.png",
      "C:/Pictures/P5R/02-kasumi.png",
    ]);
    expect(direct.addedCount).toBe(1);
    expect(direct.failedCount).toBe(1);
    expect(direct.duplicateCount).toBe(1);

    // Mount BlackRedRowImagesRow and exercise Import -> Remove -> Clear.
    const savedHistory: string[][] = [];
    const errors: Array<string | null> = [];
    let currentSettings = {
      theme: "dark",
      themePreset: "black-red",
      blackRedSelectedRowImages: [] as string[],
    } as unknown as AppSettings;

    const renderRow = async () => {
      await act(async () => {
        root.render(
          <BlackRedRowImagesRow
            settings={currentSettings}
            onSaveImages={async (next) => {
              savedHistory.push(next);
              currentSettings = { ...currentSettings, blackRedSelectedRowImages: next };
              return true;
            }}
            onError={(msg) => errors.push(msg)}
          />,
        );
      });
    };

    await renderRow();
    pickFilesMock.mockResolvedValueOnce([
      "C:/Pictures/P5R/01-joker.png",
      "C:/Pictures/P5R/evil.svg",
      "C:/Pictures/P5R/02-kasumi.png",
    ]);

    const importBtn = [...host.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("导入图片"),
    )!;
    await act(async () => {
      importBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(savedHistory[0]).toEqual([
      "C:/Pictures/P5R/01-joker.png",
      "C:/Pictures/P5R/02-kasumi.png",
    ]);

    await renderRow();
    expect(host.textContent).toContain("01-joker.png");
    expect(host.textContent).toContain("02-kasumi.png");
    expect(host.textContent).toContain("已跳过 1 张");

    // Remove one chip
    const removeJoker = host.querySelector<HTMLButtonElement>(
      'button[aria-label="移除 01-joker.png"]',
    )!;
    await act(async () => {
      removeJoker.click();
      await Promise.resolve();
    });
    expect(savedHistory[1]).toEqual(["C:/Pictures/P5R/02-kasumi.png"]);

    await renderRow();
    // Clear all
    const clearBtn = [...host.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("清空"),
    )!;
    await act(async () => {
      clearBtn.click();
      await Promise.resolve();
    });
    expect(savedHistory[2]).toEqual([]);
    expect(errors.at(-1)).toBeNull();
  });

  it("keeps the applied gallery and cache intact when a gallery write is rejected", async () => {
    await i18n.changeLanguage("zh");
    const savedImages = ["C:/Pictures/P5R/01-joker.png"];
    const extraImage = "C:/Pictures/P5R/02-kasumi.png";
    const onSaveImages = vi.fn(async (_next: string[]) => false);
    applyBlackRedRowImages(savedImages);
    pickFilesMock.mockResolvedValueOnce([extraImage]);
    readBackdropImageMock.mockResolvedValue({ mime: "image/png", dataBase64: PNG_1X1_BASE64 });

    await act(async () => {
      root.render(
        <BlackRedRowImagesRow
          settings={{ blackRedSelectedRowImages: savedImages } as AppSettings}
          onSaveImages={onSaveImages}
          onError={vi.fn()}
        />,
      );
    });

    const button = (label: string) =>
      [...host.querySelectorAll("button")].find((node) => node.textContent?.trim() === label)!;
    await act(async () => button(i18n.t("settings.blackRedRowImagesAdd")).click());
    expect(onSaveImages).toHaveBeenLastCalledWith([...savedImages, extraImage]);
    expect(readCachedBlackRedRowImages()).toEqual(savedImages);

    await act(async () => button(i18n.t("settings.blackRedRowImagesClear")).click());
    expect(onSaveImages).toHaveBeenLastCalledWith([]);
    expect(readCachedBlackRedRowImages()).toEqual(savedImages);

    onSaveImages.mockResolvedValueOnce(true);
    await act(async () => button(i18n.t("settings.blackRedRowImagesClear")).click());
    expect(readCachedBlackRedRowImages()).toEqual([]);
  });
});
