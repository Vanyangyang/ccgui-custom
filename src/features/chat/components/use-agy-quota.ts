import { useCallback, useEffect, useRef, useState } from "react";
import { ipc, type AgyQuotaSnapshot } from "@/lib/ipc";
import { listenAgyQuotaChanged } from "@/lib/events";
import { CLI_CONFIG_CHANGED_EVENT } from "@/features/settings/providers";
import { QUOTA_STALE_AGE, isNativeSubscriptionProvider, quotaReadFailed } from "../subscription-quota";
import { validAgyQuotaSnapshot } from "../agy-quota";

const EMPTY: AgyQuotaSnapshot = { status: "unavailable", groups: [], errorCode: "not_loaded" };
const READ_TIMEOUT_MS = 40_000;
/** Auto-refresh visible sessions when the shared sample is >= 5 minutes old or a reset boundary passed. */
const AUTO_REFRESH_AGE_SECONDS = 300;
const AUTO_ATTEMPT_MIN_GAP_MS = 60_000;
const SKIP_AUTO_ERRORS = new Set([
  "auth_missing",
  "auth_invalid",
  "auth_expired",
  "unsupported_auth_context",
  "custom_channel",
  "engine_disabled",
  "workspace_unavailable",
  "cli_unavailable",
  "cli_version_unavailable",
  "slash_unexpanded",
  "probe_requires_manual",
  "quota_forbidden",
]);

function needsAutoRefresh(snapshot: AgyQuotaSnapshot, now: number): boolean {
  if (snapshot.errorCode && SKIP_AUTO_ERRORS.has(snapshot.errorCode)) return false;
  const valid = validAgyQuotaSnapshot(snapshot, now);
  if (valid.groups.length === 0) return true;
  if (valid.collectedAt === undefined || now - valid.collectedAt >= AUTO_REFRESH_AGE_SECONDS) {
    return true;
  }
  return valid.groups.some(group =>
    Object.values(group.windows).some(window => window?.resetsAt !== undefined && window.resetsAt <= now),
  );
}

