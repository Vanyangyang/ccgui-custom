import type { HostChatTarget } from "@ccgui/plugin-sdk";
import { useChatStore, sessionKey } from "./store";
import { HostChatBusyError, type ChatStore } from "./store/types";
import { codexSteerBlocker, hasOpenCard, liveFollowUpBlocker } from "./store/live-follow-up";
import { resolveSessionModel, resolveSessionEffort, resolveSessionProvider } from "./store/stream";
import { sameParticipant } from "@/features/plugins/runtime/chat-inbox";
import { TaskPreSpawnError } from "@/features/plugins/runtime/task-facade";
import {
  MAX_AUTO_PREEMPTS_PER_ANCHOR,
  recordSuspendedTaskAnchor,
  usePeerThreadStore,
} from "./peer-reply-wakeup";

export interface PeerLiveDeliveryFacade {
  inspect(target: HostChatTarget): {
    status: "idle" | "busy" | "awaiting_permission";
    /** Mode A: zero-interrupt shared-turn live injection (Codex turn/steer, Claude waiting stdin). */
    canInterject: boolean;
    /** Mode B: quality-safe preemptive yield -> prioritized interjection -> automatic task resume
     *  (Claude running via non-destructive native Esc; AGY running with ZERO active background tasks). */
    canPreempt?: boolean;
    preemptReason?: "claude_running_esc" | "agy_no_bg_tasks";
    runId: string | null;
    deliveryMode: "steer" | "live" | null;
  } | null;
  deliver(
    target: HostChatTarget,
    prompt: string,
    expectedRunId: string,
    beforeDelivery: (delivery: "steer" | "live", runId: string) => Promise<void>,
  ): Promise<{ delivery: "steer" | "live"; runId: string }>;
  /** Quality-safe preemptive yield: records original task anchor with autoResume=true and yields
   *  the current turn without killing Claude processes/background tasks or AGY active background tasks. */
  preempt?(
    target: HostChatTarget,
    expectedRunId: string,
    interruptedByRequestId: string,
  ): Promise<boolean>;
}

/** Host-only quality-safe interjection adapter for peer messages (default ON except
 *  `intent="handoff"` / `"information"`).
 *  - Mode A (shared-turn live injection): Codex `turn/steer` and Claude `waiting` stdin.
 *  - Mode B (safe preemptive yield + auto-resume): Claude `running` (native Esc preserves
 *    process, background tasks, and hot cache) and AGY with ZERO active background tasks.
 *  - Quality red lines: never steps on open approval/question/plan cards, Stop/parked state,
 *    active computer-use, compaction/handoff, changed launch settings, active AGY background
 *    tasks, or user-queued rows. Cursor stays safely queued (no graceful turn/cancel RPC). */
