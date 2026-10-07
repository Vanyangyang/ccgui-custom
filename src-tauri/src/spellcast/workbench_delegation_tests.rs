use super::*;
use crate::spellcast::client_write::{tests::Mock, ClientWrite};
use std::sync::atomic::Ordering;

fn delegated(fixture: &Fixture, mock: &Arc<Mock>) -> WorkbenchAccess {
    let mut access = fixture.access(true, false);
    access.client_write = ClientWrite::fixture(Some(mock.server.clone()), mock.clone());
    access
}

#[tokio::test]
async fn device_namespaces_isolate_same_request_id_and_hide_other_devices_receipts() {
    let fixture = Fixture::start(Reply::json(json!({}))).await;
    let mock = Mock::new(json!({"record":record(),"replayed":false}));
    let access = delegated(&fixture, &mock);
    assert!(
        access
            .mutate_device_authorized(mutation(record_put()), "device-a", || true)
            .await
            .ok
    );
    let foreign = access
        .read_device_authorized(
            WorkbenchRead::MutationStatus {
                request_id: "record-put".into(),
            },
            "device-b",
            || true,
        )
        .await;
    assert_eq!(code(&foreign), "not_found");
    assert!(foreign.data.is_none());
    assert!(
        access
            .mutate_device_authorized(mutation(record_put()), "device-b", || true)
            .await
            .ok
    );
    let calls = mock.calls.lock().unwrap();
    let saves: Vec<_> = calls.iter().filter(|r| r["op"] == "save").collect();
    assert_eq!(saves.len(), 2);
    assert_ne!(saves[0]["request_id"], saves[1]["request_id"]);
    assert_eq!(
        saves[0]["request_id"],
        delegated_request_id("device-a", "record-put")
    );
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn lost_reply_survives_reload_not_found_and_revocation_without_resending() {
    let fixture = Fixture::start(Reply::json(json!({}))).await;
    let mock = Mock::new(json!({"record":record(),"replayed":false}));
    mock.fail_save.store(true, Ordering::SeqCst);
    let access = delegated(&fixture, &mock);
    let failed = access
        .mutate_device_authorized(mutation(record_put()), "device-a", || true)
        .await;
    assert!(failed.error.unwrap().outcome_unknown);
    drop(access);
    let access = delegated(&fixture, &mock);
    *mock.receipt.lock().unwrap() = "not_found".into();
    let status = || WorkbenchRead::MutationStatus {
        request_id: "record-put".into(),
    };
    assert_eq!(
        code(
            &access
                .read_device_authorized(status(), "device-a", || true)
                .await
        ),
        "outcome_unknown"
    );
    assert!(
        access
            .receipt_device("record-put", "device-a")
            .unwrap()
            .unwrap()
            .error
            .unwrap()
            .outcome_unknown
    );
    let replay = access
        .mutate_device_authorized(mutation(record_put()), "device-a", || true)
        .await;
    assert!(replay.error.unwrap().outcome_unknown);
    *mock.receipt.lock().unwrap() = "committed".into();
    mock.fail_save.store(false, Ordering::SeqCst);
    assert!(
        access
            .read_device_authorized(status(), "device-a", || true)
            .await
            .ok
    );
    mock.grant.store(false, Ordering::SeqCst);
    let revoked = access
        .mutate_device_authorized(mutation(record_put()), "device-a", || true)
        .await;
    assert_eq!(code(&revoked), "revoked");
    assert!(revoked.data.is_none());
    let calls = mock.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|r| r["op"] == "save").count(), 1);
    assert!(calls
        .iter()
        .filter(|r| r["op"] == "receipt")
        .all(|r| r["request_id"] == delegated_request_id("device-a", "record-put")));
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn fixed_card_and_draft_revision_mismatch_remain_unknown() {
    let fixture = Fixture::start(Reply::json(json!({}))).await;
    for (index, card) in ["wrong-card", "sigil-draft-1"].iter().enumerate() {
        let mock = Mock::new(
            json!({"sigil_id":"draft-1","sigil":sigil_revision(if index==0 {1} else {9}),"created":true,"card_id":card,"replayed":false}),
        );
        let access = delegated(&fixture, &mock);
        let reply = access.mutate(mutation(json!({"op":"sigil_create","requestId":format!("bad-{index}"),"plan":{"title":"Synthetic"}}))).await;
        assert_eq!(code(&reply), "invalid_response");
        assert!(reply.error.unwrap().outcome_unknown);
    }
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn close_reopen_during_a_save_withholds_content_and_leaves_one_reservation() {
    let fixture = Fixture::start(Reply::json(json!({}))).await;
    let mock = Mock::new(json!({"record":record(),"replayed":false}));
    let gate = Arc::new(tokio::sync::Notify::new());
    *mock.save_gate.lock().unwrap() = Some(gate.clone());
    let mut access = delegated(&fixture, &mock);
    access.connection = crate::spellcast::connection::ConnectionPolicy::Persistent {
        path: fixture.scratch.join("settings.json"),
        legacy: None,
    };
    let access = Arc::new(access);
    access.connection.set(true, || true).unwrap();
    let captured = access.connection_generation();
    let task_access = access.clone();
    let task = tokio::spawn(async move {
        task_access
            .mutate_device_authorized(mutation(record_put()), "device-a", || true)
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if mock.calls.lock().unwrap().iter().any(|r| r["op"] == "save") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    access.connection.set(false, || true).unwrap();
    access.connection.set(true, || true).unwrap();
    assert!(!access.connection_generation_matches(&captured));
    gate.notify_one();
    let reply = task.await.unwrap();
    assert!(reply.data.is_none());
    assert!(reply.error.unwrap().outcome_unknown);
    assert_eq!(
        mock.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "save")
            .count(),
        1
    );
}
