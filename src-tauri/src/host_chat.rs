//! Private, per-run authenticated MCP relay to the main CC GUI chat host.
//! This module does not start engines or replay messages. The frontend owns
//! saved-chat resolution, durable deduplication, queueing, and completion.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use parking_lot::Mutex;
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager};
use tokio::sync::{oneshot, watch, Notify, Semaphore};

mod chat_read;
mod workspace_tools;
pub(crate) use workspace_tools::restrict_workspace_writes;

pub const MCP_SERVER_NAME: &str = "ccgui";
pub(crate) const DYNAMIC_CONFIG_ENV: &str = "CCGUI_HOST_CHAT_CONFIG_FILE";
const REQUEST_EVENT: &str = "host-chat://request";
const RUN_ENDED_EVENT: &str = "host-chat://run-ended";
const PROCESS_RETIRED_EVENT: &str = "host-chat://process-retired";
const ROUTE: &str = "/host-chat";
const LEDGER_NAMESPACE: &str = "$ccgui-host-chat";
const LEDGER_KEY_PREFIX: &str = "__host_chat_requests_v1:";
const MAX_MESSAGE_CHARS: usize = 130_000;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_ERROR_BYTES: usize = 8192;
const MAX_LEDGER_BYTES: usize = 64 * 1024 * 1024;
const MAX_RUNS: usize = 512;
const MAX_PENDING: usize = 64;
const MAX_PENDING_PER_RUN: usize = 8;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const BODY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_TRANSPORT_RECEIPTS: usize = 4096;
const MAX_TRANSPORT_BYTES: usize = 64 * 1024 * 1024;
const TRANSPORT_RETENTION_MS: u64 = 10 * 60 * 1000;
const WORKER_LEADER_UNAVAILABLE: &str = "Task tools are unavailable for this worker because it has no trusted task registration. No request was dispatched.";
const SELF_UPDATE_WORKSPACE_UNAVAILABLE: &str = "Self-update tools are restricted to the ccgui-custom workspace. No request was dispatched.";
const SIDECHAT_METHOD_UNAVAILABLE: &str = "Sidechat host tools are restricted to self-update operations. No request was dispatched.";

pub(crate) fn workspace_allows_self_update(workspace_path: &str) -> bool {
    #[cfg(feature = "test-harness")]
    if crate::test_harness::runtime_fixture_enabled() {
        return true;
    }
    crate::creator_skill::self_update_workspace_root(Path::new(workspace_path.trim())).is_some()
}

static MANAGER: OnceLock<Arc<Relay>> = OnceLock::new();
static WORKER_HOST: OnceLock<WorkerHostContext> = OnceLock::new();
static WORKER_EVENT_PRESENTATION: OnceLock<Option<Value>> = OnceLock::new();

/// Native-only capability for precisely one host-registered worker run. Never
/// expose this DTO to the UI, Debug output or argv; it contains the MCP token.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerHostContext {
    profile: PathBuf,
    run_id: String,
    engine: String,
    session_id: Option<String>,
    workspace_path: String,
    #[serde(default)]
    managed_task_parent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    managed_branch_id: Option<String>,
    server_config: Value,
}

impl WorkerHostContext {
    fn is_managed_child(&self, run_id: &str) -> bool {
        self.run_id == run_id
            && self.managed_branch_id.as_deref().is_some_and(|id| !id.trim().is_empty())
    }

    pub(crate) fn managed_branch_id(&self) -> Option<&str> {
        self.managed_branch_id.as_deref()
    }

    pub(crate) fn validate_for(&self, run_id: &str, engine: &str, session_id: Option<&str>, workspace: &str) -> Result<(), String> {
        if self.run_id != run_id || self.engine != engine || self.workspace_path != workspace
            || self.session_id.as_deref() != session_id {
            return Err("Worker host-chat capability does not match the admitted run".into());
        }
        Ok(())
    }
}

/// Only the private, host-admitted capsule establishes worker child identity.
pub(crate) fn worker_is_managed_child(run_id: &str) -> bool {
    WORKER_HOST.get().is_some_and(|context| context.is_managed_child(run_id))
}

pub(crate) fn worker_managed_branch_id(run_id: &str) -> Option<String> {
    WORKER_HOST
        .get()
        .filter(|context| context.is_managed_child(run_id))
        .and_then(|context| context.managed_branch_id())
        .map(str::to_owned)
}

pub(crate) fn worker_task_instructions() -> Option<String> {
    if WORKER_HOST.get().is_some_and(|context| context.managed_branch_id.is_some()) {
        return Some(crate::leader::managed_child_instructions());
    }
    if WORKER_HOST.get().is_some_and(|context| context.managed_task_parent) {
        return Some(crate::leader::owned_task_instructions());
    }
    WORKER_HOST
        .get()
        .map(|_| crate::leader::unscoped_task_instructions())
}

/// The branch identity comes only from the private native launch capsule. A
/// worker cannot opt a caller-provided session into managed execution.
pub(crate) fn validate_worker_session(
    db: &crate::db::Db, run_id: &str, engine: &str,
    session_id: Option<&str>, workspace_path: &str,
) -> Result<(), String> {
    let Some(context) = WORKER_HOST.get() else {
        return crate::leader::validate_worker_session(db, engine, session_id);
    };
    context.validate_for(run_id, engine, session_id, workspace_path)?;
    let presentation = crate::leader::detached_worker_presentation(
        db, run_id, engine, session_id, workspace_path, context.managed_branch_id(),
    )?;
    if let Some(existing) = WORKER_EVENT_PRESENTATION.get() {
        if existing != &presentation { return Err("Worker task presentation changed after admission".into()); }
    } else {
        WORKER_EVENT_PRESENTATION.set(presentation).map_err(|_| "Worker task presentation was already installed")?;
    }
    Ok(())
}

/// Stamp once, before the worker journal assigns its immutable envelope ID.
/// Mutable coordinator state must never rewrite an already sequenced event.
pub(crate) fn annotate_worker_event(event: &mut Value) {
    let (Some(context), Some(Some(presentation))) = (WORKER_HOST.get(), WORKER_EVENT_PRESENTATION.get()) else { return; };
    annotate_worker_presentation(event, &context.engine, &context.run_id, presentation);
}

fn annotate_worker_presentation(event: &mut Value, engine: &str, base_run: &str, presentation: &Value) {
    let Some(run_id) = event["runId"].as_str() else { return; };
    if event["engine"].as_str() != Some(engine)
        || !(run_id == base_run || run_id.strip_prefix(base_run)
            .and_then(|suffix| suffix.strip_prefix("-c"))
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())))
    { return; }
    let mut metadata = presentation.clone();
    if event["kind"] != "session" || run_id != base_run {
        if let Some(metadata) = metadata.as_object_mut() {
            metadata.remove("assignment");
            metadata.remove("assignmentSource");
        }
    }
    event["leader"] = metadata;
}

#[test]
fn worker_assignment_metadata_is_only_on_the_original_session_event() {
    let presentation = serde_json::json!({"branchId":"child", "assignment":"task",
        "assignmentSource":{"engine":"codex","sessionId":"parent","workspacePath":"parent-workspace"}});
    for (run, kind, expected) in [("run", "session", true), ("run", "delta", false), ("run-c1", "session", false)] {
        let mut event = serde_json::json!({"runId":run,"engine":"claude","kind":kind});
        annotate_worker_presentation(&mut event, "claude", "run", &presentation);
        assert_eq!(event["leader"]["branchId"], "child");
        assert_eq!(event["leader"].get("assignment").is_some(), expected);
        assert_eq!(event["leader"].get("assignmentSource").is_some(), expected);
    }
}

pub(crate) fn install_worker_context(context: WorkerHostContext, run_id: &str) -> Result<(), String> {
    if MANAGER.get().is_some() || context.run_id != run_id {
        return Err("Worker host-chat scope conflicts with this process".into());
    }
    let profile = dunce::canonicalize(crate::paths::app_home()).map_err(|_| "Resolve worker host-chat profile failed")?;
    if context.profile != profile { return Err("Worker host-chat profile differs".into()); }
    if context.server_config.as_object().map_or(true, |object| object.len() != 3)
        || context.server_config["env"].as_object().map_or(true, |object| object.len() != 2) {
        return Err("Worker host-chat configuration contains unsupported fields".into());
    }
    let command = context.server_config["command"].as_str().ok_or("Worker MCP command is missing")?;
    let executable = dunce::canonicalize(std::env::current_exe().map_err(|_| "Resolve worker executable failed")?)
        .map_err(|_| "Resolve worker executable failed")?;
    if dunce::canonicalize(command).ok().as_ref() != Some(&executable)
        || context.server_config["args"] != serde_json::json!(crate::paths::service_args("--host-chat-mcp")) {
        return Err("Worker host-chat MCP executable or arguments differ".into());
    }
    let url = context.server_config["env"]["CCGUI_HOST_CHAT_URL"].as_str().ok_or("Worker host-chat URL missing")?;
    let token = context.server_config["env"]["CCGUI_HOST_CHAT_TOKEN"].as_str().ok_or("Worker host-chat token missing")?;
    RelayClient::new(url, token.to_owned())?;
    WORKER_HOST.set(context).map_err(|_| "Worker host-chat scope was already installed".into())
}

