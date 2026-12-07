import { useCallback, useEffect, useRef, useState } from "react";
import { ipc, type CodexQuotaSnapshot } from "@/lib/ipc";
import { listenCodexQuotaChanged, listenTransportConnected } from "@/lib/events";
import { QUOTA_STALE_AGE, isNativeSubscriptionProvider, quotaReadFailed, validSubscriptionQuotaSnapshot } from "../subscription-quota";

const EMPTY: CodexQuotaSnapshot = { status: "unavailable", windows: {}, errorCode: "not_loaded" };
const STARTUP_RETRY_DELAY = 121_000; // Just beyond the native 120-second cooldown.
const AUTO_REFRESH_AGE_SECONDS = 300; // Refresh on user focus/return once sample is >= 5 min old.
const AUTO_REFRESH_MIN_GAP_MS = 120_000;
const RETRYABLE_STARTUP_ERRORS = new Set(["auth_metadata_unavailable", "cli_unavailable", "query_failed", "query_timeout", "read_failed"]);
const NON_AUTO_REFRESH_ERROR = /auth|provider|custom_channel|unsupported|protection_unavailable|cli_unavailable/;

function needsFocusRefresh(snapshot: CodexQuotaSnapshot, now: number): boolean {
  if (snapshot.errorCode && NON_AUTO_REFRESH_ERROR.test(snapshot.errorCode)) return false;
  const validated = validSubscriptionQuotaSnapshot(snapshot, now);
  if (validated.status === "unavailable" || validated.collectedAt === undefined) return false;
  if (now - validated.collectedAt >= AUTO_REFRESH_AGE_SECONDS) return true;
  return Object.values(validated.windows).some(
    window => window?.resetsAt !== undefined && window.resetsAt <= now,
  );
}

