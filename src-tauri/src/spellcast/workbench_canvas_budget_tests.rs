use super::*;
use crate::spellcast::connection::ConnectionPolicy;
use std::sync::atomic::{AtomicBool, Ordering};

const PRIVATE_SENTINEL: &str = "canvas-budget-private-sentinel";

fn board() -> Value {
    json!({"canvas":{"revision":1,"objects":[],"items":[],"compositions":[],"annotations":[]},"nodes":[],"replies":[]})
}

fn private_board() -> Value {
    let mut value = board();
    value["synthetic_private"] = json!(PRIVATE_SENTINEL);
    value
}

// JSON whitespace makes the wire boundary exact without changing the schema or
// depending on the size of a synthetic string's serialization.
fn padded_reply(value: Value, wire_size: usize, chunked: bool) -> Reply {
    let mut reply = Reply::json(value);
    assert!(reply.body.len() <= wire_size);
    reply.body.resize(wire_size, b' ');
    assert_eq!(reply.body.len(), wire_size);
    reply.chunked = chunked;
    reply
}

fn assert_safe_failure(reply: &ApiReply, expected: &str, unknown: bool) {
    assert!(!reply.ok);
    assert!(
        reply.data.is_none(),
        "failed reads must not release partial data"
    );
    assert_eq!(code(reply), expected);
    assert_eq!(reply.error.as_ref().unwrap().outcome_unknown, unknown);
    assert!(!serde_json::to_string(reply)
        .unwrap()
        .contains(PRIVATE_SENTINEL));
}