export function createPeerLiveDelivery(
  deps: { store: { getState(): ChatStore } } = { store: useChatStore },
): PeerLiveDeliveryFacade {
  const ref = (target: HostChatTarget) => ({
    engine: target.engine,
    sessionId: target.nativeSessionId,
    workspacePath: target.workspacePath,
  });
  const tabOf = (state: ChatStore, target: HostChatTarget) =>
    state.openTabs.find(
      (tab) =>
        tab.engine === target.engine &&
        tab.sessionId === target.nativeSessionId &&
        tab.workspacePath === target.workspacePath,
    );
  const choices = (state: ChatStore, target: HostChatTarget) => {
    const tab = tabOf(state, target);
    if (!tab) throw new TaskPreSpawnError("Exact peer conversation is unavailable");
    const session = state.bySession[sessionKey(tab.engine, tab.sessionId, tab.workspacePath)];
    const model = resolveSessionModel(tab, session, state.models[tab.engine]);
    const effort = resolveSessionEffort(tab, session, state.efforts[tab.engine], state.models[tab.engine]);
    const providerId = resolveSessionProvider(tab, session, state.providers?.[tab.engine]);
    return { model, effort, providerId, permission: state.permission };
  };

  const inspect: PeerLiveDeliveryFacade["inspect"] = (target) => {
    const state = deps.store.getState();
    const tab = tabOf(state, target);
    const exact = ref(target);
    const key = sessionKey(target.engine, target.nativeSessionId, target.workspacePath);
    const session = state.bySession[key];
    if (
      !state.initialized ||
      !tab ||
      !session ||
      session.loading ||
      state.archivedSessionKeys[key] ||
      [...state.openTabs, ...state.sessions].some(
        (candidate) =>
          candidate.engine === target.engine &&
          candidate.sessionId === target.nativeSessionId &&
          !sameParticipant(candidate as typeof exact, exact),
      )
    ) {
      return null;
    }
    const awaiting = hasOpenCard(session);
    const status = awaiting ? "awaiting_permission" : session.streaming ? "busy" : "idle";
    const runId =
      target.engine === "codex"
        ? session.codexRunId ?? null
        : session.nativeTaskRunId ??
          (target.engine === "agy" && !session.throughput?.ended ? session.throughput?.runId ?? null : null);
    const stopped = session.interrupted || session.queueParked || Boolean(session.draftLaunching);

    let deliveryMode: "steer" | "live" | null = null;
    if (session.streaming && !stopped && !awaiting && runId) {
      if (target.engine === "codex" && !codexSteerBlocker(state, tab, session)) {
        deliveryMode = "steer";
      } else if (target.engine === "claude" && !liveFollowUpBlocker(state, tab, session)) {
        deliveryMode = "live";
      }
    }

    let canPreempt = false;
    let preemptReason: "claude_running_esc" | "agy_no_bg_tasks" | undefined;
    const existingAnchor = usePeerThreadStore.getState().suspendedAnchors[key];
    const preemptCount = existingAnchor?.preemptCount ?? 0;
    if (
      !deliveryMode &&
      session.streaming &&
      !stopped &&
      !awaiting &&
      !session.queue.length &&
      !session.activeComputerUse &&
      !session.handoff &&
      !session.compaction &&
      runId &&
      preemptCount < MAX_AUTO_PREEMPTS_PER_ANCHOR
    ) {
      if (target.engine === "claude" && !liveFollowUpBlocker(state, tab, session, { activity: "running" })) {
        canPreempt = true;
        preemptReason = "claude_running_esc";
      } else if (target.engine === "agy") {
        // AGY `session/cancel` carries `killBackgroundTasks: true`: never preempt when
        // background tasks are actively running, so session quality is preserved.
        const hasActiveBgTasks = Boolean(
          session.nativeTasks?.some((t) => t.status === "running" || t.status === "paused"),
        );
        if (!hasActiveBgTasks) {
          canPreempt = true;
          preemptReason = "agy_no_bg_tasks";
        }
      }
    }

    return {
      status,
      runId,
      deliveryMode,
      canInterject: deliveryMode !== null,
      canPreempt,
      ...(preemptReason ? { preemptReason } : {}),
    };
  };

  return {
    inspect,
    async deliver(target, prompt, expectedRunId, beforeDelivery) {
      const initial = inspect(target);
      if (!initial?.canInterject || !initial.runId || initial.runId !== expectedRunId) {
        throw new TaskPreSpawnError("Peer target is not at a safe live interjection boundary");
      }
      const frozen = choices(deps.store.getState(), target);
      const unchanged = () => JSON.stringify(choices(deps.store.getState(), target)) === JSON.stringify(frozen);
      const state = deps.store.getState();
      const tab = tabOf(state, target)!;
      const launch = {
        ...(frozen.model !== undefined ? { model: frozen.model } : {}),
        ...(frozen.effort !== undefined ? { effort: frozen.effort } : {}),
        ...(frozen.providerId !== undefined ? { providerId: frozen.providerId } : {}),
        defaultModel: state.models[tab.engine] || null,
        defaultEffort: state.efforts[tab.engine] ?? null,
        defaultProvider: state.providers?.[tab.engine] ?? null,
      };
      let received: { delivery: "steer" | "live"; runId: string } | undefined;
      try {
        await state.sendWhileBusy(
          prompt,
          [],
          {
            hostLaunch: launch,
            hostContinuation: {
              async beforeDelivery(delivery, runId) {
                if (delivery === "turn") {
                  throw new HostChatBusyError("Peer target left active turn before live interjection");
                }
                const admissible = () => {
                  const current = inspect(target);
                  return Boolean(
                    current?.canInterject &&
                      unchanged() &&
                      current.runId === runId &&
                      current.runId === expectedRunId,
                  );
                };
                if (!admissible()) throw new HostChatBusyError("Exact peer target changed before interjection");
                await beforeDelivery(delivery, runId);
                if (!admissible()) throw new HostChatBusyError("Exact peer target changed during interjection");
              },
              onReceived(delivery, runId) {
                if (delivery !== "turn") received = { delivery, runId };
              },
            },
          },
          tab,
        );
      } catch (error) {
        if (error instanceof HostChatBusyError) throw new TaskPreSpawnError(error.message);
        throw error;
      }
      if (!received) throw new Error("Peer live interjection outcome is uncertain; no automatic retry");
      return received;
    },
    async preempt(target, expectedRunId, interruptedByRequestId) {
      const initial = inspect(target);
      if (!initial?.canPreempt || !initial.runId || initial.runId !== expectedRunId) {
        throw new TaskPreSpawnError("Peer target is not at a safe preemptive interjection boundary");
      }
      const state = deps.store.getState();
      const tab = tabOf(state, target);
      if (!tab) throw new TaskPreSpawnError("Exact peer conversation is unavailable");
      const key = sessionKey(target.engine, target.nativeSessionId, target.workspacePath);
      const previousAnchor = usePeerThreadStore.getState().suspendedAnchors[key];
      recordSuspendedTaskAnchor(
        { engine: target.engine, sessionId: target.nativeSessionId, workspacePath: target.workspacePath },
        interruptedByRequestId,
        deps.store,
        { autoResume: true, backgroundTasksTerminated: false, activeInterjectionId: interruptedByRequestId },
      );
      try {
        await state.prepareImmediateFollowUp(tab, expectedRunId);
        return true;
      } catch (error) {
        if (previousAnchor) {
          usePeerThreadStore.getState().setSuspendedAnchor(previousAnchor);
        } else {
          usePeerThreadStore.getState().clearSuspendedAnchor(key);
        }
        if (error instanceof HostChatBusyError) throw new TaskPreSpawnError(error.message);
        throw error;
      }
    },
  };
}
