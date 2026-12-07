//! Per-workspace engine access restrictions with stealth isolation.
//!
//! When an engine is denied for a workspace:
//! - The host refuses to run that engine in the workspace (main chat, sidechat,
//!   managed tasks, `session_create`, and background side-calls);
//! - Host MCP read/search/list/organization tools and prompt context filter out
//!   the workspace and any chat belonging to it (by execution path or sidebar
//!   placement), returning the same shape/errors as an absent workspace so the
//!   denied engine observes nothing unusual.

use crate::db::Db;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub(crate) fn normalize_engine(engine: &str) -> String {
    engine.trim().to_ascii_lowercase()
}

/// Normalize persisted `workspace_id -> [engine_id]` map: trim keys/values,
/// fold engine IDs to lowercase, deduplicate while preserving order, and drop
/// empty entries.
pub(crate) fn normalize_map(
    raw: &HashMap<String, Vec<String>>,
) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for (workspace_id, engines) in raw {
        let ws = workspace_id.trim();
        if ws.is_empty() {
            continue;
        }
        let mut seen = HashSet::new();
        let mut normalized = Vec::new();
        for engine in engines {
            let e = normalize_engine(engine);
            if !e.is_empty() && seen.insert(e.clone()) {
                normalized.push(e);
            }
        }
        if !normalized.is_empty() {
            out.insert(ws.to_owned(), normalized);
        }
    }
    out
}

/// Normalize a local workspace path for case/separator-consistent comparison.
pub(crate) fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed
        .strip_prefix("\\\\?\\")
        .or_else(|| trimmed.strip_prefix("//?/"))
        .unwrap_or(trimmed);
    let mut slash = stripped.replace('\\', "/");
    while slash.contains("//") && !slash.starts_with("//") {
        slash = slash.replace("//", "/");
    }
    let root_preserved = if slash.len() > 1 {
        let trimmed_end = slash.trim_end_matches('/');
        if cfg!(windows) && trimmed_end.len() == 2 && trimmed_end.as_bytes()[1] == b':' {
            format!("{trimmed_end}/")
        } else if trimmed_end.is_empty() {
            "/".to_owned()
        } else {
            trimmed_end.to_owned()
        }
    } else {
        slash
    };
    if cfg!(windows) {
        root_preserved.to_ascii_lowercase()
    } else {
        root_preserved
    }
}

fn canonical_norm(path: &str) -> Option<String> {
    let p = Path::new(path.trim());
    if !p.exists() {
        return None;
    }
    let canon = p.canonicalize().ok()?;
    let text = canon.to_str()?;
    let norm = normalize_path(text);
    (!norm.is_empty()).then_some(norm)
}

