import { create } from "zustand";
import { leaderWorkspacePathKey } from "@/features/leader/workspace-path";
import type { HostChatSession } from "@ccgui/plugin-sdk";
import type { PromptCacheWindow, SessionMeta } from "@/lib/ipc";
import type { ChatStore } from "./store/types";
import { sessionKey } from "./store/persistence";
import { runsModel } from "./store/live-follow-up";
import { resolveSessionModel, type SessionState } from "./store/stream";
import { resolveContextMaxInfo } from "./context-window-memory";
import { hasReadableUsage, parseUsage, selectCursorContext } from "./usage";
import { readAgyReferenceWindow, selectAgyContext } from "./components/agy-context";
import { getSessionCacheHeat, promptCacheForEngine, usesUnlimitedPromptCache, type CacheHeat } from "./prompt-cache";
import { estimatePendingRequestCost } from "./pending-request-cost";

export interface CrossSessionCostReview {
  /** Time this local snapshot was read, not the upstream usage event time. */
  capturedAt: number;
  cacheHeat: CacheHeat;
  cache?: PromptCacheWindow;
  /** No cache-age guard for this target; model-change approval is independent. */
  cacheExpiryDisabled?: boolean;
  targetStatus: HostChatSession["status"];
  model?: string;
  context: {
    used?: number;
    max?: number;
    kind: "current_context" | "last_request" | "unknown";
    capacityKnown: boolean;
    reference: boolean;
    modelMismatch: boolean;
    usageModel?: string;
  };
}

function finiteTokens(value: number | undefined) {
  return value !== undefined && Number.isFinite(value) && value >= 0 ? value : undefined;
}

/** Match native session ownership; only Windows separator spelling is an alias. */
export function sameSessionCostWorkspace(a: string, b: string): boolean {
  return leaderWorkspacePathKey(a) === leaderWorkspacePathKey(b);
}

/** Saved-session store keys omit workspace. A conflicting visible tab makes
 * its cached usage ambiguous even if the metadata catalog has only one row. */
export function hasConflictingSessionCostTab(
  target: { engine: string; sessionId: string; workspacePath: string },
  tabs: ReadonlyArray<{ engine: string; sessionId: string | null; workspacePath: string }>,
): boolean {
  return tabs.some(tab => tab.engine === target.engine && tab.sessionId === target.sessionId &&
    !sameSessionCostWorkspace(tab.workspacePath, target.workspacePath));
}

/** Read existing per-request/context telemetry; never infer tokens from file size
 * or session billing totals, and never launch a model to fill missing values. */
