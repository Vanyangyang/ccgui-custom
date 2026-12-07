use super::*;

impl LeaderManager {
    #[cfg(test)]
    pub(super) fn reserve_workspace_assignment(
        &self,
        caller: Option<&Caller>,
        main: &LeaderIdentity,
        args: &SpawnArgs,
        arguments: Value,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Reservation<(String, String)>, String> {
        self.reserve_workspace_assignment_with_provider(
            caller, main, args, arguments, model, effort, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn reserve_workspace_assignment_with_provider(
        &self,
        caller: Option<&Caller>,
        main: &LeaderIdentity,
        args: &SpawnArgs,
        arguments: Value,
        model: Option<String>,
        effort: Option<String>,
        provider_id: Option<String>,
    ) -> Result<Reservation<(String, String)>, String> {
        let target = args
            .workspace_path
            .as_deref()
            .unwrap_or(&main.workspace_path);
        let archived = crate::settings::read_settings()?.archived_workspaces;
        authorize_task_workspace(&self.db.0.lock(), &archived, &main.workspace_path, target)?;
        // Only a trusted launching run that already has bypass can pass it on.
        // Approval of a dispatch card authorizes the workspace action alone.
        let requested = match caller {
            Some(caller) if self.authorize(&self.inner.lock(), caller)?.1 == "bypass" => "bypass",
            _ => "auto",
        };
        let engine = crate::engine::engine_by_id(&args.engine).ok_or("Unknown collaboration engine")?;
        let permission = engine.resolve_permission(Some(requested));
        self.reserve_authorized_spawn_with_provider(
            caller,
            main,
            permission,
            args,
            arguments,
            model,
            effort,
            provider_id,
        )
    }
}

pub(super) async fn spawn_assignment(
    state: &crate::AppState,
    manager: &LeaderManager,
    caller: Option<&Caller>,
    main: &LeaderIdentity,
    arguments: Value,
) -> Result<Value, String> {
    let mut args: SpawnArgs = decode(arguments.clone())?;
    {
        let inner = manager.inner.lock();
        if let Some(response) =
            manager.replay(&inner, main, &args.request_id, "task_spawn", &arguments)?
        {
            return Ok(response);
        }
    }
    let target = manager.spawn_workspace_for_engine(main, args.workspace_path.as_deref(), &args.engine)?;
    let settings = crate::settings::read_settings()?;
    // Unlike the legacy same-directory shortcut, an execution grant always
    // requires a current, available and local registration on both sides.
    {
        let conn = state.db.0.lock();
        validate_workspace_registration(
            &conn,
            &main.workspace_path,
            &settings.archived_workspaces,
            true,
        )?;
        validate_workspace_registration(&conn, &target, &settings.archived_workspaces, true)?;
    }
    if !crate::engine::list_engines()
        .await?
        .iter()
        .any(|engine| engine.id == args.engine && engine.available && engine.enabled)
    {
        return Err("Target engine is disabled or its local CLI is not installed".into());
    }
    let model = model_policy::resolve(&settings, &args.engine, args.model.as_deref())?;
    let provider_id = crate::claude_profiles::configured_automated_provider(&settings, &args.engine)?;
    args.service_tier = resolve_spawn_service_tier(
        &settings,
        &args.engine,
        model.as_deref(),
        args.service_tier.as_deref(),
    )
    .await?;
    let effort = args
        .effort
        .clone()
        .or_else(|| {
            settings
                .default_efforts
                .get(&args.engine)
                .filter(|s| !s.trim().is_empty())
                .cloned()
        })
        .filter(|effort| {
            args.engine != "agy"
                || crate::engine::agy::effort_flag(Some(effort), model.as_deref().unwrap_or(""))
                    .is_some()
        });
    let reservation = manager.reserve_workspace_assignment_with_provider(
        caller,
        main,
        &args,
        arguments,
        model,
        effort,
        provider_id,
    )?;
    let (id, run_id) = match reservation {
        Reservation::Replay(response) => return Ok(response),
        Reservation::Start(start) => start,
    };
    manager.emit();
    let (branch, permission) = {
        let inner = manager.inner.lock();
        let record = inner.branches.get(&id).ok_or("Reserved collaboration session is missing")?;
        (record.branch.clone(), record.permission.clone())
    };
    let result = launch_assignment(state, branch, permission, &run_id).await;
    manager.acknowledge(main, &args.request_id, &run_id, result)
}

pub(crate) async fn launch_reviewed_dispatch(
    state: &crate::AppState,
    main: &LeaderIdentity,
    request_id: &str,
    target: &str,
    path: &str,
    action: &str,
    goal: &str,
    acceptance: &str,
) -> Result<(), String> {
    let arguments = validate_arguments(
        "task_spawn",
        json!({
            "workspace_path":target,"engine":main.engine,"request_id":request_id,
            "title":goal.chars().take(100).collect::<String>(),
            "task":format!("Goal\n{goal}\n\nAcceptance\n{acceptance}\n\nAction\n{action}\n\nTarget path\n{path}"),
        }),
    )?;
    spawn_assignment(state, manager()?, None, main, arguments).await?;
    Ok(())
}
