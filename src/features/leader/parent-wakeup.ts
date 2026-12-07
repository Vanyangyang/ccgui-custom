import { invoke, isWeb } from "@/lib/transport";
import { newId } from "@/lib/id";
import i18n from "@/lib/i18n";
import { runtimeCheckpoint } from "@/lib/runtime-checkpoint";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { useSessionSendCostGuardStore } from "@/features/chat/cross-session-cost";
import { useCrossSessionActivityStore } from "@/features/chat/cross-session";
import { desktopTaskFacade, TaskPreSpawnError, type HostTaskFacade, type TaskSessionRef } from "@/features/plugins/runtime/task-facade";
import { sameLeaderWorkspace } from "./workspace-path";
import { useLeaderStore } from "./store";

import { isDirectChild, type LeaderBranch } from "./types";

export type ParentWakeupReason = "completed" | "failed" | "stopped" | "waiting_question";

/** Native-owned wakeup identity. No child report is copied into this queue. */
export interface ParentWakeup {
  id: string;
  branchId: string;
  parent: TaskSessionRef;
  requestId: string;
  childRunId: string;
  state: "pending" | "starting" | "delivered" | "consumed" | "unknown" | "cancelled";
  runId?: string | null;
  reason?: ParentWakeupReason;
  questionRequestId?: string | null;
  createdAt?: number;
}
type Outcome = "delivered" | "retry" | "unknown" | "cancelled";
export interface ManagedWakeupDeliveryResult {
  status: "delivered" | "busy" | "declined" | "not_managed" | "partial";
  claimedIds?: string[];
  staleIds?: string[];
}
type WakeHost = Pick<HostTaskFacade, "ready" | "known" | "inspect" | "idleForContinuation" | "openBackground" | "continueMessage" | "wasInterrupted">;
interface Dependencies {
  host(): Promise<WakeHost>;
  list(): Promise<ParentWakeup[]>;
  claim(id: string, runId: string, prompt: string): Promise<boolean>;
  claimBatch?(ids: string[], runId: string, prompt: string): Promise<string[]>;
  resolve(id: string, runId: string, outcome: Outcome): Promise<boolean>;
  resolveBatch?(ids: string[], runId: string, outcome: Outcome): Promise<string[]>;
  isManagedIntermediate?(parent: TaskSessionRef): boolean;
  deliverManaged?(ids: string[], runId: string, prompt: string): Promise<ManagedWakeupDeliveryResult>;
  blocked(parent: TaskSessionRef): "stopped" | "held" | false;
  target?(parent: TaskSessionRef): TaskSessionRef;
  paused(): boolean;
  runId(): string;
  prompt(notice: ParentWakeup): string;
  promptBatch?(notices: ParentWakeup[]): string;
  hasActiveSiblings?(parent: TaskSessionRef): boolean;
  cohortDebounceMs?: number;
  now?: () => number;
  error(): void;
}

const DEFAULT_COHORT_DEBOUNCE_MS = 1500;

export function wakeupReason(notice: ParentWakeup): ParentWakeupReason {
  return notice.reason ?? "completed";
}

