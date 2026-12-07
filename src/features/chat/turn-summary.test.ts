// @vitest-environment node
import { describe, expect, it } from "vitest";
import { buildTurnSummary } from "./turn-summary";
import { parseUsage } from "./usage";

describe("finished turn summary", () => {
  it("omits absent data and context-only snapshots", () => {
    expect(buildTurnSummary({})).toBeNull();
    expect(buildTurnSummary({ usage: { model_context_window: 1_000_000 } })).toBeNull();
    expect(buildTurnSummary({ usage: { context_usage_kind: "last_prompt", input_tokens: 900, output_tokens: 30 } })).toBeNull();
  });

  it("uses a measured first-text time independently of total duration and usage", () => {
    expect(buildTurnSummary({ firstTextMs: 0 })).toMatchObject({ firstTextMs: 0, durationMs: null });
    expect(buildTurnSummary({ firstTextMs: -1 })).toBeNull();
    expect(buildTurnSummary({ firstTextMs: Infinity })).toBeNull();
  });

  it("falls back to whole-turn wall duration for older records without turn_throughput", () => {
    const summary = buildTurnSummary({ durationMs: 10_000, usage: {
      input_tokens: 100, cache_read_input_tokens: 800,
      cache_creation_input_tokens: 100, output_tokens: 200, reasoning_output_tokens: 50,
    } }, 3);
    expect(summary).toEqual({
      durationMs: 10_000,
      firstTextMs: null,
      input: 1000,
      output: 200,
      usageComplete: true,
      cacheHitPercent: 80,
      cacheHitScope: "turn",
      reasoning: 50,
      tools: 3,
      outputTps: 20,
      speedBasis: "wall",
      breakdown: null,
    });
  });

  it("uses active-time model_ms and breakdown when paired turn_throughput is present", () => {
    const summary = buildTurnSummary({
      durationMs: 9_200,
      usage: {
        usage_scope: "turn",
        input_tokens: 400,
        cache_read_input_tokens: 600,
        output_tokens: 100,
        thinking_tokens: 30,
        turn_throughput: {
          output_tokens: 100,
          elapsed_ms: 2_000,
          wall_ms: 9_200,
          tool_ms: 5_400,
          wait_ms: 0,
          startup_ms: 1_800,
        },
      },
    }, 2);
    expect(summary).toEqual({
      durationMs: 9_200,
      firstTextMs: null,
      input: 1_000,
      output: 100,
      usageComplete: true,
      cacheHitPercent: 60,
      cacheHitScope: "turn",
      reasoning: 30,
      tools: 2,
      outputTps: 50,
      speedBasis: "model",
      breakdown: {
        modelMs: 2_000,
        toolMs: 5_400,
        waitMs: 0,
        startupMs: 1_800,
        wallMs: 9_200,
      },
    });
  });

  it("suppresses fallback wall speed when turn_throughput_reason marks the turn excluded or rate exceeds 1000 tok/s", () => {
    expect(buildTurnSummary({
      durationMs: 5_000,
      usage: {
        usage_scope: "turn",
        input_tokens: 1000,
        output_tokens: 2500,
        turn_throughput_reason: "subagent_mixed",
      },
    })).toMatchObject({
      input: 1000,
      output: 2500,
      usageComplete: true,
      outputTps: null,
      speedBasis: null,
    });

    expect(buildTurnSummary({
      durationMs: 1_000,
      usage: {
        usage_scope: "turn",
        input_tokens: 100,
        output_tokens: 24_764,
        turn_throughput: { output_tokens: 24_764, elapsed_ms: 1_000 },
      },
    })?.outputTps).toBeNull();
  });

  it("does not double count Codex cached input or reasoning output", () => {
    const summary = buildTurnSummary({ usage: {
      input_tokens: 1000, cached_input_tokens: 800, output_tokens: 200,
      reasoning_output_tokens: 150, total_tokens: 1200,
    } });
    expect(summary).toMatchObject({ input: 1000, output: 200, cacheHitPercent: 80, reasoning: 150 });
    expect(summary?.outputTps).toBeNull();
  });

  it("does not turn malformed counters or timer noise into statistics", () => {
    expect(buildTurnSummary({ usage: { input_tokens: -100, output_tokens: 200 } })).toBeNull();
    expect(buildTurnSummary({ usage: { input_tokens: Infinity } })).toBeNull();
    expect(buildTurnSummary({ durationMs: NaN })).toBeNull();
    expect(buildTurnSummary({ durationMs: 100, usage: { output_tokens: 200 } })?.outputTps).toBeNull();
    expect(buildTurnSummary({ durationMs: 1000 }, Infinity)).toMatchObject({ tools: 0, outputTps: null });
  });

  it("reports cache for incomplete native history using the reported input", () => {
    expect(buildTurnSummary({ durationMs: 5000, usage: {
      input_tokens: 100, output_tokens: 20, cache_read_input_tokens: 50, usage_scope: "unknown",
    } })).toMatchObject({ input: 150, output: 20, usageComplete: false, cacheHitPercent: 33.3,
      cacheHitScope: "reported", outputTps: null });
  });

  it("reads native turn billing while retaining a separate context snapshot", () => {
    expect(buildTurnSummary({ usage: {
      usage_scope: "turn", input_tokens: 100, output_tokens: 20,
      context_usage_kind: "current_context", context_usage: { input_tokens: 9999 },
    } })).toMatchObject({ input: 100, output: 20, usageComplete: true });
  });

  it("uses verified Codex active-time throughput sample (20 tok/s) instead of last request output divided by turn duration (0.3 tok/s)", () => {
    const usage = {
      usage_scope: "last_request",
      input_tokens: 45_000,
      cached_input_tokens: 36_000,
      output_tokens: 90,
      reasoning_output_tokens: 40,
      total_tokens: 45_090,
      turn_throughput: { output_tokens: 6_000, elapsed_ms: 300_000 },
    };
    expect(parseUsage(usage)).toMatchObject({
      input: 9_000,
      cacheRead: 36_000,
      output: 90,
      total: 45_090,
    });
    const summary = buildTurnSummary({ durationMs: 300_000, usage }, 12);
    expect(summary).toEqual({
      durationMs: 300_000,
      firstTextMs: null,
      input: 45_000,
      output: 6_000,
      usageComplete: false,
      cacheHitPercent: 80,
      cacheHitScope: "last_request",
      reasoning: 40,
      tools: 12,
      outputTps: 20,
      speedBasis: "model",
      breakdown: null,
    });
  });

  it("uses the measured wall time for legacy Codex tool deductions only", () => {
    const legacy = { output_tokens: 14178, elapsed_ms: 39346, tool_ms: 172534, wall_ms: 211880 };
    const summary = (toolTiming: true | undefined, engine: string) =>
      buildTurnSummary({ usage: { usage_scope: "last_request",
        turn_throughput: { ...legacy, verified_tool_timing: toolTiming } } }, 54, engine);
    expect(summary(undefined, "codex")).toMatchObject({ output: 14178, speedBasis: "wall", breakdown: null });
    expect(summary(undefined, "codex")?.outputTps).toBeCloseTo(66.9, 1);
    expect(summary(true, "codex")?.outputTps).toBeCloseTo(360.3, 1);
    expect(summary(undefined, "claude")?.outputTps).toBeCloseTo(360.3, 1);
  });

  it("shows last-request cache in both live and historical Codex summaries without a throughput sample", () => {
    const liveWithoutSample = buildTurnSummary({
      durationMs: 300_000,
      usage: {
        usage_scope: "last_request",
        input_tokens: 45_000,
        cached_input_tokens: 36_000,
        output_tokens: 90,
        total_tokens: 45_090,
      },
    });
    expect(liveWithoutSample).toMatchObject({
      input: 45_000,
      output: 90,
      usageComplete: false,
      cacheHitPercent: 80,
      cacheHitScope: "last_request",
      outputTps: null,
    });

    const rawHistory = buildTurnSummary({
      durationMs: 300_000,
      usage: {
        info: {
          last_token_usage: { input_tokens: 45_000, cached_input_tokens: 36_000, output_tokens: 90, total_tokens: 45_090 },
          total_token_usage: { input_tokens: 500_000, output_tokens: 20_000, total_tokens: 520_000 },
        },
      },
    });
    expect(rawHistory).toMatchObject({
      input: 45_000,
      output: 90,
      usageComplete: false,
      cacheHitPercent: 80,
      cacheHitScope: "last_request",
      outputTps: null,
    });

    for (const bad of [
      { output_tokens: -1, elapsed_ms: 1000 },
      { output_tokens: 100, elapsed_ms: 0 },
      { output_tokens: 100, elapsed_ms: -5 },
      { output_tokens: 100, elapsed_ms: 999 },
      { output_tokens: NaN, elapsed_ms: 1000 },
      { output_tokens: 1.5, elapsed_ms: 1000 },
    ]) {
      expect(
        buildTurnSummary({
          durationMs: 300_000,
          usage: { usage_scope: "last_request", input_tokens: 1000, output_tokens: 90, turn_throughput: bad },
        })?.outputTps,
      ).toBeNull();
    }
  });

  it("does not restore efficiency from stale paired metadata on an interrupted reply", () => {
    expect(buildTurnSummary({ durationMs: 10_000, usage: {
      usage_scope: "turn", turn_status: "partial",
      input_tokens: 1000, output_tokens: 400, cache_read_input_tokens: 100,
      turn_throughput: { output_tokens: 6000, elapsed_ms: 300_000 },
    } })).toMatchObject({ input: 1100, output: 400, usageComplete: false,
      cacheHitPercent: 9.1, cacheHitScope: "reported", outputTps: null });
  });

  it("shows Claude history's request cache and leaves whole-turn throughput absent", () => {
    const message = JSON.parse(JSON.stringify({ durationMs: 300_000, usage: {
      usage_scope: "last_request", input_tokens: 1000, cache_read_input_tokens: 800, output_tokens: 90,
    } }));
    expect(parseUsage(message.usage)).toMatchObject({ input: 1000, cacheRead: 800, output: 90 });
    expect(buildTurnSummary(message)).toMatchObject({ input: 1800, output: 90,
      usageComplete: false, cacheHitPercent: 44.4, cacheHitScope: "last_request", outputTps: null });
  });

  it.each([
    ["grok", { inputTokens: 100, outputTokens: 12, cacheRead: 80, totalTokens: 113 }, 100, 80, "last_request"],
    ["omp", { inputTokens: 10, outputTokens: 12, cacheRead: 80, cacheWrite: 10, totalTokens: 112 }, 100, 80, "turn"],
    ["pi", { input: 20, output: 12, cacheRead: 80, usage_scope: "last_request" }, 100, 80, "last_request"],
    ["opencode", { input: 10, output: 12, cache: { read: 80, write: 10 } }, 100, 80, "turn"],
    ["agy", { usage_scope: "turn", input_tokens: 20, output_tokens: 12,
      cache_read_input_tokens: 80, cached_input_tokens: 80 }, 100, 80, "turn"],
    ["cursor", { usage_scope: "turn", input_tokens: 20, output_tokens: 12,
      cache_read_input_tokens: 80, context_usage_kind: "current_context", context_usage: { used_tokens: 90_000 } }, 100, 80, "turn"],
  ] as const)("normalizes %s cache with the channel's input convention", (engine, usage, input, percent, scope) => {
    expect(buildTurnSummary({ usage }, 0, engine)).toMatchObject({ input, output: 12, cacheHitPercent: percent, cacheHitScope: scope });
  });

  it.each([
    { usage_scope: "last_request", output_tokens: 12, cached_input_tokens: 80 },
    { usage_scope: "last_request", input_tokens: 50, cached_input_tokens: 80 },
    { usage_scope: "last_request", input_tokens: 100, cached_input_tokens: null, output_tokens: 12 },
    { usage_scope: "last_request", input_tokens: 100, cached_input_tokens: -1, output_tokens: 12 },
    { usage_scope: "turn", input_tokens: 100, cache_read_input_tokens: 200, cache_counts_complete: false },
    { context_usage_kind: "current_context", input_tokens: 100, cached_input_tokens: 80, turn_status: "partial" },
  ])("hides cache when the input evidence is missing, invalid or only occupancy (%o)", (usage) => {
    expect(buildTurnSummary({ usage, durationMs: 5000 })).toMatchObject({ cacheHitPercent: null, cacheHitScope: null });
  });

  it("shows confirmed zero reads with a nonempty prompt", () => {
    expect(buildTurnSummary({ usage: { usage_scope: "last_request", input_tokens: 100, cached_input_tokens: 0 } }))
      .toMatchObject({ cacheHitPercent: 0, cacheHitScope: "last_request" });
    expect(buildTurnSummary({ usage: { input_tokens: 0, cached_input_tokens: 0, output_tokens: 12 } }))
      .toMatchObject({ cacheHitPercent: null, cacheHitScope: null });
  });

  it("keeps the reported input when an inclusive cache count exceeds it", () => {
    expect(buildTurnSummary({ usage: { usage_scope: "last_request", input_tokens: 50,
      cached_input_tokens: 80, output_tokens: 12 } })).toMatchObject({ input: 50, output: 12, cacheHitPercent: null });
  });

  it.each(["agy", "cursor", "opencode", "pi", "omp"])("requires provenance for a legacy %s zero", (engine) => {
    const usage = { input_tokens: 100, output_tokens: 0, cache_read_input_tokens: 0 };
    expect(buildTurnSummary({ usage }, 0, engine)?.cacheHitPercent).toBeNull();
    expect(buildTurnSummary({ usage: { ...usage, cache_counts_complete: true } }, 0, engine)?.cacheHitPercent).toBe(0);
  });

  it("keeps unchanged legacy rollups with no source counts from claiming a confirmed cache miss", () => {
    const row = { input_tokens: 100, output_tokens: 12, cache_read_input_tokens: 0 };
    expect(buildTurnSummary({ usage: row }, 0, "omp")?.cacheHitPercent).toBeNull();
    expect(buildTurnSummary({ usage: { ...row, turn_status: "complete" } }, 0, "omp")?.cacheHitPercent).toBeNull();
    expect(buildTurnSummary({ usage: row }, 0, "claude")?.cacheHitPercent).toBe(0);
  });

  it("hides legacy Grok and OMP counters saved after the parser dropped the input and output fields", () => {
    const usage = { input_tokens: 0, output_tokens: 0, cache_read_input_tokens: 80, turn_status: "complete" };
    expect(buildTurnSummary({ usage }, 0, "grok")?.cacheHitPercent).toBeNull();
    expect(buildTurnSummary({ usage }, 0, "omp")?.cacheHitPercent).toBeNull();
  });
});
