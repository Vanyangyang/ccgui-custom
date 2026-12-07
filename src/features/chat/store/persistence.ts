import { readStoredJson, writeStored } from "@/lib/storage";
import type { EffortLevel } from "@/components/application/ai-chat/cli-menu";

/**
 * Tab/active-session persistence (localStorage) plus the session-key helpers
 * every chat module shares. Leaf module: no store imports, so stream and
 * engine-events can both build on it without cycles.
 */

export interface ActiveSession {
  engine: string;
  /** null => not yet created (first message not sent) */
  sessionId: string | null;
  workspacePath: string;
  /** Per-tab model override; undefined => follow the engine's global default. */
  model?: string;
  /** Per-tab effort override; undefined => follow the engine's global default. */
  effort?: EffortLevel;
  /** Pending Claude starting choice; native sessions own this in SessionState. */
  claudeUltracode?: boolean;
  /** Opt-in helper for this open conversation only; never an engine default. */
  claudeHaikuAssist?: boolean;
  /** Per-tab channel override; undefined => follow the engine's `current`.
   *  Only a pending (sessionId === null) tab may carry this; native sessions
   *  own the channel in SessionState / session_providers. */
  provider?: string;
}

export function sessionKey(
  engine: string,
  sessionId: string | null,
  workspacePath: string,
) {
  return sessionId
    ? `${engine}/${sessionId}`
    : `new:${engine}:${workspacePath}`;
}

/** Inverse of `sessionKey` for pending (never-sent) tabs. */
export function parseDraftSessionKey(
  key: string,
): { engine: string; workspacePath: string } | null {
  if (!key.startsWith("new:")) return null;
  const rest = key.slice(4);
  const colon = rest.indexOf(":");
  if (colon <= 0) return null;
  return { engine: rest.slice(0, colon), workspacePath: rest.slice(colon + 1) };
}

export const OPEN_TABS_KEY = "ccgui-next.openTabs:v1";
const ACTIVE_SESSION_KEY = "ccgui-next.activeSession:v1";
const LEGACY_OPEN_TABS_KEY = "ccgui-next.openTabs";
const LEGACY_ACTIVE_SESSION_KEY = "ccgui-next.activeSession";
export const ENGINE_PREF_KEY = "ccgui-next.enginePref";
export const PERMISSION_PREF_KEY = "ccgui-next.permissionPref";
export const CHAT_DRAFTS_KEY = "ccgui-next.chatDrafts:v1";

const MAX_PERSISTED_DRAFTS = 100;
const MAX_PERSISTED_DRAFT_CHARS = 64_000;
const DRAFT_PERSIST_DEBOUNCE_MS = 250;

let draftPersistTimer: ReturnType<typeof setTimeout> | undefined;
let pendingDraftsToPersist: Record<string, string> | null = null;

function sanitizeDrafts(raw: unknown): Record<string, string> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  const entries = Object.entries(raw as Record<string, unknown>).filter(
    (entry): entry is [string, string] =>
      entry[0].length > 0 &&
      typeof entry[1] === "string" &&
      entry[1].trim().length > 0,
  );
  const limited =
    entries.length > MAX_PERSISTED_DRAFTS
      ? entries.slice(entries.length - MAX_PERSISTED_DRAFTS)
      : entries;
  const out: Record<string, string> = {};
  for (const [key, value] of limited) {
    out[key] =
      value.length > MAX_PERSISTED_DRAFT_CHARS
        ? value.slice(0, MAX_PERSISTED_DRAFT_CHARS)
        : value;
  }
  return out;
}

export function readPersistedDrafts(): Record<string, string> {
  return (
    readStoredJson(CHAT_DRAFTS_KEY, (raw) =>
      raw && typeof raw === "object" && !Array.isArray(raw)
        ? sanitizeDrafts(raw)
        : null,
    ) ?? {}
  );
}

