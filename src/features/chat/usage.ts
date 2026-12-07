/**
 * Denominator for the context gauge when nothing real is known: neither the
 * engine's own report nor the model catalog supplied a window.
 *
 * It is a last resort, not a default. Every engine that knows its window
 * reports it — Codex through its rollout/`debug models`, Claude through the
 * `modelUsage` map on its result line — so a value here means the engine said
 * nothing, and the gauge is a guess (pi, agy and dsh today).
 */
export const ASSUMED_CONTEXT_WINDOW = 200_000;

export interface ParsedUsage {
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  total: number;
  /** Reported prompt total when the input and cache fields support a ratio. */
  promptTokens?: number;
  /** Reasoning/thinking tokens when the engine reports them separately. */
  reasoning?: number;
  /** Engine-reported window (Codex `model_context_window`). */
  contextWindow?: number;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" ? (value as Record<string, unknown>) : null;
}

function num(u: Record<string, unknown>, k: string): number {
  return typeof u[k] === "number" ? (u[k] as number) : 0;
}

function isTokenCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function reportedWindow(...sources: Array<Record<string, unknown> | null>): number | undefined {
  for (const source of sources) {
    for (const key of ["model_context_window", "context_window", "contextWindow"]) {
      const raw = source?.[key];
      const match = typeof raw === "string" ? raw.trim().match(/^(\d+(?:\.\d+)?)\s*([kKmM]?)$/) : null;
      const n = typeof raw === "number" ? raw : match
        ? Number(match[1]) * ({ k: 1000, m: 1000000 }[match[2].toLowerCase()] ?? 1) : 0;
      if (Number.isFinite(n) && n > 0) return n;
    }
  }
  return undefined;
}

/** Window metadata is useful even before any tokens have been reported. */
export function reportedContextWindow(usage: unknown): number | undefined {
  const raw = asRecord(usage);
  const info = asRecord(raw?.info);
  return reportedWindow(raw, info, asRecord(raw?.last_token_usage), asRecord(info?.last_token_usage));
}

/** Engines whose cache counters sit *inside* `input_tokens`. Codex reports
 *  `cached_input_tokens` / `cache_write_input_tokens` as parts of the prompt
 *  it bills (`total_tokens` = input + output), while Claude and the pi family
 *  report `cache_read_input_tokens` / `cacheRead` outside it. */
function cacheInsideInput(u: Record<string, unknown>): boolean {
  // agy exposes the cache under both names; the claude-style key says it sits
  // outside `input_tokens` (see engine/agy_throughput.rs).
  return (typeof u.cached_input_tokens === "number" || typeof u.cache_write_input_tokens === "number") &&
    typeof u.cache_read_input_tokens !== "number";
}

/** Normalize the per-engine usage shapes (snake_case for claude/codex, bare
 * keys for pi/omp) into one token breakdown. Returns null when no tokens
 * were reported at all. */
