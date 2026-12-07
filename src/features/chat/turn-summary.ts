import type { Message } from "@/lib/ipc";
import { MAX_PLAUSIBLE_TPS, MIN_COMPLETE_WINDOW_MS } from "./throughput";
import { parseUsageForAccounting } from "./usage";

export interface TurnSpeedBreakdown {
  modelMs: number;
  toolMs: number;
  waitMs: number;
  startupMs: number;
  wallMs: number;
}

/** Measurements and reported usage for one finished reply. */
export interface TurnSummary {
  /** Wall clock from send to completion; includes tool execution and waits. */
  durationMs: number | null;
  firstTextMs: number | null;
  /** Whole prompt side: fresh input plus cache reads and writes. */
  input: number;
  output: number;
  /** False for partial turns or snapshots that do not cover a whole turn. */
  usageComplete: boolean;
  /** Share of the reported prompt served from cache, 0–100, when both counts are known. */
  cacheHitPercent: number | null;
  cacheHitScope: "turn" | "last_request" | "reported" | null;
  /** Reasoning/thinking tokens when the engine reports them on their own. */
  reasoning: number | null;
  /** Tool calls the turn made. */
  tools: number;
  /** Active-time model inference speed when paired turn_throughput is present;
   *  falls back to whole-turn wall speed only for older checkpointed records. */
  outputTps: number | null;
  speedBasis?: "model" | "wall" | null;
  breakdown?: TurnSpeedBreakdown | null;
}

interface TurnThroughputMeta {
  outputTokens: number;
  elapsedMs: number;
  breakdown: TurnSpeedBreakdown | null;
  verifiedToolTiming: boolean;
}

const nonNegativeMs = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;

/** 读取附加在消息 usage JSON 上的可信终态吞吐样本（活跃模型耗时 + 可选阶段拆分），不改变通用 parseUsage 对上下文占用的解释。 */
function readTurnThroughput(raw: Record<string, unknown> | null): TurnThroughputMeta | null {
  const candidate = raw?.turn_throughput;
  if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) return null;
  const rec = candidate as Record<string, unknown>;
  const outputTokens = rec.output_tokens ?? rec.outputTokens;
  const elapsedMs = rec.elapsed_ms ?? rec.elapsedMs;
  if (
    typeof outputTokens !== "number" ||
    !Number.isSafeInteger(outputTokens) ||
    outputTokens < 0 ||
    typeof elapsedMs !== "number" ||
    !Number.isFinite(elapsedMs) ||
    elapsedMs <= 0
  ) {
    return null;
  }
  const wallMs = nonNegativeMs(rec.wall_ms ?? rec.wallMs);
  const toolMs = nonNegativeMs(rec.tool_ms ?? rec.toolMs);
  const waitMs = nonNegativeMs(rec.wait_ms ?? rec.waitMs);
  const startupMs = nonNegativeMs(rec.startup_ms ?? rec.startupMs);
  const breakdown =
    wallMs !== null && wallMs > 0
      ? {
          modelMs: elapsedMs,
          toolMs: toolMs ?? 0,
          waitMs: waitMs ?? 0,
          startupMs: startupMs ?? 0,
          wallMs,
        }
      : null;
  return { outputTokens, elapsedMs, breakdown, verifiedToolTiming: rec.verified_tool_timing === true };
}

function reportedUsageScope(raw: Record<string, unknown> | null, engine?: string): "turn" | "last_request" | "reported" {
  if (!raw) return "turn";
  if (raw.usage_scope === "last_request") return "last_request";
  if (raw.turn_status === "partial" || raw.usage_scope === "unknown") return "reported";
  if (raw.usage_scope === "turn") return "turn";
  const info = raw.info && typeof raw.info === "object" ? (raw.info as Record<string, unknown>) : null;
  const last = info?.last_token_usage ?? raw.last_token_usage;
  return (last && typeof last === "object") || (engine === "grok" && typeof raw.inputTokens === "number")
    ? "last_request" : "turn";
}

