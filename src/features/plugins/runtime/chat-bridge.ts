import type { Disposer, HostChatIdentity, HostChatTarget, HostChatSession, HostChatSubmission, HostChatReceipt, PluginContext } from "@ccgui/plugin-sdk";
import { listenEngineEvents, type EngineEventPayload } from "@/lib/events";
import { newId } from "@/lib/id";
import { isWeb } from "@/lib/transport";
import { HostChatBusyError } from "@/features/chat/store/types";
import type { PluginStorageBackend } from "./context";

/** Host-only seam: plugins see only the SDK facade, never the store. */
export interface HostChatFacade {
  current(): HostChatSession | null;
  inspect(target: HostChatTarget): HostChatSession | null;
  send(target: HostChatTarget, prompt: string, runId: string): Promise<{ runId: string; sessionId: string | null }>;
  subscribe(callback: () => void): Disposer;
  wasInterrupted(target: HostChatTarget): boolean;
  identity: HostChatIdentity;
}

export const HOST_CHAT_LEDGER_KEY = "__host_chat_requests_v1";
/** A document owns its durable ledger. Simultaneous desktop windows using the
 * same plugin cannot overwrite one another through the KV's get/set API.
 * A new document never loads/replays an old pinned source's records. */
export function hostChatLedgerKey(identity: HostChatFacade["identity"]): string {
  return `${HOST_CHAT_LEDGER_KEY}:${JSON.stringify([identity.clientInstanceId, identity.windowId])}`;
}
const MAX_TEXT = 65_536;
const MAX_REQUESTS = 512; // Never evict idempotency keys silently.
const terminal = new Set(["completed", "failed", "unknown"]);
const statuses = new Set(["queued", "received", "executing", "awaiting_permission", ...terminal]);
const interruptedResult: Partial<HostChatReceipt> = { status: "failed", error: "Original GUI turn was interrupted" };
const reservations = new Set<string>();
let desktopIdentity: HostChatFacade["identity"] | undefined;

function targetCopy(target: HostChatTarget): HostChatTarget {
  if (!target || target.client !== "ccgui" ||
    [target.engine, target.nativeSessionId, target.guiSessionId, target.workspacePath, target.clientInstanceId, target.windowId]
      .some((v) => typeof v !== "string" || !v.trim() || v.length > 4096) ||
    target.nativeSessionId !== target.guiSessionId ||
    (target.engine === "claude" && !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(target.nativeSessionId))) {
    throw new Error("Invalid exact host chat target");
  }
  return { client: "ccgui", engine: target.engine, nativeSessionId: target.nativeSessionId,
    guiSessionId: target.guiSessionId, workspacePath: target.workspacePath,
    clientInstanceId: target.clientInstanceId, windowId: target.windowId };
}
function targetKey(target: HostChatTarget): string { return JSON.stringify(targetCopy(target)); }
function copy(receipt: HostChatReceipt): HostChatReceipt { return { ...receipt, target: { ...receipt.target } }; }
function clip(text: string, limit: number): string {
  const prefix = text.slice(0, limit);
  // Do not end a bounded prefix in half of an emoji/non-BMP code point.
  return /[\uD800-\uDBFF]$/.test(prefix) ? prefix.slice(0, -1) : prefix;
}

/** Existing open, loaded conversations only: opening history is a separate,
 * explicit host action. Closed/unloaded targets cannot inherit global defaults. */
