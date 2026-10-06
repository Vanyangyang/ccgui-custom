use super::*;

// Entirely synthetic: preserves only the upstream legacy-zero structure, never
// IDs, text, layout, images, messages or context copied from the live board.
fn legacy_board() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../tests/fixtures/spellcast/legacy-global-canvas.json"
    ))
    .unwrap()
}

#[tokio::test]
async fn readable_legacy_zero_does_not_change_the_existing_annotation_write_guard() {
    let fixture = Fixture::start(Reply::json(legacy_board())).await;
    let access = fixture.access(true, false);
    let request = mutation(
        json!({"op":"canvas_batch","requestId":"synthetic-zero-annotation","reads":[],"operations":[{"op":"annotate","id":"synthetic-note","expected_revision":0,"anchor":{"object_id":"legacy-node-object","content_revision":0},"text":"Synthetic note"}]}),
    );
    let reply = access.mutate(request).await;
    assert_eq!(code(&reply), "invalid_request");
    assert!(fixture.calls().is_empty());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

async fn canvas_reply(board: Value) -> ApiReply {
    let fixture = Fixture::start(Reply::json(board)).await;
    fixture
        .access(true, false)
        .read(read(json!({"op":"canvas"})))
        .await
}

#[tokio::test]
async fn reads_legacy_global_canvas_zero_revisions_without_rebasing_or_omitting() {
    let fixture = legacy_board();
    assert!(fixture["canvas"]["objects"]
        .as_array()
        .unwrap()
        .iter()
        .all(|object| object.get("project_id").is_none()));
    let reply = canvas_reply(fixture).await;
    assert!(
        reply.ok,
        "valid global node/reply zero revisions must be readable: {reply:?}"
    );
    let data = reply.data.unwrap();
    assert_eq!(data["canvas"]["objects"].as_array().unwrap().len(), 3);
    assert_eq!(data["canvas"]["objects"][0]["content_revision"], 0);
    assert_eq!(data["canvas"]["objects"][1]["content_revision"], 0);
    assert_eq!(data["nodes"][0]["revision"], 0);
    assert_eq!(data["replies"][0]["revision"], 0);
    assert_eq!(data["nodes"][0]["body"], "Synthetic node body");
}

#[tokio::test]
async fn zero_legacy_revision_requires_the_exact_existing_reference_and_revision() {
    for legacy_reply in [false, true] {
        for wrong_revision in [false, true] {
            let mut fixture = legacy_board();
            let field = if legacy_reply { "replies" } else { "nodes" };
            if wrong_revision {
                fixture[field][0]["revision"] = json!(1);
            } else {
                fixture[field] = json!([]);
            }
            let reply = canvas_reply(fixture).await;
            assert_eq!(code(&reply), "invalid_response");
            assert!(reply.data.is_none());
        }
    }
}

#[tokio::test]
async fn zero_native_and_unsupported_content_revisions_are_still_rejected() {
    for content in [
        json!({"type":"text","title":"Synthetic","text":"Synthetic"}),
        json!({"type":"shape","title":"Synthetic","shape":"rect","fill":"#fff","text":""}),
        json!({"type":"image","title":"Synthetic","src":"data:image/png;base64,AAAA","alt":""}),
        json!({"type":"work_record","project_id":PROJECT,"record_id":"synthetic-record"}),
        json!({"type":"sigil","sigil_id":"synthetic-sigil"}),
        json!({"type":"source_table"}),
        json!({"type":"source_skeleton"}),
        json!({"type":"block"}),
        json!({"type":"future_kind"}),
    ] {
        let mut fixture = legacy_board();
        fixture["canvas"]["objects"][2]["content_revision"] = json!(0);
        fixture["canvas"]["objects"][2]["content"] = content;
        let reply = canvas_reply(fixture).await;
        assert_eq!(code(&reply), "invalid_response");
        assert!(reply.data.is_none());
    }
}

#[tokio::test]
async fn legacy_compatibility_keeps_missing_null_negative_and_wrong_type_schema_rejections() {
    for revision in [Value::Null, json!(-1), json!(0.5), json!("0")] {
        let mut fixture = legacy_board();
        fixture["canvas"]["objects"][0]["content_revision"] = revision;
        let reply = canvas_reply(fixture).await;
        assert_eq!(code(&reply), "invalid_response");
        assert!(reply.data.is_none());
    }
    let mut fixture = legacy_board();
    fixture["canvas"]["objects"][0]
        .as_object_mut()
        .unwrap()
        .remove("content_revision");
    assert_eq!(code(&canvas_reply(fixture).await), "invalid_response");
}

#[tokio::test]
async fn legacy_compatibility_preserves_duplicate_and_invalid_identity_rejections() {
    for field in ["objects", "items"] {
        let mut fixture = legacy_board();
        let duplicate = fixture["canvas"][field][0].clone();
        fixture["canvas"][field]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert_eq!(code(&canvas_reply(fixture).await), "invalid_response");
    }
    for field in ["nodes", "replies"] {
        let mut fixture = legacy_board();
        let duplicate = fixture[field][0].clone();
        fixture[field].as_array_mut().unwrap().push(duplicate);
        assert_eq!(code(&canvas_reply(fixture).await), "invalid_response");
    }
    let mut fixture = legacy_board();
    fixture["canvas"]["objects"][0]["id"] = json!("invalid/path");
    assert_eq!(code(&canvas_reply(fixture).await), "invalid_response");
}

#[tokio::test]
async fn legacy_compatibility_does_not_release_private_subtrees_or_enable_html() {
    let mut fixture = legacy_board();
    fixture["messages"] = json!([{"content":"synthetic-private"}]);
    fixture["nodes"][0]["captured_context"] = json!({"text":"synthetic-private"});
    fixture["replies"][0]["source_id"] = json!("synthetic-private");
    fixture["replies"][0]["blocks"].as_array_mut().unwrap().push(json!({"type":"artifact","id":"synthetic-artifact","html":"synthetic-private","bundle_id":"synthetic-private"}));
    let reply = canvas_reply(fixture).await;
    assert!(reply.ok);
    assert!(!reply
        .data
        .unwrap()
        .to_string()
        .contains("synthetic-private"));
}
