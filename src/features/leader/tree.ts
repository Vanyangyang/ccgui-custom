import type { AiChatThread, AiChatThreadGroupSummary } from "@/components/application/ai-chat/sidebar-types";
import { leaderGroupRoot, parentWorkspacePath, type LeaderBranch, type LeaderSnapshot } from "./types";
import { branchPendingAttention, effectiveBranchState, isActiveBranchExpired } from "./branch-health";
import type { ChatGroup, ChatGroupIdentity, ChatGroupSnapshot } from "./chat-groups";
import { workspaceCatalogPathKey } from "@/lib/workspace-path";

const EMPTY_GROUPS: ChatGroupSnapshot = { groups: [], archivedGroups: [] };

export const SETTLED_FOLD_THRESHOLD = 3;

function sameChat(a: { engine: string; sessionId: string }, b: { engine: string; sessionId: string }) {
  return a.engine === b.engine && a.sessionId === b.sessionId;
}

function resolveGroupRootWorkspace(
  group: ChatGroup,
  allRows: Map<string, AiChatThread>,
): string {
  const anchorId = `${group.anchor.engine}/${group.anchor.sessionId}`;
  return allRows.get(anchorId)?.sidebarWorkspacePath ?? group.anchor.workspacePath;
}

function collectExplicitGroupComponents(
  live: LeaderBranch[],
  explicitGroups: ChatGroup[],
): {
  branchesByGroupId: Map<string, LeaderBranch[]>;
  branchOwnerGroupId: Map<string, string>;
  sessionOwnerGroupId: Map<string, string>;
} {
  const branchesByGroupId = new Map<string, LeaderBranch[]>();
  const branchOwnerGroupId = new Map<string, string>();
  const sessionOwnerGroupId = new Map<string, string>();
  for (const group of explicitGroups) {
    const ownedSessions = new Set<string>();
    const groupBranches: LeaderBranch[] = [];
    const seenEdges = new Set<string>();
    const queue: ChatGroupIdentity[] = [group.anchor, ...group.members];
    const pushSession = (engine: string, sessionId: string) => {
      const key = `${engine}/${sessionId}`;
      if (!ownedSessions.has(key)) {
        ownedSessions.add(key);
        sessionOwnerGroupId.set(key, group.id);
        return true;
      }
      return false;
    };
    for (const item of queue) pushSession(item.engine, item.sessionId);
    const frontier = [...queue.map((item) => ({ engine: item.engine, sessionId: item.sessionId }))];
    while (frontier.length > 0) {
      const cur = frontier.shift()!;
      for (const branch of live) {
        const parentMatch = branch.parentEngine === cur.engine && branch.parentSessionId === cur.sessionId;
        const childMatch = branch.sessionId !== null && branch.engine === cur.engine && branch.sessionId === cur.sessionId;
        if (!parentMatch && !childMatch) continue;
        if (!seenEdges.has(branch.id)) {
          seenEdges.add(branch.id);
          groupBranches.push(branch);
          branchOwnerGroupId.set(branch.id, group.id);
        }
        if (pushSession(branch.parentEngine, branch.parentSessionId)) {
          frontier.push({ engine: branch.parentEngine, sessionId: branch.parentSessionId });
        }
        if (branch.sessionId && pushSession(branch.engine, branch.sessionId)) {
          frontier.push({ engine: branch.engine, sessionId: branch.sessionId });
        }
      }
    }
    branchesByGroupId.set(group.id, groupBranches);
  }
  return { branchesByGroupId, branchOwnerGroupId, sessionOwnerGroupId };
}

function isSettledSubtree(row: AiChatThread): boolean {
  const branch = row.leaderBranch;
  if (!branch || row.streaming || (branch.pendingQuestions?.length ?? 0) > 0) return false;
  const state = effectiveBranchState(branch);
  if (state !== "completed" && state !== "stopped") return false;
  return (row.children ?? []).every((child) => child.handoffHistory || child.settledHistory || isSettledSubtree(child));
}

