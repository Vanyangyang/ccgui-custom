use super::*;
use axum::{
    body::Body,
    extract::State,
    http::{Request, Response, StatusCode},
    Router,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::{net::TcpListener, task::JoinHandle};

const PROJECT: &str = "9383728d-de19-450b-a53c-000000000001";
const OTHER: &str = "9383728d-de19-450b-a53c-000000000002";

#[derive(Clone)]
struct Reply {
    status: u16,
    body: Vec<u8>,
    chunked: bool,
    disconnect: bool,
    delay: Duration,
    location: Option<String>,
}

impl Reply {
    fn json(body: Value) -> Self {
        Self {
            status: 200,
            body: serde_json::to_vec(&body).unwrap(),
            chunked: false,
            disconnect: false,
            delay: Duration::ZERO,
            location: None,
        }
    }
}

#[derive(Clone)]
struct FixtureState {
    reply: Reply,
    requests: Arc<Mutex<Vec<(String, String)>>>,
}

struct Fixture {
    origin: String,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    task: JoinHandle<()>,
}

impl Fixture {
    async fn start(reply: Reply) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let router = Router::new().fallback(serve).with_state(FixtureState {
            reply,
            requests: requests.clone(),
        });
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self {
            origin,
            requests,
            task,
        }
    }

    fn access(&self) -> SpellcastAccess {
        SpellcastAccess::new(Ok(projects()), &self.origin, REQUEST_TIMEOUT)
    }

    fn logged(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(State(state): State<FixtureState>, request: Request<Body>) -> Response<Body> {
    state
        .requests
        .lock()
        .unwrap()
        .push((request.method().to_string(), request.uri().to_string()));
    tokio::time::sleep(state.reply.delay).await;
    let mut builder = Response::builder().status(StatusCode::from_u16(state.reply.status).unwrap());
    if let Some(location) = state.reply.location {
        builder = builder.header("location", location);
    }
    let body = if state.reply.disconnect {
        Body::from_stream(futures_util::stream::iter([
            Ok::<_, std::io::Error>(b"[".to_vec()),
            Err(std::io::Error::other("synthetic broken response")),
        ]))
    } else if state.reply.chunked {
        let chunks: Vec<_> = state
            .reply
            .body
            .chunks(16 * 1024)
            .map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec()))
            .collect();
        Body::from_stream(futures_util::stream::iter(chunks))
    } else {
        Body::from(state.reply.body)
    };
    builder.body(body).unwrap()
}

fn projects() -> Vec<ProjectInfo> {
    vec![ProjectInfo {
        project_id: PROJECT.into(),
        label: "Synthetic project".into(),
    }]
}

fn request(view: &str) -> ReadRequest {
    let mut value = json!({"projectId": PROJECT, "view": view});
    if matches!(view, "record" | "history") {
        value["id"] = json!("record:一😀");
    }
    serde_json::from_value(value).unwrap()
}

fn record() -> Value {
    json!({
        "id": "record:一😀", "project_id": PROJECT, "revision": 2, "archived": false,
        "title": "Synthetic record", "goal": "", "scope": "", "status": "active",
        "result": "", "boundaries": "", "next_step": "", "object_id": "object:一",
        "references": [{"label": "source", "uri": "https://example.invalid/source", "version": "v1", "secret": "discard"}],
        "created_at_ms": 1, "updated_at_ms": 2,
        "updated_by": {"thread_id": "private", "cwd": "private", "label": "private"},
        "unknown": {"private": true}
    })
}

fn object() -> Value {
    json!({"id": "object:一", "project_id": PROJECT, "name": "Synthetic object", "kind": "feature",
        "revision": 1, "archived": false, "planning": {"private": true}})
}

fn history() -> Value {
    json!({"kind": "record", "project_id": PROJECT, "id": "record:一😀", "revision": 2,
        "at_ms": 2, "operation": "update", "snapshot": record(),
        "actor": {"private": true}, "request_id": "private"})
}

