import i18n from "@/lib/i18n";

const TIMEOUT_DETAIL = "\n\n[handoff-timeout]\n";
const BUDGET_DETAIL = "\n\n[handoff-budget]\n";
const AUTH_DETAIL = "\n\n[handoff-auth]\n";
const SOURCE_DETAIL = "\n\n[handoff-source]\n";
const QUOTA_DETAIL = "\n\n[handoff-quota]\n";
const NETWORK_DETAIL = "\n\n[handoff-network]\n";
const EMPTY_DETAIL = "\n\n[handoff-empty]\n";
const CLI_DETAIL = "\n\n[handoff-cli]\n";

export type HandoffErrorCategory =
  | "timeout"
  | "budget"
  | "auth"
  | "source"
  | "quota"
  | "network"
  | "empty"
  | "cli"
  | "generic";

export interface ParsedHandoffError {
  summary: string;
  detail: string | null;
  category: HandoffErrorCategory;
}

const MARKER_CATEGORIES: readonly [string, HandoffErrorCategory][] = [
  [TIMEOUT_DETAIL, "timeout"],
  [BUDGET_DETAIL, "budget"],
  [AUTH_DETAIL, "auth"],
  [SOURCE_DETAIL, "source"],
  [QUOTA_DETAIL, "quota"],
  [NETWORK_DETAIL, "network"],
  [EMPTY_DETAIL, "empty"],
  [CLI_DETAIL, "cli"],
];

/** Split a formatted handoff error into a concise headline plus optional collapsible technical detail. */
export function parseHandoffError(raw: string): ParsedHandoffError {
  for (const [marker, category] of MARKER_CATEGORIES) {
    const idx = raw.indexOf(marker);
    if (idx >= 0) {
      const summary = raw.slice(0, idx).trim();
      const detail = raw.slice(idx + marker.length).trim() || null;
      return { summary: summary || raw.trim(), detail, category };
    }
  }
  const trimmed = raw.trim();
  const diagIdx = trimmed.indexOf(" [stage=");
  if (diagIdx > 0) {
    return {
      summary: trimmed.slice(0, diagIdx).trim(),
      detail: trimmed,
      category: "generic",
    };
  }
  const nlIdx = trimmed.indexOf("\n");
  if (nlIdx > 0) {
    return {
      summary: trimmed.slice(0, nlIdx).trim(),
      detail: trimmed,
      category: "generic",
    };
  }
  return { summary: trimmed, detail: null, category: "generic" };
}

/** Explain native failures without inferring completion, cancellation or retrying. */
export function formatHandoffError(error: unknown): string {
  const raw = error instanceof Error ? error.message : String(error);
  if (MARKER_CATEGORIES.some(([marker]) => raw.includes(marker))) return raw;
  if (raw.includes("full handoff visible history changed during compression")) {
    return `${i18n.t("chat.handoffVisibleHistoryChanged")}${SOURCE_DETAIL}${raw}`;
  }
  if (["full handoff source changed", "full handoff source kept changing", "full handoff source identity changed"].some(code => raw.includes(code))) {
    return `${i18n.t("chat.handoffSourceCheckFailed")}${SOURCE_DETAIL}${raw}`;
  }
  const authStage = /(?:\[|;\s*)stage=(oauth_token_mismatch|oauth_account_changed)(?=;|\])/.exec(raw)?.[1];
  if (authStage) {
    const key = authStage === "oauth_token_mismatch" ? "chat.handoffAuthTokenChanged" : "chat.handoffAuthAccountChanged";
    return `${i18n.t(key)}${AUTH_DETAIL}${raw}`;
  }
  const budgetKey = ["full handoff visible history exceeds", "full handoff visible text exceeds"].some(code => raw.includes(code))
    ? "chat.handoffHistorySize"
    : raw.includes("full handoff summary budget unavailable") || raw.includes("full handoff exact anchors exceed")
    ? "chat.handoffSummaryCapacity"
    : raw.includes("full handoff intermediate summary exceeds 4000 UTF-16 units")
      ? "chat.handoffIntermediateLength"
      : ["full handoff model call budget exceeded", "full handoff intermediate summaries exceed", "full handoff merge depth exceeded", "full handoff reduction did not converge", "full handoff summary and exact anchors exceed"].some(code => raw.includes(code))
        ? "chat.handoffLengthBudget" : null;
  if (budgetKey) return `${i18n.t(budgetKey)}${BUDGET_DETAIL}${raw}`;
  if (raw.includes("handoff summary timed out")) {
    // Only trust an explicit native measurement, never the configured timeout or
    // a segment number. Ambiguous/invalid measurements omit the elapsed claim.
    const measurements = [...raw.matchAll(/(?:\[|;\s*)elapsed_ms=([^;\]\s]+)(?=;|\])/g)];
    const elapsed = measurements.length === 1 && /^\d+$/.test(measurements[0][1])
      ? Number(measurements[0][1]) : NaN;
    const wait = Number.isSafeInteger(elapsed) && elapsed > 0
      ? i18n.t("chat.handoffTimeoutWait", { seconds: Math.round(elapsed / 100) / 10 }) : "";
    return `${i18n.t("chat.handoffTimeout", { wait })}${TIMEOUT_DETAIL}${raw}`;
  }

  const lower = raw.toLowerCase();
  if (
    /http_status=429\b|stage=rate_limit\b|rate limit|quota exceeded|usage limit reached|too many requests/.test(lower)
  ) {
    return `${i18n.t("chat.handoffErrorQuota")}${QUOTA_DETAIL}${raw}`;
  }
  if (
    /http_status=(?:401|403)\b|stage=auth_failed\b|not logged in|authentication failed|invalid api key|unauthorized/.test(lower)
  ) {
    return `${i18n.t("chat.handoffErrorAuth")}${AUTH_DETAIL}${raw}`;
  }
  if (
    /stage=transport_error\b|econnrefused|econnreset|etimedout|connection refused|connection reset|dns error|network error|tls handshake|broken pipe/.test(lower)
  ) {
    return `${i18n.t("chat.handoffErrorNetwork")}${NETWORK_DETAIL}${raw}`;
  }
  if (
    /no visible messages|empty handoff history|session history is empty|no conversation messages/.test(lower)
  ) {
    return `${i18n.t("chat.handoffErrorEmpty")}${EMPTY_DETAIL}${raw}`;
  }
  if (
    /stage=cli_exit_nonzero\b|stage=claude_proxy_lost\b|failed to spawn|process exited with status/.test(lower)
  ) {
    return `${i18n.t("chat.handoffErrorCliExit")}${CLI_DETAIL}${raw}`;
  }
  return raw;
}
