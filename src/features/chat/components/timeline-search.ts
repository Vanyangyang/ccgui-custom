import type { TimelineRow } from "./timeline-rows";

/**
 * 对话内搜索（⌘F / Ctrl+F）：数据层负责匹配计数与行定位，DOM 层用 CSS
 * Custom Highlight API 给已挂载的行上底色——不改 Markdown/进程行的渲染
 * 管线，未变行的 memo 与缓存全部不受影响。
 */

export interface TimelineMatch {
  rowIndex: number;
  itemIndex?: number;
  /** Position within the message or process item, not within the whole row. */
  occurrence: number;
  occurrenceCount: number;
}

function searchPattern(query: string): RegExp | null {
  const needle = query.trim();
  return needle ? new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu") : null;
}

/** 大小写不敏感地找出所有命中，按文档顺序每处出现一条（与浏览器查找的
 *  “3/12” 计数一致）。空查询返回空数组。 */
export function findTimelineMatches(
  rows: TimelineRow[],
  query: string,
): TimelineMatch[] {
  const pattern = searchPattern(query);
  if (!pattern) return [];
  const matches: TimelineMatch[] = [];
  const addMatches = (text: string, rowIndex: number, itemIndex?: number) => {
    const occurrenceCount = Array.from(text.matchAll(pattern)).length;
    for (let occurrence = 0; occurrence < occurrenceCount; occurrence++) {
      matches.push({ rowIndex, itemIndex, occurrence, occurrenceCount });
    }
  };
  for (let rowIndex = 0; rowIndex < rows.length; rowIndex++) {
    const row = rows[rowIndex];
    if (row.kind === "msg") addMatches(row.message.text, rowIndex);
    else row.items.forEach((item, index) => addMatches(item.text, rowIndex, index));
  }
  return matches;
}

const HIGHLIGHT_ALL = "ccgui-chat-search";
const HIGHLIGHT_CURRENT = "ccgui-chat-search-current";

const TEXT_BLOCK = "address, blockquote, dd, div, dt, h1, h2, h3, h4, h5, h6, li, p, pre, td, th";
const SKIP_TEXT = 'button, script, style, svg, [hidden], [aria-hidden="true"], .md-codeblock-header';

/** Concatenate adjacent inline runs so a query can cross syntax coloring spans. */
function findTextRanges(root: HTMLElement, pattern: RegExp): Range[] {
  const doc = root.ownerDocument;
  const ranges: Range[] = [];
  let text = "";
  let parts: { node: Text; offset: number }[] = [];
  const flush = () => {
    let first = 0;
    let last = 0;
    for (const match of text.matchAll(pattern)) {
      const start = match.index;
      const end = start + match[0].length;
      while (first + 1 < parts.length && parts[first + 1].offset <= start) first++;
      last = Math.max(first, last);
      while (last + 1 < parts.length && parts[last + 1].offset < end) last++;
      const range = doc.createRange();
      range.setStart(parts[first].node, start - parts[first].offset);
      range.setEnd(parts[last].node, end - parts[last].offset);
      ranges.push(range);
    }
    text = "";
    parts = [];
  };
  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, {
    acceptNode(node) {
      if (!(node instanceof Element)) return NodeFilter.FILTER_ACCEPT;
      if (node.matches(SKIP_TEXT)) return NodeFilter.FILTER_REJECT;
      return node.tagName === "BR" ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
    },
  });
  let block: Element | null = null;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!(node instanceof Text)) {
      flush();
      continue;
    }
    const nextBlock = node.parentElement?.closest(TEXT_BLOCK) ?? root;
    if (block !== nextBlock) flush();
    block = nextBlock;
    if (node.length === 0) continue;
    parts.push({ node, offset: text.length });
    text += node.data;
  }
  flush();
  return ranges;
}

function registerRanges(registry: HighlightRegistry, name: string, ranges: Range[], priority: number) {
  if (ranges.length === 0) return;
  const highlight = registry.get(name) ?? new Highlight();
  if (!highlight.size) {
    highlight.priority = priority;
    registry.set(name, highlight);
  }
  for (const range of ranges) highlight.add(range);
  return () => {
    for (const range of ranges) highlight.delete(range);
    if (!highlight.size && registry.get(name) === highlight) registry.delete(name);
  };
}

/** Return the active text range for scrolling even on browsers without custom highlights. */
export function paintSearchHighlights(
  root: HTMLElement,
  query: string,
  match: TimelineMatch,
) {
  const pattern = searchPattern(query);
  if (!pattern) return { activeRange: undefined, fallback: undefined, clear: () => {} };
  const registry = typeof CSS !== "undefined" && typeof Highlight !== "undefined"
    ? CSS.highlights
    : undefined;
  const all: Range[] = [];
  let activeRange: Range | undefined;
  let fallback: HTMLElement | undefined;
  for (const row of root.querySelectorAll<HTMLElement>(":scope > [data-virtual-inner] > [data-index]")) {
    const isActiveRow = Number(row.dataset.index) === match.rowIndex;
    if (isActiveRow) fallback = row;
    if (!registry && !isActiveRow) continue;
    const process = row.querySelector("[data-timeline-search-process]");
    const entries = process
      ? process.querySelectorAll<HTMLElement>("[data-process-item-index]")
      : [row];
    for (const entry of entries) {
      if (entry.closest('[aria-hidden="true"], [hidden]')) continue;
      const itemIndex = process ? Number(entry.dataset.processItemIndex) : undefined;
      const isActiveEntry = isActiveRow && itemIndex === match.itemIndex;
      if (!registry && !isActiveEntry) continue;
      const item = process ? entry.closest("li") ?? entry : entry;
      if (isActiveEntry && process) fallback = item;
      const body = item.querySelector<HTMLElement>(".prose-chat, [data-timeline-search-text]") ?? item;
      const ranges = findTextRanges(body, pattern);
      // Hidden Markdown destinations and generated labels can change the
      // visible count. Keep the row locator when the ordinals cannot agree.
      if (isActiveEntry && ranges.length === match.occurrenceCount) {
        activeRange = ranges[match.occurrence];
      }
      if (registry) {
        for (const range of ranges) {
          if (range !== activeRange) all.push(range);
        }
      }
    }
  }
  const removeAll = registry && registerRanges(registry, HIGHLIGHT_ALL, all, 0);
  const removeCurrent = registry && activeRange && registerRanges(registry, HIGHLIGHT_CURRENT, [activeRange], 1);
  return {
    activeRange,
    fallback,
    // Each split pane owns only the ranges it registered.
    clear: () => {
      removeAll?.();
      removeCurrent?.();
    },
  };
}
