import { useCallback, useEffect, useRef, useState } from "react";
import { ipc, type ClaudeQuotaSnapshot } from "@/lib/ipc";
import { isClaudeNativeProvider } from "../claude-quota";

const EMPTY: ClaudeQuotaSnapshot = { status: "unavailable", windows: {}, errorCode: "not_loaded" };

export function useClaudeQuota(engine: string, providerId: string | undefined, visible: boolean, workspacePath?: string) {
  const enabled = engine === "claude" && isClaudeNativeProvider(providerId) && !/^(wsl:|ssh:|\\\\wsl)/i.test(workspacePath ?? "");
  const [snapshot, setSnapshot] = useState<ClaudeQuotaSnapshot>(EMPTY);
  const [loading, setLoading] = useState(false);
  const generation = useRef(0);
  const inFlight = useRef(false);
  const mounted = useRef(true);
  const currentRoute = useRef({ engine, providerId, workspacePath });
  currentRoute.current = { engine, providerId, workspacePath };

  const refresh = useCallback(async (force = false) => {
    if (!enabled || inFlight.current) return;
    const route = { engine, providerId, workspacePath };
    const ticket = ++generation.current;
    inFlight.current = true;
    setLoading(true);
    try {
      const next = await ipc.claudeQuotaRead({ force, providerId, workspacePath });
      if (mounted.current && ticket === generation.current && currentRoute.current.engine === route.engine && currentRoute.current.providerId === route.providerId && currentRoute.current.workspacePath === route.workspacePath) setSnapshot(next);
    } catch {
      if (mounted.current && ticket === generation.current) {
        setSnapshot((previous) => ({ ...previous, status: previous.collectedAt ? "stale" : "unavailable", errorCode: "read_failed" }));
      }
    } finally {
      if (ticket === generation.current) {
        inFlight.current = false;
        if (mounted.current) setLoading(false);
      }
    }
  }, [engine, providerId, workspacePath, enabled]);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; generation.current++; };
  }, []);
  useEffect(() => {
    generation.current++;
    inFlight.current = false;
    setLoading(false);
    setSnapshot(EMPTY);
  }, [engine, providerId, workspacePath]);
  useEffect(() => {
    if (!enabled || !visible) return;
    void refresh();
    const focus = () => { void refresh(); };
    window.addEventListener("focus", focus);
    // Reads share the native cache; the API's own cooldown prevents frequent calls.
    const timer = window.setInterval(focus, 60_000);
    return () => { window.removeEventListener("focus", focus); window.clearInterval(timer); };
  }, [enabled, visible, refresh]);
  return { enabled, snapshot: enabled ? snapshot : undefined, loading, refresh };
}
