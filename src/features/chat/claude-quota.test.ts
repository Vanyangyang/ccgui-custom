import { describe, expect, it } from "vitest";
import { claudeQuotaLimits, isClaudeNativeProvider } from "./claude-quota";

const labels = { fiveHour: "5h", sevenDay: "7d", resetUnknown: "unknown", resetAt: (date: Date) => date.toISOString() };

describe("Claude account quota display", () => {
  it("uses percent units and retains a real zero separately from missing data", () => {
    const limits = claudeQuotaLimits({ status: "ready", windows: { fiveHour: { usedPercentage: 0 }, sevenDay: { usedPercentage: 80, resetsAt: 2_000_000_000 } } }, labels, 1_900_000_000);
    expect(limits).toEqual([{ label: "5h", used: 0, resets: "unknown" }, { label: "7d", used: 0.8, resets: new Date(2_000_000_000 * 1000).toISOString() }]);
    expect(claudeQuotaLimits({ status: "unavailable", windows: {} }, labels)).toEqual([]);
  });
  it("drops expired or malformed windows without inventing percentages", () => {
    expect(claudeQuotaLimits({ status: "stale", windows: { fiveHour: { usedPercentage: 80, resetsAt: 100 }, sevenDay: { usedPercentage: NaN } } }, labels, 101)).toEqual([]);
    expect(claudeQuotaLimits(undefined, labels)).toEqual([]);
  });
  it("keeps 0.8 percent as 0.008 of a display bar", () => {
    expect(claudeQuotaLimits({ status: "ready", windows: { fiveHour: { usedPercentage: 0.8 } } }, labels)[0]?.used).toBe(0.008);
  });
  it("recognizes native aliases while excluding custom API channels", () => {
    expect(isClaudeNativeProvider()).toBe(true);
    expect(isClaudeNativeProvider("__local_settings_json__")).toBe(true);
    expect(isClaudeNativeProvider("__local_config_toml__")).toBe(true);
    expect(isClaudeNativeProvider("custom-provider")).toBe(false);
  });
});
