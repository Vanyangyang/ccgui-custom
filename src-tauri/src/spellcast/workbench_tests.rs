use super::*;

#[test]
fn executor_handover_projects_only_epoch_and_preserves_request_fence() {
    let mut raw = sigil_raw();
    raw["run"] = json!({"executor_epoch":7,"executor":{"source_id":"private-identity"},"proof":"private-proof"});
    let projected=normalized_sigil(serde_json::from_value(raw).unwrap()).unwrap();
    assert_eq!(projected["executor_epoch"],7);
    assert!(projected.get("run").is_none());
    assert!(!projected.to_string().contains("private"));
    for op in ["sigil_start_step","sigil_report_step"] {
        let request:WorkbenchMutation=serde_json::from_value(json!({"op":op,"requestId":"fenced-request","sigilId":"transfer","stepId":"next","executorEpoch":7})).unwrap();
        assert!(request.valid());
        let (scope,change)=delegated_change(&request).unwrap();
        assert_eq!(scope,"sigil_run"); assert_eq!(change["executor_epoch"],7);
        assert!(change.get("source_id").is_none());
        let persisted=serde_json::to_value(&request).unwrap();
        assert_eq!(persisted["executorEpoch"],7,"pending payload keeps original epoch");
        let legacy:WorkbenchMutation=serde_json::from_value(json!({"op":op,"requestId":"legacy-request","sigilId":"transfer","stepId":"next"})).unwrap();
        assert!(delegated_change(&legacy).unwrap().1.get("executor_epoch").is_none(),"older servers reject unknown fields");
        assert!(serde_json::to_value(&legacy).unwrap().get("executorEpoch").is_none(),"old durable request hashes stay unchanged");
    }
}
use axum::{
    body::{to_bytes, Body},
    extract::State,
    http::{Request, Response},
    Router,
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::{net::TcpListener, task::JoinHandle};

#[path = "workbench_receipt_tests.rs"]
mod canvas_receipts;
#[path = "workbench_connection_tests.rs"]
mod connection_tests;
#[path = "workbench_canvas_budget_tests.rs"]
mod canvas_budget;
#[path = "workbench_canvas_schema_tests.rs"]
mod canvas_schema;
#[path = "workbench_delegation_tests.rs"]
mod delegation;

const PROJECT: &str = "9383728d-de19-450b-a53c-000000000001";
const OTHER: &str = "9383728d-de19-450b-a53c-000000000002";

#[derive(Clone)]
struct Reply {
    body: Vec<u8>,
    status: u16,
    delay: Duration,
    chunked: bool,
    location: Option<String>,
    gate: Option<Arc<tokio::sync::Notify>>,
}
impl Reply {
    fn json(body: Value) -> Self {
        Self {
            body: serde_json::to_vec(&body).unwrap(),
            status: 200,
            delay: Duration::ZERO,
            chunked: false,
            location: None,
            gate: None,
        }
    }
}
#[derive(Clone, Debug)]
struct Call {
    method: String,
    path: String,
    body: Value,
    key: Option<String>,
    origin: Option<String>,
}
#[derive(Clone)]
struct StateData {
    reply: Reply,
    calls: Arc<Mutex<Vec<Call>>>,
}
struct Fixture {
    origin: String,
    calls: Arc<Mutex<Vec<Call>>>,
    task: JoinHandle<()>,
    scratch: PathBuf,
    scratch_parent: PathBuf,
}
impl Fixture {
    async fn start(reply: Reply) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let router = Router::new().fallback(handler).with_state(StateData {
            reply,
            calls: calls.clone(),
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let scratch_parent = std::env::temp_dir().canonicalize().unwrap();
        let scratch = scratch_parent.join(format!(
            "ccgui-spellcast-workbench-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&scratch).unwrap();
        Self {
            origin,
            calls,
            task,
            scratch,
            scratch_parent,
        }
    }
    fn access(&self, enabled: bool, credential: bool) -> WorkbenchAccess {
        WorkbenchAccess::new(
            enabled,
            credential.then(|| HeaderValue::from_static("synthetic-key")),
            &self.origin,
            Some(self.scratch.join("requests.sqlite3")),
            TIMEOUT,
        )
    }
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
        // This exact test-created directory is the only recursive deletion target.
        if let Ok(resolved) = self.scratch.canonicalize() {
            if resolved.parent() == Some(self.scratch_parent.as_path())
                && resolved.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .starts_with("ccgui-spellcast-workbench-")
                })
            {
                let _ = std::fs::remove_dir_all(resolved);
            }
        }
    }
}
async fn handler(State(state): State<StateData>, request: Request<Body>) -> Response<Body> {
    let mut call = Call {
        method: request.method().to_string(),
        path: request.uri().to_string(),
        body: Value::Null,
        key: request
            .headers()
            .get("x-spellcast-window")
            .map(|v| v.to_str().unwrap().into()),
        origin: request
            .headers()
            .get("origin")
            .map(|v| v.to_str().unwrap().into()),
    };
    let bytes = to_bytes(request.into_body(), REQUEST_LIMIT + 1)
        .await
        .unwrap();
    if !bytes.is_empty() {
        call.body = serde_json::from_slice(&bytes).unwrap();
    }
    state.calls.lock().unwrap().push(call);
    if let Some(gate) = state.reply.gate {
        gate.notified().await;
    }
    tokio::time::sleep(state.reply.delay).await;
    let mut response = Response::builder().status(state.reply.status);
    if let Some(location) = state.reply.location {
        response = response.header("location", location);
    }
    let body = if state.reply.chunked {
        let chunks: Vec<_> = state
            .reply
            .body
            .chunks(8192)
            .map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec()))
            .collect();
        Body::from_stream(futures_util::stream::iter(chunks))
    } else {
        Body::from(state.reply.body)
    };
    response.body(body).unwrap()
}
fn read(value: Value) -> WorkbenchRead {
    serde_json::from_value(value).unwrap()
}
fn mutation(value: Value) -> WorkbenchMutation {
    serde_json::from_value(value).unwrap()
}
fn bubble(request_id: &str) -> Value {
    json!({"op":"bubble_create","requestId":request_id,"fields":{"tease":"Synthetic bubble","kind":"idea","size":"note","shape":"pill"}})
}
fn bubble_result() -> Value {
    json!({"bubble":{"id":"synthetic-bubble","node_id":null,"tease":"Synthetic bubble","title":"Synthetic","body":"Visible", "kind":"idea","size":"note","shape":"pill",
    "source_id":"private","captured_context":{"private":true}},"outcome":"accepted","last_seq":0,"text":"private","events":[{"private":true}]})
}
fn record() -> Value {
    json!({"id":"record:一😀","project_id":PROJECT,"revision":2,"archived":false,"title":"Synthetic","goal":"","scope":"","status":"planned","result":"","boundaries":"","next_step":"","references":[],"created_at_ms":1,"updated_at_ms":2,"updated_by":{"private":true}})
}
fn record_put() -> Value {
    json!({"op":"put_record","requestId":"record-put","projectId":PROJECT,"id":"record:一😀","expectedRevision":1,"fields":{"title":"Synthetic","goal":"","scope":"","status":"planned","result":"","boundaries":"","next_step":"","references":[]}})
}
fn canvas_batch(request_id: &str) -> Value {
    json!({"op":"canvas_batch","requestId":request_id,"reads":[],"operations":[{"op":"create","id":"text-1","content":{"type":"text","text":"Synthetic"},"placement":{"x":1,"y":2}}]})
}
fn canvas_result(request_id: &str, status: &str) -> Value {
    json!({"request_id":request_id,"status":status,"targets":[{"kind":"content","id":"text-1","status":if status == "applied" { "ready" } else { "conflict" },"expected_revision":0,"actual_revision":1,"message":"private"},
        {"kind":"presentation","id":"text-1","status":"ready","expected_revision":0,"actual_revision":1}]})
}
fn sigil_raw() -> Value {
    json!({"id":"draft-1","title":"Synthetic","goal":"","repository":"G:/synthetic/repo","base_ref":"","location":"worktree","worktree_path":"","materials":[],"open_questions":[],"steps":[],"state":"draft","revision":1,"owner_source":"private","updated_by":{"private":true},"run":{"output":"private","executor":"private"}})
}
fn sigil_revision(revision: u64) -> Value {
    let mut value = sigil_raw();
    value["revision"] = json!(revision);
    value
}
fn code(reply: &ApiReply) -> &str {
    &reply.error.as_ref().unwrap().code
}

