import { create } from "zustand";
import { invoke, listen } from "@/lib/transport";
import { errorText } from "@/lib/errors";
import i18n from "@/lib/i18n";
import { ipc } from "@/lib/ipc";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { removeLeaderSessions } from "./session-cleanup";
import { useLeaderStore } from "./store";
import { leaderGroupRoot, parentWorkspacePath, sameIdentity, type LeaderBranch, type LeaderIdentity, type LeaderSnapshot } from "./types";

export interface ChatGroupIdentity {
  engine: string;
  sessionId: string;
  workspacePath: string;
}

export interface ChatGroup {
  id: string;
  title: string;
  anchor: ChatGroupIdentity;
  members: ChatGroupIdentity[];
  createdAt: number;
  updatedAt: number;
}

export interface ChatGroupArchived {
  groupId: string;
  title: string;
  anchor: ChatGroupIdentity;
  members: ChatGroupIdentity[];
  leaderGroupRoots: ChatGroupIdentity[];
  archivedAt: number;
}

export interface ChatGroupSnapshot {
  groups: ChatGroup[];
  archivedGroups: ChatGroupArchived[];
}

export const EMPTY_CHAT_GROUPS: ChatGroupSnapshot = {
  groups: [],
  archivedGroups: [],
};

const TERMINAL_STATES = new Set<LeaderBranch["state"]>([
  "completed",
  "failed",
  "stopped",
  "unknown",
  "reclaimed",
  "handed_off",
]);

function sameChat(a: Pick<ChatGroupIdentity, "engine" | "sessionId">, b: Pick<ChatGroupIdentity, "engine" | "sessionId">) {
  return a.engine === b.engine && a.sessionId === b.sessionId;
}

function connectedComponent(
  branches: LeaderBranch[],
  seeds: ChatGroupIdentity[],
): { nodeKeys: Set<string>; nodes: ChatGroupIdentity[]; edges: LeaderBranch[] } {
  const nodeKeys = new Set<string>();
  const nodes: ChatGroupIdentity[] = [];
  const edgeIds = new Set<string>();
  const edges: LeaderBranch[] = [];
  const queue: ChatGroupIdentity[] = [];
  const pushNode = (id: ChatGroupIdentity) => {
    const key = `${id.engine}/${id.sessionId}`;
    if (!nodeKeys.has(key)) {
      nodeKeys.add(key);
      nodes.push(id);
      queue.push(id);
    }
  };
  for (const seed of seeds) pushNode(seed);
  while (queue.length > 0) {
    const current = queue.shift()!;
    for (const branch of branches) {
      if (branch.state === "reclaimed") continue;
      const parentMatch = branch.parentEngine === current.engine && branch.parentSessionId === current.sessionId;
      const childMatch = branch.sessionId !== null && branch.engine === current.engine && branch.sessionId === current.sessionId;
      if (!parentMatch && !childMatch) continue;
      if (!edgeIds.has(branch.id)) {
        edgeIds.add(branch.id);
        edges.push(branch);
      }
      pushNode({
        engine: branch.parentEngine,
        sessionId: branch.parentSessionId,
        workspacePath: parentWorkspacePath(branch),
      });
      if (branch.sessionId) {
        pushNode({
          engine: branch.engine,
          sessionId: branch.sessionId,
          workspacePath: branch.workspacePath,
        });
      }
    }
  }
  return { nodeKeys, nodes, edges };
}

export function findExplicitGroupForSession(
  chatGroups: ChatGroupSnapshot | null | undefined,
  identity: Pick<ChatGroupIdentity, "engine" | "sessionId">,
): ChatGroup | undefined {
  const groups = Array.isArray(chatGroups?.groups) ? chatGroups.groups : [];
  return groups.find(
    (g) => sameChat(g.anchor, identity) || g.members.some((m) => sameChat(m, identity)),
  );
}

export function findExplicitGroupWithLeaderTree(
  chatGroups: ChatGroupSnapshot | null | undefined,
  leaderSnapshot: LeaderSnapshot,
  identity: ChatGroupIdentity,
): ChatGroup | undefined {
  const direct = findExplicitGroupForSession(chatGroups, identity);
  if (direct) return direct;
  const groups = Array.isArray(chatGroups?.groups) ? chatGroups.groups : [];
  const comp = connectedComponent(leaderSnapshot.branches, [identity]);
  return groups.find(
    (g) => comp.nodeKeys.has(`${g.anchor.engine}/${g.anchor.sessionId}`)
      || g.members.some((m) => comp.nodeKeys.has(`${m.engine}/${m.sessionId}`)),
  );
}