export function useCodexQuota(engine: string, providerId: string | undefined, workspacePath?: string) {
  const enabled = engine === "codex" && isNativeSubscriptionProvider(providerId) && !/^(wsl:|ssh:|\\\\wsl)/i.test(workspacePath ?? "");
  const route = JSON.stringify([engine, providerId, workspacePath]);
  const currentRoute = useRef(route);
  currentRoute.current = route;
  const request = useRef<{ route: string; refresh: () => Promise<void> }>();
  const [state, setState] = useState({ route, enabled, snapshot: EMPTY, loading: false });
  const [now, setNow] = useState(() => Date.now() / 1000);

  useEffect(() => {
    let disposed = false;
    let subscribed = false;
    let inFlight = false;
    let queued = false;
    let missingAttempted = false;
    let initialCacheRead = false;
    let loadMissing = false;
    let queuedStartupRetry = false;
    let startupRetryUsed = false;
    let startupRetryTimer: number | undefined;
    let latestSnapshot: CodexQuotaSnapshot = EMPTY;
    let lastActiveAttemptAt = 0;
    let unlisten: (() => void) | undefined;
    let unlistenConnected: (() => void) | undefined;
    const current = () => !disposed && currentRoute.current === route;
    const visible = () => document.visibilityState !== "hidden";
    if (!enabled) {
      request.current = undefined;
      setState({ route, enabled: false, snapshot: EMPTY, loading: false });
      return;
    }
    // Switching between local Codex conversations keeps the shared account snapshot
    // visible without flashing blanks while confirming against the backend cache.
    setState(previous => ({
      route,
      enabled: true,
      snapshot: previous.enabled ? previous.snapshot : EMPTY,
      loading: false,
    }));

    const read = async (cacheOnly = true, startup = false, silent = false): Promise<void> => {
      if (!current() || !subscribed) return;
      if (inFlight) { if (cacheOnly) queued = true; else if (startup) queuedStartupRetry = true; return; }
      inFlight = true;
      let retryStartup = false;
      if (!cacheOnly) lastActiveAttemptAt = Date.now();
      if (!silent) setState(previous => ({ ...previous, loading: true }));
      try {
        const snapshot = await ipc.codexQuotaRead({ cacheOnly, force: !cacheOnly, providerId, workspacePath });
        // Restore first, then revalidate an old/partial initial sample without
        // requiring the details popup. Later events/minute reads stay passive;
        // only a newly missing auth/config binding can bootstrap again.
        const initial = cacheOnly && !initialCacheRead;
        if (cacheOnly && snapshot.errorCode !== "auth_metadata_unavailable") initialCacheRead = true;
        const validated = validSubscriptionQuotaSnapshot(snapshot);
        const identityUnavailable = Boolean(snapshot.errorCode && /auth|provider|custom_channel/.test(snapshot.errorCode));
        const initialNeedsRefresh = initial && (validated.status === "stale"
          || (validated.status === "ready" && (!validated.windows.fiveHour || !validated.windows.sevenDay)));
        loadMissing = cacheOnly && !identityUnavailable && (initialNeedsRefresh || (snapshot.errorCode === "not_loaded" && !missingAttempted));
        if (loadMissing) missingAttempted = true;
        if (snapshot.status === "ready" || snapshot.status === "stale") missingAttempted = false;
        retryStartup = startup && !cacheOnly && Boolean(snapshot.errorCode && RETRYABLE_STARTUP_ERRORS.has(snapshot.errorCode));
        if (snapshot.status === "ready" && startupRetryTimer !== undefined) {
          window.clearTimeout(startupRetryTimer);
          startupRetryTimer = undefined;
        }
        if (current()) {
          latestSnapshot = snapshot;
          setNow(Date.now() / 1000);
          setState(previous => ({ route, enabled: true, snapshot, loading: !silent && previous.loading }));
        }
      } catch {
        retryStartup = startup && !cacheOnly;
        if (current()) setState(previous => {
          const failed = quotaReadFailed(previous.snapshot, EMPTY);
          latestSnapshot = failed;
          return { route, enabled: true, snapshot: failed, loading: !silent && previous.loading };
        });
      } finally {
        inFlight = false;
        if (current()) {
          setState(previous => ({ ...previous, loading: false }));
          if (retryStartup && !startupRetryUsed) {
            startupRetryUsed = true;
            startupRetryTimer = window.setTimeout(() => {
              startupRetryTimer = undefined;
              void read(false, true);
            }, STARTUP_RETRY_DELAY);
          }
          // Invalidation during a query needs a subsequent read of the newest cache.
          if (loadMissing) { loadMissing = false; queued = false; queuedStartupRetry = false; await read(false, true); }
          else if (queuedStartupRetry) { queuedStartupRetry = false; await read(false, true); }
          else if (queued) { queued = false; await read(); }
        }
      }
    };
    request.current = { route, refresh: () => read(false) };
    const refreshCache = () => { if (current()) { setNow(Date.now() / 1000); void read(); } };
    const handleFocusOrVisible = async () => {
      if (!current() || !visible()) return;
      setNow(Date.now() / 1000);
      await read(true);
      if (!current() || !visible()) return;
      const nowMs = Date.now();
      const cooldownElapsed = lastActiveAttemptAt === 0 || nowMs - lastActiveAttemptAt >= AUTO_REFRESH_MIN_GAP_MS;
      if (cooldownElapsed && needsFocusRefresh(latestSnapshot, nowMs / 1000)) {
        void read(false, false, true);
      }
    };
    void listenTransportConnected(refreshCache).then(stop => {
      if (!current()) { stop(); return; }
      unlistenConnected = stop;
    }).catch(() => {});
    // Subscribe before reading to avoid missing an update during mount.
    void listenCodexQuotaChanged(refreshCache).then(stop => {
      if (!current()) { stop(); return; }
      unlisten = stop;
      subscribed = true;
      refreshCache();
    }).catch(() => {
      if (current()) { subscribed = true; refreshCache(); }
    });
    window.addEventListener("focus", handleFocusOrVisible);
    document.addEventListener("visibilitychange", handleFocusOrVisible);
    const timer = window.setInterval(refreshCache, 60_000);
    return () => {
      disposed = true;
      unlisten?.();
      unlistenConnected?.();
      window.removeEventListener("focus", handleFocusOrVisible);
      document.removeEventListener("visibilitychange", handleFocusOrVisible);
      window.clearInterval(timer);
      if (startupRetryTimer !== undefined) window.clearTimeout(startupRetryTimer);
      if (request.current?.route === route) request.current = undefined;
    };
  }, [route, engine, providerId, workspacePath, enabled]);

  const snapshot = enabled && state.route === route ? validSubscriptionQuotaSnapshot(state.snapshot, now) : undefined;
  // Update stale/reset labels exactly between minute cache reads.
  const deadlines = snapshot?.collectedAt && Number.isFinite(snapshot.collectedAt) && snapshot.collectedAt <= now
    ? [snapshot.collectedAt + QUOTA_STALE_AGE,
      ...Object.values(snapshot.windows).map(window => window?.resetsAt ?? 0)].filter(time => time > now)
    : [];
  const nextDeadline = deadlines.length ? Math.min(...deadlines) : undefined;
  useEffect(() => {
    if (nextDeadline === undefined) return;
    const timer = window.setTimeout(() => setNow(Date.now() / 1000), Math.max(1, nextDeadline * 1000 - Date.now()));
    return () => window.clearTimeout(timer);
  }, [nextDeadline]);

  const refresh = useCallback(async () => {
    if (request.current?.route === currentRoute.current) await request.current.refresh();
  }, []);
  return { enabled, snapshot, now, loading: enabled && state.route === route && state.loading, refresh };
}