export function parseUsage(usage: unknown, engine?: string): ParsedUsage | null {
  const raw = asRecord(usage);
  if (!raw) return null;
  // Codex token_count info: occupancy is last_token_usage; the sibling
  // total_token_usage is session-billed cumulative and must not fill the bar.
  const info = asRecord(raw.info) ?? raw;
  const nested = asRecord(info.last_token_usage) ?? asRecord(raw.last_token_usage);
  const u = nested ?? info;
  const inputCount = [u.input_tokens, u.input, u.inputTokens].find((value): value is number => typeof value === "number");
  const reportedInput = inputCount ?? 0;
  const output = num(u, "output_tokens") || num(u, "output") || num(u, "outputTokens");
  const nestedCache = asRecord(u.cache);
  // Codex names its cache fields differently (cached_input_tokens /
  // cache_write_input_tokens): without them a codex report's cache hits land
  // in the ledger as zero.
  const cacheReadCount = [u.cache_read_input_tokens, u.cacheRead, u.cached_input_tokens, nestedCache?.read]
    .find((value): value is number => typeof value === "number");
  const cacheWriteCount = [u.cache_creation_input_tokens, u.cacheWrite, u.cache_write_input_tokens, nestedCache?.write]
    .find((value): value is number => typeof value === "number");
  const read = isTokenCount(cacheReadCount) ? cacheReadCount : 0;
  const write = isTokenCount(cacheWriteCount) ? cacheWriteCount : 0;
  // Fold codex's cache counters out of its input so the four parts never
  // overlap. Adding them on top inflated every total by the whole cache
  // volume (a cache-heavy codex turn counted ~3x its real prompt).
  // Older Grok ACP payloads use the same camelCase keys as OMP, but Grok's
  // input already includes cache reads and writes.
  const inclusiveInput = cacheInsideInput(u) || (engine === "grok" && typeof u.inputTokens === "number" &&
    typeof u.input_tokens !== "number" && typeof u.input !== "number");
  const cacheFitsInput = !inclusiveInput || !isTokenCount(inputCount) || read + write <= inputCount;
  const cacheRead = cacheFitsInput ? read : 0;
  const cacheWrite = cacheFitsInput ? write : 0;
  const input = inclusiveInput && isTokenCount(reportedInput)
    ? Math.max(0, reportedInput - cacheRead - cacheWrite)
    : reportedInput;
  const reportedTotal = num(u, "total_tokens") || num(u, "totalTokens");
  const promptTokens = input + cacheRead + cacheWrite;
  const total = Number.isFinite(reportedTotal) && reportedTotal !== 0 ? reportedTotal : promptTokens + output;
  if (!Number.isFinite(total) || total === 0) return null;
  const reasoning =
    num(u, "thinking_tokens") || num(u, "reasoning_output_tokens") || num(u, "reasoning_tokens");
  // Old rollups and some adapters defaulted missing cache data to zero before
  // saving. A legacy rollup can also have lost OMP/Grok's camelCase input.
  const legacyCounts = u.cache_counts_complete === undefined && typeof u.cache_read_input_tokens === "number";
  const legacyDirectReport = engine === "claude" || u.usage_scope === "last_request";
  const legacyDefaultedZero = legacyCounts && cacheReadCount === 0 &&
    (engine === "cursor" || engine === "agy" || !legacyDirectReport);
  const legacyDroppedInput = legacyCounts && (engine === "grok" || engine === "omp") &&
    u.usage_scope === undefined && inputCount === 0 && output === 0;
  const validPrompt = u.cache_counts_complete !== false && !legacyDefaultedZero && !legacyDroppedInput &&
    isTokenCount(cacheReadCount) && (cacheWriteCount === undefined || isTokenCount(cacheWriteCount)) &&
    isTokenCount(inputCount) && isTokenCount(promptTokens) && cacheFitsInput;
  return {
    input,
    output,
    cacheRead,
    cacheWrite,
    total,
    ...(validPrompt ? { promptTokens } : {}),
    ...(isTokenCount(reasoning) && reasoning > 0 ? { reasoning } : {}),
    contextWindow: reportedContextWindow(raw),
  };
}

/** The context gauge tolerates malformed legacy counts for its clamped display.
 *  Turn totals and the ledger only accept safe, nonnegative token counts. */
export function parseUsageForAccounting(usage: unknown, engine?: string): ParsedUsage | null {
  const parsed = parseUsage(usage, engine);
  return parsed && [parsed.input, parsed.output, parsed.cacheRead, parsed.cacheWrite, parsed.total].every(isTokenCount)
    ? parsed : null;
}

/**
 * Cursor 的 result.usage 把这一轮里每次模型调用的 token 加总，缓存已从 input 里拆出。
 * 一次调用的提示词不会超过所选窗口太多；超过窗口的合计不能当成当前占用。
 */
export function cursorContextOccupancyKnown(usage: unknown, maxTokens: number): boolean {
  const parsed = parseUsage(usage);
  if (!parsed || !(maxTokens > 0)) return false;
  const prompt = parsed.input + parsed.cacheRead + parsed.cacheWrite;
  return prompt <= maxTokens * 1.05;
}

export interface CursorContextCategory {
  id: string;
  tokens: number;
}

export interface CursorContextSelection {
  occupancyKnown: boolean;
  capacityKnown: boolean;
  max?: number;
  used?: number;
  pct?: number;
  categories: CursorContextCategory[];
}