export function persistDraftsNow(drafts: Record<string, string>): void {
  if (draftPersistTimer !== undefined) {
    clearTimeout(draftPersistTimer);
    draftPersistTimer = undefined;
  }
  pendingDraftsToPersist = null;
  const cleaned = sanitizeDrafts(drafts);
  if (Object.keys(cleaned).length === 0) {
    try {
      localStorage.removeItem(CHAT_DRAFTS_KEY);
    } catch {
      // Storage unavailable is non-fatal.
    }
    return;
  }
  writeStored(CHAT_DRAFTS_KEY, JSON.stringify(cleaned));
}

export function schedulePersistDrafts(drafts: Record<string, string>): void {
  pendingDraftsToPersist = drafts;
  if (draftPersistTimer !== undefined) {
    clearTimeout(draftPersistTimer);
  }
  draftPersistTimer = setTimeout(() => {
    const latest = pendingDraftsToPersist;
    draftPersistTimer = undefined;
    pendingDraftsToPersist = null;
    if (latest) persistDraftsNow(latest);
  }, DRAFT_PERSIST_DEBOUNCE_MS);
}

export function flushPersistedDrafts(): void {
  if (pendingDraftsToPersist === null) return;
  persistDraftsNow(pendingDraftsToPersist);
}

export function sameTab(
  tab: ActiveSession,
  engine: string,
  sessionId: string | null,
  workspacePath: string,
) {
  return (
    tab.engine === engine &&
    tab.sessionId === sessionId &&
    tab.workspacePath === workspacePath
  );
}
/** Drop duplicate tabs (same engine+sessionId+workspacePath), keeping the
 * first occurrence. Duplicates render with identical React keys and break
 * the tab strip's reconciliation. */
export function dedupeTabs(tabs: ActiveSession[]): ActiveSession[] {
  const out: ActiveSession[] = [];
  for (const tab of tabs) {
    if (
      out.some((t) => sameTab(t, tab.engine, tab.sessionId, tab.workspacePath))
    )
      continue;
    out.push(tab);
  }
  return out;
}

export function persistTabs(
  openTabs: ActiveSession[],
  active: ActiveSession | null,
) {
  writeStored(OPEN_TABS_KEY, JSON.stringify(openTabs));
  if (active) writeStored(ACTIVE_SESSION_KEY, JSON.stringify(active));
  else localStorage.removeItem(ACTIVE_SESSION_KEY);
}

/** Read a persisted JSON value, migrating the pre-versioned key on first read. */
function readPersistedValue<T>(
  key: string,
  legacyKey: string,
  validate: (value: unknown) => T | null,
): T | null {
  const current = readStoredJson(key, validate);
  if (current !== null) return current;
  const legacy = readStoredJson(legacyKey, validate);
  if (legacy === null) return null;
  // One-time migration: the validated legacy value moves to the versioned key.
  writeStored(key, JSON.stringify(legacy));
  localStorage.removeItem(legacyKey);
  return legacy;
}

function isActiveSession(t: unknown): t is ActiveSession {
  const tab = t as ActiveSession;
  return (
    !!tab &&
    typeof tab.engine === "string" &&
    typeof tab.workspacePath === "string" &&
    (tab.sessionId === null || typeof tab.sessionId === "string") &&
    (tab.model === undefined || typeof tab.model === "string") &&
    (tab.effort === undefined || typeof tab.effort === "string") &&
    (tab.claudeUltracode === undefined || typeof tab.claudeUltracode === "boolean") &&
    (tab.claudeHaikuAssist === undefined || typeof tab.claudeHaikuAssist === "boolean") &&
    (tab.provider === undefined || typeof tab.provider === "string")
  );
}

export function readPersistedTabs(): ActiveSession[] {
  return dedupeTabs(
    readPersistedValue(OPEN_TABS_KEY, LEGACY_OPEN_TABS_KEY, (raw) =>
      Array.isArray(raw) ? raw.filter(isActiveSession) : null,
    ) ?? [],
  );
}

export function readPersistedActive(): ActiveSession | null {
  return readPersistedValue(
    ACTIVE_SESSION_KEY,
    LEGACY_ACTIVE_SESSION_KEY,
    (raw) => (isActiveSession(raw) ? raw : null),
  );
}