#[test]
fn spellcast_configuration_is_strict_and_does_not_echo_input() {
    assert!(parse_projects(None).unwrap().is_empty());
    assert!(parse_projects(Some("[]")).unwrap().is_empty());
    let config = json!([{ "projectId": PROJECT, "label": "Synthetic project" }]);
    assert_eq!(parse_projects(Some(&config.to_string())).unwrap().len(), 1);
    let too_many: Vec<_> = (0..33).map(|index| json!({"projectId": format!("9383728d-de19-450b-a53c-{index:012}"), "label": "test"})).collect();
    let at_limit = format!("[]{}", " ".repeat(MAX_CONFIG_BYTES - 2));
    assert_eq!(at_limit.len(), MAX_CONFIG_BYTES);
    assert!(parse_projects(Some(&at_limit)).unwrap().is_empty());
    let over_limit = format!("{at_limit} ");
    assert_eq!(over_limit.len(), MAX_CONFIG_BYTES + 1);
    for invalid in [
        "",
        "null",
        "{}",
        "secret configuration text",
        &json!([{ "projectId": PROJECT, "label": " " }]).to_string(),
        &json!([{ "projectId": PROJECT, "label": "private\nlabel" }]).to_string(),
        &json!([{ "projectId": PROJECT, "label": "a".repeat(MAX_LABEL_BYTES + 1) }]).to_string(),
        &json!([{ "projectId": "../unsafe", "label": "test" }]).to_string(),
        &json!([{ "projectId": "not-a-uuid", "label": "test" }]).to_string(),
        &json!([{ "projectId": PROJECT, "label": "test", "url": "private" }]).to_string(),
        &json!([config[0].clone(), config[0].clone()]).to_string(),
        &serde_json::to_string(&too_many).unwrap(),
        &over_limit,
    ] {
        let access = SpellcastAccess::new(parse_projects(Some(invalid)), ORIGIN, REQUEST_TIMEOUT);
        assert_eq!(access.info().unwrap_err(), "[spellcast:invalid_config]");
    }
}

#[tokio::test]
async fn spellcast_disabled_invalid_config_and_forbidden_precede_network() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let disabled = SpellcastAccess::new(Ok(Vec::new()), &fixture.origin, REQUEST_TIMEOUT);
    assert!(!disabled.info().unwrap().enabled);
    assert_eq!(
        disabled.query(request("records")).await.unwrap_err(),
        error("disabled")
    );
    let invalid = SpellcastAccess::new(Err(()), &fixture.origin, REQUEST_TIMEOUT);
    assert_eq!(
        invalid.query(request("records")).await.unwrap_err(),
        error("invalid_config")
    );
    let mut forbidden = request("record");
    forbidden.project_id = OTHER.into();
    forbidden.id = Some("invalid/path".into());
    assert_eq!(
        fixture.access().query(forbidden).await.unwrap_err(),
        error("forbidden")
    );
    assert!(fixture.logged().is_empty());
    assert_eq!(
        fixture.access().info().unwrap().projects[0].project_id,
        PROJECT
    );
}

#[test]
fn spellcast_request_rejects_write_and_arbitrary_transport_fields() {
    for field in [
        "path",
        "url",
        "headers",
        "credentials",
        "method",
        "op",
        "command",
    ] {
        let mut value = json!({"projectId": PROJECT, "view": "records"});
        value[field] = json!("private");
        assert!(
            serde_json::from_value::<ReadRequest>(value).is_err(),
            "accepted {field}"
        );
    }
    for view in [
        "write", "create", "update", "delete", "proposal", "export", "chat",
    ] {
        assert!(
            serde_json::from_value::<ReadRequest>(json!({"projectId": PROJECT, "view": view}))
                .is_err()
        );
    }
}

