import type { ClaudeQuotaSnapshot } from "@/lib/ipc";

export const CLAUDE_QUOTA_STALE_AGE = 120;
export const CLAUDE_QUOTA_MAX_AGE = 3600;

export function isClaudeNativeProvider(providerId?: string): boolean {
  return !providerId || providerId === "__local_settings_json__" || providerId === "__local_config_toml__";
}

/** Native quota percentages are already in 0–100 units. Never synthesize a zero. */
export function validClaudeQuotaSnapshot(snapshot: ClaudeQuotaSnapshot, now = Date.now() / 1000): ClaudeQuotaSnapshot {
  const collectedAt = snapshot.collectedAt;
  const validTime = collectedAt !== undefined && Number.isFinite(collectedAt) && collectedAt > 0 && collectedAt <= now;
  if (validTime && now - collectedAt >= CLAUDE_QUOTA_MAX_AGE) {
    return { ...snapshot, status: "unavailable", windows: {}, errorCode: snapshot.errorCode ?? "quota_expired" };
  }
  if (snapshot.status === "unavailable" || !validTime) {
    return { ...snapshot, status: "unavailable", windows: {}, errorCode: snapshot.errorCode ?? "quota_not_available" };
  }
  const windows: ClaudeQuotaSnapshot["windows"] = {};
  for (const name of ["fiveHour", "sevenDay"] as const) {
    const window = snapshot.windows[name];
    if (!window || !Number.isFinite(window.usedPercentage) || window.usedPercentage < 0 || window.usedPercentage > 100) continue;
    if (window.resetsAt !== undefined && (!Number.isFinite(window.resetsAt) || window.resetsAt <= now || !Number.isFinite(new Date(window.resetsAt * 1000).getTime()))) continue;
    windows[name] = window;
  }
  if (!Object.keys(windows).length) return { ...snapshot, status: "unavailable", windows, errorCode: snapshot.errorCode ?? "quota_not_available" };
  return { ...snapshot, windows, status: snapshot.status === "stale" || now - collectedAt >= CLAUDE_QUOTA_STALE_AGE ? "stale" : "ready" };
}

export function quotaResetCountdown(resetsAt: number, now = Date.now() / 1000): { hours: number; minutes: number } {
  const totalMinutes = Math.max(0, Math.ceil((resetsAt - now) / 60));
  return { hours: Math.floor(totalMinutes / 60), minutes: totalMinutes % 60 };
}
