//! Per-session and per-branch Codex service tier storage in reserved `plugin_kv`;
//! preserves existing SQLite DDL and `SCHEMA_CONTRACT_V4_HASH`.
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

pub(crate) const NAMESPACE: &str = "$ccgui-codex-session-service-tier";

fn branch_key(branch_id: &str) -> String {
    format!("branch:{branch_id}")
}

fn session_key(session_id: &str) -> String {
    format!("session:{session_id}")
}

fn normalize_stored_tier(tier: Option<&str>) -> Result<Option<&'static str>, String> {
    match tier.map(str::trim) {
        None | Some("") | Some("default") => Ok(None),
        Some("priority") => Ok(Some("priority")),
        Some("ultrafast") => Ok(Some("ultrafast")),
        Some(_) => Err("Codex service tier must be default, priority, or ultrafast".into()),
    }
}

fn set_key(conn: &Connection, key: &str, tier: Option<&str>) -> Result<(), String> {
    match normalize_stored_tier(tier)? {
        Some(stored) => {
            conn.execute(
                "INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
                 ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
                params![NAMESPACE, key, serde_json::json!(stored).to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        None => {
            conn.execute(
                "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
                params![NAMESPACE, key],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn get_key(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![NAMESPACE, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    raw.map(|raw| {
        let parsed: String = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        match parsed.as_str() {
            "priority" | "ultrafast" | "default" => Ok(parsed),
            _ => Err("Invalid stored Codex service tier".to_string()),
        }
    })
    .transpose()
}

pub(crate) fn set_branch(
    conn: &Connection,
    branch_id: &str,
    tier: Option<&str>,
) -> Result<(), String> {
    set_key(conn, &branch_key(branch_id), tier)
}

pub(crate) fn get_branch(conn: &Connection, branch_id: &str) -> Result<Option<String>, String> {
    get_key(conn, &branch_key(branch_id))
}

pub(crate) fn set_session(
    conn: &Connection,
    session_id: &str,
    tier: Option<&str>,
) -> Result<(), String> {
    set_key(conn, &session_key(session_id), tier)
}

pub(crate) fn get_session(conn: &Connection, session_id: &str) -> Result<Option<String>, String> {
    get_key(conn, &session_key(session_id))
}

/// Prefer session-level tier (which reflects direct UI changes in the child tab)
/// over the branch-level tier captured before native session binding.
pub(crate) fn resolve_child(
    conn: &Connection,
    branch_id: Option<&str>,
    session_id: Option<&str>,
) -> Result<Option<String>, String> {
    if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
        if let Some(tier) = get_session(conn, sid)? {
            return Ok(Some(tier));
        }
    }
    if let Some(bid) = branch_id.filter(|b| !b.trim().is_empty()) {
        if let Some(tier) = get_branch(conn, bid)? {
            return Ok(Some(tier));
        }
    }
    Ok(None)
}

/// Seed `session:<sid>` from `branch:<bid>` when the native session binds so
/// `list_sessions` and subsequent turns see pre-selected task tiers.
pub(crate) fn copy_branch_to_session(
    conn: &Connection,
    branch_id: &str,
    session_id: &str,
) -> Result<(), String> {
    if session_id.trim().is_empty() || get_session(conn, session_id)?.is_some() {
        return Ok(());
    }
    if let Some(tier) = get_branch(conn, branch_id)? {
        set_session(conn, session_id, Some(&tier))?;
    }
    Ok(())
}

pub(crate) fn load_all_sessions(conn: &Connection) -> Result<HashMap<String, String>, String> {
    let mut stmt = conn
        .prepare("SELECT key, value FROM plugin_kv WHERE plugin_id=?1 AND key LIKE 'session:%'")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([NAMESPACE], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for row in rows {
        let (key, raw) = row.map_err(|e| e.to_string())?;
        let Some(sid) = key.strip_prefix("session:") else {
            continue;
        };
        if let Ok(tier) = serde_json::from_str::<String>(&raw) {
            if matches!(tier.as_str(), "priority" | "ultrafast") {
                out.insert(sid.to_string(), tier);
            }
        }
    }
    Ok(out)
}

pub(crate) fn delete_branch(conn: &Connection, branch_id: &str) -> Result<(), String> {
    set_key(conn, &branch_key(branch_id), None)
}

pub(crate) fn delete_session(conn: &Connection, session_id: &str) -> Result<(), String> {
    set_key(conn, &session_key(session_id), None)
}

pub(crate) fn delete_for_workspace(conn: &Connection, path: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key IN (
             SELECT 'session:' || session_id FROM sessions WHERE engine='codex' AND workspace_path=?2
         )",
        params![NAMESPACE, path],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_resolves_copies_and_cleans_tiers_in_isolated_namespace() {
        let db = crate::db::Db::open_in_memory().unwrap();
        db.plugin_kv_set("ordinary-plugin", "session:s1", &serde_json::json!("keep"))
            .unwrap();
        let conn = db.0.lock();

        set_branch(&conn, "b1", Some("priority")).unwrap();
        assert_eq!(get_branch(&conn, "b1").unwrap().as_deref(), Some("priority"));
        assert_eq!(
            resolve_child(&conn, Some("b1"), Some("s1")).unwrap().as_deref(),
            Some("priority")
        );

        copy_branch_to_session(&conn, "b1", "s1").unwrap();
        assert_eq!(get_session(&conn, "s1").unwrap().as_deref(), Some("priority"));
        assert_eq!(
            load_all_sessions(&conn).unwrap().get("s1").map(String::as_str),
            Some("priority")
        );

        // Session tier wins over branch tier once changed directly.
        set_session(&conn, "s1", Some("ultrafast")).unwrap();
        assert_eq!(
            resolve_child(&conn, Some("b1"), Some("s1")).unwrap().as_deref(),
            Some("ultrafast")
        );

        // Setting "default" or None clears the KV entry without touching other namespaces.
        set_session(&conn, "s1", Some("default")).unwrap();
        assert_eq!(get_session(&conn, "s1").unwrap(), None);
        assert!(load_all_sessions(&conn).unwrap().is_empty());

        delete_branch(&conn, "b1").unwrap();
        assert_eq!(get_branch(&conn, "b1").unwrap(), None);
        drop(conn);
        assert_eq!(
            db.plugin_kv_get("ordinary-plugin", "session:s1").unwrap(),
            Some(serde_json::json!("keep"))
        );
    }

    #[test]
    fn workspace_cleanup_removes_codex_session_tiers_only() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let conn = db.0.lock();
        conn.execute(
            "INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms)
             VALUES('codex','s-ws','G:/WsA','',0,0),('codex','s-other','G:/WsB','',0,0)",
            [],
        )
        .unwrap();
        set_session(&conn, "s-ws", Some("priority")).unwrap();
        set_session(&conn, "s-other", Some("ultrafast")).unwrap();
        delete_for_workspace(&conn, "G:/WsA").unwrap();
        assert_eq!(get_session(&conn, "s-ws").unwrap(), None);
        assert_eq!(get_session(&conn, "s-other").unwrap().as_deref(), Some("ultrafast"));
    }
}