export async function desktopChatFacade(): Promise<HostChatFacade> {
  if (isWeb) throw new Error("host:chat is available only in the desktop host");
  desktopIdentity ??= { clientInstanceId: `ccgui-${newId()}`, windowId: `window-${newId()}` };
  const identity = desktopIdentity;
  const { useChatStore, sessionKey } = await import("@/features/chat/store");
  const inspect = (target: HostChatTarget): HostChatSession | null => {
    if (target.clientInstanceId !== identity.clientInstanceId || target.windowId !== identity.windowId) return null;
    const state = useChatStore.getState();
    const tab = state.openTabs.find((t) => t.engine === target.engine && t.sessionId === target.nativeSessionId && t.workspacePath === target.workspacePath);
    const key = sessionKey(target.engine, target.nativeSessionId, target.workspacePath);
    const session = state.bySession[key];
    if (!state.initialized || !tab || !session || session.loading || state.archivedSessionKeys[key]) return null;
    const awaiting = session.messages.some((m) => m.question?.status === "pending" || m.grant?.status === "pending" ||
      m.planReview?.status === "awaiting_review" || m.planReview?.status === "deferred" || m.planReview?.status === "submitting");
    return { ...target, status: awaiting ? "awaiting_permission" : session.streaming || session.queue.length ? "busy" : "idle" };
  };
  return {
    identity,
    inspect,
    current() {
      const active = useChatStore.getState().active;
      if (!active?.sessionId) return null;
      try { return inspect(targetCopy({ client: "ccgui", engine: active.engine, nativeSessionId: active.sessionId,
        guiSessionId: active.sessionId, workspacePath: active.workspacePath, ...identity })); }
      catch { return null; }
    },
    async send(target, prompt, runId) {
      const session = inspect(target);
      if (!session) throw new Error("Exact host chat target is no longer reachable");
      if (session.status !== "idle") throw new HostChatBusyError();
      const tab = useChatStore.getState().openTabs.find((t) => t.engine === target.engine && t.sessionId === target.nativeSessionId && t.workspacePath === target.workspacePath)!;
      let started: { runId: string; sessionId: string | null } | undefined;
      await useChatStore.getState().send(prompt, [], { requestedRunId: runId, onRunStarted: (result) => { started = result; } }, tab);
      if (!started) throw new Error("Native host chat spawn acknowledgement is unavailable");
      return started;
    },
    subscribe: (cb) => useChatStore.subscribe(cb),
    wasInterrupted: (target) => useChatStore.getState().bySession[sessionKey(target.engine, target.nativeSessionId, target.workspacePath)]?.interrupted === true,
  };
}

interface Entry { receipt: HostChatReceipt; prompt: string; fingerprint: string; lastSeq: number }
interface Ledger { version: 1; entries: Entry[] }
export interface HostChatBridgeDependencies {
  host?: () => Promise<HostChatFacade>;
  listen?: (callback: (events: EngineEventPayload[]) => void) => Promise<Disposer>;
  now?: () => number;
  runId?: () => string;
}

/** Persist-before-ack and persist-before-spawn fencing. A storage/transport
 * ambiguity stops automatic execution; this deliberately makes no exactly-once
 * claim. Serial ledger updates also isolate concurrent duplicate submissions. */
