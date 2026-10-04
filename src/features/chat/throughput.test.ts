import { describe, expect, it } from "vitest";
import { averageTps, beginThroughput, generationTps, mergeThroughput, parseThroughput, settleThroughput, updateThroughput, type ThroughputSample } from "./throughput";

const sample: ThroughputSample = { version: 1, source: "claude", status: "complete", outputTokens: 100, elapsedMs: 10_000,
  generation: { outputTokens: 100, elapsedMs: 2000 }, generationReason: null };

describe("host throughput measurements", () => {
  it("keeps the whole-turn average separate from first-to-last output generation", () => {
    expect(averageTps(sample)).toBe(10);
    expect(generationTps(sample)).toBe(49.5);
    expect(averageTps({ ...sample, outputTokens: 0 })).toBe(0);
  });
  it.each([NaN, Infinity, -1, 1.5, Number.MAX_SAFE_INTEGER + 1])("hides malformed token count %s", bad => {
    expect(averageTps({ ...sample, outputTokens: bad })).toBeNull();
    expect(generationTps({ ...sample, generation: { outputTokens: bad, elapsedMs: 1 } })).toBeNull();
    expect(parseThroughput({ ...sample, outputTokens: bad })?.outputTokens).toBeNull();
  });
  it.each([NaN, Infinity, 0, -1, Number.MIN_VALUE])("hides unusable timing %s", bad => {
    expect(averageTps({ ...sample, elapsedMs: bad })).toBeNull();
    expect(generationTps({ ...sample, generation: { outputTokens: 100, elapsedMs: bad } })).toBeNull();
  });
  it("does not present complete rates for partial, missing or one-token generation samples", () => {
    expect(averageTps({ ...sample, status: "partial" })).toBeNull();
    expect(generationTps({ ...sample, status: "partial" })).toBeNull();
    expect(averageTps(null)).toBeNull();
    expect(averageTps({ ...sample, outputTokens: null })).toBeNull();
    expect(generationTps({ ...sample, generation: { outputTokens: 1, elapsedMs: 1 } })).toBeNull();
    expect(parseThroughput({ ...sample, generation: { outputTokens: 1, elapsedMs: 1 } })?.generation).toBeNull();
    expect(generationTps({ ...sample, generationReason: "reasoning" })).toBeNull();
    expect(parseThroughput({ ...sample, generationReason: "tools" })?.generation).toBeNull();
  });
  it("rejects other contracts rather than treating old usage/genMs as throughput", () => {
    for (const bad of [null, {}, { output_tokens: 100, genMs: 2000 }, { ...sample, version: 2 },
      { ...sample, source: "pi" }, { ...sample, status: "success" }, { ...sample, generationReason: "made_up" }]) {
      expect(parseThroughput(bad)).toBeNull();
    }
  });
  it("rejects stale and wrong-run updates and seals a terminal sequence floor", () => {
    const current = updateThroughput(beginThroughput("run", 2), "run", 3, sample);
    expect(updateThroughput(current, "old", 4, sample)).toBe(current);
    expect(updateThroughput(current, "run", 3, sample)).toBe(current);
    const ended = settleThroughput(current, "run", false, 4)!;
    expect(ended.seq).toBe(4);
    expect(updateThroughput(ended, "run", 5, sample)).toBe(ended);
    expect(settleThroughput(current, "old", true)).toBe(current);
    expect(settleThroughput(current, "run", true, 1)).toBe(current);
  });
  it("merges the newer native sample only into its sender's own run", () => {
    const sender = beginThroughput("run", 1);
    const native = updateThroughput(beginThroughput("run"), "run", 2, sample);
    expect(mergeThroughput(sender, native)).toEqual(native);
    expect(mergeThroughput(sender, { ...native, runId: "old" })).toBe(sender);
    const stopped = settleThroughput(sender, "run", true)!;
    expect(mergeThroughput(stopped, native)).toBe(stopped);
  });
});