/// Must be called by the native admission owner before starting its worker.
pub(crate) fn prepare_worker_context(db: &crate::db::Db, run_id: &str, engine: &str, session_id: Option<&str>, workspace_path: &str, permission: Option<&str>, worker_executable: &Path) -> Result<WorkerHostContext, String> {
    let relay = MANAGER.get().ok_or("Host chat relay is not initialized")?;
    let executable = dunce::canonicalize(worker_executable).map_err(|_| "Resolve worker MCP executable failed")?;
    let profile = dunce::canonicalize(crate::paths::app_home()).map_err(|_| "Resolve host chat profile failed")?;
    let _ = crate::creator_skill::sync_self_update_skill_for_workspace(None, Path::new(workspace_path));
    crate::leader::prepare_worker_run(db, run_id, engine, session_id, workspace_path, permission)?;
    let tasks = match crate::leader::capture_worker_registration(run_id) {
        Ok(Some(tasks)) => tasks,
        outcome => {
            let error = outcome
                .err()
                .unwrap_or_else(|| "Worker task registration was not retained".into());
            crate::leader::fail_launch_run(run_id, &error);
            return Err(error);
        }
    };
    let token = match relay.register_kind(run_id, engine, session_id, workspace_path, true) {
        Ok(token) => token,
        Err(error) => {
            crate::leader::fail_launch_run(run_id, &error);
            return Err(error);
        }
    };
    let mut inner = relay.inner.lock();
    let Some(run) = inner.runs.get_mut(run_id) else {
        drop(inner);
        let error = "Worker registration disappeared".to_string();
        crate::leader::fail_launch_run(run_id, &error);
        return Err(error);
    };
    let managed_branch_id = tasks.managed_branch_id().map(str::to_owned);
    run.tasks = Some(tasks);
    drop(inner);
    Ok(WorkerHostContext {
        profile,
        managed_task_parent: crate::leader::run_owns_tasks(run_id),
        managed_branch_id,
        run_id:run_id.into(), engine:engine.into(), session_id:session_id.map(str::to_owned), workspace_path:workspace_path.into(),
        server_config:serde_json::json!({"command":executable,"args":crate::paths::service_args("--host-chat-mcp"),
            "env":{"CCGUI_HOST_CHAT_URL":format!("http://127.0.0.1:{}{ROUTE}", relay.port),"CCGUI_HOST_CHAT_TOKEN":token}}),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sender {
    run_id: String,
    engine: String,
    session_id: Option<String>,
    workspace_path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestEvent {
    request_id: String,
    sender: Sender,
    method: String,
    arguments: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    managed_parent: Option<crate::leader::ManagedParent>,
    /// Native-only session_create admission; arguments cannot supply it.
    #[serde(skip_serializing_if = "Option::is_none")]
    session_spawn: Option<crate::session_spawn::Grant>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Run {
    token: String,
    sender: Sender,
    #[serde(default)] worker: bool,
    #[serde(default)] tasks: Option<crate::leader::WorkerTaskRegistration>,
    #[serde(default)] workspace_read_only: bool,
    #[serde(default)] role_restricted: bool,
    /// Fixed at native launch; registry edits cannot grant new tools to a
    /// process whose native tool configuration was admitted without this role.
    #[serde(default)] workspace_tools_admitted: bool,
}

impl Run {
    // The native sidechat admission owns this namespace. Derive the scope from
    // the immutable run ID so no new checkpoint field can widen old authority.
    fn self_update_only(&self) -> bool {
        crate::engine::sidechat::is_side_run_id(&self.sender.run_id)
    }

    fn check_sidechat_method(&self, method: &str) -> Result<(), Failure> {
        if !self.self_update_only() { return Ok(()); }
        if !is_self_update_method(method) {
            return Err(Failure::new(StatusCode::FORBIDDEN, SIDECHAT_METHOD_UNAVAILABLE));
        }
        let owner = crate::engine::sidechat::run_owner(&self.sender.run_id)
            .map_err(|error| Failure::new(StatusCode::FORBIDDEN, error))?;
        if crate::engine::sidechat::is_read_only_run(&self.sender.run_id)
            || !workspace_allows_self_update(&self.sender.workspace_path)
            || owner.engine != self.sender.engine || owner.workspace_path != self.sender.workspace_path {
            return Err(Failure::new(StatusCode::FORBIDDEN, "Sidechat self-update capability is no longer live"));
        }
        Ok(())
    }

    fn restart_session(&self, include_workers: bool) -> Option<(String, String, String)> {
        // Hidden Sidechat has separate parent/mode state, not a main-chat tab.
        if self.self_update_only() || (!include_workers && self.worker) { return None; }
        let session = self.sender.session_id.as_ref().filter(|id| !id.trim().is_empty())?;
        Some((self.sender.engine.clone(), session.clone(), self.sender.workspace_path.clone()))
    }
}

struct TransportReceipt {
    run_id: String,
    fingerprint: String,
    response: watch::Sender<Option<Result<Value, Failure>>>,
    completed_at_ms: u64,
    bytes: usize,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTransportReply {
    status: u16,
    result: Option<Value>,
    error: Option<String>,
}
impl SavedTransportReply {
    fn from_result(result: &Result<Value, Failure>) -> Self {
        match result {
            Ok(value) => Self { status:200, result:Some(value.clone()), error:None },
            Err(error) => Self { status:error.status.as_u16(), result:None, error:Some(error.message.clone()) },
        }
    }
    fn into_result(self) -> Result<Result<Value, Failure>, String> {
        match (self.result, self.error) {
            (Some(value), None) if self.status == 200 => { bounded_json(&value, MAX_RESPONSE_BYTES, "Checkpoint response")?; Ok(Ok(value)) },
            (None, Some(error)) if !error.is_empty() && error.len() <= MAX_ERROR_BYTES => {
                Ok(Err(Failure::new(StatusCode::from_u16(self.status).map_err(|_| "Invalid checkpoint status")?, error)))
            }
            _ => Err("Invalid checkpoint response".into()),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTransportReceipt {
    id: String, run_id: String, fingerprint: String, completed_at_ms: u64, reply: SavedTransportReply,
}

/// Native-only update data; the caller must persist it in an owner-only file.
/// This is deliberately not a Tauri command and does not implement Debug.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HostCheckpoint {
    version: u32,
    profile: PathBuf,
    port: u16,
    created_at_ms: u64,
    runs: Vec<Run>,
    receipts: Vec<SavedTransportReceipt>,
}

#[derive(Clone)]
pub(crate) struct UpdateTicket { nonce: String }

struct UpdateFenceGuard { relay:Weak<Relay>, nonce:String, armed:bool }
impl Drop for UpdateFenceGuard {
    fn drop(&mut self) {
        if !self.armed { return; }
        if let Some(relay) = self.relay.upgrade() {
            let mut inner = relay.inner.lock();
            if inner.frozen.as_deref() == Some(&self.nonce) {
                relay.set_update_fence(&mut inner, None);
            }
        }
    }
}

fn wall_time_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

struct Pending {
    run_id: String,
    method: String,
    arguments: Value,
    token: String,
    epoch: u64,
    deadline: Instant,
    response: oneshot::Sender<Result<Value, Failure>>,
}

#[derive(Default)]
struct Inner {
    ready: bool,
    shutdown: bool,
    epoch: u64,
    runs: HashMap<String, Run>,
    tokens: HashMap<String, String>,
    pending: HashMap<String, Pending>,
    frozen: Option<String>,
    transport: HashMap<String, TransportReceipt>,
    transport_bytes: usize,
    transport_reserved: usize,
}

/// Transport completion is only one barrier; target business receipts and
/// unsent composer rows are additionally observed by the frontend.
pub(crate) fn shutdown_activity() -> Vec<String> {
    let Some(relay) = MANAGER.get() else { return vec!["host-messages".into()]; };
    let inner = relay.inner.lock();
    shutdown_activity_inner(&inner)
}

fn shutdown_activity_inner(inner: &Inner) -> Vec<String> {
    let mut reasons = Vec::new();
    if !inner.ready || inner.shutdown
        || !inner.pending.is_empty() || inner.transport_reserved != 0
        || inner.transport.values().any(|receipt| receipt.completed_at_ms == 0)
    { reasons.push("host-messages".into()); }
    if inner.frozen.is_some() { reasons.push("runtime-updating".into()); }
    reasons
}

#[cfg(test)]
mod shutdown_activity_tests {
    use super::*;
    #[test]
    fn relay_availability_and_own_fence_are_distinct_barriers() {
        let mut inner = Inner::default();
        assert_eq!(shutdown_activity_inner(&inner), ["host-messages"]);
        inner.ready = true;
        assert!(shutdown_activity_inner(&inner).is_empty());
        inner.frozen = Some("fence".into());
        assert_eq!(shutdown_activity_inner(&inner), ["runtime-updating"]);
        inner.transport_reserved = 1;
        assert_eq!(shutdown_activity_inner(&inner), ["host-messages", "runtime-updating"]);
        inner.transport_reserved = 0;
        inner.shutdown = true;
        assert_eq!(shutdown_activity_inner(&inner), ["host-messages", "runtime-updating"]);
    }
}

enum RelayEvent {
    Request(RequestEvent),
    RunEnded(Sender),
    ProcessRetired(String),
}

type Emit = dyn Fn(RelayEvent) -> Result<(), String> + Send + Sync;

struct Relay {
    policy_db: OnceLock<Arc<crate::db::Db>>,
    auto_role_isolation: bool,
    port: u16,
    inner: Mutex<Inner>,
    update_frozen: AtomicBool,
    emit: Box<Emit>,
    timeout: Duration,
    http_slots: Semaphore,
    stopped: Notify,
    changed: Notify,
}

#[derive(Clone, Debug)]
struct Failure {
    status: StatusCode,
    message: String,
}

impl Failure {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn unknown(status: StatusCode, reason: &str) -> Self {
        Self::new(
            status,
            format!(
                "Host chat outcome is unknown: {reason}. Reuse the same request_id and check \
             get_message_status before retrying. Do not automatically replay send_message."
            ),
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (
            self.status,
            axum::Json(Reply {
                result: None,
                error: Some(self.message),
            }),
        )
            .into_response()
    }
}

impl Relay {
    fn worker_task_registration(&self, run_id: &str, engine: Option<&str>, workspace: Option<&str>, session: Option<&str>) -> Result<Option<crate::leader::WorkerTaskRegistration>, String> {
        let inner = self.inner.lock();
        let Some(run) = inner.runs.get(run_id).filter(|run| run.worker) else { return Ok(None); };
        let Some(tasks) = &run.tasks else { return Ok(None); };
        if !tasks.matches_origin(run_id, &run.sender.engine, &run.sender.workspace_path, run.sender.session_id.as_deref())
            || engine.is_some_and(|value| value != run.sender.engine)
            || workspace.is_some_and(|value| value != run.sender.workspace_path)
            || run.sender.session_id.as_deref().zip(session).is_some_and(|(expected, actual)| expected != actual)
        {
            return Err("Recovered worker task origin does not match its registered capability".into());
        }
        Ok(Some(tasks.clone()))
    }

    /// Resolve authority from the live authenticated admission, never from the
    /// event sender or tool arguments. Native shortcuts cannot impersonate runs.
    fn self_update_worker_owned(&self, request_id: &str) -> Result<bool, String> {
        self.self_update_origin(request_id).map(|(_, worker)| worker)
    }

    fn self_update_origin(&self, request_id: &str) -> Result<(crate::live_update::channel::Owner, bool), String> {
        let inner = self.inner.lock();
        let pending = inner.pending.get(request_id).filter(|pending| {
            !inner.shutdown && inner.ready && pending.epoch == inner.epoch
                && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        }).ok_or("Self-update request capability is no longer live")?;
        let run = inner.runs.get(&pending.run_id).ok_or("Self-update originating run is unavailable")?;
        run.check_sidechat_method(&pending.method).map_err(|error| error.message)?;
        Ok((crate::live_update::channel::Owner {
            run_id: run.sender.run_id.clone(), engine: run.sender.engine.clone(),
            session_id: run.sender.session_id.clone(), workspace_path: run.sender.workspace_path.clone(),
        }, run.worker))
    }

    /// session_create authority comes only from the live authenticated
    /// admission, never from the event sender or tool arguments.
    fn session_create_origin(&self, request_id: &str) -> Result<crate::session_spawn::Caller, String> {
        let inner = self.inner.lock();
        let pending = inner.pending.get(request_id).filter(|pending| {
            pending.method == "session_create" && !inner.shutdown && inner.ready && pending.epoch == inner.epoch
                && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        }).ok_or("session_create request is no longer live")?;
        let run = inner.runs.get(&pending.run_id).ok_or("session_create originating run is unavailable")?;
        if run.self_update_only() {
            return Err("SPAWN_CALLER_NOT_ROOT: sidechats cannot create independent chats".into());
        }
        let session_id = run.sender.session_id.clone()
            .ok_or("The originating chat has no saved session id yet; no request was dispatched")?;
        Ok(crate::session_spawn::Caller {
            engine: run.sender.engine.clone(), session_id,
            workspace_path: run.sender.workspace_path.clone(),
        })
    }

    fn run_is_live(&self, run_id: &str) -> bool {
        let inner = self.inner.lock();
        !inner.shutdown && inner.runs.contains_key(run_id)
    }

    fn request_is_live(&self, request_id: &str) -> bool {
        let inner = self.inner.lock();
        inner.pending.get(request_id).is_some_and(|pending| {
            !inner.shutdown && inner.ready && pending.epoch == inner.epoch
                && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        })
    }

    fn forward_live_message(&self, request: &RequestEvent, forward: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        // Keep final delivery atomic with token/epoch revocation, after the
        // separate task-ledger check has released its lock.
        let inner = self.inner.lock();
        let live = inner.pending.get(&request.request_id).is_some_and(|pending| {
            pending.method == request.method && matches!(pending.method.as_str(), "send_message" | "session_create")
                && pending.arguments == request.arguments
                && pending.run_id == request.sender.run_id
                && !inner.shutdown && inner.ready && pending.epoch == inner.epoch
                && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        });
        if !live { return Err("Host chat request is no longer live".into()); }
        forward()
    }

    #[cfg(test)]
    fn with_workspace_request<T>(&self, request_id: &str, method: &str,
        operation: impl FnOnce(&str, &Value) -> Result<T, String>) -> Result<T, String> {
        self.with_workspace_request_with_engine(request_id, method, |_, scope, args| operation(scope, args))
    }

    fn with_workspace_request_with_engine<T>(&self, request_id: &str, method: &str,
        operation: impl FnOnce(&str, &str, &Value) -> Result<T, String>) -> Result<T, String> {
        if !matches!(method, "get_workspace_organization" | "save_workspace_project" | "get_session_sidebar_workspaces" | "assign_session_sidebar_workspaces") {
            return Err("Unsupported workspace organization method".into());
        }
        // Fence revocation against the bounded synchronous native operation.
        // Arguments and identity come only from authenticated admission.
        let inner = self.inner.lock();
        let pending = inner.pending.get(request_id).filter(|pending| {
            pending.method == method && !inner.shutdown && inner.ready
                && pending.epoch == inner.epoch && pending.deadline > Instant::now()
                && inner.tokens.get(&pending.token) == Some(&pending.run_id)
        }).ok_or("Workspace organization request is no longer live")?;
        let sender = &inner.runs.get(&pending.run_id).ok_or("Originating run is unavailable")?.sender;
        let scope = serde_json::to_string(&(&sender.engine, &sender.session_id, &sender.workspace_path))
            .map_err(|e| e.to_string())?;
        operation(&sender.engine, &scope, &pending.arguments)
    }

    fn new(port: u16, timeout: Duration, emit: Box<Emit>) -> Self {
        Self {
            policy_db: OnceLock::new(),
            auto_role_isolation: crate::collaboration_policy::auto_native_role_isolation(),
            port,
            inner: Mutex::new(Inner::default()),
            update_frozen: AtomicBool::new(false),
            emit,
            timeout,
            http_slots: Semaphore::new(MAX_PENDING),
            stopped: Notify::new(),
            changed: Notify::new(),
        }
    }

    // Checkpointing can hold the relay lock while reading Leader registrations.
    // Leader admission reads this flag while holding the Leader lock.
    fn is_frozen(&self) -> bool {
        self.update_frozen.load(Ordering::SeqCst)
    }

    fn set_update_fence(&self, inner: &mut Inner, nonce: Option<String>) {
        inner.frozen = nonce;
        self.update_frozen.store(inner.frozen.is_some(), Ordering::SeqCst);
    }

    fn register(
        &self,
        run_id: &str,
        engine: &str,
        session_id: Option<&str>,
        workspace_path: &str,
    ) -> Result<String, String> {
        self.register_kind(run_id, engine, session_id, workspace_path, false)
    }

    fn register_sidechat(&self, run_id: &str, engine: &str, session_id: Option<&str>, workspace_path: &str) -> Result<Option<String>, String> {
        use crate::engine::sidechat;
        if !sidechat::is_side_run_id(run_id) {
            return Ok(None);
        }
        let Some(owner) = sidechat::run_owner_state(run_id)? else {
            return Ok(None);
        };
        if owner.engine != engine || owner.workspace_path != workspace_path {
            return Err("Sidechat host capability does not match its admitted origin".into());
        }
        // Forked `/btw` and `/sidechat` runs mount the host MCP server in every
        // local workspace so their advertised tool schemas and MCP instructions
        // match the parent session's prompt cache prefix; `check_sidechat_method`
        // enforces read-only and self-update boundaries at call time.
        let has_parent = owner.parent_session_id.is_some();
        if !has_parent && (sidechat::is_read_only_run(run_id) || !workspace_allows_self_update(workspace_path)) {
            return Ok(None);
        }
        // Claude passes the parent to --resume --fork-session on the first turn.
        // Wait for the reader to validate and adopt the new branch ID instead.
        let session_id = session_id.filter(|id| owner.parent_session_id.as_deref() != Some(*id));
        if let Some(id) = session_id {
            sidechat::validate_session_owner(&owner, id, None)?;
        }
        self.register(run_id, engine, session_id, workspace_path).map(Some)
    }

    fn register_kind(&self, run_id: &str, engine: &str, session_id: Option<&str>, workspace_path: &str, worker: bool) -> Result<String, String> {
        bounded_origin(run_id, 128, "run id")?;
        bounded_origin(engine, 64, "engine")?;
        bounded_origin(workspace_path, 4096, "workspace path")?;
        if let Some(session) = session_id {
            bounded_origin(session, 256, "source session id")?;
        }
        let role_restricted = self.workspace_role_for_sender(&Sender {
            run_id: run_id.into(), engine: engine.into(), session_id: session_id.map(str::to_owned), workspace_path: workspace_path.into(),
        })?;
        let mut inner = self.inner.lock();
        if inner.shutdown {
            return Err("Host chat relay has shut down".into());
        }
        if inner.frozen.is_some() {
            return Err("Host chat is frozen for update; no run was registered".into());
        }
        if let Some(run) = inner.runs.get_mut(run_id) {
            if run.sender.engine != engine
                || run.sender.workspace_path != workspace_path
                || session_id
                    .is_some_and(|session| run.sender.session_id.as_deref() != Some(session))
            {
                return Err("Host chat run registration conflicts with its trusted sender".into());
            }
            run.worker |= worker;
            run.role_restricted |= role_restricted;
            return Ok(run.token.clone());
        }
        if inner.runs.len() >= MAX_RUNS {
            return Err("Host chat run registration limit reached".into());
        }
        let token = uuid::Uuid::new_v4().to_string();
        inner.tokens.insert(token.clone(), run_id.into());
        inner.runs.insert(
            run_id.into(),
            Run {
                token: token.clone(),
                worker,
                tasks: None,
                workspace_read_only: false,
                role_restricted,
                workspace_tools_admitted: role_restricted,
                sender: Sender {
                    run_id: run_id.into(),
                    engine: engine.into(),
                    session_id: session_id.map(str::to_owned),
                    workspace_path: workspace_path.into(),
                },
            },
        );
        Ok(token)
    }

    fn adopt(&self, run_id: &str, session_id: &str) {
        if bounded_origin(session_id, 256, "source session id").is_err() {
            self.finish(run_id);
            return;
        }
        let retired = {
            let mut inner = self.inner.lock();
            let conflict = if let Some(run) = inner.runs.get_mut(run_id) {
                match run.sender.session_id.as_deref() {
                    None => {
                        run.sender.session_id = Some(session_id.into());
                        false
                    }
                    Some(current) => current != session_id,
                }
            } else {
                false
            };
            // A CLI unexpectedly changing its saved session id must retire
            // provenance rather than continue attributing sends to the old id.
            if conflict {
                Self::revoke(&mut inner, run_id)
            } else {
                None
            }
        };
        if let Some(sender) = retired {
            let _ = (self.emit)(RelayEvent::RunEnded(sender));
        }
    }

    fn revoke(inner: &mut Inner, run_id: &str) -> Option<Sender> {
        let sender = if let Some(run) = inner.runs.remove(run_id) {
            inner.tokens.remove(&run.token);
            Some(run.sender)
        } else {
            None
        };
        let ids: Vec<_> = inner
            .pending
            .iter()
            .filter(|(_, pending)| pending.run_id == run_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(pending) = inner.pending.remove(&id) {
                let _ = pending.response.send(Err(Failure::unknown(
                    StatusCode::CONFLICT,
                    "the originating run ended",
                )));
            }
        }
        sender
    }

    fn finish(&self, run_id: &str) {
        let sender = Self::revoke(&mut self.inner.lock(), run_id);
        if let Some(sender) = sender {
            // Invalidation only: a replacement run for this saved session
            // may already exist. The frontend must re-probe the registry.
            let _ = (self.emit)(RelayEvent::RunEnded(sender));
        }
    }

    fn retire_process(&self, run_id: &str) {
        self.finish(run_id);
        // Plugin/mission runs may own a saved chat without receiving this
        // capability. Their retirement must also wake queued probes. This
        // carries no sender identity or authority: every target is rechecked.
        let _ = (self.emit)(RelayEvent::ProcessRetired(run_id.to_owned()));
    }

    fn set_ready(&self, ready: bool) -> Result<(), String> {
        let mut inner = self.inner.lock();
        if inner.shutdown {
            return Err("Host chat relay has shut down".into());
        }
        if inner.ready == ready {
            return Ok(());
        }
        inner.ready = ready;
        inner.epoch = inner.epoch.wrapping_add(1);
        if !ready {
            for (_, pending) in inner.pending.drain() {
                let _ = pending.response.send(Err(Failure::unknown(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the main chat host became unavailable",
                )));
            }
        }
        Ok(())
    }

    fn shutdown(&self) {
        let mut inner = self.inner.lock();
        inner.shutdown = true;
        inner.ready = false;
        inner.epoch = inner.epoch.wrapping_add(1);
        // A prepared update has already checkpointed these capabilities. Keep
        // them recognizable until the listener closes so clients see a retryable
        // update boundary instead of a false permanent token revocation.
        if inner.frozen.is_none() {
            inner.runs.clear();
            inner.tokens.clear();
        }
        for (_, pending) in inner.pending.drain() {
            let _ = pending.response.send(Err(Failure::unknown(
                StatusCode::SERVICE_UNAVAILABLE,
                "the main CC GUI window closed",
            )));
        }
        self.stopped.notify_waiters();
    }

    fn authenticate(&self, token: &str) -> Result<(), Failure> {
        let inner = self.inner.lock();
        if inner.shutdown && inner.frozen.is_some() && inner.tokens.contains_key(token) {
            return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "Host chat is restarting for update; no request was dispatched"));
        }
        if !inner.shutdown && inner.tokens.contains_key(token) {
            Ok(())
        } else {
            Err(Failure::new(
                StatusCode::UNAUTHORIZED,
                "Host chat token is missing or expired",
            ))
        }
    }

    async fn dispatch(
        self: &Arc<Self>,
        token: &str,
        method: String,
        arguments: Value,
    ) -> Result<Value, Failure> {
        self.dispatch_inner(token, method, arguments, false).await
    }

    async fn dispatch_inner(self: &Arc<Self>, token: &str, method: String, arguments: Value, already_accepted: bool) -> Result<Value, Failure> {
        let arguments = validate_arguments(&method, arguments)
            .map_err(|error| Failure::new(StatusCode::BAD_REQUEST, error))?;
        if method == "get_host_capabilities" {
            self.authenticate(token)?;
            let (tasks_allowed, run_id, engine, workspace_path, self_update_only, workspace_role, workspace_registration_valid) = {
                let mut inner = self.inner.lock();
                let run_id = inner.tokens.get(token).filter(|_| !inner.shutdown).cloned()
                    .ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "Host chat token is missing or expired"))?;
                self.refresh_role_restriction(&mut inner, &run_id)?;
                let run = inner.runs.get(&run_id).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "Host chat token is missing or expired"))?;
                let role = self.workspace_role(run).map_err(|error| Failure::new(StatusCode::FORBIDDEN, error))?;
                (
                    !run.worker || run.tasks.is_some(),
                    run.sender.run_id.clone(),
                    run.sender.engine.clone(),
                    run.sender.workspace_path.clone(),
                    run.self_update_only(),
                    role,
                    run.workspace_registration_valid(),
                )
            };
            // Mirror the parent session's advertised MCP tool set and server
            // instructions for forked `/btw` and `/sidechat` runs so the prompt
            // cache prefix stays byte-identical to the parent. Runtime tool
            // authorization still enforces `check_sidechat_method` on every call.
            let forked_parent_profile = if self_update_only {
                crate::engine::sidechat::run_owner(&run_id)
                    .ok()
                    .and_then(|owner| owner.parent_session_id)
                    .map(|parent_sid| {
                        crate::leader::parent_presentation_profile(&engine, &parent_sid, &workspace_path)
                    })
            } else {
                None
            };
            let advertise_self_update_only = self_update_only && forked_parent_profile.is_none();
            let task_tools = match &forked_parent_profile {
                Some(profile) => profile.has_task_tools,
                None => !advertise_self_update_only && tasks_allowed && crate::leader::run_has_task_capability(&run_id),
            };
            let managed_child = match &forked_parent_profile {
                Some(profile) => profile.is_managed_child,
                None => crate::leader::is_managed_child(&run_id),
            };
            let mut capabilities = serde_json::json!({
                "taskTools": task_tools,
                "workspaceTools": workspace_role && task_tools && workspace_registration_valid,
                "roleRestricted": workspace_role,
                "selfUpdate": !workspace_role && workspace_allows_self_update(&workspace_path),
                "pluginManagement": !workspace_role && !advertise_self_update_only,
                "workspaceOrganization": !workspace_role && !advertise_self_update_only,
                "sessionSidebarOrganization": !workspace_role && !advertise_self_update_only,
            });
            if task_tools {
                if let Some(task_caps) = crate::leader::model_policy::task_spawn_capabilities().await {
                    if let Ok(encoded) = serde_json::to_value(task_caps) {
                        capabilities["taskCapabilities"] = encoded;
                    }
                }
            }
            if advertise_self_update_only { capabilities["selfUpdateOnly"] = Value::Bool(true); }
            if managed_child { capabilities["managedChild"] = Value::Bool(true); }
            return Ok(capabilities);
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let timeout = if method == "get_inbox_status" {
            self.timeout.min(Duration::from_millis(800))
        } else if method == "task_wait" {
            let wait_secs = arguments
                .get("timeout_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(20);
            self.timeout.max(Duration::from_secs(wait_secs.saturating_add(10)))
        } else {
            self.timeout
        };
        let deadline = Instant::now() + timeout;
        let (tx, rx) = oneshot::channel();
        let guard = PendingGuard {
            relay: Arc::downgrade(self),
            request_id: request_id.clone(),
        };
        {
            let mut inner = self.inner.lock();
            let run_id = inner
                .tokens
                .get(token)
                .filter(|_| !inner.shutdown)
                .cloned()
                .ok_or_else(|| {
                    Failure::new(
                        StatusCode::UNAUTHORIZED,
                        "Host chat token is missing or expired",
                    )
                })?;
            self.refresh_role_restriction(&mut inner, &run_id)?;
            let run = inner
                .runs
                .get(&run_id)
                .expect("token references registered run");
            let worker = run.worker;
            let sender = run.sender.clone();
            run.check_sidechat_method(&method)?;
            self.check_workspace_method(run, &method)?;
            // prepare_self_update is admitted for every authenticated origin. A run
            // that still belongs to the desktop process only stages the package:
            // prepare_relay_update refuses to freeze while such a run is alive, so
            // activation waits for it instead of killing it.
            if inner.frozen.is_some() && !already_accepted {
                return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "Host chat is preparing an update; no request was dispatched"));
            }
            if !inner.ready {
                return Err(Failure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Main CC GUI chat host is not ready; no request was dispatched",
                ));
            }
            if requires_saved_session(&method) && sender.session_id.is_none() {
                return Err(Failure::new(
                    StatusCode::CONFLICT,
                    "The originating chat has no saved session id yet; no request was dispatched",
                ));
            }
            // Only native admission or a verified checkpoint can register task
            // ownership. A tool call must never upgrade an unregistered worker.
            if worker && run.tasks.is_none() && crate::leader::is_method(&method) {
                return Err(Failure::new(StatusCode::FORBIDDEN, WORKER_LEADER_UNAVAILABLE));
            }
            if is_self_update_method(&method) && !workspace_allows_self_update(&sender.workspace_path) {
                return Err(Failure::new(StatusCode::FORBIDDEN, SELF_UPDATE_WORKSPACE_UNAVAILABLE));
            }
            if inner.pending.len() >= MAX_PENDING
                || inner
                    .pending
                    .values()
                    .filter(|pending| pending.run_id == run_id)
                    .count()
                    >= MAX_PENDING_PER_RUN
            {
                return Err(Failure::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Host chat pending request limit reached; no request was dispatched",
                ));
            }
            let epoch = inner.epoch;
            inner.pending.insert(
                request_id.clone(),
                Pending {
                    run_id,
                    method: method.clone(),
                    arguments: arguments.clone(),
                    token: token.into(),
                    epoch,
                    deadline,
                    response: tx,
                },
            );
            // Emission and readiness/run revocation share this lock so a
            // retired epoch/token cannot emit a fresh request after fencing.
            (self.emit)(RelayEvent::Request(RequestEvent {
                request_id,
                sender,
                method,
                arguments,
                managed_parent: None,
                session_spawn: None,
            }))
            .map_err(|_| {
                Failure::unknown(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the request could not be delivered to the main chat host",
                )
            })?;
        }
        let result =
            match tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), rx).await {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => Err(Failure::unknown(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the response channel closed",
                )),
                Err(_) => Err(Failure::unknown(
                    StatusCode::GATEWAY_TIMEOUT,
                    "the main chat host did not respond within 30 seconds",
                )),
            };
        drop(guard);
        result
    }

    fn prune_transport(inner: &mut Inner) {
        let now = wall_time_ms();
        let removed: Vec<_> = inner.transport.iter().filter(|(_, receipt)|
            receipt.completed_at_ms != 0 && !inner.runs.contains_key(&receipt.run_id))
            .map(|(id, _)| id.clone()).collect();
        for id in removed {
            if let Some(receipt) = inner.transport.remove(&id) { inner.transport_bytes = inner.transport_bytes.saturating_sub(receipt.bytes); }
        }
        // Expiry keeps a tombstone. Reusing an old ID must never dispatch a
        // write again just because its response payload left the short cache.
        for receipt in inner.transport.values_mut() {
            if receipt.completed_at_ms != 0 && now.saturating_sub(receipt.completed_at_ms) > TRANSPORT_RETENTION_MS && receipt.bytes > 1024 {
                inner.transport_bytes = inner.transport_bytes.saturating_sub(receipt.bytes);
                receipt.bytes = 1024;
                inner.transport_bytes += receipt.bytes;
                receipt.response.send_replace(Some(Err(Failure::unknown(StatusCode::CONFLICT,
                    "the response cache expired; inspect the original operation receipt"))));
            }
        }
    }

    async fn dispatch_stable(self: &Arc<Self>, token: &str, id: String, method: String, arguments: Value) -> Result<Value, Failure> {
        if id.len() != 36 || uuid::Uuid::parse_str(&id).is_err() {
            return Err(Failure::new(StatusCode::BAD_REQUEST, "Invalid stable host chat transport request ID"));
        }
        let arguments = validate_arguments(&method, arguments).map_err(|error| Failure::new(StatusCode::BAD_REQUEST, error))?;
        if method == "get_host_capabilities" {
            return self.dispatch_inner(token, method, arguments, false).await;
        }
        let encoded = serde_json::to_vec(&serde_json::json!([&method, &arguments]))
            .map_err(|_| Failure::new(StatusCode::BAD_REQUEST, "Encode host chat operation failed"))?;
        let fingerprint = format!("{:x}", Sha256::digest(encoded));
        const RESERVATION: usize = MAX_RESPONSE_BYTES + MAX_ERROR_BYTES;
        let (mut response, fresh) = {
            let mut inner = self.inner.lock();
            let run_id = inner.tokens.get(token).filter(|_| !inner.shutdown).cloned()
                .ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "Host chat token is missing or expired"))?;
            self.refresh_role_restriction(&mut inner, &run_id)?;
            let run = inner.runs.get(&run_id).expect("token references registered run");
            run.check_sidechat_method(&method)?;
            self.check_workspace_method(run, &method)?;
            Self::prune_transport(&mut inner);
            if let Some(receipt) = inner.transport.get(&id) {
                if receipt.run_id != run_id || receipt.fingerprint != fingerprint {
                    return Err(Failure::new(StatusCode::CONFLICT, "Host chat request ID conflicts with its original operation"));
                }
                (receipt.response.subscribe(), false)
            } else {
                if inner.frozen.is_some() || !inner.ready {
                    return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "Host chat is unavailable during update; no request was dispatched"));
                }
                if is_self_update_method(&method)
                    && inner.runs.get(&run_id).is_some_and(|run| !workspace_allows_self_update(&run.sender.workspace_path))
                {
                    return Err(Failure::new(StatusCode::FORBIDDEN, SELF_UPDATE_WORKSPACE_UNAVAILABLE));
                }
                if requires_saved_session(&method) && inner.runs.get(&run_id).is_some_and(|run| run.sender.session_id.is_none()) {
                    return Err(Failure::new(StatusCode::CONFLICT, "The originating chat has no saved session id yet; no request was dispatched"));
                }
                if inner.transport.len() >= MAX_TRANSPORT_RECEIPTS
                    || inner.transport_bytes + inner.transport_reserved + RESERVATION > MAX_TRANSPORT_BYTES {
                    return Err(Failure::new(StatusCode::TOO_MANY_REQUESTS, "Host chat receipt capacity reached; no request was dispatched"));
                }
                let (sender, receiver) = watch::channel(None);
                inner.transport_reserved += RESERVATION;
                inner.transport.insert(id.clone(), TransportReceipt { run_id, fingerprint, response:sender, completed_at_ms:0, bytes:0 });
                (receiver, true)
            }
        };
        if fresh {
            let relay = self.clone();
            let token = token.to_owned();
            tokio::spawn(async move {
                // HTTP cancellation cannot cancel an admitted frontend action.
                let execution_relay = relay.clone();
                let execution = tokio::spawn(async move { execution_relay.dispatch_inner(&token, method, arguments, true).await });
                let mut result = execution.await.unwrap_or_else(|_| Err(Failure::unknown(StatusCode::BAD_GATEWAY, "host chat execution task failed")));
                if result.as_ref().err().is_some_and(|error| error.message.len() > MAX_ERROR_BYTES) {
                    result = Err(Failure::unknown(StatusCode::BAD_GATEWAY, "host chat error exceeded the response limit"));
                }
                let saved = SavedTransportReply::from_result(&result);
                let bytes = serde_json::to_vec(&saved).map(|bytes| bytes.len()).unwrap_or(RESERVATION);
                let mut inner = relay.inner.lock();
                inner.transport_reserved = inner.transport_reserved.saturating_sub(RESERVATION);
                if let Some(receipt) = inner.transport.get_mut(&id) {
                    receipt.bytes = bytes;
                    receipt.completed_at_ms = wall_time_ms();
                    receipt.response.send_replace(Some(result));
                    inner.transport_bytes += bytes;
                }
                Self::prune_transport(&mut inner);
                relay.changed.notify_waiters();
            });
        }
        loop {
            if let Some(result) = response.borrow().clone() { return result; }
            if response.changed().await.is_err() { return Err(Failure::unknown(StatusCode::BAD_GATEWAY, "host chat receipt channel closed")); }
        }
    }

    fn respond(
        &self,
        request_id: &str,
        result: Option<Value>,
        error: Option<String>,
    ) -> Result<(), String> {
        if uuid::Uuid::parse_str(request_id).is_err() || request_id.len() != 36 {
            return Err("Invalid host chat response request id".into());
        }
        if result.is_some() == error.is_some() {
            return Err("A host chat response must contain exactly one result or error".into());
        }
        if let Some(value) = &result {
            bounded_json(value, MAX_RESPONSE_BYTES, "Host chat response")?;
        }
        if error
            .as_ref()
            .is_some_and(|message| message.is_empty() || message.len() > MAX_ERROR_BYTES)
        {
            return Err("Host chat error must be nonempty and at most 8192 bytes".into());
        }
        let mut inner = self.inner.lock();
        let pending = inner
            .pending
            .get(request_id)
            .ok_or("Host chat request is unknown, expired, or already answered")?;
        let active = inner.ready
            && !inner.shutdown
            && pending.epoch == inner.epoch
            && pending.deadline > Instant::now()
            && inner
                .tokens
                .get(&pending.token)
                .is_some_and(|run| run == &pending.run_id);
        let budgeted_result = result.map(|value| {
            if !active { return Ok(value); }
            let run = inner.runs.get(&pending.run_id).ok_or("Response origin is unavailable")?;
            self.budget_role_response(run, &pending.method, value)
        }).transpose();
        let pending = inner
            .pending
            .remove(request_id)
            .expect("pending checked above");
        if !active {
            let _ = pending.response.send(Err(Failure::unknown(
                StatusCode::CONFLICT,
                "the response arrived after the request expired",
            )));
            return Err("Host chat response is stale; its outcome is unknown".into());
        }
        let response = match error {
            Some(message) => Err(Failure::new(StatusCode::OK, message)),
            None => budgeted_result.and_then(|value| value.ok_or_else(|| "Missing host response".into()))
                .map_err(|message| Failure::new(StatusCode::OK, message)),
        };
        pending
            .response
            .send(response)
            .map_err(|_| "Host chat caller is no longer waiting; its outcome is unknown".into())
    }
}

