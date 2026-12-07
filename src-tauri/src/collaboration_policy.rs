//! Native authority for the host workspace tools. Paths come from tool inputs,
//! but roles, directory ownership and session identity always come from the host.
use crate::{db::Db, leader::Caller};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub(crate) mod cards;
mod execution;
mod file_access;
mod local_file;

/// Automatic native engine role lockdown is disabled: ordinary chats and
/// collaboration sessions run natively in their assigned workspace so each
/// workspace's own skills, prompts, MCP and settings work intact, while
/// cross-workspace delegation uses `task_spawn(workspace_path)`.
pub(crate) const AUTO_NATIVE_ROLE_ISOLATION: bool = false;

/// Runtime helper for `AUTO_NATIVE_ROLE_ISOLATION`. In production builds this
/// is always the compile-time constant `false`; under `test-harness` integration
/// tests, isolated child fixtures may explicitly opt into `1` to verify the
/// full native role-isolation contract end-to-end.
pub(crate) fn auto_native_role_isolation() -> bool {
    #[cfg(feature = "test-harness")]
    {
        if std::env::var("CCGUI_TEST_AUTO_NATIVE_ROLE_ISOLATION").as_deref() == Ok("1") {
            return true;
        }
    }
    AUTO_NATIVE_ROLE_ISOLATION
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRole {
    Main,
    Collaborator,
}

#[derive(Clone, Debug)]
pub(crate) struct RoleScope {
    pub workspace: PathBuf,
    pub excluded: Vec<PathBuf>,
    pub role: SessionRole,
}

#[derive(Clone)]
struct Workspace {
    registered: String,
    absolute: PathBuf,
    available: bool,
}

struct Registry(Vec<Workspace>);

// Compare complete components; an adjacent directory with a common string prefix
// is a different owner. dunce normalizes the verbatim form produced on Windows.
fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_owned()
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

// A target need not exist yet. Resolve real existing ancestors before appending
// missing components. Never turn a dangling link into an ordinary new file.
fn resolve_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("A local absolute path is required".into());
    }
    let mut remaining = Vec::new();
    let mut current = path;
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => {
                let mut absolute =
                    dunce::canonicalize(current).map_err(|_| "Cannot resolve local path")?;
                if !remaining.is_empty() && !absolute.is_dir() {
                    return Err("A path component is not a directory".into());
                }
                for tail in remaining.iter().rev() {
                    absolute.push(tail);
                }
                if absolute
                    .to_str()
                    .is_none_or(|s| s.starts_with(r"\\") || s.starts_with("//"))
                {
                    return Err("Workspace tools require a local path".into());
                }
                return Ok(absolute);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                remaining.push(current.file_name().ok_or("Cannot resolve local path")?);
                current = current.parent().ok_or("Cannot resolve local path")?;
            }
            Err(_) => return Err("Cannot inspect local path".into()),
        }
    }
}

impl Registry {
    fn load(conn: &Connection, archived: &[String]) -> Result<Self, String> {
        Self::load_for_engine(conn, archived, None)
    }

    fn load_for_engine(
        conn: &Connection,
        archived: &[String],
        engine: Option<&str>,
    ) -> Result<Self, String> {
        let denied = match engine {
            Some(engine) => crate::workspace_engine_access::DeniedSet::for_engine(conn, engine)?,
            None => crate::workspace_engine_access::DeniedSet::default(),
        };
        let mut query = conn
            .prepare("SELECT id,path,meta FROM workspaces ORDER BY path")
            .map_err(db_error)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(db_error)?;
        let mut roots = Vec::new();
        for row in rows {
            let (id, registered, metadata) = row.map_err(db_error)?;
            let Ok(local) = crate::workspace_projects::local_path(&registered) else {
                continue;
            };
            let local_meta = metadata.as_ref().is_none_or(|raw| {
                serde_json::from_str::<Value>(raw).is_ok_and(|meta| {
                    meta.is_object() && meta.get("wsl").is_none() && meta.get("remote").is_none()
                })
            });
            // Keep unavailable, archived, and engine-denied registrations as
            // exclusions so an ancestor role never reaches across the boundary.
            let resolved = resolve_path(local);
            let available = local_meta
                && !archived.contains(&id)
                && !denied.denies_workspace_id(&id)
                && !denied.denies_path(&registered)
                && resolved.as_ref().is_ok_and(|path| path.is_dir());
            let absolute = resolved.unwrap_or_else(|_| local.to_owned());
            roots.push(Workspace {
                registered,
                absolute,
                available,
            });
        }
        Ok(Self(roots))
    }