#[tokio::test]
async fn spellcast_workbench_disabled_has_no_network_or_ledger_side_effects() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let access = fixture.access(false, true);
    assert_eq!(
        access.info().data.unwrap(),
        json!({"enabled":false,"connected":false,"environmentDisabled":false,"recordWriteAvailable":false,"sigilWriteAvailable":false,"sigilClaimAvailable":false,"sigilRunAvailable":false})
    );
    for request in [
        json!({"op":"projects"}),
        json!({"op":"canvas"}),
        json!({"op":"sigils"}),
        json!({"op":"sigil","id":"draft-1"}),
        json!({"op":"bubble_events"}),
        json!({"op":"records","projectId":PROJECT}),
        json!({"op":"objects","projectId":PROJECT}),
        json!({"op":"record","projectId":PROJECT,"id":"record"}),
        json!({"op":"history","projectId":PROJECT,"id":"record"}),
        json!({"op":"mutation_status","requestId":"request"}),
    ] {
        assert_eq!(code(&access.read(read(request)).await), "disabled");
    }
    for request in [
        bubble("disabled"),
        canvas_batch("disabled"),
        record_put(),
        json!({"op":"sigil_create","requestId":"disabled","plan":{}}),
        json!({"op":"sigil_put_plan","requestId":"disabled","sigilId":"draft-1","expectedRevision":1,"plan":{}}),
    ] {
        assert_eq!(code(&access.mutate(mutation(request)).await), "disabled");
    }
    assert!(fixture.calls().is_empty());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