struct PendingGuard {
    relay: Weak<Relay>,
    request_id: String,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Some(relay) = self.relay.upgrade() {
            relay.inner.lock().pending.remove(&self.request_id);
        }
    }
}

fn router(relay: Arc<Relay>) -> axum::Router {
    axum::Router::new()
        .route(ROUTE, axum::routing::post(request_handler))
        .with_state(relay)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestPayload {
    #[serde(default)]
    request_id: Option<String>,
    method: String,
    arguments: Value,
}

async fn request_handler(
    State(relay): State<Arc<Relay>>,
    request: axum::extract::Request,
) -> Response {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| token.len() == 36)
        .map(str::to_owned);
    let Some(token) = token else {
        return Failure::new(
            StatusCode::UNAUTHORIZED,
            "Host chat token is missing or expired",
        )
        .into_response();
    };
    if let Err(error) = relay.authenticate(&token) {
        return error.into_response();
    }
    let Ok(_slot) = relay.http_slots.try_acquire() else {
        return Failure::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Host chat HTTP request limit reached; no request was dispatched",
        )
        .into_response();
    };
    let body = match tokio::time::timeout(
        BODY_TIMEOUT,
        axum::body::to_bytes(request.into_body(), MAX_REQUEST_BYTES),
    )
    .await
    {
        Ok(Ok(body)) => body,
        _ => {
            return Failure::new(
                StatusCode::BAD_REQUEST,
                "Host chat request body exceeded its size or read timeout limit",
            )
            .into_response()
        }
    };
    let payload: RequestPayload = match serde_json::from_slice(&body) {
        Ok(payload) => payload,
        Err(_) => {
            return Failure::new(
                StatusCode::BAD_REQUEST,
                "Host chat request must contain method, arguments, and an optional stable request_id",
            )
            .into_response()
        }
    };
    let result = match payload.request_id {
        Some(id) => relay.dispatch_stable(&token, id, payload.method, payload.arguments).await,
        None => relay.dispatch(&token, payload.method, payload.arguments).await,
    };
    match result {
        Ok(result) => axum::Json(Reply {
            result: Some(result),
            error: None,
        })
        .into_response(),
        Err(error) => error.into_response(),
    }
}

/// Freeze new admissions while previously accepted short transactions finish in
/// the old UI document. A timeout automatically releases this operation's fence.
pub(crate) async fn prepare_update(timeout: Duration) -> Result<UpdateTicket, String> {
    let relay = MANAGER.get().ok_or("Host chat relay is not initialized")?;
    prepare_relay_update(relay, timeout).await
}

async fn prepare_relay_update(relay: &Arc<Relay>, timeout: Duration) -> Result<UpdateTicket, String> {
    let ticket = UpdateTicket { nonce:uuid::Uuid::new_v4().to_string() };
    {
        let mut inner = relay.inner.lock();
        if inner.shutdown || inner.frozen.is_some() { return Err("Host chat update preparation is unavailable".into()); }
        if inner.runs.values().any(|run| !run.worker) {
            return Err("A host-chat run still belongs to the desktop process; update cannot preserve it".into());
        }
        relay.set_update_fence(&mut inner, Some(ticket.nonce.clone()));
    }
    let mut fence = UpdateFenceGuard { relay:Arc::downgrade(relay), nonce:ticket.nonce.clone(), armed:true };
    let drained = tokio::time::timeout(timeout, async {
        loop {
            {
                let inner = relay.inner.lock();
                if inner.shutdown || inner.frozen.as_deref() != Some(&ticket.nonce) { return Err("Host chat update fence was retired".to_string()); }
                if inner.pending.is_empty() && inner.transport.values().all(|receipt| receipt.completed_at_ms != 0) { return Ok(()); }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await;
    match drained {
        Ok(Ok(())) => { fence.armed = false; Ok(ticket) },
        result => {
            let mut inner = relay.inner.lock();
            if inner.frozen.as_deref() == Some(&ticket.nonce) {
                relay.set_update_fence(&mut inner, None);
            }
            match result { Ok(Err(error)) => Err(error), _ => Err("Host chat transactions did not drain before the update deadline".into()) }
        }
    }
}

pub(crate) fn checkpoint(ticket: &UpdateTicket) -> Result<HostCheckpoint, String> {
    let relay = MANAGER.get().ok_or("Host chat relay is not initialized")?;
    relay_checkpoint(relay, ticket, dunce::canonicalize(crate::paths::app_home()).map_err(|_| "Resolve host chat checkpoint profile failed")?)
}

/// The coordinator commits a native identity before the poller can acquire the
/// relay lock to adopt it. Checkpoint both halves from that committed capsule.
/// Never synthesize a capability for a worker without an existing admission.
fn refresh_worker_checkpoint_run(run: &mut Run, latest: Option<crate::leader::WorkerTaskRegistration>) -> Result<(), String> {
    if !run.worker || run.tasks.is_none() { return Ok(()); }
    let Some(tasks) = latest else {
        run.tasks = None;
        return Ok(());
    };
    if !tasks.matches_origin(&run.sender.run_id, &run.sender.engine,
        &run.sender.workspace_path, tasks.session_id.as_deref())
        || run.sender.session_id.as_deref().is_some_and(|session| tasks.session_id.as_deref() != Some(session))
    {
        return Err("Worker task checkpoint conflicts with its registered origin".into());
    }
    if run.sender.session_id.is_none() {
        run.sender.session_id = tasks.session_id.clone();
    }
    run.tasks = Some(tasks);
    Ok(())
}

fn relay_checkpoint(relay: &Relay, ticket: &UpdateTicket, profile: PathBuf) -> Result<HostCheckpoint, String> {
    let mut inner = relay.inner.lock();
    if inner.shutdown || inner.frozen.as_deref() != Some(&ticket.nonce) || !inner.pending.is_empty()
        || inner.transport.values().any(|receipt| receipt.completed_at_ms == 0) {
        return Err("Host chat checkpoint requires its drained update fence".into());
    }
    Relay::prune_transport(&mut inner);
    for run in inner.runs.values_mut().filter(|run| run.worker && run.tasks.is_some()) {
        // A retired run must not regain authority from its older admission capsule.
        let latest = crate::leader::capture_worker_registration(&run.sender.run_id)?;
        refresh_worker_checkpoint_run(run, latest)?;
    }
    let mut receipts = Vec::new();
    for (id, receipt) in &inner.transport {
        let result = receipt.response.borrow().clone().ok_or("Host chat receipt is not complete")?;
        receipts.push(SavedTransportReceipt { id:id.clone(), run_id:receipt.run_id.clone(), fingerprint:receipt.fingerprint.clone(),
            completed_at_ms:receipt.completed_at_ms, reply:SavedTransportReply::from_result(&result) });
    }
    Ok(HostCheckpoint { version:1, profile, port:relay.port, created_at_ms:wall_time_ms(), runs:inner.runs.values().cloned().collect(), receipts })
}

pub(crate) fn abort_update(ticket: &UpdateTicket) -> Result<(), String> {
    let relay = MANAGER.get().ok_or("Host chat relay is not initialized")?;
    let mut inner = relay.inner.lock();
    if inner.shutdown || inner.frozen.as_deref() != Some(&ticket.nonce) { return Err("Host chat update fence is no longer owned by this operation".into()); }
    relay.set_update_fence(&mut inner, None);
    relay.changed.notify_waiters();
    Ok(())
}

impl HostCheckpoint {
    /// Recovery verifies worker manifests first, then removes registrations for
    /// workers that did not survive. This never issues a new capability.
    pub(crate) fn retain_runs(&mut self, active: &std::collections::HashSet<String>) {
        self.runs.retain(|run| active.contains(&run.sender.run_id));
        self.receipts.retain(|receipt| active.contains(&receipt.run_id));
    }
}

fn restore_relay(relay: &Relay, checkpoint: HostCheckpoint) -> Result<(), String> {
    if checkpoint.version != 1 || checkpoint.port != relay.port || checkpoint.port == 0
        || checkpoint.runs.len() > MAX_RUNS || checkpoint.receipts.len() > MAX_TRANSPORT_RECEIPTS {
        return Err("Invalid host chat checkpoint bounds or version".into());
    }
    let mut restored = Inner::default();
    for mut run in checkpoint.runs {
        if !run.worker || run.token.len() != 36 || uuid::Uuid::parse_str(&run.token).is_err() {
            return Err("Host chat checkpoint contains a non-worker or invalid capability".into());
        }
        bounded_origin(&run.sender.run_id, 128, "checkpoint run id")?;
        bounded_origin(&run.sender.engine, 64, "checkpoint engine")?;
        bounded_origin(&run.sender.workspace_path, 4096, "checkpoint workspace")?;
        if let Some(session) = &run.sender.session_id { bounded_origin(session, 256, "checkpoint session")?; }
        // Legacy checkpoints can gain restrictions, but a restored token never
        // loses its admission role when the registry later changes.
        run.role_restricted |= relay.workspace_role_for_sender(&run.sender)?;
        if restored.tokens.insert(run.token.clone(), run.sender.run_id.clone()).is_some()
            || restored.runs.insert(run.sender.run_id.clone(), run).is_some() { return Err("Duplicate host chat checkpoint registration".into()); }
    }
    for receipt in checkpoint.receipts {
        if !restored.runs.contains_key(&receipt.run_id) || receipt.id.len() != 36 || uuid::Uuid::parse_str(&receipt.id).is_err()
            || receipt.fingerprint.len() != 64 || !receipt.fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit()) || receipt.completed_at_ms == 0 {
            return Err("Invalid host chat checkpoint receipt identity".into());
        }
        let bytes = serde_json::to_vec(&receipt.reply).map_err(|_| "Encode checkpoint receipt failed")?.len();
        let result = receipt.reply.into_result()?;
        let (response, _) = watch::channel(Some(result));
        restored.transport_bytes += bytes;
        if restored.transport_bytes > MAX_TRANSPORT_BYTES || restored.transport.insert(receipt.id,
            TransportReceipt { run_id:receipt.run_id, fingerprint:receipt.fingerprint, response, completed_at_ms:receipt.completed_at_ms, bytes }).is_some() {
            return Err("Duplicate or oversized host chat checkpoint receipts".into());
        }
    }
    *relay.inner.lock() = restored;
    Ok(())
}

/// Call before ordinary init. Failure to bind the saved port is a hard recovery
/// error; silently choosing another port would strand worker MCP clients.
pub(crate) fn restore(app: &tauri::AppHandle, checkpoint: HostCheckpoint) -> Result<(), String> {
    if MANAGER.get().is_some() { return Err("Host chat relay was initialized before restore".into()); }
    let profile = dunce::canonicalize(crate::paths::app_home()).map_err(|_| "Resolve host chat restore profile failed")?;
    if checkpoint.profile != profile { return Err("Host chat checkpoint belongs to another profile".into()); }
    init_with_checkpoint(app, Some(checkpoint))
}

/// Called once during desktop setup, before the main window is constructed.
pub fn init(app: &tauri::AppHandle) -> Result<(), String> {
    init_with_checkpoint(app, None)
}

/// Hermetic send-path fixtures use MockRuntime but the same authenticated HTTP
/// relay, native registrations and workspace dispatcher as the desktop host.
/// No ordinary profile or production build can install this adapter.
#[cfg(feature = "test-harness")]
pub(crate) fn init_test_relay<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<(), String> {
    let root = crate::test_harness::home_dir().ok_or("A hermetic test harness is required")?;
    let root = dunce::canonicalize(root).map_err(|_| "Resolve isolated fixture root failed")?;
    let profile = dunce::canonicalize(crate::paths::app_home()).map_err(|_| "Resolve isolated fixture profile failed")?;
    if !profile.starts_with(&root) || profile == root {
        return Err("The relay fixture requires an owned isolated profile".into());
    }
    if MANAGER.get().is_some() { return Err("Host relay fixture is already installed in this process".into()); }
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .map_err(|_| "Bind isolated host relay failed")?;
    listener.set_nonblocking(true).map_err(|_| "Configure isolated host relay failed")?;
    let port = listener.local_addr().map_err(|_| "Read isolated host relay address failed")?.port();
    let db = Arc::clone(&app.state::<crate::AppState>().db);
    let app = app.clone();
    let relay = Arc::new(Relay::new(port, REQUEST_TIMEOUT, Box::new(move |event| {
        let RelayEvent::Request(request) = event else { return Ok(()); };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Some(relay) = MANAGER.get() else { return; };
            if !relay.request_is_live(&request.request_id) { return; }
            let result = if workspace_tools::is_method(&request.method) {
                let db = Arc::clone(&app.state::<crate::AppState>().db);
                let routed = request.clone();
                tauri::async_runtime::spawn_blocking(move || relay.handle_workspace_request(&db, &routed))
                    .await.map_err(|_| "Workspace fixture dispatch task failed".to_string()).and_then(|value| value)
            } else if crate::leader::is_method(&request.method) {
                match request.sender.session_id.clone() {
                    Some(session_id) => crate::leader::dispatch(&app.state::<crate::AppState>(), crate::leader::Caller {
                        run_id: request.sender.run_id.clone(), engine: request.sender.engine.clone(), session_id,
                        workspace_path: request.sender.workspace_path.clone(),
                    }, &request.method, request.arguments.clone()).await,
                    None => Err("Collaboration tools require a saved originating session".into()),
                }
            } else {
                Err("This isolated relay fixture has no frontend host for the requested method".into())
            };
            let (value, error) = match result { Ok(value) => (Some(value),None), Err(error) => (None,Some(error)) };
            let _ = relay.respond(&request.request_id,value,error);
        });
        Ok(())
    })));
    relay.policy_db.set(db).map_err(|_| "Isolated relay policy database was already installed")?;
    MANAGER.set(relay.clone()).map_err(|_| "Host relay fixture was installed concurrently")?;
    relay.set_ready(true)?;
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(_) => { relay.shutdown(); return; }
        };
        let stop = relay.clone();
        let _ = axum::serve(listener,router(relay.clone())).with_graceful_shutdown(async move {
            let notified = stop.stopped.notified();
            let shutdown = stop.inner.lock().shutdown;
            if !shutdown { notified.await; }
        }).await;
        relay.shutdown();
    });
    Ok(())
}