    fn available(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|root| root.available)
            .map(|root| root.registered.clone())
            .collect()
    }

    fn longest(&self, target: &Path) -> Vec<&Workspace> {
        let key = path_key(target);
        let matches: Vec<_> = self
            .0
            .iter()
            .filter(|root| key.starts_with(path_key(&root.absolute)))
            .collect();
        let depth = matches
            .iter()
            .map(|root| root.absolute.components().count())
            .max()
            .unwrap_or(0);
        matches
            .into_iter()
            .filter(|root| root.absolute.components().count() == depth)
            .collect()
    }

    fn owner(&self, target: &Path) -> Option<&Workspace> {
        match self.longest(target).as_slice() {
            [owner] if owner.available => Some(*owner),
            _ => None,
        }
    }

    fn assigned_owner(&self, target: &Path, workspace: &str) -> Option<&Workspace> {
        let owners = self.longest(target);
        if owners.iter().any(|owner| !owner.available) { return None; }
        match owners.as_slice() {
            [owner] => Some(*owner),
            _ => owners.into_iter().find(|owner| crate::leader::same_workspace(&owner.registered,workspace)),
        }
    }

    fn origin(&self, workspace: &str) -> Result<Option<&Workspace>, String> {
        let canonical = crate::workspace_projects::local_path(workspace)
            .ok()
            .and_then(|path| resolve_path(path).ok());
        let exact = self.0.iter().find(|root| crate::leader::same_workspace(&root.registered, workspace));
        let Some(origin) = exact.or_else(|| self.0.iter().find(|root|
            canonical.as_ref().is_some_and(|path| same_path(path,&root.absolute)))) else {
            return Ok(None);
        };
        if self.assigned_owner(&origin.absolute,workspace).is_none() {
            return Err(
                "The registered workspace is unavailable or has ambiguous ownership".into(),
            );
        }
        Ok(Some(origin))
    }
}

fn db_error(error: rusqlite::Error) -> String {
    format!("Collaboration storage: {error}")
}

pub(crate) fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    let attached: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='collaboration')", [], |row| row.get(0))?;
    if !attached {
        // The desktop owns these records. Keep the worker's shared on-disk
        // schema and its upgrade/rollback fingerprint identical to v4.
        let file: String = conn.query_row("SELECT file FROM pragma_database_list WHERE name='main'", [], |row| row.get(0))?;
        let store = if file.is_empty() { ":memory:".to_owned() } else { format!("{file}.collaboration.sqlite") };
        conn.execute("ATTACH DATABASE ?1 AS collaboration", [store])?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS collaboration.collaboration_dispatch_cards(
            id TEXT PRIMARY KEY, engine TEXT NOT NULL, session_id TEXT NOT NULL,
            fingerprint TEXT NOT NULL, record TEXT NOT NULL, status TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (unixepoch())
        );
        CREATE UNIQUE INDEX IF NOT EXISTS collaboration.collaboration_pending_proposal ON
            collaboration_dispatch_cards(engine,session_id,fingerprint) WHERE status='pending';
        CREATE INDEX IF NOT EXISTS collaboration.collaboration_session_cards ON
            collaboration_dispatch_cards(engine,session_id,status);
        CREATE TABLE IF NOT EXISTS collaboration.collaboration_read_usage(
            run_id TEXT PRIMARY KEY, bytes INTEGER NOT NULL, images INTEGER NOT NULL,
            calls INTEGER NOT NULL, updated_at INTEGER NOT NULL DEFAULT (unixepoch())
        );",
    )
}

impl RoleScope {
    /// Native permission callbacks reuse the same canonical target and
    /// component-based exclusions as the authenticated workspace tools.
    pub(crate) fn native_file(&self, input: &str, write: bool) -> Result<PathBuf, String> {
        let target = tool_path(self, input)?;
        let key = path_key(&target);
        if self.role != SessionRole::Collaborator
            || !controlled_path(&self.workspace, &target)
            || self
                .excluded
                .iter()
                .any(|excluded| key.starts_with(path_key(excluded)))
        {
            return Err("Native file action exceeds this session's collaboration scope".into());
        }
        if write && target.is_dir() {
            return Err("Expected a file path".into());
        }
        Ok(target)
    }