export function formatParentWakeupPrompt(notices: ParentWakeup[]): string {
  if (notices.length === 1) {
    const notice = notices[0];
    const reason = wakeupReason(notice);
    if (reason === "completed") {
      return i18n.t("leader.parentWakeupMessage", { branchId: notice.branchId, requestId: notice.requestId });
    }
    if (reason === "failed") {
      return i18n.t("leader.parentWakeupFailedNotice", { branchId: notice.branchId, requestId: notice.requestId });
    }
    if (reason === "stopped") {
      return i18n.t("leader.parentWakeupStoppedNotice", { branchId: notice.branchId, requestId: notice.requestId });
    }
    return i18n.t("leader.parentWakeupQuestionNotice", {
      branchId: notice.branchId,
      requestId: notice.requestId,
      questionRequestId: notice.questionRequestId ?? "",
    });
  }
  const branchIds = [...new Set(notices.map(n => n.branchId))];
  const lines = notices.map(notice => {
    const reason = wakeupReason(notice);
    const extra = notice.questionRequestId ? `, question_request_id=${notice.questionRequestId}` : "";
    return `- branch_id=${notice.branchId} (request_id=${notice.requestId}, state=${reason}${extra})`;
  }).join("\n");
  const hasAbnormal = notices.some(n => {
    const r = wakeupReason(n);
    return r === "failed" || r === "stopped";
  });
  const guardrail = hasAbnormal ? `\n${i18n.t("leader.parentWakeupNoRedispatchGuard")}` : "";
  return i18n.t("leader.parentWakeupBatchMessage", {
    count: notices.length,
    items: lines,
    branchIds: JSON.stringify(branchIds),
    guardrail,
  });
}

class AlreadyConsumed extends TaskPreSpawnError {}

/** The native outbox is durable; this owner only schedules exact, idle timelines.
 * A lost native ACK leaves a starting/unknown receipt, never another send. */