fn init_with_checkpoint(app: &tauri::AppHandle, checkpoint: Option<HostCheckpoint>) -> Result<(), String> {
    if let Some(relay) = MANAGER.get() {
        return if relay.inner.lock().shutdown {
            Err("Host chat relay has shut down".into())
        } else {
            Ok(())
        };
    }
    let port = checkpoint.as_ref().map_or(0, |checkpoint| checkpoint.port);
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .map_err(|_| "Bind private host chat relay failed".to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "Configure private host chat relay failed".to_string())?;
    let port = listener
        .local_addr()
        .map_err(|_| "Read private host chat relay address failed".to_string())?
        .port();
    let policy_db = Arc::clone(&app.state::<crate::AppState>().db);
    let app = app.clone();
    let relay = Arc::new(Relay::new(
        port,
        REQUEST_TIMEOUT,
        Box::new(move |event| {
            if let RelayEvent::Request(request) = &event {
                if workspace_tools::is_method(&request.method) {
                    let request = request.clone();
                    let app = app.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let Some(relay) = MANAGER.get() else { return; };
                        let db = &app.state::<crate::AppState>().db;
                        let result = relay.handle_workspace_request(db, &request);
                        let (value, error) = match result {
                            Ok(value) => (Some(value), None),
                            Err(error) => (None, Some(error)),
                        };
                        let _ = relay.respond(&request.request_id, value, error);
                    });
                    return Ok(());
                }
                if is_self_update_method(&request.method) {
                    let request = request.clone();
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let Some(relay) = MANAGER.get() else { return; };
                        let result = if request.method == "prepare_self_update" {
                            prepare_self_update_request(relay, &request).await
                        } else if request.method == "coordinate_self_update" {
                            match relay.self_update_origin(&request.request_id) {
                                Ok((owner, _)) => match serde_json::from_value(request.arguments.clone()) {
                                    Ok(args) => crate::handoff::coordinate_self_update(owner, args).await,
                                    Err(_) => Err("Invalid coordinate_self_update arguments".into()),
                                },
                                Err(error) => Err(error),
                            }
                        } else {
                            match relay.self_update_worker_owned(&request.request_id) {
                                Ok(worker_owned) => {
                                    let args: SelfUpdateStatusArgs = match serde_json::from_value(request.arguments.clone()) {
                                        Ok(args) => args,
                                        Err(_) => { let _ = relay.respond(&request.request_id, None, Some("Invalid get_self_update_status arguments".into())); return; },
                                    };
                                    crate::handoff::self_update_status(&app, worker_owned, args.manifest_sha256.as_deref()).await
                                }
                                Err(error) => Err(error),
                            }
                        };
                        let (value, error) = match result {
                            Ok(value) => (Some(value), None),
                            Err(error) => (None, Some(error)),
                        };
                        let _ = relay.respond(&request.request_id, value, error);
                    });
                    return Ok(());
                }
                if matches!(request.method.as_str(), "read_chat" | "search_chats") {
                    let request = request.clone();
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let Some(relay) = MANAGER.get() else { return; };
                        if !relay.request_is_live(&request.request_id) { return; }
                        let db = Arc::clone(&app.state::<crate::AppState>().db);
                        let method = request.method.clone();
                        let caller_engine = request.sender.engine.clone();
                        let args = request.arguments.clone();
                        let result = tauri::async_runtime::spawn_blocking(move || {
                            if method == "read_chat" {
                                chat_read::execute_read_chat(&db, &caller_engine, args)
                            } else {
                                chat_read::execute_search_chats(&db, &caller_engine, args)
                            }
                        })
                        .await
                        .map_err(|error| format!("Read chat task failed: {error}"))
                        .and_then(|res| res);
                        let (value, error) = match result {
                            Ok(value) => (Some(value), None),
                            Err(error) => (None, Some(error)),
                        };
                        let _ = relay.respond(&request.request_id, value, error);
                    });
                    return Ok(());
                }
                if crate::leader::is_method(&request.method) {
                    let request = request.clone();
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let Some(relay) = MANAGER.get() else { return; };
                        if !relay.request_is_live(&request.request_id) { return; }
                        let result = match request.sender.session_id {
                            Some(session_id) => crate::leader::dispatch(
                                &app.state::<crate::AppState>(),
                                crate::leader::Caller {
                                    run_id: request.sender.run_id,
                                    engine: request.sender.engine,
                                    session_id,
                                    workspace_path: request.sender.workspace_path,
                                },
                                &request.method,
                                request.arguments,
                            ).await,
                            None => Err("Collaboration tools require a saved originating session".into()),
                        };
                        let (value, error) = match result {
                            Ok(value) => (Some(value), None),
                            Err(error) => (None, Some(error)),
                        };
                        // The original relay validates epoch, deadline and token;
                        // a late result cannot revive a retired parent capability.
                        let _ = relay.respond(&request.request_id, value, error);
                    });
                    return Ok(());
                }
                if request.method == "session_create" {
                    let request = request.clone();
                    let app = app.clone();
                    // Relay emission holds its mutex; admit in a separate turn.
                    tauri::async_runtime::spawn(async move {
                        let Some(relay) = MANAGER.get() else { return; };
                        if !relay.request_is_live(&request.request_id) { return; }
                        let mut started = None;
                        let result = (|| {
                            let caller = relay.session_create_origin(&request.request_id)?;
                            let args: crate::session_spawn::SessionCreateArgs = serde_json::from_value(request.arguments.clone())
                                .map_err(|_| "Invalid session_create arguments".to_string())?;
                            let grant = crate::session_spawn::admit(&caller, &args, &|run_id| relay.run_is_live(run_id))?;
                            if grant.mode == "start" { started = Some(grant.run_id.clone()); }
                            let mut routed = request.clone();
                            routed.session_spawn = Some(grant);
                            relay.forward_live_message(&routed, || {
                                app.get_webview_window("main")
                                    .ok_or_else(|| "Main chat window is unavailable".to_string())?
                                    .emit(REQUEST_EVENT, &routed)
                                    .map_err(|_| "Emit host chat event failed".to_string())
                            })
                        })();
                        if let Err(error) = result {
                            // A reservation that never reached the desktop host launched nothing.
                            if let Some(run_id) = started {
                                crate::session_spawn::report(&run_id, "failed", None, Some("The request was not delivered to the desktop host; nothing was sent"));
                            }
                            let _ = relay.respond(&request.request_id, None, Some(error));
                        }
                    });
                    return Ok(());
                }
                if request.method == "send_message" {
                    let request = request.clone();
                    let app = app.clone();
                    // Relay emission holds its mutex. Check the task ledger in
                    // a separate turn to avoid nesting relay and leader locks.
                    tauri::async_runtime::spawn(async move {
                        let Some(relay) = MANAGER.get() else { return; };
                        if !relay.request_is_live(&request.request_id) { return; }
                        let result = forward_saved_chat_message(&request, |sender, args| {
                            check_send_message_workspace_access(
                                &app.state::<crate::AppState>().db,
                                sender,
                                args,
                            )?;
                            crate::session_spawn::check_send_message(&sender.engine, &sender.session_id)?;
                            crate::leader::validate_parent_message(sender, &args.session_id,
                                args.engine.as_deref(), args.workspace_path.as_deref(),
                                args.intent == Some(MessageIntent::Question))?;
                            Ok(if args.intent == Some(MessageIntent::Question) {
                                crate::leader::managed_parent_message(sender, &args.session_id,
                                    args.engine.as_deref(), args.workspace_path.as_deref())
                            } else { None })
                        }, |routed| {
                            let routed = routed.clone();
                            relay.budget_managed_message(&routed)?;
                            relay.forward_live_message(&routed, || {
                                app.get_webview_window("main")
                                    .ok_or_else(|| "Main chat window is unavailable".to_string())?
                                    .emit(REQUEST_EVENT, &routed)
                                    .map_err(|_| "Emit host chat event failed".to_string())
                            })
                        });
                        if let Err(error) = result {
                            let _ = relay.respond(&request.request_id, None, Some(error));
                        }
                    });
                    return Ok(());
                }
            }
            let window = app
                .get_webview_window("main")
                .ok_or("Main chat window is unavailable")?;
            let result = match event {
                RelayEvent::Request(request) => window.emit(REQUEST_EVENT, request),
                RelayEvent::RunEnded(sender) => window.emit(RUN_ENDED_EVENT, sender),
                RelayEvent::ProcessRetired(run_id) => window.emit(
                    PROCESS_RETIRED_EVENT, serde_json::json!({ "runId": run_id })),
            };
            result.map_err(|_| "Emit host chat event failed".into())
        }),
    ));
    relay.policy_db.set(policy_db).map_err(|_| "Workspace policy database was already installed")?;
    if let Some(checkpoint) = checkpoint { restore_relay(&relay, checkpoint)?; }
    if MANAGER.set(Arc::clone(&relay)).is_err() {
        return Err("Host chat relay was initialized concurrently".into());
    }
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(_) => {
                relay.shutdown();
                eprintln!("[host-chat] relay listener failed");
                return;
            }
        };
        let stop = Arc::clone(&relay);
        let result = axum::serve(listener, router(Arc::clone(&relay)))
            .with_graceful_shutdown(async move {
                let notified = stop.stopped.notified();
                let shutdown = stop.inner.lock().shutdown;
                if !shutdown {
                    notified.await;
                }
            })
            .await;
        relay.shutdown();
        if result.is_err() {
            eprintln!("[host-chat] relay stopped unexpectedly");
        }
    });
    Ok(())
}

/// Main-window destruction permanently retires all issued run tokens.
pub fn shutdown() {
    if let Some(relay) = MANAGER.get() {
        relay.shutdown();
    }
}

pub fn server_for_run(
    run_id: &str,
    engine: &str,
    session_id: Option<&str>,
    workspace_path: &str,
) -> Result<Option<Value>, String> {
    if let Some(context) = WORKER_HOST.get() {
        context.validate_for(run_id, engine, session_id, workspace_path)?;
        return Ok(Some(context.server_config.clone()));
    }
    let Some(relay) = MANAGER.get() else {
        return Ok(None);
    };
    let exe = std::env::current_exe()
        .map_err(|_| "Locate host chat MCP executable failed".to_string())?;
    let exe = exe
        .to_str()
        .ok_or("Host chat MCP executable path is not valid UTF-8")?;
    let token = if crate::engine::sidechat::is_side_run_id(run_id) {
        let Some(token) = relay.register_sidechat(run_id, engine, session_id, workspace_path)? else { return Ok(None); };
        token
    } else {
        relay.register(run_id, engine, session_id, workspace_path)?
    };
    let _ = crate::creator_skill::sync_self_update_skill_for_workspace(None, Path::new(workspace_path));
    Ok(Some(serde_json::json!({
        "command": exe,
        "args": crate::paths::service_args("--host-chat-mcp"),
        "env": {
            "CCGUI_HOST_CHAT_URL": format!("http://127.0.0.1:{}{ROUTE}", relay.port),
            "CCGUI_HOST_CHAT_TOKEN": token,
        }
    })))
}

pub fn adopt_session(run_id: &str, session_id: &str) {
    if adopt_session_with(MANAGER.get().map(AsRef::as_ref), run_id, session_id,
        crate::session_spawn::bind).is_err() {
        // The engine may already be running. Retain its reservation and report
        // uncertainty; never retry the launch or remove the saved conversation.
        const ERROR: &str = "SESSION_ORIGIN_BIND_FAILED: the run started but its session provenance could not be persisted; host chat capability was revoked";
        crate::session_spawn::report(run_id, "unknown", None, Some(ERROR));
        eprintln!("[session-spawn] {ERROR}");
    }
}

fn adopt_session_with(
    relay: Option<&Relay>, run_id: &str, session_id: &str,
    bind: impl FnOnce(&str, &str) -> Result<bool, String>,
) -> Result<(), String> {
    // Worker processes use the parent's relay and have no local provenance
    // store. The parent binds when worker_host receives the session event.
    let Some(relay) = relay else { return Ok(()); };
    if let Err(error) = bind(run_id, session_id) {
        relay.finish(run_id);
        return Err(error);
    }
    relay.adopt(run_id, session_id);
    Ok(())
}