export function buildTurnSummary(
  message: Pick<Message, "usage" | "durationMs" | "firstTextMs">,
  tools = 0,
  engine?: string,
): TurnSummary | null {
  // Context-only snapshots (including AGY history metadata) describe occupancy,
  // not the tokens spent answering this turn.
  const raw = message.usage && typeof message.usage === "object"
    ? message.usage as Record<string, unknown>
    : null;
  const turnExcluded = typeof raw?.turn_throughput_reason === "string" && raw.turn_throughput_reason.length > 0;
  // A partial terminal boundary or explicit exclusion overrides paired data.
  const turnThroughput = raw?.turn_status === "partial" || turnExcluded ? null : readTurnThroughput(raw);
  const usageScope = reportedUsageScope(raw, engine);
  const usageComplete = usageScope === "turn";
  const hasTurnUsage =
    raw?.usage_scope === "turn" ||
    raw?.usage_scope === "unknown" ||
    usageScope === "last_request" ||
    turnThroughput !== null;
  const usage = !hasTurnUsage && raw?.context_usage_kind && raw.context_usage_kind !== "billing"
    ? null
    : parseUsageForAccounting(message.usage, engine);
  const durationMs =
    message.durationMs != null && Number.isFinite(message.durationMs) && message.durationMs > 0
      ? message.durationMs
      : null;
  const firstTextMs = nonNegativeMs(message.firstTextMs);
  const input = usage ? usage.input + usage.cacheRead + usage.cacheWrite : 0;
  // 有可信终态吞吐样本时展示该本轮主对话 output（但不将 Codex last input 伪装成整轮 input）。
  const output = turnThroughput ? turnThroughput.outputTokens : (usage?.output ?? 0);
  const toolCount = Number.isFinite(tools) && tools > 0 ? Math.floor(tools) : 0;
  if (durationMs == null && firstTextMs == null && !input && !output && !toolCount) return null;
  const legacyCodexTiming = engine === "codex" && !turnThroughput?.verifiedToolTiming
    && (turnThroughput?.breakdown?.toolMs ?? 0) > 0;
  const rawSampleTps =
    !legacyCodexTiming && turnThroughput && turnThroughput.outputTokens > 0 && turnThroughput.elapsedMs >= MIN_COMPLETE_WINDOW_MS
      ? turnThroughput.outputTokens / (turnThroughput.elapsedMs / 1000)
      : null;
  const sampleTps =
    rawSampleTps != null && Number.isFinite(rawSampleTps) && rawSampleTps <= MAX_PLAUSIBLE_TPS
      ? rawSampleTps
      : null;
  const wallSpeedDuration = legacyCodexTiming ? turnThroughput?.breakdown?.wallMs : durationMs;
  const rawWallTps =
    !turnExcluded &&
    (legacyCodexTiming || (turnThroughput === null && usageComplete)) &&
    wallSpeedDuration != null &&
    wallSpeedDuration >= MIN_COMPLETE_WINDOW_MS &&
    output > 0
      ? output / (wallSpeedDuration / 1000)
      : null;
  const wallTps =
    rawWallTps != null && Number.isFinite(rawWallTps) && rawWallTps <= MAX_PLAUSIBLE_TPS
      ? rawWallTps
      : null;
  const outputTps = sampleTps ?? wallTps;
  const speedBasis = sampleTps != null ? "model" : wallTps != null ? "wall" : null;
  const breakdown = sampleTps != null ? (turnThroughput?.breakdown ?? null) : null;
  const cacheHitPercent = usage && usage.promptTokens
    ? Math.round((usage.cacheRead / usage.promptTokens) * 1_000) / 10
    : null;
  return {
    durationMs,
    firstTextMs,
    input,
    output,
    usageComplete,
    cacheHitPercent,
    cacheHitScope: cacheHitPercent === null ? null : usageScope,
    reasoning: usage?.reasoning ?? null,
    tools: toolCount,
    outputTps,
    speedBasis,
    breakdown,
  };
}
