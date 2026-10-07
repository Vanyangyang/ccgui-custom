use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

pub fn identity(name: &str) -> Identity {
    Identity {
        path: format!("G:\\synthetic\\{name}"),
        sha256: "a".repeat(64),
        sid: "S-1-5-21-1".into(),
        file_id: "00000001-00000000-00000002".into(),
    }
}
pub struct Mock {
    pub local: LocalIdentity,
    pub server: Identity,
    pub calls: Mutex<Vec<Value>>,
    pub grant: AtomicBool,
    pub revoke_after_save: AtomicBool,
    pub bad_stamp: AtomicBool,
    pub generation: std::sync::atomic::AtomicU64,
    pub epoch: Mutex<String>,
    pub result: Mutex<Value>,
    pub receipt: Mutex<String>,
    pub fail_save: AtomicBool,
    pub save_reply: Mutex<Option<Vec<u8>>>,
    pub save_gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
}
impl Mock {
    pub fn new(result: Value) -> Arc<Self> {
        Arc::new(Self {
            local: LocalIdentity {
                identity: identity("ccgui-next.exe"),
                pid: 101,
                birth: 134_000_000_000_000_123,
            },
            server: identity("spellcast.exe"),
            calls: Mutex::new(vec![]),
            grant: AtomicBool::new(true),
            revoke_after_save: AtomicBool::new(false),
            bad_stamp: AtomicBool::new(false),
            generation: std::sync::atomic::AtomicU64::new(1),
            epoch: Mutex::new("epoch-1".into()),
            result: Mutex::new(result),
            receipt: Mutex::new("committed".into()),
            fail_save: AtomicBool::new(false),
            save_reply: Mutex::new(None),
            save_gate: Mutex::new(None),
        })
    }
    fn status(&self) -> Value {
        json!({"server_epoch":*self.epoch.lock().unwrap(),"process_stamp":if self.bad_stamp.load(Ordering::SeqCst) { "wrong".into() } else { self.local.stamp() }, "identity":self.local.identity,
            "grant":{"id":"grant-1","identity":self.local.identity,"scopes":{"records":true,"sigil_drafts":true,"sigil_claims":true,"sigil_run":true},"state":if self.grant.load(Ordering::SeqCst) {"approved"} else {"revoked"},"revision":self.generation.load(Ordering::SeqCst),"generation":self.generation.load(Ordering::SeqCst),"approved_at_ms":1,"updated_at_ms":2},"granted":self.grant.load(Ordering::SeqCst)})
    }
}
impl Transport for Mock {
    fn local_identity(&self) -> IdentityFuture<'_> {
        Box::pin(async {
            Ok(LocalLease {
                local: self.local.clone(),
                _held: None,
            })
        })
    }
    fn exchange<'a>(
        &'a self,
        expected: &'a Identity,
        bytes: Vec<u8>,
        guard: &'a (dyn Fn() -> bool + Send + Sync),
    ) -> ExchangeFuture<'a> {
        Box::pin(async move {
            if expected != &self.server {
                return Err(Failure::known("identity_changed"));
            }
            if !guard() {
                return Err(Failure::known("device_unauthorized"));
            }
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            self.calls.lock().unwrap().push(request.clone());
            let data = match request["op"].as_str().unwrap() {
                "status" => self.status(),
                "save" => {
                    assert_eq!(
                        request["session"]["generation"],
                        self.generation.load(Ordering::SeqCst)
                    );
                    let gate = self.save_gate.lock().unwrap().clone();
                    if let Some(gate) = gate {
                        gate.notified().await;
                    }
                    if let Some(reply) = self.save_reply.lock().unwrap().clone() {
                        return Ok(reply);
                    }
                    assert_eq!(request["session"]["process_stamp"], self.local.stamp());
                    assert_eq!(
                        request["session"]["server_epoch"],
                        *self.epoch.lock().unwrap()
                    );
                    assert_eq!(request["session"]["grant_id"], "grant-1");
                    if self.fail_save.load(Ordering::SeqCst) {
                        return Err(Failure::unknown("timeout"));
                    }
                    if self.revoke_after_save.load(Ordering::SeqCst) {
                        self.grant.store(false, Ordering::SeqCst);
                    }
                    self.result.lock().unwrap().clone()
                }
                "receipt" => {
                    let state = self.receipt.lock().unwrap().clone();
                    if state == "committed" {
                        json!({"request_id":request["request_id"],"state":state,"result":*self.result.lock().unwrap()})
                    } else {
                        json!({"request_id":request["request_id"],"state":state})
                    }
                }
                _ => panic!("unexpected operation"),
            };
            Ok(serde_json::to_vec(&json!({"protocol":1,"ok":true,"data":data})).unwrap())
        })
    }
}

