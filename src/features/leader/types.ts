export interface LeaderIdentity {
  engine: string;
  sessionId: string;
  workspacePath: string;
}

export interface LeaderBranch {
  id: string;
  parentEngine: string;
  parentSessionId: string;
  workspacePath: string;
  engine: string;
  sessionId: string | null;
  title: string;
  task: string;
  model: string | null;
  effort: string | null;
  runId: string | null;
  state: "starting" | "running" | "waiting" | "completed" | "failed" | "stopped" | "unknown" | "reclaiming" | "reclaimed";
  createdAt: number;
  updatedAt: number;
  lastActivityAt: number;
  deadlineAt: number;
  expired: boolean;
  result: string;
  resultTruncated: boolean;
  error: string | null;
}

export interface LeaderSnapshot {
  leaders: LeaderIdentity[];
  branches: LeaderBranch[];
}

export function isDirectChild(branch: LeaderBranch, parent: LeaderIdentity) {
  return branch.parentEngine === parent.engine && branch.parentSessionId === parent.sessionId
    && branch.workspacePath === parent.workspacePath;
}

export function sameIdentity(a: LeaderIdentity, b: LeaderIdentity) {
  return a.engine === b.engine && a.sessionId === b.sessionId && a.workspacePath === b.workspacePath;
}