export function createParentWakeupRuntime(deps: Dependencies) {
  const now = deps.now ?? Date.now;
  const debounceMs = deps.cohortDebounceMs ?? DEFAULT_COHORT_DEBOUNCE_MS;
  let disposed = false;
  let pending = new Map<string, ParentWakeup>();
  const firstObservedAt = new Map<string, number>();
  const deferred = new Set<string>();
  const managedBusy = new Set<string>();
  const activeStarts = new Set<string>();
  const reportedUnknown = new Set<string>();
  const debounceTimers = new Map<string, ReturnType<typeof setTimeout>>();
  let draining: Promise<void> | undefined;
  let refreshing: Promise<void> | undefined;
  let refreshAgain = false;
  let wakeAgain = false;
  let starts = 0;
  const clearDebounce = (parentKey?: string) => {
    if (parentKey !== undefined) {
      const timer = debounceTimers.get(parentKey);
      if (timer !== undefined) { clearTimeout(timer); debounceTimers.delete(parentKey); }
      return;
    }
    for (const timer of debounceTimers.values()) clearTimeout(timer);
    debounceTimers.clear();
  };
  const allowed = (parent: TaskSessionRef) => {
    if (disposed || deps.paused() || deps.blocked(parent)) throw new TaskPreSpawnError("Parent continuation is held");
  };
  const idle = (host: WakeHost, parent: TaskSessionRef) => host.idleForContinuation?.(parent) ?? host.inspect(parent) === "idle";

  const claimMany = async (ids: string[], runId: string, prompt: string): Promise<string[]> => {
    if (ids.length === 1) return (await deps.claim(ids[0], runId, prompt)) ? [ids[0]] : [];
    if (deps.claimBatch) return deps.claimBatch(ids, runId, prompt);
    const claimed: string[] = [];
    for (const id of ids) if (await deps.claim(id, runId, prompt)) claimed.push(id);
    return claimed;
  };
  const resolveMany = async (ids: string[], runId: string, outcome: Outcome): Promise<string[]> => {
    if (!ids.length) return [];
    if (ids.length === 1) return (await deps.resolve(ids[0], runId, outcome)) ? [ids[0]] : [];
    if (deps.resolveBatch) return deps.resolveBatch(ids, runId, outcome);
    const resolved: string[] = [];
    for (const id of ids) if (await deps.resolve(id, runId, outcome)) resolved.push(id);
    return resolved;
  };

  async function deliverGroup(host: WakeHost, group: ParentWakeup[], parent: TaskSessionRef) {
    let claimedRun: string | undefined;
    let claimedIds: string[] = [];
    let declined = false;
    let partialRequeue = false;
    let staleIds: string[] = [];
    const runId = deps.runId();
    const ids = group.map(n => n.id);
    starts++;
    for (const id of ids) activeStarts.add(id);
    const text = group.length === 1 && !deps.promptBatch
      ? deps.prompt(group[0])
      : deps.promptBatch ? deps.promptBatch(group) : formatParentWakeupPrompt(group);
    try {
      const beforeNative = async () => {
        allowed(parent);
        if (!host.known(parent) || host.inspect(parent) === null || host.inspect(parent) === "awaiting_permission") {
          throw new TaskPreSpawnError("Parent is awaiting permission or unavailable");
        }
      };
      const ack = await host.continueMessage!(parent, text, [], runId,
        async (delivery, actualRunId) => {
          allowed(parent);
          if (delivery === "steer" || !idle(host, parent)) throw new TaskPreSpawnError("Parent is busy");
          claimedRun = actualRunId;
          // A persistent CLI reuses its native run id. The distinct delivery
          // reservation also fences a replacement StrictMode/runtime owner.
          claimedIds = await claimMany(ids, runId, text);
          if (!claimedIds.length) {
            declined = true;
            throw new AlreadyConsumed("Completion is no longer pending");
          }
          if (claimedIds.length < ids.length) {
            const claimedSet = new Set(claimedIds);
            staleIds = ids.filter((id) => !claimedSet.has(id));
            partialRequeue = true;
            throw new TaskPreSpawnError("Batch changed before delivery");
          }
          // Stop, approval, disposal and handoff can intervene during the claim.
          allowed(parent);
          if (!idle(host, parent)) throw new TaskPreSpawnError("Parent changed before delivery");
        }, undefined, beforeNative, beforeNative);
      if (!claimedRun || ack.runId !== claimedRun) throw new Error("Parent continuation ACK did not match its claim");
      const resolved = await resolveMany(claimedIds, runId, "delivered");
      if (resolved.length !== claimedIds.length) throw new Error("Parent continuation receipt changed");
      for (const id of ids) { pending.delete(id); firstObservedAt.delete(id); }
    } catch (error) {
      if (partialRequeue) {
        for (const id of staleIds) { pending.delete(id); firstObservedAt.delete(id); deferred.delete(id); }
        const stopped = deps.blocked(parent) === "stopped" || host.wasInterrupted(parent);
        if (claimedRun && claimedIds.length) await resolveMany(claimedIds, runId, stopped ? "cancelled" : "retry");
        if (stopped) {
          for (const id of claimedIds) { pending.delete(id); firstObservedAt.delete(id); }
        } else {
          wakeAgain = true;
        }
        return;
      }
      if (declined) { for (const id of ids) { pending.delete(id); firstObservedAt.delete(id); } return; }
      if (error instanceof TaskPreSpawnError) {
        const stopped = deps.blocked(parent) === "stopped" || host.wasInterrupted(parent);
        for (const id of ids) deferred.add(id);
        if (claimedRun && claimedIds.length) await resolveMany(claimedIds, runId, stopped ? "cancelled" : "retry");
        if (stopped) for (const id of ids) { pending.delete(id); firstObservedAt.delete(id); }
        // Native changes caused by the retry must not create a busy retry loop.
        return;
      }
      for (const id of ids) { pending.delete(id); firstObservedAt.delete(id); deferred.add(id); }
      // The beforeDelivery fence precedes every native turn/live delivery.
      if (claimedRun && claimedIds.length) await resolveMany(claimedIds, runId, "unknown");
      deps.error();
    } finally { starts--; for (const id of ids) activeStarts.delete(id); }
  }

  async function deliverManagedGroup(group: ParentWakeup[], parent: TaskSessionRef) {
    const runId = deps.runId();
    const ids = group.map(n => n.id);
    starts++;
    for (const id of ids) activeStarts.add(id);
    const text = group.length === 1 && !deps.promptBatch
      ? deps.prompt(group[0])
      : deps.promptBatch ? deps.promptBatch(group) : formatParentWakeupPrompt(group);
    try {
      allowed(parent);
      const result = await deps.deliverManaged!(ids, runId, text);
      if (result.status === "delivered" || result.status === "declined") {
        for (const id of ids) { pending.delete(id); firstObservedAt.delete(id); managedBusy.delete(id); }
        return;
      }
      if (result.status === "partial") {
        for (const id of result.staleIds ?? []) { pending.delete(id); firstObservedAt.delete(id); deferred.delete(id); managedBusy.delete(id); }
        wakeAgain = true;
        return;
      }
      if (result.status === "busy" || result.status === "not_managed") {
        for (const id of ids) managedBusy.add(id);
        return;
      }
    } catch (error) {
      if (error instanceof TaskPreSpawnError) {
        for (const id of ids) deferred.add(id);
        return;
      }
      for (const id of ids) { pending.delete(id); firstObservedAt.delete(id); deferred.add(id); managedBusy.delete(id); }
      deps.error();
    } finally { starts--; for (const id of ids) activeStarts.delete(id); }
  }

  function drain(): Promise<void> {
    if (disposed || deps.paused() || !pending.size) return Promise.resolve();
    if (draining) { wakeAgain = true; return draining; }
    draining = (async () => {
      const host = await deps.host();
      await host.ready();
      do {
        wakeAgain = false;
        const grouped = new Map<string, { parent: TaskSessionRef; notices: ParentWakeup[] }>();
        for (const notice of [...pending.values()]) {
          const parent = deps.target?.(notice.parent) ?? notice.parent;
          const parentKey = JSON.stringify(parent);
          let bucket = grouped.get(parentKey);
          if (!bucket) { bucket = { parent, notices: [] }; grouped.set(parentKey, bucket); }
          bucket.notices.push(notice);
        }
        for (const [parentKey, { parent, notices }] of grouped) {
          if (disposed || deps.paused()) break;
          const blocked = deps.blocked(parent);
          if (blocked === "stopped" || host.wasInterrupted(parent)) {
            clearDebounce(parentKey);
            await resolveMany(notices.map(n => n.id), deps.runId(), "cancelled");
            for (const n of notices) { pending.delete(n.id); firstObservedAt.delete(n.id); }
            continue;
          }
          const readyNotices = notices.filter(n => !deferred.has(n.id) && !managedBusy.has(n.id));
          if (!readyNotices.length) continue;
          if (blocked) continue;
          const openInUi = host.known(parent) && host.inspect(parent) !== null;
          if (!openInUi && deps.isManagedIntermediate?.(parent) && deps.deliverManaged) {
            if (debounceMs > 0 && deps.hasActiveSiblings?.(parent)) {
              const latestTs = Math.max(...readyNotices.map(n => n.createdAt ?? firstObservedAt.get(n.id) ?? now()));
              const remaining = debounceMs - (now() - latestTs);
              if (remaining > 0) {
                if (!debounceTimers.has(parentKey)) {
                  debounceTimers.set(parentKey, setTimeout(() => {
                    debounceTimers.delete(parentKey);
                    if (!disposed) void drain();
                  }, remaining));
                }
                continue;
              }
            }
            clearDebounce(parentKey);
            await deliverManagedGroup(readyNotices, parent);
            continue;
          }
          if (!host.known(parent)) continue;
          if (host.inspect(parent) === null) await host.openBackground(parent);
          if (disposed || deps.paused() || deps.blocked(parent) || !idle(host, parent)) continue;
          if (debounceMs > 0 && deps.hasActiveSiblings?.(parent)) {
            const latestTs = Math.max(...readyNotices.map(n => n.createdAt ?? firstObservedAt.get(n.id) ?? now()));
            const remaining = debounceMs - (now() - latestTs);
            if (remaining > 0) {
              if (!debounceTimers.has(parentKey)) {
                debounceTimers.set(parentKey, setTimeout(() => {
                  debounceTimers.delete(parentKey);
                  if (!disposed) void drain();
                }, remaining));
              }
              continue;
            }
          }
          clearDebounce(parentKey);
          await deliverGroup(host, readyNotices, parent);
        }
      } while (wakeAgain && !disposed && !deps.paused());
    })().catch(() => { if (!disposed) deps.error(); }).finally(() => { draining = undefined; });
    return draining;
  }

  function refresh(): Promise<void> {
    if (disposed || deps.paused()) return Promise.resolve();
    refreshAgain = true;
    if (refreshing) return refreshing;
    refreshing = (async () => {
      do {
        refreshAgain = false;
        const notices = await deps.list();
        if (disposed || deps.paused()) return;
        if (!Array.isArray(notices)) throw new Error("Invalid native parent completion outbox");
        const observedNow = now();
        for (const notice of notices) {
          if ((notice.state === "unknown" || notice.state === "starting" && !activeStarts.has(notice.id)) && !reportedUnknown.has(notice.id)) {
            reportedUnknown.add(notice.id); deps.error();
          }
        }
        pending = new Map(notices.filter(n => n.state === "pending").map(n => [n.id, n]));
        for (const id of pending.keys()) {
          if (!firstObservedAt.has(id)) firstObservedAt.set(id, observedNow);
        }
        for (const id of firstObservedAt.keys()) if (!pending.has(id)) firstObservedAt.delete(id);
        const retained = new Set(notices.map(notice => notice.id));
        for (const id of reportedUnknown) if (!retained.has(id)) reportedUnknown.delete(id);
        for (const id of deferred) if (!pending.has(id)) deferred.delete(id);
        managedBusy.clear();
        await drain();
      } while (refreshAgain && !disposed && !deps.paused());
    })().catch(() => { if (!disposed) deps.error(); }).finally(() => { refreshing = undefined; });
    return refreshing;
  }
  return {
    refresh,
    wake() { deferred.clear(); managedBusy.clear(); void drain(); },
    parents: () => [...pending.values()].map(notice => notice.parent),
    readiness: () => starts ? ["parent-continuation-start-unpublished"] : [],
    dispose() { disposed = true; clearDebounce(); pending.clear(); firstObservedAt.clear(); managedBusy.clear(); },
  };
}