async fn wait_save(mock: &Mock) {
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
}

#[tokio::test]
async fn queued_device_reapproval_and_unpin_repin_never_revive_old_work() {
    for pin_changed in [false, true] {
        let mock = Mock::new(json!({"private":"must not escape"}));
        let client = Arc::new(ClientWrite::fixture(
            Some(mock.server.clone()),
            mock.clone(),
        ));
        let slots = client.slots.acquire_many(8).await.unwrap();
        let approval = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let queued_client = client.clone();
        let queued_approval = approval.clone();
        let task = tokio::spawn(async move {
            queued_client
                .operation("save", "queued", "records", Some(json!({})), &|| {
                    queued_approval.load(Ordering::SeqCst) == 1
                })
                .await
        });
        tokio::task::yield_now().await;
        if pin_changed {
            client.pin_generation.fetch_add(2, Ordering::SeqCst);
        } else {
            approval.store(2, Ordering::SeqCst);
        }
        drop(slots);
        assert_eq!(task.await.unwrap().unwrap_err().code, "device_unauthorized");
        assert!(mock.calls.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn response_is_withheld_after_device_revoke_or_grant_generation_change() {
    for device_revoked in [false, true] {
        let mock = Mock::new(json!({"private":"saved content"}));
        let gate = Arc::new(tokio::sync::Notify::new());
        *mock.save_gate.lock().unwrap() = Some(gate.clone());
        let client = Arc::new(ClientWrite::fixture(
            Some(mock.server.clone()),
            mock.clone(),
        ));
        let approved = Arc::new(AtomicBool::new(true));
        let task_client = client.clone();
        let task_approved = approved.clone();
        let task = tokio::spawn(async move {
            task_client
                .operation("save", "inflight", "records", Some(json!({})), &|| {
                    task_approved.load(Ordering::SeqCst)
                })
                .await
        });
        wait_save(&mock).await;
        if device_revoked {
            approved.store(false, Ordering::SeqCst);
        } else {
            mock.generation.store(2, Ordering::SeqCst);
        }
        gate.notify_one();
        let error = task.await.unwrap().unwrap_err();
        assert!(error.unknown);
        assert_eq!(
            error.code,
            if device_revoked {
                "device_unauthorized"
            } else {
                "stale_session"
            }
        );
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
}

#[tokio::test(start_paused = true)]
async fn timeout_is_unknown_and_receipt_not_found_never_sends_another_save() {
    let mock = Mock::new(json!({}));
    *mock.save_gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    *mock.receipt.lock().unwrap() = "not_found".into();
    let client = ClientWrite::fixture(Some(mock.server.clone()), mock.clone());
    let started = tokio::time::Instant::now();
    let failure = client
        .operation("save", "original", "records", Some(json!({})), &|| true)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "timeout");
    assert!(failure.unknown);
    assert_eq!(tokio::time::Instant::now() - started, BUDGET);
    let receipt = client
        .operation("receipt", "original", "records", None, &|| true)
        .await
        .unwrap();
    assert_eq!(receipt["state"], "not_found");
    let calls = mock.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|r| r["op"] == "save").count(), 1);
    assert_eq!(
        calls.iter().find(|r| r["op"] == "receipt").unwrap()["request_id"],
        "original"
    );
}

#[tokio::test]
async fn wire_bounds_strict_reply_and_operation_shape_are_fail_closed() {
    let mock = Mock::new(json!({}));
    let client = ClientWrite::fixture(Some(mock.server.clone()), mock.clone());
    for (op, change) in [
        ("run", Some(json!({}))),
        ("save", None),
        ("receipt", Some(json!({}))),
    ] {
        assert_eq!(
            client
                .operation(op, "req", "records", change, &|| true)
                .await
                .unwrap_err()
                .code,
            "invalid_request"
        );
    }
    let failure = client
        .operation(
            "save",
            "req",
            "records",
            Some(json!({"large":"x".repeat(REQUEST_LIMIT)})),
            &|| true,
        )
        .await
        .unwrap_err();
    assert_eq!(failure.code, "invalid_request");
    assert!(!failure.unknown);
    assert!(mock.calls.lock().unwrap().iter().all(|r| r["op"] != "save"));
    for response in [
        json!({"protocol":2,"ok":true,"data":{}}),
        json!({"protocol":1,"ok":true,"data":{},"error":{"code":"conflict","outcome_unknown":false}}),
        json!({"protocol":1,"ok":true,"data":{},"unexpected":1}),
    ] {
        *mock.save_reply.lock().unwrap() = Some(serde_json::to_vec(&response).unwrap());
        let failure = client
            .operation("save", "req", "records", Some(json!({})), &|| true)
            .await
            .unwrap_err();
        assert_eq!(failure.code, "invalid_response");
        assert!(failure.unknown);
    }
}
#[tokio::test]
async fn no_pin_no_grant_and_kernel_mismatch_never_send_save() {
    let mock = Mock::new(json!({}));
    let unpinned = ClientWrite::fixture(None, mock.clone());
    assert_eq!(
        unpinned
            .operation("save", "req", "records", Some(json!({})), &|| true)
            .await
            .unwrap_err()
            .code,
        "pin_required"
    );
    assert!(mock.calls.lock().unwrap().is_empty());
    let mut wrong = mock.server.clone();
    wrong.file_id.push('0');
    let client = ClientWrite::fixture(Some(wrong), mock.clone());
    assert_eq!(
        client
            .operation("save", "req", "records", Some(json!({})), &|| true)
            .await
            .unwrap_err()
            .code,
        "identity_changed"
    );
    assert!(mock.calls.lock().unwrap().is_empty());
    let client = ClientWrite::fixture(Some(mock.server.clone()), mock.clone());
    mock.grant.store(false, Ordering::SeqCst);
    assert_eq!(
        client
            .operation("save", "req", "records", Some(json!({})), &|| true)
            .await
            .unwrap_err()
            .code,
        "revoked"
    );
    assert!(mock
        .calls
        .lock()
        .unwrap()
        .iter()
        .all(|r| r["op"] == "status"));
}
#[tokio::test]
async fn exact_process_stamp_and_post_save_revoke_are_fail_closed() {
    let mock = Mock::new(json!({"committed":true}));
    let client = ClientWrite::fixture(Some(mock.server.clone()), mock.clone());
    mock.bad_stamp.store(true, Ordering::SeqCst);
    assert_eq!(
        client
            .operation("save", "req", "records", Some(json!({})), &|| true)
            .await
            .unwrap_err()
            .code,
        "identity_changed"
    );
    mock.bad_stamp.store(false, Ordering::SeqCst);
    mock.revoke_after_save.store(true, Ordering::SeqCst);
    let error = client
        .operation("save", "req", "records", Some(json!({})), &|| true)
        .await
        .unwrap_err();
    assert_eq!(error.code, "revoked");
    assert!(error.unknown);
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
#[test]
fn process_stamp_preserves_filetime_and_rejects_pid_reuse_or_image_change() {
    let local = Mock::new(json!({})).local.clone();
    assert_eq!(local.stamp().len(), 64);
    // Independent Node SHA-256 fixture using the frozen upstream JSON order and
    // a decimal FILETIME string; never rounded through JavaScript Number.
    assert_eq!(
        local.stamp(),
        "1faca57ce8a45aa27a545f581b30247b7b0b771011d02942ed7fb3067d3dff55"
    );
    let mut changed = local.clone();
    changed.birth += 1;
    assert_ne!(local.stamp(), changed.stamp());
    changed = local.clone();
    changed.pid += 1;
    assert_ne!(local.stamp(), changed.stamp());
    changed = local.clone();
    changed.identity.sha256 = "b".repeat(64);
    assert_ne!(local.stamp(), changed.stamp());
    changed = local.clone();
    changed.identity.file_id.push('0');
    assert_ne!(local.stamp(), changed.stamp());
}
#[tokio::test]
async fn codec_rejects_zero_oversize_truncation_and_non_utf8() {
    use tokio::io::AsyncWriteExt;
    for bytes in [
        0u32.to_le_bytes().to_vec(),
        ((REPLY_LIMIT + 1) as u32).to_le_bytes().to_vec(),
        vec![5, 0, 0],
        vec![5, 0, 0, 0, 1, 2],
    ] {
        let (mut writer, mut reader) = tokio::io::duplex(32);
        writer.write_all(&bytes).await.unwrap();
        drop(writer);
        assert!(read_frame(&mut reader).await.is_err());
    }
    assert!(serde_json::from_slice::<Reply>(&[0xff]).is_err());
    for reply in [
        json!({"protocol":2,"ok":true,"data":{}}),
        json!({"protocol":1,"ok":true,"data":{},"window_key":"x"}),
    ] {
        if reply["protocol"] == 1 {
            assert!(serde_json::from_value::<Reply>(reply).is_err());
        }
    }
}