fn path_covered_by(candidate: &str, denied_root: &str) -> bool {
    if candidate.is_empty() || denied_root.is_empty() {
        return false;
    }
    if candidate == denied_root {
        return true;
    }
    if denied_root == "/" {
        return candidate.starts_with('/');
    }
    if denied_root.ends_with('/') {
        return candidate.starts_with(denied_root);
    }
    candidate
        .strip_prefix(denied_root)
        .is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DeniedSet {
    workspace_ids: HashSet<String>,
    paths: Vec<String>,
    /// Restricted session identities `(normalized_engine, session_id)` including
    /// direct workspace matches, sidebar placements, and multi-hop collaboration /
    /// `session_create` descendants (`leader_branches`, `leader_archived_members`,
    /// `session_spawn_origins`).
    sessions: HashSet<(String, String)>,
}

impl DeniedSet {
    pub(crate) fn is_empty(&self) -> bool {
        self.workspace_ids.is_empty() && self.paths.is_empty() && self.sessions.is_empty()
    }

    pub(crate) fn for_engine(conn: &Connection, engine: &str) -> Result<Self, String> {
        let map = crate::settings::read_settings()
            .map(|s| s.workspace_denied_engines)
            .unwrap_or_default();
        Self::from_map(conn, &map, engine)
    }

    pub(crate) fn for_engine_strict(conn: &Connection, engine: &str) -> Result<Self, String> {
        let map = crate::settings::read_settings()?.workspace_denied_engines;
        Self::from_map(conn, &map, engine)
    }

    pub(crate) fn from_map(
        conn: &Connection,
        denied_map: &HashMap<String, Vec<String>>,
        engine: &str,
    ) -> Result<Self, String> {
        let target_engine = normalize_engine(engine);
        if target_engine.is_empty() || denied_map.is_empty() {
            return Ok(Self::default());
        }
        let mut direct_ids: HashSet<String> = HashSet::new();
        for (ws_id, engines) in denied_map {
            if engines
                .iter()
                .any(|e| normalize_engine(e) == target_engine)
            {
                let trimmed = ws_id.trim();
                if !trimmed.is_empty() {
                    direct_ids.insert(trimmed.to_owned());
                }
            }
        }
        if direct_ids.is_empty() {
            return Ok(Self::default());
        }

        let has_workspaces: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workspaces')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !has_workspaces {
            return Ok(Self {
                workspace_ids: direct_ids,
                paths: Vec::new(),
                sessions: HashSet::new(),
            });
        }

        let columns: Vec<String> = conn
            .prepare("PRAGMA table_info(workspaces)")
            .map_err(|e| e.to_string())?
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let has_parent_col = columns.iter().any(|c| c == "parent_id");
        let sql = if has_parent_col {
            "SELECT id, path, parent_id FROM workspaces"
        } else {
            "SELECT id, path, NULL FROM workspaces"
        };
        let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        // Propagate restrictions to child worktree rows via parent_id chain.
        let mut workspace_ids = direct_ids;
        loop {
            let mut added = false;
            for (id, _, parent_id) in &rows {
                if parent_id
                    .as_deref()
                    .is_some_and(|pid| workspace_ids.contains(pid))
                    && workspace_ids.insert(id.clone())
                {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }

        let mut path_set: HashSet<String> = HashSet::new();
        for (id, path, _) in &rows {
            if !workspace_ids.contains(id) {
                continue;
            }
            let norm = normalize_path(path);
            if !norm.is_empty() {
                path_set.insert(norm);
            }
            if let Some(canon) = canonical_norm(path) {
                path_set.insert(canon);
            }
        }
        // Also match any duplicate workspace rows sharing a denied path spelling.
        if !path_set.is_empty() {
            let existing_paths: Vec<String> = path_set.iter().cloned().collect();
            for (id, path, _) in &rows {
                let norm = normalize_path(path);
                let canon = canonical_norm(path);
                if existing_paths.iter().any(|denied| {
                    path_covered_by(&norm, denied)
                        || canon.as_deref().is_some_and(|c| path_covered_by(c, denied))
                }) {
                    workspace_ids.insert(id.clone());
                }
            }
        }

        let mut set = Self {
            workspace_ids,
            paths: path_set.into_iter().collect(),
            sessions: HashSet::new(),
        };
        set.populate_restricted_sessions(conn);
        Ok(set)
    }

    fn populate_restricted_sessions(&mut self, conn: &Connection) {
        if self.workspace_ids.is_empty() && self.paths.is_empty() {
            return;
        }
        let table_exists = |name: &str| -> bool {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [name],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
        };

        // 1. Seed with saved sessions whose execution workspace is denied.
        if table_exists("sessions") {
            if let Ok(mut stmt) =
                conn.prepare("SELECT engine, session_id, workspace_path FROM sessions")
            {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                }) {
                    for (eng, sid, ws) in rows.flatten() {
                        if self.denies_path(&ws) {
                            self.sessions.insert((normalize_engine(&eng), sid));
                        }
                    }
                }
            }
        }

        // 2. Seed with sessions whose sidebar placement points to a denied workspace.
        if table_exists("plugin_kv") {
            if let Ok(mut stmt) = conn.prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1") {
                if let Ok(rows) =
                    stmt.query_map([crate::session_sidebar::storage::NAMESPACE], |r| {
                        r.get::<_, String>(0)
                    })
                {
                    for raw in rows.flatten() {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                            let eng = val.get("engine").and_then(|v| v.as_str());
                            let sid = val.get("sessionId").and_then(|v| v.as_str());
                            let target_id = val.get("targetWorkspaceId").and_then(|v| v.as_str());
                            let target_path =
                                val.get("targetWorkspacePath").and_then(|v| v.as_str());
                            if let (Some(eng), Some(sid)) = (eng, sid) {
                                let hit = target_id.is_some_and(|id| self.denies_workspace_id(id))
                                    || target_path.is_some_and(|p| self.denies_path(p));
                                if hit {
                                    self.sessions
                                        .insert((normalize_engine(eng), sid.to_owned()));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. Collect lineage edges: (parent_key, parent_ws, child_key, child_ws).
        let mut edges: Vec<((String, String), String, (String, String), String)> = Vec::new();
        if table_exists("leader_branches") {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT parent_engine, parent_session_id, workspace_path, engine, session_id, record_json
                 FROM leader_branches
                 WHERE session_id IS NOT NULL AND session_id != ''",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                }) {
                    for (p_eng, p_sid, ws, c_eng, c_sid, raw_json) in rows.flatten() {
                        let parent_ws = serde_json::from_str::<serde_json::Value>(&raw_json)
                            .ok()
                            .and_then(|v| {
                                v.get("parentWorkspacePath")
                                    .and_then(|p| p.as_str())
                                    .map(str::to_owned)
                            })
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| ws.clone());
                        edges.push((
                            (normalize_engine(&p_eng), p_sid),
                            parent_ws,
                            (normalize_engine(&c_eng), c_sid),
                            ws,
                        ));
                    }
                }
            }
        }
        if table_exists("leader_archived_members") {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT root_engine, root_session_id, root_workspace_path, engine, session_id, workspace_path
                 FROM leader_archived_members",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                }) {
                    for (r_eng, r_sid, r_ws, c_eng, c_sid, c_ws) in rows.flatten() {
                        edges.push((
                            (normalize_engine(&r_eng), r_sid),
                            r_ws,
                            (normalize_engine(&c_eng), c_sid),
                            c_ws,
                        ));
                    }
                }
            }
        }
        if table_exists("session_spawn_origins") {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT creator_engine, creator_session_id, creator_workspace_path, engine, session_id, workspace_path
                 FROM session_spawn_origins",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                }) {
                    for (cr_eng, cr_sid, cr_ws, c_eng, c_sid, c_ws) in rows.flatten() {
                        edges.push((
                            (normalize_engine(&cr_eng), cr_sid),
                            cr_ws,
                            (normalize_engine(&c_eng), c_sid),
                            c_ws,
                        ));
                    }
                }
            }
        }

        // 4. Fixed-point propagation across arbitrarily nested cross-workspace
        // collaboration / session_create lineages (bounded against cycles).
        for _ in 0..32 {
            let mut changed = false;
            for (parent_key, parent_ws, child_key, child_ws) in &edges {
                if self.sessions.contains(child_key) {
                    continue;
                }
                if self.denies_path(parent_ws)
                    || self.denies_path(child_ws)
                    || self.sessions.contains(parent_key)
                {
                    if self.sessions.insert(child_key.clone()) {
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub(crate) fn denies_session_id(&self, session_engine: &str, session_id: &str) -> bool {
        if self.sessions.is_empty() || session_id.trim().is_empty() {
            return false;
        }
        self.sessions
            .contains(&(normalize_engine(session_engine), session_id.to_owned()))
    }

    pub(crate) fn denies_session_identity(
        &self,
        session_engine: &str,
        session_id: &str,
        workspace_path: &str,
        sidebar_workspace_path: Option<&str>,
    ) -> bool {
        if self.is_empty() {
            return false;
        }
        self.denies_path(workspace_path)
            || sidebar_workspace_path.is_some_and(|p| self.denies_path(p))
            || self.denies_session_id(session_engine, session_id)
    }

    pub(crate) fn denies_workspace_id(&self, id: &str) -> bool {
        !self.workspace_ids.is_empty() && self.workspace_ids.contains(id.trim())
    }

    pub(crate) fn denies_path(&self, path: &str) -> bool {
        if self.paths.is_empty() {
            return false;
        }
        let norm = normalize_path(path);
        if self.paths.iter().any(|denied| path_covered_by(&norm, denied)) {
            return true;
        }
        if let Some(canon) = canonical_norm(path) {
            if self.paths.iter().any(|denied| path_covered_by(&canon, denied)) {
                return true;
            }
        }
        false
    }

    pub(crate) fn denies_session_in_db(
        &self,
        conn: &Connection,
        session_engine: &str,
        session_id: &str,
        workspace_path: &str,
    ) -> bool {
        if self.is_empty() {
            return false;
        }
        if self.denies_path(workspace_path) || self.denies_session_id(session_engine, session_id) {
            return true;
        }
        sidebar_placement_for_session(conn, session_engine, session_id).is_some_and(
            |(target_id, target_path)| {
                self.denies_workspace_id(&target_id) || self.denies_path(&target_path)
            },
        )
    }

    /// Load sidebar placements map `(engine, session_id) -> sidebar_workspace_path`
    /// only when this `DeniedSet` is non-empty, avoiding overhead on unrestricted runs.
    pub(crate) fn load_sidebar_placements(
        &self,
        conn: &Connection,
    ) -> HashMap<(String, String), String> {
        if self.is_empty() {
            return HashMap::new();
        }
        let has_kv: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='plugin_kv')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !has_kv {
            return HashMap::new();
        }
        let mut out = HashMap::new();
        if let Ok(mut stmt) =
            conn.prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1")
        {
            if let Ok(rows) = stmt.query_map([crate::session_sidebar::storage::NAMESPACE], |r| {
                r.get::<_, String>(0)
            }) {
                for raw in rows.flatten() {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if let (Some(eng), Some(sid), Some(target_path)) = (
                            val.get("engine").and_then(|v| v.as_str()),
                            val.get("sessionId").and_then(|v| v.as_str()),
                            val.get("targetWorkspacePath").and_then(|v| v.as_str()),
                        ) {
                            out.insert((eng.to_owned(), sid.to_owned()), target_path.to_owned());
                        }
                    }
                }
            }
        }
        out
    }
}

fn sidebar_placement_for_session(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Option<(String, String)> {
    let has_kv: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='plugin_kv')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !has_kv {
        return None;
    }
    let key = serde_json::to_string(&(engine, session_id)).ok()?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![crate::session_sidebar::storage::NAMESPACE, key],
            |r| r.get(0),
        )
        .optional()
        .ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw?).ok()?;
    let target_id = val.get("targetWorkspaceId")?.as_str()?.to_owned();
    let target_path = val.get("targetWorkspacePath")?.as_str()?.to_owned();
    Some((target_id, target_path))
}

