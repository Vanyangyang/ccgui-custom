import { afterEach, describe, expect, it, vi } from "vitest";
import { performanceRecorder } from "./performance-diagnostics";
import { performanceMonitorCapabilities, startPerformanceMonitor } from "./performance-monitor";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("performance monitor lifecycle", () => {
  it("records input phases for browser-reported slow events and discards late observations", () => {
    const observe = vi.fn(), disconnect = vi.fn();
    let notify!: (list: { getEntries(): unknown[] }) => void;
    vi.stubGlobal("PerformanceObserver", class {
      static supportedEntryTypes = ["event"];
      constructor(callback: typeof notify) { notify = callback; }
      observe = observe;
      disconnect = disconnect;
    });
    const duration = vi.spyOn(performanceRecorder, "duration");
    const stop = startPerformanceMonitor(() => ({ sessions: 0, messages: 0, streaming: 0 }));
    try {
      expect(performanceMonitorCapabilities().eventTimingSupported).toBe(true);
      expect(observe).toHaveBeenCalledWith({ type: "event", durationThreshold: 104 });
      const list = { getEntries: () => [
        { name: "keydown", startTime: 10, processingStart: 3010, processingEnd: 3050, duration: 3200, target: "private" },
        { name: "pointermove", startTime: 10, processingStart: 4020 },
      ] };
      notify(list);
      expect(duration.mock.calls).toEqual([
        ["inputQueueDelay", 3000], ["inputProcessing", 40],
        ["inputPresentationDelay", 160], ["inputToNextPaint", 3200],
      ]);
      const sample = performanceRecorder.sample(Date.now(), false);
      expect(sample?.slowestInput).toEqual({
        startedAtMs: Math.floor(performance.timeOrigin + 10),
        queueMs: 3000, processingMs: 40, presentationMs: 160, totalMs: 3200,
      });
      expect(JSON.stringify(sample)).not.toContain("private");
      stop();
      notify(list);
      expect(duration).toHaveBeenCalledTimes(4);
      expect(disconnect).toHaveBeenCalledTimes(1);
    } finally { stop(); }
  });

  it("starts once, samples without UI subscribers, and cleans up", () => {
    vi.useFakeTimers();
    const sample = vi.spyOn(performanceRecorder, "sample");
    const context = vi.fn(() => ({ sessions: 1, messages: 500, streaming: 1 }));
    const checkpoint = vi.fn();
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const stop = startPerformanceMonitor(context, checkpoint);
    expect(startPerformanceMonitor(context)).toBe(stop);
    for (let tick = 0; tick < 5; tick++) {
      now += 1000;
      vi.advanceTimersByTime(1000);
    }
    expect(sample).toHaveBeenCalledTimes(1);
    expect(checkpoint).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      at: expect.any(Number),
      contextAvailable: true,
      context: expect.objectContaining({ streaming: 1, messages: 500 }),
    }));
    expect(context).toHaveBeenCalledTimes(1);
    expect(performanceMonitorCapabilities().running).toBe(true);
    stop();
    stop();
    now += 5000;
    vi.advanceTimersByTime(5000);
    expect(sample).toHaveBeenCalledTimes(1);
    expect(checkpoint).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
    expect(performanceMonitorCapabilities().running).toBe(false);
  });

  it("survives unavailable context and missing Long Tasks support", () => {
    vi.useFakeTimers();
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const stop = startPerformanceMonitor(() => { throw new Error("sensitive context"); });
    now = 5000;
    expect(() => vi.advanceTimersByTime(1000)).not.toThrow();
    expect(JSON.stringify(performanceRecorder.snapshot())).not.toContain("sensitive");
    stop();
  });

  it("sends a hidden checkpoint before background timer throttling", () => {
    vi.useFakeTimers();
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const checkpoint = vi.fn();
    const context = vi.fn(() => ({ sessions: 0, messages: 0, streaming: 0 }));
    const stop = startPerformanceMonitor(context, checkpoint);
    try {
      document.dispatchEvent(new Event("visibilitychange"));
      expect(checkpoint).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ hidden: true, contextAvailable: false }));
      expect(context).not.toHaveBeenCalled();
    } finally { stop(); }
  });
});