#[test]
fn spellcast_workbench_contract_rejects_arbitrary_fields_and_execution_ops() {
    for op in ["projects", "canvas", "sigils"] {
        let input = json!({"op": op});
        let request = serde_json::from_value::<WorkbenchRead>(input.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), input);
    }
    for field in [
        "url",
        "path",
        "headers",
        "credential",
        "file",
        "exec",
        "source_id",
        "host_pin",
        "captured_context",
    ] {
        for op in ["projects", "canvas", "sigils"] {
            let mut input = json!({"op": op});
            input[field] = json!("private");
            assert!(
                serde_json::from_value::<WorkbenchRead>(input).is_err(),
                "{op} must reject {field}"
            );
        }
        let mut input = bubble("req");
        input[field] = json!("private");
        assert!(serde_json::from_value::<WorkbenchMutation>(input).is_err());
        let mut input = bubble("req");
        input["fields"][field] = json!("private");
        assert!(serde_json::from_value::<WorkbenchMutation>(input).is_err());
    }
    for op in [
        "say",
        "send",
        "feedback",
        "observer",
        "freeze",
        "start",
        "dispatch",
        "verification",
        "control",
        "artifact",
        "delete",
        "enable",
    ] {
        assert!(
            serde_json::from_value::<WorkbenchMutation>(json!({"op":op,"requestId":"req"}))
                .is_err()
        );
    }
    for op in ["bind", "patch_reply", "patch_block", "arrange", "exec"] {
        let mut input = canvas_batch("req");
        input["operations"][0]["op"] = json!(op);
        assert!(serde_json::from_value::<WorkbenchMutation>(input).is_err());
    }
    for field in ["origin", "bindings", "source_table", "source_skeleton"] {
        let mut input = canvas_batch("req");
        input["operations"][0][field] = json!({});
        assert!(serde_json::from_value::<WorkbenchMutation>(input).is_err());
    }
    let input = json!({"op":"canvas_batch","requestId":"req","reads":[],"operations":[{"op":"place","id":"text-1","fields":{"x":1}}]});
    assert!(
        serde_json::from_value::<WorkbenchMutation>(input).is_err(),
        "CAS missing must not deserialize"
    );
    let input = json!({"op":"canvas_batch","requestId":"req","reads":[],"operations":[{"op":"annotate","id":"annotation-1","expected_revision":0,"anchor":{"object_id":"text-1","content_revision":1,"artifact":{"path":"private"}},"text":"note"}]});
    assert!(serde_json::from_value::<WorkbenchMutation>(input).is_err());
}