function summarizeGroup(children: AiChatThread[]): AiChatThreadGroupSummary | undefined {
  const summary: AiChatThreadGroupSummary = {
    total: 0,
    active: 0,
    awaitingQuestion: 0,
    awaitingApproval: 0,
    failed: 0,
    unknown: 0,
    expiredActive: 0,
  };
  let firstActiveLabel: string | undefined;
  const visit = (items: AiChatThread[]) => {
    for (const item of items) {
      if (item.handoffHistory) continue;
      if (item.settledHistory) {
        if (item.children?.length) visit(item.children);
        continue;
      }
      summary.total += 1;
      const branch = item.leaderBranch;
      if (branch) {
        const state = effectiveBranchState(branch);
        const attention = branchPendingAttention(branch);
        if (attention.hasApproval) {
          summary.awaitingApproval += 1;
        } else if (attention.hasQuestion) {
          summary.awaitingQuestion += 1;
        } else if (state === "starting" || state === "running" || item.streaming) {
          summary.active += 1;
          firstActiveLabel ??= item.label || branch.title;
        } else if (state === "failed") {
          summary.failed += 1;
        } else if (state === "unknown") {
          summary.unknown += 1;
        }
        if (isActiveBranchExpired(branch)) {
          summary.expiredActive += 1;
        }
      } else if (item.streaming) {
        summary.active += 1;
        firstActiveLabel ??= item.label;
      }
      if (item.children?.length) visit(item.children);
    }
  };
  visit(children);
  if (summary.active === 1 && firstActiveLabel) {
    summary.singleActiveLabel = firstActiveLabel;
  }
  return summary.total > 0 ? summary : undefined;
}

