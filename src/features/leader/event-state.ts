// Leaf state shared by event adoption and the runtime. No chat-store import:
// events can beat the first snapshot and must never borrow a user's draft.
const reclaimedBranches = new Set<string>();
const reclaimedSessions = new Set<string>();
const hydrationNeeded = new Set<string>();
const managedSessions = new Set<string>();

export function leaderEventAllowed(branchId: string, key: string) {
  return !reclaimedBranches.has(branchId) && !reclaimedSessions.has(key);
}
export function isReclaimedLeaderSession(key: string) { return reclaimedSessions.has(key); }
export function rememberLeaderSession(key: string) { managedSessions.add(key); }
export function isManagedLeaderSession(key: string) { return managedSessions.has(key); }
export function markLeaderSession(key: string) { hydrationNeeded.add(key); }
export function needsLeaderHistory(key: string) { return hydrationNeeded.has(key); }
export function leaderHistoryLoaded(key: string) { hydrationNeeded.delete(key); }
export function retireLeaderBranch(id: string, key?: string) {
  reclaimedBranches.add(id);
  if (key) { reclaimedSessions.add(key); hydrationNeeded.delete(key); }
}

export interface LeaderStreamDelta {
  branchId: string;
  runId: string;
  delta: string;
}

type LeaderStreamObserver = (deltas: readonly LeaderStreamDelta[]) => void;
const streamObservers = new Set<LeaderStreamObserver>();
export function subscribeLeaderStream(cb: LeaderStreamObserver): () => void {
  streamObservers.add(cb);
  return () => { streamObservers.delete(cb); };
}
export function emitLeaderStreamDeltas(deltas: readonly LeaderStreamDelta[]) {
  if (!deltas.length || !streamObservers.size) return;
  const visible = deltas.filter(({ branchId, delta }) => delta && !reclaimedBranches.has(branchId));
  if (!visible.length) return;
  for (const cb of streamObservers) cb(visible);
}
