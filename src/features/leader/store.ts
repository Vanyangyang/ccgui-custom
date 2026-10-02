import { create } from "zustand";
import { invoke, isWeb } from "@/lib/transport";
import { errorText } from "@/lib/errors";
import i18n from "@/lib/i18n";
import { isDirectChild, type LeaderBranch, type LeaderIdentity, type LeaderSnapshot } from "./types";

interface LeaderStore {
  snapshot: LeaderSnapshot;
  error: string | null;
  managing: LeaderIdentity | null;
  busy: boolean;
  refresh: () => Promise<void>;
  setMode: (parent: LeaderIdentity, enabled: boolean) => Promise<void>;
  act: (parent: LeaderIdentity, branchId: string, action: "stop" | "renew" | "reclaim", ttlSeconds?: number) => Promise<LeaderBranch>;
}

let revision = 0;
export const useLeaderStore = create<LeaderStore>((set, get) => ({
  snapshot: { leaders: [], branches: [] }, error: null, managing: null, busy: false,
  refresh: async () => {
    if (isWeb) { set({ error: i18n.t("leader.desktopOnly") }); return; }
    const ticket = ++revision;
    try {
      const snapshot = await invoke<LeaderSnapshot>("leader_snapshot", {});
      if (ticket === revision) set({ snapshot, error: null });
    } catch (error) { if (ticket === revision) set({ error: errorText(error) }); }
  },
  setMode: async (parent, enabled) => {
    if (isWeb) { const error = i18n.t("leader.desktopOnly"); set({ error }); throw new Error(error); }
    ++revision;
    set({ busy: true, error: null });
    try {
      const snapshot = await invoke<LeaderSnapshot>("leader_set_mode", { ...parent, enabled });
      ++revision;
      set({ snapshot });
    } catch (error) { set({ error: errorText(error) }); throw error; }
    finally { set({ busy: false }); }
  },
  act: async (parent, branchId, action, ttlSeconds) => {
    if (isWeb) { const error = i18n.t("leader.desktopOnly"); set({ error }); throw new Error(error); }
    const branch = get().snapshot.branches.find((b) => b.id === branchId);
    if (!branch || !isDirectChild(branch, parent)) { const error = i18n.t("leader.parentOnly"); set({ error }); throw new Error(error); }
    ++revision;
    set({ busy: true, error: null });
    try {
      const result = await invoke<LeaderBranch>("leader_branch_action", {
        parentEngine: parent.engine, parentSessionId: parent.sessionId,
        workspacePath: parent.workspacePath, branchId, action, ...(ttlSeconds == null ? {} : { ttlSeconds }),
      });
      ++revision;
      // Keep reclaimed in this notification so the runtime can clean caches,
      // then reconcile the entire descendant subtree with the native snapshot.
      set((s) => {
        const removed = new Set<string>();
        if (result.state === "reclaimed") {
          removed.add(branchId);
          let changed = true;
          while (changed) {
            changed = false;
            for (const candidate of s.snapshot.branches) {
              if (removed.has(candidate.id)) continue;
              if (s.snapshot.branches.some((parent) => removed.has(parent.id) && parent.sessionId &&
                parent.engine === candidate.parentEngine && parent.sessionId === candidate.parentSessionId && parent.workspacePath === candidate.workspacePath)) {
                removed.add(candidate.id); changed = true;
              }
            }
          }
        }
        return { snapshot: { ...s.snapshot, branches: s.snapshot.branches
          .filter((b) => b.id === branchId || !removed.has(b.id))
          .map((b) => b.id === branchId ? result : b) } };
      });
      await get().refresh();
      return result;
    } catch (error) { set({ error: errorText(error) }); throw error; }
    finally { set({ busy: false }); }
  },
}));

export function manageLeader(parent: LeaderIdentity) {
  useLeaderStore.setState({ managing: parent, error: null });
  void useLeaderStore.getState().refresh();
}
