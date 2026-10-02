import type { HostChatReceipt, HostChatTarget, PluginContext } from "@ccgui/plugin-sdk";
import { ipc, type SessionMeta, type Workspace } from "@/lib/ipc";
import { invoke, isWeb, listen } from "@/lib/transport";
import { useChatStore, sessionKey } from "./store";
import { HostChatBusyError, type ChatStore } from "./store/types";
import { createHostChatBridge, desktopChatFacade, type HostChatFacade } from "@/features/plugins/runtime/chat-bridge";
import type { PluginStorageBackend } from "@/features/plugins/runtime/context";

export interface CrossSessionRequest {
  requestId: string;
  sender: { runId: string; engine: string; sessionId: string | null; workspacePath: string };
  method: string;
  arguments: Record<string, unknown>;
}

type Bridge = Pick<PluginContext["chat"], "identity" | "inspect" | "submit" | "receipt">;
interface Dependencies {
  store: { getState(): ChatStore };
  bridge: Bridge;
  catalog(): Promise<{ sessions: SessionMeta[]; archived: SessionMeta[]; workspaces: Workspace[] }>;
  isActive?(): boolean;
}
const storage: PluginStorageBackend = {
  get: (_id, key) => invoke("host_chat_ledger_get", { key }),
  set: (_id, key, value) => invoke("host_chat_ledger_set", { key, value }),
  delete: (_id, key) => invoke("host_chat_ledger_delete", { key }),
};

function requiredString(value: unknown, name: string): string {
  if (typeof value !== "string" || !value.trim()) throw new Error(`Invalid ${name}`);
  return value;
}
function requestId(value: unknown): string {
  if (typeof value !== "string" || !/^[A-Za-z0-9._:-]{1,64}$/.test(value)) throw new Error("Invalid request_id");
  return value;
}
async function scopedId(sender: CrossSessionRequest["sender"], id: string) {
  requiredString(sender?.sessionId, "sender session identity");
  for (const name of ["runId", "engine", "workspacePath"] as const) requiredString(sender[name], `sender ${name}`);
  // A chat keeps its request identities across later native turns. runId is
  // trusted provenance, but is not the saved sender chat's identity.
  const input = JSON.stringify([sender.engine, sender.sessionId, sender.workspacePath, id]);
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(input));
  return `cross:${Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join("")}`;
}
function publicReceipt(receipt: HostChatReceipt | null, id: string) {
  return receipt ? { ...receipt, requestId: id } : null;
}

/** A finished UI turn can precede retirement of its Claude child process.
 * Keep that process fence in this native core, without widening plugin access. */
export function guardClaudeProcess(host: HostChatFacade, deps = {
  running: (sessionId: string) => invoke<boolean>("host_chat_is_running", { sessionId }),
  ended: (callback: (event: { runId: string }) => void) =>
    listen<{ runId: string }>("host-chat://process-retired", ({ payload }) => callback(payload)),
}): HostChatFacade {
  const key = (target: { engine: string; workspacePath: string; nativeSessionId?: string; sessionId?: string | null }) =>
    JSON.stringify([target.engine, target.nativeSessionId ?? target.sessionId, target.workspacePath]);
  const busy = new Set<string>();
  let generation = 0;
  let endedReady: Promise<() => void> | undefined;
  let disposed = false;
  const inspect: HostChatFacade["inspect"] = (target) => {
    const session = host.inspect(target);
    return session && busy.has(key(target)) && session.status === "idle" ? { ...session, status: "busy" } : session;
  };
  return {
    ...host, inspect,
    current: () => { const current = host.current(); return current ? inspect(current) : null; },
    subscribe(callback) {
      const offHost = host.subscribe(callback);
      endedReady = deps.ended(() => {
        if (disposed) return;
        // A plugin/mission child has no chat capability or trusted sender,
        // but can still own a target's process. Invalidate, then re-probe.
        generation++;
        busy.clear();
        callback();
      });
      // Listen failure is observed by send too, and fences native submission.
      void endedReady.catch(() => { console.error("[host-chat] process retirement subscription unavailable"); });
      return () => {
        disposed = true; offHost();
        void endedReady?.then((off) => off(), () => {});
      };
    },
    async send(target, prompt, runId) {
      if (target.engine === "claude") {
        if (!endedReady) throw new Error("Native process guard is not subscribed");
        await endedReady;
        const identity = key(target);
        while (!disposed) {
          const observedGeneration = generation;
          const running = await deps.running(target.nativeSessionId);
          if (disposed) throw new Error("Native process guard has been disposed");
          // Retirement during the probe invalidates a stale true response.
          if (observedGeneration !== generation) continue;
          if (running) { busy.add(identity); throw new HostChatBusyError(); }
          busy.delete(identity);
          break;
        }
      }
      if (disposed) throw new Error("Native process guard has been disposed");
      return host.send(target, prompt, runId);
    },
  };
}

