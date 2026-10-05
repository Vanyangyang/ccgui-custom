use super::*;
use serde_json::json;
use tokio::sync::mpsc;

fn fixture(timeout: Duration) -> (Arc<Relay>, mpsc::UnboundedReceiver<RelayEvent>, String) {
    let (tx, rx) = mpsc::unbounded_channel();
    let relay = Arc::new(Relay::new(
        0,
        timeout,
        Box::new(move |event| tx.send(event).map_err(|_| "Test emitter closed".into())),
    ));
    let token = relay
        .register(
            "trusted-run",
            "claude",
            Some("source-session-id"),
            "G:\\trusted-workspace",
        )
        .unwrap();
    (relay, rx, token)
}

fn request(event: RelayEvent) -> RequestEvent {
    match event {
        RelayEvent::Request(event) => event,
        RelayEvent::RunEnded(_) => panic!("expected a request, received run invalidation"),
        RelayEvent::ProcessRetired(_) => panic!("expected a request, received process retirement"),
    }
}

fn send_args(id: &str) -> Value {
    json!({ "session_id": "target-session-id", "message": "authorized test message", "request_id": id })
}

#[tokio::test]
async fn leader_requests_keep_verified_sender_and_expire_with_its_capability() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let args = json!({"request_id":"child-one","engine":"codex","title":"Review","task":"Inspect only"});
    let pending = dispatch(&relay, &token, "leader_spawn", args);
    let event = request(rx.recv().await.unwrap());
    assert_eq!(event.sender.run_id, "trusted-run");
    assert_eq!(event.sender.session_id.as_deref(), Some("source-session-id"));
    assert_eq!(event.sender.workspace_path, "G:\\trusted-workspace");
    assert!(relay.request_is_live(&event.request_id));
    relay.retire_process("trusted-run");
    assert!(!relay.request_is_live(&event.request_id));
    assert!(pending.await.unwrap().is_err());
    assert!(validate_arguments("leader_spawn", json!({
        "request_id":"child-two","engine":"claude","title":"Work","task":"Work",
        "parent_session_id":"forged", "permission":"bypass",
    })).is_err());
    assert!(validate_arguments("leader_reclaim", json!({"branch_id":"a","sender":{"session_id":"forged"}})).is_err());
}

#[tokio::test]
async fn process_retirement_wakes_queues_without_granting_a_chat_capability() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    let count = relay.inner.lock().runs.len();
    relay.retire_process("plugin-or-mission-run");
    assert!(matches!(rx.recv().await.unwrap(), RelayEvent::ProcessRetired(id) if id == "plugin-or-mission-run"));
    assert_eq!(relay.inner.lock().runs.len(), count);
    assert!(relay.authenticate(&token).is_ok());
    assert!(rx.try_recv().is_err());
}

fn dispatch(
    relay: &Arc<Relay>,
    token: &str,
    method: &str,
    args: Value,
) -> tokio::task::JoinHandle<Result<Value, Failure>> {
    let relay = Arc::clone(relay);
    let token = token.to_owned();
    let method = method.to_owned();
    tokio::spawn(async move { relay.dispatch(&token, method, args).await })
}

struct HttpServer {
    task: tokio::task::JoinHandle<()>,
    url: String,
}