export function groupLeaderThreads(
  threads: AiChatThread[],
  snapshot: LeaderSnapshot,
  workspacePath: string,
  allThreads: AiChatThread[] = threads,
  chatGroups: ChatGroupSnapshot = EMPTY_GROUPS,
): AiChatThread[] {
  const allRows = new Map(allThreads.filter((t) => t.id).map((t) => [t.id!, t]));
  const archived = snapshot.archivedGroups ?? [];
  const archivedExplicit = chatGroups.archivedGroups ?? [];
  const hiddenIds = new Set([
    ...archived.flatMap((g) => [g.root, ...g.members].map((m) => `${m.engine}/${m.sessionId}`)),
    ...archivedExplicit.flatMap((g) => [g.anchor, ...g.members].map((m) => `${m.engine}/${m.sessionId}`)),
  ]);
  const hiddenBranches = new Set(archived.flatMap((g) => g.branchIds));
  const live = snapshot.branches.filter((b) => b.state !== "reclaimed" && !hiddenBranches.has(b.id)
    && !hiddenIds.has(`${b.parentEngine}/${b.parentSessionId}`) && (!b.sessionId || !hiddenIds.has(`${b.engine}/${b.sessionId}`)));

  const explicitGroups = chatGroups.groups ?? [];
  const { branchesByGroupId, branchOwnerGroupId, sessionOwnerGroupId } = collectExplicitGroupComponents(live, explicitGroups);
  const groupById = new Map(explicitGroups.map((group) => [group.id, group]));
  const branchBySessionKey = new Map<string, LeaderBranch>();
  for (const branch of live) {
    if (branch.sessionId) {
      branchBySessionKey.set(`${branch.engine}/${branch.sessionId}`, branch);
    }
  }
  const isExplicitGroupAnchor = (branch: LeaderBranch): boolean => {
    const groupId = branchOwnerGroupId.get(branch.id);
    const group = groupId ? groupById.get(groupId) : undefined;
    return !!group && branch.sessionId !== null && sameChat({ engine: branch.engine, sessionId: branch.sessionId }, group.anchor);
  };
  const resolveRootFallbackWorkspace = (branch: LeaderBranch): string => {
    const groupId = branchOwnerGroupId.get(branch.id);
    if (groupId) {
      const group = groupById.get(groupId);
      if (group) return resolveGroupRootWorkspace(group, allRows);
    }
    const root = leaderGroupRoot(snapshot, parentOfBranch(branch));
    return allRows.get(`${root.engine}/${root.sessionId}`)?.sidebarWorkspacePath ?? root.workspacePath;
  };
  const branchWsCache = new Map<string, string>();
  const effectiveBranchWorkspace = (branch: LeaderBranch, visiting = new Set<string>()): string => {
    const cached = branchWsCache.get(branch.id);
    if (cached !== undefined) return cached;
    if (branch.sessionId && !isExplicitGroupAnchor(branch)) {
      const ownSidebarWs = allRows.get(`${branch.engine}/${branch.sessionId}`)?.sidebarWorkspacePath;
      if (ownSidebarWs) {
        branchWsCache.set(branch.id, ownSidebarWs);
        return ownSidebarWs;
      }
    }
    visiting.add(branch.id);
    const parentWs = parentEffectiveWorkspace(branch, visiting);
    visiting.delete(branch.id);
    branchWsCache.set(branch.id, parentWs);
    return parentWs;
  };
  const parentEffectiveWorkspace = (branch: LeaderBranch, visiting = new Set<string>()): string => {
    if (isExplicitGroupAnchor(branch)) {
      return resolveRootFallbackWorkspace(branch);
    }
    const parentBranch = branchBySessionKey.get(`${branch.parentEngine}/${branch.parentSessionId}`);
    if (parentBranch && !visiting.has(parentBranch.id)) {
      return effectiveBranchWorkspace(parentBranch, visiting);
    }
    return resolveRootFallbackWorkspace(branch);
  };

  const targetWsKey = workspaceCatalogPathKey(workspacePath);
  const localGroups: ChatGroup[] = [];
  const elsewhere = new Set<string>();

  for (const group of explicitGroups) {
    const groupWorkspace = resolveGroupRootWorkspace(group, allRows);
    const inThisWorkspace = workspaceCatalogPathKey(groupWorkspace) === targetWsKey;
    if (inThisWorkspace) {
      localGroups.push(group);
    } else {
      elsewhere.add(`${group.anchor.engine}/${group.anchor.sessionId}`);
      for (const member of group.members) {
        elsewhere.add(`${member.engine}/${member.sessionId}`);
      }
    }
  }

  const implicitBranches: LeaderBranch[] = [];
  const localBranchIds = new Set<string>();
  const localBranchesAll: LeaderBranch[] = [];
  const localParentByBranchId = new Map<string, boolean>();
  for (const branch of live) {
    const id = branch.sessionId ? `${branch.engine}/${branch.sessionId}` : `leader-branch:${branch.id}`;
    const effWs = effectiveBranchWorkspace(branch);
    const inThisWs = workspaceCatalogPathKey(effWs) === targetWsKey;
    if (inThisWs) {
      localBranchIds.add(id);
      localBranchesAll.push(branch);
      elsewhere.delete(id);
      const parentInThisWs = isExplicitGroupAnchor(branch)
        ? true
        : workspaceCatalogPathKey(parentEffectiveWorkspace(branch)) === targetWsKey;
      localParentByBranchId.set(branch.id, parentInThisWs);
      if (!branchOwnerGroupId.has(branch.id)) {
        implicitBranches.push(branch);
      }
    } else {
      elsewhere.add(id);
    }
  }

  const branches = localBranchesAll;
  if (!archived.length && !archivedExplicit.length && !branches.length && !localGroups.length && !elsewhere.size) {
    return threads;
  }

  const rows = new Map(
    threads
      .filter((t) => {
        if (!t.id) return false;
        if (hiddenIds.has(t.id) || elsewhere.has(t.id) || hiddenBranches.has(t.id.replace(/^leader-branch:/, ""))) {
          return false;
        }
        if (localBranchIds.has(t.id)) {
          return true;
        }
        const ownerGroupId = sessionOwnerGroupId.get(t.id);
        return !ownerGroupId || localGroups.some((g) => g.id === ownerGroupId);
      })
      .map((t) => [t.id!, { ...t }]),
  );

  const childIds = new Set<string>();
  const ensureRow = (id: string, fallback: AiChatThread) => {
    if (!rows.has(id)) {
      rows.set(id, { ...(allRows.get(id) ?? fallback) });
    }
    return rows.get(id)!;
  };
  const appendChild = (parent: AiChatThread, child: AiChatThread) => {
    const list = (parent.children ??= []);
    if (!child.id || !list.some((existing) => existing.id === child.id)) {
      list.push(child);
    }
  };

  for (const branch of branches) {
    const id = branch.sessionId ? `${branch.engine}/${branch.sessionId}` : `leader-branch:${branch.id}`;
    const existing = rows.get(id) ?? allRows.get(id) ?? { id, label: branch.title, engine: branch.engine, workspacePath: branch.workspacePath, time: "" };
    rows.set(id, {
      ...existing,
      workspacePath: existing.workspacePath ?? branch.workspacePath,
      label: existing.label || branch.title,
      leaderBranch: branch,
      protectedFromDeletion: true,
      selectable: !!branch.sessionId,
    });
    if (localParentByBranchId.get(branch.id)) {
      const parentId = `${branch.parentEngine}/${branch.parentSessionId}`;
      ensureRow(parentId, { id: parentId, label: branch.parentSessionId.slice(0, 8), engine: branch.parentEngine, workspacePath: parentWorkspacePath(branch), time: "", leaderParentFallback: true });
    }
  }

  for (const group of localGroups) {
    const anchorId = `${group.anchor.engine}/${group.anchor.sessionId}`;
    const anchorRow = ensureRow(anchorId, {
      id: anchorId,
      label: group.title || group.anchor.sessionId.slice(0, 8),
      engine: group.anchor.engine,
      workspacePath: group.anchor.workspacePath,
      time: "",
      leaderParentFallback: true,
    });
    anchorRow.isLeader = true;
    const isManagedBranchNode = branches.some(
      (b) => b.sessionId !== null && sameChat({ engine: b.engine, sessionId: b.sessionId }, group.anchor),
    );
    if (isManagedBranchNode) {
      anchorRow.protectedFromDeletion = true;
    }

    for (const member of group.members) {
      const memberId = `${member.engine}/${member.sessionId}`;
      if (memberId === anchorId) continue;
      childIds.add(memberId);
      const memberRow = ensureRow(memberId, {
        id: memberId,
        label: member.sessionId.slice(0, 8),
        engine: member.engine,
        workspacePath: member.workspacePath,
        time: "",
      });
      appendChild(anchorRow, memberRow);
    }

    for (const branch of branchesByGroupId.get(group.id) ?? []) {
      const id = branch.sessionId ? `${branch.engine}/${branch.sessionId}` : `leader-branch:${branch.id}`;
      // Never re-nest the explicit anchor beneath a former parent after anchor transfer.
      if (id === anchorId || !localBranchIds.has(id) || !localParentByBranchId.get(branch.id)) continue;
      childIds.add(id);
      const parentId = `${branch.parentEngine}/${branch.parentSessionId}`;
      const parent = rows.get(parentId)!;
      parent.workspacePath ??= parentWorkspacePath(branch);
      parent.isLeader = true;
      parent.protectedFromDeletion = true;
      appendChild(parent, rows.get(id)!);
    }
  }

  for (const branch of implicitBranches) {
    if (!localParentByBranchId.get(branch.id)) continue;
    const id = branch.sessionId ? `${branch.engine}/${branch.sessionId}` : `leader-branch:${branch.id}`;
    childIds.add(id);
    const parent = rows.get(`${branch.parentEngine}/${branch.parentSessionId}`)!;
    parent.workspacePath ??= parentWorkspacePath(branch);
    parent.isLeader = true;
    parent.protectedFromDeletion = true;
    appendChild(parent, rows.get(id)!);
  }

  // Backend prohibits ancestry cycles; guard rendering against malformed data.
  const visited = new Set<string>();
  const prune = (row: AiChatThread): AiChatThread | null => {
    if (row.id && visited.has(row.id)) return null;
    if (row.id) visited.add(row.id);
    if (row.children) {
      const children = row.children.map(prune).filter((t): t is AiChatThread => !!t);
      const history = children.filter((child) => child.leaderBranch?.state === "handed_off" && child.leaderBranch.handoffTo);
      const remaining = history.length ? children.filter((child) => !history.includes(child)) : children;
      const settled = remaining.filter(isSettledSubtree);
      const ordered = settled.length > SETTLED_FOLD_THRESHOLD
        ? [
            ...remaining.filter((child) => !settled.includes(child)),
            { id: `leader-settled-history:${row.id}`, label: "", time: "", settledHistory: true, selectable: false, children: settled },
          ]
        : remaining;
      row.children = history.length
        ? [...ordered, { id: `leader-handoff-history:${row.id}`, label: "", time: "", handoffHistory: true, selectable: false, children: history }]
        : ordered;
      row.groupSummary = summarizeGroup(row.children);
    }
    return row;
  };
  const roots = [...rows.values()].filter((row) => !row.id || !childIds.has(row.id)).map(prune).filter((t): t is AiChatThread => !!t);
  for (const row of rows.values()) if (row.id && !visited.has(row.id)) { const fallback = prune(row); if (fallback) roots.push(fallback); }
  return roots;
}

export function threadContains(row: AiChatThread, id: string): boolean {
  return row.id === id || !!row.children?.some((child) => threadContains(child, id));
}

export function flattenLeaderThreads(rows: AiChatThread[]): AiChatThread[] {
  return rows.flatMap((row) => [...((row.handoffHistory || row.settledHistory) ? [] : [row]), ...flattenLeaderThreads(row.children ?? [])]);
}

export function parentOfBranch(branch: LeaderBranch) {
  return { engine: branch.parentEngine, sessionId: branch.parentSessionId, workspacePath: parentWorkspacePath(branch) };
}