    pub(crate) fn for_run(
        db: &Db,
        run_id: &str,
        engine: &str,
        workspace: &str,
        session_id: Option<&str>,
    ) -> Result<Option<Self>, String> {
        if !matches!(engine, "claude" | "codex" | "agy" | "cursor") {
            return Ok(None);
        }
        let settings = crate::settings::read_settings()?;
        let conn = db.0.lock();
        let registry = Registry::load_for_engine(&conn, &settings.archived_workspaces, Some(engine))?;
        Self::from_registry(&conn, &registry, run_id, engine, workspace, session_id)
    }

    pub(crate) fn for_auto_isolation(
        db: &Db,
        run_id: &str,
        engine: &str,
        workspace: &str,
        session_id: Option<&str>,
    ) -> Result<Option<Self>, String> {
        if !auto_native_role_isolation() {
            return Ok(None);
        }
        Self::for_run(db, run_id, engine, workspace, session_id)
    }

    fn from_registry(
        conn: &Connection,
        registry: &Registry,
        run_id: &str,
        engine: &str,
        workspace: &str,
        session_id: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let mut registered = workspace.to_owned();
        let mut role = SessionRole::Main;
        // A fresh worker has no renderer state. Use the native reservation even
        // before its first engine session ID is bound, also on process recovery.
        let has_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
            WHERE type='table' AND name='leader_branches')",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if has_table {
            let mut query = conn
                .prepare(
                    "SELECT workspace_path FROM leader_branches WHERE engine=?1
                AND (session_id=?2 OR json_extract(record_json,'$.runId')=?3) LIMIT 2",
                )
                .map_err(db_error)?;
            let rows = query
                .query_map(params![engine, session_id, run_id], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(db_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_error)?;
            match rows.as_slice() {
                [] => {}
                [bound] if crate::task_workspace_access::same_launch_directory(bound,workspace) => {
                    role = SessionRole::Collaborator;
                    registered.clone_from(bound);
                }
                _ => {
                    return Err(
                        "Collaboration launch identity conflicts with its registered workspace"
                            .into(),
                    )
                }
            }
        }
        let Some(origin) = registry.origin(&registered)? else {
            if role == SessionRole::Collaborator {
                return Err("The assigned collaboration workspace is no longer registered".into());
            }
            return Ok(None);
        };
        let home = path_key(&origin.absolute);
        let mut excluded = Vec::new();
        for root in &registry.0 {
            let key = path_key(&root.absolute);
            if key != home && key.starts_with(&home) {
                excluded.push(root.absolute.clone());
            }
            // A nested registration may itself be a junction whose destination
            // lies outside the origin. Also subtract its location in the tree.
            if let Ok(relative) = Path::new(&root.registered).strip_prefix(&origin.registered) {
                if !relative.as_os_str().is_empty()
                    && relative
                        .components()
                        .all(|c| matches!(c, Component::Normal(_)))
                {
                    let location = origin.absolute.join(relative);
                    if !excluded.iter().any(|p| same_path(p, &location)) {
                        excluded.push(location);
                    }
                }
            }
        }
        Ok(Some(Self {
            role,
            workspace: origin.absolute.clone(),
            excluded,
        }))
    }
}

fn tool_path(scope: &RoleScope, input: &str) -> Result<PathBuf, String> {
    #[cfg(windows)]
    let input = dunce::simplified(Path::new(input)).to_str().ok_or("Invalid local path")?;
    if input.is_empty()
        || input.len() > 4096
        || input.trim() != input
        || input.chars().any(char::is_control)
        || input.starts_with(r"\\")
        || input.starts_with("//")
        || input.contains("://")
    {
        return Err("Invalid local workspace path".into());
    }
    let path = Path::new(input);
    if !path.is_absolute()
        && (path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))))
    {
        return Err("Drive-relative paths are unavailable".into());
    }
    for part in path.components() {
        if let Component::Normal(name) = part {
            let name = name.to_str().ok_or("Invalid local path")?;
            #[cfg(windows)]
            if name.contains([':', '*', '?', '<', '>', '"', '|'])
                || name.ends_with(['.', ' '])
                || matches!(
                    name.split('.')
                        .next()
                        .unwrap_or("")
                        .to_ascii_uppercase()
                        .as_str(),
                    "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
                )
                || ["COM", "LPT"].iter().any(|prefix| {
                    name.to_ascii_uppercase()
                        .split('.')
                        .next()
                        .is_some_and(|stem| {
                            stem.starts_with(prefix)
                                && stem[3..].chars().count() == 1
                                && stem[3..].chars().all(|ch| ch.is_numeric())
                        })
                })
            {
                return Err("Device paths and alternate streams are unavailable".into());
            }
            let _ = name;
        }
    }
    resolve_path(&scope.workspace.join(path))
}

