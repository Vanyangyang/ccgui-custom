import type { NativeTask, NativeTaskWorkflowStats } from "@/lib/events";
import type { NativeTaskStopResult } from "@/lib/ipc";
import { staleAcpContextUsage } from "../usage";
import { setNativeBackgroundActive, type BySessionSlice, type SessionState, type SetFn } from "./stream";

/** Engines that publish authoritative native `tasks` snapshots (`EngineEvent::Tasks`). */
export function supportsNativeTasks(engine: string): boolean {
  return engine === "claude" || engine === "agy";
}

/** Running non-ambient native tasks silent for >= 5 minutes surface a non-destructive stall warning. */
export const NATIVE_TASK_STALL_THRESHOLD_MS = 5 * 60_000;

function finiteEpochMs(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : undefined;
}

function finiteNonNegativeInt(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

function readWorkflowStats(value: unknown): NativeTaskWorkflowStats | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const raw = value as Record<string, unknown>;
  const totalAgents = finiteNonNegativeInt(raw.totalAgents);
  const completedAgents = finiteNonNegativeInt(raw.completedAgents);
  const failedAgents = finiteNonNegativeInt(raw.failedAgents);
  const runningAgents = finiteNonNegativeInt(raw.runningAgents);
  if (
    totalAgents === undefined ||
    completedAgents === undefined ||
    failedAgents === undefined ||
    runningAgents === undefined
  ) {
    return undefined;
  }
  const totalPhases = finiteNonNegativeInt(raw.totalPhases);
  const currentPhase = finiteNonNegativeInt(raw.currentPhase);
  const workflowName = typeof raw.workflowName === "string" && raw.workflowName.trim()
    ? raw.workflowName.trim()
    : undefined;
  return {
    totalAgents,
    completedAgents,
    failedAgents,
    runningAgents,
    ...(totalPhases !== undefined ? { totalPhases } : {}),
    ...(currentPhase !== undefined ? { currentPhase } : {}),
    ...(typeof raw.rateLimited === "boolean" ? { rateLimited: raw.rateLimited } : {}),
    ...(workflowName ? { workflowName } : {}),
  };
}

/** Within one run, a task id denotes one execution. A confirmed terminal from
 * an event or stop result must survive a delayed running/paused snapshot;
 * other incoming fields and statuses remain authoritative. */
export function mergeNativeTaskSnapshot(previous: NativeTask[] | undefined, incoming: NativeTask[]): NativeTask[] {
  if (!previous?.length) return incoming;
  const prevById = new Map(previous.map((task) => [task.id, task]));
  return incoming.map((task) => {
    const prev = prevById.get(task.id);
    if (!prev) return task;
    const preservedStatus =
      (prev.status === "completed" || prev.status === "failed" || prev.status === "stopped") &&
      (task.status === "running" || task.status === "paused")
        ? prev.status
        : undefined;
    const preservedStartedAt = task.startedAt === undefined && prev.startedAt !== undefined
      ? prev.startedAt
      : undefined;
    const preservedWorkflowStats = task.workflowStats === undefined && prev.workflowStats !== undefined
      ? prev.workflowStats
      : undefined;
    if (!preservedStatus && preservedStartedAt === undefined && preservedWorkflowStats === undefined) return task;
    return {
      ...task,
      ...(preservedStatus ? { status: preservedStatus } : {}),
      ...(preservedStartedAt !== undefined ? { startedAt: preservedStartedAt } : {}),
      ...(preservedWorkflowStats !== undefined ? { workflowStats: preservedWorkflowStats } : {}),
    };
  });
}

/** ACK/accepted is not terminal evidence. Validate the transport boundary
 * against the task the caller requested, including unexpected older servers. */
export function readNativeTaskStopResult(data: unknown, taskId: string): NativeTaskStopResult | null {
  if (!data || typeof data !== "object") return null;
  const result = data as Record<string, unknown>;
  if (result.taskId !== taskId ||
    (result.status !== "completed" && result.status !== "failed" && result.status !== "stopped")) return null;
  return { taskId, status: result.status };
}

/** The stop response carries real native terminal evidence, so it also heals
 * a missing tasks event after a Web disconnect. Preserve every newer terminal
 * and all unrelated rows; this does not settle the overall run or its queue. */
