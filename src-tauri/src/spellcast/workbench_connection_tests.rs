use super::*;
use crate::spellcast::connection::ConnectionPolicy;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn persistent(fixture: &Fixture, legacy: Option<bool>) -> WorkbenchAccess {
    let mut access = fixture.access(true, false);
    access.connection = ConnectionPolicy::Persistent {
        path: fixture.scratch.join("settings.json"),
        legacy,
    };
    access
}
fn settings(fixture: &Fixture, value: Value) {
    std::fs::write(
        fixture.scratch.join("settings.json"),
        serde_json::to_vec(&value).unwrap(),
    )
    .unwrap();
}
async fn called(fixture: &Fixture) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while fixture.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn default_connects_without_env_allowlist_or_write_credential_using_only_safe_get() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let access = persistent(&fixture, None);
    let reply = access.status_authorized(|| true).await;
    assert_eq!(
        reply.data.unwrap(),
        json!({"enabled":true,"connected":true,"environmentDisabled":false,"recordWriteAvailable":false,"sigilWriteAvailable":false,"sigilClaimAvailable":false,"sigilRunAvailable":false,"pinned":false,"writeState":"pin_required"})
    );
    assert_eq!(fixture.calls().len(), 1);
    assert_eq!(fixture.calls()[0].method, "GET");
    assert_eq!(fixture.calls()[0].path, "/api/projects");
    assert!(fixture.calls()[0].key.is_none());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

#[tokio::test]
async fn explicit_close_and_reopen_persist_without_changing_unrelated_settings() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    settings(
        &fixture,
        json!({"futurePreference":{"keep":true},"webAuthEnabled":true}),
    );
    let access = persistent(&fixture, None);
    let closed = access.set_enabled_authorized(false, || true).await;
    assert_eq!(closed.data.unwrap()["enabled"], false);
    assert!(fixture.calls().is_empty());
    let reopened = persistent(&fixture, Some(true));
    assert_eq!(reopened.info().data.unwrap()["enabled"], false);
    assert_eq!(
        reopened
            .set_enabled_authorized(true, || true)
            .await
            .data
            .unwrap()["connected"],
        true
    );
    let mut document: Value =
        serde_json::from_slice(&std::fs::read(fixture.scratch.join("settings.json")).unwrap())
            .unwrap();
    assert!(uuid::Uuid::parse_str(document["spellcastConnectionGeneration"].as_str().unwrap()).is_ok());
    document.as_object_mut().unwrap().remove("spellcastConnectionGeneration");
    assert_eq!(
        document,
        json!({"spellcastConnectionEnabled":true,"futurePreference":{"keep":true},"webAuthEnabled":true})
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn explicit_choices_win_over_legacy_env_and_missing_old_fields_default_on() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    for (stored, legacy, enabled, env_disabled) in [
        (None, None, true, false),
        (None, Some(true), true, false),
        (None, Some(false), false, true),
        (Some(false), Some(true), false, false),
        (Some(true), Some(false), true, false),
        (Some(false), None, false, false),
    ] {
        settings(
            &fixture,
            json!({"theme":"dark","spellcastConnectionEnabled":stored}),
        );
        let data = persistent(&fixture, legacy).info().data.unwrap();
        assert_eq!(data["enabled"], enabled);
        assert_eq!(data["environmentDisabled"], env_disabled);
    }
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn migration_keeps_legacy_off_durable_even_after_env_is_removed() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    settings(&fixture, json!({"unrelated":7}));
    persistent(&fixture, Some(false))
        .connection
        .migrate_legacy()
        .unwrap();
    assert_eq!(
        persistent(&fixture, None).info().data.unwrap()["enabled"],
        false
    );
    persistent(&fixture, Some(true))
        .connection
        .migrate_legacy()
        .unwrap();
    assert_eq!(
        persistent(&fixture, None).info().data.unwrap()["enabled"],
        false
    );
    let mut value: Value =
        serde_json::from_slice(&std::fs::read(fixture.scratch.join("settings.json")).unwrap())
            .unwrap();
    assert!(uuid::Uuid::parse_str(value["spellcastConnectionGeneration"].as_str().unwrap()).is_ok());
    value.as_object_mut().unwrap().remove("spellcastConnectionGeneration");
    assert_eq!(
        value,
        json!({"unrelated":7,"spellcastConnectionEnabled":false})
    );
}

