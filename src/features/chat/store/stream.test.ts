// @vitest-environment node
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Message } from "@/lib/ipc";
import {
  appendToolMessage, applyStreamParts, bufferStreamPart, captureStreamRuntime, EMPTY_SESSION,
  restoreStreamRuntime, scheduleDeltaFlush, settleLiveRows, type BySessionSlice,
} from "./stream";

function harness() {
  let state: BySessionSlice = { bySession: { k: { ...EMPTY_SESSION, messages: [] } } };
  const set = (fn: (s: BySessionSlice) => Partial<BySessionSlice>) => {
    state = { ...state, ...fn(state) };
  };
  return {
    set,
    messages: () => state.bySession.k.messages,
    sessions: () => state.bySession,
  };
}

describe("appendToolMessage", () => {
  it("stores args on a new tool row", () => {
    const h = harness();
    appendToolMessage(h.set, "k", "Read", null, "src/a.ts", null, { file_path: "src/a.ts" });
    expect(h.messages()).toHaveLength(1);
    expect(h.messages()[0]).toMatchObject({
      role: "tool",
      text: "Read",
      path: "src/a.ts",
      args: { file_path: "src/a.ts" },
    });
  });

  it("patches the oldest args-less tool row of the same name", () => {
    const h = harness();
    appendToolMessage(h.set, "k", "Read", null);
    appendToolMessage(h.set, "k", "Read", null);
    appendToolMessage(h.set, "k", "Read", null, "src/a.ts", null, { file_path: "src/a.ts" }, true);
    expect(h.messages()).toHaveLength(2);
    expect(h.messages()[0].args).toEqual({ file_path: "src/a.ts" });
    expect(h.messages()[0].path).toBe("src/a.ts");
    expect(h.messages()[1].args).toBeUndefined();
  });

  it("drops a patch when no matching args-less row exists", () => {
    const h = harness();
    appendToolMessage(h.set, "k", "Read", null, "src/a.ts", null, { file_path: "src/a.ts" });
    appendToolMessage(h.set, "k", "Read", null, "src/b.ts", null, { file_path: "src/b.ts" }, true);
    expect(h.messages()).toHaveLength(1);
    expect(h.messages()[0].path).toBe("src/a.ts");
  });

  it("stamps model and effort on assistant stream messages", () => {
    const out = applyStreamParts([], [{ kind: "delta", text: "hello" }], "gemini-3.8-flash", "high");
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({
      role: "assistant",
      text: "hello",
      model: "gemini-3.8-flash",
      effort: "high",
    });
  });
});

describe("applyStreamParts / settleLiveRows contract", () => {
  it("preserves immutable history, sequence and mixed-role order", () => {
    const original: Message[] = [
      Object.freeze({ seq: 1, role: "user", text: "question", ts: null }),
      Object.freeze({ seq: 2, role: "assistant", text: "start", live: true, ts: null }),
    ];
    Object.freeze(original);
    const result = applyStreamParts(original, [
      { kind: "delta", text: " one" },
      { kind: "thinking", text: "reason" },
      { kind: "thinking", text: " more" },
      { kind: "delta", text: "answer" },
    ], "model");
    // omp interleaves the channels within ONE assistant message, so the
    // trailing delta folds back into the earlier live assistant row,
    // skipping the live thinking row — text stays one continuous document.
    expect(result.map((m) => [m.seq, m.role, m.text])).toEqual([
      [1, "user", "question"],
      [2, "assistant", "start oneanswer"],
      [3, "thinking", "reason more"],
    ]);
    expect(original[1].text).toBe("start");
    expect(result[0]).toBe(original[0]);
  });

  it("returns the original array for empty or textless parts", () => {
    const original: Message[] = [Object.freeze({ seq: 1, role: "user", text: "question", ts: null })];
    expect(applyStreamParts(original, [], null)).toBe(original);
    expect(applyStreamParts(original, [{ kind: "delta", text: "" }], null)).toBe(original);
  });

  it("settleLiveRows clears every live flag", () => {
    const result = applyStreamParts([], [{ kind: "delta", text: "hello" }], null);
    expect(settleLiveRows(result).every((m) => !m.live)).toBe(true);
  });
});

describe("stream flush scheduling", () => {
  function controlFrames() {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
    return frames;
  }

  afterEach(() => {
    restoreStreamRuntime({ routes: [], activity: [], pending: [] });
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("prioritizes the selected conversation and yields with background work still queued", () => {
    const frames = controlFrames();
    const h = harness();
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (now += 10));
    for (const key of ["one", "two", "three", "active"]) {
      bufferStreamPart(key, "delta", key, null);
    }
    scheduleDeltaFlush(h.set, () => "active");
    frames.shift()!(0);
    expect(Object.keys(h.sessions()).slice(1, 2)).toEqual(["active"]);
    expect(captureStreamRuntime().pending.length).toBeGreaterThan(0);
    // Another foreground delta must not starve the oldest pending background session.
    bufferStreamPart("active", "delta", " again", null);
    for (const frame of frames.splice(0)) frame(16);
    expect(h.sessions().active.messages[0].text).toBe("active again");
    expect(h.sessions().one.messages[0].text).toBe("one");
    for (let step = 0; step < 4 && frames.length; step++) frames.shift()!(32 + 16 * step);
    expect(captureStreamRuntime().pending).toEqual([]);
    expect(h.sessions().three.messages[0].text).toBe("three");
  });

  it("keeps tool boundaries and exact Unicode text when the fallback timer drains the queue", () => {
    controlFrames();
    const h = harness();
    bufferStreamPart("k", "delta", "你好👩‍🚀", null);
    scheduleDeltaFlush(h.set, () => null);
    appendToolMessage(h.set, "k", "Read", null);
    bufferStreamPart("k", "delta", "完整输出😀", null);
    vi.runOnlyPendingTimers();
    expect(h.messages().map(message => [message.role, message.text])).toEqual([
      ["assistant", "你好👩‍🚀"], ["tool", "Read"], ["assistant", "完整输出😀"],
    ]);
  });
});
