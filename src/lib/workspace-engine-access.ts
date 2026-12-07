import type { EngineInfo, Workspace } from "@/lib/ipc";

export interface AccessLineageBranch {
  parentEngine: string;
  parentSessionId: string;
  parentWorkspacePath?: string | null;
  workspacePath: string;
  engine: string;
  sessionId?: string | null;
}

export interface AccessSessionRef {
  engine?: string;
  sessionId?: string | null;
  workspacePath: string;
  sidebarWorkspacePath?: string | null;
}

export function normalizeEngineId(engine: string): string {
  return engine.trim().toLowerCase();
}

export function normalizeWorkspacePathForAccess(path: string): string {
  const trimmed = path.trim();
  if (!trimmed) return "";
  const stripped = trimmed.replace(/^\\\\\?\\|^\/\/\?\//, "");
  let slash = stripped.replace(/\\/g, "/");
  if (!slash.startsWith("//")) {
    slash = slash.replace(/\/{2,}/g, "/");
  }
  const withoutTrailing =
    slash.length > 1
      ? /^[A-Za-z]:\/$/.test(slash)
        ? slash
        : slash.replace(/\/+$/, "") || "/"
      : slash;
  return /^[A-Za-z]:\//.test(withoutTrailing)
    ? withoutTrailing.toLowerCase()
    : withoutTrailing;
}

function pathCoveredBy(candidate: string, deniedRoot: string): boolean {
  if (!candidate || !deniedRoot) return false;
  if (candidate === deniedRoot) return true;
  if (deniedRoot === "/") return candidate.startsWith("/");
  if (deniedRoot.endsWith("/")) return candidate.startsWith(deniedRoot);
  return candidate.startsWith(`${deniedRoot}/`);
}

export function normalizeWorkspaceDeniedEngines(
  raw: Record<string, string[]> | undefined | null,
): Record<string, string[]> {
  if (!raw) return {};
  const out: Record<string, string[]> = {};
  for (const [wsId, engines] of Object.entries(raw)) {
    const id = wsId.trim();
    if (!id || !Array.isArray(engines)) continue;
    const seen = new Set<string>();
    const list: string[] = [];
    for (const item of engines) {
      if (typeof item !== "string") continue;
      const e = normalizeEngineId(item);
      if (e && !seen.has(e)) {
        seen.add(e);
        list.push(e);
      }
    }
    if (list.length > 0) out[id] = list;
  }
  return out;
}

/** Collect all workspace IDs and normalized paths denied for `engine`, including
 *  inherited child worktrees (`parentId`) and subdirectories. */
export function deniedRootsForEngine(
  engine: string,
  workspaces: readonly Workspace[],
  deniedMap: Record<string, string[]> | undefined | null,
): { ids: Set<string>; paths: string[] } {
  const target = normalizeEngineId(engine);
  if (!target || !deniedMap) return { ids: new Set(), paths: [] };
  const ids = new Set<string>();
  for (const [wsId, engines] of Object.entries(deniedMap)) {
    if (engines?.some((e) => normalizeEngineId(e) === target)) {
      ids.add(wsId.trim());
    }
  }
  if (ids.size === 0) return { ids, paths: [] };
  let added = true;
  while (added) {
    added = false;
    for (const w of workspaces) {
      if (w.parentId && ids.has(w.parentId) && !ids.has(w.id)) {
        ids.add(w.id);
        added = true;
      }
    }
  }
  const pathSet = new Set<string>();
  for (const w of workspaces) {
    if (!ids.has(w.id)) continue;
    const norm = normalizeWorkspacePathForAccess(w.path);
    if (norm) pathSet.add(norm);
  }
  return { ids, paths: [...pathSet] };
}

export function isPathDeniedForEngine(
  engine: string,
  workspacePath: string | null | undefined,
  workspaces: readonly Workspace[],
  deniedMap: Record<string, string[]> | undefined | null,
): boolean {
  if (!workspacePath) return false;
  const { paths } = deniedRootsForEngine(engine, workspaces, deniedMap);
  if (paths.length === 0) return false;
  const candidate = normalizeWorkspacePathForAccess(workspacePath);
  return paths.some((denied) => pathCoveredBy(candidate, denied));
}

function sessionIdentityKey(engine: string, sessionId: string): string {
  return `${normalizeEngineId(engine)}\0${sessionId}`;
}

/** Collect all restricted session identities `(engine, sessionId)` for `engine`,
 *  including sessions directly in denied workspaces, sessions moved into denied
 *  workspaces via sidebar placement, and arbitrarily nested collaboration
 *  descendants (`branches`). */
export function deniedSessionKeysForEngine(
  engine: string,
  workspaces: readonly Workspace[],
  deniedMap: Record<string, string[]> | undefined | null,
  branches: readonly AccessLineageBranch[] = [],
  sessions: readonly AccessSessionRef[] = [],
): Set<string> {
  const { paths } = deniedRootsForEngine(engine, workspaces, deniedMap);
  const restricted = new Set<string>();
  if (paths.length === 0) return restricted;

  const hitsDeniedPath = (rawPath: string | null | undefined) => {
    if (!rawPath) return false;
    const norm = normalizeWorkspacePathForAccess(rawPath);
    return paths.some((denied) => pathCoveredBy(norm, denied));
  };

  for (const s of sessions) {
    if (!s.engine || !s.sessionId) continue;
    if (hitsDeniedPath(s.workspacePath) || hitsDeniedPath(s.sidebarWorkspacePath)) {
      restricted.add(sessionIdentityKey(s.engine, s.sessionId));
    }
  }

  for (let round = 0; round < 32; round++) {
    let changed = false;
    for (const b of branches) {
      if (!b.sessionId) continue;
      const childKey = sessionIdentityKey(b.engine, b.sessionId);
      if (restricted.has(childKey)) continue;
      const parentKey = sessionIdentityKey(b.parentEngine, b.parentSessionId);
      const parentWs = b.parentWorkspacePath?.trim() || b.workspacePath;
      if (hitsDeniedPath(parentWs) || hitsDeniedPath(b.workspacePath) || restricted.has(parentKey)) {
        restricted.add(childKey);
        changed = true;
      }
    }
    if (!changed) break;
  }

  return restricted;
}

export function isSessionHiddenForEngine(
  callerEngine: string,
  session: AccessSessionRef,
  workspaces: readonly Workspace[],
  deniedMap: Record<string, string[]> | undefined | null,
  branches: readonly AccessLineageBranch[] = [],
  allSessions: readonly AccessSessionRef[] = [],
): boolean {
  const { paths } = deniedRootsForEngine(callerEngine, workspaces, deniedMap);
  if (paths.length === 0) return false;
  const execPath = normalizeWorkspacePathForAccess(session.workspacePath);
  if (paths.some((denied) => pathCoveredBy(execPath, denied))) return true;
  if (session.sidebarWorkspacePath) {
    const sidebarPath = normalizeWorkspacePathForAccess(session.sidebarWorkspacePath);
    if (paths.some((denied) => pathCoveredBy(sidebarPath, denied))) return true;
  }
  if (session.engine && session.sessionId && (branches.length > 0 || allSessions.length > 0)) {
    const restricted = deniedSessionKeysForEngine(
      callerEngine,
      workspaces,
      deniedMap,
      branches,
      allSessions,
    );
    if (restricted.has(sessionIdentityKey(session.engine, session.sessionId))) {
      return true;
    }
  }
  return false;
}

/** Return the set of engine IDs denied for a given workspace path (including
 *  direct registration, parent worktree inheritance, and covering ancestor workspaces). */
export function deniedEnginesForWorkspacePath(
  workspacePath: string | null | undefined,
  workspaces: readonly Workspace[],
  deniedMap: Record<string, string[]> | undefined | null,
): Set<string> {
  const result = new Set<string>();
  if (!workspacePath || !deniedMap) return result;
  const entries = Object.entries(deniedMap);
  if (entries.length === 0) return result;
  const candidate = normalizeWorkspacePathForAccess(workspacePath);
  if (!candidate) return result;
  const byId = new Map(workspaces.map((w) => [w.id, w]));
  for (const w of workspaces) {
    const norm = normalizeWorkspacePathForAccess(w.path);
    if (!pathCoveredBy(candidate, norm)) continue;
    let cur: Workspace | undefined = w;
    const seen = new Set<string>();
    while (cur && !seen.has(cur.id)) {
      seen.add(cur.id);
      const list = deniedMap[cur.id];
      if (list) {
        for (const e of list) {
          const normE = normalizeEngineId(e);
          if (normE) result.add(normE);
        }
      }
      cur = cur.parentId ? byId.get(cur.parentId) : undefined;
    }
  }
  return result;
}

export function pickAllowedEngineForWorkspace(
  preferred: string,
  workspacePath: string,
  engines: readonly EngineInfo[],
  workspaces: readonly Workspace[],
  deniedMap: Record<string, string[]> | undefined | null,
): string {
  const denied = deniedEnginesForWorkspacePath(workspacePath, workspaces, deniedMap);
  if (denied.size === 0 || !denied.has(normalizeEngineId(preferred))) {
    return preferred;
  }
  const available = engines.find(
    (e) => e.enabled && e.available && !denied.has(normalizeEngineId(e.id)),
  );
  if (available) return available.id;
  const enabled = engines.find(
    (e) => e.enabled && !denied.has(normalizeEngineId(e.id)),
  );
  if (enabled) return enabled.id;
  const anyAllowed = engines.find((e) => !denied.has(normalizeEngineId(e.id)));
  return anyAllowed?.id ?? preferred;
}
