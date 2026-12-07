import { listen } from "@/lib/transport";
import {
  crossSessionParticipantKey,
  useCrossSessionActivityStore,
  type CrossSessionCommunicationRecord,
  type CrossSessionCommunicationStatus,
} from "@/features/chat/cross-session";
import { useChatStore } from "@/features/chat/store";
import { subscribeLeaderStream } from "./event-state";
import { removeLeaderSessions } from "./session-cleanup";
import { useLeaderStore } from "./store";
import type { LeaderBranch, LeaderSnapshot } from "./types";
import { archivedBranchIds, parentWorkspacePath, taskImageRefs } from "./types";
import { sameLeaderWorkspace } from "./workspace-path";
import { getSessionCacheHeat } from "@/features/chat/prompt-cache";
import { startParentWakeupRuntime } from "./parent-wakeup";

function removeReclaimed(branches: LeaderBranch[]) {
  removeLeaderSessions(branches.flatMap((branch) => branch.sessionId ? [{ engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath }] : []), branches, true);
}

function branchToCommsStatus(state: LeaderBranch["state"]): CrossSessionCommunicationStatus | null {
  switch (state) {
    case "awaiting_cost_approval":
      return "awaiting_cost_approval";
    case "starting":
      return "received";
    case "running":
      return "executing";
    case "waiting":
      return "awaiting_permission";
    case "completed":
      return "completed";
    case "handed_off":
      return "handed_off";
    case "failed":
    case "stopped":
      return "failed";
    case "unknown":
      return "unknown";
    default:
      return null;
  }
}

export function syncLeaderBranchComms(
  snapshot: LeaderSnapshot,
  options?: { markInitialTerminalReviewed?: boolean },
) {
  const archivedIds = archivedBranchIds(snapshot);
  const activeBranches = snapshot.branches.filter(
    (b) => b.state !== "reclaimed" && b.state !== "reclaiming" && !archivedIds.has(b.id),
  );
  const store = useCrossSessionActivityStore.getState();
  const sessions = useChatStore.getState().sessions;
  const existingById = new Map(store.records.map((r) => [r.scopedId, r]));
  const validScopedIds = new Set<string>();
  const updates: CrossSessionCommunicationRecord[] = [];

  for (const branch of activeBranches) {
    const assignment = branch.delegation ?? branch;
    const status = branchToCommsStatus(assignment.state);
    if (!status) continue;
    const scopedId = `leader:${branch.id}`;
    validScopedIds.add(scopedId);
    const existing = existingById.get(scopedId);
    // A restored legacy card used child activity time, which can be newer than
    // its completed assignment. Adopt the first durable assignment regardless
    // of that timestamp; afterwards never downgrade to a late legacy payload.
    if (existing?.leaderDelegationId && !branch.delegation) continue;
    const migratingDelegation = !!branch.delegation && !existing?.leaderDelegationId;
    // Within one timestamp domain, late snapshots cannot reopen a completion
    // or replace a newer assignment, including when request ids differ.
    if (!migratingDelegation && existing?.leaderUpdatedAt !== undefined
      && assignment.updatedAt > 0 && assignment.updatedAt < existing.leaderUpdatedAt) continue;
    if (branch.delegation && existing?.leaderDelegationId
      && assignment.updatedAt === existing.leaderUpdatedAt) {
      // New assignments have strictly increasing native timestamps. For one
      // assignment, a terminal sample wins over an active sample in the same ms.
      if (branch.delegation.requestId !== existing.leaderDelegationId) continue;
      const wasTerminal = ["completed", "failed", "handed_off", "unknown"].includes(existing.status);
      if (wasTerminal && !["completed", "failed", "handed_off", "unknown"].includes(status)) continue;
    }
    const parentMeta = sessions.find(
      (s) => s.engine === branch.parentEngine && s.sessionId === branch.parentSessionId && sameLeaderWorkspace(s.workspacePath, parentWorkspacePath(branch)),
    );
    const childMeta = branch.sessionId
      ? sessions.find((s) => s.engine === branch.engine && s.sessionId === branch.sessionId && sameLeaderWorkspace(s.workspacePath, branch.workspacePath))
      : undefined;
    const sender = {
      engine: branch.parentEngine,
      sessionId: branch.parentSessionId,
      workspacePath: parentWorkspacePath(branch),
      title: parentMeta?.customTitle || parentMeta?.title || undefined,
    };
    const target = {
      engine: branch.engine,
      sessionId: branch.sessionId ?? `leader-branch:${branch.id}`,
      workspacePath: branch.workspacePath,
      title: childMeta?.customTitle || childMeta?.title || branch.title,
    };
    const isTerminal = status === "completed" || status === "failed" || status === "handed_off" || status === "unknown";
    const initialReviewed =
      !existing && options?.markInitialTerminalReviewed && isTerminal
        ? [crossSessionParticipantKey(sender), crossSessionParticipantKey(target)]
        : undefined;
    const acceptedAt = branch.delegation?.createdAt ?? (status === "awaiting_cost_approval" && assignment.costApproval
      ? assignment.costApproval.capturedAt
      : existing && existing.runId === (assignment.runId ?? undefined)
        ? existing.acceptedAt
        : assignment.createdAt || assignment.updatedAt || Date.now());
    const replyText =
      assignment.result ||
      (status === "executing" && existing && existing.runId === (assignment.runId ?? undefined)
        && (!branch.delegation || existing.requestId === branch.delegation.requestId)
        ? existing.replyText
        : undefined);
    const imageRefs = taskImageRefs(assignment.images);
    Object.freeze(imageRefs);
    const record: CrossSessionCommunicationRecord = {
      scopedId,
      requestId: branch.delegation?.requestId ?? (status === "awaiting_cost_approval" && assignment.costApproval ? assignment.costApproval.requestId : branch.id),
      runId: assignment.runId ?? undefined,
      kind: "subtask",
      sender,
      target,
      message: assignment.task || branch.title,
      // Upsert merges records: an empty assignment must explicitly clear old refs.
      imageRefs,
      status,
      leaderCostApproval: assignment.costApproval && status === "awaiting_cost_approval" ? {
        branchId: branch.id, requestId: assignment.costApproval.requestId, model: assignment.costApproval.model,
      } : undefined,
      costReview: assignment.costApproval && status === "awaiting_cost_approval" ? {
        capturedAt: assignment.costApproval.capturedAt,
        model: assignment.costApproval.model ?? undefined,
        cache: assignment.costApproval.cache ?? undefined,
        cacheHeat: getSessionCacheHeat(assignment.costApproval.cache, assignment.costApproval.capturedAt),
        targetStatus: "idle",
        context: { kind: "unknown", capacityKnown: false, reference: false, modelMismatch: false },
      } : undefined,
      replyText,
      truncated: assignment.resultTruncated || undefined,
      error: assignment.error ?? undefined,
      acceptedAt,
      updatedAt: assignment.updatedAt || (branch.delegation ? acceptedAt : branch.lastActivityAt || acceptedAt),
      leaderUpdatedAt: assignment.updatedAt,
      leaderDelegationId: branch.delegation?.requestId,
      ...(initialReviewed ? { reviewedBy: initialReviewed } : {}),
    };
    updates.push(record);
  }

  const staleIds = store.records
    .filter((r) => r.scopedId.startsWith("leader:") && !validScopedIds.has(r.scopedId))
    .map((r) => r.scopedId);
  store.applyRecordBatch(updates, new Set(staleIds));
}

