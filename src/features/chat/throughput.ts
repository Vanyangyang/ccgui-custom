/** Host observations only. Never infer tokens or timing from message text/usage. */
export interface ThroughputSample {
  version: 1;
  source: "claude" | "codex_app_server";
  status: "running" | "complete" | "partial";
  outputTokens: number | null;
  elapsedMs: number | null;
  generation: { outputTokens: number; elapsedMs: number } | null;
  generationReason: "reasoning" | "tools" | "non_streaming" | "missing_usage" | "insufficient_timing" | "ambiguous" | "unsupported" | null;
}

export interface ThroughputState {
  runId: string;
  seq: number;
  sample: ThroughputSample | null;
  /** A terminal boundary cannot be reopened by a delayed running sample. */
  ended: boolean;
}

const REASONS = ["reasoning", "tools", "non_streaming", "missing_usage", "insufficient_timing", "ambiguous", "unsupported"];
const record = (value: unknown): Record<string, unknown> | null => value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
const tokens = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const duration = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value) && value > 0;

export function parseThroughput(value: unknown): ThroughputSample | null {
  const raw = record(value);
  if (!raw || raw.version !== 1 || typeof raw.source !== "string" || !["claude", "codex_app_server"].includes(raw.source) ||
    typeof raw.status !== "string" || !["running", "complete", "partial"].includes(raw.status) ||
    !(raw.generationReason === null || typeof raw.generationReason === "string" && REASONS.includes(raw.generationReason))) return null;
  // Invalid numbers become missing measurements; they never reach a rate.
  const gen = record(raw.generation);
  const generation = raw.generationReason === null && gen && tokens(gen.outputTokens) && gen.outputTokens > 1 && duration(gen.elapsedMs)
    ? { outputTokens: gen.outputTokens, elapsedMs: gen.elapsedMs } : null;
  return {
    version: 1,
    source: raw.source as ThroughputSample["source"],
    status: raw.status as ThroughputSample["status"],
    outputTokens: tokens(raw.outputTokens) ? raw.outputTokens : null,
    elapsedMs: duration(raw.elapsedMs) ? raw.elapsedMs : null,
    generation,
    generationReason: generation ? null : raw.generationReason as ThroughputSample["generationReason"] ?? "insufficient_timing",
  };
}

function rate(count: number, milliseconds: number): number | null {
  const value = count / (milliseconds / 1000);
  return Number.isFinite(value) ? value : null;
}

export function averageTps(sample: ThroughputSample | null | undefined): number | null {
  return sample && sample.status !== "partial" && tokens(sample.outputTokens) && duration(sample.elapsedMs)
    ? rate(sample.outputTokens, sample.elapsedMs) : null;
}

export function generationTps(sample: ThroughputSample | null | undefined): number | null {
  const gen = sample?.generation;
  return sample && sample.status !== "partial" && sample.generationReason === null && gen && tokens(gen.outputTokens) && gen.outputTokens > 1 && duration(gen.elapsedMs)
    ? rate(gen.outputTokens - 1, gen.elapsedMs) : null;
}

export function beginThroughput(runId: string, seq = -1): ThroughputState {
  return { runId, seq, sample: null, ended: false };
}

export function settleThroughput(state: ThroughputState | null | undefined, runId?: string, partial = false, seq?: number): ThroughputState | null {
  if (!state || (runId && state.runId !== runId) || (seq !== undefined && seq <= state.seq)) return state ?? null;
  return { ...state, seq: seq ?? state.seq, ended: true, sample: state.sample && (partial || state.sample.status === "running")
    ? { ...state.sample, status: "partial" } : state.sample };
}

export function updateThroughput(state: ThroughputState, runId: string, seq: number, sample: ThroughputSample): ThroughputState {
  if (state.runId !== runId || !Number.isSafeInteger(seq) || seq <= state.seq ||
    state.ended || state.sample?.status === "partial") return state;
  return { runId, seq, sample, ended: false };
}

/** Sender state owns the run; a native placeholder may own its newer sample. */
export function mergeThroughput(sender: ThroughputState | null | undefined, native: ThroughputState | null | undefined): ThroughputState | null {
  if (!sender) return native ?? null;
  if (!native || native.runId !== sender.runId || native.seq <= sender.seq) return sender;
  if (sender.ended) return sender;
  return { ...native, ended: sender.ended || native.ended };
}