/** Host-owned preparation sits outside the plugin's open/loaded-only bridge. */
export function createCrossSessionHandler(deps: Dependencies) {
  const assertActive = () => { if (deps.isActive && !deps.isActive()) throw new Error("Host chat runtime has been disposed"); };
  async function catalog() {
    const rows = await deps.catalog();
    const archived = new Set(rows.archived.map((s) => sessionKey(s.engine, s.sessionId, s.workspacePath)));
    return rows.sessions.filter((s) => !s.remote && !archived.has(sessionKey(s.engine, s.sessionId, s.workspacePath)) &&
      !deps.store.getState().archivedSessionKeys[sessionKey(s.engine, s.sessionId, s.workspacePath)] &&
      rows.workspaces.some((w) => w.path === s.workspacePath && !(w.meta && "wsl" in w.meta)));
  }
  return async (request: CrossSessionRequest): Promise<unknown> => {
    assertActive();
    const args = request.arguments ?? {};
    if (request.method === "list_chats") {
      if (args.query !== undefined && typeof args.query !== "string") throw new Error("Invalid query");
      const query = (args.query as string | undefined)?.toLocaleLowerCase() ?? "";
      const limit = args.limit === undefined ? 50 : args.limit;
      if (typeof limit !== "number" || !Number.isInteger(limit) || limit < 1 || limit > 200) throw new Error("limit must be an integer from 1 to 200");
      const rows = await catalog();
      assertActive();
      return { chats: rows.filter((s) => !query || `${s.customTitle ?? s.title}\n${s.engine}\n${s.sessionId}\n${s.workspacePath}`.toLocaleLowerCase().includes(query))
        .slice(0, limit).map((s) => {
          const state = deps.store.getState().bySession[sessionKey(s.engine, s.sessionId, s.workspacePath)];
          const awaiting = state?.messages.some((m) => m.question?.status === "pending" || m.grant?.status === "pending" ||
            ["awaiting_review", "deferred", "submitting"].includes(m.planReview?.status ?? ""));
          return { engine: s.engine, session_id: s.sessionId, workspace_path: s.workspacePath, title: s.customTitle ?? s.title,
            status: awaiting ? "awaiting_permission" : state?.streaming || state?.queue.length ? "busy" : "idle" };
        }) };
    }
    if (request.method !== "send_message" && request.method !== "get_message_status") throw new Error("Unknown host chat method");
    const id = requestId(args.request_id);
    const scoped = await scopedId(request.sender, id);
    assertActive();
    if (request.method === "get_message_status") return { receipt: publicReceipt(await deps.bridge.receipt(scoped), id) };
    const sessionId = requiredString(args.session_id, "session_id");
    const message = requiredString(args.message, "message");
    if (message.length > 130_000) throw new Error("message exceeds 130000 characters");
    const engine = args.engine === undefined ? undefined : requiredString(args.engine, "engine");
    const workspace = args.workspace_path === undefined ? undefined : requiredString(args.workspace_path, "workspace_path");
    const rows = await catalog();
    assertActive();
    const scopedRows = rows.filter((s) => (!engine || s.engine === engine) && (!workspace || s.workspacePath === workspace));
    const exact = scopedRows.filter((s) => s.sessionId === sessionId);
    const matches = exact.length ? exact : sessionId.length >= 8 ? scopedRows.filter((s) => s.sessionId.startsWith(sessionId)) : [];
    if (matches.length !== 1) throw new Error(matches.length ? "Ambiguous session_id; specify exact engine and workspace" : "Unknown or unavailable local session_id");
    const meta = matches[0];
    if (rows.filter((s) => s.engine === meta.engine && s.sessionId === meta.sessionId).length !== 1) throw new Error("Conflicting native session identities across workspaces");
    if (meta.engine === request.sender.engine && meta.sessionId === request.sender.sessionId) throw new Error("Cannot send a message to the sender's own session");
    const prompt = `[Message from CC GUI ${JSON.stringify({ engine: request.sender.engine, session_id: request.sender.sessionId })}]\n\n${message}`;
    if (prompt.length > 131_072) throw new Error("Attributed message exceeds host prompt limit");
    const target: HostChatTarget = { client: "ccgui", engine: meta.engine, nativeSessionId: meta.sessionId, guiSessionId: meta.sessionId,
      workspacePath: meta.workspacePath, ...await deps.bridge.identity() };
    // The bridge compares the original target+prompt even after it completes or
    // the tab closes. A retry must not need to reload its old timeline.
    if (!await deps.bridge.receipt(scoped)) {
      assertActive();
      if (!deps.store.getState().initialized) await deps.store.getState().init();
      assertActive();
      await deps.store.getState().selectSession(meta.engine, meta.sessionId, meta.workspacePath, { background: true, meta });
      assertActive();
      if (!await deps.bridge.inspect(target)) throw new Error("Exact target is unavailable after history preparation");
    }
    assertActive();
    return publicReceipt(await deps.bridge.submit({ requestId: scoped, target, prompt }), id);
  };
}

