import type { Message, SlashCommandEntry, SlashEntryKind } from "@/lib/ipc";
import { stripAgentBlock } from "@/features/chat/components/agent-block";
import { readStoredJson, writeStored } from "@/lib/storage";
import { workspaceCatalogPathKey } from "@/lib/workspace-path";
import { matchAppCommands } from "./app-commands";
import { useSlashCommandStore, type RootCommands } from "./slash-commands";

/**
 * Leading slash command / skill activation model.
 *
 * State boundary rules:
 * 1. Composer (live input): resolved dynamically against the active workspace +
 *    engine catalog once a trailing whitespace follows `/name`, reflecting
 *    whether sending right now will activate a command or skill.
 * 2. MessageQueue (pending send): snapshots `{ slashActivation, queuedEngine }`
 *    at enqueue time so catalog refreshes do not flicker; re-evaluates only if
 *    the target engine changes before the queued item is sent.
 * 3. UserMessageRow (historical fact): reads the send-time snapshot stored on
 *    the `Message` or in the bounded local snapshot table so later skill
 *    additions, removals, or renames never rewrite historical bubbles; falls
 *    back to the current engine catalog only for legacy/external rows that
 *    predate snapshot capture.
 */

export interface SlashActivation {
  /** Canonical slash-less command or skill name (e.g. "swarm"). */
  name: string;
  /** Entry kind ("command" | "skill" | "app"). */
  kind: SlashEntryKind;
  /** Exact leading token in the text, including "/" (e.g. "/swarm"). */
  rawToken?: string;
  /** Optional catalog description for hover tooltips. */
  description?: string;
}

type StoredSlashSnapshot = {
  name: string;
  kind: SlashEntryKind;
  rawToken?: string;
} | null;

export const SLASH_ACTIVATION_SNAPSHOTS_KEY = "ccgui-next.slashActivations:v1";
const MAX_SLASH_SNAPSHOTS = 400;
const MAX_COMMAND_NAME_LEN = 64;

const SIDECHAT_ENGINES: ReadonlySet<string> = new Set([
  "claude",
  "codex",
  "agy",
  "cursor",
]);

const COMPACT_ENGINES: ReadonlySet<string> = new Set([
  "claude",
  "codex",
  "pi",
  "omp",
  "agy",
]);

const ARG_APP_COMMANDS: ReadonlySet<string> = new Set([
  "btw",
  "sidechat",
  "compact",
  "handoff",
  "ccgui-cua",
]);

const BARE_ONLY_APP_COMMANDS: ReadonlySet<string> = new Set([
  "new",
  "clear",
  "mcp",
]);

export interface LeadingSlashToken {
  rawToken: string;
  tokenName: string;
}

/**
 * Extract a leading `/token` at offset 0. Rejects file paths like `/Users/a/b`
 * (which contain a second `/`) and bare `/`. When `requireTrailingWhitespace`
 * is set (composer live editing), `/token` must already be followed by a space
 * or newline so an in-progress `/query` stays plain text while typing.
 */
export function extractLeadingSlashToken(
  text: string,
  options?: { requireTrailingWhitespace?: boolean },
): LeadingSlashToken | null {
  if (!text || text.charCodeAt(0) !== 47 /* '/' */) return null;
  const re = options?.requireTrailingWhitespace
    ? /^\/([^\s/]+)(?=\s)/
    : /^\/([^\s/]+)(?=$|\s)/;
  const match = re.exec(text);
  if (!match) return null;
  const tokenName = match[1];
  if (!tokenName || tokenName.length > MAX_COMMAND_NAME_LEN) return null;
  return { rawToken: match[0], tokenName };
}

function appCommandApplies(
  lowerName: string,
  restTrimmed: string,
  engine?: string,
  hasSession?: boolean,
): boolean {
  if (BARE_ONLY_APP_COMMANDS.has(lowerName)) {
    return restTrimmed.length === 0;
  }
  if (!ARG_APP_COMMANDS.has(lowerName)) return false;
  if (hasSession === false && (lowerName === "handoff" || lowerName === "compact")) {
    return false;
  }
  if (lowerName === "btw" || lowerName === "sidechat") {
    return !engine || SIDECHAT_ENGINES.has(engine);
  }
  if (lowerName === "compact") {
    return !engine || COMPACT_ENGINES.has(engine);
  }
  return true;
}

