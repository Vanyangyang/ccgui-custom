import { useEffect, useRef, useState } from "react";
import { workbenchApi, type ApiError, type ApiReply, type WorkbenchMutation, type MutationInput } from "./workbench-api";

const PENDING_KEY = "ccgui.spellcast.pending:v1";
function pendingId(): string | null {
  try { return localStorage.getItem(PENDING_KEY); } catch { return "storage_unavailable"; }
}

/** Preserve an uncertain write across navigation/reload. Never replay it automatically. */
export function useWorkbenchMutation(onApplied: () => void) {
  const [pending, setPending] = useState(pendingId);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(() => pending === "storage_unavailable" ? { code: "storage_unavailable", retryable: false, outcomeUnknown: true } : null);
  const running = useRef(false);
  const alive = useRef(false);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  async function settle(reply: ApiReply<unknown>) {
    if (!alive.current) return; // The retained ID can be checked by the next mounted view.
    if (reply.ok || !reply.error.outcomeUnknown) {
      try { localStorage.removeItem(PENDING_KEY); setPending(null); }
      catch { setError({ code: "storage_unavailable", retryable: false, outcomeUnknown: true }); return; }
    }
    setError(reply.ok ? null : reply.error);
    if (reply.ok) onApplied();
  }
  async function send(request: MutationInput) {
    if (running.current || pendingId()) return;
    const requestId = crypto.randomUUID();
    try { localStorage.setItem(PENDING_KEY, requestId); }
    catch { setError({ code: "storage_unavailable", retryable: false, outcomeUnknown: false }); return; }
    running.current = true; setBusy(true); setPending(requestId); setError(null);
    try { await settle(await workbenchApi.mutate({ ...request, requestId } as WorkbenchMutation)); }
    catch { if (alive.current) setError({ code: "outcome_unknown", retryable: false, outcomeUnknown: true, requestId }); }
    finally { running.current = false; if (alive.current) setBusy(false); }
  }
  async function check() {
    if (running.current || !pending || pending === "storage_unavailable") return;
    running.current = true; setBusy(true);
    try {
      const reply = await workbenchApi.read<unknown>({ op: "mutation_status", requestId: pending });
      // A missing receipt is not proof that a previously issued write never reached Spellcast.
      if (!reply.ok && ["not_found", "ledger_unavailable", "device_unauthorized", "disabled"].includes(reply.error.code)) {
        if (alive.current) setError({ code: "outcome_unknown", retryable: false, outcomeUnknown: true, requestId: pending });
      } else if (reply.ok || reply.error.requestId === pending) await settle(reply);
      else if (alive.current) setError({ ...reply.error, outcomeUnknown: true, requestId: pending });
    } catch { if (alive.current) setError({ code: "unavailable", retryable: true, outcomeUnknown: true, requestId: pending }); }
    finally { running.current = false; if (alive.current) setBusy(false); }
  }
  return { send, check, busy, pending, error, blocked: busy || Boolean(pending) };
}