fn controlled_path(root: &Path, target: &Path) -> bool {
    let target = path_key(target);
    let Ok(relative) = target.strip_prefix(path_key(root)) else {
        return false;
    };
    !relative.as_os_str().is_empty()
        && relative.components().all(|part| match part {
            Component::Normal(name) => {
                let name = name.to_string_lossy().to_ascii_lowercase();
                !name.starts_with('.') && !matches!(name.as_str(), "node_modules" | "target")
            }
            _ => false,
        })
}

fn is_document(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "txt" | "rst" | "adoc"
            )
        })
}

pub(crate) fn handle_workspace_tool_with_access(
    db: &Db, caller: &Caller, method: &str, args: Value, allowlist_writes: bool,
) -> Result<Value, String> {
    let writes_enabled = crate::leader::authorize_workspace_tools(caller)? && allowlist_writes;
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let result = operate(
        &mut db.0.lock(),
        &archived,
        caller,
        writes_enabled,
        method,
        &args,
    )?;
    if result["status"] == "dispatchRequired" {
        crate::leader::notify_collaboration_dispatch();
    }
    Ok(result)
}

/// Reconcile a native, structured denial on the desktop, including events
/// forwarded by workers. An eligible bounded read/edit stays in the main
/// session. No command line or natural-language message is parsed.
pub(crate) fn native_denial(db: &Db, caller: &Caller, data: &Value) -> Result<Option<Value>, String> {
    if !auto_native_role_isolation() {
        return Ok(None);
    }
    native_denial_when_isolated(db, caller, data)
}

pub(crate) fn native_denial_when_isolated(
    db: &Db,
    caller: &Caller,
    data: &Value,
) -> Result<Option<Value>, String> {
    let tool = data["tool"].as_str().unwrap_or("");
    let action = match tool {
        "Read" | "read_file" | "fs/read_text_file" => "workspace_read",
        "Edit" | "Write" | "MultiEdit" | "apply_patch" | "write_file" | "fs/write_text_file" => "workspace_write",
        "Bash" | "PowerShell" | "shell" | "commandExecution" | "execute" => "workspace_execute",
        "delete" => "delete",
        _ => return Ok(None),
    };
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let mut conn = db.0.lock();
    let registry = Registry::load_for_engine(&conn,&archived,Some(&caller.engine))?;
    let Some(scope) = RoleScope::from_registry(&conn,&registry,&caller.run_id,&caller.engine,
        &caller.workspace_path,Some(&caller.session_id))? else { return Ok(None); };
    if scope.role != SessionRole::Main { return Ok(None); }
    let target = data["path"].as_str().filter(|path| !path.is_empty()).map(|path| tool_path(&scope,path)).transpose()?;
    let bounded = target.as_deref().is_some_and(|path| registry.assigned_owner(path,&caller.workspace_path).is_some_and(|owner| {
        (controlled_path(&owner.absolute,path) || same_path(&owner.absolute,path)) &&
            (action == "workspace_read" || (action == "workspace_write" && is_document(path) && same_path(&scope.workspace,&owner.absolute)))
    }));
    if bounded || (target.is_none() && action == "workspace_read") {
        return Ok(Some(json!({"status":"useWorkspaceTool","tool":action})));
    }
    ensure_schema(&conn).map_err(db_error)?;
    cards::propose(&mut conn,&registry,caller,target.as_deref().unwrap_or(Path::new("")),action,&Value::Null,None).map(Some)
}