export function startLeaderRuntime() {
  const parentWakeups = startParentWakeupRuntime();
  let disposed = false;
  const offEvents: Array<() => void> = [];
  let known = useLeaderStore.getState().snapshot.branches;
  let knownArchived = useLeaderStore.getState().snapshot.archivedGroups;
  let initialSnapshotHydrated = known.length > 0;
  if (initialSnapshotHydrated) {
    syncLeaderBranchComms(useLeaderStore.getState().snapshot, { markInitialTerminalReviewed: true });
  }
  const offStore = useLeaderStore.subscribe((s) => {
    const next = s.snapshot.branches;
    const nextArchived = s.snapshot.archivedGroups;
    if (next === known && nextArchived === knownArchived) return;
    const isFirstHydration = !initialSnapshotHydrated && known.length === 0;
    initialSnapshotHydrated = true;
    syncLeaderBranchComms(s.snapshot, { markInitialTerminalReviewed: isFirstHydration });
    if (next === known) {
      knownArchived = nextArchived;
      return;
    }
    // Archival hides a retained group; it must never permanently retire its
    // identities, even while a snapshot is being reconciled.
    const archivedIds = archivedBranchIds(s.snapshot);
    const ids = new Set([...next.filter((b) => b.state !== "reclaimed").map((b) => b.id), ...archivedIds]);
    const reclaimed = new Map(known.filter((branch) => !ids.has(branch.id)).map((branch) => [branch.id, branch]));
    for (const branch of next) if (branch.state === "reclaimed" && !archivedIds.has(branch.id)) reclaimed.set(branch.id, branch);
    known = next;
    knownArchived = nextArchived;
    removeReclaimed([...reclaimed.values()]);
  });
  const offStream = subscribeLeaderStream(deltas => {
    if (disposed) return;
    useCrossSessionActivityStore.setState(state => {
      const byId = new Map(state.records.map(record => [record.scopedId, record]));
      const replies = new Map<string, string>();
      for (const { branchId, runId, delta } of deltas) {
        const scopedId = `leader:${branchId}`;
        const record = byId.get(scopedId);
        if (!record?.runId || (record.status !== "executing" && record.status !== "received")) continue;
        if (runId !== record.runId &&
          !(runId.startsWith(`${record.runId}-c`) && /^\d+$/.test(runId.slice(record.runId.length + 2)))) continue;
        replies.set(scopedId, (replies.get(scopedId) ?? record.replyText ?? "") + delta);
      }
      if (!replies.size) return state;
      // Publish once for the native batch. Preview growth does not advance a
      // record's native timestamp or replace its status.
      return { records: state.records.map(record => {
        const replyText = replies.get(record.scopedId);
        return replyText === undefined ? record : { ...record, replyText, reviewedBy: undefined };
      }) };
    });
  });
  const refresh = () => {
    if (!disposed) void useLeaderStore.getState().refresh().then(() => { if (!disposed) void parentWakeups.refresh(); });
  };
  for (const event of ["task://changed", "transport://connected"]) {
    void listen(event, refresh)
      .then((off) => {
        if (disposed) off();
        else { offEvents.push(off); if (event === "task://changed") refresh(); }
      })
      .catch((error) => { if (!disposed) useLeaderStore.setState({ error: String(error) }); });
  }
  return () => { disposed = true; parentWakeups.dispose(); offStream(); offEvents.forEach((off) => off()); offStore(); };
}
