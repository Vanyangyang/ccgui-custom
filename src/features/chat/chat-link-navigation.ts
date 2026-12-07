import i18n from "@/lib/i18n";
import { ipc, type SessionMeta } from "@/lib/ipc";
import { parseChatLink, resolveChatLinkInList, type ChatLinkTarget } from "@/lib/chatLinks";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { dismissCenterSurfaces } from "@/features/chat/center-surfaces";
import { useLeaderStore } from "@/features/leader/store";
import { isReclaimedLeaderSession } from "@/features/leader/event-state";
import { parentWorkspacePath } from "@/features/leader/types";

export type ChatLinkOpenResult =
  | { ok: true; session: Pick<SessionMeta, "engine" | "sessionId" | "workspacePath"> }
  | { ok: false; reason: "invalid" | "not_found" | "archived" | "ambiguous" };

type RevealListener = (threadId: string) => void;
const revealListeners = new Set<RevealListener>();

/** Subscribe to explicit internal-link jumps so the sidebar can expand any
 *  collapsed workspace/group and scroll the newly active thread into view. */
export function subscribeChatLinkReveal(listener: RevealListener): () => void {
  revealListeners.add(listener);
  return () => {
    revealListeners.delete(listener);
  };
}

function emitChatLinkReveal(threadId: string): void {
  for (const listener of revealListeners) {
    listener(threadId);
  }
}

function leaderBranchCandidates(): Array<Pick<SessionMeta, "engine" | "sessionId" | "workspacePath">> {
  const snapshot = useLeaderStore.getState().snapshot;
  const seen = new Set<string>();
  const out: Array<Pick<SessionMeta, "engine" | "sessionId" | "workspacePath">> = [];
  const push = (engine: string, sessionId: string | null | undefined, workspacePath: string) => {
    if (!engine || !sessionId) return;
    const key = sessionKey(engine, sessionId, workspacePath);
    if (seen.has(key) || isReclaimedLeaderSession(key)) return;
    seen.add(key);
    out.push({ engine, sessionId, workspacePath });
  };
  for (const branch of snapshot.branches) {
    if (branch.state === "reclaimed") continue;
    push(branch.engine, branch.sessionId, branch.workspacePath);
    push(branch.parentEngine, branch.parentSessionId, parentWorkspacePath(branch));
  }
  return out;
}

async function resolveWithFallback(target: ChatLinkTarget): Promise<
  | { kind: "found"; session: Pick<SessionMeta, "engine" | "sessionId" | "workspacePath">; meta?: SessionMeta }
  | { kind: "archived" | "ambiguous" | "not_found" }
> {
  const initial = resolveChatLinkInList(target, useChatStore.getState().sessions);
  if (initial.kind === "found") {
    return { kind: "found", session: initial.session, meta: initial.session };
  }
  if (initial.kind === "ambiguous") return { kind: "ambiguous" };

  // Refresh once in case the session was created after the last sidebar scan.
  await useChatStore.getState().refreshSessions().catch(() => {});
  const refreshed = resolveChatLinkInList(target, useChatStore.getState().sessions);
  if (refreshed.kind === "found") {
    return { kind: "found", session: refreshed.session, meta: refreshed.session };
  }
  if (refreshed.kind === "ambiguous") return { kind: "ambiguous" };

  // Check active managed leader branches that may not have appeared in sessions yet.
  const branchMatch = resolveChatLinkInList(target, leaderBranchCandidates());
  if (branchMatch.kind === "found") {
    return { kind: "found", session: branchMatch.session };
  }
  if (branchMatch.kind === "ambiguous") return { kind: "ambiguous" };

  // Surface a clear message when the target exists only in the archive.
  const archived = await ipc.listArchivedSessions?.().catch(() => []) ?? [];
  const archivedMatch = resolveChatLinkInList(target, archived);
  if (archivedMatch.kind === "found" || archivedMatch.kind === "ambiguous") {
    return { kind: "archived" };
  }

  return { kind: "not_found" };
}

function dismissOverlayRouteIfNeeded(): void {
  if (typeof window === "undefined") return;
  const hash = window.location.hash;
  if (hash.startsWith("#/settings") || hash.startsWith("#/p/")) {
    window.location.hash = "#/";
  }
}

/** Navigate CC GUI to the conversation referenced by an internal `ccgui://chat/...` link. */
export async function openChatLink(href: string): Promise<ChatLinkOpenResult> {
  const target = parseChatLink(href);
  if (!target) {
    useChatStore.setState({ actionError: i18n.t("chat.chatLinkInvalid") });
    return { ok: false, reason: "invalid" };
  }

  const resolved = await resolveWithFallback(target);
  if (resolved.kind !== "found") {
    const keyByReason = {
      archived: "chat.chatLinkArchived",
      ambiguous: "chat.chatLinkAmbiguous",
      not_found: "chat.chatLinkNotFound",
    } as const;
    useChatStore.setState({ actionError: i18n.t(keyByReason[resolved.kind]) });
    return { ok: false, reason: resolved.kind };
  }

  const { session, meta } = resolved;
  const key = sessionKey(session.engine, session.sessionId, session.workspacePath);
  if (useChatStore.getState().archivedSessionKeys[key]) {
    useChatStore.setState({ actionError: i18n.t("chat.chatLinkArchived") });
    return { ok: false, reason: "archived" };
  }
  if (isReclaimedLeaderSession(key)) {
    useChatStore.setState({ actionError: i18n.t("chat.chatLinkNotFound") });
    return { ok: false, reason: "not_found" };
  }

  useChatStore.setState({ actionError: null });
  dismissOverlayRouteIfNeeded();
  dismissCenterSurfaces();
  await useChatStore
    .getState()
    .selectSession(
      session.engine,
      session.sessionId,
      session.workspacePath,
      meta ? { meta } : undefined,
    );
  emitChatLinkReveal(`${session.engine}/${session.sessionId}`);
  return { ok: true, session };
}