export function createHostChatBridge(pluginId: string, storage: PluginStorageBackend, deps: HostChatBridgeDependencies = {}):
  PluginContext["chat"] & { dispose: Disposer } {
  const now = deps.now ?? Date.now;
  const entries = new Map<string, Entry>();
  // Native events may finish before invoke resolves. Do not publish an
  // externally terminal receipt until the spawn ACK attests the frozen IDs.
  const acknowledgedRuns = new Set<string>();
  // Child-spawn ACKs (including resumed Claude) legitimately omit sessionId.
  // The reader's native session announcement/envelope supplies that proof;
  // never manufacture it from the requested target or current conversation.
  const sessionProvenRuns = new Set<string>();
  const pendingTerminals = new Map<string, Partial<HostChatReceipt>>();
  // The durable may-have-started fence is not public proof of a native start.
  const pendingStarts = new Map<string, HostChatReceipt["status"]>();
  const listeners = new Set<(receipt: HostChatReceipt) => void>();
  const disposers: Disposer[] = [];
  let host: HostChatFacade;
  let ledgerKey: string;
  let init: Promise<void> | undefined;
  let chain: Promise<unknown> = Promise.resolve();
  let disposed = false;
  let fenced = false;
  let kicking = false;
  let wakeRequested = false;

  const serial = <T>(fn: () => Promise<T>): Promise<T> => {
    const result = chain.then(fn);
    chain = result.catch(() => undefined);
    return result;
  };
  const visible = (receipt: HostChatReceipt) => copy({ ...receipt, status: pendingStarts.get(receipt.runId) ?? receipt.status });
  const emit = (receipt: HostChatReceipt) => {
    if (disposed) return;
    for (const cb of [...listeners]) {
      try { cb(visible(receipt)); } catch { console.error("[plugins] host chat receipt listener failed"); }
    }
  };
  const persist = () => storage.set(pluginId, ledgerKey,
    structuredClone({ version: 1, entries: [...entries.values()] } satisfies Ledger));
  const clearTerminal = (entry: Entry) => {
    if (!terminal.has(entry.receipt.status)) return;
    acknowledgedRuns.delete(entry.receipt.runId);
    sessionProvenRuns.delete(entry.receipt.runId);
    pendingTerminals.delete(entry.receipt.runId);
    pendingStarts.delete(entry.receipt.runId);
  };
  const change = async (entry: Entry, patch: Partial<HostChatReceipt>) => {
    if (disposed) return;
    entry.receipt = { ...entry.receipt, ...patch, updatedAt: now() };
    try { await persist(); }
    catch {
      fenced = true;
      entry.receipt = { ...entry.receipt, status: "unknown", error: "Host chat ledger update failed; execution will not be replayed", updatedAt: now() };
    }
    clearTerminal(entry);
    emit(entry.receipt);
  };
  const ensure = () => init ??= (async () => {
    if (disposed) throw new Error("Host chat bridge has been disposed");
    host = await (deps.host ?? desktopChatFacade)();
    ledgerKey = hostChatLedgerKey(host.identity);
    const off = await (deps.listen ?? listenEngineEvents)((events) => {
      void serial(async () => { await ensure(); if (!disposed) await onEvents(events); });
    });
    if (disposed) { off(); throw new Error("Host chat bridge has been disposed"); }
    disposers.push(off, host.subscribe(() => kick()));
    const loaded = await storage.get(pluginId, ledgerKey) as Ledger | null;
    if (loaded) {
      if (loaded.version !== 1 || !Array.isArray(loaded.entries) || loaded.entries.length > MAX_REQUESTS) throw new Error("Invalid host chat request ledger");
      for (const value of loaded.entries) {
        const target = targetCopy(value.receipt?.target);
        if (!validRequestId(value.receipt?.requestId) || typeof value.prompt !== "string" ||
          !statuses.has(value.receipt.status) || typeof value.receipt.runId !== "string" || !value.receipt.runId.startsWith("run-") ||
          !Number.isFinite(value.receipt.acceptedAt) || !Number.isFinite(value.receipt.updatedAt) || !Number.isInteger(value.lastSeq) ||
          value.fingerprint !== JSON.stringify([target, value.prompt]) || entries.has(value.receipt.requestId)) throw new Error("Invalid host chat request ledger");
        const entry = structuredClone(value);
        entry.receipt = { ...entry.receipt, target, text: entry.receipt.text === undefined ? undefined : clip(entry.receipt.text, MAX_TEXT),
          truncated: entry.receipt.truncated === true || (entry.receipt.text?.length ?? 0) > MAX_TEXT,
          error: entry.receipt.error === undefined ? undefined : clip(entry.receipt.error, 1024) };
        if (!terminal.has(entry.receipt.status)) {
          entry.receipt = { ...entry.receipt, status: "unknown", updatedAt: now(), error: "Restored nonterminal request has uncertain acceptance or execution; not replayed" };
        }
        entries.set(entry.receipt.requestId, entry);
      }
      await persist();
    }
    for (const entry of entries.values()) emit(entry.receipt);
    kick();
  })();

  function kick() {
    if (disposed || fenced) return;
    if (kicking) { wakeRequested = true; return; }
    kicking = true;
    // Do not await native spawn on the serial ledger chain: events may arrive
    // and even finish before the invoke resolves.
    void serial(async () => {
      await ensure();
      const blockedTargets = new Set<string>();
      for (const entry of entries.values()) {
        if (disposed || fenced) break;
        if (entry.receipt.status !== "queued" && entry.receipt.status !== "received") continue;
        const { target, runId } = entry.receipt;
        const key = targetKey(target);
        if (blockedTargets.has(key)) continue;
        blockedTargets.add(key);
        const session = host.inspect(target);
        if (!session || session.status !== "idle" || reservations.has(key)) continue;
        reservations.add(key);
        pendingStarts.set(runId, entry.receipt.status);
        await change(entry, { status: "executing" });
        if (disposed || fenced) { reservations.delete(key); continue; }
        // Revalidate after the durable write; never substitute active.
        if (!host.inspect(target)) {
          await change(entry, { status: "unknown", error: "Exact target became unreachable before native send" });
          reservations.delete(key);
          continue;
        }
        void host.send(target, entry.prompt, runId).then((result) => serial(async () => {
          if (disposed || terminal.has(entry.receipt.status)) return;
          if (result.runId !== runId || (result.sessionId !== null && result.sessionId !== target.nativeSessionId)) {
            await change(entry, { status: "unknown", error: `Native send ACK identity mismatch: ${clip(JSON.stringify({ actualRunId: result.runId, actualSessionId: result.sessionId }), 768)}` });
            return;
          }
          acknowledgedRuns.add(runId);
          if (result.sessionId === target.nativeSessionId) sessionProvenRuns.add(runId);
          if (!sessionProvenRuns.has(runId)) return;
          pendingStarts.delete(runId);
          const completion = pendingTerminals.get(runId);
          if (completion) await change(entry, completion);
          else await change(entry, { status: "executing" });
        }), (error: unknown) => serial(async () => {
          if (disposed || terminal.has(entry.receipt.status)) return;
          const busyBeforeStart = error instanceof HostChatBusyError && pendingStarts.has(runId);
          if (busyBeforeStart) pendingStarts.delete(runId);
          await change(entry, busyBeforeStart ? { status: "queued" } :
            { status: "unknown", error: "Native send failed without a conclusive execution acknowledgement; not replayed" });
        })).finally(() => { reservations.delete(key); kick(); });
      }
    }).catch(() => { fenced = true; }).finally(() => {
      kicking = false;
      if (wakeRequested) { wakeRequested = false; kick(); }
    });
  }

  async function onEvents(events: EngineEventPayload[]) {
    const changed = new Set<Entry>();
    const update = (entry: Entry, patch: Partial<HostChatReceipt>) => {
      entry.receipt = { ...entry.receipt, ...patch, updatedAt: now() };
      changed.add(entry);
    };
    const output = (entry: Entry, text: string) => {
      const combined = (entry.receipt.text ?? "") + text;
      update(entry, { status: "executing", text: entry.receipt.truncated ? entry.receipt.text : clip(combined, MAX_TEXT),
        truncated: entry.receipt.truncated === true || combined.length > MAX_TEXT });
    };
    const settle = (entry: Entry, result: Partial<HostChatReceipt>) => {
      if (acknowledgedRuns.has(entry.receipt.runId) && sessionProvenRuns.has(entry.receipt.runId)) update(entry, result);
      else pendingTerminals.set(entry.receipt.runId, result);
    };
    for (const event of events) {
      const entry = [...entries.values()].find((e) => e.receipt.runId === event.runId);
      if (!entry || terminal.has(entry.receipt.status) ||
        (entry.receipt.status !== "executing" && entry.receipt.status !== "awaiting_permission") ||
        event.engine !== entry.receipt.target.engine ||
        !Number.isInteger(event.seq) || event.seq <= entry.lastSeq) continue;
      if (event.kind === "session" && (event.data !== entry.receipt.target.nativeSessionId || event.sessionId !== entry.receipt.target.nativeSessionId)) {
        update(entry, { status: "unknown", error: "Native session announcement changed identity; target was not rebound" });
        continue;
      }
      if (event.sessionId !== entry.receipt.target.nativeSessionId || pendingTerminals.has(event.runId)) continue;
      entry.lastSeq = event.seq;
      sessionProvenRuns.add(event.runId);
      if (pendingStarts.delete(event.runId)) update(entry, { status: "executing" });
      const data = event.data;
      // The native chat protocol also carries plan-review events (the store's
      // wider ChatEngineEvent type); only their approval status is exposed.
      switch (event.kind as string) {
        case "delta":
          if (typeof data === "string") output(entry, data);
          break;
        case "message": {
          const message = data as { role?: string; text?: string } | null;
          if (message?.role === "assistant" && typeof message.text === "string") output(entry, message.text);
          break;
        }
        case "question": case "permission_denied":
          update(entry, { status: "awaiting_permission" }); break;
        case "plan_review": {
          const status = (data as { status?: string } | null)?.status;
          if (status === "awaiting_review" || status === "deferred" || status === "submitting") update(entry, { status: "awaiting_permission" });
          else if (status === "approved") update(entry, { status: "executing" });
          break;
        }
        case "question_settled":
          update(entry, { status: "executing" }); break;
        case "error":
          settle(entry, { status: "failed", error: typeof data === "string" ? clip(data, 1024) : "Native engine failed" }); break;
        case "turn_complete":
          // Stop that only interrupts the reply (the run lives on for its
          // background tasks) sets no store flag and never reaches a done for
          // this request, but to the requester it is the same stopped turn as a
          // kill. The event itself carries the proof; the target stays busy
          // until the run's final done like any other live run.
          if ((data as { interrupted?: unknown } | null)?.interrupted === true) settle(entry, interruptedResult);
          break;
        case "done":
          settle(entry, host.wasInterrupted(entry.receipt.target) ? interruptedResult : { status: "completed" });
          break;
      }
    }
    // One durable write per native batch, not one IPC write per text chunk.
    if (changed.size) {
      try { await persist(); }
      catch {
        fenced = true;
        for (const entry of changed) entry.receipt = { ...entry.receipt, status: "unknown", updatedAt: now(), error: "Host chat ledger update failed; execution will not be replayed" };
      }
      for (const entry of changed) { clearTerminal(entry); emit(entry.receipt); }
    }
    kick();
  }

  return {
    async identity() {
      await ensure();
      if (disposed) throw new Error("Host chat bridge has been disposed");
      return { clientInstanceId: host.identity.clientInstanceId, windowId: host.identity.windowId };
    },
    async current() { await ensure(); return disposed ? null : host.current(); },
    async inspect(target) { const exact = targetCopy(target); await ensure(); return disposed || exact.clientInstanceId !== host.identity.clientInstanceId || exact.windowId !== host.identity.windowId ? null : host.inspect(exact); },
    async submit(request: HostChatSubmission) {
      if (!validRequestId(request?.requestId) || typeof request.prompt !== "string" || !request.prompt.trim() || request.prompt.length > 131_072) throw new Error("Invalid host chat requestId or prompt");
      const target = targetCopy(request.target);
      const requestId = request.requestId;
      const prompt = request.prompt;
      const fingerprint = JSON.stringify([target, prompt]);
      await ensure();
      return serial(async () => {
        if (disposed) throw new Error("Host chat bridge has been disposed");
        if (target.clientInstanceId !== host.identity.clientInstanceId || target.windowId !== host.identity.windowId) throw new Error("Exact host chat target belongs to a different desktop document");
        const previous = entries.get(requestId);
        if (previous) {
          if (previous.fingerprint !== fingerprint) throw new Error("Host chat requestId already belongs to a different target or prompt");
          return visible(previous.receipt);
        }
        if (fenced) throw new Error("Host chat ledger is fenced after an ambiguous storage failure");
        const session = host.inspect(target);
        if (!session) throw new Error("Exact host chat target is unavailable (open, loaded native timeline required)");
        if (entries.size >= MAX_REQUESTS) throw new Error("Host chat request ledger capacity reached");
        const at = now();
        const entry: Entry = { prompt, fingerprint, lastSeq: -1, receipt: { requestId, target,
          runId: deps.runId?.() ?? `run-${newId()}`, status: session.status === "idle" ? "received" : "queued", acceptedAt: at, updatedAt: at } };
        entries.set(requestId, entry);
        try { await persist(); }
        catch { entries.delete(requestId); fenced = true; throw new Error("Host chat acceptance could not be persisted; no native send was started"); }
        emit(entry.receipt);
        kick();
        return visible(entry.receipt);
      });
    },
    async receipt(requestId) { await ensure(); return serial(async () => entries.has(requestId) ? visible(entries.get(requestId)!.receipt) : null); },
    onEvent(callback) {
      if (disposed) throw new Error("Host chat bridge has been disposed");
      listeners.add(callback);
      void ensure().catch(() => { console.error("[plugins] host chat receipt subscription unavailable"); });
      return () => { listeners.delete(callback); };
    },
    dispose() { disposed = true; listeners.clear(); acknowledgedRuns.clear(); sessionProvenRuns.clear(); pendingTerminals.clear(); pendingStarts.clear(); for (const off of disposers.splice(0)) off(); },
  };
}

function validRequestId(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9._:-]{1,128}$/.test(value);
}