#[tokio::test]
async fn spellcast_workbench_native_pin_required_precedes_network_and_reservation() {
    let fixture = Fixture::start(Reply::json(json!({}))).await;
    let access = fixture.access(true, false);
    assert_eq!(access.info().data.unwrap()["recordWriteAvailable"], false);
    for input in [
        record_put(),
        json!({"op":"sigil_create","requestId":"create","plan":{}}),
        json!({"op":"sigil_put_plan","requestId":"put","sigilId":"draft-1","expectedRevision":1,"plan":{}}),
    ] {
        assert_eq!(
            code(&access.mutate(mutation(input)).await),
            "pin_required"
        );
    }
    assert!(fixture.calls().is_empty());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

#[tokio::test]
async fn spellcast_workbench_validation_and_size_limits_precede_reservation() {
    let fixture = Fixture::start(Reply::json(json!({}))).await;
    let access = fixture.access(true, true);
    for src in [
        "file:///private.png",
        "http://127.0.0.1/private",
        "https://example.invalid/private",
        "/artifacts/id/file",
        "data:image/svg+xml;base64,PHN2Zz4=",
        "data:image/png;base64,!!!!",
    ] {
        let input = json!({"op":"canvas_batch","requestId":"image","reads":[],"operations":[{"op":"create","id":"image-1","content":{"type":"image","src":src}}]});
        assert_eq!(
            code(&access.mutate(mutation(input)).await),
            "invalid_request"
        );
    }
    let mut oversized = canvas_batch("oversized");
    oversized["operations"][0]["content"]["text"] = json!("中".repeat(64_001));
    assert_eq!(
        code(&access.mutate(mutation(oversized)).await),
        "invalid_request"
    );
    let mut too_many = canvas_batch("too-many");
    too_many["operations"] = json!(vec![too_many["operations"][0].clone(); 65]);
    assert_eq!(
        code(&access.mutate(mutation(too_many)).await),
        "invalid_request"
    );
    let mut invalid_project = record_put();
    invalid_project["projectId"] = json!("../private");
    assert_eq!(
        code(&access.mutate(mutation(invalid_project)).await),
        "invalid_request"
    );
    // Every member stays under its semantic limit; serialized aggregate exceeds 1 MiB.
    let mut input = canvas_batch("aggregate");
    input["operations"] = json!((0..64).map(|i| json!({"op":"create","id":format!("text-{i}"),"content":{"type":"text","text":"x".repeat(20_000)}})).collect::<Vec<_>>());
    assert_eq!(
        code(&access.mutate(mutation(input)).await),
        "invalid_request"
    );
    assert!(fixture.calls().is_empty());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

#[tokio::test]
async fn spellcast_workbench_projects_are_projected_and_checked() {
    let fixture = Fixture::start(Reply::json(json!([{"id":PROJECT,"name":"Synthetic","revision":1,"archived":false,"aliases":["private"],"actor":"private"}]))).await;
    let reply = fixture
        .access(true, false)
        .read(read(json!({"op":"projects"})))
        .await;
    assert!(reply.ok);
    assert_eq!(
        reply.data.unwrap(),
        json!({"projects":[{"id":PROJECT,"name":"Synthetic","revision":1,"archived":false}]})
    );
    assert_eq!(fixture.calls()[0].method, "GET");
    assert_eq!(fixture.calls()[0].path, "/api/projects");
    for projects in [
        json!([{"id":"unsafe/path","name":"test","revision":1,"archived":false}]),
        json!([{"id":PROJECT,"name":"test","revision":0,"archived":false}]),
        json!([{"id":PROJECT,"name":"test","revision":1,"archived":false},{"id":PROJECT,"name":"test","revision":1,"archived":false}]),
    ] {
        let fixture = Fixture::start(Reply::json(projects)).await;
        assert_eq!(
            code(
                &fixture
                    .access(true, false)
                    .read(read(json!({"op":"projects"})))
                    .await
            ),
            "invalid_response"
        );
    }
}

#[tokio::test]
async fn spellcast_workbench_record_reads_do_not_require_a_project_allowlist() {
    let fixture = Fixture::start(Reply::json(json!([record()]))).await;
    let reply = fixture.access(true,false).read(read(json!({"op":"records","projectId":PROJECT,"query":"一 😀 &?","status":"planned","includeArchived":true}))).await;
    assert!(reply.ok);
    let data = reply.data.unwrap();
    assert_eq!(data["view"], "records");
    assert!(data["records"][0].get("updated_by").is_none());
    let call = &fixture.calls()[0];
    assert_eq!(call.method, "GET");
    let url = Url::parse(&format!("{}{}", fixture.origin, call.path)).unwrap();
    let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(params["query"], "一 😀 &?");
    assert_eq!(params["archived"], "true");
    let mut wrong = record();
    wrong["project_id"] = json!(OTHER);
    let fixture = Fixture::start(Reply::json(wrong)).await;
    assert_eq!(
        code(
            &fixture
                .access(true, false)
                .read(read(
                    json!({"op":"record","projectId":PROJECT,"id":"record:一😀"})
                ))
                .await
        ),
        "invalid_response"
    );
}

#[tokio::test]
async fn spellcast_workbench_canvas_never_exposes_private_subtrees() {
    let fixture=Fixture::start(Reply::json(json!({"messages":[{"invalid_chat_message":"private"}],"hosts":{"private":true},
        "canvas":{"revision":1,"objects":[{"id":"text-1","content_revision":1,"content":{"type":"text","title":"Visible","text":"Visible"},"source_id":"private","origin":{"private":true}},
            {"id":"table-1","content_revision":1,"content":{"type":"source_table","table":{"path":"private","root":"private"}}}],"items":[],"compositions":[],
            "annotations":[{"id":"note-1","revision":1,"anchor":{"object_id":"text-1","content_revision":1,"host_pin":"private","artifact":{"private":true}},"text":"Visible note","removed":false,"status":"pending","snapshot":{"private":true},"source_id":"private"}],"proposals":[{"request":{"private":true}}]},
        "nodes":[{"id":"node-1","revision":1,"title":"Visible node","body":"Visible body","kind":"idea","source_id":"private","captured_context":{"private":true}}],
        "replies":[{"id":"reply-1","revision":1,"title":"Visible reply","blocks":[{"type":"text","id":"block-1","title":"Visible","text":"Visible"},{"type":"artifact","id":"artifact-1","state":{"private":true},"bundle_id":"private"}],"source_id":"private"}]}))).await;
    let reply = fixture
        .access(true, false)
        .read(read(json!({"op":"canvas"})))
        .await;
    assert!(reply.ok);
    let data = reply.data.unwrap();
    assert!(!data.to_string().contains("private"));
    assert!(data.get("messages").is_none());
    assert!(data["canvas"].get("proposals").is_none());
    assert_eq!(
        data["canvas"]["objects"][1]["content"],
        json!({"type":"source_table"})
    );
    assert_eq!(fixture.calls()[0].path, "/api/board");
}

#[tokio::test]
async fn spellcast_workbench_sigil_and_events_have_safe_shapes() {
    let fixture=Fixture::start(Reply::json(json!({"sigil":sigil_raw(),"lights":{},"delivery":{"private":true},"pending_commands":{"private":true}}))).await;
    let reply = fixture
        .access(true, false)
        .read(read(json!({"op":"sigil","id":"draft-1"})))
        .await;
    assert!(reply.ok);
    let data = reply.data.unwrap();
    assert_eq!(data["sigil"]["plan"]["title"], "Synthetic");
    assert!(!data.to_string().contains("private"));
    let fixture=Fixture::start(Reply::json(json!({"events":[{"seq":2,"at_ms":1,"kind":"poked","bubble_id":"bubble-1","text":"private","host_pin":{"private":true},"anchors":[{"private":true}]}],"last_seq":2}))).await;
    let reply = fixture
        .access(true, false)
        .read(read(json!({"op":"bubble_events","since":1})))
        .await;
    assert!(reply.ok);
    assert_eq!(
        reply.data.unwrap(),
        json!({"events":[{"seq":2,"at_ms":1,"kind":"poked","bubble_id":"bubble-1"}],"last_seq":2})
    );
    assert_eq!(fixture.calls()[0].path, "/api/events?since=1");
}

#[tokio::test]
async fn spellcast_workbench_three_native_save_shapes_preserve_cas_and_have_no_http_or_keys() {
    for (input, result, path) in [
        (
            record_put(),
            json!({"record":record(),"replayed":false,"actor":"private"}),
            "/api/projects/command",
        ),
        (
            json!({"op":"sigil_create","requestId":"sigil-create","plan":{"title":"Synthetic"}}),
            json!({"sigil_id":"draft-1","sigil":sigil_raw(),"created":true,"deleted":false,"replayed":false,"card_error":"private"}),
            "/api/sigils",
        ),
        (
            json!({"op":"sigil_put_plan","requestId":"sigil-put","sigilId":"draft-1","expectedRevision":1,"plan":{"title":"Synthetic"}}),
            json!({"sigil_id":"draft-1","sigil":sigil_revision(2),"created":false,"deleted":false,"replayed":false}),
            "/api/sigils/draft-1/plan",
        ),
    ] {
        let mut result = result;
        if let Some(id) = result["sigil_id"].as_str() { result["card_id"] = json!(format!("sigil-{id}")); }
        let fixture = Fixture::start(Reply::json(json!({}))).await;
        let mock = crate::spellcast::client_write::tests::Mock::new(result);
        let mut access = fixture.access(true, false);
        access.client_write = crate::spellcast::client_write::ClientWrite::fixture(Some(mock.server.clone()), mock.clone());
        let reply = access.mutate(mutation(input.clone())).await;
        assert!(reply.ok, "{reply:?}");
        assert!(!reply.data.unwrap().to_string().contains("private"));
        assert!(fixture.calls().is_empty(), "legacy {path} must not be used");
        let calls = mock.calls.lock().unwrap();
        let call = calls.iter().find(|call| call["op"] == "save").unwrap();
        assert_eq!(call["request_id"], delegated_request_id("native", input["requestId"].as_str().unwrap()));
        assert!(call.get("window_key").is_none());
        assert!(call.get("origin").is_none());
        if input.get("expectedRevision").is_some() {
            assert_eq!(call["change"]["expected_revision"], input["expectedRevision"]);
        }
        assert!(call["change"].get("source_id").is_none());
    }
}

#[tokio::test]
async fn spellcast_workbench_canvas_proposed_is_not_applied() {
    for status in ["applied", "proposed", "dismissed"] {
        let fixture = Fixture::start(Reply::json(canvas_result("canvas", status))).await;
        let reply = fixture
            .access(true, false)
            .mutate(mutation(canvas_batch("canvas")))
            .await;
        assert_eq!(reply.ok, status == "applied");
        assert_eq!(reply.data.as_ref().unwrap()["status"], status);
        assert!(reply.data.as_ref().unwrap().get("board").is_none());
        assert!(!reply.data.as_ref().unwrap().to_string().contains("private"));
        if status != "applied" {
            assert_eq!(code(&reply), "conflict");
            assert!(!reply.error.unwrap().outcome_unknown);
        }
        let call = &fixture.calls()[0];
        assert_eq!(call.path, "/api/canvas/batch?response=receipt");
        assert_eq!(call.body["request_id"], "canvas");
        assert!(call.body.get("feedback_sequences").is_none());
    }
}

#[tokio::test]
async fn spellcast_workbench_bubble_ledger_is_persistent_and_body_checked() {
    let fixture = Fixture::start(Reply::json(bubble_result())).await;
    let access = fixture.access(true, false);
    let first = access.mutate(mutation(bubble("bubble-once"))).await;
    assert!(first.ok);
    let cached = access.mutate(mutation(bubble("bubble-once"))).await;
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(cached).unwrap()
    );
    let reopened = fixture.access(true, false);
    let cached = reopened.mutate(mutation(bubble("bubble-once"))).await;
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(cached).unwrap()
    );
    let status = reopened
        .read(read(
            json!({"op":"mutation_status","requestId":"bubble-once"}),
        ))
        .await;
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(status).unwrap()
    );
    let mut changed = bubble("bubble-once");
    changed["fields"]["tease"] = json!("Different");
    assert_eq!(
        code(&reopened.mutate(mutation(changed)).await),
        "request_id_conflict"
    );
    assert_eq!(fixture.calls().len(), 1);
    let call = &fixture.calls()[0];
    assert_eq!(call.path, "/api/bubble");
    assert_eq!(call.body["wait"], 0);
    assert!(call.body.get("request_id").is_none());
    assert!(call.body.get("source_id").is_none());
    assert!(call.key.is_none());
    let db = Connection::open(fixture.scratch.join("requests.sqlite3")).unwrap();
    let stored: String = db
        .query_row(
            "SELECT result_json FROM spellcast_web_requests_v2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!stored.contains("private"));
    assert!(!stored.contains("synthetic-key"));
}