function parentHasActiveSiblings(parent: TaskSessionRef, branches: LeaderBranch[] = useLeaderStore.getState().snapshot.branches): boolean {
  return branches.some(branch =>
    isDirectChild(branch, parent) && (branch.state === "starting" || branch.state === "running"),
  );
}

/** Stop is cancellation; existing permission/cost reviews retain the notice. */
export function parentWakeupBlocked(parent: TaskSessionRef): "stopped" | "held" | false {
  const key = sessionKey(parent.engine, parent.sessionId, parent.workspacePath);
  const session = useChatStore.getState().bySession[key];
  if (session?.interrupted || session?.queueParked) return "stopped";
  if (useSessionSendCostGuardStore.getState().bySessionKey[key]) return "held";
  if (useCrossSessionActivityStore.getState().records.some(record => record.status === "awaiting_cost_approval" &&
    record.target.engine === parent.engine && record.target.sessionId === parent.sessionId &&
    sameLeaderWorkspace(record.target.workspacePath, parent.workspacePath))) return "held";
  return false;
}

export function startParentWakeupRuntime() {
  if (isWeb) return { refresh: async () => {}, dispose() {} };
  const runtime = createParentWakeupRuntime({
    host: desktopTaskFacade,
    list: () => invoke<ParentWakeup[]>("task_parent_wakeups", {}),
    claim: (id, runId, prompt) => invoke<boolean>("task_claim_parent_wakeup", { id, runId, prompt }),
    claimBatch: (ids, runId, prompt) => invoke<string[]>("task_claim_parent_wakeups_batch", { ids, runId, prompt }),
    resolve: (id, runId, outcome) => invoke<boolean>("task_resolve_parent_wakeup", { id, runId, outcome }),
    resolveBatch: (ids, runId, outcome) => invoke<string[]>("task_resolve_parent_wakeups_batch", { ids, runId, outcome }),
    isManagedIntermediate: parent => useLeaderStore.getState().snapshot.branches.some(branch =>
      branch.sessionId === parent.sessionId && branch.engine === parent.engine &&
      sameLeaderWorkspace(branch.workspacePath, parent.workspacePath) &&
      !["completed", "failed", "stopped", "unknown", "reclaimed", "handed_off"].includes(branch.state) &&
      !branch.handoffTo,
    ),
    deliverManaged: (ids, runId, prompt) =>
      invoke<ManagedWakeupDeliveryResult>("task_deliver_managed_parent_wakeup", { ids, runId, prompt }),
    blocked: parentWakeupBlocked,
    hasActiveSiblings: parent => parentHasActiveSiblings(parent),
    target: parent => {
      const tab = useChatStore.getState().openTabs.find(tab => tab.engine === parent.engine && tab.sessionId === parent.sessionId &&
        sameLeaderWorkspace(tab.workspacePath, parent.workspacePath));
      return tab ? { ...parent, workspacePath: tab.workspacePath } : parent;
    },
    paused: runtimeCheckpoint.isPaused,
    runId: () => `run-${newId()}`,
    prompt: notice => formatParentWakeupPrompt([notice]),
    promptBatch: notices => formatParentWakeupPrompt(notices),
    error: () => useLeaderStore.setState({ error: i18n.t("leader.parentWakeupFailed") }),
  });
  const offChat = useChatStore.subscribe((state, previous) => {
    // Text chunks alone do not need a native read or a scheduling pass.
    const parents = runtime.parents();
    if (!parents.length) return;
    if (state.openTabs !== previous.openTabs || state.initialized !== previous.initialized ||
      state.models !== previous.models || state.efforts !== previous.efforts || state.providers !== previous.providers ||
      state.permission !== previous.permission || state.defaultClaudeUltracode !== previous.defaultClaudeUltracode ||
      state.archivedSessionKeys !== previous.archivedSessionKeys || state.streamingByKey !== previous.streamingByKey ||
      parents.some(parent => {
        const key = sessionKey(parent.engine, parent.sessionId, parent.workspacePath);
        const next = state.bySession[key], before = previous.bySession[key];
        return next !== before && (!next || !before || next.queue !== before.queue || next.interrupted !== before.interrupted ||
          next.queueParked !== before.queueParked || next.loading !== before.loading || next.draftLaunching !== before.draftLaunching ||
          next.nativeActivity !== before.nativeActivity || next.liveLaunch !== before.liveLaunch ||
          (!next.streaming || next.nativeActivity === "waiting") && next.messages !== before.messages);
      })) runtime.wake();
  });
  const offCosts = useSessionSendCostGuardStore.subscribe(() => runtime.wake());
  const offComms = useCrossSessionActivityStore.subscribe((next, previous) => {
    if (!runtime.parents().length) return;
    const held = (records: typeof next.records) => records.filter(r => r.status === "awaiting_cost_approval").map(r => r.scopedId).sort().join("\n");
    if (held(next.records) !== held(previous.records)) runtime.wake();
  });
  const offCheckpoint = runtimeCheckpoint.register({
    id: "task-parent-wakeup", capture: () => ({ version: 1 }),
    restore(value) { if ((value as { version?: number })?.version !== 1) throw new Error("Invalid parent completion checkpoint"); },
    readiness: runtime.readiness,
    resumed: () => { runtime.wake(); void runtime.refresh(); },
  });
  return { refresh: runtime.refresh, dispose() { runtime.dispose(); offChat(); offCosts(); offComms(); offCheckpoint(); } };
}