pub(crate) fn active_sessions_for_restart(include_workers: bool) -> Vec<(String, String, String)> {
    let Some(relay) = MANAGER.get() else {
        return Vec::new();
    };
    let inner = relay.inner.lock();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for run in inner.runs.values() {
        let Some(item) = run.restart_session(include_workers) else { continue; };
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

/// Restore authority only from an existing relay capability and its checkpoint.
/// Worker discovery alone is never an admission source.
pub(crate) fn restore_worker_tasks(run_id: &str, engine: Option<&str>, workspace: Option<&str>, session: Option<&str>) -> Result<bool, String> {
    let Some(relay) = MANAGER.get() else { return Ok(false); };
    let Some(registration) = relay.worker_task_registration(run_id, engine, workspace, session)? else { return Ok(false); };
    crate::leader::restore_worker_registration(&registration)?;
    Ok(true)
}

pub(crate) fn worker_task_engine(run_id: &str) -> Option<String> {
    let relay = MANAGER.get()?;
    let inner = relay.inner.lock();
    inner.runs.get(run_id).filter(|run| run.worker && run.tasks.is_some())
        .map(|run| run.sender.engine.clone())
}

pub(crate) fn active_runs_snapshot() -> Option<crate::live_update::channel::ActiveRunsSnapshot> {
    let relay = MANAGER.get()?;
    let inner = relay.inner.lock();
    if inner.shutdown {
        return None;
    }
    let mut run_ids = std::collections::HashSet::with_capacity(inner.runs.len());
    let mut owners = Vec::with_capacity(inner.runs.len());
    for run in inner.runs.values() {
        run_ids.insert(run.sender.run_id.clone());
        owners.push(crate::live_update::channel::Owner {
            run_id: run.sender.run_id.clone(),
            engine: run.sender.engine.clone(),
            session_id: run.sender.session_id.clone(),
            workspace_path: run.sender.workspace_path.clone(),
        });
    }
    Some(crate::live_update::channel::ActiveRunsSnapshot { run_ids, owners })
}
pub(crate) fn revoke_run(run_id: &str) {
    if let Some(relay) = MANAGER.get() { relay.finish(run_id); }
}

/// Fence a delayed managed plugin IPC before it begins changing files/state.
/// Ordinary plugin-center actions do not carry a relay request capability.
pub(crate) fn require_live_plugin_request(request_id: Option<&str>) -> Result<(), String> {
    if let Some(id) = request_id {
        if !MANAGER.get().is_some_and(|relay| relay.request_is_live(id)) {
            return Err("Plugin management request expired; no mutation was started".into());
        }
    }
    Ok(())
}

pub(crate) fn is_frozen() -> bool {
    MANAGER.get().is_some_and(|relay| relay.is_frozen())
}

pub fn finish_run(run_id: &str) {
    crate::auto_title::origin::finish_run(run_id);
    if crate::assistant_notices::completion_outbox::finish_run(run_id).is_err() { eprintln!("[assistant-notices] completion cleanup failed"); }
    crate::leader::finish_run(run_id);
    abandon_launch(run_id);
}

/// Pre-launch failure cleanup: no child process started, so record the
/// authoritative launch failure instead of sealing the branch as `"unknown"`.
pub(crate) fn fail_launch(run_id: &str, error: &str) {
    crate::auto_title::origin::finish_run(run_id);
    if crate::assistant_notices::completion_outbox::finish_run(run_id).is_err() { eprintln!("[assistant-notices] completion cleanup failed"); }
    crate::leader::fail_launch_run(run_id, error);
    abandon_launch(run_id);
}

/// Relay-side retirement only: for a launch that never registered with the
/// Leader ledger, whose entry for this id may still belong to an earlier run.
pub(crate) fn abandon_launch(run_id: &str) {
    if let Some(relay) = MANAGER.get() {
        relay.retire_process(run_id);
    }
}

pub(crate) fn main_only(label: &str) -> Result<(), String> {
    if label == "main" {
        Ok(())
    } else {
        Err("Host chat commands are restricted to the main window".into())
    }
}

#[cfg(test)]
pub(crate) fn with_workspace_request<T>(label: &str, request_id: &str, method: &str,
    operation: impl FnOnce(&str, &Value) -> Result<T, String>) -> Result<T, String> {
    main_only(label)?;
    MANAGER.get().ok_or("Host chat relay is not initialized")?
        .with_workspace_request(request_id, method, operation)
}

pub(crate) fn with_workspace_request_with_engine<T>(label: &str, request_id: &str, method: &str,
    operation: impl FnOnce(&str, &str, &Value) -> Result<T, String>) -> Result<T, String> {
    main_only(label)?;
    MANAGER.get().ok_or("Host chat relay is not initialized")?
        .with_workspace_request_with_engine(request_id, method, operation)
}

fn check_send_message_workspace_access(
    db: &crate::db::Db,
    sender: &crate::leader::LeaderIdentity,
    args: &SendMessageArgs,
) -> Result<(), String> {
    let denied_map = crate::settings::read_settings()
        .map(|s| s.workspace_denied_engines)
        .unwrap_or_default();
    if denied_map.is_empty() {
        return Ok(());
    }
    let conn = db.0.lock();
    let caller_denied =
        crate::workspace_engine_access::DeniedSet::from_map(&conn, &denied_map, &sender.engine)?;
    if args
        .workspace_path
        .as_deref()
        .is_some_and(|w| caller_denied.denies_path(w))
    {
        return Err("Unknown or unavailable local session_id".into());
    }
    if let Some(target_engine) = args.engine.as_deref() {
        let target_denied =
            crate::workspace_engine_access::DeniedSet::from_map(&conn, &denied_map, target_engine)?;
        if target_denied.denies_session_in_db(
            &conn,
            &sender.engine,
            &sender.session_id,
            &sender.workspace_path,
        ) {
            return Err(format!(
                "Engine '{target_engine}' is disabled for this workspace in workspace access settings"
            ));
        }
    }
    let mut prefix = String::with_capacity(args.session_id.len() + 1);
    for ch in args.session_id.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            prefix.push('\\');
        }
        prefix.push(ch);
    }
    prefix.push('%');
    let mut stmt = conn
        .prepare(
            "SELECT engine, session_id, workspace_path FROM sessions
             WHERE session_id = ?1 OR session_id LIKE ?2 ESCAPE '\\'",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map(rusqlite::params![args.session_id, prefix], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    let scoped: Vec<(String, String, String)> = rows
        .into_iter()
        .filter(|(eng, _, ws)| {
            args.engine.as_deref().is_none_or(|e| e == eng)
                && args.workspace_path.as_deref().is_none_or(|w| {
                    crate::workspace_engine_access::normalize_path(ws)
                        == crate::workspace_engine_access::normalize_path(w)
                })
        })
        .collect();
    if scoped.is_empty() {
        return Ok(());
    }
    let visible: Vec<(String, String, String)> = scoped
        .iter()
        .filter(|(eng, sid, ws)| !caller_denied.denies_session_in_db(&conn, eng, sid, ws))
        .cloned()
        .collect();
    if visible.is_empty() {
        return Err("Unknown or unavailable local session_id".into());
    }
    let exact: Vec<_> = visible
        .iter()
        .filter(|(_, sid, _)| sid == &args.session_id)
        .cloned()
        .collect();
    let matched = if !exact.is_empty() { exact } else { visible };
    if matched.len() == 1 {
        let target_engine = &matched[0].0;
        let target_denied =
            crate::workspace_engine_access::DeniedSet::from_map(&conn, &denied_map, target_engine)?;
        if target_denied.denies_session_in_db(
            &conn,
            &sender.engine,
            &sender.session_id,
            &sender.workspace_path,
        ) {
            return Err(format!(
                "Engine '{target_engine}' is disabled for this workspace in workspace access settings"
            ));
        }
    }
    Ok(())
}

#[tauri::command]
pub fn host_chat_ready(window: tauri::WebviewWindow, ready: bool) -> Result<(), String> {
    main_only(window.label())?;
    MANAGER
        .get()
        .ok_or("Host chat relay is not initialized")?
        .set_ready(ready)
}

#[tauri::command]
pub fn host_chat_request_active(window: tauri::WebviewWindow, request_id: String) -> Result<bool, String> {
    main_only(window.label())?;
    bounded_origin(&request_id, 256, "request id")?;
    Ok(MANAGER.get().ok_or("Host chat relay is not initialized")?.request_is_live(&request_id))
}

#[cfg(all(feature = "test-harness", debug_assertions))]
struct PluginFixtureOrigin {
    relay: Arc<Relay>,
    run_id: String,
}

#[cfg(all(feature = "test-harness", debug_assertions))]
impl Drop for PluginFixtureOrigin {
    fn drop(&mut self) {
        self.relay.finish(&self.run_id);
    }
}

/// Hermetic GUI acceptance only: exercise authenticated native admission and
/// the normal main-window relay without launching an engine or exposing tokens.
#[cfg(all(feature = "test-harness", debug_assertions))]
#[tauri::command]
pub async fn host_chat_plugin_fixture_call(
    window: tauri::WebviewWindow,
    method: String,
    arguments: Value,
) -> Result<Value, String> {
    main_only(window.label())?;
    if !crate::test_harness::runtime_fixture_enabled()
        || std::env::var("CCGUI_RUNTIME_FIXTURE_COMMANDS").as_deref() != Ok("1") {
        return Err("Plugin fixture commands require an explicitly enabled isolated runtime fixture".into());
    }
    if !is_plugin_method(&method) {
        return Err("Plugin fixture only accepts plugin management methods".into());
    }
    let relay = MANAGER.get().ok_or("Host chat relay is not initialized")?.clone();
    let run_id = format!("plugin-fixture-{}", uuid::Uuid::new_v4());
    let workspace = crate::paths::app_home();
    let token = relay.register(&run_id, "fixture", Some("plugin-fixture-session"), &workspace.to_string_lossy())?;
    let _origin = PluginFixtureOrigin { relay: relay.clone(), run_id };
    relay.dispatch(&token, method, arguments).await.map_err(|error| error.message)
}

#[tauri::command]
pub fn host_chat_respond(
    window: tauri::WebviewWindow,
    request_id: String,
    result: Option<Value>,
    error: Option<String>,
) -> Result<(), String> {
    main_only(window.label())?;
    MANAGER
        .get()
        .ok_or("Host chat relay is not initialized")?
        .respond(&request_id, result, error)
}

#[tauri::command]
pub fn host_chat_is_running(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    session_id: String,
) -> Result<bool, String> {
    main_only(window.label())?;
    bounded_origin(&session_id, 256, "target session id")?;
    Ok(state
        .processes
        .get(&session_id)
        .is_some_and(|entry| entry.child.is_some() && entry.pid != 0))
}

fn ledger_key(key: &str) -> Result<(), String> {
    if !key.starts_with(LEDGER_KEY_PREFIX)
        || key.len() <= LEDGER_KEY_PREFIX.len()
        || key.chars().count() > 512
        || key.chars().any(char::is_control)
    {
        return Err("Invalid reserved host chat ledger key".into());
    }
    Ok(())
}

#[tauri::command]
pub fn host_chat_ledger_get(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    key: String,
) -> Result<Option<Value>, String> {
    main_only(window.label())?;
    ledger_key(&key)?;
    let value = db.plugin_kv_get(LEDGER_NAMESPACE, &key)?;
    if let Some(value) = &value {
        bounded_json(value, MAX_LEDGER_BYTES, "Host chat ledger")?;
    }
    Ok(value)
}

#[tauri::command]
pub fn host_chat_ledger_set(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    key: String,
    value: Value,
) -> Result<(), String> {
    main_only(window.label())?;
    ledger_key(&key)?;
    bounded_json(&value, MAX_LEDGER_BYTES, "Host chat ledger")?;
    db.plugin_kv_set(LEDGER_NAMESPACE, &key, &value)
}

#[tauri::command]
pub fn host_chat_ledger_delete(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    key: String,
) -> Result<(), String> {
    main_only(window.label())?;
    ledger_key(&key)?;
    db.plugin_kv_delete(LEDGER_NAMESPACE, &key)
}

fn bounded_origin(value: &str, max_chars: usize, field: &str) -> Result<(), String> {
    if value.trim().is_empty()
        || value.chars().count() > max_chars
        || value.chars().any(char::is_control)
    {
        Err(format!("Invalid host chat {field}"))
    } else {
        Ok(())
    }
}

// Serialize into a capped sink, rather than allocate a second arbitrarily
// large serialized ledger/response just to measure it.
fn bounded_json(value: &Value, max_bytes: usize, label: &str) -> Result<(), String> {
    struct Capped {
        written: usize,
        limit: usize,
    }
    impl std::io::Write for Capped {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.limit.saturating_sub(self.written) {
                return Err(std::io::Error::other("JSON size limit"));
            }
            self.written += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(
        Capped {
            written: 0,
            limit: max_bytes,
        },
        value,
    )
    .map_err(|_| format!("{label} exceeds its serialized size limit"))
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareSelfUpdateArgs {
    /// Absolute local protected-custom package directory. URLs are not accepted.
    #[schemars(length(min = 1, max = 4096))]
    package_dir: String,
    /// Independently supplied SHA-256 of manifest.json, in lowercase hexadecimal.
    #[schemars(length(min = 64, max = 64), pattern("^[0-9a-f]{64}$"))]
    manifest_sha256: String,
    /// Frozen build batch returned by coordinate_self_update. Required while the channel is claimed.
    #[serde(skip_serializing_if = "Option::is_none")]
    batch_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SelfUpdateStatusArgs {
    /// Optional original manifest hash. Matching identifies a transaction, not success.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 64, max = 64), pattern("^[0-9a-f]{64}$"))]
    manifest_sha256: Option<String>,
}

// MCP requires an object at the schema root. Keep the tagged enum's exact
// action-specific validation in validate_arguments, behind this flat wire schema.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum UpdateChannelAction { Working, Ready, Withdraw, RequestUpdate, CancelRequest, Begin, Abort }

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CoordinateSelfUpdateArgs {
    action: UpdateChannelAction,
    /// Working/ready/withdraw: stable identifier within this saved chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    change_id: Option<String>,
    /// Working/ready: concise description of the in-progress or verified change.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 512))]
    summary: Option<String>,
    /// Working/ready/request_update/begin: absolute local source directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    source_root: Option<String>,
    /// Ready: verified commit or working-tree revision identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 256))]
    revision: Option<String>,
    /// Request_update/cancel_request/begin: stable id for this request or claim; reuse it after an uncertain reply.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    request_id: Option<String>,
    /// Request_update: optional additional changeIds to wait for before freezing the batch.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 128))]
    wait_for_change_ids: Option<Vec<String>>,
    /// Abort: exact batch being released after the build has stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    batch_id: Option<String>,
    /// Abort: reason the stopped build cannot proceed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 512))]
    reason: Option<String>,
}

/// Tool definitions a managed collaboration session never receives.
const COLLABORATOR_HIDDEN_TOOLS: [&str; 4] = [
    "session_create", "save_workspace_project",
    "get_session_sidebar_workspaces", "assign_session_sidebar_workspaces",
];

fn is_self_update_method(method: &str) -> bool {
    matches!(method, "prepare_self_update" | "get_self_update_status" | "coordinate_self_update")
}

fn requires_saved_session(method: &str) -> bool {
    method == "coordinate_self_update" || (!matches!(method, "list_chats" | "read_chat" | "search_chats" | "list_plugins" | "get_plugin_status" | "get_host_capabilities" | "get_workspace_organization" | "get_session_sidebar_workspaces") && !is_self_update_method(method))
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListPluginsArgs {}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PluginStatusArgs {
    #[schemars(pattern("^[a-z0-9][a-z0-9-]{1,63}$"))]
    id: String,
    /// Optional absolute local candidate directory; URLs are not accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    source_path: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallPluginArgs {
    /// Absolute local directory containing trusted plugin code.
    #[schemars(length(min = 1, max = 4096))]
    path: String,
    #[schemars(pattern("^[a-z0-9][a-z0-9-]{1,63}$"))]
    expected_id: String,
    #[schemars(pattern("^[0-9]+\\.[0-9]+\\.[0-9]+$"))]
    expected_version: String,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReloadPluginArgs {
    #[schemars(pattern("^[a-z0-9][a-z0-9-]{1,63}$"))]
    id: String,
    #[schemars(pattern("^[0-9]+\\.[0-9]+\\.[0-9]+$"))]
    expected_version: String,
}

fn validate_plugin_id(id: &str) -> Result<(), String> {
    if !(2..=64).contains(&id.len()) || !id.as_bytes()[0].is_ascii_lowercase() && !id.as_bytes()[0].is_ascii_digit()
        || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("Plugin id must match ^[a-z0-9][a-z0-9-]{1,63}$".into());
    }
    Ok(())
}

fn validate_plugin_version(version: &str) -> Result<(), String> {
    let parts: Vec<_> = version.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit())) {
        return Err("Plugin version must contain three dot-separated digit sequences".into());
    }
    Ok(())
}

fn validate_plugin_path(path: &str) -> Result<(), String> {
    bounded_origin(path, 4096, "plugin directory")?;
    if path.contains("://") || !Path::new(path).is_absolute() {
        return Err("Plugin directory must be an absolute local path, not a URL".into());
    }
    Ok(())
}

fn is_plugin_method(method: &str) -> bool {
    matches!(method, "list_plugins" | "get_plugin_status" | "install_plugin" | "reload_plugin")
}

async fn prepare_self_update_request(relay: &Relay, request: &RequestEvent) -> Result<Value, String> {
    // Authority comes from the live authenticated admission. Worker ownership only
    // decides how soon activation can happen (see handoff::self_update_status).
    let (owner, _) = relay.self_update_origin(&request.request_id)?;
    let args: PrepareSelfUpdateArgs = serde_json::from_value(request.arguments.clone())
        .map_err(|_| "Invalid prepare_self_update arguments")?;
    // Deliberately no begin/activate here: they drain this very admission and its
    // stable receipt. Returning server-side is not proof the client received it.
    crate::handoff::prepare_self_update(args.package_dir, args.manifest_sha256, owner, args.batch_id).await
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListChatsArgs {
    /// Optional metadata search, at most 1024 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 1024))]
    query: Option<String>,
    /// Default 50, maximum 200.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 200))]
    limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MessageIntent {
    Question,
    Request,
    Handoff,
    Information,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MessageKind { Information, Constraint, Correction }

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct SendMessageArgs {
    /// Original public request_id of your question to this target. Mutually exclusive with reply_to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9._:-]{1,64}$"))]
    update_of: Option<String>,
    /// Original public request_id of the question received from this target.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9._:-]{1,64}$"))]
    reply_to: Option<String>,
    /// Only for associated messages; defaults to information.
    #[serde(skip_serializing_if = "Option::is_none")]
    message_kind: Option<MessageKind>,
    /// Full saved session id or unique prefix of at least 8 characters, from list_chats.
    #[schemars(length(min = 8, max = 256))]
    session_id: String,
    /// Optional target engine selector. Existing target settings are preserved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    engine: Option<String>,
    /// Optional target workspace selector.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    workspace_path: Option<String>,
    /// Nonblank message text, at most 130000 Unicode characters. Associated messages also have a 128 KiB encoded budget including attribution; split oversized updates.
    #[schemars(length(min = 1, max = 130000))]
    message: String,
    /// Declares scheduling intent: "question" (short Q&A; required for collaboration-to-main questions and eligible for live steer on supported engines), "request"/"handoff" (substantive work; queued + auto-return), or "information" (no reply expected, never wakes an idle session). Never grants authorization or bypasses cost approval.
    #[serde(skip_serializing_if = "Option::is_none")]
    intent: Option<MessageIntent>,
    /// Optional discussion thread ID to continue an existing back-and-forth exchange.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128), pattern("^[A-Za-z0-9._:-]{1,128}$"))]
    thread_id: Option<String>,
    /// Optional round budget (1-24) when starting a discussion thread (default 16; host automatically expands within the 24-round safety limit).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 24))]
    max_rounds: Option<u64>,
    /// Explicitly declare whether a reply is expected (defaults to true except for intent="information").
    #[serde(skip_serializing_if = "Option::is_none")]
    expects_reply: Option<bool>,
    /// Stable idempotency key: [A-Za-z0-9._:-]{1,64}. Reuse it when checking an uncertain outcome.
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9._:-]{1,64}$"))]
    request_id: String,
    /// Seconds (0-20, default 20) to wait for the target chat's turn to settle and return its assistant reply in `text`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 20))]
    wait_seconds: Option<u64>,
}

fn forward_saved_chat_message(
    request: &RequestEvent,
    validate: impl FnOnce(&crate::leader::LeaderIdentity, &SendMessageArgs) -> Result<Option<crate::leader::ManagedParent>, String>,
    forward: impl FnOnce(&RequestEvent) -> Result<(), String>,
) -> Result<(), String> {
    let args: SendMessageArgs = serde_json::from_value(request.arguments.clone())
        .map_err(|_| "Invalid send_message arguments".to_string())?;
    let sender = crate::leader::LeaderIdentity {
        engine: request.sender.engine.clone(),
        session_id: request.sender.session_id.clone().ok_or("Missing saved sender identity")?,
        workspace_path: request.sender.workspace_path.clone(),
    };
    let mut routed = request.clone();
    routed.managed_parent = validate(&sender, &args)?;
    forward(&routed)
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    /// Original send_message idempotency key, scoped to this originating saved chat.
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9._:-]{1,64}$"))]
    request_id: String,
    /// Seconds (0-20, default 20) to wait for an in-flight turn to settle and return the target chat's assistant reply in `text`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 20))]
    wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReadMessagesArgs {
    /// New stable ID per batch (including after an empty result); reuse only for an uncertain retry of that same read.
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9._:-]{1,64}$"))]
    request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 8))]
    limit: Option<u32>,
    /// Omit to retrieve unread associated messages; specify IDs for explicit review.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 8))]
    message_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MessageOutcome { Handled, Deferred }

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AcknowledgeMessageArgs {
    #[schemars(pattern("^cross:[0-9a-f]{64}$"))]
    message_id: String,
    /// Optional for non-correction messages (resolved from this run's active claim); required when reconciling uncertain corrections.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64), pattern("^[A-Za-z0-9._:-]{1,64}$"))]
    read_request_id: Option<String>,
    outcome: MessageOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 65536))]
    response: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 8000))]
    impact_review: Option<String>,
}