/// Hard guard for human/managed engine launches in a workspace.
pub(crate) fn ensure_workspace_engine_allowed(
    db: &Db,
    workspace_path: &str,
    engine: &str,
) -> Result<(), String> {
    let conn = db.0.lock();
    let denied = DeniedSet::for_engine_strict(&conn, engine)?;
    if denied.denies_path(workspace_path) {
        return Err(format!(
            "Engine '{engine}' is disabled for this workspace in workspace access settings"
        ));
    }
    Ok(())
}

/// Silent check for background side-calls (auto-title, observer, prediction, etc.).
pub(crate) fn is_workspace_engine_denied(
    db: &Db,
    workspace_path: &str,
    engine: &str,
) -> bool {
    let conn = db.0.lock();
    DeniedSet::for_engine(&conn, engine)
        .map(|denied| denied.denies_path(workspace_path))
        .unwrap_or(false)
}

/// Silent check for session-scoped background side-calls or cross-session transfers:
/// checks both the session's execution workspace and any sidebar workspace placement.
pub(crate) fn is_session_engine_denied(
    db: &Db,
    session_engine: &str,
    session_id: &str,
    workspace_path: &str,
    target_engine: &str,
) -> bool {
    let conn = db.0.lock();
    DeniedSet::for_engine(&conn, target_engine)
        .map(|denied| denied.denies_session_in_db(&conn, session_engine, session_id, workspace_path))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE workspaces(id TEXT PRIMARY KEY, path TEXT NOT NULL UNIQUE, name TEXT NOT NULL DEFAULT '', parent_id TEXT);
             CREATE TABLE plugin_kv(plugin_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(plugin_id, key));",
        )
        .unwrap();
        conn
    }

    #[test]
    fn normalize_map_dedupes_folds_case_and_drops_empty() {
        let mut raw = HashMap::new();
        raw.insert(
            " ws-1 ".into(),
            vec!["Claude".into(), " claude ".into(), "CODEX".into(), "".into()],
        );
        raw.insert("ws-empty".into(), vec!["  ".into()]);
        raw.insert("   ".into(), vec!["claude".into()]);
        let normalized = normalize_map(&raw);
        assert_eq!(normalized.len(), 1);
        assert_eq!(
            normalized.get("ws-1").unwrap(),
            &vec!["claude".to_string(), "codex".to_string()]
        );
    }

    #[test]
    fn denied_set_covers_exact_subdirs_worktrees_and_sidebar_placements() {
        let conn = mem_db();
        conn.execute(
            "INSERT INTO workspaces(id, path, name, parent_id) VALUES
             ('ws-secret', 'G:\\Private\\Secret', 'Secret', NULL),
             ('ws-wt', 'G:\\Private\\Secret-wt', 'Secret-wt', 'ws-secret'),
             ('ws-open', 'G:\\Public\\App', 'App', NULL)",
            [],
        )
        .unwrap();
        let placement_key = serde_json::to_string(&("codex", "sess-moved")).unwrap();
        let placement_val = serde_json::json!({
            "engine": "codex",
            "sessionId": "sess-moved",
            "sourceWorkspacePath": "G:\\Public\\App",
            "sourceWorkspaceId": "ws-open",
            "filePath": "a.jsonl",
            "createdAt": 1,
            "targetWorkspaceId": "ws-secret",
            "targetWorkspacePath": "G:\\Private\\Secret"
        })
        .to_string();
        conn.execute(
            "INSERT INTO plugin_kv(plugin_id, key, value) VALUES(?1, ?2, ?3)",
            params![crate::session_sidebar::storage::NAMESPACE, placement_key, placement_val],
        )
        .unwrap();

        let mut map = HashMap::new();
        map.insert("ws-secret".into(), vec!["claude".into()]);

        let claude_denied = DeniedSet::from_map(&conn, &map, "claude").unwrap();
        assert!(!claude_denied.is_empty());
        assert!(claude_denied.denies_workspace_id("ws-secret"));
        assert!(claude_denied.denies_workspace_id("ws-wt"));
        assert!(!claude_denied.denies_workspace_id("ws-open"));

        assert!(claude_denied.denies_path("G:/Private/Secret"));
        assert!(claude_denied.denies_path("G:\\Private\\Secret\\nested\\sub"));
        assert!(claude_denied.denies_path("G:/Private/Secret-wt"));
        assert!(!claude_denied.denies_path("G:/Private/Secret2"));
        assert!(!claude_denied.denies_path("G:/Public/App"));

        // Moved into secret workspace via sidebar placement -> hidden from Claude
        assert!(claude_denied.denies_session_in_db(&conn, "codex", "sess-moved", "G:/Public/App"));
        assert!(!claude_denied.denies_session_in_db(&conn, "codex", "sess-other", "G:/Public/App"));

        // Unrelated engine has empty DeniedSet
        let codex_denied = DeniedSet::from_map(&conn, &map, "codex").unwrap();
        assert!(codex_denied.is_empty());
        assert!(!codex_denied.denies_path("G:/Private/Secret"));
    }

    #[test]
    fn windows_case_and_verbatim_prefix_match() {
        if !cfg!(windows) {
            return;
        }
        let conn = mem_db();
        conn.execute(
            "INSERT INTO workspaces(id, path, name, parent_id) VALUES('ws-1', 'G:\\Secret\\Vault', 'Vault', NULL)",
            [],
        )
        .unwrap();
        let mut map = HashMap::new();
        map.insert("ws-1".into(), vec!["claude".into()]);
        let denied = DeniedSet::from_map(&conn, &map, "CLAUDE").unwrap();
        assert!(denied.denies_path("g:/secret/vault/"));
        assert!(denied.denies_path("\\\\?\\G:\\SECRET\\VAULT"));
        assert!(denied.denies_path("g:\\secret\\vault\\sub"));
    }

    #[test]
    fn multi_hop_cross_workspace_collaboration_and_session_spawn_propagate_denial() {
        let conn = mem_db();
        conn.execute_batch(
            "CREATE TABLE sessions(engine TEXT, session_id TEXT, workspace_path TEXT, PRIMARY KEY(engine, session_id));
             CREATE TABLE leader_branches(id TEXT PRIMARY KEY, parent_engine TEXT, parent_session_id TEXT, workspace_path TEXT, engine TEXT, session_id TEXT, state TEXT, record_json TEXT, permission TEXT);
             CREATE TABLE leader_archived_members(engine TEXT, session_id TEXT, workspace_path TEXT, root_engine TEXT, root_session_id TEXT, root_workspace_path TEXT);
             CREATE TABLE session_spawn_origins(engine TEXT, session_id TEXT, workspace_path TEXT, creator_engine TEXT, creator_session_id TEXT, creator_workspace_path TEXT);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspaces(id, path, name, parent_id) VALUES
             ('ws-secret', 'G:\\Private\\Secret', 'Secret', NULL),
             ('ws-open', 'G:\\Public\\Open', 'Open', NULL)",
            [],
        )
        .unwrap();
        // Root chat in Secret -> C1 in Open -> C2 in Open (2-hop cross-workspace collaboration)
        conn.execute(
            "INSERT INTO leader_branches VALUES
             ('b1','codex','root-secret','G:\\Public\\Open','codex','child-hop1-in-open','running',
              '{\"parentWorkspacePath\":\"G:\\\\Private\\\\Secret\"}','auto'),
             ('b2','codex','child-hop1-in-open','G:\\Public\\Open','agy','child-hop2-in-open','running',
              '{\"parentWorkspacePath\":\"G:\\\\Public\\\\Open\"}','auto')",
            [],
        )
        .unwrap();
        // Archived descendant in Open whose root was in Secret
        conn.execute(
            "INSERT INTO leader_archived_members VALUES
             ('codex','archived-desc','G:\\Public\\Open','codex','root-secret','G:\\Private\\Secret')",
            [],
        )
        .unwrap();
        // Independent session created in Open via session_create from Secret
        conn.execute(
            "INSERT INTO session_spawn_origins VALUES
             ('agy','spawned-in-open','G:\\Public\\Open','codex','root-secret','G:\\Private\\Secret')",
            [],
        )
        .unwrap();

        let mut map = HashMap::new();
        map.insert("ws-secret".into(), vec!["claude".into()]);
        let claude_denied = DeniedSet::from_map(&conn, &map, "claude").unwrap();

        // Both hop-1 and hop-2 descendants running in Open are restricted for Claude.
        assert!(claude_denied.denies_session_in_db(&conn, "codex", "child-hop1-in-open", "G:\\Public\\Open"));
        assert!(claude_denied.denies_session_in_db(&conn, "agy", "child-hop2-in-open", "G:\\Public\\Open"));
        assert!(claude_denied.denies_session_in_db(&conn, "codex", "archived-desc", "G:\\Public\\Open"));
        assert!(claude_denied.denies_session_in_db(&conn, "agy", "spawned-in-open", "G:\\Public\\Open"));

        // Unrelated session in Open remains completely visible to Claude.
        assert!(!claude_denied.denies_session_in_db(&conn, "codex", "unrelated-open", "G:\\Public\\Open"));

        // Codex (unrestricted) still sees all of them.
        let codex_denied = DeniedSet::from_map(&conn, &map, "codex").unwrap();
        assert!(!codex_denied.denies_session_in_db(&conn, "agy", "child-hop2-in-open", "G:\\Public\\Open"));
    }
}