export function isExplicitGroupMember(
  chatGroups: ChatGroupSnapshot,
  identity: Pick<ChatGroupIdentity, "engine" | "sessionId">,
): boolean {
  const group = findExplicitGroupForSession(chatGroups, identity);
  return !!group && group.members.some((m) => sameChat(m, identity));
}

export function effectiveGroupAnchor(
  chatGroups: ChatGroupSnapshot,
  leaderSnapshot: LeaderSnapshot,
  identity: LeaderIdentity,
): LeaderIdentity {
  const explicit = findExplicitGroupWithLeaderTree(chatGroups, leaderSnapshot, identity);
  if (explicit) return explicit.anchor;
  return leaderGroupRoot(leaderSnapshot, identity);
}

export function groupHasActiveDelegation(
  chatGroups: ChatGroupSnapshot,
  leaderSnapshot: LeaderSnapshot,
  identity: LeaderIdentity,
): boolean {
  const explicit = findExplicitGroupWithLeaderTree(chatGroups, leaderSnapshot, identity);
  const seeds = explicit ? [explicit.anchor, ...explicit.members] : [identity];
  const comp = connectedComponent(leaderSnapshot.branches, seeds);
  return comp.edges.some((branch) => {
    const branchActive = !TERMINAL_STATES.has(branch.state);
    const delegationActive = !!branch.delegation && !TERMINAL_STATES.has(branch.delegation.state);
    const pendingQuestion = (branch.pendingQuestions?.length ?? 0) > 0;
    const queued = (branch.queuedSendCount ?? 0) > 0;
    return branchActive || delegationActive || pendingQuestion || queued;
  });
}

export function isAnyGroupMember(
  chatGroups: ChatGroupSnapshot,
  leaderSnapshot: LeaderSnapshot,
  identity: LeaderIdentity,
): boolean {
  if (findExplicitGroupWithLeaderTree(chatGroups, leaderSnapshot, identity)) return true;
  return leaderSnapshot.branches.some(
    (b) => b.state !== "reclaimed" && (
      (b.parentEngine === identity.engine && b.parentSessionId === identity.sessionId)
      || (b.sessionId !== null && b.engine === identity.engine && b.sessionId === identity.sessionId)
    ),
  );
}

interface ChatGroupStore {
  snapshot: ChatGroupSnapshot;
  busy: boolean;
  error: string | null;
  refresh: () => Promise<void>;
  addMember: (params: {
    groupId?: string;
    anchor?: ChatGroupIdentity;
    member: ChatGroupIdentity;
  }) => Promise<ChatGroupSnapshot>;
  removeMember: (groupId: string, member: ChatGroupIdentity) => Promise<ChatGroupSnapshot>;
  setAnchor: (params: {
    groupId?: string;
    currentAnchor?: ChatGroupIdentity;
    newAnchor: ChatGroupIdentity;
  }) => Promise<ChatGroupSnapshot>;
  archiveGroup: (groupId: string) => Promise<ChatGroupSnapshot>;
  restoreGroup: (groupId: string) => Promise<ChatGroupSnapshot>;
}

function normalizeChatGroupSnapshot(raw: unknown): ChatGroupSnapshot {
  if (!raw || typeof raw !== "object") return EMPTY_CHAT_GROUPS;
  const candidate = raw as Partial<ChatGroupSnapshot>;
  if (!Array.isArray(candidate.groups) && !Array.isArray(candidate.archivedGroups)) {
    return EMPTY_CHAT_GROUPS;
  }
  return {
    groups: Array.isArray(candidate.groups) ? candidate.groups : [],
    archivedGroups: Array.isArray(candidate.archivedGroups) ? candidate.archivedGroups : [],
  };
}

let revision = 0;

