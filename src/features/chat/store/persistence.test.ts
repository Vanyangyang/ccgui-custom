import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  CHAT_DRAFTS_KEY,
  flushPersistedDrafts,
  persistDraftsNow,
  readPersistedDrafts,
  schedulePersistDrafts,
} from "./persistence";

describe("chat drafts persistence", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
  });

  afterEach(() => {
    flushPersistedDrafts();
    vi.useRealTimers();
    localStorage.clear();
  });

  it("persists non-blank drafts with debounce and flushes on demand", () => {
    schedulePersistDrafts({
      "claude/s1": "更新",
      "claude/empty": "   \n  ",
      "new:codex:/repo": "draft body",
    });
    expect(localStorage.getItem(CHAT_DRAFTS_KEY)).toBeNull();

    vi.advanceTimersByTime(250);
    expect(readPersistedDrafts()).toEqual({
      "claude/s1": "更新",
      "new:codex:/repo": "draft body",
    });

    schedulePersistDrafts({ "claude/s1": "立刻刷盘" });
    flushPersistedDrafts();
    expect(readPersistedDrafts()).toEqual({ "claude/s1": "立刻刷盘" });
  });

  it("removes the storage key once all drafts are cleared", () => {
    persistDraftsNow({ "claude/s1": "hello" });
    expect(localStorage.getItem(CHAT_DRAFTS_KEY)).not.toBeNull();

    persistDraftsNow({ "claude/s1": "   " });
    expect(localStorage.getItem(CHAT_DRAFTS_KEY)).toBeNull();
    expect(readPersistedDrafts()).toEqual({});
  });

  it("ignores corrupt payloads and caps oversized drafts", () => {
    localStorage.setItem(CHAT_DRAFTS_KEY, "{bad-json");
    expect(readPersistedDrafts()).toEqual({});

    localStorage.setItem(CHAT_DRAFTS_KEY, JSON.stringify(["not", "an", "object"]));
    expect(readPersistedDrafts()).toEqual({});

    const oversized = "a".repeat(70_000);
    persistDraftsNow({ "claude/long": oversized });
    expect(readPersistedDrafts()["claude/long"].length).toBe(64_000);
  });

  it("rehydrates saved drafts when chat store boots and flushes on beforeunload", async () => {
    persistDraftsNow({ "agy/abc": "未发送的草稿" });
    vi.resetModules();
    const { useChatStore } = await import("../store");
    expect(useChatStore.getState().drafts).toEqual({ "agy/abc": "未发送的草稿" });

    useChatStore.getState().setDraft("agy/abc", "关闭前最新修改");
    expect(readPersistedDrafts()).toEqual({ "agy/abc": "未发送的草稿" });

    window.dispatchEvent(new Event("beforeunload"));
    expect(readPersistedDrafts()).toEqual({ "agy/abc": "关闭前最新修改" });
  });
});
