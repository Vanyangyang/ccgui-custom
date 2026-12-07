// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Message } from "@/lib/ipc";
import { buildRows } from "./timeline-rows";
import { findTimelineMatches, paintSearchHighlights } from "./timeline-search";

const msg = (seq: number, role: string, text: string): Message => ({
  seq,
  role,
  text,
  ts: null,
});

describe("findTimelineMatches", () => {
  it("returns nothing for a blank query", () => {
    const rows = buildRows([msg(1, "user", "hello")]);
    expect(findTimelineMatches(rows, "")).toEqual([]);
    expect(findTimelineMatches(rows, "   ")).toEqual([]);
  });

  it("matches message text case-insensitively, one entry per occurrence", () => {
    const rows = buildRows([
      msg(1, "user", "Fix the BUG"),
      msg(2, "assistant", "bug one, Bug two"),
    ]);
    expect(findTimelineMatches(rows, "bug")).toEqual([
      { rowIndex: 0, occurrence: 0, occurrenceCount: 1 },
      { rowIndex: 1, occurrence: 0, occurrenceCount: 2 },
      { rowIndex: 1, occurrence: 1, occurrenceCount: 2 },
    ]);
  });

  it("searches folded process rows (thinking + tool steps)", () => {
    const rows = buildRows([
      msg(1, "user", "refactor the store"),
      msg(2, "thinking", "planning the refactor"),
      msg(3, "tool", "read_file"),
      msg(4, "assistant", "done"),
    ]);
    // One process row folds the thinking + tool steps (row index 1).
    expect(rows.map((row) => row.kind)).toEqual(["msg", "process", "msg"]);
    expect(findTimelineMatches(rows, "refactor")).toEqual([
      { rowIndex: 0, occurrence: 0, occurrenceCount: 1 },
      { rowIndex: 1, itemIndex: 0, occurrence: 0, occurrenceCount: 1 },
    ]);
    expect(findTimelineMatches(rows, "read_file")).toEqual([
      { rowIndex: 1, itemIndex: 1, occurrence: 0, occurrenceCount: 1 },
    ]);
  });

  it("does not overlap occurrences", () => {
    const rows = buildRows([msg(1, "user", "aaaa")]);
    expect(findTimelineMatches(rows, "aa")).toEqual([
      { rowIndex: 0, occurrence: 0, occurrenceCount: 2 },
      { rowIndex: 0, occurrence: 1, occurrenceCount: 2 },
    ]);
  });
});

describe("paintSearchHighlights", () => {
  class HighlightStub extends Set<Range> {
    priority = 0;
  }
  const highlights = new Map<string, HighlightStub>();

  beforeEach(() => {
    vi.stubGlobal("CSS", { highlights });
    vi.stubGlobal("Highlight", HighlightStub);
  });

  afterEach(() => {
    highlights.clear();
    vi.unstubAllGlobals();
  });

  const mountedRow = (body: string) => {
    const root = document.createElement("div");
    root.innerHTML = `<div data-virtual-inner><div data-index="0">${body}</div></div>`;
    return root;
  };

  it("marks one occurrence and finds literal text across inline spans", () => {
    const query = "焚石[🙂]";
    const root = mountedRow(`<div class="prose-chat"><p>İ 第一处焚石[🙂]</p><p>第二处<span>焚</span><strong>石[🙂]</strong></p><button>${query}</button></div>`);
    const html = root.innerHTML;
    const matches = findTimelineMatches(buildRows([msg(1, "assistant", `İ 第一处${query}\n\n第二处${query}`)]), query);
    const first = paintSearchHighlights(root, query, matches[0]);
    expect(first.activeRange?.toString()).toBe(query);
    expect(first.activeRange?.startOffset).toBe("İ 第一处".length);
    first.clear();
    const second = paintSearchHighlights(root, query, matches[1]);
    expect(second.activeRange?.toString()).toBe(query);
    expect(second.activeRange?.startContainer.parentElement?.tagName).toBe("SPAN");
    expect(second.activeRange?.endContainer.parentElement?.tagName).toBe("STRONG");
    expect(highlights.get("ccgui-chat-search-current")).toEqual(new HighlightStub([second.activeRange!]));
    expect(highlights.get("ccgui-chat-search")?.size).toBe(1);
    expect(root.innerHTML).toBe(html);
  });

  it("keeps one pane's ranges when another pane closes", () => {
    const left = mountedRow("左侧焚石");
    const right = mountedRow("右侧焚石");
    const match = { rowIndex: 0, occurrence: 0, occurrenceCount: 1 };
    const leftPaint = paintSearchHighlights(left, "焚石", match);
    const rightPaint = paintSearchHighlights(right, "焚石", match);
    leftPaint.clear();
    expect([...highlights.get("ccgui-chat-search-current")!]).toEqual([rightPaint.activeRange]);
    rightPaint.clear();
    expect(highlights.size).toBe(0);
  });

  it("locates the row when a Markdown destination changes the number of visible hits", () => {
    const root = mountedRow('<div class="prose-chat"><a href="/焚石">链接</a> 可见的焚石</div>');
    const match = { rowIndex: 0, occurrence: 0, occurrenceCount: 2 };
    const result = paintSearchHighlights(root, "焚石", match);
    expect(result.activeRange).toBeUndefined();
    expect(result.fallback).toBe(root.querySelector("[data-index]"));
    expect(highlights.get("ccgui-chat-search")?.size).toBe(1);
  });

  it("finds the active range when Custom Highlight API is unavailable", () => {
    vi.stubGlobal("Highlight", undefined);
    const match = { rowIndex: 0, occurrence: 1, occurrenceCount: 2 };
    const { activeRange } = paintSearchHighlights(mountedRow("焚石、焚石"), "焚石", match);
    expect(activeRange?.startOffset).toBe(3);
    expect(highlights.size).toBe(0);
  });
});