/**
 * Resolve whether `text` opens with an active slash command or skill for
 * `engine` given `entries` from the workspace's slash catalog.
 */
export function resolveLeadingSlashActivation(
  text: string,
  entries: readonly SlashCommandEntry[] | undefined,
  engine?: string,
  options?: { requireTrailingWhitespace?: boolean; hasSession?: boolean },
): SlashActivation | null {
  const token = extractLeadingSlashToken(text, options);
  if (!token) return null;

  const lowerName = token.tokenName.toLowerCase();
  const restTrimmed = text.slice(token.rawToken.length).trim();
  const scoped = (entries ?? []).filter(
    (entry) => !entry.engine || (Boolean(engine) && entry.engine === engine),
  );

  // 1. User/workspace catalog commands outrank built-in app shortcuts and
  //    engine-advertised defaults (parity with app-commands.ts).
  const userCommand = scoped.find(
    (entry) =>
      entry.kind === "command" &&
      entry.source !== "engine" &&
      entry.name.toLowerCase() === lowerName,
  );
  if (userCommand) {
    return {
      name: userCommand.name,
      kind: "command",
      rawToken: token.rawToken,
      description: userCommand.description ?? undefined,
    };
  }

  // 2. Built-in app commands (`/btw`, `/sidechat`, `/handoff`, `/compact`, etc.).
  if (appCommandApplies(lowerName, restTrimmed, engine, options?.hasSession)) {
    const appMatches = matchAppCommands(
      entries ? [...entries] : undefined,
      lowerName,
      engine,
    );
    const appEntry = appMatches.find(
      (entry) => entry.name.toLowerCase() === lowerName,
    );
    if (appEntry || lowerName === "ccgui-cua") {
      return {
        name: appEntry?.name ?? lowerName,
        kind: "app",
        rawToken: token.rawToken,
        description: appEntry?.description ?? undefined,
      };
    }
  }

  // 3. Skills and engine-advertised slash commands (prefer disk/skill entries
  //    ahead of runtime engine fallbacks when both share a name, e.g. AGY `/swarm`).
  const nonEngineEntry = scoped.find(
    (entry) =>
      entry.source !== "engine" && entry.name.toLowerCase() === lowerName,
  );
  if (nonEngineEntry) {
    return {
      name: nonEngineEntry.name,
      kind: nonEngineEntry.kind,
      rawToken: token.rawToken,
      description: nonEngineEntry.description ?? undefined,
    };
  }

  const engineEntry = scoped.find(
    (entry) => entry.name.toLowerCase() === lowerName,
  );
  if (engineEntry) {
    return {
      name: engineEntry.name,
      kind: engineEntry.kind,
      rawToken: token.rawToken,
      description: engineEntry.description ?? undefined,
    };
  }

  return null;
}

/**
 * Split `text` into the exact leading slash token and the untouched remainder,
 * preserving the invariant `tokenText + restText === text`.
 */
export function splitLeadingSlashActivation(
  text: string,
  activation: SlashActivation | null | undefined,
): { tokenText: string; restText: string; activation: SlashActivation } | null {
  if (!activation || !text) return null;
  if (
    activation.rawToken &&
    text.startsWith(activation.rawToken) &&
    (text.length === activation.rawToken.length ||
      /\s/.test(text[activation.rawToken.length]))
  ) {
    return {
      tokenText: activation.rawToken,
      restText: text.slice(activation.rawToken.length),
      activation,
    };
  }
  const token = extractLeadingSlashToken(text);
  if (!token || token.tokenName.toLowerCase() !== activation.name.toLowerCase()) {
    return null;
  }
  return {
    tokenText: token.rawToken,
    restText: text.slice(token.rawToken.length),
    activation: { ...activation, rawToken: token.rawToken },
  };
}

/* -------------------------------------------------------------------------- *
 * Bounded send-time snapshot persistence (prevents catalog drift & flicker)
 * -------------------------------------------------------------------------- */

let snapshotCache: Map<string, StoredSlashSnapshot> | null = null;

