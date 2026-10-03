import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { EngineEventPayload } from "@/lib/events";
import { ipc } from "@/lib/ipc";
import { sessionKey, useChatStore } from "./store";
import { EMPTY_SESSION, runRouting, untrackRun } from "./store/stream";
import { dropRunUsage, settledRuns } from "./store/engine-events";

/** Pins the interaction rule written in docs/ui-ux-spec.zh-CN.md (「Claude 原生
 *  后台任务」): while a native run is waiting for background tasks the composer
 *  keeps queueing, the queue leaves only at the final done/error, and both Stop
 *  and "send now" kill the run's process (and with it the background tasks). */

let deliver: ((events: EngineEventPayload[]) => void) | null = null;

vi.mock("@/lib/ipc", () => ({
  ipc: {
    listWorkspaces: vi.fn(async () => []),
    listSessions: vi.fn(async () => []),
    listArchivedSessions: vi.fn(async () => []),
    listEngines: vi.fn(async () => []),
    sendMessage: vi.fn(async () => ({ runId: `next-run-${++runCounter}`, sessionId: null })),
    interruptSession: vi.fn(async () => true),
    rememberSessionModel: vi.fn(async () => {}),
    loadSessionPage: vi.fn(async () => ({ messages: [], nextBefore: null })),
    getAppSettings: vi.fn(async () => ({})),
    updateAppSettings: vi.fn(async () => {}),
    rescanSessions: vi.fn(async () => {}),
    getCliConfig: vi.fn(async () => ({})),
    usageRecord: vi.fn(async () => {}),
    computerUseSetActive: vi.fn(async () => {}),
  },
}));

vi.mock("@/lib/events", () => ({
  listenEngineEvents: vi.fn(async (cb: (events: EngineEventPayload[]) => void) => {
    deliver = cb;
    return () => {};
  }),
  listenSessionsChanged: vi.fn(async () => () => {}),
  listenComputerUseEscape: vi.fn(async () => () => {}),
}));

const WS = "/tmp/ws";
const KEY = sessionKey("claude", "s-1", WS);
const TAB = { engine: "claude", sessionId: "s-1", workspacePath: WS };
const RUN = "native-wait-run";
let runCounter = 0;
let seq = 0;

const event = (kind: EngineEventPayload["kind"], data: unknown): EngineEventPayload => ({
  runId: RUN,
  sessionId: "s-1",
  engine: "claude",
  seq: ++seq,
  kind,
  data,
});
const task = { id: "bash-1", kind: "local_bash", description: "Build", status: "running" };

async function flush() {
  // sendPrompt reaches ipc.sendMessage before its first await.
  await Promise.resolve();
  await Promise.resolve();
}
const queueTexts = () => (useChatStore.getState().bySession[KEY]?.queue ?? []).map((q) => q.text);
const session = () => useChatStore.getState().bySession[KEY];

/** Reply finished, a background task still runs: the state the spec calls
 *  "waiting for background tasks". */
function enterWaiting() {
  deliver?.([
    event("tasks", { tasks: [task] }),
    event("delta", "Started the build."),
    event("turn_complete", { usage: { input_tokens: 10, output_tokens: 4 } }),
    event("activity", { state: "waiting" }),
  ]);
}

describe("composer while a native run waits for background tasks", () => {
  beforeAll(async () => {
    await useChatStore.getState().init();
  });

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    seq = 0;
    runRouting.clear();
    settledRuns.clear();
    untrackRun(RUN);
    dropRunUsage(RUN);
    useChatStore.setState({
      active: TAB,
      activeEngine: "claude",
      openTabs: [TAB],
      models: { claude: "claude-sonnet-4" },
      streamingByKey: {},
      bySession: {
        [KEY]: {
          ...EMPTY_SESSION,
          streaming: true,
          turnStartedAt: Date.now(),
          messages: [{ seq: 1, role: "user", text: "build", ts: null }],
        },
      },
    });
    runRouting.set(RUN, KEY);
  });

  it("stays busy after the reply, so a follow-up queues instead of sending", async () => {
    enterWaiting();
    expect(session().streaming).toBe(true);
    expect(session().nativeActivity).toBe("waiting");

    // What the composer's submit() does while streaming is true.
    useChatStore.getState().queueMessage("then deploy", [], undefined, TAB);
    await flush();

    expect(ipc.sendMessage).not.toHaveBeenCalled();
    expect(queueTexts()).toEqual(["then deploy"]);
  });

  it("releases the queue only at the final done, one message per settle", async () => {
    useChatStore.getState().queueMessage("then deploy", [], undefined, TAB);
    useChatStore.getState().queueMessage("and tag it", [], undefined, TAB);
    enterWaiting();
    // A second response of the same run (notification follow-up) still keeps it parked.
    deliver?.([
      event("activity", { state: "running" }),
      event("turn_complete", { usage: null }),
      event("activity", { state: "waiting" }),
    ]);
    await flush();
    expect(ipc.sendMessage).not.toHaveBeenCalled();
    expect(queueTexts()).toEqual(["then deploy", "and tag it"]);

    deliver?.([event("tasks", { tasks: [{ ...task, status: "completed" }] }), event("done", { usage: null })]);
    await flush();

    expect(ipc.sendMessage).toHaveBeenCalledTimes(1);
    expect(ipc.sendMessage).toHaveBeenCalledWith(expect.objectContaining({ prompt: "then deploy" }));
    expect(queueTexts()).toEqual(["and tag it"]);
  });

  it("releases the queue at a final error as well", async () => {
    useChatStore.getState().queueMessage("then deploy", [], undefined, TAB);
    enterWaiting();
    deliver?.([event("error", "native CLI exited")]);
    await flush();

    expect(ipc.sendMessage).toHaveBeenCalledWith(expect.objectContaining({ prompt: "then deploy" }));
    expect(queueTexts()).toEqual([]);
  });

  it('"send now" kills the waiting run, then sends that message', async () => {
    useChatStore.getState().queueMessage("then deploy", [], undefined, TAB);
    enterWaiting();
    const id = session().queue[0].id;

    await useChatStore.getState().sendQueuedNow(id);

    // Killing the run's process tree is what ends its background tasks.
    expect(ipc.interruptSession).toHaveBeenCalledWith(RUN);
    expect(ipc.sendMessage).toHaveBeenCalledWith(expect.objectContaining({ prompt: "then deploy" }));
    expect(queueTexts()).toEqual([]);
  });

  it("Stop kills the waiting run and parks the queue for a manual send", async () => {
    useChatStore.getState().queueMessage("then deploy", [], undefined, TAB);
    enterWaiting();

    await useChatStore.getState().interrupt(TAB);
    await flush();

    expect(ipc.interruptSession).toHaveBeenCalledWith(RUN);
    expect(session().streaming).toBe(false);
    expect(ipc.sendMessage).not.toHaveBeenCalled();
    expect(queueTexts()).toEqual(["then deploy"]);
  });
});