async fn called(fixture: &Fixture) {
    tokio::time::timeout(TIMEOUT, async {
        while fixture.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the synthetic request must reach the fixture");
}

#[tokio::test]
async fn canvas_read_above_ordinary_budget_succeeds_with_only_projected_data() {
    for chunked in [false, true] {
        let fixture = Fixture::start(padded_reply(
            private_board(),
            RESPONSE_LIMIT + 1024 * 1024,
            chunked,
        ))
        .await;
        let reply = fixture
            .access(true, false)
            .read(read(json!({"op":"canvas"})))
            .await;
        assert!(reply.ok, "chunked={chunked}: {reply:?}");
        assert_eq!(reply.data.unwrap(), board());
        let calls = fixture.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "GET");
        assert_eq!(calls[0].path, "/api/board");
        assert!(!fixture.scratch.join("requests.sqlite3").exists());
    }
}

#[tokio::test]
async fn canvas_read_accepts_exact_budget_and_one_byte_below_for_both_transports() {
    for chunked in [false, true] {
        for wire_size in [CANVAS_READ_LIMIT - 1, CANVAS_READ_LIMIT] {
            let fixture = Fixture::start(padded_reply(private_board(), wire_size, chunked)).await;
            let reply = fixture
                .access(true, false)
                .read(read(json!({"op":"canvas"})))
                .await;
            assert!(
                reply.ok,
                "wire_size={wire_size}, chunked={chunked}: {reply:?}"
            );
            assert_eq!(reply.data.unwrap(), board());
            assert_eq!(fixture.calls().len(), 1);
        }
    }
}

#[tokio::test]
async fn canvas_read_rejects_one_byte_above_budget_without_partial_data_or_retry() {
    for chunked in [false, true] {
        let fixture = Fixture::start(padded_reply(
            private_board(),
            CANVAS_READ_LIMIT + 1,
            chunked,
        ))
        .await;
        let reply = fixture
            .access(true, false)
            .read(read(json!({"op":"canvas"})))
            .await;
        assert_safe_failure(&reply, "response_too_large", false);
        assert_eq!(fixture.calls().len(), 1);
    }
}

// Unlike a complete oversized body, this never-ending body proves rejection is
// based on the declared length before waiting for the first response chunk.
async fn oversized_header_handler(
    State((calls, declared_length)): State<(Arc<Mutex<Vec<Call>>>, usize)>,
    request: Request<Body>,
) -> Response<Body> {
    calls.lock().unwrap().push(Call {
        method: request.method().to_string(),
        path: request.uri().to_string(),
        body: Value::Null,
        key: None,
        origin: None,
    });
    Response::builder()
        .header("content-length", declared_length.to_string())
        .body(Body::from_stream(futures_util::stream::pending::<
            Result<Vec<u8>, std::io::Error>,
        >()))
        .unwrap()
}

#[tokio::test]
async fn declared_oversized_length_rejects_before_reading_a_stalled_body() {
    for (request, limit) in [
        (json!({"op":"canvas"}), CANVAS_READ_LIMIT),
        (json!({"op":"projects"}), RESPONSE_LIMIT),
    ] {
        // Keep all scratch ownership/cleanup in the existing ephemeral Fixture.
        let mut fixture = Fixture::start(Reply::json(Value::Null)).await;
        fixture.task.abort();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        fixture.origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .fallback(oversized_header_handler)
            .with_state((fixture.calls.clone(), limit + 1));
        fixture.task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let reply = fixture.access(true, false).read(read(request)).await;
        assert_safe_failure(&reply, "response_too_large", false);
        assert_eq!(fixture.calls().len(), 1);
    }
}

#[tokio::test]
async fn canvas_read_within_new_budget_still_rejects_invalid_json_and_schema() {
    for chunked in [false, true] {
        for malformed_json in [false, true] {
            let mut response = padded_reply(
                json!({"canvas":{"revision":1,"objects":"invalid"},"synthetic_private":PRIVATE_SENTINEL}),
                RESPONSE_LIMIT + 1,
                chunked,
            );
            if malformed_json {
                // Retain the private marker in the body while breaking JSON.
                response.body[0] = b'!';
            }
            let fixture = Fixture::start(response).await;
            let reply = fixture
                .access(true, false)
                .read(read(json!({"op":"canvas"})))
                .await;
            assert_safe_failure(&reply, "invalid_response", false);
            assert_eq!(fixture.calls().len(), 1);
        }
    }
}

#[tokio::test]
async fn canvas_read_keeps_injected_timeout_and_never_retries() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut response = padded_reply(private_board(), RESPONSE_LIMIT + 1, true);
    response.gate = Some(gate);
    let fixture = Fixture::start(response).await;
    let timeout = Duration::from_secs(1);
    let access = Arc::new(WorkbenchAccess::new(
        true,
        None,
        &fixture.origin,
        Some(fixture.scratch.join("requests.sqlite3")),
        timeout,
    ));
    let worker = access.clone();
    let task = tokio::spawn(async move { worker.read(read(json!({"op":"canvas"}))).await });
    called(&fixture).await;
    // Start virtual time only after loopback IO has reached the fixture.
    tokio::time::pause();
    tokio::time::advance(timeout + Duration::from_secs(1)).await;
    let reply = task.await.unwrap();
    tokio::time::resume();
    assert_safe_failure(&reply, "timeout", false);
    assert!(reply.error.as_ref().unwrap().retryable);
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn large_canvas_read_does_not_release_content_after_close_or_revocation() {
    for chunked in [false, true] {
        for revoke in [false, true] {
            let gate = Arc::new(tokio::sync::Notify::new());
            let mut response = padded_reply(private_board(), RESPONSE_LIMIT + 1, chunked);
            response.gate = Some(gate.clone());
            let fixture = Fixture::start(response).await;
            let mut access = fixture.access(true, false);
            access.connection = ConnectionPolicy::Persistent {
                path: fixture.scratch.join("settings.json"),
                legacy: None,
            };
            let access = Arc::new(access);
            let approved = Arc::new(AtomicBool::new(true));
            let worker = access.clone();
            let grant = approved.clone();
            let task = tokio::spawn(async move {
                worker
                    .read_authorized(read(json!({"op":"canvas"})), || {
                        grant.load(Ordering::SeqCst)
                    })
                    .await
            });
            called(&fixture).await;
            if revoke {
                approved.store(false, Ordering::SeqCst);
            } else {
                access.connection.set(false, || true).unwrap();
            }
            gate.notify_one();
            let reply = task.await.unwrap();
            assert_safe_failure(
                &reply,
                if revoke {
                    "device_unauthorized"
                } else {
                    "disabled"
                },
                false,
            );
            assert_eq!(fixture.calls().len(), 1);
            assert!(!fixture.scratch.join("requests.sqlite3").exists());
        }
    }
}

#[tokio::test]
async fn ordinary_read_variants_keep_the_two_mib_wire_budget() {
    let cases = [
        (json!({"op":"projects"}), json!([])),
        (json!({"op":"records","projectId":PROJECT}), json!([])),
        (json!({"op":"objects","projectId":PROJECT}), json!([])),
        (
            json!({"op":"record","projectId":PROJECT,"id":"record:一😀"}),
            record(),
        ),
        (
            json!({"op":"history","projectId":PROJECT,"id":"record:一😀"}),
            json!([]),
        ),
        (json!({"op":"sigils"}), json!([])),
        (
            json!({"op":"sigil","id":"draft-1"}),
            json!({"sigil":sigil_raw(),"lights":{}}),
        ),
        (
            json!({"op":"bubble_events"}),
            json!({"events":[],"last_seq":0}),
        ),
    ];
    for (request, response) in cases {
        for chunked in [false, true] {
            for wire_size in [RESPONSE_LIMIT, RESPONSE_LIMIT + 1] {
                let fixture =
                    Fixture::start(padded_reply(response.clone(), wire_size, chunked)).await;
                let reply = fixture
                    .access(true, false)
                    .read(read(request.clone()))
                    .await;
                if wire_size == RESPONSE_LIMIT {
                    assert!(reply.ok, "request={request}, chunked={chunked}: {reply:?}");
                } else {
                    assert_safe_failure(&reply, "response_too_large", false);
                }
                assert_eq!(fixture.calls().len(), 1);
            }
        }
    }
}

#[tokio::test]
async fn oversized_post_responses_remain_unknown_and_the_request_is_never_resent() {
    for chunked in [false, true] {
        for canvas in [false, true] {
            let request_id = if canvas {
                "canvas-budget-write"
            } else {
                "bubble-budget-write"
            };
            let request = if canvas {
                canvas_batch(request_id)
            } else {
                bubble(request_id)
            };
            let mut response = if canvas {
                canvas_result(request_id, "applied")
            } else {
                bubble_result()
            };
            response["synthetic_private"] = json!(PRIVATE_SENTINEL);
            let fixture = Fixture::start(padded_reply(response, RESPONSE_LIMIT + 1, chunked)).await;
            let access = fixture.access(true, false);
            let first = access.mutate(mutation(request.clone())).await;
            assert_safe_failure(&first, "response_too_large", true);
            assert_safe_failure(
                &access.mutate(mutation(request.clone())).await,
                "outcome_unknown",
                true,
            );
            let reopened = fixture.access(true, false);
            assert_safe_failure(
                &reopened.mutate(mutation(request)).await,
                "outcome_unknown",
                true,
            );
            let receipt = reopened
                .read(read(json!({"op":"mutation_status","requestId":request_id})))
                .await;
            assert_safe_failure(&receipt, "outcome_unknown", true);
            let calls = fixture.calls();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].method, "POST");
            let conn = access.open_ledger(false).unwrap().unwrap();
            let saved: String = conn
                .query_row(
                    "SELECT result_json FROM spellcast_web_requests_v2",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(!saved.contains(PRIVATE_SENTINEL));
        }
    }
}