impl HttpServer {
    async fn start(relay: Arc<Relay>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://127.0.0.1:{}{ROUTE}",
            listener.local_addr().unwrap().port()
        );
        let task = tokio::spawn(async move {
            axum::serve(listener, router(relay)).await.unwrap();
        });
        Self { task, url }
    }
    fn client(&self, token: &str) -> RelayClient {
        RelayClient::new(&self.url, token.into()).unwrap()
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[test]
fn argument_bounds_and_schema_reject_overrides_and_forged_source() {
    assert_eq!(
        validate_arguments("list_chats", json!({})).unwrap(),
        json!({"limit":50})
    );
    assert!(validate_arguments("list_chats", json!({"limit":200,"query":"metadata"})).is_ok());
    for limit in [json!(0), json!(201), json!(-1), json!(1.5), json!("2")] {
        assert!(validate_arguments("list_chats", json!({"limit":limit})).is_err());
    }
    assert!(validate_arguments("list_chats", json!({"query":"x".repeat(1025)})).is_err());
    assert!(validate_arguments("other", json!({})).is_err());
    let mut args = send_args("safe-request:1");
    assert!(validate_arguments("send_message", args.clone()).is_ok());
    for name in [
        "sender",
        "source_session_id",
        "model",
        "effort",
        "permission_mode",
    ] {
        args[name] = json!("forged");
        assert!(validate_arguments("send_message", args.clone()).is_err());
        args.as_object_mut().unwrap().remove(name);
    }
    for message in [" ", "", &"界".repeat(MAX_MESSAGE_CHARS + 1)] {
        args["message"] = json!(message);
        assert!(validate_arguments("send_message", args.clone()).is_err());
    }
    args["message"] = json!("😀".repeat(MAX_MESSAGE_CHARS));
    assert!(validate_arguments("send_message", args.clone()).is_ok());
    args["session_id"] = json!("1234567");
    assert!(validate_arguments("send_message", args).is_err());
    for id in ["", "with spaces", "☃", "slash/id", &"a".repeat(65)] {
        assert!(validate_arguments("get_message_status", json!({"request_id":id})).is_err());
    }
    let schema = serde_json::to_value(schemars::schema_for!(SendMessageArgs)).unwrap();
    assert_eq!(
        schema["properties"]["message"]["maxLength"],
        MAX_MESSAGE_CHARS
    );
    assert_eq!(schema["additionalProperties"], false);
}

#[test]
fn private_url_validation_refuses_redirect_routes_and_external_hosts() {
    let token = uuid::Uuid::new_v4().to_string();
    assert!(RelayClient::new("http://127.0.0.1:12345/host-chat", token.clone()).is_ok());
    for url in [
        "https://127.0.0.1:12345/host-chat",
        "http://localhost:12345/host-chat",
        "http://127.0.0.2:12345/host-chat",
        "http://example.com:12345/host-chat",
        "http://127.0.0.1:0/host-chat",
        "http://127.0.0.1/host-chat",
        "http://127.0.0.1:12345/other",
        "http://127.0.0.1:12345/host-chat?target=remote",
        "http://127.0.0.1:12345/host-chat#fragment",
        "http://user@127.0.0.1:12345/host-chat",
        "http://127.1:12345/host-chat",
        "http://127.0.0.1:12345/a/../host-chat",
    ] {
        assert!(
            RelayClient::new(url, token.clone()).is_err(),
            "accepted {url}"
        );
    }
    assert!(RelayClient::new("http://127.0.0.1:12345/host-chat", "bad token".into()).is_err());
}

#[test]
fn trusted_origin_registration_is_bounded_and_session_adoption_is_one_way() {
    let (relay, _, token) = fixture(REQUEST_TIMEOUT);
    assert_eq!(
        relay
            .register("trusted-run", "claude", None, "G:\\trusted-workspace")
            .unwrap(),
        token
    );
    assert!(relay
        .register("trusted-run", "codex", None, "G:\\trusted-workspace")
        .is_err());
    assert!(relay
        .register(
            "trusted-run",
            "claude",
            Some("other-session"),
            "G:\\trusted-workspace"
        )
        .is_err());
    assert!(relay.register("", "claude", None, "workspace").is_err());
    assert!(relay
        .register("run", "claude\nforged", None, "workspace")
        .is_err());
    assert!(relay
        .register("run", "claude", None, &"x".repeat(4097))
        .is_err());
    relay.adopt("trusted-run", "source-session-id");
    assert_eq!(
        relay.inner.lock().runs["trusted-run"]
            .sender
            .session_id
            .as_deref(),
        Some("source-session-id")
    );
    for i in 1..MAX_RUNS {
        relay
            .register(&format!("run-{i}"), "claude", None, "workspace")
            .unwrap();
    }
    assert!(relay
        .register("overflow", "claude", None, "workspace")
        .is_err());
}

#[tokio::test]
async fn real_http_authentication_immutable_sender_and_expired_token() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let server = HttpServer::start(Arc::clone(&relay)).await;
    let client = server.client(&token);
    let missing = client
        .client
        .post(&server.url)
        .json(&json!({"method":"list_chats","arguments":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let wrong = client
        .client
        .post(&server.url)
        .bearer_auth(uuid::Uuid::new_v4().to_string())
        .json(&json!({"method":"list_chats","arguments":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let forged = client.client.post(&server.url).bearer_auth(&token)
        .json(&json!({"method":"send_message","arguments":send_args("id-1"),"sender":{"sessionId":"forged"}}))
        .send().await.unwrap();
    assert_eq!(forged.status(), StatusCode::BAD_REQUEST);
    assert!(rx.try_recv().is_err());
    let call = tokio::spawn(async move { client.call("send_message", send_args("id-1")).await });
    let event = request(rx.recv().await.unwrap());
    assert_eq!(event.sender.run_id, "trusted-run");
    assert_eq!(event.sender.engine, "claude");
    assert_eq!(
        event.sender.session_id.as_deref(),
        Some("source-session-id")
    );
    assert_eq!(event.sender.workspace_path, "G:\\trusted-workspace");
    assert_eq!(event.arguments["request_id"], "id-1");
    relay
        .respond(&event.request_id, Some(json!({"status":"queued"})), None)
        .unwrap();
    assert_eq!(call.await.unwrap().unwrap()["status"], "queued");
    relay.finish("trusted-run");
    let RelayEvent::RunEnded(sender) = rx.recv().await.unwrap() else {
        panic!("missing invalidation")
    };
    assert_eq!(sender.session_id.as_deref(), Some("source-session-id"));
    let error = server
        .client(&token)
        .call("list_chats", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("expired"));
    relay.finish("trusted-run");
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn real_http_rejects_oversized_body_before_emission() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let server = HttpServer::start(relay).await;
    let response = server
        .client(&token)
        .client
        .post(&server.url)
        .bearer_auth(token)
        .body("x".repeat(MAX_REQUEST_BYTES + 1))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn readiness_unknown_session_and_adoption_fence_dispatch() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    let result = relay
        .dispatch(&token, "list_chats".into(), json!({}))
        .await
        .unwrap_err();
    assert_eq!(result.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(rx.try_recv().is_err());
    relay.set_ready(true).unwrap();
    let new_token = relay
        .register("new-run", "claude", None, "G:\\new")
        .unwrap();
    for (method, arguments) in [
        ("send_message", send_args("new-id")),
        ("get_message_status", json!({"request_id":"new-id"})),
    ] {
        assert_eq!(
            relay
                .dispatch(&new_token, method.into(), arguments)
                .await
                .unwrap_err()
                .status,
            StatusCode::CONFLICT
        );
    }
    assert!(rx.try_recv().is_err());
    let list = dispatch(&relay, &new_token, "list_chats", json!({}));
    let event = request(rx.recv().await.unwrap());
    assert!(event.sender.session_id.is_none());
    relay
        .respond(&event.request_id, Some(json!([])), None)
        .unwrap();
    assert_eq!(list.await.unwrap().unwrap(), json!([]));
    relay.adopt("new-run", "adopted-session");
    relay.adopt("new-run", "adopted-session");
    let send = dispatch(&relay, &new_token, "send_message", send_args("new-id"));
    let event = request(rx.recv().await.unwrap());
    assert_eq!(event.sender.session_id.as_deref(), Some("adopted-session"));
    relay
        .respond(&event.request_id, Some(json!({"status":"received"})), None)
        .unwrap();
    send.await.unwrap().unwrap();
    let pending = dispatch(&relay, &new_token, "send_message", send_args("conflict-id"));
    let event = request(rx.recv().await.unwrap());
    relay.adopt("new-run", "replacement-session");
    assert!(pending
        .await
        .unwrap()
        .unwrap_err()
        .message
        .contains("unknown"));
    assert!(relay.authenticate(&new_token).is_err());
    assert!(relay
        .respond(&event.request_id, Some(json!("wrong source")), None)
        .is_err());
    let RelayEvent::RunEnded(sender) = rx.recv().await.unwrap() else {
        panic!("missing invalidation")
    };
    assert_eq!(sender.session_id.as_deref(), Some("adopted-session"));
}

#[tokio::test]
async fn responses_are_correlated_exactly_once_and_ready_epochs_retire_pending() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let first = dispatch(&relay, &token, "send_message", send_args("one"));
    let a = request(rx.recv().await.unwrap());
    let second = dispatch(&relay, &token, "send_message", send_args("two"));
    let b = request(rx.recv().await.unwrap());
    assert_ne!(a.request_id, b.request_id);
    assert!(relay
        .respond(
            &uuid::Uuid::new_v4().to_string(),
            Some(json!("forged")),
            None
        )
        .is_err());
    assert!(relay
        .respond(&a.request_id, Some(json!("invalid")), Some("error".into()))
        .is_err());
    relay
        .respond(&b.request_id, Some(json!("two")), None)
        .unwrap();
    relay
        .respond(&a.request_id, Some(json!("one")), None)
        .unwrap();
    assert_eq!(first.await.unwrap().unwrap(), json!("one"));
    assert_eq!(second.await.unwrap().unwrap(), json!("two"));
    assert!(relay
        .respond(&a.request_id, Some(json!("duplicate")), None)
        .is_err());
    let pending = dispatch(&relay, &token, "send_message", send_args("old"));
    let old = request(rx.recv().await.unwrap());
    relay.set_ready(false).unwrap();
    relay.set_ready(true).unwrap();
    assert!(pending
        .await
        .unwrap()
        .unwrap_err()
        .message
        .contains("unknown"));
    assert!(relay
        .respond(&old.request_id, Some(json!("stale")), None)
        .is_err());
    assert_eq!(relay.inner.lock().pending.len(), 0);
}

#[tokio::test]
async fn real_http_timeout_returns_unknown_and_never_replays_send() {
    let (relay, mut rx, token) = fixture(Duration::from_millis(30));
    relay.set_ready(true).unwrap();
    let server = HttpServer::start(Arc::clone(&relay)).await;
    let client = server.client(&token);
    let call = tokio::spawn(async move { client.call("send_message", send_args("same-id")).await });
    let event = request(rx.recv().await.unwrap());
    let error = call.await.unwrap().unwrap_err();
    assert!(error.contains("outcome is unknown") && error.contains("same request_id"));
    assert!(rx.try_recv().is_err());
    assert_eq!(relay.inner.lock().pending.len(), 0);
    assert!(relay
        .respond(&event.request_id, Some(json!({"status":"finished"})), None)
        .is_err());
    let client = server.client(&token);
    let status = tokio::spawn(async move {
        client
            .call("get_message_status", json!({"request_id":"same-id"}))
            .await
    });
    let check = request(rx.recv().await.unwrap());
    assert_eq!(check.method, "get_message_status");
    assert_eq!(check.arguments["request_id"], "same-id");
    relay
        .respond(&check.request_id, Some(json!({"status":"unknown"})), None)
        .unwrap();
    assert_eq!(status.await.unwrap().unwrap()["status"], "unknown");
}

#[tokio::test]
async fn pending_caps_and_finish_revoke_and_unblock_without_fake_completion() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let mut tasks = Vec::new();
    let mut ids = Vec::new();
    for i in 0..MAX_PENDING_PER_RUN {
        tasks.push(dispatch(
            &relay,
            &token,
            "send_message",
            send_args(&format!("id-{i}")),
        ));
        ids.push(request(rx.recv().await.unwrap()).request_id);
    }
    assert_eq!(
        relay
            .dispatch(&token, "list_chats".into(), json!({}))
            .await
            .unwrap_err()
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert!(rx.try_recv().is_err());
    relay.finish("trusted-run");
    for task in tasks {
        assert!(task.await.unwrap().unwrap_err().message.contains("unknown"));
    }
    for id in ids {
        assert!(relay.respond(&id, Some(json!("stale")), None).is_err());
    }
    assert!(relay.authenticate(&token).is_err());
    assert_eq!(relay.inner.lock().pending.len(), 0);
    assert!(matches!(rx.recv().await.unwrap(), RelayEvent::RunEnded(_)));
}

#[tokio::test]
async fn global_pending_cap_and_shutdown_revoke_every_method() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let mut tasks = Vec::new();
    for i in 0..MAX_PENDING {
        let per_run_token = relay
            .register(
                &format!("global-{i}"),
                "claude",
                Some("saved-session"),
                "workspace",
            )
            .unwrap();
        tasks.push(dispatch(&relay, &per_run_token, "list_chats", json!({})));
        request(rx.recv().await.unwrap());
    }
    assert_eq!(
        relay
            .dispatch(&token, "list_chats".into(), json!({}))
            .await
            .unwrap_err()
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
    relay.shutdown();
    for task in tasks {
        assert!(task.await.unwrap().unwrap_err().message.contains("unknown"));
    }
    assert!(relay.set_ready(true).is_err());
    assert!(relay
        .register("replacement", "claude", None, "workspace")
        .is_err());
    for (method, args) in [
        ("list_chats", json!({})),
        ("send_message", send_args("id")),
        ("get_message_status", json!({"request_id":"id"})),
    ] {
        assert_eq!(
            relay
                .dispatch(&token, method.into(), args)
                .await
                .unwrap_err()
                .status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert!(relay.inner.lock().runs.is_empty());
    assert!(relay.inner.lock().pending.is_empty());
}

#[tokio::test]
async fn cancelled_waiter_is_removed_and_oversized_response_is_not_accepted() {
    let (relay, mut rx, token) = fixture(REQUEST_TIMEOUT);
    relay.set_ready(true).unwrap();
    let cancelled = dispatch(&relay, &token, "send_message", send_args("cancel"));
    let event = request(rx.recv().await.unwrap());
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());
    assert!(relay.inner.lock().pending.is_empty());
    assert!(relay
        .respond(&event.request_id, Some(json!({"status":"finished"})), None)
        .is_err());
    let call = dispatch(&relay, &token, "list_chats", json!({}));
    let event = request(rx.recv().await.unwrap());
    assert!(relay
        .respond(
            &event.request_id,
            Some(json!("x".repeat(MAX_RESPONSE_BYTES))),
            None
        )
        .is_err());
    assert!(relay
        .respond(
            &event.request_id,
            None,
            Some("x".repeat(MAX_ERROR_BYTES + 1))
        )
        .is_err());
    relay
        .respond(
            &event.request_id,
            None,
            Some("Frontend durable storage failed".into()),
        )
        .unwrap();
    assert_eq!(
        call.await.unwrap().unwrap_err().message,
        "Frontend durable storage failed"
    );
}

#[test]
fn ledger_window_key_and_serialized_bounds_and_plugin_namespace_isolation() {
    assert!(main_only("main").is_ok());
    for label in ["", "popout", "cu-cursor", "main-2"] {
        assert!(main_only(label).is_err());
    }
    let key = format!("{LEDGER_KEY_PREFIX}[\"ccgui-uuid\",\"window-uuid\"]");
    assert!(ledger_key(&key).is_ok());
    for key in [
        "unreserved",
        LEDGER_KEY_PREFIX,
        &format!("{LEDGER_KEY_PREFIX}\nforged"),
        &format!("{LEDGER_KEY_PREFIX}{}", "x".repeat(512)),
    ] {
        assert!(ledger_key(key).is_err());
    }
    assert!(bounded_json(&json!("123"), 5, "Test").is_ok());
    assert!(bounded_json(&json!("123"), 4, "Test").is_err());
    assert!(bounded_json(&json!("\n"), 3, "Test").is_err());
    let scratch = crate::plugins::test_support::Scratch::new();
    let plugin = scratch.path("reserved-plugin");
    crate::plugins::test_support::write_plugin(
        &plugin,
        &crate::plugins::test_support::valid_manifest(LEDGER_NAMESPACE),
    );
    // The same ordinary plugin id validator used by plugin_storage_* rejects
    // this namespace; it cannot be selected through the public plugin API.
    assert!(crate::plugins::test_support::validate(&plugin).is_err());
    let db = crate::db::Db::open_at(&scratch.path("host.db")).unwrap();
    let value = json!({"requests":[{"requestId":"r1","status":"queued"}]});
    db.plugin_kv_set(LEDGER_NAMESPACE, &key, &value).unwrap();
    assert_eq!(
        db.plugin_kv_get(LEDGER_NAMESPACE, &key).unwrap(),
        Some(value)
    );
    assert!(db.plugin_kv_get("ordinary-plugin", &key).unwrap().is_none());
    db.plugin_kv_delete(LEDGER_NAMESPACE, &key).unwrap();
    assert!(db.plugin_kv_get(LEDGER_NAMESPACE, &key).unwrap().is_none());
}

#[test]
fn rmcp_handler_and_tool_schema_compile() {
    use rmcp::ServerHandler;
    let server = mcp::HostChatServer {
        relay: RelayClient::new(
            "http://127.0.0.1:12345/host-chat",
            uuid::Uuid::new_v4().to_string(),
        )
        .unwrap(),
    };
    let info = server.get_info();
    assert_eq!(info.server_info.name, MCP_SERVER_NAME);
    assert!(info.capabilities.tools.is_some());
    assert!(info
        .instructions
        .unwrap()
        .contains("explicit authorization"));
}

#[test]
fn published_leader_tools_preserve_delegation_without_model_deletion() {
    let tools = mcp::HostChatServer::tool_router().list_all();
    let mut leader_names: Vec<_> = tools
        .iter()
        .filter(|tool| tool.name.starts_with("leader_"))
        .map(|tool| tool.name.as_ref())
        .collect();
    leader_names.sort_unstable();
    assert_eq!(
        leader_names,
        ["leader_list", "leader_renew", "leader_send", "leader_spawn", "leader_stop", "leader_wait"],
        "models may manage child execution but must not archive or delete conversations"
    );

    let spawn = tools.iter().find(|tool| tool.name == "leader_spawn").unwrap();
    let description = spawn.description.as_deref().unwrap();
    assert!(description.contains("same workspace files"));
    assert!(description.contains("Completed children retain their conversation and results"));
    let properties = spawn.input_schema.get("properties").unwrap();
    assert!(properties["task"]["description"]
        .as_str().unwrap().contains("cannot see this conversation"));
    let model_description = properties["model"]["description"].as_str().unwrap();
    assert!(model_description.contains("leader_list modelPolicy"));
    assert!(model_description.contains("denied ID"));
    assert!(model_description.contains("Omit to use the effective default"));
    assert!(
        properties["effort"]["description"]
            .as_str().unwrap().contains("Omit to use the user's default"),
        "effort omission must preserve the user's engine default"
    );
    assert!(description.contains("empty list disables new children"));
    let list = tools.iter().find(|tool| tool.name == "leader_list").unwrap();
    let list_description = list.description.as_deref().unwrap();
    assert!(list_description.contains("allowedModels (null is unrestricted, [] disables NEW children"));
    assert!(list_description.contains("defaultModel (the effective model when omitted)"));

    let wait = tools.iter().find(|tool| tool.name == "leader_wait").unwrap();
    let description = wait.description.as_deref().unwrap();
    assert!(description.contains("during this call (listed in changedBranchIds)"));
    assert!(description.contains("children already finished when the call starts do not end the wait"));
    assert!(description.contains("call again while you still need results"));
}
