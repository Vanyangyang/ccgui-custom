//! Project membership is independent of workspace registration and session storage.
use crate::event_sink::Emit;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path};

mod storage;
pub(crate) mod management;
pub(crate) use storage::migrate_legacy;
use storage::{StoredMember, StoredProject};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum MemberRole {
    Development,
    Reference,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum MemberStatus {
    Available,
    Missing,
    Changed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMember {
    pub id: String,
    pub path: String,
    pub label: String,
    pub role: MemberRole,
    pub status: MemberStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceProject {
    pub id: String,
    pub name: String,
    pub default_path: String,
    pub members: Vec<ProjectMember>,
    pub source_plugin_id: Option<String>,
    pub source_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMemberInput {
    pub id: String,
    pub path: String,
    pub label: String,
    pub role: MemberRole,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInput {
    pub id: Option<String>,
    pub name: String,
    pub default_path: String,
    pub members: Vec<ProjectMemberInput>,
}

fn valid_text(value: &str, max: usize, field: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.chars().count() > max || value.chars().any(char::is_control)
    {
        return Err(format!("invalid {field}"));
    }
    Ok(())
}

pub(crate) fn normalize_description(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = value else { return Ok(None); };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    valid_text(trimmed, 200, "member description")?;
    Ok(Some(trimmed.to_owned()))
}

pub(crate) fn local_path(value: &str) -> Result<&Path, String> {
    let slash = value.replace('\\', "/");
    // canonicalize() produces a verbatim drive prefix on Windows. UNC shares
    // and device namespaces remain ineligible for native workspace authority.
    #[cfg(windows)]
    let local_verbatim = matches!(Path::new(value).components().next(),
        Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::VerbatimDisk(_)));
    #[cfg(not(windows))]
    let local_verbatim = false;
    if value.trim() != value
        || value.chars().any(char::is_control)
        || (slash.starts_with("//") && !local_verbatim)
        || slash.contains("://")
        || !Path::new(value).is_absolute()
    {
        return Err("project member must be an absolute local directory".into());
    }
    Ok(Path::new(value))
}

pub(crate) fn identity(path: &Path) -> Result<String, String> {
    if !path.is_dir() {
        return Err("project member directory is missing".into());
    }
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    let value = canonical.to_str().ok_or("directory path is not Unicode")?;
    #[cfg(windows)]
    let value = value
        .strip_prefix("\\\\?\\")
        .unwrap_or(value)
        .replace('\\', "/")
        .to_lowercase();
    #[cfg(not(windows))]
    let value = value.to_owned();
    if value.starts_with("UNC/") || value.starts_with("unc/") || value.starts_with("//") {
        return Err("remote directories are not project members".into());
    }
    Ok(value.trim_end_matches('/').to_owned())
}

fn registered_roots(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT path,meta FROM workspaces")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut roots = Vec::new();
    for row in rows {
        let (path, meta) = row.map_err(|e| e.to_string())?;
        if let Some(meta) = meta {
            // Unreadable transport metadata cannot establish local authorization.
            let Ok(meta) = serde_json::from_str::<serde_json::Value>(&meta) else {
                continue;
            };
            if meta.get("wsl").is_some() || meta.get("remote").is_some() {
                continue;
            }
        }
        if let Ok(path) = local_path(&path) {
            if let Ok(root) = identity(path) {
                roots.push(root);
            }
        }
    }
    Ok(roots)
}

fn covered(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| {
        path == root
            || path
                .strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn member_status(path: &str, stored: &str, roots: &[String]) -> MemberStatus {
    let Ok(path) = local_path(path) else {
        return MemberStatus::Changed;
    };
    if !path.exists() {
        return MemberStatus::Missing;
    }
    match identity(path) {
        Ok(current) if current == stored && covered(&current, roots) => MemberStatus::Available,
        _ => MemberStatus::Changed,
    }
}

pub(crate) fn list_inner(conn: &Connection) -> Result<Vec<WorkspaceProject>, String> {
    let roots = registered_roots(conn)?;
    Ok(storage::read(conn)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|project| materialize(project, &roots))
        .collect())
}

/// Exact project membership for background extraction; never infer a project
/// from an ancestor directory or from sidebar placement.
#[derive(Default)]
pub(crate) struct MemorySourceContext {
    pub(crate) archived: Vec<String>,
    pub(crate) host_source: Option<std::path::PathBuf>,
}

/// Resolve external stores before the caller acquires the application DB lock.
pub(crate) fn read_memory_source_context() -> Result<MemorySourceContext, String> {
    let archived = crate::settings::read_settings()
        .map_err(|_| "workspace_settings_unavailable")?.archived_workspaces;
    let host_source = crate::creator_skill::registered_self_update_source_root(&crate::paths::app_home())
        .map_err(|_| "host_source_unavailable")?;
    Ok(MemorySourceContext { archived, host_source })
}

pub(crate) fn authorize_memory_source(
    conn: &Connection, plugin: &str, project_id: &str, workspace: &str, development: bool,
    context: &MemorySourceContext,
) -> Result<String, String> {
    authorize_memory_source_with_archives(conn, plugin, project_id, workspace, development,
        &context.archived, context.host_source.as_deref())
}

fn authorize_memory_source_with_archives(
    conn: &Connection, plugin: &str, project_id: &str, workspace: &str, development: bool,
    archived: &[String], host_source: Option<&Path>,
) -> Result<String, String> {
    let current = identity(local_path(workspace)?)?;
    let roots = registered_roots(conn).map_err(|_| "workspace_storage_unavailable")?;
    // Inspect registered nodes themselves: neither ancestors nor name prefixes
    // establish host identity, and each checkout can be independently protected.
    if roots.iter().any(|root| root == &current
        && Path::new(root).join("scripts/self-update-build.mjs").is_file()
        && Path::new(root).join("src-tauri/tauri.conf.json").is_file()) {
        return Err("host_source_project_excluded".into());
    }
    if let Some(host_source) = host_source {
        let host_path = local_path(host_source.to_str().ok_or("host_source_unavailable")?)
            .map_err(|_| "host_source_unavailable")?;
        let host = identity(host_path)
            .map_err(|_| "host_source_unavailable")?;
        if host == current {
            return Err("host_source_project_excluded".into());
        }
    }
    let project = storage::read(conn).map_err(|_| "project_storage_unavailable")?.into_iter()
        .find(|p| p.id == project_id).ok_or("project_not_registered")?;
    if project.source_plugin_id.as_deref().is_some_and(|owner| owner != plugin) {
        return Err("foreign_project_owner".into());
    }
    let same_spelling = |a: &str, b: &str| {
        #[cfg(windows)] { a.replace('\\', "/").trim_end_matches('/').to_lowercase() == b.replace('\\', "/").trim_end_matches('/').to_lowercase() }
        #[cfg(not(windows))] { a.trim_end_matches('/') == b.trim_end_matches('/') }
    };
    let member = project.members.iter().find(|m| same_spelling(&m.path, workspace) && m.canonical_identity == current
        && member_status(&m.path, &m.canonical_identity, &roots) == MemberStatus::Available
        && (!development || m.role == MemberRole::Development)).ok_or("exact_project_member_required")?;
    // Membership alone does not prove an executable/local workspace registration.
    let mut query = conn.prepare("SELECT id,path,meta FROM workspaces").map_err(|_|"workspace_storage_unavailable")?;
    let rows = query.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?))).map_err(|_|"workspace_storage_unavailable")?.collect::<Result<Vec<_>,_>>().map_err(|_|"workspace_storage_unavailable")?;
    let rows: Vec<_> = rows.into_iter().filter(|(_,path,_)| same_spelling(path,workspace)).collect();
    if rows.is_empty() || rows.iter().any(|(id,_,meta)| archived.contains(id) || meta.as_ref().is_some_and(|s| serde_json::from_str::<serde_json::Value>(s).map_or(true,|v|v.get("wsl").is_some() || v.get("remote").is_some()))) {
        return Err("workspace_not_local_or_archived".into());
    }
    Ok(format!("{}:{}:{}:{:?}", project.id, member.id, current, member.role))
}

fn materialize(project: StoredProject, roots: &[String]) -> WorkspaceProject {
    WorkspaceProject {
        id: project.id,
        name: project.name,
        default_path: project.default_path,
        source_plugin_id: project.source_plugin_id,
        source_key: project.source_key,
        members: project
            .members
            .into_iter()
            .map(|m| ProjectMember {
                status: member_status(&m.path, &m.canonical_identity, roots),
                id: m.id,
                path: m.path,
                label: m.label,
                role: m.role,
                description: m.description,
            })
            .collect(),
    }
}

pub(crate) fn save_inner(
    conn: &mut Connection,
    input: ProjectInput,
    owner: Option<(&str, &str)>,
) -> Result<WorkspaceProject, String> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let result = save_in_transaction(&tx, input, owner)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(result)
}

// Callers own an immediate transaction, including AI optimistic concurrency checks.
fn save_in_transaction(
    conn: &Connection,
    input: ProjectInput,
    owner: Option<(&str, &str)>,
) -> Result<WorkspaceProject, String> {
    valid_text(&input.name, 120, "project name")?;
    if input.members.is_empty() || input.members.len() > 32 {
        return Err("projects require 1 to 32 members".into());
    }
    if !input.members.iter().any(|m| m.path == input.default_path) {
        return Err("defaultPath must exactly match a member path".into());
    }
    let mut projects = storage::read(conn).map_err(|e| e.to_string())?;
    let id = if let Some((plugin, key)) = owner {
        valid_text(plugin, 200, "source plugin")?;
        valid_text(key, 200, "source key")?;
        let existing = projects
            .iter()
            .find(|p| {
                p.source_plugin_id.as_deref() == Some(plugin)
                    && p.source_key.as_deref() == Some(key)
            })
            .map(|p| p.id.clone());
        if input.id.is_some() && input.id != existing {
            return Err("project source ownership mismatch".into());
        }
        existing.unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    } else {
        input
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    };
    let previous = projects.iter().find(|p| p.id == id);
    if let Some(previous) = previous {
        if previous
            .source_plugin_id
            .as_deref()
            .zip(previous.source_key.as_deref())
            != owner
        {
            return Err("plugin-owned projects must be updated by their source".into());
        }
    } else if input.id.is_some() {
        return Err("unknown project".into());
    }
    let roots = registered_roots(conn)?;
    let mut ids = HashSet::new();
    let mut identities = HashSet::new();
    let mut validated = Vec::new();
    for member in &input.members {
        valid_text(&member.id, 200, "member id")?;
        valid_text(&member.label, 120, "member label")?;
        normalize_description(member.description.as_deref())?;
        let path = local_path(&member.path)?;
        if !ids.insert(&member.id) {
            return Err("duplicate member id".into());
        }
        let old = previous.and_then(|p| p.members.iter().find(|m| m.id == member.id));
        // Preserve the recorded identity for an unchanged member even while offline or
        // retargeted. Editing a label must never silently accept a different link target.
        let canonical = match old {
            Some(old) if old.path == member.path => old.canonical_identity.clone(),
            _ => {
                let canonical = identity(path)?;
                if !covered(&canonical, &roots) {
                    return Err("member is outside registered local workspaces".into());
                }
                canonical
            }
        };
        if !identities.insert(canonical.clone()) {
            return Err("duplicate member directory".into());
        }
        validated.push(canonical);
    }
    let saved = StoredProject {
        id: id.clone(),
        name: input.name,
        default_path: input.default_path,
        source_plugin_id: owner.map(|o| o.0.to_owned()),
        source_key: owner.map(|o| o.1.to_owned()),
        members: input
            .members
            .into_iter()
            .zip(validated)
            .map(|(m, canonical_identity)| {
                let description = normalize_description(m.description.as_deref())?;
                Ok(StoredMember {
                    id: m.id,
                    path: m.path,
                    label: m.label,
                    role: m.role,
                    description,
                    canonical_identity,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
    };
    if let Some(index) = projects.iter().position(|p| p.id == id) {
        projects[index] = saved.clone();
    } else {
        projects.push(saved.clone());
    }
    storage::write(conn, &projects).map_err(|e| e.to_string())?;
    Ok(materialize(saved, &roots))
}

pub(crate) fn remove_inner(conn: &Connection, id: &str) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut projects = storage::read(&tx).map_err(|e| e.to_string())?;
    projects.retain(|p| p.id != id);
    // Retain the empty snapshot; it also records completion of legacy import.
    storage::write(&tx, &projects).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn list_workspace_projects(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<WorkspaceProject>, String> {
    list_inner(&state.db.0.lock())
}

#[tauri::command]
pub fn save_workspace_project(
    state: tauri::State<'_, crate::AppState>,
    input: ProjectInput,
) -> Result<WorkspaceProject, String> {
    let result = save_inner(&mut state.db.0.lock(), input, None)?;
    state
        .emitters
        .emit_json("workspace-projects://changed", "null");
    Ok(result)
}

#[tauri::command]
pub fn remove_workspace_project(
    state: tauri::State<'_, crate::AppState>,
    id: String,
) -> Result<(), String> {
    remove_inner(&state.db.0.lock(), &id)?;
    state
        .emitters
        .emit_json("workspace-projects://changed", "null");
    Ok(())
}

pub(crate) fn publish_workspace_project(
    state: &crate::AppState,
    source_plugin_id: &str,
    source_key: &str,
    input: ProjectInput,
) -> Result<WorkspaceProject, String> {
    let result = save_inner(
        &mut state.db.0.lock(),
        input,
        Some((source_plugin_id, source_key)),
    )?;
    state
        .emitters
        .emit_json("workspace-projects://changed", "null");
    Ok(result)
}

pub(crate) const WORKSPACE_ROUTING_HEADER: &str = "[CCGUI Workspace Routing Map (read-only)]";
const MAX_ROUTING_WORKSPACES: usize = 24;
const MAX_ROUTING_BYTES: usize = 4096;

/// Read-only workspace routing context for local conversations.
/// - Lists matching `WorkspaceProject`s (with default root, labels, paths and
///   responsibility notes); when outside any project, expands registered
///   projects first and lists remaining standalone workspaces without duplication.
/// - When inside a sub-project, compactly surfaces other registered projects so
///   single-member projects never mask sibling project groups.
/// - If `current_workspace` contains nested registered local child workspaces,
///   adds a gentle reminder to dispatch via `task_spawn(workspace_path)` rather
///   than editing across workspace boundaries.
pub(crate) fn routing_instructions(
    db: &crate::db::Db,
    current_workspace: &str,
) -> Result<Option<String>, String> {
    routing_instructions_for_engine(db, current_workspace, None)
}

pub(crate) fn routing_instructions_for_engine(
    db: &crate::db::Db,
    current_workspace: &str,
    engine: Option<&str>,
) -> Result<Option<String>, String> {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let conn = db.0.lock();
    let denied = match engine {
        Some(engine) => crate::workspace_engine_access::DeniedSet::from_map(
            &conn,
            &settings.workspace_denied_engines,
            engine,
        )?,
        None => crate::workspace_engine_access::DeniedSet::default(),
    };
    routing_instructions_inner_with_denied(&conn, current_workspace, &settings.archived_workspaces, &denied)
}

#[cfg(test)]
pub(crate) fn routing_instructions_inner(
    conn: &Connection,
    current_workspace: &str,
    archived: &[String],
) -> Result<Option<String>, String> {
    routing_instructions_inner_with_denied(
        conn,
        current_workspace,
        archived,
        &crate::workspace_engine_access::DeniedSet::default(),
    )
}

pub(crate) fn routing_instructions_inner_with_denied(
    conn: &Connection,
    current_workspace: &str,
    archived: &[String],
    denied: &crate::workspace_engine_access::DeniedSet,
) -> Result<Option<String>, String> {
    let Ok(current_path) = local_path(current_workspace) else {
        return Ok(None);
    };
    let Ok(current_id) = identity(current_path) else {
        return Ok(None);
    };
    if denied.denies_path(current_workspace) || denied.denies_path(&current_id) {
        return Ok(None);
    }
    let has_workspaces: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workspaces')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !has_workspaces {
        return Ok(None);
    }
    let columns: Vec<String> = conn
        .prepare("PRAGMA table_info(workspaces)")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let has_name_col = columns.iter().any(|c| c == "name");
    let has_meta_col = columns.iter().any(|c| c == "meta");
    let query_sql = match (has_name_col, has_meta_col) {
        (true, true) => "SELECT id,path,name,meta FROM workspaces ORDER BY path",
        (false, true) => "SELECT id,path,'',meta FROM workspaces ORDER BY path",
        (true, false) => "SELECT id,path,name,NULL FROM workspaces ORDER BY path",
        (false, false) => "SELECT id,path,'',NULL FROM workspaces ORDER BY path",
    };
    let mut stmt = conn.prepare(query_sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut local_workspaces: Vec<(String, String, String)> = Vec::new();
    for row in rows {
        let (id, path, raw_name, meta) = row.map_err(|e| e.to_string())?;
        if archived.contains(&id)
            || denied.denies_workspace_id(&id)
            || denied.denies_path(&path)
        {
            continue;
        }
        if let Some(meta) = meta {
            let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&meta) else {
                continue;
            };
            if parsed.get("wsl").is_some() || parsed.get("remote").is_some() {
                continue;
            }
        }
        if let Ok(local) = local_path(&path) {
            if let Ok(canon) = identity(local) {
                if !local_workspaces.iter().any(|(_, c, _)| c == &canon) {
                    let display_name = if raw_name.trim().is_empty() {
                        local
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.clone())
                    } else {
                        raw_name
                    };
                    local_workspaces.push((path, canon, display_name));
                }
            }
        }
    }
    let current_prefix = format!("{current_id}/");
    let nested: Vec<&(String, String, String)> = local_workspaces
        .iter()
        .filter(|(_, canon, _)| canon.starts_with(&current_prefix))
        .collect();
    let has_kv: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='plugin_kv')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let projects: Vec<StoredProject> = if has_kv {
        storage::read(conn)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut project| {
                if !denied.is_empty() {
                    project.members.retain(|member| {
                        !denied.denies_path(&member.path)
                            && !denied.denies_path(&member.canonical_identity)
                    });
                }
                (!project.members.is_empty()).then_some(project)
            })
            .collect()
    } else {
        Vec::new()
    };
    let (matching_projects, other_projects): (Vec<&StoredProject>, Vec<&StoredProject>) = projects
        .iter()
        .partition(|project| {
            project.members.iter().any(|member| {
                member.canonical_identity == current_id
                    || crate::leader::same_workspace(&member.path, current_workspace)
            })
        });
    let other_workspaces: Vec<&(String, String, String)> = local_workspaces
        .iter()
        .filter(|(_, canon, _)| canon != &current_id)
        .collect();

    if matching_projects.is_empty()
        && other_projects.is_empty()
        && nested.is_empty()
        && other_workspaces.is_empty()
    {
        return Ok(None);
    }

    let matching_member_ids: HashSet<&str> = matching_projects
        .iter()
        .flat_map(|p| p.members.iter().map(|m| m.canonical_identity.as_str()))
        .collect();

    let mut footer_lines: Vec<String> = Vec::new();
    if !nested.is_empty() {
        let nested_list = nested
            .iter()
            .take(12)
            .map(|(path, canon, name)| {
                if matching_member_ids.contains(canon.as_str()) {
                    name.clone()
                } else {
                    format!("{name} ({path})")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        footer_lines.push(format!(
            "Nested atomic workspaces under current directory (each owns its own skills/rules; prefer task_spawn(workspace_path) instead of editing across boundaries): {nested_list}"
        ));
    }
    footer_lines.push("Solve tasks directly in your current workspace when atomic here; dispatch via task_spawn(workspace_path) when another workspace's skills, rules or files are needed.".into());

    let footer_bytes: usize = footer_lines.iter().map(|l| l.len() + 1).sum();
    let body_budget = MAX_ROUTING_BYTES.saturating_sub(footer_bytes);

    let format_project_header = |project: &StoredProject| -> String {
        let visible_default = project
            .members
            .iter()
            .any(|m| m.path == project.default_path)
            && !denied.denies_path(&project.default_path);
        if visible_default {
            format!("Project: {} (default root: {})", project.name, project.default_path)
        } else {
            format!("Project: {}", project.name)
        }
    };

    let mut lines: Vec<String> = vec![WORKSPACE_ROUTING_HEADER.into()];
    let mut shown_project_canonicals: HashSet<&str> = HashSet::new();

    let expand_projects: &[&StoredProject] = if !matching_projects.is_empty() {
        &matching_projects
    } else {
        &other_projects
    };
    let summary_projects: &[&StoredProject] = if !matching_projects.is_empty() {
        &other_projects
    } else {
        &[]
    };

    for project in expand_projects {
        let header = format_project_header(project);
        let used: usize = lines.iter().map(|l| l.len() + 1).sum();
        if used + header.len() + 1 > body_budget {
            break;
        }
        lines.push(header);
        let mut omitted = 0usize;
        for member in &project.members {
            let is_current = member.canonical_identity == current_id
                || crate::leader::same_workspace(&member.path, current_workspace);
            if is_current && matching_projects.is_empty() {
                continue;
            }
            let current_tag = if is_current { "[Current] " } else { "" };
            let role_tag = if member.role == MemberRole::Reference {
                "[Read-only] "
            } else {
                ""
            };
            let entry = match member.description.as_deref().filter(|d| !d.trim().is_empty()) {
                Some(desc) => format!(
                    "- {current_tag}{role_tag}{} ({}): {}",
                    member.label, member.path, desc
                ),
                None => format!("- {current_tag}{role_tag}{} ({})", member.label, member.path),
            };
            let used: usize = lines.iter().map(|l| l.len() + 1).sum();
            if used + entry.len() + 64 > body_budget {
                omitted += 1;
                continue;
            }
            lines.push(entry);
            shown_project_canonicals.insert(member.canonical_identity.as_str());
        }
        if omitted > 0 {
            lines.push(format!(
                "- ... and {omitted} more project members (call get_workspace_organization)"
            ));
        }
    }

    if !summary_projects.is_empty() {
        let section = "Other workspace projects (call get_workspace_organization for member details):";
        let used: usize = lines.iter().map(|l| l.len() + 1).sum();
        if used + section.len() + 96 <= body_budget {
            let mut added_any = false;
            for project in summary_projects {
                let visible_default = project
                    .members
                    .iter()
                    .any(|m| m.path == project.default_path)
                    && !denied.denies_path(&project.default_path);
                let line = if visible_default {
                    format!(
                        "- {} (default root: {}, {} members)",
                        project.name,
                        project.default_path,
                        project.members.len()
                    )
                } else {
                    format!("- {} ({} members)", project.name, project.members.len())
                };
                let current_used: usize = lines.iter().map(|l| l.len() + 1).sum::<usize>()
                    + if added_any { 0 } else { section.len() + 1 };
                if current_used + line.len() + 64 > body_budget {
                    break;
                }
                if !added_any {
                    lines.push(section.into());
                    added_any = true;
                }
                lines.push(line);
            }
        }
    }

    if matching_projects.is_empty() {
        let standalone_workspaces: Vec<&&(String, String, String)> = other_workspaces
            .iter()
            .filter(|(_, canon, _)| !shown_project_canonicals.contains(canon.as_str()))
            .collect();
        if !standalone_workspaces.is_empty() {
            let section = "Registered local workspaces (call get_workspace_organization for full details):";
            let used: usize = lines.iter().map(|l| l.len() + 1).sum();
            if used + section.len() + 64 <= body_budget {
                lines.push(section.into());
                let mut shown = 0usize;
                for (path, _, name) in &standalone_workspaces {
                    if shown >= MAX_ROUTING_WORKSPACES {
                        break;
                    }
                    let candidate = format!("- {name} ({path})");
                    let current_bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
                    if current_bytes + candidate.len() + 96 > body_budget {
                        break;
                    }
                    lines.push(candidate);
                    shown += 1;
                }
                if shown < standalone_workspaces.len() {
                    lines.push(format!(
                        "- ... and {} more workspaces (call get_workspace_organization to inspect all)",
                        standalone_workspaces.len() - shown
                    ));
                }
            }
        }
    }
    lines.extend(footer_lines);

    let mut out = String::new();
    for line in lines {
        if !out.is_empty() && out.len() + 1 + line.len() > MAX_ROUTING_BYTES {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod memory_tests;