fn validate_message_id(id: &str) -> Result<(), String> {
    if id.len() != 70 || !id.starts_with("cross:")
        || !id.as_bytes()[6..].iter().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b)) {
        return Err("message_id must be cross: followed by 64 lowercase hex characters".into());
    }
    Ok(())
}

fn validate_request_id(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
    {
        Err("request_id must match [A-Za-z0-9._:-]{1,64}".into())
    } else {
        Ok(())
    }
}

fn validate_arguments(method: &str, arguments: Value) -> Result<Value, String> {
    if workspace_tools::is_method(method) {
        return workspace_tools::validate_arguments(method, arguments);
    }
    if crate::leader::is_method(method) {
        return crate::leader::validate_arguments(method, arguments);
    }
    match method {
        "get_host_capabilities" if arguments == serde_json::json!({}) => Ok(arguments),
        "session_create" => {
            let args: crate::session_spawn::SessionCreateArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid session_create arguments")?;
            args.validate()?;
            serde_json::to_value(args).map_err(|e| e.to_string())
        }
        "get_workspace_organization" | "get_session_sidebar_workspaces" => {
            let args: crate::workspace_projects::management::ReadArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid get_workspace_organization arguments")?;
            serde_json::to_value(args).map_err(|e| e.to_string())
        }
        "save_workspace_project" => {
            let args: crate::workspace_projects::management::SaveArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid save_workspace_project arguments")?;
            args.validate()?;
            serde_json::to_value(args).map_err(|e| e.to_string())
        }
        "assign_session_sidebar_workspaces" => {
            let args: crate::session_sidebar::AssignArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid assign_session_sidebar_workspaces arguments")?;
            args.validate()?;
            serde_json::to_value(args).map_err(|e| e.to_string())
        }
        "list_plugins" => {
            let args: ListPluginsArgs = serde_json::from_value(arguments).map_err(|_| "Invalid list_plugins arguments")?;
            serde_json::to_value(args).map_err(|_| "Encode list_plugins arguments failed".into())
        }
        "get_plugin_status" => {
            let args: PluginStatusArgs = serde_json::from_value(arguments).map_err(|_| "Invalid get_plugin_status arguments")?;
            validate_plugin_id(&args.id)?;
            if let Some(path) = &args.source_path { validate_plugin_path(path)?; }
            serde_json::to_value(args).map_err(|_| "Encode get_plugin_status arguments failed".into())
        }
        "install_plugin" => {
            let args: InstallPluginArgs = serde_json::from_value(arguments).map_err(|_| "Invalid install_plugin arguments")?;
            validate_plugin_path(&args.path)?;
            validate_plugin_id(&args.expected_id)?;
            validate_plugin_version(&args.expected_version)?;
            serde_json::to_value(args).map_err(|_| "Encode install_plugin arguments failed".into())
        }
        "reload_plugin" => {
            let args: ReloadPluginArgs = serde_json::from_value(arguments).map_err(|_| "Invalid reload_plugin arguments")?;
            validate_plugin_id(&args.id)?;
            validate_plugin_version(&args.expected_version)?;
            serde_json::to_value(args).map_err(|_| "Encode reload_plugin arguments failed".into())
        }
        "prepare_self_update" => {
            let args: PrepareSelfUpdateArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid prepare_self_update arguments")?;
            crate::handoff::validate_update_package(&args.package_dir, &args.manifest_sha256)?;
            if args.batch_id.as_ref().is_some_and(|id| uuid::Uuid::parse_str(id).is_err()) {
                return Err("Invalid update batchId".into());
            }
            serde_json::to_value(args).map_err(|_| "Encode prepare_self_update arguments failed".into())
        }
        "get_self_update_status" => {
            let args: SelfUpdateStatusArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid get_self_update_status arguments")?;
            if let Some(hash) = &args.manifest_sha256 { crate::handoff::validate_update_hash(hash)?; }
            serde_json::to_value(args).map_err(|_| "Encode get_self_update_status arguments failed".into())
        }
        "coordinate_self_update" => {
            let args: crate::live_update::channel::Request = serde_json::from_value(arguments)
                .map_err(|_| "Invalid coordinate_self_update arguments")?;
            crate::live_update::channel::validate_request(&args)?;
            serde_json::to_value(args).map_err(|_| "Encode coordinate_self_update arguments failed".into())
        }
        "list_chats" => {
            let mut args: ListChatsArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid list_chats arguments".to_string())?;
            if args
                .query
                .as_ref()
                .is_some_and(|query| query.chars().count() > 1024)
            {
                return Err("list_chats query exceeds 1024 characters".into());
            }
            let limit = args.limit.unwrap_or(50);
            if limit == 0 || limit > 200 {
                return Err("list_chats limit must be between 1 and 200".into());
            }
            args.limit = Some(limit);
            serde_json::to_value(args).map_err(|_| "Encode list_chats arguments failed".into())
        }
        "read_chat" => chat_read::validate_read_chat(arguments),
        "search_chats" => chat_read::validate_search_chats(arguments),
        "send_message" => {
            let mut args: SendMessageArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid send_message arguments".to_string())?;
            if args.update_of.is_some() && args.reply_to.is_some() {
                return Err("update_of and reply_to are mutually exclusive".into());
            }
            if args.message_kind.is_some() && args.update_of.is_none() && args.reply_to.is_none() {
                return Err("message_kind requires update_of or reply_to".into());
            }
            for id in [&args.update_of, &args.reply_to].into_iter().flatten() { validate_request_id(id)?; }
            if args.update_of.is_some() || args.reply_to.is_some() {
                args.message_kind.get_or_insert(MessageKind::Information);
            }
            bounded_origin(&args.session_id, 256, "target session id")?;
            if args.session_id.chars().count() < 8 {
                return Err("Target session id prefix must contain at least 8 characters".into());
            }
            if let Some(engine) = &args.engine {
                bounded_origin(engine, 64, "target engine")?;
            }
            if let Some(workspace) = &args.workspace_path {
                bounded_origin(workspace, 4096, "target workspace path")?;
            }
            if args.message.trim().is_empty() || args.message.chars().count() > MAX_MESSAGE_CHARS {
                return Err("message must be nonblank and at most 130000 characters".into());
            }
            if args.wait_seconds.is_some_and(|seconds| seconds > 20) {
                return Err("send_message wait_seconds must be at most 20".into());
            }
            if let Some(tid) = &args.thread_id {
                if tid.is_empty()
                    || tid.len() > 128
                    || !tid
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
                {
                    return Err("Invalid thread_id".into());
                }
            }
            if let Some(rounds) = args.max_rounds {
                if rounds == 0 || rounds > 24 {
                    return Err("send_message max_rounds must be between 1 and 24".into());
                }
            }
            if args.intent == Some(MessageIntent::Information) && args.expects_reply == Some(true) {
                return Err("intent=\"information\" cannot set expects_reply=true".into());
            }
            validate_request_id(&args.request_id)?;
            serde_json::to_value(args).map_err(|_| "Encode send_message arguments failed".into())
        }
        "get_inbox_status" => {
            if arguments != serde_json::json!({}) { return Err("get_inbox_status accepts only an empty object".into()); }
            Ok(arguments)
        }
        "read_messages" => {
            let mut args: ReadMessagesArgs = serde_json::from_value(arguments).map_err(|_| "Invalid read_messages arguments")?;
            validate_request_id(&args.request_id)?;
            let limit = args.limit.unwrap_or(4);
            if limit == 0 { return Err("read_messages limit must be at least 1".into()); }
            args.limit = Some(limit.min(8));
            if let Some(ids) = &args.message_ids {
                if ids.is_empty() || ids.len() > 8 { return Err("message_ids must contain 1..8 IDs".into()); }
                let mut seen = std::collections::HashSet::new();
                for id in ids { validate_message_id(id)?; if !seen.insert(id) { return Err("Duplicate message_id".into()); } }
            }
            serde_json::to_value(args).map_err(|_| "Encode read_messages arguments failed".into())
        }
        "acknowledge_message" => {
            let args: AcknowledgeMessageArgs = serde_json::from_value(arguments).map_err(|_| "Invalid acknowledge_message arguments")?;
            validate_message_id(&args.message_id)?;
            if let Some(read_id) = &args.read_request_id {
                validate_request_id(read_id)?;
            }
            if args.response.as_ref().is_some_and(|text| text.chars().count() > 65536) { return Err("response exceeds 65536 characters".into()); }
            if args.impact_review.as_ref().is_some_and(|text| text.trim().is_empty() || text.chars().count() > 8000) { return Err("impact_review must be nonblank and at most 8000 characters".into()); }
            serde_json::to_value(args).map_err(|_| "Encode acknowledge_message arguments failed".into())
        }
        "get_message_status" => {
            let args: StatusArgs = serde_json::from_value(arguments)
                .map_err(|_| "Invalid get_message_status arguments".to_string())?;
            if args.wait_seconds.is_some_and(|seconds| seconds > 20) {
                return Err("get_message_status wait_seconds must be at most 20".into());
            }
            validate_request_id(&args.request_id)?;
            serde_json::to_value(args)
                .map_err(|_| "Encode get_message_status arguments failed".into())
        }
        _ => Err("Unsupported host chat method".into()),
    }
}

#[derive(Clone)]
struct RelayClient {
    client: reqwest::Client,
    url: reqwest::Url,
    token: String,
    config_file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DynamicRelayEndpoint {
    url: String,
    token: String,
}

enum AttemptFailure { Retry(String), Final(String) }

fn is_empty_inbox_summary(summary: &Value) -> bool {
    let Some(obj) = summary.as_object() else {
        return false;
    };
    let has_standard_keys = obj.contains_key("pending")
        && obj.contains_key("held")
        && obj.contains_key("needsReconciliation");
    if !has_standard_keys {
        return false;
    }
    obj.get("pending").and_then(Value::as_u64) == Some(0)
        && obj.get("held").and_then(Value::as_u64) == Some(0)
        && obj.get("needsReconciliation").and_then(Value::as_u64) == Some(0)
        && obj
            .get("waitingOnCaller")
            .and_then(Value::as_array)
            .is_none_or(|items| items.is_empty())
        && obj.get("nextAction").is_none()
}

fn supports_inbox_piggyback(method: &str) -> bool {
    matches!(
        method,
        "task_wait"
            | "task_list"
            | "task_spawn"
            | "task_send"
            | "task_renew"
            | "task_stop"
            | "task_answer_question"
            | "list_chats"
            | "read_chat"
            | "search_chats"
    )
}

impl RelayClient {
    async fn call_with_inbox(&self, method: &str, arguments: Value) -> Result<Value, String> {
        let mut result = self.call(method, arguments).await?;
        if supports_inbox_piggyback(method)
            && result.is_object()
            && !result.as_object().is_some_and(|o| o.contains_key("inbox"))
        {
            // Reuse this client's authenticated capability, never a child/target
            // selector from the task result. Metadata reads do not claim messages.
            let limit = if method == "task_wait" {
                Duration::from_millis(900)
            } else {
                Duration::from_millis(300)
            };
            if let Ok(Ok(summary)) = tokio::time::timeout(
                limit,
                self.call("get_inbox_status", serde_json::json!({})),
            )
            .await
            {
                if !is_empty_inbox_summary(&summary) {
                    let mut combined = result.clone();
                    combined["inbox"] = summary;
                    if bounded_json(&combined, MAX_RESPONSE_BYTES, "Host chat response").is_ok() {
                        result = combined;
                    }
                }
            }
        }
        Ok(result)
    }

    fn parse_endpoint(url: &str, token: String) -> Result<(reqwest::Url, String), String> {
        let parsed =
            reqwest::Url::parse(url).map_err(|_| "Invalid host chat relay URL".to_string())?;
        if parsed.scheme() != "http"
            || parsed.host_str() != Some("127.0.0.1")
            || parsed.port().map_or(true, |port| port == 0)
            || parsed.path() != ROUTE
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || parsed.as_str() != url
        {
            return Err("Host chat relay URL must be a canonical private 127.0.0.1 route".into());
        }
        if token.len() != 36 || uuid::Uuid::parse_str(&token).is_err() {
            return Err("Invalid host chat relay token".into());
        }
        Ok((parsed, token))
    }