function fnv1aHex(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16);
}

function isValidStoredSnapshot(value: unknown): value is StoredSlashSnapshot {
  if (value === null) return true;
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.name === "string" &&
    candidate.name.length > 0 &&
    (candidate.kind === "command" ||
      candidate.kind === "skill" ||
      candidate.kind === "app") &&
    (candidate.rawToken === undefined || typeof candidate.rawToken === "string")
  );
}

function ensureSnapshotCache(): Map<string, StoredSlashSnapshot> {
  if (snapshotCache) return snapshotCache;
  const loaded = readStoredJson<Array<[string, StoredSlashSnapshot]>>(
    SLASH_ACTIVATION_SNAPSHOTS_KEY,
    (raw) => {
      if (!Array.isArray(raw)) return null;
      const valid: Array<[string, StoredSlashSnapshot]> = [];
      for (const item of raw) {
        if (
          Array.isArray(item) &&
          item.length === 2 &&
          typeof item[0] === "string" &&
          item[0].length > 0 &&
          isValidStoredSnapshot(item[1])
        ) {
          valid.push([item[0], item[1]]);
        }
      }
      return valid;
    },
  );
  snapshotCache = new Map(loaded ?? []);
  return snapshotCache;
}

function persistSnapshotCache(map: Map<string, StoredSlashSnapshot>): void {
  if (map.size === 0) {
    try {
      localStorage.removeItem(SLASH_ACTIVATION_SNAPSHOTS_KEY);
    } catch {
      // Non-fatal when storage is unavailable.
    }
    return;
  }
  writeStored(
    SLASH_ACTIVATION_SNAPSHOTS_KEY,
    JSON.stringify(Array.from(map.entries())),
  );
}

export function buildSlashSnapshotKey(
  engine: string | undefined,
  workspacePath: string | undefined,
  rawOrStrippedText: string,
): string | null {
  if (!engine || !workspacePath) return null;
  const stripped = stripAgentBlock(rawOrStrippedText).text;
  const token = extractLeadingSlashToken(stripped);
  if (!token) return null;
  const rootKey = workspaceCatalogPathKey(workspacePath);
  return `${engine}\n${rootKey}\n${stripped.length}:${fnv1aHex(stripped)}:${token.rawToken}`;
}

export function recordSentSlashActivation(
  engine: string | undefined,
  workspacePath: string | undefined,
  rawOrStrippedText: string,
  activation: SlashActivation | null,
): void {
  const key = buildSlashSnapshotKey(engine, workspacePath, rawOrStrippedText);
  if (!key) return;
  const map = ensureSnapshotCache();
  // Refresh insertion order for LRU eviction.
  map.delete(key);
  map.set(
    key,
    activation
      ? {
          name: activation.name,
          kind: activation.kind,
          ...(activation.rawToken ? { rawToken: activation.rawToken } : {}),
        }
      : null,
  );
  while (map.size > MAX_SLASH_SNAPSHOTS) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
  persistSnapshotCache(map);
}

export function readSentSlashActivation(
  engine: string | undefined,
  workspacePath: string | undefined,
  rawOrStrippedText: string,
): SlashActivation | null | undefined {
  const key = buildSlashSnapshotKey(engine, workspacePath, rawOrStrippedText);
  if (!key) return undefined;
  const map = ensureSnapshotCache();
  if (!map.has(key)) return undefined;
  return map.get(key) ?? null;
}

/** Test-only helper to clear the in-memory + persisted snapshot table. */
export function clearSentSlashActivationsForTest(): void {
  snapshotCache = new Map();
  try {
    localStorage.removeItem(SLASH_ACTIVATION_SNAPSHOTS_KEY);
  } catch {
    // Ignore in environments without storage.
  }
}

/**
 * Capture the leading slash activation when a message is placed into the
 * composer queue. Returns `undefined` when the message does not start with `/`
 * or when the catalog is still loading and has not matched yet.
 */
