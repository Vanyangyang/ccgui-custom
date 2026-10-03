import { listen, isWeb } from "@/lib/transport";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { persistTabs } from "@/features/chat/store/persistence";
import { activateChatTab } from "@/features/chat/store/tabs";
import { drainPending, runRouting, untrackRun } from "@/features/chat/store/stream";
import { dropRunUsage } from "@/features/chat/store/engine-events";
import { retireLeaderBranch } from "./event-state";
import { useLeaderStore } from "./store";
import type { LeaderBranch } from "./types";

function removeReclaimed(branches: LeaderBranch[]) {
  const keys = new Set<string>();
  for (const branch of branches) {
    const key = branch.sessionId ? sessionKey(branch.engine, branch.sessionId, branch.workspacePath) : undefined;
    retireLeaderBranch(branch.id, key);
    if (key) keys.add(key);
  }
  if (!keys.size) return;
  for (const key of keys) drainPending(key);
  for (const [runId, owner] of runRouting) if (keys.has(owner)) { runRouting.delete(runId); untrackRun(runId); dropRunUsage(runId); }
  const before = useChatStore.getState();
  const removedActive = !!before.active && keys.has(sessionKey(before.active.engine, before.active.sessionId, before.active.workspacePath));
  useChatStore.setState((s) => {
    const bySession = { ...s.bySession }, drafts = { ...s.drafts }, streamingByKey = { ...s.streamingByKey }, retryingByKey = { ...s.retryingByKey }, unseen = { ...s.unseen };
    const archivedSessionKeys = { ...s.archivedSessionKeys };
    for (const key of keys) {
      delete bySession[key]; delete drafts[key]; delete streamingByKey[key]; delete retryingByKey[key]; delete unseen[key];
      archivedSessionKeys[key] = true;
    }
    const openTabs = s.openTabs.filter((t) => !keys.has(sessionKey(t.engine, t.sessionId, t.workspacePath)));
    const active = removedActive ? null : s.active;
    persistTabs(openTabs, active);
    return { bySession, drafts, streamingByKey, retryingByKey, unseen, openTabs, active,
      sessions: s.sessions.filter((meta) => !keys.has(sessionKey(meta.engine, meta.sessionId, meta.workspacePath))),
      archivedSessionKeys };
  });
  // Choose only after the whole subtree is gone: a remaining descendant may
  // itself be cold, and selecting it mid-cleanup would start a doomed read.
  if (removedActive) activateChatTab({ set: useChatStore.setState, get: useChatStore.getState }, useChatStore.getState().openTabs.at(-1) ?? null);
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
    const reclaimed = new Map(known.filter((branch) => !ids.has(branch.id)).map((branch) => [branch.id, branch]));
    for (const branch of next) if (branch.state === "reclaimed") reclaimed.set(branch.id, branch);
    known = next;
    removeReclaimed([...reclaimed.values()]);
  });
  void listen("leader://changed", () => { if (!disposed) void useLeaderStore.getState().refresh(); })
    .then((off) => { if (disposed) off(); else { offEvent = off; void useLeaderStore.getState().refresh(); } })
    .catch((error) => { if (!disposed) useLeaderStore.setState({ error: String(error) }); });
  return () => { disposed = true; offEvent?.(); offStore(); };
}