    fn build_http_client() -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(35))
            .build()
            .map_err(|_| "Create private host chat relay client failed".to_string())
    }

    fn new(url: &str, token: String) -> Result<Self, String> {
        let (parsed, token) = Self::parse_endpoint(url, token)?;
        Ok(Self {
            client: Self::build_http_client()?,
            url: parsed,
            token,
            config_file: None,
        })
    }

    fn from_config_file(path: PathBuf) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Host chat config file must be an absolute path".into());
        }
        let placeholder = reqwest::Url::parse(&format!("http://127.0.0.1:1{ROUTE}"))
            .map_err(|_| "Invalid host chat relay URL".to_string())?;
        let client = Self {
            client: Self::build_http_client()?,
            url: placeholder,
            token: String::new(),
            config_file: Some(path),
        };
        let _ = client.resolve_endpoint()?;
        Ok(client)
    }

    fn resolve_endpoint(&self) -> Result<(reqwest::Url, String), String> {
        let Some(path) = &self.config_file else {
            return Ok((self.url.clone(), self.token.clone()));
        };
        let meta = std::fs::symlink_metadata(path)
            .map_err(|_| "Host chat capability is not active for this run".to_string())?;
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() == 0 || meta.len() > 4096 {
            return Err("Host chat capability is not active for this run".into());
        }
        let bytes = std::fs::read(path)
            .map_err(|_| "Host chat capability is not active for this run".to_string())?;
        let endpoint: DynamicRelayEndpoint = serde_json::from_slice(&bytes)
            .map_err(|_| "Host chat capability is not active for this run".to_string())?;
        Self::parse_endpoint(&endpoint.url, endpoint.token)
    }

    fn request_timeout_for(method: &str, arguments: &Value) -> Duration {
        if method == "task_wait" {
            let wait_secs = arguments
                .get("timeout_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(20);
            Duration::from_secs(wait_secs.saturating_add(15).max(35))
        } else {
            Duration::from_secs(35)
        }
    }

    async fn call(&self, method: &str, arguments: Value) -> Result<Value, String> {
        let arguments = validate_arguments(method, arguments)?;
        let request_timeout = Self::request_timeout_for(method, &arguments);
        // One transport ID for the entire call, including every reconnect. The
        // model's business request_id remains unchanged inside arguments too.
        let request_id = uuid::Uuid::new_v4().to_string();
        let body =
            serde_json::to_vec(&serde_json::json!({ "request_id":request_id, "method": method, "arguments": arguments }))
                .map_err(|_| "Encode host chat request failed".to_string())?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err("Host chat request exceeds its serialized size limit".into());
        }
        // Covers the supervisor's maximum candidate deadline plus restoring
        // the previous host. The same transport/business IDs remain fixed;
        // a temporary update outage must not turn into a second send.
        let deadline = Instant::now() + Duration::from_secs(240);
        loop {
            match self.call_once(&body, request_timeout).await {
                Ok(value) => return Ok(value),
                Err(AttemptFailure::Final(error)) => return Err(error),
                Err(AttemptFailure::Retry(error)) => {
                    if Instant::now() >= deadline { return Err(error); }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }

    async fn call_once(&self, body: &[u8], request_timeout: Duration) -> Result<Value, AttemptFailure> {
        let unknown = || {
            Failure::unknown(
                StatusCode::BAD_GATEWAY,
                "the private relay transport failed",
            )
            .message
        };
        let (url, token) = self.resolve_endpoint().map_err(AttemptFailure::Final)?;
        // reqwest's implicit retries remain disabled. The caller controls the
        // bounded retry policy and reuses these exact bytes and request ID.
        let mut response = self
            .client
            .post(url)
            .bearer_auth(&token)
            .header(header::CONTENT_TYPE, "application/json")
            .timeout(request_timeout)
            .body(body.to_vec())
            .send()
            .await
            .map_err(|_| AttemptFailure::Retry(unknown()))?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64 + 1024)
        {
            return Err(AttemptFailure::Final(unknown()));
        }
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| AttemptFailure::Retry(unknown()))? {
            if chunk.len() > (MAX_RESPONSE_BYTES + 1024).saturating_sub(bytes.len()) {
                return Err(AttemptFailure::Final(unknown()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| AttemptFailure::Final(unknown()))?;
        match (reply.result, reply.error) {
            (Some(result), None) if status.is_success() => {
                bounded_json(&result, MAX_RESPONSE_BYTES, "Host chat response").map_err(AttemptFailure::Final)?;
                Ok(result)
            }
            (None, Some(error)) if !error.is_empty() && error.len() <= MAX_ERROR_BYTES => {
                if matches!(status, StatusCode::SERVICE_UNAVAILABLE | StatusCode::CONFLICT)
                    && error.contains("no request was dispatched") {
                    Err(AttemptFailure::Retry(error))
                } else { Err(AttemptFailure::Final(error)) }
            }
            _ => Err(AttemptFailure::Final(unknown())),
        }
    }
}

mod mcp {
    use super::*;
    use rmcp::handler::server::wrapper::Parameters;
    use rmcp::model::{
        CallToolResult, ContentBlock, ErrorData as McpError, Implementation, ServerCapabilities,
        ServerConfig,
    };
    use rmcp::{tool, tool_handler, tool_router, ServerHandler, ServiceExt};

    #[derive(Clone)]
    pub(super) struct HostChatServer {
        pub(super) relay: RelayClient,
        pub(super) task_tools: bool,
        pub(super) self_update: bool,
        pub(super) self_update_only: bool,
        #[cfg(test)]
        pub(super) task_capabilities: Option<crate::leader::model_policy::TaskSpawnCapabilities>,
        router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    }

    impl HostChatServer {
        #[allow(clippy::too_many_arguments)]
        pub(super) fn new(
            relay: RelayClient,
            task_tools: bool,
            self_update: bool,
            plugin_management: bool,
            workspace_organization: bool,
            session_sidebar_organization: bool,
            self_update_only: bool,
            task_capabilities: Option<crate::leader::model_policy::TaskSpawnCapabilities>,
        ) -> Self {
            let router = Self::build_visible_tools(
                task_tools,
                self_update,
                plugin_management,
                workspace_organization,
                session_sidebar_organization,
                self_update_only,
                task_capabilities.as_ref(),
            );
            Self {
                relay,
                task_tools,
                self_update,
                self_update_only,
                #[cfg(test)]
                task_capabilities,
                router,
            }
        }

        fn build_visible_tools(
            task_tools: bool,
            self_update: bool,
            plugin_management: bool,
            workspace_organization: bool,
            session_sidebar_organization: bool,
            self_update_only: bool,
            task_capabilities: Option<&crate::leader::model_policy::TaskSpawnCapabilities>,
        ) -> rmcp::handler::server::router::tool::ToolRouter<Self> {
            let mut router = Self::tool_router();
            for name in ["workspace_read", "workspace_write", "workspace_dispatch", "workspace_execute"] {
                router.remove_route(name);
            }
            if self_update_only {
                for tool in router.list_all() {
                    if !is_self_update_method(&tool.name) { router.remove_route(&tool.name); }
                }
            }
            if !workspace_organization {
                for name in ["get_workspace_organization", "save_workspace_project"] {
                    router.remove_route(name);
                }
            }
            if !session_sidebar_organization {
                for name in ["get_session_sidebar_workspaces", "assign_session_sidebar_workspaces"] {
                    router.remove_route(name);
                }
            }
            if !plugin_management {
                for name in ["list_plugins", "get_plugin_status", "install_plugin", "reload_plugin"] {
                    router.remove_route(name);
                }
            }
            if !self_update {
                for name in ["coordinate_self_update", "prepare_self_update", "get_self_update_status"] {
                    router.remove_route(name);
                }
            }
            if !task_tools {
                for name in ["task_spawn", "task_list", "task_wait", "task_send", "task_renew", "task_stop", "task_answer_question"] {
                    router.remove_route(name);
                }
            } else if let Some(caps) = task_capabilities {
                if let Some(route) = router.map.get_mut("task_spawn") {
                    let hint = crate::leader::model_policy::format_task_spawn_capabilities_hint(caps);
                    if !hint.is_empty() {
                        let base = route.attr.description.as_deref().unwrap_or_default();
                        route.attr.description = Some(std::borrow::Cow::Owned(format!("{base} {hint}")));
                    }
                }
            }
            router
        }

        #[cfg(test)]
        pub(super) fn visible_tools(&self) -> &rmcp::handler::server::router::tool::ToolRouter<Self> {
            &self.router
        }

        fn with_workspace_capabilities(mut self, enabled: bool, restricted: bool) -> Self {
            if enabled && !self.self_update_only {
                let mut all = Self::tool_router();
                for name in ["workspace_read", "workspace_write", "workspace_dispatch", "workspace_execute"] {
                    if let Some(route) = all.map.remove(name) { self.router.map.insert(name.into(), route); }
                }
            }
            if restricted {
                for tool in self.router.list_all() {
                    if !workspace_tools::role_method_allowed(&tool.name) { self.router.remove_route(&tool.name); }
                }
            }
            self
        }

        /// Managed collaboration sessions cannot create independent chats
        /// (`SPAWN_CALLER_NOT_ROOT`) and do not organize the user's projects or
        /// sidebar, so those definitions stay out of their context.
        fn with_collaborator_scope(mut self, managed_child: bool) -> Self {
            if managed_child {
                for name in COLLABORATOR_HIDDEN_TOOLS { self.router.remove_route(name); }
            }
            self
        }

        async fn result(&self, method: &str, arguments: Value) -> Result<CallToolResult, McpError> {
            match self.relay.call_with_inbox(method, arguments).await {
                Ok(value) if method == "workspace_read" && value["kind"] == "image" => {
                    let data = value["data"].as_str().ok_or_else(|| McpError::internal_error("Missing workspace image", None))?;
                    let mime = value["mimeType"].as_str().ok_or_else(|| McpError::internal_error("Missing workspace image type", None))?;
                    let mut metadata = value.clone();
                    metadata.as_object_mut().map(|object| object.remove("data"));
                    Ok(CallToolResult::success(vec![ContentBlock::text(metadata.to_string()), ContentBlock::image(data, mime)]))
                }
                Ok(value) if method == "assign_session_sidebar_workspaces" && value.get("assignmentFailure").is_some() => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(value["assignmentFailure"].to_string())]))
                }
                Ok(value) => Ok(CallToolResult::success(vec![ContentBlock::text(
                    serde_json::to_string(&value).map_err(|_| {
                        McpError::internal_error("Encode host chat response failed", None)
                    })?,
                )])),
                Err(error) if workspace_tools::is_method(method) && error.contains("outcome is unknown") => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(serde_json::json!({
                        "outcomeUnknown": true,
                        "method": method,
                        "error": "The workspace operation has an unknown outcome. Inspect the original target with workspace_read or review its existing dispatch card/execution status in the GUI. Do not automatically repeat workspace_write, workspace_execute or workspace_dispatch; transport retries retain the original operation key.",
                    }).to_string())]))
                }
                Err(error) if is_self_update_method(method) && error.contains("outcome is unknown") => {
                    // Generic chat transport recovery mentions send_message's
                    // request_id. Self-update reconciliation instead uses the
                    // independently supplied release hash, without a new action.
                    Ok(CallToolResult::error(vec![ContentBlock::text(serde_json::json!({
                        "outcomeUnknown": true,
                        "error": "The self-update call has an unknown outcome. Query get_self_update_status and reconcile the existing batch/requestId or original manifestSha256. Do not start another build or release. Only Committed with the matching active release means success.",
                    }).to_string())]))
                }
                Err(error) if is_plugin_method(method) && error.contains("outcome is unknown") => {
                    Ok(CallToolResult::error(vec![ContentBlock::text(serde_json::json!({
                        "outcomeUnknown": true,
                        "error": "The plugin call has an unknown outcome. Query get_plugin_status with the original plugin id and sourcePath when installing, and compare the original expected id/version with both disk and runtime status. Do not blindly repeat install_plugin or reload_plugin.",
                    }).to_string())]))
                }
                Err(error) if method == "save_workspace_project" && error.contains("outcome is unknown") => {
                    Ok(CallToolResult::error(vec![ContentBlock::text("Project save outcome is unknown. Read get_workspace_organization first and reconcile the current project. Do not blindly repeat creation. Reuse the original requestId only for the exact same operation.")]))
                }
                Err(error) if method == "assign_session_sidebar_workspaces" && error.contains("outcome is unknown") => {
                    Ok(CallToolResult::error(vec![ContentBlock::text("Sidebar assignment outcome is unknown. Read get_session_sidebar_workspaces and reconcile current assignments. Reuse the original requestId only with the exact same operation; never infer that execution directories or task ownership moved.")]))
                }
                Err(error) if method == "session_create" && error.contains("outcome is unknown") => {
                    Ok(CallToolResult::error(vec![ContentBlock::text("session_create outcome is unknown. Call session_create again with the same request_id and identical arguments to read its status; it never creates a second chat for that id. Do not retry with a new request_id.")]))
                }
                Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(error)])),
            }
        }
    }

    #[tool_router(vis = "pub(super)")]
    impl HostChatServer {
        #[tool(description = "Read bounded local text lines or a budgeted image preview for this authenticated main/collaboration session. Path ownership, nested workspace exclusions and cumulative read limits are enforced by the host. Offset starts at 1. Identity and role are host-owned.")]
        async fn workspace_read(&self, Parameters(args): Parameters<workspace_tools::ReadArgs>) -> Result<CallToolResult, McpError> {
            self.result("workspace_read", serde_json::to_value(args).map_err(|_| McpError::invalid_params("Invalid workspace_read arguments", None))?).await
        }

        #[tool(description = "Write bounded UTF-8 content to an explicit local path within this session's role and native permission. Main sessions edit their own documents, excluding nested workspaces. A denied write may return a visible collaboration handoff card; it never silently executes elsewhere.")]
        async fn workspace_write(&self, Parameters(args): Parameters<workspace_tools::WriteArgs>) -> Result<CallToolResult, McpError> {
            self.result("workspace_write", serde_json::to_value(args).map_err(|_| McpError::invalid_params("Invalid workspace_write arguments", None))?).await
        }

        #[tool(description = "Propose a visible collaboration handoff for an explicit target path, goal, acceptance criteria and optional production action. The host resolves registered workspace ownership deterministically; this does not execute a command, change cwd, or automatically start a model.")]
        async fn workspace_dispatch(&self, Parameters(args): Parameters<workspace_tools::DispatchArgs>) -> Result<CallToolResult, McpError> {
            self.result("workspace_dispatch", serde_json::to_value(args).map_err(|_| McpError::invalid_params("Invalid workspace_dispatch arguments", None))?).await
        }

        #[tool(description = "Request a bounded production action with an explicit path, executable and argument array. A main session receives a visible collaboration handoff card and never executes the action. A collaboration session may execute only with native authorization inside the host's OS isolation boundary; run stop, expiry or lost authority terminates the action.")]
        async fn workspace_execute(&self, Parameters(args): Parameters<workspace_tools::ExecuteArgs>) -> Result<CallToolResult, McpError> {
            self.result("workspace_execute", serde_json::to_value(args).map_err(|_| McpError::invalid_params("Invalid workspace_execute arguments", None))?).await
        }
        #[tool(description = "Read saved chats' (including collaboration sessions') execution workspacePath and sidebarWorkspacePath (metadata only). Read before assign_session_sidebar_workspaces.")]
        async fn get_session_sidebar_workspaces(&self, Parameters(args): Parameters<crate::workspace_projects::management::ReadArgs>) -> Result<CallToolResult, McpError> {
            self.result("get_session_sidebar_workspaces", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode sidebar read arguments failed", None))?).await
        }

        #[tool(description = "Atomically assign 1-100 saved chats (including collaboration sessions) to registered local sidebar workspaces (sidebar grouping only; cwd, history and ownership stay unchanged). Read get_session_sidebar_workspaces and get_workspace_organization first; pass exact expectedWorkspacePath/expectedSidebarWorkspacePath and a stable requestId.")]
        async fn assign_session_sidebar_workspaces(&self, Parameters(args): Parameters<crate::session_sidebar::AssignArgs>) -> Result<CallToolResult, McpError> {
            self.result("assign_session_sidebar_workspaces", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode sidebar assignment arguments failed", None))?).await
        }

        #[tool(description = "Read registered workspaces, groups/aliases, and projects with expectedCurrent fingerprints (metadata only; plugin-owned projects are read-only).")]
        async fn get_workspace_organization(&self, Parameters(args): Parameters<crate::workspace_projects::management::ReadArgs>) -> Result<CallToolResult, McpError> {
            self.result("get_workspace_organization", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode organization arguments failed", None))?).await
        }

        #[tool(description = "Create or edit a user-owned workspace project when requested. Read get_workspace_organization first; members is a full replacement list and defaultPath must be in members. Pass id and expectedCurrent for edits, and reuse a stable requestId only for the identical operation.")]
        async fn save_workspace_project(&self, Parameters(args): Parameters<crate::workspace_projects::management::SaveArgs>) -> Result<CallToolResult, McpError> {
            self.result("save_workspace_project", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode project arguments failed", None))?).await
        }

        #[tool(description = "Read installed CC GUI plugins and their disk/runtime state (read-only).")]
        async fn list_plugins(&self, Parameters(args): Parameters<ListPluginsArgs>) -> Result<CallToolResult, McpError> {
            self.result("list_plugins", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode plugin arguments failed", None))?).await
        }

        #[tool(description = "Read one CC GUI plugin's disk and runtime status, optionally inspecting a local sourcePath. Query this after uncertain install/reload before retrying.")]
        async fn get_plugin_status(&self, Parameters(args): Parameters<PluginStatusArgs>) -> Result<CallToolResult, McpError> {
            self.result("get_plugin_status", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode plugin arguments failed", None))?).await
        }

        #[tool(description = "Install a trusted local CC GUI plugin directory (expectedId and expectedVersion must match). Inspect both disk commit and runtime activation; on unknown outcome check get_plugin_status first.")]
        async fn install_plugin(&self, Parameters(args): Parameters<InstallPluginArgs>) -> Result<CallToolResult, McpError> {
            self.result("install_plugin", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode plugin arguments failed", None))?).await
        }

        #[tool(description = "Reload an installed CC GUI plugin after matching expectedVersion. Preserves enabled state; on unknown outcome check get_plugin_status first.")]
        async fn reload_plugin(&self, Parameters(args): Parameters<ReloadPluginArgs>) -> Result<CallToolResult, McpError> {
            self.result("reload_plugin", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode plugin arguments failed", None))?).await
        }

        #[tool(description = "Coordinate CC GUI self-updates: declare working/ready changes or call request_update when asked to update. After request_update, report the bounded batch and end your turn immediately—never poll or sleep. Follow ccgui-self-update skill.")]
        async fn coordinate_self_update(&self, Parameters(args): Parameters<CoordinateSelfUpdateArgs>) -> Result<CallToolResult, McpError> {
            self.result("coordinate_self_update", serde_json::to_value(args)
                .map_err(|_| McpError::internal_error("Encode update channel arguments failed", None))?).await
        }

        #[tool(description = "Stage a verified local CC GUI self-update package (packageDir, manifestSha256, optional batchId). Accepted means staged; if activationWaitsForOrigin is true, end your turn. Never kill the GUI.")]
        async fn prepare_self_update(&self, Parameters(args): Parameters<PrepareSelfUpdateArgs>) -> Result<CallToolResult, McpError> {
            self.result("prepare_self_update", serde_json::to_value(args)
                .map_err(|_| McpError::internal_error("Encode self-update arguments failed", None))?).await
        }

        #[tool(description = "Read shared self-update channel status, active release and blockers (read-only; call once on demand, never poll). Only Committed plus matching active release proves success.")]
        async fn get_self_update_status(&self, Parameters(args): Parameters<SelfUpdateStatusArgs>) -> Result<CallToolResult, McpError> {
            self.result("get_self_update_status", serde_json::to_value(args)
                .map_err(|_| McpError::internal_error("Encode self-update status arguments failed", None))?).await
        }

        #[tool(description = "List saved CC GUI chats by metadata (session_id, engine, workspace_path, title, chat_link, status, cache_warmth). When referencing a listed chat to the user, link its title as [<title>](chat_link) (ccgui://chat/<engine>/<session_id>) so clicking jumps directly to that conversation. Use before resolving a target session_id or >=8-char prefix. Default limit 50, max 200.")]
        async fn list_chats(
            &self,
            Parameters(args): Parameters<ListChatsArgs>,
        ) -> Result<CallToolResult, McpError> {
            self.result(
                "list_chats",
                serde_json::to_value(args)
                    .map_err(|_| McpError::internal_error("Encode list arguments failed", None))?,
            )
            .await
        }

        #[tool(description = "Read messages from a local saved CC GUI chat without waking its model (zero target tokens). Returns session metadata including chatLink (ccgui://chat/<engine>/<session_id>) for clickable title links. Pass session_id (or >=8-char unique prefix), optional engine/workspace_path, limit (1-50, default 20), before_seq cursor, include_tool_calls (default false), and max_chars (1000-32000, default 16000). Excludes archived sessions.")]
        async fn read_chat(
            &self,
            Parameters(args): Parameters<chat_read::ReadChatArgs>,
        ) -> Result<CallToolResult, McpError> {
            self.result(
                "read_chat",
                serde_json::to_value(args)
                    .map_err(|_| McpError::internal_error("Encode read_chat arguments failed", None))?,
            )
            .await
        }

        #[tool(description = "Full-text search across local unarchived saved CC GUI chats (trigram FTS5 / LIKE fallback, zero target tokens). Each hit includes chatLink (ccgui://chat/<engine>/<session_id>); link referenced chat titles as [<title>](chatLink) so clicking jumps directly to that conversation. Filter optionally by engine or workspace_path; inspect pendingIndexCount for very recent chats.")]
        async fn search_chats(
            &self,
            Parameters(args): Parameters<chat_read::SearchChatsArgs>,
        ) -> Result<CallToolResult, McpError> {
            self.result(
                "search_chats",
                serde_json::to_value(args)
                    .map_err(|_| McpError::internal_error("Encode search_chats arguments failed", None))?,
            )
            .await
        }

        #[tool(description = "Send a message to an authorized saved CC GUI chat (resolve id via list_chats) and wait up to wait_seconds (0-20, default 20) for its reply in text. Peer messages (omitted intent, question, or request) proactively interject and coordinate automatically across turns (Codex live turn/steer, Claude live waiting or non-destructive Esc yield + auto-resume, AGY safe yield + auto-resume when no background tasks are active); set intent=\"handoff\" for large replacement work or intent=\"information\" for FYI. While still queued/received/executing, check `next`: if `end_turn_for_wakeup` is returned and you have no other local work, end your turn—the host durably delivers the reply back automatically (or call get_message_status(request_id) within the same turn). Multi-round discussions default to 16 rounds and expand automatically up to the 24-round safety ceiling. On awaiting_cost_approval, ask the human to approve/cancel and stop polling; never bypass or resend with a new id. Reply to incoming [Message from CC GUI ...] prompts in normal assistant output. Use update_of/reply_to (original public request_id) + message_kind (information|constraint|correction) only for associated mid-turn exchanges; set intent=\"question\" for actual questions needing a reply.")]
        async fn send_message(
            &self,
            Parameters(mut args): Parameters<SendMessageArgs>,
        ) -> Result<CallToolResult, McpError> {
            args.wait_seconds.get_or_insert(20);
            self.result(
                "send_message",
                serde_json::to_value(args)
                    .map_err(|_| McpError::internal_error("Encode send arguments failed", None))?,
            )
            .await
        }

        #[tool(description = "Retrieve associated inbox messages for this chat. Call ONLY when inbox metadata reports pending/needsReconciliation items (or with explicit message_ids to reconcile); do NOT call speculatively when no inbox notice is present. Use a new stable request_id per batch (limit 1-8, default 4).")]
        async fn read_messages(&self, Parameters(args): Parameters<ReadMessagesArgs>) -> Result<CallToolResult, McpError> {
            self.result("read_messages", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode read arguments failed", None))?).await
        }

        #[tool(description = "Acknowledge an associated or mid-turn managed message (outcome: handled|deferred). Required for constraint (confirm adoption), correction (handled requires nonblank impact_review), and live-injected managed questions (response carries the final answer); optional for plain information. read_request_id may be omitted except when reconciling an uncertain correction.")]
        async fn acknowledge_message(&self, Parameters(args): Parameters<AcknowledgeMessageArgs>) -> Result<CallToolResult, McpError> {
            self.result("acknowledge_message", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode acknowledgement arguments failed", None))?).await
        }

        #[tool(description = "Wait up to wait_seconds (0-20, default 20) and inspect the receipt of a send_message request_id (reply arrives in receipt.text when completed). If still queued/received/executing with next=\"end_turn_for_wakeup\" and you have no local work, end your turn instead of polling in a loop—the host durably returns the reply. Check this before retrying after uncertainty; never auto-replay.")]
        async fn get_message_status(
            &self,
            Parameters(mut args): Parameters<StatusArgs>,
        ) -> Result<CallToolResult, McpError> {
            args.wait_seconds.get_or_insert(20);
            self.result(
                "get_message_status",
                serde_json::to_value(args).map_err(|_| {
                    McpError::internal_error("Encode status arguments failed", None)
                })?,
            )
            .await
        }

        #[tool(description = "Start a supervised local collaboration session (claude|codex|agy|cursor) for authorized work. All four engines may dispatch across projects to a registered available local workspace without a source-to-target grant; Project membership and member roles do not restrict dispatch. Collaboration sessions in the same workspace share files and receive only task text plus optional <=8 local images. Execution permission is checked separately from the main session's own permission. Omit model/effort for defaults; Codex accepts service_tier (default|priority|ultrafast, subject to native support). Completed collaboration sessions retain their conversation and bounded structured results. Use a stable request_id.")]
        async fn task_spawn(&self, Parameters(args): Parameters<crate::leader::SpawnArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_spawn", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task spawn arguments failed", None))?).await
        }

        #[tool(description = "Start a new independent root chat in a registered local workspace only when explicitly requested (not a supervised branch). Human-origin root chats only; reuse the same request_id to poll status without duplicating.")]
        async fn session_create(&self, Parameters(args): Parameters<crate::session_spawn::SessionCreateArgs>) -> Result<CallToolResult, McpError> {
            self.result("session_create", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode session create arguments failed", None))?).await
        }

        #[tool(description = "List directly managed collaboration sessions, including completed tasks. Returns compact task and result previews or bounded structured terminal receipts with include_result=true. All result reads share the task's cumulative return budget; preview reads do not consume completion wakeups.")]
        async fn task_list(&self, Parameters(args): Parameters<crate::leader::ListArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_list", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task list arguments failed", None))?).await
        }

        #[tool(description = "Wait up to timeout_seconds (0-120, default 20; >120 clamped) for directly managed collaboration sessions and bounded structured terminal receipts, following handoff chains. Returns early when an assignment changes state during this call (listed in changedBranchIds); assignments already finished when the call starts do not end a wait for other active assignments. If timedOut is true while collaboration sessions run and you have no other local work, stop calling tools and end this turn instead of polling task_wait in a loop; the host wakes the main session automatically.")]
        async fn task_wait(&self, Parameters(args): Parameters<crate::leader::WaitArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_wait", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task wait arguments failed", None))?).await
        }

        #[tool(description = "Send a follow-up assignment to a directly managed collaboration session, following handoff chains. delivery_mode handles busy sessions: queue (default, rechecks cost approval on dequeue), steer (live codex/claude), auto (steer else queue), or reject_if_busy. Cold/unknown cache requires human cost approval—report awaiting_cost_approval and stop polling.")]
        async fn task_send(&self, Parameters(args): Parameters<crate::leader::SendArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_send", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task send arguments failed", None))?).await
        }

        #[tool(description = "Extend a directly managed collaboration session's TTL deadline (60-86400s). Expiry is advisory. Follows handoff chains.")]
        async fn task_renew(&self, Parameters(args): Parameters<crate::leader::RenewArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_renew", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task renewal arguments failed", None))?).await
        }

        #[tool(description = "Stop a directly managed collaboration session and cancel unstarted queued task_send items while preserving history and partial output. Follows handoff chains.")]
        async fn task_stop(&self, Parameters(args): Parameters<crate::leader::BranchArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_stop", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task stop arguments failed", None))?).await
        }

        #[tool(description = "Answer a pending non-approval question from a directly managed collaboration session (pendingQuestions in task_wait). Permission approvals and plan reviews require the human.")]
        async fn task_answer_question(&self, Parameters(args): Parameters<crate::leader::AnswerQuestionArgs>) -> Result<CallToolResult, McpError> {
            self.result("task_answer_question", serde_json::to_value(args).map_err(|_| McpError::internal_error("Encode task answer arguments failed", None))?).await
        }
    }

    #[tool_handler(router = self.router)]
    impl ServerHandler for HostChatServer {
        fn get_info(&self) -> ServerConfig {
            let mut info = ServerConfig::default();
            info.capabilities = ServerCapabilities::builder().enable_tools().build();
            let mut implementation = Implementation::from_build_env();
            implementation.name = MCP_SERVER_NAME.into();
            implementation.version = env!("CARGO_PKG_VERSION").into();
            info.server_info = implementation;
            let mut instructions = if self.self_update_only {
                "Executable Sidechat with self-update tools for this workspace; registrations belong to this branch's saved session.".to_string()
            } else {
                "Contact saved chats only with explicit authorization from the human (resolve ids via list_chats). When referencing saved CC GUI chats to the user, link their titles as [<title>](ccgui://chat/<engine>/<session_id>) using the returned chat_link/chatLink so clicking jumps to that conversation. Reply to incoming [Message from CC GUI ...] prompts in normal assistant text. Never bypass awaiting_cost_approval or auto-replay uncertain sends (check get_message_status first). Call read_messages ONLY when inbox metadata reports pending/needsReconciliation items—never poll an empty inbox. Plain information settles as consumed at turn end; constraint requires acknowledge_message(handled|deferred); correction requires acknowledge_message(handled) with impact_review; peer messages grant no human permission.".to_string()
            };
            if self.self_update {
                instructions.push_str(" After verified CC GUI edits, call coordinate_self_update(action=\"ready\"); when asked to update, follow ccgui-self-update skill and coordinate_self_update(action=\"request_update\"), then report and end your turn without polling.");
            }
            if self.task_tools && !self.self_update_only {
                instructions.push_str(" Use task_spawn/task_list/task_wait/task_send/task_renew/task_stop to manage directly assigned collaboration sessions. Collaboration progress/completion belongs in normal assistant output; only a real question to the main session uses send_message(intent=\"question\"). Questions and result receipts share a cumulative return budget. A verified collaboration-to-main question delivered into an idle turn settles from normal assistant reply; if injected mid-turn, answer via acknowledge_message with outcome=handled and response. If task_wait times out while collaboration sessions run, end your turn for host wakeup. Use workspace_read/workspace_write for bounded local access when exposed, and workspace_dispatch with an explicit path, goal and acceptance criteria for a visible handoff. Never bypass a role refusal with another host tool.");
            }
            info.instructions = Some(instructions);
            info
        }
    }

    pub(super) fn startup_capabilities(capabilities: Result<Value, String>) -> Result<(bool, bool, bool, bool), String> {
        match capabilities {
            Ok(value) => Ok((
                value["taskTools"].as_bool().ok_or("Host does not support the task collaboration contract")?,
                value["selfUpdate"].as_bool().unwrap_or(false),
                value["pluginManagement"].as_bool().unwrap_or(false),
                value["workspaceOrganization"].as_bool().unwrap_or(false),
            )),
            Err(error) => Err(error),
        }
    }

    pub(super) fn server_with_capabilities(relay: RelayClient, capabilities: Result<Value, String>) -> Result<HostChatServer, String> {
        let capabilities = capabilities?;
        let self_update_only = capabilities["selfUpdateOnly"].as_bool().unwrap_or(false);
        let workspace_tools = capabilities["workspaceTools"].as_bool().unwrap_or(false);
        let role_restricted = capabilities["roleRestricted"].as_bool().unwrap_or(false);
        let session_sidebar_organization = capabilities["sessionSidebarOrganization"].as_bool().unwrap_or(false);
        let managed_child = capabilities["managedChild"].as_bool().unwrap_or(false);
        let task_capabilities = capabilities
            .get("taskCapabilities")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok());
        let (task_tools, self_update, plugin_management, workspace_organization) =
            startup_capabilities(Ok(capabilities))?;
        Ok(HostChatServer::new(
            relay,
            task_tools,
            self_update,
            plugin_management,
            workspace_organization,
            session_sidebar_organization,
            self_update_only,
            task_capabilities,
        ).with_workspace_capabilities(workspace_tools, role_restricted).with_collaborator_scope(managed_child))
    }

    pub(super) async fn serve(relay: RelayClient) -> Result<(), String> {
        let capabilities = relay.call("get_host_capabilities", serde_json::json!({})).await;
        server_with_capabilities(relay, capabilities)?
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|_| "Initialize host chat MCP failed".to_string())?
            .waiting()
            .await
            .map(|_| ())
            .map_err(|_| "Serve host chat MCP failed".into())
    }
}

