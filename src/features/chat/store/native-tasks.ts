import type { NativeTask } from "@/lib/events";
import type { SessionState } from "./stream";

/** Replace the previous catalog at a run boundary; never carry running tasks
 * into a newer run or infer a terminal status from the parent's reply. */
export function beginNativeRun(session: SessionState, runId: string): Partial<SessionState> {
  if (session.nativeTaskRunId === runId) return {};
  return {
    nativeTaskRunId: runId,
    // The stop flag drops late events of `nativeTaskRunId` (the stopped run).
    // A run adopted without sendPrompt (leader child, remote client) is a new
    // run: its events must not be dropped on the strength of the old stop.
    interrupted: false,
    nativeTasks: undefined,
    nativeTaskSeq: undefined,
    nativeActivity: null,
    // Per-run live-CLI state never carries over: the launch settings, the
    // follow-up guard and a Stop's park belong to the process that is gone.
    liveLaunch: undefined,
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
    tasks.set(row.id, {
      id: row.id,
      kind: typeof row.kind === "string" ? row.kind : "unknown",
      description: typeof row.description === "string" ? row.description : row.id,
      status: typeof row.status === "string" && statuses.has(row.status)
        ? row.status as NativeTask["status"] : "unknown",
      ...(typeof row.toolUseId === "string" ? { toolUseId: row.toolUseId } : {}),
      ...(typeof row.summary === "string" ? { summary: row.summary } : {}),
      ...(typeof row.progress === "string" ? { progress: row.progress } : {}),
      ...(typeof row.background === "boolean" ? { background: row.background } : {}),
      ...(typeof row.ambient === "boolean" ? { ambient: row.ambient } : {}),
    });
  }
  return [...tasks.values()];
}