const EMPTY_CURSOR_CONTEXT: CursorContextSelection = {
  occupancyKnown: false,
  capacityKnown: false,
  categories: [],
};

function finiteCount(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? Math.round(value) : undefined;
}

/**
 * 【cursor上下文】优先用本机会话状态里的当前占用。没有这份读数时，不把整轮合计当成占用。
 */
export function selectCursorContext(usage: unknown, modelWindow?: number): CursorContextSelection {
  const raw = asRecord(usage);
  if (raw?.context_usage_kind !== "current_context") return EMPTY_CURSOR_CONTEXT;
  const context = asRecord(raw.context_usage);
  if (!context) return EMPTY_CURSOR_CONTEXT;
  const used = finiteCount(context.used_tokens);
  const reportedMax = reportedContextWindow(context);
  const fallbackMax = typeof modelWindow === "number" && Number.isFinite(modelWindow) && modelWindow > 0
    ? Math.round(modelWindow)
    : undefined;
  const max = reportedMax ?? fallbackMax;
  if (used === undefined || max === undefined || used > max * 1.05) return EMPTY_CURSOR_CONTEXT;
  return {
    occupancyKnown: true,
    capacityKnown: true,
    max,
    used,
    pct: Math.max(0, Math.min(100, Math.round((used / max) * 100))),
    categories: reconcileContextCategories(context.categories, used),
  };
}

/**
 * Native context breakdown (Cursor conversation state, AGY ContextWindowMetadata)
 * reconciled to the reported occupancy so the bar never exceeds it.
 * 【cursor/agy上下文】分类对不上当前占用时，用一条对话占用兜住总数，避免进度条超过窗口。
 */
export function reconcileContextCategories(raw: unknown, used: number): CursorContextCategory[] {
  const categories: CursorContextCategory[] = [];
  if (Array.isArray(raw)) {
    for (const item of raw) {
      const category = asRecord(item);
      const id = typeof category?.id === "string" ? category.id : "";
      const tokens = finiteCount(category?.tokens);
      if (!/^[a-z0-9_]{1,40}$/.test(id) || tokens === undefined || tokens === 0 || tokens > used) continue;
      categories.push({ id, tokens });
      if (categories.length === 32) break;
    }
  }
  const summed = categories.reduce((sum, category) => sum + category.tokens, 0);
  const remainder = used - summed;
  const parts = categories.length === 0
    ? (used > 0 ? [{ id: "conversation", tokens: used }] : [])
    : summed > used
      ? [{ id: "conversation", tokens: used }]
      : remainder > 0 && categories.some((category) => category.id === "uncategorized")
        ? categories.map((category) => category.id === "uncategorized"
          ? { id: category.id, tokens: category.tokens + remainder } : category)
        : remainder > 0
          ? [...categories, { id: "uncategorized", tokens: remainder }]
          : categories;
  return parts.filter((part) => part.tokens > 0);
}

/** True when a usage payload carries non-zero token counts or a native context snapshot. */
export function hasReadableUsage(usage: unknown): boolean {
  const raw = asRecord(usage);
  return Boolean(raw && (parseUsage(raw) !== null || raw.context_usage != null));
}

/** AGY's live ACP-driver snapshot is authoritative, including an empty context
 *  after compaction. Current builds read AGY's native ContextWindowMetadata
 *  (`agy_native_context`); `acp_usage_update` with a window is the legacy shape. */
export function hasAcpContextUsage(usage: unknown): boolean {
  const raw = asRecord(usage);
  const context = asRecord(raw?.context_usage);
  return (raw?.context_usage_source === "agy_native_context" || raw?.context_usage_source === "acp_usage_update") &&
    raw.context_usage_kind === "current_context" &&
    typeof raw.model_context_window === "number" && Number.isSafeInteger(raw.model_context_window) &&
    raw.model_context_window > 0 &&
    typeof context?.input_tokens === "number" && Number.isSafeInteger(context.input_tokens) &&
    context.input_tokens >= 0 && context.output_tokens === 0;
}

