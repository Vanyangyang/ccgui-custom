import type { ClaudeQuotaSnapshot } from "@/lib/ipc";
import type { UsageLimit } from "@/components/application/agent-limits/agent-limits-card";

export function isClaudeNativeProvider(providerId?: string): boolean {
  return !providerId || providerId === "__local_settings_json__" || providerId === "__local_config_toml__";
}

/** The same percent and Unix-reset semantics used by Claude Code's status UI. */
export function claudeQuotaLimits(
  snapshot: ClaudeQuotaSnapshot | undefined,
  labels: { fiveHour: string; sevenDay: string; resetUnknown: string; resetAt: (date: Date) => string },
  now = Date.now() / 1000,
): UsageLimit[] {
  if (!snapshot) return [];
  return (["fiveHour", "sevenDay"] as const).flatMap((name) => {
    const w = snapshot.windows[name];
    if (!w || !Number.isFinite(w.usedPercentage) || w.usedPercentage < 0) return [];
    if (w.resetsAt !== undefined && (!Number.isFinite(w.resetsAt) || w.resetsAt <= now)) return [];
    return [{
      label: labels[name],
      used: w.usedPercentage / 100,
      resets: w.resetsAt === undefined ? labels.resetUnknown : labels.resetAt(new Date(w.resetsAt * 1000)),
    }];
  });
}