#[tokio::test]
async fn spellcast_invalid_requests_never_reach_network() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let mut invalid = Vec::new();
    for id in [
        "", ".", "..", "../x", "x\\y", "x?y", "x#y", "x%2fy", " x", "x ", "x\n", "x\0",
    ] {
        let mut value = request("record");
        value.id = Some(id.into());
        invalid.push(value);
    }
    let mut value = request("record");
    value.id = Some("a".repeat(257));
    invalid.push(value);
    let mut value = request("record");
    value.id = None;
    invalid.push(value);
    let mut value = request("records");
    value.id = Some("record".into());
    invalid.push(value);
    let mut value = request("records");
    value.query = Some("中".repeat(171));
    invalid.push(value);
    let mut value = request("records");
    value.status = Some("unknown".into());
    invalid.push(value);
    let mut value = request("objects");
    value.query = Some("query".into());
    invalid.push(value);
    let mut value = request("objects");
    value.include_archived = Some(true);
    invalid.push(value);
    let mut value = request("history");
    value.status = Some("active".into());
    invalid.push(value);
    for request in invalid {
        assert_eq!(
            fixture.access().query(request).await.unwrap_err(),
            error("invalid_request")
        );
    }
    assert!(fixture.logged().is_empty());
}

#[tokio::test]
async fn spellcast_records_filters_are_encoded_and_only_get_is_used() {
    let fixture = Fixture::start(Reply::json(json!([record()]))).await;
    for _ in 0..2 {
        let mut request = request("records");
        request.query = Some("中文 😀 &?=#/+".into());
        request.status = Some("active".into());
        request.include_archived = Some(true);
        let result = serde_json::to_value(fixture.access().query(request).await.unwrap()).unwrap();
        assert_eq!(result["view"], "records");
        assert_eq!(result["records"][0]["status"], "active");
        assert!(result["records"][0].get("updated_by").is_none());
        assert!(result["records"][0].get("unknown").is_none());
        assert!(result["records"][0]["references"][0]
            .get("secret")
            .is_none());
        assert_eq!(
            result["records"][0]["references"][0]["uri"],
            "https://example.invalid/source"
        );
    }
    let logged = fixture.logged();
    assert_eq!(logged.len(), 2);
    for (method, path) in logged {
        assert_eq!(method, "GET");
        let url = reqwest::Url::parse(&format!("{}{path}", fixture.origin)).unwrap();
        assert_eq!(url.path(), format!("/api/projects/{PROJECT}/records"));
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["query"], "中文 😀 &?=#/+");
        assert_eq!(params["status"], "active");
        assert_eq!(params["archived"], "true");
    }
}

#[tokio::test]
async fn spellcast_all_views_use_fixed_paths_and_strip_sensitive_fields() {
    for (view, body, suffix, key) in [
        ("objects", json!([object()]), "/objects", "objects"),
        (
            "record",
            record(),
            "/records/record:%E4%B8%80%F0%9F%98%80",
            "record",
        ),
        (
            "history",
            json!([history()]),
            "/history/record/record:%E4%B8%80%F0%9F%98%80",
            "history",
        ),
    ] {
        let fixture = Fixture::start(Reply::json(body)).await;
        let result =
            serde_json::to_value(fixture.access().query(request(view)).await.unwrap()).unwrap();
        assert_eq!(result["view"], view);
        assert!(result.get(key).is_some());
        let serialized = result.to_string();
        for stripped in [
            "private",
            "updated_by",
            "actor",
            "request_id",
            "planning",
            "unknown",
            "secret",
        ] {
            assert!(
                !serialized.contains(stripped),
                "leaked {stripped} in {view}"
            );
        }
        assert_eq!(
            fixture.logged(),
            vec![("GET".into(), format!("/api/projects/{PROJECT}{suffix}"))]
        );
    }
}