#[tokio::test]
async fn invalid_settings_fail_closed_and_are_not_repaired_by_the_toggle() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let access = persistent(&fixture, None);
    for bytes in ["broken", "[]", "{\"spellcastConnectionEnabled\":\"false\"}"] {
        std::fs::write(fixture.scratch.join("settings.json"), bytes).unwrap();
        assert_eq!(
            code(&access.status_authorized(|| true).await),
            "invalid_config"
        );
        assert_eq!(
            code(&access.read(read(json!({"op":"projects"}))).await),
            "invalid_config"
        );
        assert_eq!(
            code(&access.set_enabled_authorized(true, || true).await),
            "invalid_config"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.scratch.join("settings.json")).unwrap(),
            bytes
        );
    }
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn missing_service_is_honest_and_reconnect_probes_without_execution() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let mut access = persistent(&fixture, None);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stopped = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    access.origin = Url::parse(&stopped).unwrap();
    let offline = access.status_authorized(|| true).await.data.unwrap();
    assert_eq!(offline["enabled"], true);
    assert_eq!(offline["connected"], false);
    assert_eq!(offline["connectionError"], "unavailable");
    access.origin = Url::parse(&fixture.origin).unwrap();
    assert_eq!(
        access.status_authorized(|| true).await.data.unwrap()["connected"],
        true
    );
    assert_eq!(fixture.calls().len(), 1);
    assert_eq!(fixture.calls()[0].method, "GET");
}

#[tokio::test]
async fn denied_device_cannot_read_write_probe_or_change_connection() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let access = persistent(&fixture, None);
    assert_eq!(
        code(&access.status_authorized(|| false).await),
        "device_unauthorized"
    );
    assert_eq!(
        code(&access.set_enabled_authorized(false, || false).await),
        "device_unauthorized"
    );
    assert_eq!(
        code(
            &access
                .read_authorized(read(json!({"op":"projects"})), || false)
                .await
        ),
        "device_unauthorized"
    );
    assert_eq!(
        code(
            &access
                .mutate_authorized(mutation(bubble("denied")), || false)
                .await
        ),
        "device_unauthorized"
    );
    assert!(access.legacy_status_authorized(|| false).await.is_err());
    assert!(fixture.calls().is_empty());
    assert!(!fixture.scratch.join("settings.json").exists());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

#[tokio::test]
async fn close_rejects_legacy_reads_and_writes_without_network_or_new_receipts() {
    let fixture = Fixture::start(Reply::json(json!([]))).await;
    let access = persistent(&fixture, None);
    access.connection.set(false, || true).unwrap();
    assert_eq!(
        code(&access.read(read(json!({"op":"projects"}))).await),
        "disabled"
    );
    assert_eq!(
        code(&access.mutate(mutation(bubble("closed"))).await),
        "disabled"
    );
    assert!(
        !access
            .legacy_status_authorized(|| true)
            .await
            .unwrap()
            .enabled
    );
    let checks = AtomicUsize::new(0);
    assert_eq!(
        access
            .legacy_status_authorized(|| checks.fetch_add(1, Ordering::SeqCst) == 0)
            .await
            .unwrap_err(),
        "[spellcast:device_unauthorized]"
    );
    let request = serde_json::from_value(json!({"projectId":OTHER,"view":"records"})).unwrap();
    assert_eq!(
        access
            .legacy_query_authorized(request, || true)
            .await
            .unwrap_err(),
        "[spellcast:disabled]"
    );
    assert!(fixture.calls().is_empty());
    assert!(!fixture.scratch.join("requests.sqlite3").exists());
}

#[tokio::test]
async fn legacy_status_and_queries_share_all_project_scope_without_allowlist() {
    let fixture = Fixture::start(Reply::json(
        json!([{ "id":OTHER,"name":"Other","revision":1,"archived":false }]),
    ))
    .await;
    let access = persistent(&fixture, None);
    let info = access.legacy_status_authorized(|| true).await.unwrap();
    assert_eq!(info.projects.len(), 1);
    assert_eq!(info.projects[0].project_id, OTHER);
    let mut other_record = record();
    other_record["project_id"] = json!(OTHER);
    let records = Fixture::start(Reply::json(json!([other_record]))).await;
    let request = serde_json::from_value(json!({"projectId":OTHER,"view":"records"})).unwrap();
    let result = persistent(&records, None)
        .legacy_query_authorized(request, || true)
        .await
        .unwrap();
    assert_eq!(result["view"], "records");
    assert_eq!(result["records"][0]["project_id"], OTHER);
    assert!(result["records"][0].get("updated_by").is_none());
}

#[tokio::test]
async fn in_flight_read_and_status_do_not_release_contents_after_close_or_revocation() {
    for status in [false, true] {
        for revoke in [false, true] {
            let gate = Arc::new(tokio::sync::Notify::new());
            let mut reply = Reply::json(json!([{
                "id": PROJECT,
                "name": "Private project contents must not be released",
                "revision": 1,
                "archived": false
            }]));
            reply.gate = Some(gate.clone());
            let fixture = Fixture::start(reply).await;
            let access = Arc::new(persistent(&fixture, None));
            let approved = Arc::new(AtomicBool::new(true));
            let worker = access.clone();
            let grant = approved.clone();
            let task = tokio::spawn(async move {
                if status {
                    worker
                        .status_authorized(|| grant.load(Ordering::SeqCst))
                        .await
                } else {
                    worker
                        .read_authorized(read(json!({"op":"projects"})), || {
                            grant.load(Ordering::SeqCst)
                        })
                        .await
                }
            });
            called(&fixture).await;
            if revoke {
                approved.store(false, Ordering::SeqCst);
            } else {
                access.connection.set(false, || true).unwrap();
            }
            gate.notify_one();
            let reply = task.await.unwrap();
            // A status request that began while connected is subject to the
            // same final authorization guard as reads, including connection
            // closure while the service response was in flight.
            assert_eq!(
                serde_json::to_value(&reply).unwrap(),
                json!({"ok":false,"error":{
                    "code": if revoke { "device_unauthorized" } else { "disabled" },
                    "retryable":false,
                    "outcomeUnknown":false
                }})
            );
            assert!(reply.data.is_none());
            assert_eq!(fixture.calls().len(), 1);
            assert_eq!(fixture.calls()[0].method, "GET");
            assert_eq!(fixture.calls()[0].path, "/api/projects");
        }
    }
}

