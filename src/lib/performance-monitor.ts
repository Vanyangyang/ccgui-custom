import { performanceRecorder, type PerformanceContext, type RendererSample } from "./performance-diagnostics";

let stopMonitor: (() => void) | undefined;
let longTasksSupported = false;
let eventTimingSupported = false;

export function performanceMonitorCapabilities() {
  return { running: Boolean(stopMonitor), longTasksSupported, eventTimingSupported };
}

export function startPerformanceMonitor(
  context: () => PerformanceContext,
  checkpoint?: (sample: RendererSample) => void,
) {
  if (stopMonitor) return stopMonitor;
  let active = true;
  let sampledAt = performance.now();
  performanceRecorder.heartbeat(sampledAt, document.hidden);
  const capture = (now: number, counts?: PerformanceContext) => {
    const sample = performanceRecorder.sample(Date.now(), document.hidden, counts);
    sampledAt = now;
    if (sample) checkpoint?.(sample);
  };
  const visibility = () => {
    const now = performance.now();
    performanceRecorder.heartbeat(now, true);
    // Tell the native watchdog before background timer throttling takes effect.
    if (checkpoint && document.hidden) capture(now);
  };
  document.addEventListener("visibilitychange", visibility);
  const timer = window.setInterval(() => {
    const now = performance.now();
    performanceRecorder.heartbeat(now, document.hidden);
    if (now - sampledAt >= 5000) {
      let counts: PerformanceContext | undefined;
      try { counts = context(); } catch { counts = undefined; }
      capture(now, counts);
    }
  }, 1000);
  let observer: PerformanceObserver | undefined;
  longTasksSupported = false;
  if (typeof PerformanceObserver !== "undefined" && PerformanceObserver.supportedEntryTypes?.includes("longtask")) {
    try {
      observer = new PerformanceObserver((list) => {
        if (!active) return;
        for (const entry of list.getEntries()) performanceRecorder.duration("longTask", entry.duration);
      });
      observer.observe({ entryTypes: ["longtask"] });
      longTasksSupported = true;
    } catch { observer?.disconnect(); }
  }
  let inputObserver: PerformanceObserver | undefined;
  eventTimingSupported = false;
  if (typeof PerformanceObserver !== "undefined" && PerformanceObserver.supportedEntryTypes?.includes("event")) {
    try {
      inputObserver = new PerformanceObserver(list => {
        if (!active) return;
        for (const entry of list.getEntries()) {
          if (entry.name !== "keydown" && entry.name !== "pointerdown" && entry.name !== "click") continue;
          const { startTime, processingStart, processingEnd, duration } = entry as PerformanceEventTiming;
          const queueMs = processingStart - startTime;
          const processingMs = processingEnd - processingStart;
          const startedAtMs = Math.floor(performance.timeOrigin + startTime);
          if (!Number.isFinite(processingMs) || processingMs < 0 || !Number.isFinite(duration) || duration < 0 || !Number.isFinite(startedAtMs)) {
            performanceRecorder.duration("inputQueueDelay", queueMs);
            continue;
          }
          // Event Timing rounds duration. A rounded result must never make presentation time negative.
          const presentationMs = Math.max(0, duration - queueMs - processingMs);
          performanceRecorder.input({ startedAtMs, queueMs, processingMs, presentationMs, totalMs: queueMs + processingMs + presentationMs });
        }
      });
      const slowInputEvents = { type: "event", durationThreshold: 104 };
      inputObserver.observe(slowInputEvents);
      eventTimingSupported = true;
    } catch { inputObserver?.disconnect(); }
  }
  const stop = () => {
    if (stopMonitor !== stop) return;
    active = false;
    window.clearInterval(timer);
    document.removeEventListener("visibilitychange", visibility);
    observer?.disconnect();
    inputObserver?.disconnect();
    stopMonitor = undefined;
  };
  stopMonitor = stop;
  return stop;
}
