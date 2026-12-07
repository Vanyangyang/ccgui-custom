import { ipc } from "@/lib/ipc";
import { errorText } from "@/lib/errors";
import type { CodexServiceTier } from "@/lib/codex-service-tier";
import type { ChatStore } from "./types";

// Serializes per-session Codex service-tier writes so an earlier
// `sessions://changed` emission cannot clobber a newer user toggle.
let writes = Promise.resolve();
let nextWrite = 0;
const pending = new Map<string, { id: number; tier: CodexServiceTier }>();

export function codexSessionTierWriteVersion(): number {
  return nextWrite;
}

export function pendingCodexSessionTier(sessionId?: string): CodexServiceTier | undefined {
  return sessionId ? pending.get(sessionId)?.tier : undefined;
}

export function snapshotPendingCodexSessionTiers(): Map<string, CodexServiceTier> {
  return new Map([...pending].map(([key, value]) => [key, value.tier]));
}

export function persistCodexSessionServiceTier(
  set: (update: () => Pick<ChatStore, "actionError">) => void,
  sessionId: string,
  tier: CodexServiceTier,
): Promise<void> {
  const id = ++nextWrite;
  pending.set(sessionId, { id, tier });
  set(() => ({ actionError: null }));
  const result = writes
    .then(async () => {
      await ipc.rememberCodexSessionServiceTier?.(sessionId, tier);
    })
    .catch((error) => {
      if (pending.get(sessionId)?.id === id) set(() => ({ actionError: errorText(error) }));
    })
    .finally(() => {
      if (pending.get(sessionId)?.id === id) pending.delete(sessionId);
    });
  writes = result;
  return result;
}