#[tokio::test]
async fn spellcast_workbench_concurrent_duplicate_sends_once() {
    let mut reply = Reply::json(bubble_result());
    reply.delay = Duration::from_millis(40);
    let fixture = Fixture::start(reply).await;
    let access = fixture.access(true, false);
    let (a, b) = tokio::join!(
        access.mutate(mutation(bubble("concurrent"))),
        access.mutate(mutation(bubble("concurrent")))
    );
    assert!(a.ok && b.ok);
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn spellcast_workbench_timeout_and_malformed_outcomes_are_never_resent() {
    for timeout in [true, false] {
        let mut reply = Reply::json(json!({"private":"not a bubble response"}));
        if timeout {
            reply.gate = Some(Arc::new(tokio::sync::Notify::new()));
        }
        let fixture = Fixture::start(reply).await;
        let access = Arc::new(WorkbenchAccess::new(
            true,
            None,
            &fixture.origin,
            Some(fixture.scratch.join("requests.sqlite3")),
            TIMEOUT,
        ));
        let first = if timeout {
            let task_access = access.clone();
            let task = tokio::spawn(async move {
                task_access.mutate(mutation(bubble("uncertain"))).await
            });
            tokio::time::timeout(TIMEOUT, async {
                while fixture.calls().is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the request must reach the fixture before testing a lost response");
            // Advance only after the server received the request. A short real
            // deadline can expire before loopback IO is scheduled on busy hosts.
            tokio::time::pause();
            tokio::time::advance(TIMEOUT + Duration::from_secs(1)).await;
            let first = task.await.unwrap();
            tokio::time::resume();
            first
        } else {
            access.mutate(mutation(bubble("uncertain"))).await
        };
        assert_eq!(
            code(&first),
            if timeout {
                "timeout"
            } else {
                "invalid_response"
            }
        );
        assert!(first.error.unwrap().outcome_unknown);
        assert_eq!(
            code(&access.mutate(mutation(bubble("uncertain"))).await),
            "outcome_unknown"
        );
        assert_eq!(
            code(
                &fixture
                    .access(true, false)
                    .mutate(mutation(bubble("uncertain")))
                    .await
            ),
            "outcome_unknown"
        );
        assert_eq!(fixture.calls().len(), 1);
    }
}

#[tokio::test]
async fn spellcast_workbench_cancellation_and_failed_final_commit_remain_reserved() {
    let mut reply = Reply::json(bubble_result());
    reply.delay = Duration::from_millis(100);
    let fixture = Fixture::start(reply).await;
    let access = Arc::new(fixture.access(true, false));
    let task_access = access.clone();
    let task = tokio::spawn(async move { task_access.mutate(mutation(bubble("cancelled"))).await });
    tokio::time::timeout(Duration::from_secs(1), async {
        while fixture.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(
        code(&access.mutate(mutation(bubble("cancelled"))).await),
        "outcome_unknown"
    );
    assert_eq!(fixture.calls().len(), 1);
    let fixture = Fixture::start(Reply::json(bubble_result())).await;
    let access = fixture.access(true, false);
    let conn = access.open_ledger(true).unwrap().unwrap();
    conn.execute_batch("CREATE TRIGGER synthetic_commit_failure BEFORE UPDATE ON spellcast_web_requests_v2 BEGIN SELECT RAISE(ABORT, 'synthetic'); END;").unwrap();
    drop(conn);
    let first = access.mutate(mutation(bubble("commit-failure"))).await;
    assert_eq!(code(&first), "ledger_unavailable");
    assert!(first.error.unwrap().outcome_unknown);
    assert_eq!(
        code(&access.mutate(mutation(bubble("commit-failure"))).await),
        "outcome_unknown"
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn spellcast_workbench_structured_upstream_errors_and_response_caps() {
    let target = Fixture::start(Reply::json(json!([]))).await;
    for (status, expected) in [
        (401, "forbidden"),
        (403, "forbidden"),
        (404, "not_found"),
        (409, "conflict"),
        (500, "upstream"),
        (302, "upstream"),
    ] {
        let mut reply = Reply::json(json!({"error":"private upstream detail"}));
        reply.status = status;
        reply.location = Some(format!("{}/must-not-follow", target.origin));
        let fixture = Fixture::start(reply).await;
        let result = fixture
            .access(true, false)
            .read(read(json!({"op":"projects"})))
            .await;
        assert_eq!(code(&result), expected);
        assert!(!serde_json::to_string(&result).unwrap().contains("private"));
    }
    assert!(target.calls().is_empty());
    for chunked in [false, true] {
        let mut reply = Reply::json(json!([]));
        reply.body = vec![b' '; RESPONSE_LIMIT + 1];
        reply.chunked = chunked;
        let fixture = Fixture::start(reply).await;
        assert_eq!(
            code(
                &fixture
                    .access(true, false)
                    .read(read(json!({"op":"projects"})))
                    .await
            ),
            "response_too_large"
        );
    }
    let mut reply = Reply::json(json!([]));
    reply.body = b"not json private".to_vec();
    let fixture = Fixture::start(reply).await;
    assert_eq!(
        code(
            &fixture
                .access(true, false)
                .read(read(json!({"op":"projects"})))
                .await
        ),
        "invalid_response"
    );
}

#[tokio::test]
async fn spellcast_workbench_unknown_and_full_ledger_never_evict_or_resend() {
    let fixture = Fixture::start(Reply::json(bubble_result())).await;
    let access = fixture.access(true, false);
    assert_eq!(
        code(
            &access
                .read(read(json!({"op":"mutation_status","requestId":"absent"})))
                .await
        ),
        "not_found"
    );
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
    let mut conn = access.open_ledger(true).unwrap().unwrap();
    let transaction = conn.transaction().unwrap();
    for index in 0..LEDGER_LIMIT {
        transaction.execute("INSERT INTO spellcast_web_requests(request_id,body_hash,state) VALUES(?1,'synthetic','pending')",[format!("reserved-{index}")]).unwrap();
    }
    transaction.commit().unwrap();
    drop(conn);
    assert_eq!(
        code(&access.mutate(mutation(bubble("new-request"))).await),
        "ledger_full"
    );
    assert!(fixture.calls().is_empty());
    assert_eq!(
        code(
            &access
                .read(read(
                    json!({"op":"mutation_status","requestId":"reserved-0"})
                ))
                .await
        ),
        "outcome_unknown"
    );
}

#[tokio::test]
async fn spellcast_workbench_receipt_storage_failure_keeps_unknown_outcome() {
    let fixture = Fixture::start(Reply::json(json!({"private":"malformed response"}))).await;
    let access = fixture.access(true, false);
    let initial = access.mutate(mutation(bubble("lookup-failure"))).await;
    assert!(initial.error.unwrap().outcome_unknown);
    // A directory cannot be opened as the SQLite receipt file. Only this fixture
    // changes the path; production and request DTOs have no path-selection API.
    let inaccessible = WorkbenchAccess::new(
        true,
        None,
        &fixture.origin,
        Some(fixture.scratch.clone()),
        TIMEOUT,
    );
    let reply = inaccessible
        .read(read(
            json!({"op":"mutation_status","requestId":"lookup-failure"}),
        ))
        .await;
    assert_eq!(code(&reply), "ledger_unavailable");
    assert!(reply.error.unwrap().outcome_unknown);
    assert_eq!(
        code(&access.mutate(mutation(bubble("lookup-failure"))).await),
        "outcome_unknown"
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn spellcast_workbench_revocation_while_queued_prevents_reservation_and_post() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut reply = Reply::json(bubble_result());
    reply.gate = Some(gate.clone());
    let fixture = Fixture::start(reply).await;
    let access = Arc::new(fixture.access(true, false));
    let first_access = access.clone();
    let first =
        tokio::spawn(async move { first_access.mutate(mutation(bubble("already-sent"))).await });
    tokio::time::timeout(Duration::from_secs(1), async {
        while fixture.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let approved = Arc::new(AtomicBool::new(true));
    let queued_access = access.clone();
    let check = approved.clone();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let queued = tokio::spawn(async move {
        let _ = entered_tx.send(());
        queued_access
            .mutate_authorized(mutation(bubble("queued")), move || {
                check.load(Ordering::SeqCst)
            })
            .await
    });
    entered_rx.await.unwrap();
    approved.store(false, Ordering::SeqCst);
    gate.notify_one();
    assert!(first.await.unwrap().ok);
    let rejected = queued.await.unwrap();
    assert_eq!(code(&rejected), "device_unauthorized");
    assert!(!rejected.error.unwrap().outcome_unknown);
    assert_eq!(fixture.calls().len(), 1);
    let conn = access.open_ledger(false).unwrap().unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM spellcast_web_requests_v2 WHERE request_id='queued'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn spellcast_workbench_incomplete_applied_response_is_unknown() {
    let mut body = canvas_result("incomplete", "applied");
    body["targets"].as_array_mut().unwrap().pop();
    let fixture = Fixture::start(Reply::json(body)).await;
    let reply = fixture
        .access(true, false)
        .mutate(mutation(canvas_batch("incomplete")))
        .await;
    assert_eq!(code(&reply), "invalid_response");
    assert!(reply.error.unwrap().outcome_unknown);
    assert_eq!(
        code(
            &fixture
                .access(true, false)
                .mutate(mutation(canvas_batch("incomplete")))
                .await
        ),
        "outcome_unknown"
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn spellcast_workbench_rechecks_approval_after_reservation_before_post() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for fail_commit in [false, true] {
        let fixture = Fixture::start(Reply::json(bubble_result())).await;
        let access = fixture.access(true, false);
        if fail_commit {
            let conn = access.open_ledger(true).unwrap().unwrap();
            conn.execute_batch("CREATE TRIGGER synthetic_commit_failure BEFORE UPDATE ON spellcast_web_requests_v2 BEGIN SELECT RAISE(ABORT, 'synthetic'); END;").unwrap();
        }
        let checks = AtomicUsize::new(0);
        let reply = access
            .mutate_authorized(mutation(bubble("revoked-at-send")), || {
                checks.fetch_add(1, Ordering::SeqCst) < 2
            })
            .await;
        assert_eq!(checks.load(Ordering::SeqCst), 4);
        assert!(!reply.ok);
        assert_eq!(
            code(&reply),
            "device_unauthorized"
        );
        assert_eq!(reply.error.unwrap().outcome_unknown, fail_commit);
        let repeated = access.mutate(mutation(bubble("revoked-at-send"))).await;
        assert_eq!(
            code(&repeated),
            if fail_commit {
                "outcome_unknown"
            } else {
                "device_unauthorized"
            }
        );
        assert!(fixture.calls().is_empty());
        let conn = access.open_ledger(false).unwrap().unwrap();
        let state: String = conn
            .query_row(
                "SELECT state FROM spellcast_web_requests_v2 WHERE request_id='revoked-at-send'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, if fail_commit { "pending" } else { "done" });
    }
}

#[tokio::test]
async fn spellcast_workbench_source_verified_400_conflicts_are_classified_safely() {
    for (request, message, expected) in [
        (
            canvas_batch("canvas-id"),
            "这个 request_id 已用于另一个不同的请求；请换一个 request_id。",
            "request_id_conflict",
        ),
    ] {
        let mut response = Reply::json(json!({"error":message}));
        response.status = 400;
        let fixture = Fixture::start(response).await;
        let access = fixture.access(true, true);
        let reply = access.mutate(mutation(request.clone())).await;
        assert_eq!(code(&reply), expected);
        assert!(!reply.error.as_ref().unwrap().outcome_unknown);
        assert!(!serde_json::to_string(&reply).unwrap().contains(message));
        assert_eq!(code(&access.mutate(mutation(request)).await), expected);
        assert_eq!(fixture.calls().len(), 1);
    }
}

#[tokio::test]
async fn spellcast_workbench_unrecognized_400_is_unknown_and_bounded() {
    for body in [
        json!({"error":"法阵已经变化（当前版本 2，请求基于 1）；请重新读取后再改。"}),
        json!({"error":"记录 revision 已变化；当前是 2，请求的是 99。"}),
        json!({"error":"private post-commit failure"}),
        json!({"error":"x".repeat(ERROR_RESPONSE_LIMIT+1)}),
        json!({"error":{"private":"invalid shape"}}),
    ] {
        let mut response = Reply::json(body);
        response.status = 400;
        response.chunked = true;
        let fixture = Fixture::start(response).await;
        let access = fixture.access(true, true);
        let reply = access.mutate(mutation(canvas_batch("unrecognized"))).await;
        assert_eq!(code(&reply), "upstream");
        assert!(reply.error.as_ref().unwrap().outcome_unknown);
        assert!(!serde_json::to_string(&reply).unwrap().contains("private"));
        assert_eq!(
            code(&access.mutate(mutation(canvas_batch("unrecognized"))).await),
            "outcome_unknown"
        );
        assert_eq!(fixture.calls().len(), 1);
        let conn = access.open_ledger(false).unwrap().unwrap();
        let saved: String = conn
            .query_row(
                "SELECT result_json FROM spellcast_web_requests_v2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!saved.contains("private"));
    }
    let mut response = Reply::json(json!({"error":"private read validation"}));
    response.status = 400;
    let fixture = Fixture::start(response).await;
    let reply = fixture
        .access(true, false)
        .read(read(json!({"op":"projects"})))
        .await;
    assert_eq!(code(&reply), "invalid_request");
    assert!(!reply.error.unwrap().outcome_unknown);
}