pub(crate) fn handle_workspace_execute(
    db: &Db,
    caller: &Caller,
    args: Value,
    is_live: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Value, String> {
    if !is_live() {
        return Err("The originating execution request expired".into());
    }
    let may_execute = crate::leader::authorize_workspace_tools(caller)?;
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let scope = {
        let mut conn = db.0.lock();
        let registry = Registry::load_for_engine(&conn, &archived, Some(&caller.engine))?;
        let scope = RoleScope::from_registry(
            &conn,
            &registry,
            &caller.run_id,
            &caller.engine,
            &caller.workspace_path,
            Some(&caller.session_id),
        )?
        .ok_or("Execution requires a registered local session")?;
        if scope.role == SessionRole::Main {
            let card = operate(
                &mut conn,
                &archived,
                caller,
                may_execute,
                "workspace_execute",
                &args,
            )?;
            drop(conn);
            crate::leader::notify_collaboration_dispatch();
            return Ok(card);
        }
        let target = tool_path(
            &scope,
            args["path"]
                .as_str()
                .ok_or("A production target is required")?,
        )?;
        if !may_execute
            || !registry
                .assigned_owner(&target,&caller.workspace_path)
                .is_some_and(|root| same_path(&scope.workspace, &root.absolute))
        {
            return Err(
                "Execution is outside the assigned workspace or the run's permission".into(),
            );
        }
        scope
    };
    if !is_live() {
        return Err("The originating execution request expired".into());
    }
    let invocation = json!({"path":args["path"],"program":args["program"],"args":args["args"]});
    execution::run(&scope, &invocation, is_live)
}

pub(crate) fn operate(
    conn: &mut Connection,
    archived: &[String],
    caller: &Caller,
    writes_enabled: bool,
    method: &str,
    args: &Value,
) -> Result<Value, String> {
    ensure_schema(conn).map_err(db_error)?;
    let registry = Registry::load_for_engine(conn, archived, Some(&caller.engine))?;
    let scope = RoleScope::from_registry(
        conn,
        &registry,
        &caller.run_id,
        &caller.engine,
        &caller.workspace_path,
        Some(&caller.session_id),
    )?
    .ok_or("Workspace tools require a registered local session")?;
    let target = tool_path(
        &scope,
        args["path"].as_str().ok_or("A target path is required")?,
    )?;
    let owner = registry.assigned_owner(&target,&caller.workspace_path);
    let safe_file = owner.is_some_and(|root| controlled_path(&root.absolute, &target));
    let own = owner.is_some_and(|root| same_path(&root.absolute, &scope.workspace));
    let proposal = |conn: &mut Connection, action: &str, pending: Option<&str>| {
        if scope.role != SessionRole::Main {
            return Err("The action is outside the assigned collaboration scope".into());
        }
        cards::propose(conn, &registry, caller, &target, action, args, pending)
    };
    match method {
        "workspace_dispatch" => proposal(
            conn,
            args["action"].as_str().unwrap_or("workspace_dispatch"),
            None,
        ),
        "workspace_execute" if scope.role == SessionRole::Main => {
            let program = args["program"]
                .as_str()
                .ok_or("An executable name is required")?;
            // Only the requested program and target are shown on the card.
            // Commands, arguments and environment are not copied to another model.
            proposal(conn, &format!("Execute {program}"), None)
        }
        "workspace_read"
            if safe_file || owner.is_some_and(|root| same_path(&root.absolute, &target)) =>
        {
            match file_access::read(conn, caller, &target, args)? {
                Some(result) => Ok(result),
                None => proposal(conn, "read_budget_exhausted", None),
            }
        }
        "workspace_read" => proposal(conn, "workspace_read", None),
        "workspace_write" => {
            let content = args["content"]
                .as_str()
                .ok_or("A text payload is required")?;
            if content.len() > file_access::MAX_WRITE || content.contains('\0') {
                return Err("A bounded UTF-8 text file is required".into());
            }
            if safe_file
                && own
                && writes_enabled
                && (scope.role == SessionRole::Collaborator || is_document(&target))
            {
                file_access::write_text(&target, content, None)?;
                Ok(json!({"status":"written","path":target,"bytes":content.len()}))
            } else {
                if scope.role == SessionRole::Collaborator {
                    let reason = if !writes_enabled {
                        "The original tool or run permission does not authorize writing in this collaboration session"
                    } else if !own {
                        "The write target is outside this collaboration session's registered workspace"
                    } else {
                        "The write target is a reserved path in the assigned workspace"
                    };
                    return Err(reason.into());
                }
                let review = (writes_enabled
                    && safe_file
                    && !own
                    && content.len() <= file_access::MAX_REVIEW_WRITE)
                    .then_some(content);
                proposal(conn, "workspace_write", review)
            }
        }
        _ => Err("Unknown workspace tool".into()),
    }
}

#[cfg(test)]
mod tests;