export function useAgyQuota(engine: string, providerId: string | undefined, workspacePath?: string) {
  const enabled = engine === "agy" && isNativeSubscriptionProvider(providerId) && !/^(wsl:|ssh:|\\\\wsl)/i.test(workspacePath ?? "");
  const route = JSON.stringify([engine, providerId, workspacePath]);
  const currentRoute = useRef(route);
  currentRoute.current = route;
  const request = useRef<{ route: string; refresh: () => Promise<void> }>();
  const [state, setState] = useState({ route, enabled, snapshot: EMPTY, loading: false });
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    let disposed = false, subscribed = false;
    let generation = 0;
    let pending: Promise<void> | undefined;
    let pendingCacheOnly = true;
    let pendingManual = false;
    let latestSnapshot: AgyQuotaSnapshot = EMPTY;
    let lastAutoAttemptAt = 0;
    let queued: "cache" | "active" | "manual" | undefined;
    let unlisten: (() => void) | undefined;
    let configTimer: number | undefined;
    let readTimer: number | undefined;
    const current = () => !disposed && currentRoute.current === route;
    const visible = () => document.visibilityState !== "hidden";
    if (!enabled) {
      request.current = undefined;
      setState({ route, enabled: false, snapshot: EMPTY, loading: false });
      return;
    }
    // Switching between local AGY conversations keeps the shared account snapshot
    // visible without flashing blanks while confirming against the backend cache.
    setState(previous => ({
      route,
      enabled: true,
      snapshot: previous.enabled ? previous.snapshot : EMPTY,
      loading: false,
    }));
    // Startup reads the shared account cache and bootstraps once when uncached.
    // Subsequent visible focus/visibility/minute checks stay cache-only unless
    // the shared snapshot is >= 5 minutes old or a reset window just elapsed.
    // Clicking refresh performs a manual CLI read; native events stay cache-only.
    const read = (cacheOnly = true, manual = false): Promise<void> => {
      if (!current() || !subscribed || (!cacheOnly && !visible())) return Promise.resolve();
      if (pending) {
        // Native change events during a query require one subsequent cache read.
        // A click during an automatic query still needs its own manual read.
        if (manual && !pendingManual) queued = "manual";
        else if (cacheOnly && !queued) queued = "cache";
        else if (!cacheOnly && pendingCacheOnly && queued !== "manual") queued = "active";
        return pending;
      }
      const startedGeneration = generation;
      pendingCacheOnly = cacheOnly;
      pendingManual = manual;
      if (!cacheOnly && !manual) lastAutoAttemptAt = Date.now();
      if (manual) setState(previous => ({ ...previous, loading: true }));
      pending = (async () => {
        try {
          const result = await Promise.race([
            ipc.agyQuotaRead({ cacheOnly, force: manual, providerId, workspacePath }),
            new Promise<never>((_, reject) => {
              readTimer = window.setTimeout(() => reject(new Error("AGY quota read timed out")), READ_TIMEOUT_MS);
            }),
          ]);
          const snapshot = result;
          if (current() && generation === startedGeneration) {
            latestSnapshot = snapshot;
            setNow(Date.now() / 1000);
            setState({ route, enabled: true, snapshot, loading: false });
          }
        } catch {
          if (current() && generation === startedGeneration) {
            setState(previous => {
              const failed = quotaReadFailed(previous.snapshot, EMPTY);
              latestSnapshot = failed;
              return { route, enabled: true, snapshot: failed, loading: false };
            });
          }
        } finally {
          window.clearTimeout(readTimer);
          pending = undefined;
          if (current()) {
            setState(previous => ({ ...previous, loading: false }));
            const next = queued; queued = undefined;
            if (next === "manual") await read(false, true);
            else if (next === "active") await read(false);
            else if (next === "cache") await read(true);
          }
        }
      })();
      return pending;
    };
    request.current = { route, refresh: () => read(false, true) };
    const cacheChanged = () => { if (current()) { setNow(Date.now() / 1000); void read(true); } };
    const checkFreshness = async () => {
      if (!current()) return;
      setNow(Date.now() / 1000);
      await read(true);
      if (!current() || !visible()) return;
      const nowMs = Date.now();
      const canAutoAttempt = lastAutoAttemptAt === 0 || nowMs - lastAutoAttemptAt >= AUTO_ATTEMPT_MIN_GAP_MS;
      if (canAutoAttempt && needsAutoRefresh(latestSnapshot, nowMs / 1000)) {
        void read(false);
      }
    };
    const handleVisibilityOrFocus = () => {
      if (!current() || !visible()) return;
      void checkFreshness();
    };
    const handlePoll = () => {
      if (!current()) return;
      if (visible()) void checkFreshness();
      else cacheChanged();
    };
    const configChanged = () => {
      generation++;
      latestSnapshot = EMPTY;
      lastAutoAttemptAt = 0;
      setState({ route, enabled: true, snapshot: EMPTY, loading: false });
      window.clearTimeout(configTimer);
      configTimer = window.setTimeout(() => {
        if (!current()) return;
        if (pending && visible()) { if (queued !== "manual") queued = "active"; }
        else if (visible()) void checkFreshness();
        else void read(true);
      }, 250);
    };
    void listenAgyQuotaChanged(cacheChanged).then(stop => {
      if (!current()) { stop(); return; }
      unlisten = stop; subscribed = true; void checkFreshness();
    }).catch(() => { if (current()) { subscribed = true; void checkFreshness(); } });
    const pollTimer = window.setInterval(handlePoll, 60_000);
    window.addEventListener("focus", handleVisibilityOrFocus);
    document.addEventListener("visibilitychange", handleVisibilityOrFocus);
    window.addEventListener(CLI_CONFIG_CHANGED_EVENT, configChanged);
    return () => {
      disposed = true; unlisten?.();
      window.clearTimeout(configTimer); window.clearTimeout(readTimer);
      window.clearInterval(pollTimer);
      window.removeEventListener("focus", handleVisibilityOrFocus);
      document.removeEventListener("visibilitychange", handleVisibilityOrFocus);
      window.removeEventListener(CLI_CONFIG_CHANGED_EVENT, configChanged);
      if (request.current?.route === route) request.current = undefined;
    };
  }, [route, enabled, providerId, workspacePath]);

  const snapshot = enabled && state.route === route ? validAgyQuotaSnapshot(state.snapshot, now) : undefined;
  const deadlines = snapshot?.collectedAt && Number.isFinite(snapshot.collectedAt) && snapshot.collectedAt <= now
    ? [snapshot.collectedAt + QUOTA_STALE_AGE,
      ...snapshot.groups.flatMap(group => Object.values(group.windows).map(window => window?.resetsAt ?? 0))].filter(time => time > now) : [];
  const nextDeadline = deadlines.length ? Math.min(...deadlines) : undefined;
  useEffect(() => {
    if (nextDeadline === undefined) return;
    const timer = window.setTimeout(() => setNow(Date.now() / 1000), Math.max(1, nextDeadline * 1000 - Date.now()));
    return () => window.clearTimeout(timer);
  }, [nextDeadline]);
  const refresh = useCallback(async () => { if (request.current?.route === currentRoute.current) await request.current.refresh(); }, []);
  return { enabled, snapshot, now, loading: enabled && state.route === route && state.loading, refresh };
}