export const useChatGroupStore = create<ChatGroupStore>((set, get) => ({
  snapshot: EMPTY_CHAT_GROUPS,
  busy: false,
  error: null,
  refresh: async () => {
    const ticket = ++revision;
    try {
      const raw = await invoke<unknown>("chat_group_snapshot", {});
      if (ticket === revision) set({ snapshot: normalizeChatGroupSnapshot(raw), error: null });
    } catch (error) {
      if (ticket === revision) set({ error: errorText(error) });
    }
  },
  addMember: async ({ groupId, anchor, member }) => {
    if (get().busy) throw new Error(i18n.t("leader.busy"));
    ++revision;
    set({ busy: true, error: null });
    try {
      const snapshot = normalizeChatGroupSnapshot(
        await invoke<unknown>("chat_group_add_member", {
          groupId: groupId ?? null,
          anchor: anchor ?? null,
          member,
        }),
      );
      ++revision;
      set({ snapshot, error: null });
      return snapshot;
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    } finally {
      set({ busy: false });
    }
  },
  removeMember: async (groupId, member) => {
    if (get().busy) throw new Error(i18n.t("leader.busy"));
    ++revision;
    set({ busy: true, error: null });
    try {
      const snapshot = normalizeChatGroupSnapshot(
        await invoke<unknown>("chat_group_remove_member", {
          groupId,
          member,
        }),
      );
      ++revision;
      set({ snapshot, error: null });
      return snapshot;
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    } finally {
      set({ busy: false });
    }
  },
  setAnchor: async ({ groupId, currentAnchor, newAnchor }) => {
    if (get().busy) throw new Error(i18n.t("leader.busy"));
    ++revision;
    set({ busy: true, error: null });
    try {
      const snapshot = normalizeChatGroupSnapshot(
        await invoke<unknown>("chat_group_set_anchor", {
          groupId: groupId ?? null,
          currentAnchor: currentAnchor ?? null,
          newAnchor,
        }),
      );
      ++revision;
      set({ snapshot, error: null });
      return snapshot;
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    } finally {
      set({ busy: false });
    }
  },
  archiveGroup: async (groupId) => {
    if (get().busy) throw new Error(i18n.t("leader.busy"));
    ++revision;
    set({ busy: true, error: null });
    const beforeGroup = get().snapshot.groups.find((g) => g.id === groupId);
    const branches = useLeaderStore.getState().snapshot.branches;
    const beforeComp = beforeGroup ? connectedComponent(branches, [beforeGroup.anchor, ...beforeGroup.members]) : null;
    try {
      const snapshot = normalizeChatGroupSnapshot(
        await invoke<unknown>("chat_group_archive", { groupId }),
      );
      ++revision;
      set({ snapshot, error: null });
      const archivedNow = snapshot.archivedGroups.find((g) => g.groupId === groupId);
      const comp = beforeComp ?? (archivedNow ? connectedComponent(branches, [archivedNow.anchor, ...archivedNow.members]) : null);
      if (comp && comp.nodes.length > 0) {
        removeLeaderSessions(comp.nodes, comp.edges, false, true);
      }
      void useLeaderStore.getState().refresh();
      return snapshot;
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    } finally {
      set({ busy: false });
    }
  },
  restoreGroup: async (groupId) => {
    if (get().busy) throw new Error(i18n.t("leader.busy"));
    ++revision;
    set({ busy: true, error: null });
    const archivedRecord = get().snapshot.archivedGroups.find((g) => g.groupId === groupId);
    const leaderArchived = useLeaderStore.getState().snapshot.archivedGroups ?? [];
    const restoredSeeds: ChatGroupIdentity[] = [];
    if (archivedRecord) {
      restoredSeeds.push(archivedRecord.anchor, ...archivedRecord.members);
      for (const root of archivedRecord.leaderGroupRoots) {
        restoredSeeds.push(root);
        const lg = leaderArchived.find((item) => sameIdentity(item.root, root));
        if (lg) restoredSeeds.push(...lg.members);
      }
    }
    const allRestoredNodes = restoredSeeds.length > 0
      ? connectedComponent(useLeaderStore.getState().snapshot.branches, restoredSeeds).nodes
      : [];
    try {
      const snapshot = normalizeChatGroupSnapshot(
        await invoke<unknown>("chat_group_restore", { groupId }),
      );
      ++revision;
      set({ snapshot, error: null });
      if (allRestoredNodes.length > 0) {
        useChatStore.setState((s) => {
          const archivedSessionKeys = { ...s.archivedSessionKeys };
          for (const member of allRestoredNodes) {
            delete archivedSessionKeys[sessionKey(member.engine, member.sessionId, member.workspacePath)];
          }
          return { archivedSessionKeys };
        });
      }
      void useLeaderStore.getState().refresh();
      await ipc.rescanSessions();
      return snapshot;
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    } finally {
      set({ busy: false });
    }
  },
}));

export function startChatGroupRuntime() {
  let disposed = false;
  const offEvents: Array<() => void> = [];
  const refresh = () => {
    if (!disposed) void useChatGroupStore.getState().refresh();
  };
  for (const event of ["chat_groups://changed", "transport://connected"]) {
    void listen(event, refresh)
      .then((off) => {
        if (disposed) {
          if (typeof off === "function") off();
        } else {
          if (typeof off === "function") offEvents.push(off);
          if (event === "chat_groups://changed") refresh();
        }
      })
      .catch(() => {});
  }
  return () => {
    disposed = true;
    for (const off of offEvents) off();
  };
}