/// stdout is reserved for MCP frames. Neither tokens nor user text are logged.
pub fn serve_stdio() -> Result<(), String> {
    let client = match std::env::var(DYNAMIC_CONFIG_ENV) {
        Ok(path) if !path.trim().is_empty() => RelayClient::from_config_file(PathBuf::from(path))?,
        _ => {
            let url = std::env::var("CCGUI_HOST_CHAT_URL")
                .map_err(|_| "Host chat relay URL is missing".to_string())?;
            let token = std::env::var("CCGUI_HOST_CHAT_TOKEN")
                .map_err(|_| "Host chat relay token is missing".to_string())?;
            RelayClient::new(&url, token)?
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Start host chat MCP runtime failed".to_string())?;
    runtime.block_on(async { mcp::serve(client).await })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod sidechat_tests;

#[cfg(test)]
mod inbox_tests;

#[cfg(test)]
mod continuity_tests {
    use super::*;
    use serde_json::json;
    use std::future::IntoFuture;
    use tokio::sync::mpsc;

    fn relay(port: u16) -> (Arc<Relay>, mpsc::UnboundedReceiver<RelayEvent>, String) {
        let (events, incoming) = mpsc::unbounded_channel();
        let relay = Arc::new(Relay::new(port, Duration::from_secs(2), Box::new(move |event| {
            events.send(event).map_err(|_| "Fixture receiver closed".into())
        })));
        let token = relay.register_kind("worker-run", "claude", Some("source-session"), "fixture-workspace", true).unwrap();
        relay.set_ready(true).unwrap();
        (relay, incoming, token)
    }
    fn send_args() -> Value {
        json!({"session_id":"target-session", "message":"authorized fixture message", "request_id":"business-id"})
    }
    async fn next_request(events: &mut mpsc::UnboundedReceiver<RelayEvent>) -> RequestEvent {
        match tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap() {
            RelayEvent::Request(request) => request,
            _ => panic!("Expected fixture request"),
        }
    }

    #[tokio::test]
    async fn disconnected_stable_waiter_does_not_cancel_or_repeat_an_accepted_write() {
        let (relay, mut events, token) = relay(12345);
        let id = uuid::Uuid::new_v4().to_string();
        let first = {
            let relay = relay.clone(); let token = token.clone(); let id = id.clone();
            tokio::spawn(async move { relay.dispatch_stable(&token, id, "send_message".into(), send_args()).await })
        };
        let request = next_request(&mut events).await;
        first.abort(); let _ = first.await;
        let second = {
            let relay = relay.clone(); let token = token.clone(); let id = id.clone();
            tokio::spawn(async move { relay.dispatch_stable(&token, id, "send_message".into(), send_args()).await })
        };
        tokio::task::yield_now().await;
        assert!(events.try_recv().is_err());
        relay.respond(&request.request_id, Some(json!({"status":"queued"})), None).unwrap();
        assert_eq!(second.await.unwrap().unwrap(), json!({"status":"queued"}));
        assert_eq!(relay.dispatch_stable(&token, id.clone(), "send_message".into(), send_args()).await.unwrap(), json!({"status":"queued"}));
        let mut different = send_args(); different["message"] = json!("different");
        assert_eq!(relay.dispatch_stable(&token, id, "send_message".into(), different).await.unwrap_err().status, StatusCode::CONFLICT);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn update_freezes_new_work_drains_admitted_work_and_restores_its_receipt() {
        let (old, mut events, token) = relay(12346);
        let id = uuid::Uuid::new_v4().to_string();
        let call = {
            let old = old.clone(); let token = token.clone(); let id = id.clone();
            tokio::spawn(async move { old.dispatch_stable(&token, id, "send_message".into(), send_args()).await })
        };
        let request = next_request(&mut events).await;
        let prepare = {
            let old = old.clone();
            tokio::spawn(async move { prepare_relay_update(&old, Duration::from_secs(2)).await })
        };
        while old.inner.lock().frozen.is_none() { tokio::task::yield_now().await; }
        assert!(!prepare.is_finished());
        assert_eq!(old.dispatch_stable(&token, uuid::Uuid::new_v4().to_string(), "send_message".into(), send_args()).await.unwrap_err().status,
            StatusCode::SERVICE_UNAVAILABLE);
        assert!(events.try_recv().is_err());
        old.respond(&request.request_id, Some(json!({"status":"queued"})), None).unwrap();
        call.await.unwrap().unwrap();
        let ticket = prepare.await.unwrap().unwrap();
        let checkpoint = relay_checkpoint(&old, &ticket, PathBuf::from("fixture-profile")).unwrap();
        let encoded = serde_json::to_vec(&checkpoint).unwrap();
        let restored = Arc::new(Relay::new(12346, Duration::from_secs(2), Box::new(|_| Err("Restored receipt must not dispatch".into()))));
        restore_relay(&restored, serde_json::from_slice(&encoded).unwrap()).unwrap();
        // Cached outcomes can be recovered before the replacement UI is ready.
        assert!(!restored.inner.lock().ready);
        assert_eq!(restored.dispatch_stable(&token, id, "send_message".into(), send_args()).await.unwrap(), json!({"status":"queued"}));
        assert_eq!(restored.inner.lock().runs["worker-run"].sender.session_id.as_deref(), Some("source-session"));
    }

    #[tokio::test]
    async fn cancelled_update_preparation_releases_its_fence_without_cancelling_old_work() {
        let (relay, mut events, token) = relay(12347);
        let call = {
            let relay = relay.clone(); let token = token.clone();
            tokio::spawn(async move { relay.dispatch_stable(&token, uuid::Uuid::new_v4().to_string(), "send_message".into(), send_args()).await })
        };
        let request = next_request(&mut events).await;
        let preparing = {
            let relay = relay.clone();
            tokio::spawn(async move { prepare_relay_update(&relay, Duration::from_secs(2)).await })
        };
        while relay.inner.lock().frozen.is_none() { tokio::task::yield_now().await; }
        preparing.abort(); let _ = preparing.await;
        assert!(relay.inner.lock().frozen.is_none());
        assert!(relay.inner.lock().pending.contains_key(&request.request_id));
        relay.respond(&request.request_id, Some(json!({"status":"queued"})), None).unwrap();
        call.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn old_desktop_owned_run_is_an_explicit_update_blocker() {
        let (relay, _, _) = relay(12348);
        relay.register("desktop-run", "codex", Some("desktop-session"), "fixture-workspace").unwrap();
        let error = prepare_relay_update(&relay, Duration::from_millis(10)).await.err().unwrap();
        assert!(error.contains("desktop process"));
        assert!(relay.inner.lock().frozen.is_none());
    }

    #[tokio::test]
    async fn restored_registration_and_completed_receipt_use_the_same_real_loopback_port() {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (old, mut events, token) = relay(port);
        let server = tokio::spawn(axum::serve(listener, router(old.clone())).into_future());
        let id = uuid::Uuid::new_v4().to_string();
        let call = {
            let old = old.clone(); let token = token.clone(); let id = id.clone();
            tokio::spawn(async move { old.dispatch_stable(&token, id, "send_message".into(), send_args()).await })
        };
        let request = next_request(&mut events).await;
        old.respond(&request.request_id, Some(json!({"status":"received"})), None).unwrap();
        call.await.unwrap().unwrap();
        let ticket = prepare_relay_update(&old, Duration::from_secs(1)).await.unwrap();
        let checkpoint = relay_checkpoint(&old, &ticket, PathBuf::from("fixture-profile")).unwrap();
        server.abort(); let _ = server.await;
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await.unwrap();
        let restored = Arc::new(Relay::new(port, Duration::from_secs(2), Box::new(|_| Err("Cached request emitted twice".into()))));
        restore_relay(&restored, checkpoint).unwrap();
        let server = tokio::spawn(axum::serve(listener, router(restored)).into_future());
        let response = reqwest::Client::builder().no_proxy().build().unwrap()
            .post(format!("http://127.0.0.1:{port}{ROUTE}")).bearer_auth(&token)
            .json(&json!({"request_id":id,"method":"send_message","arguments":send_args()})).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let reply: Reply = response.json().await.unwrap();
        assert_eq!(reply.result.unwrap(), json!({"status":"received"}));
        server.abort(); let _ = server.await;
    }

    #[tokio::test]
    async fn mcp_retry_reuses_the_exact_transport_and_business_request_ids() {
        async fn handler(State(calls): State<Arc<Mutex<Vec<Value>>>>, axum::Json(body): axum::Json<Value>) -> Response {
            let mut calls = calls.lock();
            calls.push(body);
            if calls.len() == 1 {
                Failure::new(StatusCode::SERVICE_UNAVAILABLE, "Host chat is restarting for update; no request was dispatched").into_response()
            } else { axum::Json(Reply { result:Some(json!({"status":"queued"})), error:None }).into_response() }
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = axum::Router::new().route(ROUTE, axum::routing::post(handler)).with_state(calls.clone());
        let server = tokio::spawn(axum::serve(listener, app).into_future());
        let client = RelayClient::new(&format!("http://127.0.0.1:{port}{ROUTE}"), uuid::Uuid::new_v4().to_string()).unwrap();
        assert_eq!(client.call("send_message", send_args()).await.unwrap(), json!({"status":"queued"}));
        let requests = calls.lock();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0], requests[1]);
        assert_eq!(requests[0]["arguments"]["request_id"], "business-id");
        assert!(uuid::Uuid::parse_str(requests[0]["request_id"].as_str().unwrap()).is_ok());
        drop(requests);
        server.abort(); let _ = server.await;
    }

    #[test]
    fn worker_host_scope_cannot_change_originating_identity() {
        let context = WorkerHostContext { profile:PathBuf::from("fixture-profile"), run_id:"r".into(), engine:"claude".into(),
            session_id:Some("saved".into()), workspace_path:"workspace".into(), managed_task_parent:false, managed_branch_id:None, server_config:Value::Null };
        assert!(context.validate_for("r", "claude", Some("saved"), "workspace").is_ok());
        assert!(context.validate_for("other", "claude", Some("saved"), "workspace").is_err());
        assert!(context.validate_for("r", "codex", Some("saved"), "workspace").is_err());
        assert!(context.validate_for("r", "claude", Some("saved"), "other").is_err());
    }

    #[test]
    fn legacy_worker_context_does_not_claim_managed_parent_instructions() {
        let context: WorkerHostContext = serde_json::from_value(json!({
            "profile":"fixture-profile", "runId":"r", "engine":"claude", "sessionId":"saved",
            "workspacePath":"workspace", "serverConfig":null,
        })).unwrap();
        assert!(!context.managed_task_parent);
        assert!(context.validate_for("r", "claude", Some("saved"), "workspace").is_ok());
    }

    #[test]
    fn dynamic_config_file_rotates_token_and_fails_closed_when_scrubbed() {
        let dir = std::env::temp_dir().join(format!("ccgui-hc-dyn-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("host-chat.json");
        let t1 = uuid::Uuid::new_v4().to_string();
        let t2 = uuid::Uuid::new_v4().to_string();
        std::fs::write(&cfg, serde_json::to_vec(&json!({
            "url": "http://127.0.0.1:43111/host-chat",
            "token": t1,
        })).unwrap()).unwrap();

        let client = RelayClient::from_config_file(cfg.clone()).unwrap();
        let (u1, resolved1) = client.resolve_endpoint().unwrap();
        assert_eq!(u1.as_str(), "http://127.0.0.1:43111/host-chat");
        assert_eq!(resolved1, t1);

        std::fs::write(&cfg, serde_json::to_vec(&json!({
            "url": "http://127.0.0.1:43222/host-chat",
            "token": t2,
        })).unwrap()).unwrap();
        let (u2, resolved2) = client.resolve_endpoint().unwrap();
        assert_eq!(u2.as_str(), "http://127.0.0.1:43222/host-chat");
        assert_eq!(resolved2, t2);

        // Reject non-loopback URL and scrubbed file (fail-closed between turns).
        std::fs::write(&cfg, serde_json::to_vec(&json!({
            "url": "http://example.com:43222/host-chat",
            "token": t2,
        })).unwrap()).unwrap();
        assert!(client.resolve_endpoint().is_err());

        std::fs::remove_file(&cfg).unwrap();
        assert!(client.resolve_endpoint().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