/** Keep the last reading visible while retiring its priority at a new turn boundary. */
export function staleAcpContextUsage(usage: unknown): unknown {
  const raw = asRecord(usage);
  return hasAcpContextUsage(raw) && raw?.context_usage_stale !== true
    ? { ...raw, context_usage_stale: true } : usage;
}

/** Latest message usage snapshot on a page that actually reports occupancy.
 *  Falls back to the last non-null usage (e.g. window-only metadata) when no
 *  row has token counts yet. */
export function latestMessageUsage(messages: ReadonlyArray<{ usage?: unknown }>): unknown {
  for (let i = messages.length - 1; i >= 0; i--) {
    if (hasReadableUsage(messages[i].usage)) return messages[i].usage ?? null;
  }
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].usage != null) return messages[i].usage ?? null;
  }
  return null;
}

/** Keep a previously reported context window when a later snapshot omits it.
 *  【cursor/agy上下文】后到的计费合计或空快照如果没带当前占用，沿用上一份，避免仪表退回未知。 */
export function mergeUsage(next: unknown, prev: unknown): unknown {
  if (!next) return prev ?? null;
  const nextObj = asRecord(next);
  const prevObj = asRecord(prev);
  if (!nextObj || !prevObj) return next;
  if (hasAcpContextUsage(nextObj) && nextObj.context_usage_stale !== true) {
    // A usage_update carries occupancy only; it must not erase the last bill.
    const merged: Record<string, unknown> = parseUsage(nextObj) === null ? {
      ...prevObj,
      context_usage_kind: nextObj.context_usage_kind,
      context_usage_source: nextObj.context_usage_source,
      context_usage: nextObj.context_usage,
      model_context_window: nextObj.model_context_window,
    } : { ...nextObj };
    delete merged.context_usage_stale;
    return merged;
  }
  if (hasAcpContextUsage(prevObj) && prevObj.context_usage_stale !== true) {
    // A late DB read can itself contain current_context, but is less authoritative.
    const merged: Record<string, unknown> = {
      ...(parseUsage(nextObj) !== null ? nextObj : prevObj),
      context_usage_kind: prevObj.context_usage_kind,
      context_usage: prevObj.context_usage,
      context_usage_source: prevObj.context_usage_source,
      model_context_window: reportedContextWindow(prevObj),
    };
    delete merged.context_usage_stale;
    return merged;
  }
  const nextContext = asRecord(nextObj.context_usage);
  if (hasAcpContextUsage(prevObj) && prevObj.context_usage_stale === true &&
    (nextObj.context_usage_kind === "current_context" || nextObj.context_usage_kind === "last_prompt") &&
    (parseUsage(nextContext) !== null || (nextContext?.input_tokens === 0 && nextContext.output_tokens === 0))) {
    return nextObj;
  }
  // An all-zero placeholder (e.g. a locally generated error row or aborted turn)
  // carries no occupancy of its own and must not wipe a known token snapshot;
  // only a context window attached to it is worth forwarding.
  if (!hasReadableUsage(nextObj) && hasReadableUsage(prevObj)) {
    const nextWindow = reportedContextWindow(nextObj);
    return nextWindow ? { ...prevObj, model_context_window: nextWindow } : prev;
  }
  const window = reportedContextWindow(nextObj) ? undefined : reportedContextWindow(prevObj);
  const withWindow = window ? { ...nextObj, model_context_window: window } : nextObj;
  const nextHasCurrentContext =
    withWindow.context_usage_kind === "current_context" && withWindow.context_usage != null;
  const nextHasAnyContext =
    Boolean(withWindow.context_usage_kind) && withWindow.context_usage != null;
  if (
    nextHasCurrentContext ||
    prevObj.context_usage == null ||
    (nextHasAnyContext && prevObj.context_usage_kind !== "current_context")
  ) {
    return withWindow;
  }
  return {
    ...withWindow,
    context_usage_kind: prevObj.context_usage_kind,
    context_usage: prevObj.context_usage,
    ...(prevObj.context_usage_source !== undefined ? { context_usage_source: prevObj.context_usage_source } : {}),
    ...(prevObj.context_usage_stale === true ? { context_usage_stale: true } : {}),
  };
}
