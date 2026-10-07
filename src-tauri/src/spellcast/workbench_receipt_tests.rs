//! Synthetic loopback responses only: never contact the user's Canvas service.
use super::*;

fn oversized_canvas_reply(request_id: &str, chunked: bool) -> Reply {
    // A legacy server ignores the receipt query and sends its full board after
    // committing. Both fixed-size and chunked oversized responses stay unknown.
    let body = json!({"result": canvas_result(request_id, "applied"),
        "board": {"messages": [{"private": "x".repeat(RESPONSE_LIMIT)}]}});
    let mut reply = Reply::json(body);
    assert!(reply.body.len() > RESPONSE_LIMIT);
    reply.chunked = chunked;
    reply
}

#[tokio::test]
async fn oversized_canvas_receipt_stays_unknown_across_reopen_without_resending() {
    for chunked in [false, true] {
        let request_id = "oversized-canvas";
        let fixture = Fixture::start(oversized_canvas_reply(request_id, chunked)).await;
        let access = fixture.access(true, false);
        let reply = access.mutate(mutation(canvas_batch(request_id))).await;
        assert_eq!(code(&reply), "response_too_large");
        let error = reply.error.as_ref().unwrap();
        assert!(error.outcome_unknown);
        assert!(!error.retryable);
        assert_eq!(error.request_id.as_deref(), Some(request_id));
        assert_eq!(fixture.calls().len(), 1);
        assert_eq!(
            fixture.calls()[0].path,
            "/api/canvas/batch?response=receipt"
        );
        assert_eq!(fixture.calls()[0].method, "POST");

        let conn = Connection::open(fixture.scratch.join("requests.sqlite3")).unwrap();
        let stored: (String, String) = conn
            .query_row(
                "SELECT state,result_json FROM spellcast_web_requests_v2 WHERE request_id=?1",
                [request_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored.0, "unknown");
        assert!(stored.1.len() < 1024);
        assert!(!stored.1.contains("private"));
        drop(conn);
        drop(access);

        let reopened = fixture.access(true, false);
        let receipt = reopened
            .read(read(json!({"op":"mutation_status","requestId":request_id})))
            .await;
        assert_eq!(code(&receipt), "outcome_unknown");
        assert!(receipt.error.unwrap().outcome_unknown);
        assert_eq!(
            code(&reopened.mutate(mutation(canvas_batch(request_id))).await),
            "outcome_unknown"
        );
        let mut changed = canvas_batch(request_id);
        changed["operations"][0]["content"]["text"] = json!("Different synthetic text");
        assert_eq!(
            code(&reopened.mutate(mutation(changed)).await),
            "request_id_conflict"
        );
        assert_eq!(
            fixture.calls().len(),
            1,
            "receipt queries and retries must not send another write"
        );
    }
}

#[tokio::test]
async fn cancelled_canvas_response_keeps_durable_pending_after_mock_accepts_write() {
    let request_id = "cancelled-canvas";
    let mut reply = oversized_canvas_reply(request_id, true);
    reply.gate = Some(Arc::new(tokio::sync::Notify::new()));
    let fixture = Fixture::start(reply).await;
    let access = Arc::new(fixture.access(true, false));
    let task_access = access.clone();
    let task =
        tokio::spawn(async move { task_access.mutate(mutation(canvas_batch(request_id))).await });
    tokio::time::timeout(Duration::from_secs(3), async {
        while fixture.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("mock must accept the request before cancellation");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    drop(access);

    let conn = Connection::open(fixture.scratch.join("requests.sqlite3")).unwrap();
    let stored: (String, Option<String>) = conn
        .query_row(
            "SELECT state,result_json FROM spellcast_web_requests_v2 WHERE request_id=?1",
            [request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, ("pending".into(), None));
    drop(conn);
    let reopened = fixture.access(true, false);
    assert_eq!(
        code(
            &reopened
                .read(read(json!({"op":"mutation_status","requestId":request_id})))
                .await
        ),
        "outcome_unknown"
    );
    assert_eq!(
        code(&reopened.mutate(mutation(canvas_batch(request_id))).await),
        "outcome_unknown"
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn compact_canvas_receipt_without_board_is_validated_and_cached() {
    // The upstream's opt-in response is the bare CanvasBatchResult.
    let request_id = "compact-canvas";
    let body = canvas_result(request_id, "applied");
    let fixture = Fixture::start(Reply::json(body)).await;
    let access = fixture.access(true, false);
    let reply = access.mutate(mutation(canvas_batch(request_id))).await;
    assert!(reply.ok);
    assert_eq!(reply.data.as_ref().unwrap()["request_id"], request_id);
    let serialized = serde_json::to_value(&reply).unwrap();
    assert!(!serialized.to_string().contains("private"));
    drop(access);

    let reopened = fixture.access(true, false);
    let receipt = reopened
        .read(read(json!({"op":"mutation_status","requestId":request_id})))
        .await;
    assert_eq!(serde_json::to_value(receipt).unwrap(), serialized);
    let repeated = reopened.mutate(mutation(canvas_batch(request_id))).await;
    assert_eq!(serde_json::to_value(repeated).unwrap(), serialized);
    assert_eq!(fixture.calls().len(), 1);
    assert_eq!(
        fixture.calls()[0].path,
        "/api/canvas/batch?response=receipt"
    );
    assert!(fixture.calls()[0].body.get("response").is_none());
}

#[test]
fn canvas_receipt_status_and_target_states_follow_the_upstream_contract() {
    let request = mutation(canvas_batch("states"));
    for batch in ["applied", "proposed", "dismissed"] {
        for target in ["ready", "conflict", "invalid", "protected"] {
            let mut body = canvas_result("states", batch);
            body["targets"][0]["status"] = json!(target);
            let result = mutation_result(&request, &serde_json::to_vec(&body).unwrap());
            if batch == "applied" && target != "ready" {
                let error = result.unwrap_err();
                assert_eq!(error.code, "invalid_response");
                assert!(error.unknown);
            } else {
                let reply = result.unwrap();
                assert_eq!(reply.ok, batch == "applied");
                if batch != "applied" {
                    assert_eq!(code(&reply), "conflict");
                    assert!(!reply.error.unwrap().outcome_unknown);
                }
            }
        }
    }
}

#[test]
fn malformed_canvas_receipts_cannot_settle_the_write() {
    let request = mutation(canvas_batch("validate"));
    let valid = canvas_result("validate", "applied");
    let mut cases = Vec::new();
    let mut wrong_id = valid.clone();
    wrong_id["request_id"] = json!("another-request");
    cases.push(wrong_id);
    let mut wrong_status = valid.clone();
    wrong_status["status"] = json!("rejected"); // Not a CanvasBatchStatus variant.
    cases.push(wrong_status);
    for field in ["request_id", "status", "targets"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        cases.push(missing);
    }
    let mut empty = valid.clone();
    empty["targets"] = json!([]);
    cases.push(empty);
    let mut duplicate = valid.clone();
    duplicate["targets"]
        .as_array_mut()
        .unwrap()
        .push(valid["targets"][0].clone());
    cases.push(duplicate);
    for (field, value) in [
        ("id", "../private"),
        ("kind", "unknown"),
        ("status", "applied"),
    ] {
        let mut invalid = valid.clone();
        invalid["targets"][0][field] = json!(value);
        cases.push(invalid);
    }
    let mut missing_target = valid.clone();
    missing_target["targets"].as_array_mut().unwrap().pop();
    cases.push(missing_target);
    for body in cases {
        let error = mutation_result(&request, &serde_json::to_vec(&body).unwrap()).unwrap_err();
        assert_eq!(error.code, "invalid_response");
        assert!(error.unknown);
    }
    let mut request_with_read = canvas_batch("validate");
    request_with_read["reads"] = json!([{"kind":"content","id":"read-object","revision":1}]);
    let error = mutation_result(
        &mutation(request_with_read),
        &serde_json::to_vec(&valid).unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_response");
    assert!(
        error.unknown,
        "a receipt missing a requested read target cannot confirm success"
    );
}

#[tokio::test]
async fn incompatible_canvas_server_never_causes_a_second_write() {
    for status in [200, 400] {
        let request_id = "legacy-canvas";
        let mut body = Reply::json(if status == 200 {
            json!({"result":canvas_result(request_id, "applied"),"board":{"private":true}})
        } else {
            json!({"error":"unsupported response option"})
        });
        body.status = status;
        let fixture = Fixture::start(body).await;
        let reply = fixture
            .access(true, false)
            .mutate(mutation(canvas_batch(request_id)))
            .await;
        assert_eq!(
            code(&reply),
            if status == 200 {
                "invalid_response"
            } else {
                "upstream"
            }
        );
        assert!(reply.error.unwrap().outcome_unknown);
        let reopened = fixture.access(true, false);
        let receipt = reopened
            .read(read(json!({"op":"mutation_status","requestId":request_id})))
            .await;
        assert_eq!(code(&receipt), "outcome_unknown");
        assert!(receipt.error.unwrap().outcome_unknown);
        assert_eq!(
            code(&reopened.mutate(mutation(canvas_batch(request_id))).await),
            "outcome_unknown"
        );
        assert_eq!(fixture.calls().len(), 1);
        assert_eq!(
            fixture.calls()[0].path,
            "/api/canvas/batch?response=receipt"
        );
    }
}
