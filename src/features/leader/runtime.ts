import { listen, isWeb } from "@/lib/transport";
import { removeLeaderSessions } from "./session-cleanup";
import { useLeaderStore } from "./store";
import type { LeaderBranch } from "./types";

function removeReclaimed(branches: LeaderBranch[]) {
  removeLeaderSessions(branches.flatMap((branch) => branch.sessionId ? [{ engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath }] : []), branches, true);
}

export function startLeaderRuntime() {
  if (isWeb) return () => {};
  let disposed = false;
  let offEvent: (() => void) | undefined;
  let known = useLeaderStore.getState().snapshot.branches;
  const offStore = useLeaderStore.subscribe((s) => {
    const next = s.snapshot.branches;
    if (next === known) return;
    // Archival hides a retained group; it must never permanently retire its
    // identities, even while a snapshot is being reconciled.
    const archivedIds = new Set((s.snapshot.archivedGroups ?? []).flatMap((group) => group.branchIds));
    const ids = new Set([...next.filter((b) => b.state !== "reclaimed").map((b) => b.id), ...archivedIds]);
    const reclaimed = new Map(known.filter((branch) => !ids.has(branch.id)).map((branch) => [branch.id, branch]));
    for (const branch of next) if (branch.state === "reclaimed" && !archivedIds.has(branch.id)) reclaimed.set(branch.id, branch);
    known = next;
    removeReclaimed([...reclaimed.values()]);
  });
  void listen("leader://changed", () => { if (!disposed) void useLeaderStore.getState().refresh(); })
    .then((off) => { if (disposed) off(); else { offEvent = off; void useLeaderStore.getState().refresh(); } })
    .catch((error) => { if (!disposed) useLeaderStore.setState({ error: String(error) }); });
  return () => { disposed = true; offEvent?.(); offStore(); };
}
