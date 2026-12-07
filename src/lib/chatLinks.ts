import type { SessionMeta } from "@/lib/ipc";
import { workspaceCatalogPathKey } from "@/lib/workspace-path";

/**
 * Internal CC GUI conversation links (`ccgui://chat/<engine>/<session_id>`).
 *
 * Canonical form: `ccgui://chat/<engine>/<session_id>` (with optional
 * `?workspace=<encoded_path>` when disambiguation is needed). Because CC GUI
 * keys saved sessions by `(engine, session_id)`, omitting `workspace` keeps
 * links short and readable inside Markdown tables and prose.
 */

export const CHAT_LINK_SCHEME = "ccgui:";
const CHAT_LINK_URL_RE = /^ccgui:/i;
const CHAT_LINK_MATCH_RE = /^ccgui:\/\/(chat|session)\/([^?#]+)(?:\?([^#]*))?(?:#.*)?$/i;
const ENGINE_SEGMENT_RE = /^[a-z0-9._-]+$/;
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const ENCODED_SEPARATOR_RE = /%2f|%5c/i;
const MAX_ENGINE_CHARS = 64;
const MAX_SESSION_ID_CHARS = 256;
const MAX_WORKSPACE_CHARS = 4096;
const MIN_PREFIX_MATCH_CHARS = 8;

export interface ChatLinkTarget {
  /** Normalized lowercase engine id when supplied in the link. */
  engine?: string;
  /** Full native session id or unique >=8-char prefix. */
  sessionId: string;
  /** Optional workspace path filter from `?workspace=...`. */
  workspacePath?: string;
}

export type ChatLinkResolution<T extends Pick<SessionMeta, "engine" | "sessionId" | "workspacePath"> = SessionMeta> =
  | { kind: "found"; session: T }
  | { kind: "ambiguous"; matches: T[] }
  | { kind: "not_found" };

/** Percent-encode a single URL path segment using RFC 3986 unreserved chars so
 *  TypeScript and Rust produce identical canonical URLs. */
function encodePathSegment(value: string): string {
  return encodeURIComponent(value).replace(/[!'()*]/g, (ch) =>
    `%${ch.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

/** Build the canonical CC GUI internal chat link for a saved session. */
export function toChatLink(engine: string, sessionId: string, workspacePath?: string): string {
  const cleanEngine = engine.trim().toLowerCase();
  const cleanSessionId = sessionId.trim();
  const base = `ccgui://chat/${encodePathSegment(cleanEngine)}/${encodePathSegment(cleanSessionId)}`;
  const cleanWorkspace = workspacePath?.trim();
  return cleanWorkspace ? `${base}?workspace=${encodeURIComponent(cleanWorkspace)}` : base;
}

/** Fast check for whether a URL uses the `ccgui:` scheme. */
export function isChatLinkUrl(value: string): boolean {
  return CHAT_LINK_URL_RE.test(value.trim());
}

function decodeSegment(raw: string): string | null {
  if (!raw || raw.includes("\\") || ENCODED_SEPARATOR_RE.test(raw)) return null;
  try {
    const decoded = decodeURIComponent(raw);
    if (!decoded.trim() || CONTROL_CHAR_RE.test(decoded) || decoded.includes("/") || decoded.includes("\\")) {
      return null;
    }
    return decoded;
  } catch {
    return null;
  }
}

/** Parse and validate a `ccgui://chat/...` (or alias `ccgui://session/...`) link.
 *  Returns null for malformed, unsupported or unsafe URLs so callers keep them inert. */
export function parseChatLink(value: string): ChatLinkTarget | null {
  if (!value || CONTROL_CHAR_RE.test(value)) return null;
  const trimmed = value.trim();
  if (!trimmed) return null;
  const match = CHAT_LINK_MATCH_RE.exec(trimmed);
  if (!match) return null;
  const rawPath = match[2];
  const rawQuery = match[3];
  if (rawPath.includes("\\")) return null;

  const segments = rawPath.split("/");
  if (segments.length !== 1 && segments.length !== 2) return null;

  let engine: string | undefined;
  let sessionId: string;
  if (segments.length === 2) {
    const decodedEngine = decodeSegment(segments[0]);
    const decodedSession = decodeSegment(segments[1]);
    if (!decodedEngine || !decodedSession) return null;
    const lowerEngine = decodedEngine.toLowerCase();
    if (lowerEngine.length > MAX_ENGINE_CHARS || !ENGINE_SEGMENT_RE.test(lowerEngine)) return null;
    if (decodedSession.length > MAX_SESSION_ID_CHARS) return null;
    engine = lowerEngine;
    sessionId = decodedSession;
  } else {
    const decodedSession = decodeSegment(segments[0]);
    if (!decodedSession || decodedSession.length > MAX_SESSION_ID_CHARS) return null;
    sessionId = decodedSession;
  }

  let workspacePath: string | undefined;
  if (rawQuery) {
    const params = new URLSearchParams(rawQuery);
    const ws = params.get("workspace") ?? params.get("workspace_path");
    if (ws !== null) {
      const cleanWs = ws.trim();
      if (!cleanWs || cleanWs.length > MAX_WORKSPACE_CHARS || CONTROL_CHAR_RE.test(cleanWs)) {
        return null;
      }
      workspacePath = cleanWs;
    }
  }

  return {
    ...(engine ? { engine } : {}),
    sessionId,
    ...(workspacePath ? { workspacePath } : {}),
  };
}

/** Normalize a valid chat link to canonical `ccgui://chat/...` form, or null when invalid. */
export function normalizeChatLink(value: string): string | null {
  const parsed = parseChatLink(value);
  if (!parsed) return null;
  if (parsed.engine) return toChatLink(parsed.engine, parsed.sessionId, parsed.workspacePath);
  const base = `ccgui://chat/${encodePathSegment(parsed.sessionId)}`;
  return parsed.workspacePath ? `${base}?workspace=${encodeURIComponent(parsed.workspacePath)}` : base;
}

/** Resolve a parsed chat link against a list of saved sessions.
 *  Exact sessionId matches win over >=8-char prefix matches. */
export function resolveChatLinkInList<
  T extends Pick<SessionMeta, "engine" | "sessionId" | "workspacePath">,
>(target: ChatLinkTarget, sessions: readonly T[]): ChatLinkResolution<T> {
  const workspaceKey = target.workspacePath ? workspaceCatalogPathKey(target.workspacePath) : null;
  const scoped = sessions.filter((s) => {
    if (target.engine && s.engine.toLowerCase() !== target.engine) return false;
    if (workspaceKey && workspaceCatalogPathKey(s.workspacePath) !== workspaceKey) return false;
    return true;
  });

  const exact = scoped.filter((s) => s.sessionId === target.sessionId);
  if (exact.length === 1) return { kind: "found", session: exact[0] };
  if (exact.length > 1) return { kind: "ambiguous", matches: exact };

  if (target.sessionId.length >= MIN_PREFIX_MATCH_CHARS) {
    const prefix = scoped.filter((s) => s.sessionId.startsWith(target.sessionId));
    if (prefix.length === 1) return { kind: "found", session: prefix[0] };
    if (prefix.length > 1) return { kind: "ambiguous", matches: prefix };
  }

  return { kind: "not_found" };
}

/** Format a compact target label (`claude · cc3a5d69`) for tooltips when metadata isn't loaded yet. */
export function formatChatLinkTarget(target: ChatLinkTarget): string {
  const shortId = target.sessionId.length > 12 ? target.sessionId.slice(0, 8) : target.sessionId;
  return target.engine ? `${target.engine} · ${shortId}` : shortId;
}