export function crossSessionCostReview(
  meta: SessionMeta,
  state: ChatStore,
  targetStatus: HostChatSession["status"],
  now = Date.now(),
  modelOverride?: string | null,
): CrossSessionCostReview {
  const session = state.bySession[sessionKey(meta.engine, meta.sessionId, meta.workspacePath)];
  const tab = state.openTabs.find((t) => t.engine === meta.engine && t.sessionId === meta.sessionId && sameSessionCostWorkspace(t.workspacePath, meta.workspacePath));
  const model = modelOverride !== undefined ? modelOverride ?? undefined :
    resolveSessionModel(tab ?? { engine: meta.engine }, session, meta.model ?? state.models?.[meta.engine]);
  const usage = session?.usage;
  // Match latestMessageUsage's source selection: a trailing empty/error report
  // must not relabel an older model's still-displayed occupancy.
  const usageMessage = session?.messages.findLast((m) => hasReadableUsage(m.usage)) ??
    session?.messages.findLast((m) => m.usage != null);
  const usageModel = usageMessage?.model ?? undefined;
  const sameLaunchedModel = !!session?.liveLaunch && !!model && !!usageModel &&
    runsModel(session.liveLaunch, model) && runsModel(session.liveLaunch, usageModel);
  const modelMismatch = !!model && !!usageModel && model !== usageModel && !sameLaunchedModel;
  const unattributedTaskUsage = modelOverride !== undefined && (!model || !usageModel);
  const window = resolveContextMaxInfo({ engine: meta.engine, model, usage: modelMismatch || unattributedTaskUsage ? null : usage });
  const context: CrossSessionCostReview["context"] = {
    max: window.known ? window.max : undefined,
    capacityKnown: window.known,
    kind: "unknown", reference: false, modelMismatch, usageModel,
  };
  if (meta.engine === "agy") {
    const selection = selectAgyContext(usage, readAgyReferenceWindow(), window.known ? window.max : undefined);
    context.used = finiteTokens(selection.total);
    context.reference = selection.noteKey === "chat.agyReferenceWindowNote";
    if (!modelMismatch && !unattributedTaskUsage) {
      context.max = selection.max;
      context.capacityKnown = selection.capacityKnown;
    }
    // A last-prompt sample is still not measured current occupancy, even when
    // a user reference window permits the normal gauge to show a percentage.
    const current = usage && typeof usage === "object" && "context_usage_kind" in usage &&
      usage.context_usage_kind === "current_context";
    context.kind = context.used === undefined ? "unknown" : current && !modelMismatch ? "current_context" : "last_request";
  } else if (meta.engine === "cursor") {
    const selection = selectCursorContext(usage, window.known ? window.max : undefined);
    context.used = finiteTokens(selection.used);
    if (!modelMismatch && !unattributedTaskUsage && selection.capacityKnown) {
      context.max = selection.max;
      context.capacityKnown = true;
    }
    context.kind = context.used === undefined ? "unknown" : modelMismatch ? "last_request" : "current_context";
  } else {
    context.used = finiteTokens(parseUsage(usage)?.total);
    context.kind = context.used === undefined ? "unknown" : modelMismatch ? "last_request" : "current_context";
  }
  // A native held task has a fixed intended model. Without an identified usage
  // model, its sample cannot establish current occupancy for that model.
  if (unattributedTaskUsage) {
    context.kind = context.used === undefined ? "unknown" : "last_request";
  }
  const cache = promptCacheForEngine(meta.engine, meta.promptCache) ?? undefined;
  return { capturedAt: now, cacheHeat: getSessionCacheHeat(cache, now), cache,
    cacheExpiryDisabled: usesUnlimitedPromptCache(meta.engine, model), targetStatus, model, context };
}

// Fixed allowance for starting a request, not a measured engine startup time.
const CACHE_START_MARGIN_MS = 10_000;

/** Small current contexts bypass cache review; otherwise hot cache needs more
 * than ten seconds left. Historical or mismatched samples cannot grant a bypass. */
export function requiresCrossSessionCostApproval(review: CrossSessionCostReview): boolean {
  if (review.cacheExpiryDisabled) return review.context.modelMismatch;
  const used = finiteTokens(review.context.used);
  if (!review.context.modelMismatch && review.context.kind === "current_context" &&
    used !== undefined && used < MIN_SESSION_SEND_COST_APPROVAL_TOKENS) return false;
  if (review.cacheHeat !== "hot" || review.context.modelMismatch || !review.cache) return true;
  // Use the earliest possible expiration, including reference windows. The
  // sidebar's rounded percentage is only a visual warning, not a send gate.
  const remainingMs = review.cache.startedAt + review.cache.ttlSeconds * 1000 - review.capturedAt;
  return !Number.isFinite(remainingMs) || remainingMs <= CACHE_START_MARGIN_MS;
}

export const MIN_SESSION_SEND_COST_APPROVAL_TOKENS = 50_000;
export const LARGE_UNKNOWN_CACHE_CONTEXT_TOKENS = MIN_SESSION_SEND_COST_APPROVAL_TOKENS;
export const LARGE_UNKNOWN_CACHE_IDLE_MS = 60 * 60 * 1000;

/** Daily composer send cost guard: only intercepts when measured context is at
 * least 50k tokens (< 50k passes through directly) and the recorded cache is
 * already cold, the model changed, or a non-Cursor session has been idle >= 1h
 * with unknown cache status. Expiring-soon (last 10%) is NOT intercepted. */