// Serial readiness changes prevent StrictMode/re-mount startup acknowledgements
// from racing an old cleanup and disabling the new subscription.
let readinessOwner: symbol | undefined;
let readinessChain: Promise<unknown> = Promise.resolve();
export function startCrossSessionRuntime(): () => void {
  if (isWeb) return () => {};
  const owner = Symbol();
  readinessOwner = owner;
  let disposed = false;
  let off: (() => void) | undefined;
  const bridge = createHostChatBridge("ccgui-cross-session", storage, { host: async () => guardClaudeProcess(await desktopChatFacade()) });
  const handler = createCrossSessionHandler({ store: useChatStore, bridge,
    isActive: () => !disposed,
    catalog: async () => {
      const [sessions, archived, workspaces] = await Promise.all([ipc.listSessions(), ipc.listArchivedSessions(), ipc.listWorkspaces()]);
      return { sessions, archived, workspaces };
    },
  });
  const ready = (value: boolean) => {
    readinessChain = readinessChain.catch(() => {}).then(async () => {
      if (readinessOwner === owner && (!value || !disposed)) await invoke("host_chat_ready", { ready: value });
    });
    return readinessChain;
  };
  void listen<CrossSessionRequest>("host-chat://request", ({ payload }) => {
    if (disposed) return;
    void handler(payload).then((result) => invoke("host_chat_respond", { requestId: payload.requestId, result, error: null }),
      (error: unknown) => invoke("host_chat_respond", { requestId: payload.requestId, result: null, error: String(error) }))
      .catch(() => { console.error("[host-chat] response transport failed"); });
  }).then((unlisten) => {
    if (disposed) { unlisten(); return; }
    off = unlisten;
    return ready(true);
  }).catch(() => { console.error("[host-chat] request subscription unavailable"); });
  return () => {
    disposed = true;
    off?.();
    bridge.dispose();
    void ready(false).catch(() => { console.error("[host-chat] readiness cleanup failed"); });
  };
}
