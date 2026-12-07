/**
 * Hysteresis-gated auto-widening predicate for the chat composer.
 *
 * Wide characters (CJK / emoji, code point >= 0x1100) count as 2 columns so
 * Chinese and English drafts cross the expand/collapse thresholds at roughly
 * the same visual line budget inside a 48rem (768px) composer.
 */
const EXPAND_WEIGHTED_CHARS = 160;
const COLLAPSE_WEIGHTED_CHARS = 100;
const EXPAND_LINE_COUNT = 4;
const COLLAPSE_LINE_COUNT = 2;

export function measureComposerText(text: string): {
  weightedChars: number;
  lineCount: number;
} {
  if (!text.trim()) return { weightedChars: 0, lineCount: 0 };
  let weightedChars = 0;
  let lineCount = 1;
  for (const ch of text) {
    if (ch === "\n") {
      lineCount += 1;
      continue;
    }
    if (ch === "\r") continue;
    const cp = ch.codePointAt(0) ?? 0;
    weightedChars += cp >= 0x1100 ? 2 : 1;
  }
  return { weightedChars, lineCount };
}

export function computeComposerExpanded(
  text: string,
  currentlyExpanded: boolean,
): boolean {
  const { weightedChars, lineCount } = measureComposerText(text);
  if (weightedChars === 0) return false;
  if (currentlyExpanded) {
    return !(
      weightedChars <= COLLAPSE_WEIGHTED_CHARS &&
      lineCount <= COLLAPSE_LINE_COUNT
    );
  }
  return weightedChars >= EXPAND_WEIGHTED_CHARS || lineCount >= EXPAND_LINE_COUNT;
}