export function requiresSessionSendCostApproval(
  review: CrossSessionCostReview,
  meta?: SessionMeta,
  _session?: Pick<SessionState, "messages">,
  now = Date.now(),
): boolean {
  if ((review.context.used ?? 0) < MIN_SESSION_SEND_COST_APPROVAL_TOKENS) return false;
  if (review.context.modelMismatch) return true;
  if (review.cacheExpiryDisabled) return false;
  if (review.cacheHeat === "cold") return true;
  if (
    review.cacheHeat === "unknown" &&
    meta &&
    meta.engine !== "cursor" &&
    typeof meta.updatedAt === "number" &&
    Number.isFinite(meta.updatedAt) &&
    now - meta.updatedAt >= LARGE_UNKNOWN_CACHE_IDLE_MS
  ) {
    return true;
  }
  return false;
}

/** Queue auto-drain cost guard: pauses automatic queue drain only if measured
 * context is >= 50k tokens and the session's cache window is already cold. */
export function requiresQueueDrainCostApproval(review: CrossSessionCostReview): boolean {
  return !review.cacheExpiryDisabled && (review.context.used ?? 0) >= MIN_SESSION_SEND_COST_APPROVAL_TOKENS &&
    review.cacheHeat === "cold";
}

export interface PendingSessionSendCostGuard {
  sessionKey: string;
  engine: string;
  sessionId: string;
  workspacePath: string;
  prompt: string;
  images: string[];
  computerUse?: boolean;
  mode: "send" | "queue_drain";
  queuedItemId?: string;
  review: CrossSessionCostReview;
  onApproveSend?: () => void;
}

interface ApprovedCostSignature {
  engine: string;
  model: string | null;
  cacheStartedAt: number | null;
  evidence: string;
}

/** Ignore read time, but never carry approval across changed usage or prices. */
export function sessionCostEvidence(review: CrossSessionCostReview, engine: string) {
  const estimate = estimatePendingRequestCost({ engine, model: review.model ?? "", prompt: "", context: review.context });
  return { model: review.model, cache: review.cache, cacheHeat: review.cacheHeat,
    cacheExpiryDisabled: review.cacheExpiryDisabled === true, context: review.context,
    pricing: estimate.pricing, priceUnavailableReason: estimate.unavailableReason };
}

interface SessionSendCostGuardState {
  bySessionKey: Record<string, PendingSessionSendCostGuard>;
  approvedByKey: Record<string, ApprovedCostSignature>;
  hold: (entry: PendingSessionSendCostGuard) => void;
  isApproved: (sessionKey: string, review: CrossSessionCostReview) => boolean;
  markApproved: (sessionKey: string, review: CrossSessionCostReview) => void;
  dismiss: (sessionKey: string) => void;
  reset: () => void;
}

export const useSessionSendCostGuardStore = create<SessionSendCostGuardState>((set, get) => ({
  bySessionKey: {},
  approvedByKey: {},
  hold: (entry) =>
    set((state) => ({
      bySessionKey: { ...state.bySessionKey, [entry.sessionKey]: entry },
    })),
  isApproved: (key, review) => {
    const approved = get().approvedByKey[key];
    if (!approved) return false;
    return approved.evidence === JSON.stringify(sessionCostEvidence(review, approved.engine));
  },
  markApproved: (key, review) =>
    set((state) => {
      const nextPending = { ...state.bySessionKey };
      delete nextPending[key];
      return {
        bySessionKey: nextPending,
        approvedByKey: {
          ...state.approvedByKey,
          [key]: {
            engine: state.bySessionKey[key]?.engine ?? key.split("/", 1)[0],
            model: review.model ?? null,
            cacheStartedAt: review.cache?.startedAt ?? null,
            evidence: JSON.stringify(sessionCostEvidence(review, state.bySessionKey[key]?.engine ?? key.split("/", 1)[0])),
          },
        },
      };
    }),
  dismiss: (key) =>
    set((state) => {
      if (!(key in state.bySessionKey)) return state;
      const next = { ...state.bySessionKey };
      delete next[key];
      return { bySessionKey: next };
    }),
  reset: () => set({ bySessionKey: {}, approvedByKey: {} }),
}));
