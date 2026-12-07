use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DispatchCard {
    id: String,
    engine: String,
    session_id: String,
    workspace_path: String,
    target_workspace: Option<String>,
    target_path: String,
    action: String,
    goal: String,
    acceptance: String,
    can_allow_once: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    write_preview: Option<String>,
    #[serde(default)]
    workspaces: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Proposal {
    card: DispatchCard,
    before: Option<String>,
}

fn encode<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| error.to_string())
}

fn proposal_changed(status: &str, card: &DispatchCard) -> Value {
    json!({"status":status,"cardId":card.id,"targetWorkspace":card.target_workspace,"targetPath":card.target_path,
        "action":card.action,"goal":card.goal,"acceptance":card.acceptance})
}

pub(super) fn propose(
    conn: &mut Connection,
    registry: &Registry,
    caller: &Caller,
    target: &Path,
    action: &str,
    args: &Value,
    pending: Option<&str>,
) -> Result<Value, String> {
    let before = pending.and_then(|_| file_access::revision(target).ok());
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let target_workspace = registry.owner(target).map(|root| root.registered.clone());
    let mut card = DispatchCard {
        id: String::new(),
        engine: caller.engine.clone(),
        session_id: caller.session_id.clone(),
        workspace_path: caller.workspace_path.clone(),
        target_workspace,
        target_path: target
            .to_str()
            .ok_or("The target must be a Unicode path")?
            .to_owned(),
        action: action.to_owned(),
        goal: args["goal"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{action} · {name}")),
        acceptance: args["acceptance"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!("Verify the requested change to {name} and report its evidence path.")
            }),
        can_allow_once: before.is_some(),
        review_state: None,
        write_preview: pending.filter(|_| before.is_some()).map(str::to_owned),
        workspaces: Vec::new(),
    };
    let fingerprint = format!("{:x}", Sha256::digest(encode(&(&card, &before))?));
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    if let Some(id) = tx
        .query_row(
            "SELECT id FROM collaboration.collaboration_dispatch_cards WHERE engine=?1 AND session_id=?2
        AND fingerprint=?3 AND status='pending'",
            params![card.engine, card.session_id, fingerprint],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?
    {
        card.id = id;
        return Ok(proposal_changed("dispatchRequired", &card));
    }
    let count: usize = tx
        .query_row(
            "SELECT count(*) FROM collaboration.collaboration_dispatch_cards WHERE engine=?1 AND session_id=?2
        AND status IN ('pending','writing','dispatching','dispatchFailed')",
            params![card.engine, card.session_id],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if count >= 32 {
        return Err("Review the outstanding dispatch cards before proposing another action".into());
    }
    tx.execute("DELETE FROM collaboration.collaboration_dispatch_cards WHERE status IN ('applied','dismissed','dispatched')
        AND created_at < unixepoch()-604800", []).map_err(db_error)?;
    card.id = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO collaboration.collaboration_dispatch_cards(id,engine,session_id,fingerprint,record,status)
        VALUES(?1,?2,?3,?4,?5,'pending')",
        params![
            card.id,
            card.engine,
            card.session_id,
            fingerprint,
            encode(&Proposal {
                card: card.clone(),
                before
            })?
        ],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(proposal_changed("dispatchRequired", &card))
}

pub(super) fn list(
    conn: &Connection,
    archived: &[String],
    engine: &str,
    session: &str,
) -> Result<Vec<DispatchCard>, String> {
    ensure_schema(conn).map_err(db_error)?;
    let registry = Registry::load(conn, archived)?;
    let available = registry.available();
    let mut query = conn
        .prepare(
            "SELECT status,record FROM collaboration.collaboration_dispatch_cards WHERE engine=?1 AND
        session_id=?2 AND status IN ('pending','writing','dispatching','dispatchFailed') ORDER BY created_at,rowid",
        )
        .map_err(db_error)?;
    let rows = query
        .query_map(params![engine, session], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_error)?;
    let mut cards = Vec::new();
    for row in rows {
        let (status, record) = row.map_err(db_error)?;
        let mut card: DispatchCard = serde_json::from_str::<Proposal>(&record)
            .map_err(|e| e.to_string())?
            .card;
        card.review_state = (status != "pending").then_some(status.clone());
        card.can_allow_once &= status == "pending"
            && registry
                .owner(Path::new(&card.target_path))
                .is_some_and(|owner| Some(&owner.registered) == card.target_workspace.as_ref());
        card.workspaces = available.clone();
        cards.push(card);
    }
    Ok(cards)
}

#[tauri::command]
pub(crate) fn collaboration_dispatch_cards(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    engine: String,
    session_id: String,
) -> Result<Vec<DispatchCard>, String> {
    crate::leader::require_main(&window)?;
    if !auto_native_role_isolation() {
        return Ok(Vec::new());
    }
    let archived = crate::settings::read_settings()?.archived_workspaces;
    list(&state.db.0.lock(), &archived, &engine, &session_id)
}

pub(super) fn fetch(conn: &Connection, id: &str) -> Result<(String, String), String> {
    conn.query_row(
        "SELECT status,record FROM collaboration.collaboration_dispatch_cards WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(db_error)?
    .ok_or_else(|| "Unknown dispatch card".into())
}

fn finish(conn: &Connection, id: &str, from: &str, to: &str) -> Result<(), String> {
    let count = conn.execute("UPDATE collaboration.collaboration_dispatch_cards SET status=?3,record='{}' WHERE id=?1 AND status=?2",
        params![id,from,to]).map_err(db_error)?;
    if count != 1 {
        return Err("The dispatch card has already been resolved".into());
    }
    Ok(())
}

fn validate_origin(
    conn: &Connection,
    registry: &Registry,
    card: &DispatchCard,
) -> Result<(), String> {
    registry
        .origin(&card.workspace_path)?
        .ok_or("The main workspace is unavailable")?;
    let archived: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
            params![card.engine, card.session_id],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if archived {
        return Err("The main session has been archived".into());
    }
    crate::leader::ensure_session_not_group_archived(conn,&card.engine,&card.session_id)?;
    crate::chat_groups::ensure_session_not_group_archived(conn,&card.engine,&card.session_id)?;
    let current: Option<String> = conn
        .query_row(
            "SELECT workspace_path FROM sessions WHERE engine=?1 AND session_id=?2",
            params![card.engine, card.session_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    if current
        .as_ref()
        .is_some_and(|path| !crate::leader::same_workspace(path, &card.workspace_path))
    {
        return Err("The main session changed workspace".into());
    }
    Ok(())
}

pub(super) fn allow_once(
    conn: &Connection,
    registry: &Registry,
    proposal: &Proposal,
) -> Result<(), String> {
    let card = &proposal.card;
    validate_origin(conn, registry, card)?;
    let path = Path::new(&card.target_path);
    let current = resolve_path(path)?;
    let owner = registry
        .owner(&current)
        .ok_or("Workspace ownership changed")?;
    if !card.can_allow_once
        || card.target_workspace.as_ref() != Some(&owner.registered)
        || crate::leader::same_workspace(&owner.registered, &card.workspace_path)
        || !same_path(path, &current)
        || !controlled_path(&owner.absolute, &current)
    {
        return Err("This exact write is no longer eligible for one-time approval".into());
    }
    let text = card
        .write_preview
        .as_deref()
        .ok_or("This card contains no reviewed write")?;
    let before = proposal
        .before
        .as_deref()
        .ok_or("The proposed file revision is missing")?;
    if text.len() > file_access::MAX_REVIEW_WRITE {
        return Err("The proposed write exceeds the review limit".into());
    }
    // Commit the one-use claim before touching disk. After a process crash a
    // 'writing' card can be inspected/dismissed, but never repeats the write.
    if conn.execute("UPDATE collaboration.collaboration_dispatch_cards SET status='writing' WHERE id=?1 AND status='pending'",
        [&card.id]).map_err(db_error)? != 1 { return Err("The one-time write was already claimed".into()); }
    if let Err(error) = file_access::write_text(&current, text, Some(before)) {
        conn.execute("UPDATE collaboration.collaboration_dispatch_cards SET status='pending' WHERE id=?1 AND status='writing'",
            [&card.id]).map_err(db_error)?;
        return Err(error);
    }
    finish(conn, &card.id, "writing", "applied")
}

#[tauri::command]
pub(crate) async fn collaboration_resolve_dispatch(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    card_id: String,
    decision: String,
    workspace_path: Option<String>,
    goal: Option<String>,
    acceptance: Option<String>,
) -> Result<(), String> {
    crate::leader::require_main(&window)?;
    let _admission = crate::worker_host::task_action_guard().await?;
    let archived = crate::settings::read_settings()?.archived_workspaces;
    let card = {
        let conn = state.db.0.lock();
        ensure_schema(&conn).map_err(db_error)?;
        let (status, record) = fetch(&conn, &card_id)?;
        if matches!(
            (status.as_str(), decision.as_str()),
            ("applied", "allowOnce") | ("dismissed", "dismiss") | ("dispatched", "dispatch")
        ) {
            return Ok(());
        }
        if !matches!(status.as_str(), "pending" | "writing" | "dispatching" | "dispatchFailed") {
            return Err("This card has already been resolved".into());
        }
        let mut proposal: Proposal = serde_json::from_str(&record).map_err(|e| e.to_string())?;
        let registry = Registry::load(&conn, &archived)?;
        match decision.as_str() {
            "dismiss" if status != "dispatching" => {
                finish(&conn, &card_id, &status, "dismissed")?;
                None
            }
            "allowOnce" if status == "pending" => {
                if workspace_path.as_deref() != proposal.card.target_workspace.as_deref() {
                    return Err("The one-time write must use its originally reviewed workspace".into());
                }
                allow_once(&conn, &registry, &proposal)?;
                None
            }
            "dispatch" if matches!(status.as_str(),"pending"|"dispatching") => {
                validate_origin(&conn, &registry, &proposal.card)?;
                let target = workspace_path
                    .as_deref()
                    .ok_or("Choose a registered target workspace")?;
                let target = registry
                    .origin(target)?
                    .ok_or("Choose a registered target workspace")?.registered.as_str();
                let goal = goal.as_deref().unwrap_or("").trim();
                let acceptance = acceptance.as_deref().unwrap_or("").trim();
                for value in [goal, acceptance] {
                    if value.is_empty() || value.len() > 8192 {
                        return Err("Goal and acceptance must contain 1–8192 UTF-8 bytes".into());
                    }
                }
                if status == "dispatching"
                    && (proposal.card.target_workspace.as_deref() != Some(target)
                        || proposal.card.goal != goal
                        || proposal.card.acceptance != acceptance)
                {
                    return Err("This dispatch was already reserved with different details".into());
                }
                proposal.card.target_workspace = Some(target.into());
                proposal.card.goal = goal.into();
                proposal.card.acceptance = acceptance.into();
                proposal.card.can_allow_once = false;
                proposal.card.write_preview = None;
                if status == "pending" {
                    if conn.execute("UPDATE collaboration.collaboration_dispatch_cards SET status='dispatching',record=?2 WHERE id=?1 AND status='pending'",
                        params![card_id,encode(&proposal)?]).map_err(db_error)? != 1 { return Err("Dispatch was already reserved".into()); }
                }
                Some((proposal.card,record))
            }
            _ => return Err("This decision is unavailable for the current card".into()),
        }
    };
    if let Some((card, original)) = card {
        let main = crate::leader::LeaderIdentity {
            engine: card.engine,
            session_id: card.session_id,
            workspace_path: card.workspace_path,
        };
        let request_id = format!("collaboration-{}", card.id);
        let result = crate::leader::launch_reviewed_dispatch(
            &state,
            &main,
            &request_id,
            card.target_workspace
                .as_deref()
                .ok_or("Missing collaboration target")?,
            &card.target_path,
            &card.action,
            &card.goal,
            &card.acceptance,
        )
        .await;
        let conn = state.db.0.lock();
        if let Err(error) = result {
            // A pre-admission failure remains editable. An uncertain launch
            // retains the exact request key for durable reconciliation.
            conn.execute("UPDATE collaboration.collaboration_dispatch_cards SET status='pending',record=?5 WHERE id=?1 AND status='dispatching'
                AND NOT EXISTS(SELECT 1 FROM leader_requests WHERE parent_engine=?2 AND parent_session_id=?3 AND request_id=?4)",
                params![card_id,main.engine,main.session_id,request_id,original]).map_err(db_error)?;
            conn.execute("UPDATE collaboration.collaboration_dispatch_cards SET status='dispatchFailed' WHERE id=?1 AND status='dispatching'
                AND EXISTS(SELECT 1 FROM leader_requests WHERE parent_engine=?2 AND parent_session_id=?3 AND request_id=?4
                AND json_extract(record_json,'$.state')='failed')",params![card_id,main.engine,main.session_id,request_id]).map_err(db_error)?;
            drop(conn);
            crate::leader::notify_collaboration_dispatch();
            return Err(error);
        }
        if fetch(&conn, &card_id)?.0 != "dispatched" {
            finish(&conn, &card_id, "dispatching", "dispatched")?;
        }
    }
    crate::leader::notify_collaboration_dispatch();
    Ok(())
}