#[tokio::test]
async fn larger_canvas_budget_does_not_expand_image_or_private_content_projections() {
    let oversized_image = format!("data:image/png;base64,{}", "A".repeat(RESPONSE_LIMIT + 4));
    let safe_image = "data:image/png;base64,AAAA";
    let mut response = private_board();
    response["messages"] = json!([{"role":"user","content":PRIVATE_SENTINEL}]);
    response["hosts"] = json!({"private":PRIVATE_SENTINEL});
    response["canvas"]["objects"] = json!([
        {"id":"large-image","content_revision":1,"content":{"type":"image","title":"Large","src":oversized_image,"alt":"Synthetic"}},
        {"id":"safe-image","content_revision":1,"content":{"type":"image","title":"Small","src":safe_image,"alt":"Synthetic"}},
        {"id":"html-image","content_revision":1,"content":{"type":"image","title":"Unsafe","src":format!("data:text/html;base64,{PRIVATE_SENTINEL}"),"alt":"Synthetic"}},
        {"id":"source-table","content_revision":1,"content":{"type":"source_table","table":{"path":PRIVATE_SENTINEL}}},
        {"id":"source-skeleton","content_revision":1,"content":{"type":"source_skeleton","root":PRIVATE_SENTINEL}},
        {"id":"block","content_revision":1,"content":{"type":"block","state":{"html":PRIVATE_SENTINEL}}},
        {"id":"unknown","content_revision":1,"content":{"type":"html_resource","html":PRIVATE_SENTINEL}}
    ]);
    for chunked in [false, true] {
        let mut response = Reply::json(response.clone());
        assert!(response.body.len() > RESPONSE_LIMIT);
        assert!(response.body.len() < CANVAS_READ_LIMIT);
        response.chunked = chunked;
        let fixture = Fixture::start(response).await;
        let reply = fixture
            .access(true, false)
            .read(read(json!({"op":"canvas"})))
            .await;
        assert!(reply.ok, "chunked={chunked}: {reply:?}");
        let data = reply.data.unwrap();
        assert!(!data.to_string().contains(PRIVATE_SENTINEL));
        assert!(data.get("messages").is_none());
        assert!(data.get("hosts").is_none());
        let objects = data["canvas"]["objects"].as_array().unwrap();
        assert_eq!(objects[0]["content"]["src"], "");
        assert_eq!(objects[1]["content"]["src"], safe_image);
        assert_eq!(objects[2]["content"]["src"], "");
        for (index, kind) in [
            (3, "source_table"),
            (4, "source_skeleton"),
            (5, "block"),
            (6, "unsupported"),
        ] {
            assert_eq!(objects[index]["content"], json!({"type":kind}));
        }
        assert_eq!(fixture.calls().len(), 1);
    }
}
