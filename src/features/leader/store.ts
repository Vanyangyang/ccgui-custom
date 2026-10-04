import { create } from "zustand";
import { invoke, isWeb } from "@/lib/transport";
import { errorText } from "@/lib/errors";
import i18n from "@/lib/i18n";
import { isDirectChild, leaderGroupRoot, leaderGroupBranches, sameIdentity, type LeaderBranch, type LeaderIdentity, type LeaderSnapshot } from "./types";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { ipc } from "@/lib/ipc";
import { removeLeaderSessions } from "./session-cleanup";

interface LeaderStore {
  snapshot: LeaderSnapshot;
  error: string | null;
  managing: LeaderIdentity | null;
  busy: boolean;
  refresh: () => Promise<void>;
  setMode: (parent: LeaderIdentity, enabled: boolean) => Promise<void>;
  act: (parent: LeaderIdentity, branchId: string, action: "stop" | "renew" | "reclaim", ttlSeconds?: number) => Promise<LeaderBranch>;
  groupAction: (root: LeaderIdentity, action: "archive" | "restore" | "delete") => Promise<void>;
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
    if (get().busy) throw new Error(i18n.t("leader.busy"));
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
    if (get().busy) throw new Error(i18n.t("leader.busy"));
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
  groupAction: async (root, action) => {
    if (get().busy) throw new Error(i18n.t("leader.busy"));
    if (isWeb) { const error = i18n.t("leader.desktopOnly"); set({ error }); throw new Error(error); }
    if (!sameIdentity(root, leaderGroupRoot(get().snapshot, root))) {
      const error = i18n.t("leader.rootOnly"); set({ error }); throw new Error(error);
    }
    ++revision;
    set({ busy: true, error: null });
    const before = get().snapshot;
    const archived = before.archivedGroups?.find((group) => sameIdentity(group.root, root));
    const branches = archived ? before.branches.filter((branch) => archived.branchIds.includes(branch.id)) : leaderGroupBranches(before, root);
    const members = [root, ...(archived?.members ?? branches.flatMap((branch) => branch.sessionId ? [{ engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath }] : []))];
    try {
      const snapshot = await invoke<LeaderSnapshot>("leader_group_action", { ...root, action });
      ++revision;
      if (action !== "restore") removeLeaderSessions(members, branches, action === "delete");
      set({ snapshot });
      if (action === "restore") {
        useChatStore.setState((s) => {
          const archivedSessionKeys = { ...s.archivedSessionKeys };
          for (const member of members) delete archivedSessionKeys[sessionKey(member.engine, member.sessionId, member.workspacePath)];
          return { archivedSessionKeys };
        });
        await ipc.rescanSessions();
        await useChatStore.getState().refreshSessions();
      }
    } catch (error) {
      if (action === "delete") {
        // Transcript deletion may have partially committed. Reconcile its
        // durable marker without retrying or disguising the original failure.
        const ticket = ++revision;
        try {
          const snapshot = await invoke<LeaderSnapshot>("leader_snapshot", {});
          if (snapshot.archivedGroups?.some((group) => sameIdentity(group.root, root))) {
            // Some real deletes may already have cleared their ordinary
            // archive rows. Close the original complete group as an archive,
            // without permanently retiring records that survived the failure.
            removeLeaderSessions(members, branches, false);
          }
          if (ticket === revision) set({ snapshot });
        } catch { /* Keep the original delete failure visible if reconciliation also fails. */ }
      }
      set({ error: errorText(error) }); throw error;
    }
    finally { set({ busy: false }); }
  },
}));

export function manageLeader(parent: LeaderIdentity) {
  useLeaderStore.setState({ managing: parent, error: null });
  void useLeaderStore.getState().refresh();
}
