//! Authenticated workspace tools. Identity and role are never tool arguments.
use super::*;

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadArgs {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct WriteArgs {
    pub path: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DispatchArgs {
    pub path: String,
    pub goal: String,
    pub acceptance: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ExecuteArgs {
    pub path: String,
    pub program: String,
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
}

pub(super) fn is_method(method: &str) -> bool {
    matches!(method, "workspace_read" | "workspace_write" | "workspace_dispatch" | "workspace_execute")
}

pub(super) fn role_method_allowed(method: &str) -> bool {
    is_method(method) || crate::leader::is_method(method) || matches!(method,
        "get_host_capabilities" | "list_chats" | "send_message" | "get_message_status"
        | "get_inbox_status" | "read_messages" | "acknowledge_message")
}

impl Run {
    pub(super) fn workspace_registration_valid(&self) -> bool {
        matches!(self.sender.engine.as_str(), "claude" | "codex" | "agy" | "cursor")
            && !self.self_update_only()
            && self.workspace_tools_admitted
            && (!self.worker || self.tasks.as_ref().is_some_and(|tasks| {
                tasks.matches_origin(&self.sender.run_id, &self.sender.engine, &self.sender.workspace_path, tasks.session_id.as_deref())
                    && tasks.session_id.as_deref().is_none_or(|id| self.sender.session_id.as_deref() == Some(id))
            }))
    }
}

pub(super) fn validate_arguments(method: &str, value: Value) -> Result<Value, String> {
    fn encode<T: Serialize>(value: T) -> Result<Value, String> {
        serde_json::to_value(value).map_err(|_| "Encode workspace arguments failed".into())
    }
    fn path(value: &str) -> Result<(), String> { bounded_origin(value, 4096, "path") }
    fn text(value: &str, label: &str) -> Result<(), String> {
        if value.trim().is_empty() || value.len() > 8192 || value.contains('\0') {
            Err(format!("{label} must be nonblank UTF-8 text of at most 8192 bytes"))
        } else { Ok(()) }
    }
    match method {
        "workspace_read" => {
            let args: ReadArgs = serde_json::from_value(value).map_err(|_| "Invalid workspace_read arguments")?;
            path(&args.path)?;
            if args.offset == Some(0) || args.limit.is_some_and(|n| n == 0 || n > 2000) {
                return Err("workspace_read offset starts at 1; limit must be 1..2000".into());
            }
            encode(args)
        }
        "workspace_write" => {
            let args: WriteArgs = serde_json::from_value(value).map_err(|_| "Invalid workspace_write arguments")?;
            path(&args.path)?;
            if args.content.len() > 256 * 1024 { return Err("workspace_write content exceeds 256 KiB".into()); }
            if let Some(value) = &args.goal { text(value, "goal")?; }
            if let Some(value) = &args.acceptance { text(value, "acceptance")?; }
            encode(args)
        }
        "workspace_dispatch" => {
            let args: DispatchArgs = serde_json::from_value(value).map_err(|_| "Invalid workspace_dispatch arguments")?;
            path(&args.path)?; text(&args.goal, "goal")?; text(&args.acceptance, "acceptance")?;
            if let Some(value) = &args.action { text(value, "action")?; }
            encode(args)
        }
        "workspace_execute" => {
            let args: ExecuteArgs = serde_json::from_value(value).map_err(|_| "Invalid workspace_execute arguments")?;
            path(&args.path)?; bounded_origin(&args.program, 4096, "program")?;
            if args.args.len() > 128 || args.args.iter().any(|arg| arg.len() > 8192 || arg.contains('\0'))
                || args.args.iter().map(String::len).sum::<usize>() > 32768 {
                return Err("workspace_execute arguments exceed bounded execution limits".into());
            }
            if let Some(value) = &args.goal { text(value, "goal")?; }
            if let Some(value) = &args.acceptance { text(value, "acceptance")?; }
            encode(args)
        }
        _ => Err("Unsupported workspace tool".into()),
    }
}

impl Relay {
    pub(super) fn handle_workspace_request(&self, db: &crate::db::Db, request: &RequestEvent) -> Result<Value, String> {
        if request.method == "workspace_execute" {
            // Extract authority under the short fence; the executor rechecks it
            // before launch and while waiting, without holding the relay lock.
            self.with_workspace_tool(&request.request_id, &request.method, |caller, args| {
                Ok((crate::leader::Caller {
                    run_id: caller.run_id.clone(), engine: caller.engine.clone(),
                    session_id: caller.session_id.clone(), workspace_path: caller.workspace_path.clone(),
                }, args.clone()))
            }).and_then(|(caller, args)| {
                let is_live = || self.with_workspace_tool(&request.request_id, &request.method,
                    |current, _| Ok(current.run_id == caller.run_id && current.engine == caller.engine
                        && current.session_id == caller.session_id && current.workspace_path == caller.workspace_path))
                    .unwrap_or(false);
                crate::collaboration_policy::handle_workspace_execute(db, &caller, args, &is_live)
            })
        } else {
            self.with_workspace_tool_access(&request.request_id, &request.method, |caller, args, allowlist_writes| {
                crate::collaboration_policy::handle_workspace_tool_with_access(db, caller, &request.method, args.clone(), allowlist_writes)
            })
        }
    }

    pub(super) fn refresh_role_restriction(&self, inner: &mut Inner, run_id: &str) -> Result<(), Failure> {
        let run = inner.runs.get(run_id).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED,"Originating run is unavailable"))?;
        let restricted = self.workspace_role(run).map_err(|error| Failure::new(StatusCode::FORBIDDEN,error))?;
        if restricted { inner.runs.get_mut(run_id).expect("registered origin").role_restricted = true; }
        Ok(())
    }

    pub(super) fn check_workspace_method(&self, run: &Run, method: &str) -> Result<(), Failure> {
        let restricted = self.workspace_role(run).map_err(|error| Failure::new(StatusCode::FORBIDDEN, error))?;
        if restricted && !role_method_allowed(method) {
            return Err(Failure::new(StatusCode::FORBIDDEN,
                "Main/collaboration sessions use bounded workspace and collaboration tools; this host method is outside their role"));
        }
        if is_method(method) && (!run.workspace_registration_valid()
            || !self.workspace_role_for_sender(&run.sender).map_err(|error| Failure::new(StatusCode::FORBIDDEN,error))?) {
            return Err(Failure::new(StatusCode::FORBIDDEN, "Workspace tools require a trusted local main/collaboration session"));
        }
        if method == "workspace_write" && run.workspace_read_only && self.collaboration_origin(run)? {
            return Err(Failure::new(StatusCode::FORBIDDEN, "The originating tool allowlist does not permit workspace writes"));
        }
        Ok(())
    }

    fn collaboration_origin(&self, run: &Run) -> Result<bool, Failure> {
        let db = self.policy_db.get().ok_or_else(|| Failure::new(StatusCode::FORBIDDEN,"Workspace policy is unavailable"))?;
        crate::collaboration_policy::RoleScope::for_run(db, &run.sender.run_id, &run.sender.engine,
            &run.sender.workspace_path, run.sender.session_id.as_deref())
            .map_err(|error| Failure::new(StatusCode::FORBIDDEN,error))?
            .map(|scope| scope.role == crate::collaboration_policy::SessionRole::Collaborator)
            .ok_or_else(|| Failure::new(StatusCode::FORBIDDEN,"Workspace registration is unavailable"))
    }

    pub(super) fn workspace_role(&self, run: &Run) -> Result<bool, String> {
        Ok(run.role_restricted || self.workspace_role_for_sender(&run.sender)?)
    }

    pub(super) fn workspace_role_for_sender(&self, sender: &Sender) -> Result<bool, String> {
        if !self.auto_role_isolation || crate::engine::sidechat::is_side_run_id(&sender.run_id) {
            return Ok(false);
        }
        let Some(db) = self.policy_db.get() else { return Ok(false); };
        crate::collaboration_policy::RoleScope::for_run(db, &sender.run_id,
            &sender.engine, &sender.workspace_path, sender.session_id.as_deref())
            .map(|scope| scope.is_some())
    }

    /// Hold the token/epoch fence through the bounded synchronous operation.
    /// This also covers detached workers and restored native registrations.
    pub(super) fn with_workspace_tool<T>(&self, request_id: &str, method: &str,
        operation: impl FnOnce(&crate::leader::Caller, &Value) -> Result<T, String>) -> Result<T, String> {
        self.with_workspace_tool_access(request_id, method, |caller, args, _| operation(caller, args))
    }

    pub(super) fn with_workspace_tool_access<T>(&self, request_id: &str, method: &str,
        operation: impl FnOnce(&crate::leader::Caller, &Value, bool) -> Result<T, String>) -> Result<T, String> {
        if !is_method(method) { return Err("Unsupported workspace tool".into()); }
        let inner = self.inner.lock();
        let pending = inner.pending.get(request_id).filter(|pending| {
            pending.method == method && !inner.shutdown && inner.ready
                && pending.epoch == inner.epoch && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        }).ok_or("Workspace request capability is no longer live")?;
        let run = inner.runs.get(&pending.run_id).ok_or("Workspace originating run is unavailable")?;
        run.check_sidechat_method(method).map_err(|error| error.message)?;
        if !self.workspace_role_for_sender(&run.sender)? || !run.workspace_registration_valid() {
            return Err("Workspace tools require a trusted local main/collaboration session".into());
        }
        if method == "workspace_write" && run.workspace_read_only && self.collaboration_origin(run).map_err(|error| error.message)? {
            return Err("The originating tool allowlist does not permit workspace writes".into());
        }
        let execution_scope = if method == "workspace_execute" {
            let db = self.policy_db.get().ok_or("Workspace policy is unavailable")?;
            let scope = crate::collaboration_policy::RoleScope::for_run(db, &run.sender.run_id,
                &run.sender.engine, &run.sender.workspace_path, run.sender.session_id.as_deref())?
                .ok_or("Workspace registration is unavailable")?;
            if run.workspace_read_only && scope.role == crate::collaboration_policy::SessionRole::Collaborator {
                return Err("The originating tool allowlist does not permit collaboration execution".into());
            }
            Some(scope)
        } else { None };
        let sender = &run.sender;
        let caller = crate::leader::Caller {
            run_id: sender.run_id.clone(), engine: sender.engine.clone(),
            session_id: sender.session_id.clone().ok_or("Workspace tools require a saved originating session")?,
            workspace_path: sender.workspace_path.clone(),
        };
        if let Some(scope) = execution_scope {
            let may_execute = crate::leader::authorize_workspace_tools(&caller)?;
            if scope.role == crate::collaboration_policy::SessionRole::Collaborator && !may_execute {
                return Err("Native permission does not authorize collaboration execution".into());
            }
        }
        operation(&caller, &pending.arguments, !run.workspace_read_only)
    }

    pub(super) fn budget_managed_message(&self, request: &RequestEvent) -> Result<(), String> {
        self.budget_managed_message_with(request, crate::leader::budget_managed_question_exact)
    }

    fn budget_managed_message_with(&self, request: &RequestEvent,
        budget: impl FnOnce(&crate::leader::LeaderIdentity, &crate::leader::LeaderIdentity, &str) -> Result<(), String>) -> Result<(), String> {
        let Some(target) = request.managed_parent.as_ref() else { return Ok(()); };
        let inner = self.inner.lock();
        let pending = inner.pending.get(&request.request_id).filter(|pending| {
            pending.method == "send_message" && pending.arguments == request.arguments
                && !inner.shutdown && inner.ready && pending.epoch == inner.epoch
                && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        }).ok_or("Managed question capability is no longer live")?;
        let sender = &inner.runs.get(&pending.run_id).ok_or("Managed question origin is unavailable")?.sender;
        let identity = crate::leader::LeaderIdentity {
            engine: sender.engine.clone(), session_id: sender.session_id.clone().ok_or("Missing saved question origin")?,
            workspace_path: sender.workspace_path.clone(),
        };
        let target = crate::leader::LeaderIdentity { engine: target.engine.clone(), session_id: target.session_id.clone(), workspace_path: target.workspace_path.clone() };
        let text = request.arguments["message"].as_str().ok_or("Missing managed question")?;
        // Reservation either accepts the exact original body or rejects it.
        // Never rewrite business arguments: their fingerprint must survive retry.
        budget(&identity, &target, text)
    }

    pub(super) fn budget_role_response(&self, run: &Run, method: &str, mut value: Value) -> Result<Value, String> {
        if !self.workspace_role(run)? || !matches!(method, "send_message" | "get_message_status" | "read_messages" | "acknowledge_message") {
            return Ok(value);
        }
        let caller = crate::leader::LeaderIdentity {
            engine: run.sender.engine.clone(), session_id: run.sender.session_id.clone().ok_or("Missing saved response origin")?,
            workspace_path: run.sender.workspace_path.clone(),
        };
        fn identity(value: &Value) -> Result<crate::leader::LeaderIdentity, String> {
            Ok(crate::leader::LeaderIdentity {
                engine: value["engine"].as_str().ok_or("Missing native response engine")?.into(),
                session_id: value["nativeSessionId"].as_str().or_else(|| value["sessionId"].as_str()).ok_or("Missing native response session")?.into(),
                workspace_path: value["workspacePath"].as_str().ok_or("Missing native response workspace")?.into(),
            })
        }
        if let Some(messages) = value.get_mut("messages").and_then(Value::as_array_mut) {
            for message in messages {
                let sender = identity(&message["sender"])?;
                let text = message["message"].as_str().ok_or("Missing inbox message body")?;
                message["message"] = Value::String(crate::leader::budget_managed_question(&sender, &caller, text)?);
            }
        }
        if let Some(receipt) = value.get_mut("receipt").filter(|v| !v.is_null()) {
            let target = identity(&receipt["target"])?;
            let bounded = crate::leader::budget_chat_return(&caller, &target, Value::Null)?;
            if !bounded.is_null() {
                receipt["text"] = Value::String(bounded.to_string());
                if let Some(object) = receipt.as_object_mut() { object.remove("error"); }
                receipt["managedTaskReturn"] = Value::Bool(true);
            }
        }
        Ok(value)
    }
}

/// Monotonic native admission restriction; never accepts model-supplied flags.
pub(crate) fn restrict_workspace_writes(run_id: &str) -> Result<(), String> {
    // Detached workers use the restriction already applied by desktop admission.
    if WORKER_HOST.get().is_some_and(|context| context.run_id == run_id) { return Ok(()); }
    let Some(relay) = MANAGER.get() else { return Ok(()); };
    let mut inner = relay.inner.lock();
    let run = inner.runs.get_mut(run_id).ok_or("Cannot restrict an unregistered workspace run")?;
    run.workspace_read_only = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::ServerHandler;
    use serde_json::json;

    #[test]
    fn workspace_schemas_reject_identity_and_unbounded_inputs() {
        for (method, args) in [
            ("workspace_read", json!({"path":"plan.md"})),
            ("workspace_write", json!({"path":"plan.md","content":"new"})),
            ("workspace_dispatch", json!({"path":"image.png","goal":"draw","acceptance":"review"})),
            ("workspace_execute", json!({"path":"image.png","program":"generator","args":[]})),
        ] {
            assert!(validate_arguments(method, args.clone()).is_ok());
            assert!(requires_saved_session(method));
            for key in ["role", "cwd", "workspace_path", "engine", "run_id", "session_id", "permission", "caller", "allowlist_writes", "env"] {
                let mut forged = args.clone(); forged[key] = json!("forged");
                assert!(validate_arguments(method, forged).is_err(), "{method}: {key}");
            }
            let tools = mcp::HostChatServer::tool_router().list_all();
            let schema = &tools.iter().find(|tool| tool.name == method).unwrap().input_schema;
            assert_eq!(schema["additionalProperties"], false);
        }
        assert!(validate_arguments("workspace_read", json!({"path":"p","offset":0})).is_err());
        assert!(validate_arguments("workspace_read", json!({"path":"p","limit":2001})).is_err());
        assert!(validate_arguments("workspace_write", json!({"path":"p","content":"x".repeat(256*1024+1)})).is_err());
    }

    #[test]
    fn mcp_discovery_exposes_only_authorized_role_tools_and_fails_closed_for_older_hosts() {
        for capabilities in [json!({"taskTools":true}), json!({"taskTools":true,"workspaceTools":true,"roleRestricted":true}),
            json!({"taskTools":false,"workspaceTools":true,"selfUpdateOnly":true})] {
            let enabled = capabilities["workspaceTools"] == true && capabilities["selfUpdateOnly"] != true;
            let server = mcp::server_with_capabilities(RelayClient::new("http://127.0.0.1:12345/host-chat", uuid::Uuid::new_v4().to_string()).unwrap(), Ok(capabilities.clone())).unwrap();
            for name in ["workspace_read", "workspace_write", "workspace_dispatch", "workspace_execute"] {
                assert_eq!(server.get_tool(name).is_some(), enabled, "{name}");
            }
            if capabilities["roleRestricted"] == true {
                for name in ["read_chat", "search_chats", "session_create", "install_plugin", "reload_plugin", "prepare_self_update", "save_workspace_project"] {
                    assert!(server.get_tool(name).is_none(), "{name}");
                }
                assert!(server.get_tool("task_spawn").is_some());
            }
        }
    }

    #[tokio::test]
    async fn mcp_wire_tools_list_contains_strict_workspace_contract_without_privileged_routes() {
        use rmcp::ServiceExt;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let server = mcp::server_with_capabilities(RelayClient::new("http://127.0.0.1:12345/host-chat", uuid::Uuid::new_v4().to_string()).unwrap(),
            Ok(json!({"taskTools":true,"workspaceTools":true,"roleRestricted":true}))).unwrap();
        let (mut client, transport) = tokio::io::duplex(65536);
        let serving = tokio::spawn(async move { server.serve(transport).await.unwrap().waiting().await });
        client.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{},\"clientInfo\":{\"name\":\"workspace-contract-test\",\"version\":\"1\"}}}\n").await.unwrap();
        let mut client = BufReader::new(client);
        let mut line = String::new(); tokio::time::timeout(Duration::from_secs(3), client.read_line(&mut line)).await.unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["id"], 1);
        client.get_mut().write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n").await.unwrap();
        line.clear(); tokio::time::timeout(Duration::from_secs(3), client.read_line(&mut line)).await.unwrap().unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], 2);
        let tools = response["result"]["tools"].as_array().unwrap();
        for name in ["workspace_read", "workspace_write", "workspace_dispatch", "workspace_execute"] {
            let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
        assert!(!tools.iter().any(|tool| matches!(tool["name"].as_str(), Some("read_chat" | "install_plugin" | "session_create"))));
        drop(client);
        tokio::time::timeout(Duration::from_secs(2), serving).await.unwrap().unwrap().unwrap();
    }

    struct TestDirectory(PathBuf);
    impl TestDirectory { fn path(&self) -> &Path { &self.0 } }
    impl Drop for TestDirectory { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    struct SettingsGuard {
        previous_home: Option<std::ffi::OsString>,
        _directory: TestDirectory,
        _lock: parking_lot::MutexGuard<'static, ()>,
    }
    impl Drop for SettingsGuard {
        fn drop(&mut self) {
            match &self.previous_home {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
        }
    }
    fn settings_guard() -> SettingsGuard {
        let lock = crate::paths::HOME_ENV_LOCK.lock();
        let directory = TestDirectory(std::env::temp_dir().join(format!("ccgui-workspace-settings-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(directory.path()).unwrap();
        let previous_home = std::env::var_os("HOME");
        std::env::set_var("HOME", directory.path());
        SettingsGuard { previous_home, _directory:directory, _lock:lock }
    }

    fn fixture(engine: &str, worker: bool, saved: bool) -> (Arc<Relay>, tokio::sync::mpsc::UnboundedReceiver<RelayEvent>, String, TestDirectory) {
        let directory = TestDirectory(std::env::temp_dir().join(format!("ccgui-workspace-relay-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(directory.path()).unwrap();
        let workspace = directory.path().to_string_lossy().to_string();
        let db = crate::db::Db(Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        db.0.lock().execute_batch("CREATE TABLE workspaces(id TEXT,path TEXT,meta TEXT)").unwrap();
        db.0.lock().execute("INSERT INTO workspaces VALUES('workspace',?1,NULL)", [&workspace]).unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut relay = Relay::new(12345, Duration::from_secs(2), Box::new(move |event| tx.send(event).map_err(|_| "closed".into())));
        relay.auto_role_isolation = true;
        let relay = Arc::new(relay);
        assert!(relay.policy_db.set(Arc::new(db)).is_ok());
        let token = relay.register_kind("workspace-run", engine, saved.then_some("trusted-session"), &workspace, worker).unwrap();
        relay.set_ready(true).unwrap();
        (relay, rx, token, directory)
    }

    #[tokio::test]
    async fn four_engine_relay_preserves_native_origin_and_revokes_workspace_capability() {
        let _settings = settings_guard();
        for engine in ["claude", "codex", "agy", "cursor"] {
            let (relay, mut events, token, _directory) = fixture(engine, false, true);
            let task_relay = relay.clone(); let task_token = token.clone();
            let call = tokio::spawn(async move { task_relay.dispatch(&task_token, "workspace_read".into(), json!({"path":"plan.md"})).await });
            let RelayEvent::Request(request) = events.recv().await.unwrap() else { panic!("expected request") };
            let result = relay.with_workspace_tool(&request.request_id, "workspace_read", |caller, args| {
                assert_eq!(caller.engine, engine); assert_eq!(caller.session_id, "trusted-session");
                assert_eq!(caller.workspace_path, request.sender.workspace_path);
                assert_eq!(args, &json!({"path":"plan.md"}));
                Ok(json!({"text":"bounded"}))
            }).unwrap();
            assert!(relay.with_workspace_tool(&request.request_id, "workspace_write", |_,_| Ok(())).is_err());
            relay.respond(&request.request_id, Some(result), None).unwrap();
            assert_eq!(call.await.unwrap().unwrap()["text"], "bounded");
            assert!(relay.with_workspace_tool(&request.request_id, "workspace_read", |_,_| Ok(())).is_err());
            relay.finish("workspace-run");
            assert_eq!(relay.dispatch(&token, "workspace_read".into(), json!({"path":"p"})).await.unwrap_err().status, StatusCode::UNAUTHORIZED);
        }
    }

    #[tokio::test]
    async fn workspace_relay_denies_missing_binding_worker_authority_and_role_bypasses() {
        let _settings = settings_guard();
        let (relay, mut events, token, _directory) = fixture("codex", false, false);
        assert_eq!(relay.dispatch(&token, "workspace_read".into(), json!({"path":"p"})).await.unwrap_err().status, StatusCode::CONFLICT);
        relay.adopt("workspace-run", "trusted-session");
        relay.inner.lock().runs.get_mut("workspace-run").unwrap().workspace_read_only = true;
        let copy = relay.clone(); let copied_token = token.clone();
        let write = tokio::spawn(async move { copy.dispatch(&copied_token,"workspace_write".into(),json!({"path":"p","content":"changed"})).await });
        let RelayEvent::Request(request) = events.recv().await.unwrap() else { panic!("request expected") };
        let card = relay.with_workspace_tool_access(&request.request_id,"workspace_write",|_,_,allowlist_writes| {
            assert!(!allowlist_writes, "only native admission may grant write authority");
            Ok(json!({"status":"dispatchRequired"}))
        }).unwrap();
        relay.respond(&request.request_id,Some(card),None).unwrap();
        assert_eq!(write.await.unwrap().unwrap()["status"],"dispatchRequired");
        for (method, args) in [("read_chat",json!({"session_id":"12345678"})), ("search_chats",json!({"query":"secret"})),
            ("reload_plugin",json!({"id":"test-plugin","expectedVersion":"1.0.0"}))] {
            assert_eq!(relay.dispatch(&token, method.into(), args).await.unwrap_err().status, StatusCode::FORBIDDEN);
        }
        assert!(events.try_recv().is_err());
        let (worker, mut events, token, _directory) = fixture("claude", true, true);
        assert_eq!(worker.dispatch(&token, "workspace_read".into(), json!({"path":"p"})).await.unwrap_err().status, StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn removing_workspace_registration_never_downgrades_the_token_role() {
        let _settings = settings_guard();
        let (relay, mut events, token, directory) = fixture("agy", false, true);
        relay.policy_db.get().unwrap().0.lock().execute("DELETE FROM workspaces", []).unwrap();
        assert_eq!(relay.register_kind("workspace-run", "agy", Some("trusted-session"), directory.path().to_str().unwrap(), false).unwrap(), token);
        assert!(relay.inner.lock().runs["workspace-run"].role_restricted);
        assert_eq!(relay.dispatch(&token, "search_chats".into(), json!({"query":"secret"})).await.unwrap_err().status, StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
        assert_eq!(relay.dispatch(&token, "workspace_read".into(), json!({"path":"p"})).await.unwrap_err().status, StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn stable_workspace_receipt_cannot_bypass_removed_registration() {
        let _settings = settings_guard();
        let (relay, mut events, token, _directory) = fixture("claude", false, true);
        let transport_id = uuid::Uuid::new_v4().to_string();
        let copy = relay.clone(); let copied_token = token.clone(); let copied_id = transport_id.clone();
        let call = tokio::spawn(async move { copy.dispatch_stable(&copied_token,copied_id,"workspace_read".into(),json!({"path":"p"})).await });
        let RelayEvent::Request(request) = events.recv().await.unwrap() else { panic!("request expected") };
        relay.respond(&request.request_id,Some(json!({"text":"previously authorized"})),None).unwrap();
        assert!(call.await.unwrap().is_ok());
        relay.policy_db.get().unwrap().0.lock().execute("DELETE FROM workspaces",[]).unwrap();
        assert_eq!(relay.dispatch_stable(&token,transport_id,"workspace_read".into(),json!({"path":"p"})).await.unwrap_err().status,StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn new_registration_only_tightens_an_existing_token_without_granting_workspace_tools() {
        let _settings = settings_guard();
        let (relay, mut events, _token, directory) = fixture("codex", false, true);
        let db = relay.policy_db.get().unwrap();
        db.0.lock().execute("DELETE FROM workspaces",[]).unwrap();
        let token = relay.register("unscoped-run","codex",Some("unscoped-session"),directory.path().to_str().unwrap()).unwrap();
        assert!(!relay.inner.lock().runs["unscoped-run"].workspace_tools_admitted);
        db.0.lock().execute("INSERT INTO workspaces VALUES('workspace',?1,NULL)",[directory.path().to_str().unwrap()]).unwrap();
        assert_eq!(relay.dispatch(&token,"workspace_read".into(),json!({"path":"p"})).await.unwrap_err().status,StatusCode::FORBIDDEN);
        assert!(relay.inner.lock().runs["unscoped-run"].role_restricted);
        relay.register("unscoped-run","codex",Some("unscoped-session"),directory.path().to_str().unwrap()).unwrap();
        assert!(!relay.inner.lock().runs["unscoped-run"].workspace_tools_admitted);
        db.0.lock().execute("DELETE FROM workspaces",[]).unwrap();
        assert_eq!(relay.dispatch(&token,"search_chats".into(),json!({"query":"secret"})).await.unwrap_err().status,StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn managed_question_budget_rejection_and_retry_preserve_original_business_arguments() {
        let _settings = settings_guard();
        let (relay, mut events, token, _directory) = fixture("codex", false, true);
        let arguments = json!({"session_id":"main-session","engine":"claude","message":"请核对这个结论🚀",
            "intent":"question","request_id":"question-business-id"});
        let copy = relay.clone(); let original = arguments.clone();
        let call = tokio::spawn(async move { copy.dispatch(&token,"send_message".into(),original).await });
        let RelayEvent::Request(mut request) = events.recv().await.unwrap() else { panic!("request expected") };
        request.managed_parent = Some(crate::leader::ManagedParent { branch_id:"native-branch".into(),engine:"claude".into(),
            session_id:"main-session".into(),workspace_path:"native-main-workspace".into() });
        let admitted = request.arguments.clone();
        assert!(relay.budget_managed_message_with(&request,|sender,target,text| {
            assert_eq!(sender.session_id,"trusted-session"); assert_eq!(target.session_id,"main-session");
            assert_eq!(text,arguments["message"].as_str().unwrap());
            Err("Question exceeds remaining return budget; shorten it".into())
        }).is_err());
        assert_eq!(request.arguments,admitted);
        assert_eq!(relay.inner.lock().pending[&request.request_id].arguments,admitted);
        relay.budget_managed_message_with(&request,|_,_,_| Ok(())).unwrap();
        relay.forward_live_message(&request,|| Ok(())).unwrap();
        assert_eq!(relay.inner.lock().pending[&request.request_id].arguments,admitted);
        relay.finish("workspace-run");
        assert!(relay.budget_managed_message_with(&request,|_,_,_| Ok(())).is_err());
        assert!(call.await.unwrap().is_err());
    }

    #[test]
    fn worker_reregistration_and_checkpoint_preserve_monotonic_restriction() {
        let _settings = settings_guard();
        let (relay, _events, token, directory) = fixture("cursor", true, true);
        relay.inner.lock().runs.get_mut("workspace-run").unwrap().workspace_read_only = true;
        assert_eq!(relay.register_kind("workspace-run", "cursor", Some("trusted-session"), directory.path().to_str().unwrap(), true).unwrap(), token);
        let serialized = serde_json::to_value(&relay.inner.lock().runs["workspace-run"]).unwrap();
        let restored: Run = serde_json::from_value(serialized).unwrap();
        assert!(restored.workspace_read_only);
        assert!(relay.register_kind("workspace-run", "claude", Some("trusted-session"), directory.path().to_str().unwrap(), true).is_err());
    }

    #[tokio::test]
    async fn restored_worker_routes_workspace_calls_with_original_token_and_allowlist() {
        let _settings = settings_guard();
        let (relay, _events, token, directory) = fixture("cursor", true, true);
        // A registered collaboration worker, distinct from an ordinary detached
        // main-session worker which may still propose a read-only handoff card.
        relay.policy_db.get().unwrap().0.lock().execute_batch("CREATE TABLE leader_branches(engine TEXT,session_id TEXT,workspace_path TEXT,record_json TEXT)").unwrap();
        relay.policy_db.get().unwrap().0.lock().execute("INSERT INTO leader_branches VALUES('cursor','trusted-session',?1,?2)",
            rusqlite::params![directory.path().to_str().unwrap(),json!({"runId":"workspace-run"}).to_string()]).unwrap();
        let run = {
            let mut inner = relay.inner.lock();
            let run = inner.runs.get_mut("workspace-run").unwrap();
            run.workspace_read_only = true;
            run.tasks = Some(serde_json::from_value(json!({
                "runId":"workspace-run","engine":"cursor","sessionId":"trusted-session",
                "workspacePath":directory.path(),"permission":"auto","rootOnStart":false,
                "rootIdentityBound":true,"rootSavedBaseline":null,"rootForeignClaims":null,"verifiedNewRoot":false,
            })).unwrap());
            run.clone()
        };
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        let mut restored = Relay::new(relay.port, REQUEST_TIMEOUT, Box::new(move |event| tx.send(event).map_err(|_| "closed".into())));
        restored.auto_role_isolation = true;
        let restored = Arc::new(restored);
        assert!(restored.policy_db.set(relay.policy_db.get().unwrap().clone()).is_ok());
        restore_relay(&restored, HostCheckpoint { version:1, profile:directory.path().to_owned(), port:relay.port,
            created_at_ms:wall_time_ms(), runs:vec![run], receipts:vec![] }).unwrap();
        restored.set_ready(true).unwrap();
        let copy = restored.clone(); let copied_token = token.clone();
        let call = tokio::spawn(async move { copy.dispatch(&copied_token,"workspace_read".into(),json!({"path":"p"})).await });
        let RelayEvent::Request(request) = events.recv().await.unwrap() else { panic!("request expected") };
        restored.with_workspace_tool(&request.request_id,"workspace_read",|caller,_| {
            assert_eq!(caller.engine,"cursor"); assert_eq!(caller.session_id,"trusted-session"); Ok(())
        }).unwrap();
        restored.respond(&request.request_id,Some(json!({"text":"restored"})),None).unwrap();
        assert_eq!(call.await.unwrap().unwrap()["text"],"restored");
        assert_eq!(restored.dispatch(&token,"workspace_write".into(),json!({"path":"p","content":"bad"})).await.unwrap_err().status,StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn unsupported_and_sidechat_origins_cannot_acquire_workspace_tools() {
        let _settings = settings_guard();
        let (relay, mut events, token, _directory) = fixture("plugin", false, true);
        assert_eq!(relay.dispatch(&token,"workspace_read".into(),json!({"path":"p"})).await.unwrap_err().status,StatusCode::FORBIDDEN);
        assert!(events.try_recv().is_err());
        let caps = relay.dispatch(&token,"get_host_capabilities".into(),json!({})).await.unwrap();
        assert_eq!(caps["workspaceTools"],false);
        let (relay, _events, _token, _directory) = fixture("claude", false, true);
        let mut run = relay.inner.lock().runs["workspace-run"].clone();
        run.sender.run_id = "sidechat-workspace-run".into();
        // The native sidechat namespace is never an independent workspace identity.
        assert!(crate::engine::sidechat::is_side_run_id(&run.sender.run_id));
        assert!(!run.workspace_registration_valid());
    }

    #[tokio::test]
    async fn default_relay_disables_auto_role_isolation_and_keeps_host_capabilities() {
        let _settings = settings_guard();
        let directory = TestDirectory(std::env::temp_dir().join(format!("ccgui-workspace-relay-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(directory.path()).unwrap();
        let workspace = directory.path().to_string_lossy().to_string();
        let db = crate::db::Db(Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        db.0.lock().execute_batch("CREATE TABLE workspaces(id TEXT,path TEXT,meta TEXT)").unwrap();
        db.0.lock().execute("INSERT INTO workspaces VALUES('workspace',?1,NULL)", [&workspace]).unwrap();
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        let relay = Arc::new(Relay::new(12345, Duration::from_secs(2), Box::new(move |event| tx.send(event).map_err(|_| "closed".into()))));
        assert!(relay.policy_db.set(Arc::new(db)).is_ok());
        let token = relay.register_kind("ordinary-run", "codex", Some("trusted-session"), &workspace, false).unwrap();
        relay.set_ready(true).unwrap();
        assert!(!relay.inner.lock().runs["ordinary-run"].role_restricted);
        let caps = relay.dispatch(&token, "get_host_capabilities".into(), json!({})).await.unwrap();
        assert_eq!(caps["roleRestricted"], false);
        assert_eq!(caps["workspaceTools"], false);
        assert_eq!(caps["pluginManagement"], true);
        assert_eq!(caps["workspaceOrganization"], true);
        assert_eq!(caps["sessionSidebarOrganization"], true);
        let copy = relay.clone();
        let copied_token = token.clone();
        let search = tokio::spawn(async move {
            copy.dispatch(&copied_token, "search_chats".into(), json!({"query": "hello"})).await
        });
        let RelayEvent::Request(request) = events.recv().await.unwrap() else {
            panic!("expected search_chats request");
        };
        assert_eq!(request.method, "search_chats");
        relay.respond(&request.request_id, Some(json!({"matches": []})), None).unwrap();
        assert!(search.await.unwrap().is_ok());
    }
}
