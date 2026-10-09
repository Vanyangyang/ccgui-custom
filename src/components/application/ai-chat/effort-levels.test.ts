import { describe, expect, it } from "vitest";
import { EFFORT_LEVELS, getDefaultEffort, getEffortLevels, normalizeEffortLevel } from "./effort-levels";

describe("engine effort levels", () => {
  it("defaults Claude to xhigh and keeps other engines at medium", () => {
    expect(getDefaultEffort("claude")).toBe("xhigh");
    expect(getDefaultEffort("codex")).toBe("medium");
    expect(getDefaultEffort("pi")).toBe("medium");
  });
  it("uses five Claude stops and preserves the six-stop catalog for other engines", () => {
    expect(getEffortLevels("claude")).toEqual(["low", "medium", "high", "xhigh", "max"]);
    for (const engine of ["codex", "omp", "pi", "agy", "qoder", "qoder-cn", "grok", "opencode", "kimi", "dsh", "custom"]) {
      expect(getEffortLevels(engine)).toBe(EFFORT_LEVELS);
    }
    expect(EFFORT_LEVELS).toEqual(["low", "medium", "high", "xhigh", "max", "ultra"]);
  });

  it("normalizes only the legacy Claude ultra selection", () => {
    expect(normalizeEffortLevel("claude", "ultra")).toBe("max");
    for (const value of ["low", "medium", "high", "xhigh", "max", "custom", "", null, undefined]) {
      expect(normalizeEffortLevel("claude", value)).toBe(value);
    }
    expect(normalizeEffortLevel("codex", "ultra")).toBe("ultra");
    expect(normalizeEffortLevel("omp", "ultra")).toBe("ultra");
  });
});