export function captureQueuedSlashActivation(
  workspacePath: string,
  engine: string,
  rawPrompt: string,
): SlashActivation | null | undefined {
  const stripped = stripAgentBlock(rawPrompt).text;
  if (!extractLeadingSlashToken(stripped)) return undefined;
  const catalog = useSlashCommandStore.getState().byRoot[workspacePath];
  const resolved = resolveLeadingSlashActivation(
    stripped,
    catalog?.entries,
    engine,
  );
  if (resolved) return resolved;
  if (catalog?.status === "ready") return null;
  if (workspacePath) useSlashCommandStore.getState().ensure(workspacePath);
  return undefined;
}

/**
 * Capture and persist the send-time slash activation for a committed user row.
 * Reuses a matching queue snapshot when the engine has not changed; if the
 * catalog is still cold-loading at send time, schedules a one-shot snapshot
 * write as soon as `ensure(workspacePath)` settles.
 */
export function captureCommittedSlashActivation(
  workspacePath: string,
  engine: string,
  rawPrompt: string,
  queued?: { slashActivation?: SlashActivation | null; queuedEngine?: string },
): SlashActivation | null | undefined {
  const stripped = stripAgentBlock(rawPrompt).text;
  if (!extractLeadingSlashToken(stripped)) return undefined;

  if (
    queued &&
    queued.slashActivation !== undefined &&
    (!queued.queuedEngine || queued.queuedEngine === engine)
  ) {
    recordSentSlashActivation(
      engine,
      workspacePath,
      stripped,
      queued.slashActivation,
    );
    return queued.slashActivation;
  }

  const store = useSlashCommandStore.getState();
  const catalog = store.byRoot[workspacePath];
  const immediate = resolveLeadingSlashActivation(
    stripped,
    catalog?.entries,
    engine,
  );
  if (immediate) {
    recordSentSlashActivation(engine, workspacePath, stripped, immediate);
    return immediate;
  }
  if (catalog?.status === "ready") {
    recordSentSlashActivation(engine, workspacePath, stripped, null);
    return null;
  }

  if (workspacePath) {
    store.ensure(workspacePath);
    const unsubscribe = useSlashCommandStore.subscribe((state) => {
      const next = state.byRoot[workspacePath];
      if (!next || next.status === "loading") return;
      unsubscribe();
      if (next.status === "ready") {
        const settled = resolveLeadingSlashActivation(
          stripped,
          next.entries,
          engine,
        );
        recordSentSlashActivation(engine, workspacePath, stripped, settled);
      }
    });
  }
  return undefined;
}

/**
 * Resolve the slash activation to display for a historical/committed user
 * bubble:
 * 1. Explicit `message.slashActivation` snapshot (`SlashActivation` or `null`)
 * 2. Persisted send-time snapshot table (`SlashActivation` or `null`)
 * 3. Live catalog fallback for legacy/external rows without a snapshot
 */
export function resolveMessageSlashActivation(args: {
  message: Pick<Message, "slashActivation">;
  strippedText: string;
  workspacePath: string;
  engine?: string;
  catalog?: RootCommands;
}): SlashActivation | null {
  const { message, strippedText, workspacePath, engine, catalog } = args;
  if (!extractLeadingSlashToken(strippedText)) return null;

  if (message.slashActivation !== undefined) {
    return message.slashActivation;
  }

  const persisted = readSentSlashActivation(engine, workspacePath, strippedText);
  if (persisted !== undefined) {
    return persisted;
  }

  if (!catalog || (catalog.entries.length === 0 && catalog.status !== "ready")) {
    return null;
  }
  return resolveLeadingSlashActivation(strippedText, catalog.entries, engine);
}

/**
 * Resolve the slash activation to display for a pending queue row:
 * uses the enqueue-time snapshot unless the target engine changed before send.
 */
export function resolveQueuedSlashActivation(args: {
  slashActivation?: SlashActivation | null;
  queuedEngine?: string;
  strippedText: string;
  engine?: string;
  catalog?: RootCommands;
}): SlashActivation | null {
  const { slashActivation, queuedEngine, strippedText, engine, catalog } = args;
  if (!extractLeadingSlashToken(strippedText)) return null;

  const engineUnchanged =
    !engine || !queuedEngine || queuedEngine === engine;
  if (slashActivation !== undefined && engineUnchanged) {
    return slashActivation;
  }

  return resolveLeadingSlashActivation(strippedText, catalog?.entries, engine);
}
