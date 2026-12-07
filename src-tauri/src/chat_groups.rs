//! Thin cold collaboration group metadata stored in reserved `plugin_kv` namespaces.
//!
//! Keeps manually linked independent chats and explicit group anchors decoupled
//! from `leader_branches` and out of SQLite DDL so parent authorization, outbox
//! receipts, archive lineage, checkpoints, shutdown barriers and live-update V4
//! schema contract compatibility remain untouched.

use crate::db::Db;
use crate::history::SessionMeta;
use crate::leader::{
    require_main, same_workspace, supported, text_limit, validate_workspace, LeaderIdentity,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use uuid::Uuid;

const PARENT_WAKEUP_NAMESPACE: &str = "$ccgui-task-parent-wakeup";
const GROUPS_NAMESPACE: &str = "$ccgui-chat-groups";
const ARCHIVES_NAMESPACE: &str = "$ccgui-chat-group-archives";
const MAX_ROSTER_MEMBERS: usize = 16;
const MAX_ROSTER_BYTES: usize = 1536;
const MAX_TITLE_CHARS: usize = 48;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatGroupIdentity {
    pub engine: String,
    pub session_id: String,
    pub workspace_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGroup {
    pub id: String,
    pub title: String,
    pub anchor: ChatGroupIdentity,
    pub members: Vec<ChatGroupIdentity>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGroupArchived {
    pub group_id: String,
    pub title: String,
    pub anchor: ChatGroupIdentity,
    pub members: Vec<ChatGroupIdentity>,
    pub leader_group_roots: Vec<ChatGroupIdentity>,
    pub archived_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChatGroupSnapshot {
    pub groups: Vec<ChatGroup>,
    pub archived_groups: Vec<ChatGroupArchived>,
}

fn ensure_kv_available(conn: &Connection) -> Result<(), String> {
    if !table_exists(conn, "plugin_kv")? {
        return Err("plugin_kv table is unavailable".into());
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn same_chat(a: &ChatGroupIdentity, b: &ChatGroupIdentity) -> bool {
    a.engine == b.engine && a.session_id == b.session_id
}

fn chat_key(id: &ChatGroupIdentity) -> (String, String) {
    (id.engine.clone(), id.session_id.clone())
}

fn to_leader_identity(id: &ChatGroupIdentity) -> LeaderIdentity {
    LeaderIdentity {
        engine: id.engine.clone(),
        session_id: id.session_id.clone(),
        workspace_path: id.workspace_path.clone(),
    }
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        params![name],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

fn validate_identity(id: &ChatGroupIdentity) -> Result<(), String> {
    supported(&id.engine)?;
    text_limit(&id.session_id, "session_id", 256)?;
    text_limit(&id.workspace_path, "workspace_path", 4096)?;
    Ok(())
}

fn validate_registered_identity(db: &Db, id: &ChatGroupIdentity) -> Result<(), String> {
    validate_identity(id)?;
    validate_workspace(db, &id.workspace_path)?;
    Ok(())
}

fn is_terminal_state(state: &str) -> bool {
    matches!(
        state,
        "completed" | "failed" | "stopped" | "unknown" | "reclaimed" | "handed_off"
    )
}

#[derive(Clone, Debug)]
struct BranchEdge {
    id: String,
    parent_engine: String,
    parent_session_id: String,
    parent_workspace_path: String,
    engine: String,
    session_id: Option<String>,
    workspace_path: String,
    state: String,
    delegation_state: Option<String>,
    has_handoff_to: bool,
    title: String,
}

#[derive(Default)]
struct LeaderComponent {
    edges: Vec<BranchEdge>,
    nodes: Vec<ChatGroupIdentity>,
    child_keys: HashSet<(String, String)>,
    parent_keys: HashSet<(String, String)>,
}

fn load_live_branch_edges(conn: &Connection) -> Result<Vec<BranchEdge>, String> {
    if !table_exists(conn, "leader_branches")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT id, parent_engine, parent_session_id, workspace_path, engine, session_id, state, record_json
             FROM leader_branches WHERE state != 'reclaimed'",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            parent_engine,
            parent_session_id,
            workspace_path,
            engine,
            session_id,
            state,
            raw_json,
        ) = row.map_err(|e| e.to_string())?;
        let parsed: Value = serde_json::from_str(&raw_json).unwrap_or(Value::Null);
        let parent_workspace_path = parsed
            .get("parentWorkspacePath")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| workspace_path.clone());
        let delegation_state = parsed
            .pointer("/delegation/state")
            .and_then(Value::as_str)
            .map(str::to_string);
        let has_handoff_to = parsed.get("handoffTo").is_some_and(|v| !v.is_null());
        let title = parsed
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(BranchEdge {
            id,
            parent_engine,
            parent_session_id,
            parent_workspace_path,
            engine,
            session_id,
            workspace_path,
            state,
            delegation_state,
            has_handoff_to,
            title,
        });
    }
    Ok(out)
}

fn connected_leader_component(
    conn: &Connection,
    seeds: &[ChatGroupIdentity],
) -> Result<LeaderComponent, String> {
    let edges = load_live_branch_edges(conn)?;
    let mut comp = LeaderComponent::default();
    let mut visited_nodes: HashSet<(String, String)> = HashSet::new();
    let mut visited_edges: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<ChatGroupIdentity> = VecDeque::new();
    for seed in seeds {
        if visited_nodes.insert(chat_key(seed)) {
            comp.nodes.push(seed.clone());
            queue.push_back(seed.clone());
        }
    }
    while let Some(current) = queue.pop_front() {
        for edge in &edges {
            let parent_match =
                edge.parent_engine == current.engine && edge.parent_session_id == current.session_id;
            let child_match = edge
                .session_id
                .as_ref()
                .is_some_and(|sid| edge.engine == current.engine && sid == &current.session_id);
            if !parent_match && !child_match {
                continue;
            }
            if visited_edges.insert(edge.id.clone()) {
                comp.parent_keys
                    .insert((edge.parent_engine.clone(), edge.parent_session_id.clone()));
                if let Some(child_sid) = &edge.session_id {
                    comp.child_keys.insert((edge.engine.clone(), child_sid.clone()));
                }
                comp.edges.push(edge.clone());
            }
            let parent_id = ChatGroupIdentity {
                engine: edge.parent_engine.clone(),
                session_id: edge.parent_session_id.clone(),
                workspace_path: edge.parent_workspace_path.clone(),
            };
            if visited_nodes.insert(chat_key(&parent_id)) {
                comp.nodes.push(parent_id.clone());
                queue.push_back(parent_id);
            }
            if let Some(child_sid) = &edge.session_id {
                let child_id = ChatGroupIdentity {
                    engine: edge.engine.clone(),
                    session_id: child_sid.clone(),
                    workspace_path: edge.workspace_path.clone(),
                };
                if visited_nodes.insert(chat_key(&child_id)) {
                    comp.nodes.push(child_id.clone());
                    queue.push_back(child_id);
                }
            }
        }
    }
    Ok(comp)
}

fn is_managed_child_conn(conn: &Connection, engine: &str, session_id: &str) -> Result<bool, String> {
    if !table_exists(conn, "leader_branches")? {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM leader_branches WHERE engine=?1 AND session_id=?2 AND state!='reclaimed')",
        params![engine, session_id],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

fn is_ancestor_in_edges(
    edges: &[BranchEdge],
    candidate_ancestor: &ChatGroupIdentity,
    descendant: &ChatGroupIdentity,
) -> bool {
    let mut visited: HashSet<(String, String)> = HashSet::new();
    let mut cursor = vec![(descendant.engine.clone(), descendant.session_id.clone())];
    while let Some((engine, session_id)) = cursor.pop() {
        if !visited.insert((engine.clone(), session_id.clone())) {
            continue;
        }
        for edge in edges {
            if edge.engine == engine && edge.session_id.as_deref() == Some(session_id.as_str()) {
                if edge.parent_engine == candidate_ancestor.engine
                    && edge.parent_session_id == candidate_ancestor.session_id
                {
                    return true;
                }
                cursor.push((edge.parent_engine.clone(), edge.parent_session_id.clone()));
            }
        }
    }
    false
}

fn has_active_delegation_or_wakeup(
    conn: &Connection,
    comp: &LeaderComponent,
) -> Result<bool, String> {
    for edge in &comp.edges {
        if !is_terminal_state(&edge.state)
            || edge
                .delegation_state
                .as_deref()
                .is_some_and(|s| !is_terminal_state(s))
        {
            return Ok(true);
        }
    }
    if !table_exists(conn, "plugin_kv")? {
        return Ok(false);
    }
    let node_keys: HashSet<(String, String)> = comp.nodes.iter().map(chat_key).collect();
    let mut stmt = conn
        .prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([PARENT_WAKEUP_NAMESPACE], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let raw = row.map_err(|e| e.to_string())?;
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return Ok(true);
        };
        let state = parsed.get("state").and_then(Value::as_str).unwrap_or("");
        if matches!(state, "delivered" | "consumed" | "cancelled") {
            continue;
        }
        let parent_engine = parsed
            .pointer("/parent/engine")
            .and_then(Value::as_str);
        let parent_session = parsed
            .pointer("/parent/sessionId")
            .and_then(Value::as_str);
        match (parent_engine, parent_session) {
            (Some(pe), Some(ps)) => {
                if node_keys.contains(&(pe.to_string(), ps.to_string())) {
                    return Ok(true);
                }
            }
            _ => return Ok(true),
        }
    }
    Ok(false)
}

fn load_kv_all<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    namespace: &str,
) -> Result<Vec<T>, String> {
    if !table_exists(conn, "plugin_kv")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([namespace], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let raw = row.map_err(|e| e.to_string())?;
        let item = serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid collaboration group metadata ({namespace}): {e}"))?;
        out.push(item);
    }
    Ok(out)
}

fn load_kv_one<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    namespace: &str,
    key: &str,
) -> Result<Option<T>, String> {
    if !table_exists(conn, "plugin_kv")? {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![namespace, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    raw.map(|s| {
        serde_json::from_str(&s)
            .map_err(|e| format!("Invalid collaboration group record ({namespace}/{key}): {e}"))
    })
    .transpose()
}

fn save_kv<T: Serialize>(
    conn: &Connection,
    namespace: &str,
    key: &str,
    value: &T,
) -> Result<(), String> {
    let raw = serde_json::to_string(value).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO plugin_kv(plugin_id, key, value) VALUES(?1, ?2, ?3)
         ON CONFLICT(plugin_id, key) DO UPDATE SET value=excluded.value",
        params![namespace, key, raw],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn delete_kv(conn: &Connection, namespace: &str, key: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
        params![namespace, key],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn load_all_groups(conn: &Connection) -> Result<Vec<ChatGroup>, String> {
    let mut groups: Vec<ChatGroup> = load_kv_all(conn, GROUPS_NAMESPACE)?;
    groups.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(groups)
}

fn load_group_by_id(conn: &Connection, group_id: &str) -> Result<Option<ChatGroup>, String> {
    load_kv_one(conn, GROUPS_NAMESPACE, group_id)
}

fn save_group(conn: &Connection, group: &ChatGroup) -> Result<(), String> {
    save_kv(conn, GROUPS_NAMESPACE, &group.id, group)
}

fn delete_group(conn: &Connection, group_id: &str) -> Result<(), String> {
    delete_kv(conn, GROUPS_NAMESPACE, group_id)
}

fn load_archived_groups(conn: &Connection) -> Result<Vec<ChatGroupArchived>, String> {
    let mut out: Vec<ChatGroupArchived> = load_kv_all(conn, ARCHIVES_NAMESPACE)?;
    out.sort_by(|a, b| {
        b.archived_at
            .cmp(&a.archived_at)
            .then_with(|| a.group_id.cmp(&b.group_id))
    });
    Ok(out)
}

fn save_archived_group(conn: &Connection, archived: &ChatGroupArchived) -> Result<(), String> {
    save_kv(conn, ARCHIVES_NAMESPACE, &archived.group_id, archived)
}

fn delete_archived_group(conn: &Connection, group_id: &str) -> Result<(), String> {
    delete_kv(conn, ARCHIVES_NAMESPACE, group_id)
}

fn snapshot_in(conn: &Connection) -> Result<ChatGroupSnapshot, String> {
    Ok(ChatGroupSnapshot {
        groups: load_all_groups(conn)?,
        archived_groups: load_archived_groups(conn)?,
    })
}

fn find_explicit_group_for_chat(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Result<Option<ChatGroup>, String> {
    for group in load_all_groups(conn)? {
        if (group.anchor.engine == engine && group.anchor.session_id == session_id)
            || group
                .members
                .iter()
                .any(|m| m.engine == engine && m.session_id == session_id)
        {
            return Ok(Some(group));
        }
    }
    Ok(None)
}

pub(crate) fn ensure_session_not_group_archived(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Result<(), String> {
    for group in load_archived_groups(conn)? {
        let matched = (group.anchor.engine == engine && group.anchor.session_id == session_id)
            || group
                .members
                .iter()
                .any(|m| m.engine == engine && m.session_id == session_id);
        if matched {
            return Err("This chat belongs to an archived collaboration group. Restore the collaboration group in Settings".into());
        }
    }
    Ok(())
}

fn ensure_session_unarchived_anywhere(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Result<(), String> {
    if table_exists(conn, "session_archives")?
        && conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
                params![engine, session_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())?
    {
        return Err("Archived chats cannot be modified in a collaboration group. Restore the chat first".into());
    }
    crate::leader::ensure_session_not_group_archived(conn, engine, session_id)?;
    ensure_session_not_group_archived(conn, engine, session_id)?;
    Ok(())
}

fn is_session_archived_anywhere(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Result<bool, String> {
    Ok(ensure_session_unarchived_anywhere(conn, engine, session_id).is_err())
}

fn session_display_title(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Result<Option<String>, String> {
    if !table_exists(conn, "sessions")? {
        return Ok(None);
    }
    let has_auto = table_exists(conn, "session_auto_titles")?;
    let sql = if has_auto {
        "SELECT NULLIF(TRIM(s.custom_title),''), NULLIF(TRIM(at.title),''), NULLIF(TRIM(s.title),'')
         FROM sessions s
         LEFT JOIN session_auto_titles at ON at.engine=s.engine AND at.session_id=s.session_id
         WHERE s.engine=?1 AND s.session_id=?2 LIMIT 1"
    } else {
        "SELECT NULLIF(TRIM(custom_title),''), NULL, NULLIF(TRIM(title),'')
         FROM sessions WHERE engine=?1 AND session_id=?2 LIMIT 1"
    };
    let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
        .query_row(sql, params![engine, session_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row.and_then(|(custom, auto, raw)| custom.or(auto).or(raw)))
}

fn resolve_session_meta(conn: &Connection, member: &ChatGroupIdentity) -> Result<SessionMeta, String> {
    if table_exists(conn, "sessions")? {
        let saved: Option<SessionMeta> = conn
            .query_row(
                &format!(
                    "SELECT s.workspace_path,s.file_path,s.file_size,s.file_mtime_ms,COALESCE(at.title,s.title),
                            s.preview,s.created_at,s.updated_at,s.message_count,s.pinned,s.custom_title,
                            m.model,e.effort,p.provider_id,c.ultracode,aux.value
                     FROM sessions s
                     LEFT JOIN session_auto_titles at ON at.engine=s.engine AND at.session_id=s.session_id
                     LEFT JOIN session_models m ON m.engine=s.engine AND m.session_id=s.session_id
                     LEFT JOIN session_efforts e ON e.engine=s.engine AND e.session_id=s.session_id
                     LEFT JOIN session_providers p ON p.engine=s.engine AND p.session_id=s.session_id
                     LEFT JOIN session_claude_options c ON s.engine='claude' AND c.session_id=s.session_id
                     LEFT JOIN plugin_kv aux ON aux.plugin_id='{ns}' AND aux.key=s.engine || ':' || s.session_id
                     WHERE s.engine=?1 AND s.session_id=?2",
                    ns = crate::db::session_auxiliary::NAMESPACE
                ),
                params![member.engine, member.session_id],
                |r| {
                    Ok(SessionMeta {
                        prompt_cache: None,
                        auxiliary_kind: crate::db::session_auxiliary::decode(r.get(15)?)?,
                        engine: member.engine.clone(),
                        session_id: member.session_id.clone(),
                        workspace_path: r.get(0)?,
                        sidebar_workspace_path: None,
                        file_path: r.get(1)?,
                        file_size: r.get(2)?,
                        file_mtime_ms: r.get(3)?,
                        title: r.get(4)?,
                        preview: r.get(5)?,
                        created_at: r.get(6)?,
                        updated_at: r.get(7)?,
                        message_count: r.get(8)?,
                        pinned: r.get(9)?,
                        custom_title: r.get(10)?,
                        model: r.get(11)?,
                        effort: r.get(12)?,
                        claude_ultracode: r.get(14)?,
                        codex_service_tier: None,
                        provider: r.get(13)?,
                        remote: None,
                        remote_path: None,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(meta) = saved {
            if !same_workspace(&meta.workspace_path, &member.workspace_path) {
                return Err("Saved chat belongs to another workspace".into());
            }
            if meta.remote == Some(true) {
                return Err("Remote sessions cannot be archived inside a local collaboration group".into());
            }
            return Ok(meta);
        }
    }
    let fallback_title = session_display_title(conn, &member.engine, &member.session_id)?
        .unwrap_or_else(|| member.session_id.chars().take(8).collect());
    Ok(SessionMeta {
        prompt_cache: None,
        auxiliary_kind: None,
        engine: member.engine.clone(),
        session_id: member.session_id.clone(),
        workspace_path: member.workspace_path.clone(),
        sidebar_workspace_path: None,
        file_path: String::new(),
        file_size: 0,
        file_mtime_ms: 0,
        title: fallback_title,
        preview: String::new(),
        created_at: None,
        updated_at: None,
        message_count: 0,
        pinned: false,
        custom_title: None,
        model: None,
        effort: None,
        claude_ultracode: None,
        codex_service_tier: None,
        provider: None,
        remote: None,
        remote_path: None,
    })
}

fn find_group_for_component(
    conn: &Connection,
    comp: &LeaderComponent,
    exclude_group_id: Option<&str>,
) -> Result<Option<ChatGroup>, String> {
    for node in &comp.nodes {
        if let Some(existing) = find_explicit_group_for_chat(conn, &node.engine, &node.session_id)? {
            if exclude_group_id.is_none_or(|id| existing.id != id) {
                return Ok(Some(existing));
            }
        }
    }
    Ok(None)
}

fn add_member_in(
    conn: &mut Connection,
    group_id: Option<String>,
    anchor: Option<ChatGroupIdentity>,
    member: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    validate_identity(&member)?;
    if let Some(anchor) = &anchor {
        validate_identity(anchor)?;
    }
    ensure_kv_available(conn)?;
    ensure_session_unarchived_anywhere(conn, &member.engine, &member.session_id)?;
    if is_managed_child_conn(conn, &member.engine, &member.session_id)? {
        return Err(
            "Managed delegation branches already belong to their parent group and cannot be added independently"
                .into(),
        );
    }

    let existing_group = if let Some(id) = &group_id {
        let group = load_group_by_id(conn, id)?.ok_or("Collaboration group not found")?;
        Some(group)
    } else {
        let anchor = anchor
            .as_ref()
            .ok_or("Either groupId or anchor is required to add a group member")?;
        ensure_session_unarchived_anywhere(conn, &anchor.engine, &anchor.session_id)?;
        let anchor_comp = connected_leader_component(conn, std::slice::from_ref(anchor))?;
        find_group_for_component(conn, &anchor_comp, None)?
    };

    let member_comp = connected_leader_component(conn, std::slice::from_ref(&member))?;
    if let Some(conflict) = find_group_for_component(
        conn,
        &member_comp,
        existing_group.as_ref().map(|g| g.id.as_str()),
    )? {
        return Err(format!(
            "Session already belongs to another collaboration group ({})",
            conflict.id
        ));
    }

    let ts = now_ms();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    if let Some(mut group) = existing_group {
        let mut seeds = Vec::with_capacity(1 + group.members.len());
        seeds.push(group.anchor.clone());
        seeds.extend(group.members.iter().cloned());
        let group_comp = connected_leader_component(&tx, &seeds)?;
        if group_comp.nodes.iter().any(|n| same_chat(n, &member)) {
            return Err("Session is already a member of this collaboration group".into());
        }
        group.members.push(member);
        group.updated_at = ts;
        save_group(&tx, &group)?;
    } else {
        let anchor = anchor.expect("checked above");
        if same_chat(&anchor, &member) {
            return Err("Cannot add the group anchor as its own separate member".into());
        }
        let anchor_comp = connected_leader_component(&tx, std::slice::from_ref(&anchor))?;
        if anchor_comp.nodes.iter().any(|n| same_chat(n, &member)) {
            return Err("Session already belongs to the anchor's delegation tree".into());
        }
        let new_id = Uuid::new_v4().to_string();
        let title = session_display_title(&tx, &anchor.engine, &anchor.session_id)?
            .unwrap_or_else(|| anchor.session_id.chars().take(8).collect());
        let new_group = ChatGroup {
            id: new_id,
            title,
            anchor,
            members: vec![member],
            created_at: ts,
            updated_at: ts,
        };
        save_group(&tx, &new_group)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    snapshot_in(conn)
}

fn remove_member_in(
    conn: &mut Connection,
    group_id: &str,
    member: &ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    validate_identity(member)?;
    ensure_kv_available(conn)?;
    let mut group = load_group_by_id(conn, group_id)?.ok_or("Collaboration group not found")?;
    if same_chat(&group.anchor, member) {
        return Err("Cannot remove the current group anchor; transfer the anchor first".into());
    }
    let is_explicit = group.members.iter().any(|m| same_chat(m, member));
    if !is_explicit {
        let mut seeds = vec![group.anchor.clone()];
        seeds.extend(group.members.iter().cloned());
        let comp = connected_leader_component(conn, &seeds)?;
        if comp.nodes.iter().any(|n| same_chat(n, member)) {
            return Err("Managed delegation members cannot be detached from their parent lineage".into());
        }
        return Err("Session is not a member of this collaboration group".into());
    }
    let edges = load_live_branch_edges(conn)?;
    if is_ancestor_in_edges(&edges, member, &group.anchor) {
        return Err("Switch the group anchor back before detaching this root member".into());
    }

    let ts = now_ms();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    group.members.retain(|m| !same_chat(m, member));
    if group.members.is_empty()
        && !is_managed_child_conn(&tx, &group.anchor.engine, &group.anchor.session_id)?
    {
        delete_group(&tx, &group.id)?;
    } else {
        group.updated_at = ts;
        save_group(&tx, &group)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    snapshot_in(conn)
}

fn set_anchor_in(
    conn: &mut Connection,
    group_id: Option<String>,
    current_anchor: Option<ChatGroupIdentity>,
    new_anchor: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    validate_identity(&new_anchor)?;
    ensure_kv_available(conn)?;
    ensure_session_unarchived_anywhere(conn, &new_anchor.engine, &new_anchor.session_id)?;

    let existing = if let Some(id) = &group_id {
        Some(load_group_by_id(conn, id)?.ok_or("Collaboration group not found")?)
    } else if let Some(anchor) = &current_anchor {
        validate_identity(anchor)?;
        let anchor_comp = connected_leader_component(conn, std::slice::from_ref(anchor))?;
        find_group_for_component(conn, &anchor_comp, None)?
    } else {
        find_explicit_group_for_chat(conn, &new_anchor.engine, &new_anchor.session_id)?
    };

    let (resolved_group, old_anchor, seeds) = if let Some(group) = existing {
        if same_chat(&group.anchor, &new_anchor) {
            return snapshot_in(conn);
        }
        let mut seeds = vec![group.anchor.clone()];
        seeds.extend(group.members.iter().cloned());
        (Some(group.clone()), group.anchor.clone(), seeds)
    } else {
        let base = current_anchor
            .ok_or("Current anchor identity is required to promote an implicit delegation group")?;
        let implicit_comp = connected_leader_component(conn, std::slice::from_ref(&base))?;
        if implicit_comp.edges.is_empty() {
            return Err("No collaboration group or delegation tree found for this chat".into());
        }
        let root_node = implicit_comp
            .nodes
            .iter()
            .find(|n| !implicit_comp.child_keys.contains(&chat_key(n)))
            .cloned()
            .unwrap_or(base);
        (None, root_node.clone(), vec![root_node])
    };

    let full_comp = connected_leader_component(conn, &seeds)?;
    if !full_comp.nodes.iter().any(|n| same_chat(n, &new_anchor)) {
        return Err("Target anchor must already belong to the collaboration group".into());
    }
    if has_active_delegation_or_wakeup(conn, &full_comp)? {
        return Err(
            "Cannot change group anchor while delegations or parent wakeups are still in progress"
                .into(),
        );
    }

    let ts = now_ms();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let old_is_managed = is_managed_child_conn(&tx, &old_anchor.engine, &old_anchor.session_id)?;
    if let Some(mut group) = resolved_group {
        group.anchor = new_anchor.clone();
        group.members.retain(|m| !same_chat(m, &new_anchor));
        if !old_is_managed && !group.members.iter().any(|m| same_chat(m, &old_anchor)) {
            group.members.push(old_anchor);
        }
        group.updated_at = ts;
        save_group(&tx, &group)?;
    } else {
        let new_id = Uuid::new_v4().to_string();
        let title = session_display_title(&tx, &old_anchor.engine, &old_anchor.session_id)?
            .unwrap_or_else(|| old_anchor.session_id.chars().take(8).collect());
        let members = if !old_is_managed && !same_chat(&old_anchor, &new_anchor) {
            vec![old_anchor]
        } else {
            Vec::new()
        };
        let new_group = ChatGroup {
            id: new_id,
            title,
            anchor: new_anchor,
            members,
            created_at: ts,
            updated_at: ts,
        };
        save_group(&tx, &new_group)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    snapshot_in(conn)
}

fn leader_roots_for_group(comp: &LeaderComponent) -> Vec<ChatGroupIdentity> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for node in &comp.nodes {
        let k = chat_key(node);
        if comp.parent_keys.contains(&k) && !comp.child_keys.contains(&k) && seen.insert(k) {
            roots.push(node.clone());
        }
    }
    roots
}

fn covered_by_leader_roots(
    edges: &[BranchEdge],
    roots: &[ChatGroupIdentity],
) -> HashSet<(String, String)> {
    let mut covered = HashSet::new();
    let mut queue = VecDeque::new();
    for root in roots {
        let k = chat_key(root);
        if covered.insert(k.clone()) {
            queue.push_back(k);
        }
    }
    while let Some((pe, ps)) = queue.pop_front() {
        for edge in edges {
            if edge.parent_engine == pe && edge.parent_session_id == ps {
                if let Some(sid) = &edge.session_id {
                    let k = (edge.engine.clone(), sid.clone());
                    if covered.insert(k.clone()) {
                        queue.push_back(k);
                    }
                }
            }
        }
    }
    covered
}

pub(crate) fn snapshot(db: &Db) -> Result<ChatGroupSnapshot, String> {
    let conn = db.0.lock();
    snapshot_in(&conn)
}

pub(crate) fn on_independent_session_removed(
    conn: &Connection,
    engine: &str,
    session_id: &str,
) -> Result<bool, String> {
    if !table_exists(conn, "plugin_kv")? {
        return Ok(false);
    }
    let ts = now_ms();
    let mut changed = false;
    for mut group in load_all_groups(conn)? {
        let is_anchor = group.anchor.engine == engine && group.anchor.session_id == session_id;
        let orig_len = group.members.len();
        group
            .members
            .retain(|m| !(m.engine == engine && m.session_id == session_id));
        let member_removed = group.members.len() != orig_len;
        if !is_anchor && !member_removed {
            continue;
        }
        changed = true;
        if is_anchor {
            if group.members.is_empty() {
                delete_group(conn, &group.id)?;
                continue;
            }
            group.anchor = group.members.remove(0);
        }
        if group.members.is_empty()
            && !is_managed_child_conn(conn, &group.anchor.engine, &group.anchor.session_id)?
        {
            delete_group(conn, &group.id)?;
        } else {
            group.updated_at = ts;
            save_group(conn, &group)?;
        }
    }
    Ok(changed)
}

pub(crate) fn add_member(
    db: &Db,
    sink: &crate::event_sink::EventSink,
    group_id: Option<String>,
    anchor: Option<ChatGroupIdentity>,
    member: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    validate_registered_identity(db, &member)?;
    if let Some(a) = &anchor {
        validate_registered_identity(db, a)?;
    }
    let result = {
        let mut conn = db.0.lock();
        add_member_in(&mut conn, group_id, anchor, member)?
    };
    sink.emit_chat_groups_changed();
    Ok(result)
}

pub(crate) fn remove_member(
    db: &Db,
    sink: &crate::event_sink::EventSink,
    group_id: String,
    member: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    validate_identity(&member)?;
    let result = {
        let mut conn = db.0.lock();
        remove_member_in(&mut conn, &group_id, &member)?
    };
    sink.emit_chat_groups_changed();
    Ok(result)
}

pub(crate) fn set_anchor(
    db: &Db,
    sink: &crate::event_sink::EventSink,
    group_id: Option<String>,
    current_anchor: Option<ChatGroupIdentity>,
    new_anchor: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    validate_registered_identity(db, &new_anchor)?;
    if let Some(cur) = &current_anchor {
        validate_registered_identity(db, cur)?;
    }
    let result = {
        let mut conn = db.0.lock();
        set_anchor_in(&mut conn, group_id, current_anchor, new_anchor)?
    };
    sink.emit_chat_groups_changed();
    Ok(result)
}

fn prepare_archive_plan(
    db: &Db,
    processes: &crate::engine::ProcessRegistry,
    group_id: &str,
) -> Result<(ChatGroup, Vec<ChatGroupIdentity>, Vec<(ChatGroupIdentity, SessionMeta)>), String> {
    let (group, comp) = {
        let conn = db.0.lock();
        ensure_kv_available(&conn)?;
        let group = load_group_by_id(&conn, group_id)?.ok_or("Collaboration group not found")?;
        let mut seeds = vec![group.anchor.clone()];
        seeds.extend(group.members.iter().cloned());
        let comp = connected_leader_component(&conn, &seeds)?;
        if has_active_delegation_or_wakeup(&conn, &comp)? {
            return Err(
                "Collaboration group must be idle with no active delegations or pending wakeups before archiving"
                    .into(),
            );
        }
        (group, comp)
    };
    let all_leader_ids: Vec<LeaderIdentity> = comp.nodes.iter().map(to_leader_identity).collect();
    crate::leader::ensure_identities_idle(&all_leader_ids, processes)?;

    let roots = leader_roots_for_group(&comp);
    let covered = covered_by_leader_roots(&comp.edges, &roots);
    let mut independents = Vec::new();
    let mut seen = HashSet::new();
    let conn = db.0.lock();
    for id in std::iter::once(&group.anchor).chain(group.members.iter()) {
        let key = chat_key(id);
        if covered.contains(&key) || !seen.insert(key) {
            continue;
        }
        ensure_session_unarchived_anywhere(&conn, &id.engine, &id.session_id)?;
        let meta = resolve_session_meta(&conn, id)?;
        independents.push((id.clone(), meta));
    }
    Ok((group, roots, independents))
}

fn commit_archive_tx(
    db: &Db,
    group: &ChatGroup,
    roots: &[ChatGroupIdentity],
) -> Result<ChatGroupSnapshot, String> {
    let mut conn = db.0.lock();
    ensure_kv_available(&conn)?;
    let ts = now_ms();
    let title = if group.title.trim().is_empty() {
        session_display_title(&conn, &group.anchor.engine, &group.anchor.session_id)?
            .unwrap_or_else(|| group.anchor.session_id.chars().take(8).collect())
    } else {
        group.title.clone()
    };
    let archived = ChatGroupArchived {
        group_id: group.id.clone(),
        title,
        anchor: group.anchor.clone(),
        members: group.members.clone(),
        leader_group_roots: roots.to_vec(),
        archived_at: ts,
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    save_archived_group(&tx, &archived)?;
    delete_group(&tx, &group.id)?;
    tx.commit().map_err(|e| e.to_string())?;
    snapshot_in(&conn)
}

fn commit_restore_tx(db: &Db, archived: &ChatGroupArchived) -> Result<ChatGroupSnapshot, String> {
    let mut conn = db.0.lock();
    ensure_kv_available(&conn)?;
    let ts = now_ms();
    let restored = ChatGroup {
        id: archived.group_id.clone(),
        title: archived.title.clone(),
        anchor: archived.anchor.clone(),
        members: archived.members.clone(),
        created_at: archived.archived_at,
        updated_at: ts,
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    save_group(&tx, &restored)?;
    delete_archived_group(&tx, &archived.group_id)?;
    tx.commit().map_err(|e| e.to_string())?;
    snapshot_in(&conn)
}

pub(crate) async fn archive_group(
    state: &crate::AppState,
    group_id: String,
) -> Result<ChatGroupSnapshot, String> {
    let (group, roots, independents) =
        prepare_archive_plan(&state.db, &state.processes, &group_id)?;
    let mut archived_roots: Vec<ChatGroupIdentity> = Vec::new();
    for root in &roots {
        if let Err(error) = crate::leader::group_action(
            &state.db,
            root.engine.clone(),
            root.session_id.clone(),
            root.workspace_path.clone(),
            "archive".into(),
        )
        .await
        {
            for rollback in archived_roots.iter().rev() {
                let _ = crate::leader::group_action(
                    &state.db,
                    rollback.engine.clone(),
                    rollback.session_id.clone(),
                    rollback.workspace_path.clone(),
                    "restore".into(),
                )
                .await;
            }
            return Err(error);
        }
        archived_roots.push(root.clone());
    }

    let mut archived_independents: Vec<ChatGroupIdentity> = Vec::new();
    for (identity, meta) in &independents {
        if let Err(error) = crate::history::reader::archive_session_in(&state.db, meta) {
            for rollback in archived_independents.iter().rev() {
                let _ = state.db.0.lock().execute(
                    "DELETE FROM session_archives WHERE engine=?1 AND session_id=?2",
                    params![rollback.engine, rollback.session_id],
                );
            }
            for rollback in archived_roots.iter().rev() {
                let _ = crate::leader::group_action(
                    &state.db,
                    rollback.engine.clone(),
                    rollback.session_id.clone(),
                    rollback.workspace_path.clone(),
                    "restore".into(),
                )
                .await;
            }
            return Err(error);
        }
        archived_independents.push(identity.clone());
    }

    let result = match commit_archive_tx(&state.db, &group, &roots) {
        Ok(snap) => snap,
        Err(error) => {
            for rollback in archived_independents.iter().rev() {
                let _ = state.db.0.lock().execute(
                    "DELETE FROM session_archives WHERE engine=?1 AND session_id=?2",
                    params![rollback.engine, rollback.session_id],
                );
            }
            for rollback in archived_roots.iter().rev() {
                let _ = crate::leader::group_action(
                    &state.db,
                    rollback.engine.clone(),
                    rollback.session_id.clone(),
                    rollback.workspace_path.clone(),
                    "restore".into(),
                )
                .await;
            }
            return Err(error);
        }
    };

    state.sink.emit_chat_groups_changed();
    state.sink.emit_sessions_changed();
    Ok(result)
}

pub(crate) async fn restore_group(
    state: &crate::AppState,
    group_id: String,
) -> Result<ChatGroupSnapshot, String> {
    let archived = {
        let conn = db_lock(&state.db);
        ensure_kv_available(&conn)?;
        let archived = load_archived_groups(&conn)?
            .into_iter()
            .find(|g| g.group_id == group_id)
            .ok_or("Archived collaboration group not found")?;
        for member in std::iter::once(&archived.anchor).chain(archived.members.iter()) {
            if find_explicit_group_for_chat(&conn, &member.engine, &member.session_id)?.is_some() {
                return Err("Cannot restore collaboration group because one of its chats already joined an active group".into());
            }
        }
        archived
    };

    for root in &archived.leader_group_roots {
        if let Err(error) = crate::leader::group_action(
            &state.db,
            root.engine.clone(),
            root.session_id.clone(),
            root.workspace_path.clone(),
            "restore".into(),
        )
        .await
        {
            if !error.contains("not archived") {
                return Err(error);
            }
        }
    }

    {
        let conn = db_lock(&state.db);
        let edges = load_live_branch_edges(&conn)?;
        let covered = covered_by_leader_roots(&edges, &archived.leader_group_roots);
        drop(conn);
        let mut seen = HashSet::new();
        for member in std::iter::once(&archived.anchor).chain(archived.members.iter()) {
            let k = chat_key(member);
            if covered.contains(&k) || !seen.insert(k) {
                continue;
            }
            let conn = db_lock(&state.db);
            let still_archived: bool = table_exists(&conn, "session_archives")?
                && conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
                        params![member.engine, member.session_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
            drop(conn);
            if still_archived {
                crate::history::reader::restore_claude_options_from_archive(
                    &db_lock(&state.db),
                    &member.engine,
                    &member.session_id,
                )?;
                let conn = db_lock(&state.db);
                conn.execute(
                    "DELETE FROM session_archives WHERE engine=?1 AND session_id=?2",
                    params![member.engine, member.session_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }

    let result = commit_restore_tx(&state.db, &archived)?;
    state.sink.emit_chat_groups_changed();
    state.sink.emit_sessions_changed();
    Ok(result)
}

fn db_lock(db: &Db) -> parking_lot::MutexGuard<'_, Connection> {
    db.0.lock()
}

fn sanitize_roster_title(raw: &str, fallback_id: &str) -> String {
    let collapsed: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    let base = if trimmed.is_empty() {
        fallback_id.chars().take(8).collect()
    } else {
        trimmed
    };
    let mut out: String = base.chars().take(MAX_TITLE_CHARS).collect();
    if base.chars().count() > MAX_TITLE_CHARS {
        out.push('…');
    }
    out
}

pub(crate) fn roster_instructions(
    db: &Db,
    engine: &str,
    session_id: Option<&str>,
    workspace_path: &str,
) -> Result<Option<String>, String> {
    let Some(session_id) = session_id.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let conn = db.0.lock();
    if is_session_archived_anywhere(&conn, engine, session_id)? {
        return Ok(None);
    }
    let self_id = ChatGroupIdentity {
        engine: engine.to_string(),
        session_id: session_id.to_string(),
        workspace_path: workspace_path.to_string(),
    };
    let explicit = find_explicit_group_for_chat(&conn, engine, session_id)?;
    let seeds = if let Some(group) = &explicit {
        let mut s = Vec::with_capacity(1 + group.members.len());
        s.push(group.anchor.clone());
        s.extend(group.members.iter().cloned());
        s
    } else {
        vec![self_id.clone()]
    };
    let comp = connected_leader_component(&conn, &seeds)?;

    let retired_handoff_keys: HashSet<(String, String)> = comp
        .edges
        .iter()
        .filter(|e| e.state == "handed_off" && e.has_handoff_to)
        .filter_map(|e| {
            e.session_id
                .as_ref()
                .map(|sid| (e.engine.clone(), sid.clone()))
        })
        .collect();

    let mut branch_title_by_key: HashMap<(String, String), String> = HashMap::new();
    let mut active_keys: HashSet<(String, String)> = HashSet::new();
    for edge in &comp.edges {
        if let Some(sid) = &edge.session_id {
            let k = (edge.engine.clone(), sid.clone());
            if !edge.title.trim().is_empty() {
                branch_title_by_key
                    .entry(k.clone())
                    .or_insert_with(|| edge.title.clone());
            }
            let effective = edge.delegation_state.as_deref().unwrap_or(&edge.state);
            if !is_terminal_state(effective) {
                active_keys.insert(k);
            }
        }
    }

    let anchor_key = if let Some(group) = &explicit {
        chat_key(&group.anchor)
    } else {
        comp.nodes
            .iter()
            .find(|n| !comp.child_keys.contains(&chat_key(n)))
            .map(chat_key)
            .unwrap_or_else(|| chat_key(&self_id))
    };

    #[derive(Clone)]
    struct RosterEntry {
        is_anchor: bool,
        active: bool,
        is_self: bool,
        engine: String,
        session_id: String,
        title: String,
    }

    let denied = crate::workspace_engine_access::DeniedSet::for_engine(&conn, engine)?;
    let placements = denied.load_sidebar_placements(&conn);
    let mut entries: Vec<RosterEntry> = Vec::new();
    let mut seen = HashSet::new();
    for node in &comp.nodes {
        let k = chat_key(node);
        if !seen.insert(k.clone()) {
            continue;
        }
        if retired_handoff_keys.contains(&k) && k != chat_key(&self_id) {
            continue;
        }
        if !denied.is_empty() && k != chat_key(&self_id) {
            let sidebar = placements.get(&k).map(String::as_str);
            if denied.denies_session_identity(&node.engine, &node.session_id, &node.workspace_path, sidebar) {
                continue;
            }
        }
        if is_session_archived_anywhere(&conn, &node.engine, &node.session_id)? {
            continue;
        }
        let title_raw = session_display_title(&conn, &node.engine, &node.session_id)?
            .or_else(|| branch_title_by_key.get(&k).cloned())
            .unwrap_or_else(|| node.session_id.chars().take(8).collect());
        entries.push(RosterEntry {
            is_anchor: k == anchor_key,
            active: active_keys.contains(&k),
            is_self: k == chat_key(&self_id),
            engine: node.engine.clone(),
            session_id: node.session_id.clone(),
            title: sanitize_roster_title(&title_raw, &node.session_id),
        });
    }

    if entries.len() < 2 {
        return Ok(None);
    }

    entries.sort_by(|a, b| {
        b.is_anchor
            .cmp(&a.is_anchor)
            .then_with(|| b.active.cmp(&a.active))
            .then_with(|| a.engine.cmp(&b.engine))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    let header = "[CCGUI Collaboration Group Roster (read-only)]\nThis chat belongs to a collaboration group. You may inspect peer progress directly via read_chat(session_id=...) without asking the anchor to relay transcripts. Cross-chat writes or new delegations still require explicit authorization.";
    let mut out = String::from(header);
    let total = entries.len();
    let mut shown = 0usize;

    for entry in entries.iter().take(MAX_ROSTER_MEMBERS) {
        let role_tag = if entry.is_anchor { "Anchor" } else { "Member" };
        let status_tag = if entry.active { "active" } else { "idle" };
        let self_tag = if entry.is_self { " (you)" } else { "" };
        let line = format!(
            "\n- [{role_tag}] {}{} | engine={} | session_id={} | status={status_tag}",
            entry.title, self_tag, entry.engine, entry.session_id
        );
        let remaining_after = total - (shown + 1);
        let footer_reserve = if remaining_after > 0 {
            format!("\n...and {remaining_after} more members; use list_chats if needed").len()
        } else {
            0
        };
        if out.len() + line.len() + footer_reserve > MAX_ROSTER_BYTES {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }

    if shown < total {
        let omitted = total - shown;
        let footer = format!("\n...and {omitted} more members; use list_chats if needed");
        if out.len() + footer.len() <= MAX_ROSTER_BYTES {
            out.push_str(&footer);
        }
    }

    Ok(Some(out))
}

#[tauri::command]
pub async fn chat_group_snapshot(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
) -> Result<ChatGroupSnapshot, String> {
    require_main(&window)?;
    snapshot(&state.db)
}

#[tauri::command]
pub async fn chat_group_add_member(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    group_id: Option<String>,
    anchor: Option<ChatGroupIdentity>,
    member: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    add_member(&state.db, &state.sink, group_id, anchor, member)
}

#[tauri::command]
pub async fn chat_group_remove_member(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    group_id: String,
    member: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    remove_member(&state.db, &state.sink, group_id, member)
}

#[tauri::command]
pub async fn chat_group_set_anchor(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    group_id: Option<String>,
    current_anchor: Option<ChatGroupIdentity>,
    new_anchor: ChatGroupIdentity,
) -> Result<ChatGroupSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    set_anchor(&state.db, &state.sink, group_id, current_anchor, new_anchor)
}

#[tauri::command]
pub async fn chat_group_archive(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    group_id: String,
) -> Result<ChatGroupSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    archive_group(&state, group_id).await
}

#[tauri::command]
pub async fn chat_group_restore(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    group_id: String,
) -> Result<ChatGroupSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    restore_group(&state, group_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chat(engine: &str, session_id: &str, workspace_path: &str) -> ChatGroupIdentity {
        ChatGroupIdentity {
            engine: engine.into(),
            session_id: session_id.into(),
            workspace_path: workspace_path.into(),
        }
    }

    fn insert_session(db: &Db, engine: &str, sid: &str, ws: &str, title: &str) {
        db.0.lock()
            .execute(
                "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title)
                 VALUES(?1, ?2, ?3, ?4, 10, 100, ?5)",
                params![engine, sid, ws, format!("{ws}/{sid}.jsonl"), title],
            )
            .unwrap();
    }

    fn insert_branch(
        db: &Db,
        id: &str,
        parent: (&str, &str, &str),
        child: (&str, Option<&str>, &str),
        state: &str,
        delegation_state: Option<&str>,
    ) {
        crate::leader::ensure_schema(db).unwrap();
        let record = json!({
            "id": id,
            "parentEngine": parent.0,
            "parentSessionId": parent.1,
            "parentWorkspacePath": parent.2,
            "workspacePath": child.2,
            "engine": child.0,
            "sessionId": child.1,
            "title": format!("Branch {id}"),
            "task": "work",
            "state": state,
            "delegation": delegation_state.map(|s| json!({
                "requestId": format!("req-{id}"),
                "runId": format!("run-{id}"),
                "task": "work",
                "state": s,
                "createdAt": 1,
                "updatedAt": 2,
                "result": "",
                "resultTruncated": false,
                "error": null
            }))
        });
        db.0.lock()
            .execute(
                "INSERT INTO leader_branches(id, parent_engine, parent_session_id, workspace_path, engine, session_id, state, record_json, permission)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'manual')",
                params![id, parent.0, parent.1, child.2, child.0, child.1, state, record.to_string()],
            )
            .unwrap();
    }

    #[test]
    fn chat_group_storage_keeps_v4_schema_contract_unchanged() {
        assert_eq!(
            crate::task_worker::schema_hash(),
            crate::task_worker::SCHEMA_CONTRACT_V4_HASH
        );
        let db = Db::open_in_memory().unwrap();
        crate::leader::ensure_schema(&db).unwrap();
        let processes = crate::engine::ProcessRegistry::default();
        insert_session(&db, "claude", "a1", "/ws", "Anchor");
        insert_session(&db, "codex", "p1", "/ws", "Peer");
        let a1 = chat("claude", "a1", "/ws");
        let p1 = chat("codex", "p1", "/ws");

        let created = add_member_in(&mut db.0.lock(), None, Some(a1.clone()), p1.clone()).unwrap();
        let gid = created.groups[0].id.clone();
        let moved = set_anchor_in(&mut db.0.lock(), Some(gid.clone()), None, p1.clone()).unwrap();
        assert_eq!(moved.groups[0].anchor, p1);
        let (group, roots, _) = prepare_archive_plan(&db, &processes, &gid).unwrap();
        let archived = commit_archive_tx(&db, &group, &roots).unwrap();
        let restored = commit_restore_tx(&db, &archived.archived_groups[0]).unwrap();
        let removed = remove_member_in(&mut db.0.lock(), &restored.groups[0].id, &a1).unwrap();
        assert!(removed.groups.is_empty());

        let conn = db.0.lock();
        let actual = crate::task_worker::compute_schema_contract_hash(
            &conn,
            &[
                ("leader", &crate::leader::schema_contract_descriptor()),
                (
                    "plan-review",
                    &crate::engine::plan_review::schema_contract_descriptor(),
                ),
            ],
        )
        .unwrap();
        assert_eq!(actual, crate::task_worker::SCHEMA_CONTRACT_V4_HASH);
        let ddl_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('chat_groups','chat_group_members','chat_group_archives')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ddl_count, 0);
    }

    #[test]
    fn enforces_single_group_unarchived_and_non_managed_guards() {
        let db = Db::open_in_memory().unwrap();
        crate::leader::ensure_schema(&db).unwrap();
        let anchor_a = chat("claude", "anchor-a", "/ws-a");
        let peer_1 = chat("codex", "peer-1", "/ws-b");
        let peer_2 = chat("agy", "peer-2", "/ws-b");
        let child_b = chat("codex", "child-b", "/ws-a");
        let archived_c = chat("cursor", "arch-c", "/ws-a");
        insert_session(&db, "claude", "anchor-a", "/ws-a", "Main Anchor");
        insert_session(&db, "codex", "peer-1", "/ws-b", "Peer One");
        insert_session(&db, "agy", "peer-2", "/ws-b", "Peer Two");
        insert_branch(
            &db,
            "b-1",
            ("claude", "anchor-a", "/ws-a"),
            ("codex", Some("child-b"), "/ws-a"),
            "completed",
            Some("completed"),
        );
        db.0.lock()
            .execute(
                "INSERT INTO session_archives(engine, session_id, workspace_path, snapshot_json, archived_at)
                 VALUES('cursor', 'arch-c', '/ws-a', '{}', 100)",
                [],
            )
            .unwrap();

        let snap = add_member_in(&mut db.0.lock(), None, Some(anchor_a.clone()), peer_1.clone()).unwrap();
        assert_eq!(snap.groups.len(), 1);
        assert_eq!(snap.groups[0].title, "Main Anchor");
        assert_eq!(snap.groups[0].members, vec![peer_1.clone()]);
        let gid = snap.groups[0].id.clone();

        // Single-group exclusivity: peer_1 cannot join another group.
        let other = chat("claude", "anchor-other", "/ws-a");
        assert!(add_member_in(&mut db.0.lock(), None, Some(other), peer_1.clone()).is_err());

        // Managed children and archived chats cannot be added independently.
        assert!(add_member_in(&mut db.0.lock(), Some(gid.clone()), None, child_b).is_err());
        assert!(add_member_in(&mut db.0.lock(), Some(gid.clone()), None, archived_c).is_err());

        // Removing the sole explicit member deletes the now-empty group head cleanly.
        assert!(remove_member_in(&mut db.0.lock(), &gid, &anchor_a).is_err());
        let after_remove = remove_member_in(&mut db.0.lock(), &gid, &peer_1).unwrap();
        assert!(after_remove.groups.is_empty());

        // Adding and removing a second member keeps the non-empty group intact.
        let s2 = add_member_in(&mut db.0.lock(), None, Some(anchor_a), peer_1.clone()).unwrap();
        let gid2 = s2.groups[0].id.clone();
        let s3 = add_member_in(&mut db.0.lock(), Some(gid2.clone()), None, peer_2.clone()).unwrap();
        assert_eq!(s3.groups[0].members.len(), 2);
        let s4 = remove_member_in(&mut db.0.lock(), &gid2, &peer_1).unwrap();
        assert_eq!(s4.groups[0].members, vec![peer_2]);
    }

    #[test]
    fn anchor_transfer_blocks_active_delegation_or_wakeup_and_preserves_branch_parent() {
        let db = Db::open_in_memory().unwrap();
        insert_session(&db, "claude", "root-1", "/ws", "Root One");
        insert_session(&db, "codex", "child-1", "/ws", "Child One");
        insert_session(&db, "agy", "peer-1", "/ws", "Peer One");
        insert_branch(
            &db,
            "br-active",
            ("claude", "root-1", "/ws"),
            ("codex", Some("child-1"), "/ws"),
            "running",
            Some("running"),
        );

        let root_id = chat("claude", "root-1", "/ws");
        let child_id = chat("codex", "child-1", "/ws");
        let peer_id = chat("agy", "peer-1", "/ws");
        add_member_in(&mut db.0.lock(), None, Some(root_id.clone()), peer_id.clone()).unwrap();

        // Active delegation blocks transfer.
        assert!(set_anchor_in(&mut db.0.lock(), None, Some(root_id.clone()), child_id.clone()).is_err());

        // Even once delegation finishes, a pending/starting parent_wakeup blocks transfer.
        db.0.lock()
            .execute(
                "UPDATE leader_branches SET state='completed', record_json=json_set(record_json, '$.delegation.state', 'completed') WHERE id='br-active'",
                [],
            )
            .unwrap();
        let wakeup = json!({
            "id": "w1",
            "branchId": "br-active",
            "parent": { "engine": "claude", "sessionId": "root-1", "workspacePath": "/ws" },
            "requestId": "req-1",
            "childRunId": "run-1",
            "state": "pending"
        })
        .to_string();
        db.0.lock()
            .execute(
                "INSERT INTO plugin_kv(plugin_id, key, value) VALUES(?1, 'br-active', ?2)",
                params![PARENT_WAKEUP_NAMESPACE, wakeup],
            )
            .unwrap();
        assert!(set_anchor_in(&mut db.0.lock(), None, Some(root_id.clone()), child_id.clone()).is_err());

        // Consuming the wakeup unblocks transfer; leader_branches.parent_session_id never changes.
        db.0.lock()
            .execute(
                "UPDATE plugin_kv SET value=json_set(value, '$.state', 'consumed') WHERE plugin_id=?1",
                [PARENT_WAKEUP_NAMESPACE],
            )
            .unwrap();
        let after = set_anchor_in(&mut db.0.lock(), None, Some(root_id.clone()), child_id.clone()).unwrap();
        assert_eq!(after.groups.len(), 1);
        let group = &after.groups[0];
        assert_eq!(group.anchor, child_id);
        assert!(group.members.contains(&root_id));
        assert!(group.members.contains(&peer_id));
        // Managed child_1 must not be duplicated into chat_group_members as an independent row.
        assert!(!group.members.contains(&child_id));

        // Removing root_1 while anchor is its descendant child_1 is blocked until anchor returns.
        assert!(remove_member_in(&mut db.0.lock(), &group.id, &root_id).is_err());

        let (stored_pe, stored_ps): (String, String) = db
            .0
            .lock()
            .query_row(
                "SELECT parent_engine, parent_session_id FROM leader_branches WHERE id='br-active'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((stored_pe.as_str(), stored_ps.as_str()), ("claude", "root-1"));

        // Transferring anchor back to root_1 removes root_1 from members cleanly and keeps peer_1.
        let back = set_anchor_in(&mut db.0.lock(), Some(group.id.clone()), None, root_id.clone()).unwrap();
        assert_eq!(back.groups[0].anchor, root_id);
        assert_eq!(back.groups[0].members, vec![peer_id]);
    }

    #[test]
    fn archives_and_restores_independent_group_without_polluting_leader_archives() {
        let db = Db::open_in_memory().unwrap();
        crate::leader::ensure_schema(&db).unwrap();
        let processes = crate::engine::ProcessRegistry::default();
        insert_session(&db, "claude", "a1", "/ws", "Main A1");
        insert_session(&db, "codex", "m1", "/ws", "Member M1");
        let a1 = chat("claude", "a1", "/ws");
        let m1 = chat("codex", "m1", "/ws");
        let snap = add_member_in(&mut db.0.lock(), None, Some(a1.clone()), m1.clone()).unwrap();
        let gid = snap.groups[0].id.clone();

        let (group, roots, independents) = prepare_archive_plan(&db, &processes, &gid).unwrap();
        assert!(roots.is_empty());
        assert_eq!(independents.len(), 2);
        for (_id, meta) in &independents {
            crate::history::reader::archive_session_in(&db, meta).unwrap();
        }
        let archived_snap = commit_archive_tx(&db, &group, &roots).unwrap();
        assert!(archived_snap.groups.is_empty());
        assert_eq!(archived_snap.archived_groups.len(), 1);
        // Independent sessions must never leak into leader_archived_groups.
        let leader_count: i64 = db
            .0
            .lock()
            .query_row("SELECT COUNT(*) FROM leader_archived_groups", [], |r| r.get(0))
            .unwrap();
        assert_eq!(leader_count, 0);
        // Individual restore is blocked while whole collaboration group is archived.
        assert!(ensure_session_not_group_archived(&db.0.lock(), "codex", "m1").is_err());

        // Restoring recovers both independent sessions and active group membership.
        db.0.lock()
            .execute("DELETE FROM session_archives", [])
            .unwrap();
        let restored = commit_restore_tx(&db, &archived_snap.archived_groups[0]).unwrap();
        assert_eq!(restored.groups.len(), 1);
        assert_eq!(restored.groups[0].anchor, a1);
        assert_eq!(restored.groups[0].members, vec![m1]);
        assert!(restored.archived_groups.is_empty());
    }

    #[test]
    fn cleans_up_group_membership_when_independent_session_is_removed() {
        let db = Db::open_in_memory().unwrap();
        let a1 = chat("claude", "a1", "/ws");
        let m1 = chat("codex", "m1", "/ws");
        let m2 = chat("agy", "m2", "/ws");
        let s1 = add_member_in(&mut db.0.lock(), None, Some(a1), m1.clone()).unwrap();
        let gid = s1.groups[0].id.clone();
        add_member_in(&mut db.0.lock(), Some(gid.clone()), None, m2.clone()).unwrap();

        // Deleting old anchor promotes oldest member m1; deleting m1 deletes empty group.
        assert!(on_independent_session_removed(&db.0.lock(), "claude", "a1").unwrap());
        let after_anchor_rm = snapshot(&db).unwrap();
        assert_eq!(after_anchor_rm.groups[0].anchor, m1);
        assert_eq!(after_anchor_rm.groups[0].members, vec![m2.clone()]);

        assert!(on_independent_session_removed(&db.0.lock(), "codex", "m1").unwrap());
        assert!(snapshot(&db).unwrap().groups.is_empty());
    }

    #[test]
    fn builds_bounded_read_only_roster_for_groups_and_omits_standalone_or_archived_chats() {
        let db = Db::open_in_memory().unwrap();
        crate::leader::ensure_schema(&db).unwrap();
        insert_session(&db, "claude", "solo", "/ws", "Solo Chat");
        assert_eq!(
            roster_instructions(&db, "claude", None, "/ws").unwrap(),
            None
        );
        assert_eq!(
            roster_instructions(&db, "claude", Some("solo"), "/ws").unwrap(),
            None
        );

        // Build an explicit + implicit hybrid group, including an archived member and a retired handoff.
        insert_session(&db, "claude", "anchor", "/ws", "Group Anchor Title");
        insert_session(&db, "codex", "active-child", "/ws", "Active Child Title");
        insert_session(&db, "agy", "peer-chat", "/ws", "Peer Analyst");
        insert_branch(
            &db,
            "b-live",
            ("claude", "anchor", "/ws"),
            ("codex", Some("active-child"), "/ws"),
            "running",
            Some("running"),
        );
        insert_branch(
            &db,
            "b-archived",
            ("claude", "anchor", "/ws"),
            ("cursor", Some("arch-child"), "/ws"),
            "completed",
            Some("completed"),
        );
        // Retired handoff successor chain.
        let handoff_rec = json!({
            "id": "b-old", "parentEngine": "claude", "parentSessionId": "anchor", "parentWorkspacePath": "/ws",
            "workspacePath": "/ws", "engine": "claude", "sessionId": "old-child", "title": "Old", "task": "t",
            "state": "handed_off", "handoffTo": { "branchId": "b-live", "requestId": "r", "operationId": "o", "payloadFingerprint": "f" }
        });
        db.0.lock()
            .execute(
                "INSERT INTO leader_branches(id, parent_engine, parent_session_id, workspace_path, engine, session_id, state, record_json, permission)
                 VALUES('b-old', 'claude', 'anchor', '/ws', 'claude', 'old-child', 'handed_off', ?1, 'manual')",
                [handoff_rec.to_string()],
            )
            .unwrap();
        db.0.lock()
            .execute(
                "INSERT INTO session_archives(engine, session_id, workspace_path, snapshot_json, archived_at)
                 VALUES('cursor', 'arch-child', '/ws', '{}', 1)",
                [],
            )
            .unwrap();
        add_member_in(
            &mut db.0.lock(),
            None,
            Some(chat("claude", "anchor", "/ws")),
            chat("agy", "peer-chat", "/ws"),
        )
        .unwrap();

        let peer_roster = roster_instructions(&db, "agy", Some("peer-chat"), "/ws")
            .unwrap()
            .expect("peer should receive group roster");
        assert!(peer_roster.starts_with("[CCGUI Collaboration Group Roster (read-only)]"));
        assert!(peer_roster.contains("[Anchor] Group Anchor Title | engine=claude | session_id=anchor"));
        assert!(peer_roster.contains("[Member] Active Child Title | engine=codex | session_id=active-child | status=active"));
        assert!(peer_roster.contains("[Member] Peer Analyst (you) | engine=agy | session_id=peer-chat | status=idle"));
        assert!(!peer_roster.contains("arch-child"));
        assert!(!peer_roster.contains("old-child"));
        assert!(peer_roster.len() <= MAX_ROSTER_BYTES);

        // Verify 16-member & 1536-byte hard truncation cap.
        for i in 0..24 {
            let sid = format!("many-member-session-{i:02}-xxxxxxxx");
            insert_session(&db, "codex", &sid, "/ws", &format!("Extra Peer {i} With Longer Name"));
            add_member_in(
                &mut db.0.lock(),
                None,
                Some(chat("claude", "anchor", "/ws")),
                chat("codex", &sid, "/ws"),
            )
            .unwrap();
        }
        let capped = roster_instructions(&db, "claude", Some("anchor"), "/ws")
            .unwrap()
            .unwrap();
        assert!(capped.len() <= MAX_ROSTER_BYTES);
        assert!(capped.contains("more members; use list_chats if needed"));
    }
}
