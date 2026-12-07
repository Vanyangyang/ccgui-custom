import type { ClaudeQuotaSnapshot } from "@/lib/ipc";
import { validSubscriptionQuotaSnapshot } from "./subscription-quota";
import { isNativeSubscriptionProvider } from "./subscription-quota";

export const isClaudeProfile = (id?: string | null): boolean => Boolean(id?.startsWith("__claude_profile__"));
export const isClaudeNativeProvider = (id?: string): boolean => isNativeSubscriptionProvider(id) || isClaudeProfile(id);

export {
  QUOTA_STALE_AGE as CLAUDE_QUOTA_STALE_AGE,
  compactQuotaReset,
  quotaResetCountdown,
} from "./subscription-quota";
export const validClaudeQuotaSnapshot = (snapshot: ClaudeQuotaSnapshot, now?: number) =>
  validSubscriptionQuotaSnapshot(snapshot, now);