#[tokio::test]
async fn close_while_write_is_queued_rejects_it_and_keeps_sent_result_durable() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut reply = Reply::json(bubble_result());
    reply.gate = Some(gate.clone());
    let fixture = Fixture::start(reply).await;
    let access = Arc::new(persistent(&fixture, None));
    let first_access = access.clone();
    let first = tokio::spawn(async move {
        first_access
            .mutate(mutation(bubble("sent-before-close")))
            .await
    });
    called(&fixture).await;
    let queued_access = access.clone();
    let queued = tokio::spawn(async move {
        queued_access
            .mutate(mutation(bubble("queued-at-close")))
            .await
    });
    access.connection.set(false, || true).unwrap();
    gate.notify_one();
    let sent = first.await.unwrap();
    assert_eq!(code(&sent), "disabled");
    assert!(sent.error.unwrap().outcome_unknown);
    assert_eq!(code(&queued.await.unwrap()), "disabled");
    assert!(access.receipt("sent-before-close").unwrap().unwrap().ok);
    assert!(access.receipt("queued-at-close").unwrap().is_none());
    access.connection.set(true, || true).unwrap();
    assert!(
        access
            .mutate(mutation(bubble("sent-before-close")))
            .await
            .ok
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn close_after_reservation_prevents_post_and_finishes_a_known_rejection() {
    let fixture = Fixture::start(Reply::json(bubble_result())).await;
    let access = persistent(&fixture, None);
    let checks = AtomicUsize::new(0);
    let reply = access
        .mutate_authorized(mutation(bubble("closed-at-reserve")), || {
            if checks.fetch_add(1, Ordering::SeqCst) == 2 {
                access.connection.set(false, || true).unwrap();
            }
            true
        })
        .await;
    assert_eq!(code(&reply), "disabled");
    assert!(!reply.error.unwrap().outcome_unknown);
    assert_eq!(
        code(&access.receipt("closed-at-reserve").unwrap().unwrap()),
        "disabled"
    );
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn revoked_in_flight_write_has_unknown_client_outcome_but_recovers_receipt_without_post() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut reply = Reply::json(bubble_result());
    reply.gate = Some(gate.clone());
    let fixture = Fixture::start(reply).await;
    let access = Arc::new(persistent(&fixture, None));
    let grant = Arc::new(AtomicBool::new(true));
    let worker = access.clone();
    let approved = grant.clone();
    let task = tokio::spawn(async move {
        worker
            .mutate_authorized(mutation(bubble("revoked-in-flight")), || {
                approved.load(Ordering::SeqCst)
            })
            .await
    });
    called(&fixture).await;
    grant.store(false, Ordering::SeqCst);
    gate.notify_one();
    let reply = task.await.unwrap();
    assert_eq!(code(&reply), "device_unauthorized");
    assert!(reply.error.unwrap().outcome_unknown);
    assert_eq!(
        code(
            &access
                .read_authorized(
                    read(json!({"op":"mutation_status","requestId":"revoked-in-flight"})),
                    || false
                )
                .await
        ),
        "device_unauthorized"
    );
    assert!(
        access
            .read(read(
                json!({"op":"mutation_status","requestId":"revoked-in-flight"})
            ))
            .await
            .ok
    );
    assert!(
        access
            .mutate(mutation(bubble("revoked-in-flight")))
            .await
            .ok
    );
    assert_eq!(fixture.calls().len(), 1);
}

#[tokio::test]
async fn receipt_is_rechecked_before_release_and_never_discloses_after_revocation() {
    let fixture = Fixture::start(Reply::json(bubble_result())).await;
    let access = persistent(&fixture, None);
    assert!(access.mutate(mutation(bubble("receipt-gate"))).await.ok);
    let checks = AtomicUsize::new(0);
    let reply = access
        .read_authorized(
            read(json!({"op":"mutation_status","requestId":"receipt-gate"})),
            || checks.fetch_add(1, Ordering::SeqCst) == 0,
        )
        .await;
    assert_eq!(code(&reply), "device_unauthorized");
    assert!(reply.data.is_none());
    assert!(reply.error.unwrap().outcome_unknown);
    assert!(access.receipt("receipt-gate").unwrap().unwrap().ok);
    assert_eq!(fixture.calls().len(), 1);
}