#[tokio::test]
async fn spellcast_default_filters_and_allowed_statuses() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    fixture.access().query(request("records")).await.unwrap();
    assert_eq!(
        fixture.logged()[0].1,
        format!("/api/projects/{PROJECT}/records?query=&status=&archived=false")
    );
    for status in ["", "planned", "active", "blocked", "done", "cancelled"] {
        let mut value = request("records");
        value.status = Some(status.into());
        fixture.access().query(value).await.unwrap();
    }
}

#[tokio::test]
async fn spellcast_http_errors_are_stable_and_redirects_are_not_followed() {
    let target = Fixture::start(Reply::json(json!([]))).await;
    for (status, expected) in [
        (401, "forbidden"),
        (403, "forbidden"),
        (404, "not_found"),
        (500, "upstream"),
        (302, "upstream"),
    ] {
        let mut reply = Reply::json(json!({"private": "upstream error body"}));
        reply.status = status;
        reply.location = Some(format!("{}/unexpected-write-route", target.origin));
        let fixture = Fixture::start(reply).await;
        assert_eq!(
            fixture
                .access()
                .query(request("records"))
                .await
                .unwrap_err(),
            error(expected)
        );
        assert_eq!(fixture.logged().len(), 1);
    }
    assert!(target.logged().is_empty());
}

#[tokio::test]
async fn spellcast_invalid_json_and_schema_are_rejected() {
    for body in [
        b"not JSON private text".to_vec(),
        b"null".to_vec(),
        b"{}".to_vec(),
        serde_json::to_vec(&json!([{"id": "incomplete"}])).unwrap(),
    ] {
        let mut reply = Reply::json(json!([]));
        reply.body = body;
        let fixture = Fixture::start(reply).await;
        assert_eq!(
            fixture
                .access()
                .query(request("records"))
                .await
                .unwrap_err(),
            error("invalid_response")
        );
    }
    for (field, value) in [
        ("revision", json!(-1)),
        ("status", json!("future")),
        ("archived", json!("false")),
        ("references", json!({})),
        ("goal", Value::Null),
    ] {
        let mut body = record();
        body[field] = value;
        let fixture = Fixture::start(Reply::json(json!([body]))).await;
        assert_eq!(
            fixture
                .access()
                .query(request("records"))
                .await
                .unwrap_err(),
            error("invalid_response")
        );
    }
    let mut body = record();
    body.as_object_mut().unwrap().remove("title");
    let fixture = Fixture::start(Reply::json(json!([body]))).await;
    assert_eq!(
        fixture
            .access()
            .query(request("records"))
            .await
            .unwrap_err(),
        error("invalid_response")
    );
}

#[tokio::test]
async fn spellcast_cross_project_and_mismatched_id_responses_are_rejected() {
    let mut wrong_record_project = record();
    wrong_record_project["project_id"] = json!(OTHER);
    let mut wrong_record_id = record();
    wrong_record_id["id"] = json!("other");
    let mut wrong_object = object();
    wrong_object["project_id"] = json!(OTHER);
    let mut wrong_history_project = history();
    wrong_history_project["project_id"] = json!(OTHER);
    let mut wrong_history_id = history();
    wrong_history_id["id"] = json!("other");
    let mut wrong_snapshot_project = history();
    wrong_snapshot_project["snapshot"]["project_id"] = json!(OTHER);
    let mut wrong_snapshot_id = history();
    wrong_snapshot_id["snapshot"]["id"] = json!("other");
    let mut wrong_snapshot_revision = history();
    wrong_snapshot_revision["snapshot"]["revision"] = json!(3);
    let mut wrong_history_kind = history();
    wrong_history_kind["kind"] = json!("object");
    let mut bad_record_id = record();
    bad_record_id["id"] = json!("../unsafe");
    for (view, body) in [
        ("records", json!([record(), wrong_record_project.clone()])),
        ("records", json!([bad_record_id])),
        ("record", wrong_record_project),
        ("record", wrong_record_id),
        ("objects", json!([wrong_object])),
        ("history", json!([wrong_history_project])),
        ("history", json!([wrong_history_id])),
        ("history", json!([wrong_snapshot_project])),
        ("history", json!([wrong_snapshot_id])),
        ("history", json!([wrong_snapshot_revision])),
        ("history", json!([wrong_history_kind])),
    ] {
        let fixture = Fixture::start(Reply::json(body)).await;
        assert_eq!(
            fixture.access().query(request(view)).await.unwrap_err(),
            error("invalid_response"),
            "accepted {view}"
        );
    }
}

