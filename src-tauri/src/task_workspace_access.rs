//! Human-managed, directional execution-workspace grants. Project membership,
//! inherited engine permissions and parent/child ownership stay independent.
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State, WebviewWindow};

const NAMESPACE: &str = "$ccgui-task-workspace-access";
const MAX_GRANTS: usize = 128;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    id: String,
    path: String,
    label: String,
    available: bool,
    reason: Option<String>,
    target_allowed: bool,
    target_reason: Option<String>,
    #[serde(skip)]
    identity: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Grant {
    id: String,
    parent_workspace_id: String,
    parent_path: String,
    parent_identity: String,
    target_workspace_id: String,
    target_path: String,
    target_identity: String,
    created_at: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantView {
    id: String,
    parent_workspace_id: String,
    parent_path: String,
    target_workspace_id: String,
    target_path: String,
    created_at: u64,
    available: bool,
    reason: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    workspaces: Vec<WorkspaceEntry>,
    grants: Vec<GrantView>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantRequest {
    parent_workspace_id: String,
    target_workspace_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantResponse {
    granted: bool,
    catalog: Catalog,
}

fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("task_workspace_access_main_window_required".into())
    }
}

fn workspaces(conn: &Connection, archived: &[String]) -> Result<Vec<WorkspaceEntry>, String> {
    let mut stmt = conn
        .prepare("SELECT id,path,meta FROM workspaces ORDER BY path,id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    rows.into_iter()
        .map(|(id, path, raw)| {
            let meta = raw
                .as_deref()
                .map(serde_json::from_str::<serde_json::Value>)
                .transpose();
            let label = std::path::Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&path)
                .to_owned();
            let mut reason = if archived.contains(&id) {
                Some("archived")
            } else if meta.is_err()
                || meta
                    .as_ref()
                    .ok()
                    .and_then(|m| m.as_ref())
                    .is_some_and(|m| !m.is_object())
            {
                Some("invalid_metadata")
            } else if meta
                .as_ref()
                .ok()
                .and_then(|m| m.as_ref())
                .is_some_and(|m| m.get("remote").is_some() || m.get("wsl").is_some())
            {
                Some("remote")
            } else {
                None
            };
            let identity = crate::workspace_projects::local_path(&path)
                .and_then(crate::workspace_projects::identity)
                .ok();
            if reason.is_none() && identity.is_none() {
                reason = Some("missing");
            }
            let target_reason = if let Some(reason) = reason {
                Some(reason)
            } else {
                crate::workspace_projects::external_task_target_reason(
                    conn,
                    &path,
                    identity.as_deref().unwrap(),
                )?
            };
            Ok(WorkspaceEntry {
                id,
                path,
                label,
                available: reason.is_none(),
                reason: reason.map(str::to_owned),
                target_allowed: target_reason.is_none(),
                target_reason: target_reason.map(str::to_owned),
                identity,
            })
        })
        .collect()
}

fn load(conn: &Connection) -> Result<Vec<Grant>, String> {
    let mut stmt = conn
        .prepare("SELECT key,value FROM plugin_kv WHERE plugin_id=?1 ORDER BY key")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([NAMESPACE], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if rows.len() > MAX_GRANTS {
        return Err("task_workspace_access_invalid_storage".into());
    }
    rows.into_iter()
        .map(|(key, raw)| {
            let grant: Grant =
                serde_json::from_str(&raw).map_err(|_| "task_workspace_access_invalid_storage")?;
            if grant.id != key
                || uuid::Uuid::parse_str(&key).is_err()
                || grant.parent_workspace_id.is_empty()
                || grant.target_workspace_id.is_empty()
                || grant.parent_workspace_id == grant.target_workspace_id
                || grant.parent_identity.is_empty()
                || grant.target_identity.is_empty()
                || grant.parent_path.is_empty()
                || grant.target_path.is_empty()
            {
                return Err("task_workspace_access_invalid_storage".into());
            }
            Ok(grant)
        })
        .collect()
}

fn grant_reason(grant: &Grant, entries: &[WorkspaceEntry]) -> Option<String> {
    let Some(parent) = entries.iter().find(|w| w.id == grant.parent_workspace_id) else {
        return Some("unregistered".into());
    };
    let Some(target) = entries.iter().find(|w| w.id == grant.target_workspace_id) else {
        return Some("unregistered".into());
    };
    if !parent.available {
        return parent.reason.clone().or(Some("missing".into()));
    }
    if !target.target_allowed {
        return target.target_reason.clone().or(Some("missing".into()));
    }
    if parent.path != grant.parent_path
        || target.path != grant.target_path
        || parent.identity.as_deref() != Some(&grant.parent_identity)
        || target.identity.as_deref() != Some(&grant.target_identity)
    {
        return Some("changed".into());
    }
    if parent.identity == target.identity {
        return Some("same_workspace".into());
    }
    None
}

fn catalog(conn: &Connection, archived: &[String]) -> Result<Catalog, String> {
    let workspaces = workspaces(conn, archived)?;
    let grants = load(conn)?
        .into_iter()
        .map(|grant| {
            let reason = grant_reason(&grant, &workspaces);
            GrantView {
                id: grant.id,
                parent_workspace_id: grant.parent_workspace_id,
                parent_path: grant.parent_path,
                target_workspace_id: grant.target_workspace_id,
                target_path: grant.target_path,
                created_at: grant.created_at,
                available: reason.is_none(),
                reason,
            }
        })
        .collect();
    Ok(Catalog { workspaces, grants })
}

fn prepare(
    conn: &Connection,
    archived: &[String],
    request: &GrantRequest,
) -> Result<Grant, String> {
    let entries = workspaces(conn, archived)?;
    let parent = entries
        .iter()
        .find(|w| w.id == request.parent_workspace_id && w.available)
        .ok_or("task_workspace_access_source_unavailable")?;
    let target = entries
        .iter()
        .find(|w| w.id == request.target_workspace_id && w.available && w.target_allowed)
        .ok_or("task_workspace_access_target_unavailable")?;
    if parent.identity == target.identity {
        return Err("task_workspace_access_same_workspace".into());
    }
    Ok(Grant {
        id: uuid::Uuid::new_v4().to_string(),
        parent_workspace_id: parent.id.clone(),
        parent_path: parent.path.clone(),
        parent_identity: parent.identity.clone().unwrap(),
        target_workspace_id: target.id.clone(),
        target_path: target.path.clone(),
        target_identity: target.identity.clone().unwrap(),
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    })
}

fn same_binding(a: &Grant, b: &Grant) -> bool {
    a.parent_workspace_id == b.parent_workspace_id
        && a.target_workspace_id == b.target_workspace_id
        && a.parent_path == b.parent_path
        && a.target_path == b.target_path
        && a.parent_identity == b.parent_identity
        && a.target_identity == b.target_identity
}

fn commit(conn: &Connection, archived: &[String], prepared: &Grant) -> Result<(), String> {
    let latest = prepare(
        conn,
        archived,
        &GrantRequest {
            parent_workspace_id: prepared.parent_workspace_id.clone(),
            target_workspace_id: prepared.target_workspace_id.clone(),
        },
    )?;
    if !same_binding(&latest, prepared) {
        return Err("task_workspace_access_changed_during_confirmation".into());
    }
    let existing = load(conn)?;
    let previous = existing.iter().find(|g| {
        g.parent_workspace_id == prepared.parent_workspace_id
            && g.target_workspace_id == prepared.target_workspace_id
    });
    if previous.is_none() && existing.len() >= MAX_GRANTS {
        return Err("task_workspace_access_limit_reached".into());
    }
    let mut value = prepared.clone();
    if let Some(previous) = previous {
        value.id = previous.id.clone();
    }
    conn.execute("INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3) ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
        params![NAMESPACE, value.id, serde_json::to_string(&value).map_err(|e| e.to_string())?]).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn authorize(
    conn: &Connection,
    archived: &[String],
    parent: &str,
    target: &str,
) -> Result<(), String> {
    let entries = workspaces(conn, archived)?;
    for grant in load(conn)? {
        if crate::leader::same_workspace(&grant.parent_path, parent)
            && crate::leader::same_workspace(&grant.target_path, target)
            && grant_reason(&grant, &entries).is_none()
        {
            return Ok(());
        }
    }
    Err("Cross-workspace target is outside the parent's project and has no explicit permission. Register the local workspace, then grant this source → target pair in Settings > Collaboration > Cross-workspace dispatch permissions. Reference, remote and archived targets remain unavailable.".into())
}

/// Repeat authorization after asynchronous launch preparation, immediately
/// before process creation or a native model-turn submission. Workers read the
/// same durable ledger, so a capsule captured before revocation is insufficient.
pub(crate) fn recheck_launch(
    db: &crate::db::Db,
    run_id: &str,
    engine: &str,
    workspace: &str,
) -> Result<(), String> {
    if !crate::leader::is_managed_child(run_id) {
        return Ok(());
    }
    recheck_managed_launch(db, run_id, engine, workspace)
}

pub(crate) fn recheck_managed_launch(
    db: &crate::db::Db,
    run_id: &str,
    engine: &str,
    workspace: &str,
) -> Result<(), String> {
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let conn = db.0.lock();
    let mut query = conn.prepare("SELECT record_json FROM leader_branches WHERE engine=?1 AND json_extract(record_json,'$.runId')=?2")
        .map_err(|e| e.to_string())?;
    let rows = query
        .query_map(params![engine, run_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if rows.len() != 1 {
        return Err("Managed task launch reservation is unavailable".into());
    }
    let branch: crate::leader::LeaderBranch =
        serde_json::from_str(&rows[0]).map_err(|_| "Invalid managed task launch reservation")?;
    if branch.engine != engine
        || branch.run_id.as_deref() != Some(run_id)
        || !crate::leader::same_workspace(&branch.workspace_path, workspace)
        || !matches!(branch.state.as_str(), "starting" | "running" | "waiting")
        || branch.cost_approval.is_some()
    {
        return Err("Managed task launch reservation changed".into());
    }
    crate::leader::authorize_task_workspace(&conn, &archived, branch.parent_workspace(), workspace)
}

#[tauri::command]
pub fn list_task_workspace_access(
    window: WebviewWindow,
    state: State<'_, crate::AppState>,
) -> Result<Catalog, String> {
    main_only(&window)?;
    catalog(
        &state.db.0.lock(),
        &crate::settings::read_settings()?.archived_workspaces,
    )
}

#[tauri::command]
pub async fn grant_task_workspace_access(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, crate::AppState>,
    request: GrantRequest,
) -> Result<GrantResponse, String> {
    main_only(&window)?;
    let settings = crate::settings::read_settings()?;
    let prepared = {
        let conn = state.db.0.lock();
        let prepared = prepare(&conn, &settings.archived_workspaces, &request)?;
        if load(&conn)?.iter().any(|g| same_binding(g, &prepared)) {
            return Ok(GrantResponse {
                granted: true,
                catalog: catalog(&conn, &settings.archived_workspaces)?,
            });
        }
        prepared
    };
    let zh = settings.language.starts_with("zh");
    let field = |label: &str, value: &str| crate::host_confirmation::ConfirmationField {
        label: label.into(),
        value: value.into(),
    };
    let accepted = crate::host_confirmation::show(&app, &window, crate::host_confirmation::ConfirmationContent {
        title: if zh { "允许跨工作区派发子任务？" } else { "Allow cross-workspace child tasks?" }.into(),
        message: if zh { "此许可适用于来源工作区的会话，只允许向下面这个目标派发受管子任务。子任务仍继承父权限，项目成员和父子归属不变。可在设置中撤销；撤销不停止已经运行的任务。" }
            else { "This permits chats in the source workspace to dispatch managed children to this exact target. Children retain inherited permissions. Project membership and task ownership stay unchanged. Revoking blocks future launches; it does not stop running tasks." }.into(),
        fields: vec![field(if zh { "来源工作区" } else { "Source workspace" }, &prepared.parent_path),
            field(if zh { "目标工作区" } else { "Target workspace" }, &prepared.target_path),
            field(if zh { "来源实际目录" } else { "Resolved source directory" }, &prepared.parent_identity),
            field(if zh { "目标实际目录" } else { "Resolved target directory" }, &prepared.target_identity)],
        sections: vec![], confirm_label: if zh { "允许此派发方向" } else { "Allow this direction" }.into(),
        dismiss_label: if zh { "取消" } else { "Cancel" }.into(), dark: settings.theme == "dark", language: settings.language,
    }).await?;
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let mut conn = state.db.0.lock();
    if accepted {
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        commit(&tx, &archived, &prepared)?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(GrantResponse {
        granted: accepted,
        catalog: catalog(&conn, &archived)?,
    })
}

#[tauri::command]
pub fn revoke_task_workspace_access(
    window: WebviewWindow,
    state: State<'_, crate::AppState>,
    grant_id: String,
) -> Result<Catalog, String> {
    main_only(&window)?;
    if uuid::Uuid::parse_str(&grant_id).is_err() {
        return Err("task_workspace_access_invalid_id".into());
    }
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let conn = state.db.0.lock();
    conn.execute(
        "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
        params![NAMESPACE, grant_id],
    )
    .map_err(|e| e.to_string())?;
    catalog(&conn, &archived)
}

#[cfg(test)]
pub(crate) fn grant_for_test(
    conn: &Connection,
    parent_id: &str,
    target_id: &str,
) -> Result<(), String> {
    let value = prepare(
        conn,
        &[],
        &GrantRequest {
            parent_workspace_id: parent_id.into(),
            target_workspace_id: target_id.into(),
        },
    )?;
    commit(conn, &[], &value)
}

#[cfg(test)]
mod tests;
