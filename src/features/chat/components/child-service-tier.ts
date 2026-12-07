import type { LeaderBranch } from "@/features/leader/types";
import { sameLeaderWorkspace } from "@/features/leader/workspace-path";
import type { ComposerPermission } from "@/components/application/ai-chat/permission-menu";

let leaderBranchesReader: () => readonly LeaderBranch[] = () => [];
let branchPermissionReader: (id: string) => ComposerPermission | undefined = () => undefined;

/** Register the active collaboration branch reader without introducing a store import cycle. */
export function registerLeaderBranchesReader(
  reader: () => readonly LeaderBranch[],
  permissionReader: (id: string) => ComposerPermission | undefined = () => undefined,
): void {
  leaderBranchesReader = reader;
  branchPermissionReader = permissionReader;
}

/** Read the latest registered collaboration branches, returning empty before leader store initializes. */
export function getRegisteredLeaderBranches(): readonly LeaderBranch[] {
  return leaderBranchesReader();
}

type SessionIdentity = { engine: string; sessionId: string | null; workspacePath: string };

export function findManagedBranch(
  branches: readonly LeaderBranch[],
  active: SessionIdentity | null,
): LeaderBranch | undefined {
  if (!active?.sessionId) return undefined;
  return branches.find((branch) =>
    branch.state !== "reclaimed" && branch.engine === active.engine && branch.sessionId === active.sessionId
    && sameLeaderWorkspace(branch.workspacePath, active.workspacePath));
}

export function getRegisteredBranchPermission(active: SessionIdentity): ComposerPermission | undefined {
  const branch = findManagedBranch(leaderBranchesReader(), active);
  return branch ? branchPermissionReader(branch.id) : undefined;
}

export function isManagedCodexChild(branches: readonly LeaderBranch[], active: SessionIdentity | null): boolean {
  return active?.engine === "codex" && !!findManagedBranch(branches, active);
}