#[tokio::test]
async fn spellcast_duplicate_id_and_history_revision_are_rejected() {
    for (view, body) in [
        ("records", json!([record(), record()])),
        ("objects", json!([object(), object()])),
        ("history", json!([history(), history()])),
    ] {
        let fixture = Fixture::start(Reply::json(body)).await;
        assert_eq!(
            fixture.access().query(request(view)).await.unwrap_err(),
            error("invalid_response")
        );
    }
}

#[tokio::test]
async fn spellcast_missing_or_null_optional_object_id_is_supported() {
    for object_id in [None, Some(Value::Null)] {
        let mut body = record();
        match object_id {
            None => {
                body.as_object_mut().unwrap().remove("object_id");
            }
            Some(value) => body["object_id"] = value,
        }
        let fixture = Fixture::start(Reply::json(body)).await;
        let result =
            serde_json::to_value(fixture.access().query(request("record")).await.unwrap()).unwrap();
        assert!(result["record"].get("object_id").is_none());
    }
}

#[tokio::test]
async fn spellcast_limits_sized_and_chunked_responses() {
    for chunked in [false, true] {
        let mut reply = Reply::json(json!([]));
        reply.body = vec![b' '; MAX_RESPONSE_BYTES + 1];
        reply.chunked = chunked;
        let fixture = Fixture::start(reply).await;
        assert_eq!(
            fixture
                .access()
                .query(request("records"))
                .await
                .unwrap_err(),
            error("response_too_large")
        );
    }
    let mut reply = Reply::json(json!([]));
    reply.body.resize(MAX_RESPONSE_BYTES, b' ');
    reply.chunked = true;
    let fixture = Fixture::start(reply).await;
    fixture.access().query(request("records")).await.unwrap();
}

#[tokio::test]
async fn spellcast_unconnected_and_broken_response_are_unavailable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let access = SpellcastAccess::new(Ok(projects()), &origin, REQUEST_TIMEOUT);
    assert_eq!(
        access.query(request("records")).await.unwrap_err(),
        error("unavailable")
    );
    let mut reply = Reply::json(json!([]));
    reply.disconnect = true;
    let fixture = Fixture::start(reply).await;
    assert_eq!(
        fixture
            .access()
            .query(request("records"))
            .await
            .unwrap_err(),
        error("unavailable")
    );
}

#[tokio::test]
async fn spellcast_timeout_is_bounded_and_does_not_retry() {
    let mut reply = Reply::json(json!([]));
    reply.delay = Duration::from_millis(150);
    let fixture = Fixture::start(reply).await;
    let access = SpellcastAccess::new(Ok(projects()), &fixture.origin, Duration::from_millis(50));
    assert_eq!(
        access.query(request("records")).await.unwrap_err(),
        error("timeout")
    );
    assert_eq!(fixture.logged().len(), 1);
}

#[tokio::test]
async fn spellcast_cancelling_a_read_does_not_retry_or_poison_next_read() {
    let mut reply = Reply::json(json!([]));
    reply.delay = Duration::from_millis(100);
    let fixture = Fixture::start(reply).await;
    let access = Arc::new(fixture.access());
    let task_access = access.clone();
    let task = tokio::spawn(async move { task_access.query(request("records")).await });
    tokio::time::timeout(Duration::from_secs(1), async {
        while fixture.logged().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    access.query(request("records")).await.unwrap();
    assert_eq!(fixture.logged().len(), 2);
    assert!(fixture.logged().iter().all(|(method, _)| method == "GET"));
}
