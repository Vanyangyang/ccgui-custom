import { listen, isWeb } from "@/lib/transport";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { persistTabs } from "@/features/chat/store/persistence";
import { drainPending, runRouting, untrackRun } from "@/features/chat/store/stream";
import { dropRunUsage } from "@/features/chat/store/engine-events";
import { retireLeaderBranch } from "./event-state";
import { useLeaderStore } from "./store";
import type { LeaderBranch } from "./types";

function removeReclaimed(branch: LeaderBranch) {
  const key = branch.sessionId ? sessionKey(branch.engine, branch.sessionId, branch.workspacePath) : undefined;
  retireLeaderBranch(branch.id, key);
  if (!key) return;
  drainPending(key);
  for (const [runId, owner] of runRouting) if (owner === key) { runRouting.delete(runId); untrackRun(runId); dropRunUsage(runId); }
  useChatStore.setState((s) => {
    const bySession = { ...s.bySession }, drafts = { ...s.drafts }, streamingByKey = { ...s.streamingByKey }, retryingByKey = { ...s.retryingByKey }, unseen = { ...s.unseen };
    delete bySession[key]; delete drafts[key]; delete streamingByKey[key]; delete retryingByKey[key]; delete unseen[key];
    const openTabs = s.openTabs.filter((t) => sessionKey(t.engine, t.sessionId, t.workspacePath) !== key);
    const active = s.active && sessionKey(s.active.engine, s.active.sessionId, s.active.workspacePath) === key ? openTabs.at(-1) ?? null : s.active;
    persistTabs(openTabs, active);
    return { bySession, drafts, streamingByKey, retryingByKey, unseen, openTabs, active, activeEngine: active?.engine ?? s.activeEngine,
      sessions: s.sessions.filter((meta) => sessionKey(meta.engine, meta.sessionId, meta.workspacePath) !== key),
      archivedSessionKeys: { ...s.archivedSessionKeys, [key]: true } };
  });
}

export function startLeaderRuntime() {
  if (isWeb) return () => {};
  let disposed = false;
  let offEvent: (() => void) | undefined;
  let known = useLeaderStore.getState().snapshot.branches;
  const offStore = useLeaderStore.subscribe((s) => {
    const next = s.snapshot.branches;
    if (next === known) return;
    const ids = new Set(next.filter((b) => b.state !== "reclaimed").map((b) => b.id));
    for (const branch of known) if (!ids.has(branch.id)) removeReclaimed(branch);
    for (const branch of next) if (branch.state === "reclaimed") removeReclaimed(branch);
    known = next;
  });
  void listen("leader://changed", () => { if (!disposed) void useLeaderStore.getState().refresh(); })
    .then((off) => { if (disposed) off(); else { offEvent = off; void useLeaderStore.getState().refresh(); } })
    .catch((error) => { if (!disposed) useLeaderStore.setState({ error: String(error) }); });
  return () => { disposed = true; offEvent?.(); offStore(); };
}