export function applyConfirmedNativeTaskStop<T extends BySessionSlice>(
  set: SetFn<T>, key: string, runId: string, result: NativeTaskStopResult,
): void {
  set((state) => {
    const session = state.bySession[key];
    if (!session || session.nativeTaskRunId !== runId || !session.nativeTasks) return {};
    const index = session.nativeTasks.findIndex((task) => task.id === result.taskId &&
      (task.status === "running" || task.status === "paused"));
    if (index < 0) return {};
    const nativeTasks = session.nativeTasks.map((task, i) => i === index ? { ...task, status: result.status } : task);
    setNativeBackgroundActive(runId, session.nativeActivity === "requires_action" ||
      nativeTasks.some((task) => task.status === "running" && !task.ambient));
    return { bySession: { ...state.bySession, [key]: { ...session, nativeTasks } } } as Partial<T>;
  });
}

/** Replace the previous catalog at a run boundary; never carry running tasks
 * into a newer run or infer a terminal status from the parent's reply.
 * Keep an explicit empty catalog `[]` so native sessions stay in native task
 * mode across turns instead of falling back to heuristic message scanning. */
export function beginNativeRun(session: SessionState, runId: string): Partial<SessionState> {
  if (session.nativeTaskRunId === runId) return {};
  return {
    nativeTaskRunId: runId,
    usage: staleAcpContextUsage(session.usage),
    // The stop flag drops late events of `nativeTaskRunId` (the stopped run).
    // A run adopted without sendPrompt (leader child, remote client) is a new
    // run: its events must not be dropped on the strength of the old stop.
    interrupted: false,
    nativeTasks: [],
    nativeTaskSeq: undefined,
    nativeActivity: null,
    // Per-run live-CLI state never carries over: the launch settings, the
    // follow-up guard and a Stop's park belong to the process that is gone.
    liveLaunch: undefined,
    claudeUltracodeApplied: undefined,
    followUpAt: null,
    queueParked: false,
    interruptRequestedAt: null,
    lastInterruptAt: null,
    retiredNativeRunIds: session.nativeTaskRunId
      ? [...(session.retiredNativeRunIds ?? []), session.nativeTaskRunId].slice(-32)
      : session.retiredNativeRunIds,
  };
}

const statuses = new Set(["running", "paused", "completed", "failed", "stopped", "unknown"]);

/** A finite authoritative snapshot. Invalid entries are omitted, duplicate
 * IDs resolve to the last entry, and unfamiliar states stay visibly unknown. */
export function readNativeTasks(data: unknown): NativeTask[] | null {
  if (!data || typeof data !== "object" || !Array.isArray((data as { tasks?: unknown }).tasks)) return null;
  const tasks = new Map<string, NativeTask>();
  for (const value of (data as { tasks: unknown[] }).tasks) {
    if (!value || typeof value !== "object") continue;
    const row = value as Record<string, unknown>;
    if (typeof row.id !== "string" || !row.id.trim()) continue;
    const startedAt = finiteEpochMs(row.startedAt);
    const lastProgressAt = finiteEpochMs(row.lastProgressAt);
    const workflowStats = readWorkflowStats(row.workflowStats);
    tasks.set(row.id, {
      id: row.id,
      kind: typeof row.kind === "string" ? row.kind : "unknown",
      description: typeof row.description === "string" ? row.description : row.id,
      status: typeof row.status === "string" && statuses.has(row.status)
        ? row.status as NativeTask["status"] : "unknown",
      ...(typeof row.toolUseId === "string" ? { toolUseId: row.toolUseId } : {}),
      ...(typeof row.summary === "string" ? { summary: row.summary } : {}),
      ...(typeof row.progress === "string" ? { progress: row.progress } : {}),
      ...(workflowStats ? { workflowStats } : {}),
      ...(typeof row.background === "boolean" ? { background: row.background } : {}),
      ...(typeof row.ambient === "boolean" ? { ambient: row.ambient } : {}),
      ...(startedAt !== undefined ? { startedAt } : {}),
      ...(lastProgressAt !== undefined ? { lastProgressAt } : {}),
    });
  }
  return [...tasks.values()];
}
