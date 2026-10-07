//! Frozen Spellcast ClientWrite v1. Public correlation fields are never credentials.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

pub const REQUEST_LIMIT: usize = 1024 * 1024;
pub const REPLY_LIMIT: usize = 2 * 1024 * 1024;
pub const BUDGET: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub path: String,
    pub sha256: String,
    pub sid: String,
    pub file_id: String,
}
#[derive(Debug, Clone)]
pub struct LocalIdentity {
    pub identity: Identity,
    pub pid: u32,
    pub birth: u64,
}
impl LocalIdentity {
    pub fn stamp(&self) -> String {
        let key =
            digest(&json!([self.identity.sid, self.identity.path.to_lowercase()]).to_string());
        // Upstream 966f41d uses serde_json's sorted object map. CCGUI enables
        // preserve_order: explicitly sort the identity rather than trust feature unification.
        let identity = std::collections::BTreeMap::from([
            ("file_id", &self.identity.file_id),
            ("path", &self.identity.path),
            ("sha256", &self.identity.sha256),
            ("sid", &self.identity.sid),
        ]);
        digest(
            &serde_json::to_string(&(key, identity, self.pid, self.birth)).expect("fixed identity"),
        )
    }
}
fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

#[derive(Debug, Clone, Copy)]
pub struct Failure {
    pub code: &'static str,
    pub unknown: bool,
}
impl Failure {
    pub fn known(code: &'static str) -> Self {
        Self {
            code,
            unknown: false,
        }
    }
    pub fn unknown(code: &'static str) -> Self {
        Self {
            code,
            unknown: true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub server_epoch: String,
    pub process_stamp: String,
    pub grant_id: String,
    pub generation: u64,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scopes {
    pub records: bool,
    pub sigil_drafts: bool,
    #[serde(default)]
    pub sigil_claims: bool,
    #[serde(default)]
    pub sigil_run: bool,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    id: String,
    identity: Identity,
    scopes: Scopes,
    state: String,
    revision: u64,
    generation: u64,
    approved_at_ms: u64,
    updated_at_ms: u64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    server_epoch: String,
    process_stamp: String,
    identity: Identity,
    grant: Option<Grant>,
    granted: bool,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireError {
    code: String,
    outcome_unknown: bool,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    protocol: u32,
    ok: bool,
    data: Option<Value>,
    error: Option<WireError>,
}

pub type ExchangeFuture<'a> = Pin<Box<dyn Future<Output = Result<Vec<u8>, Failure>> + Send + 'a>>;
pub struct LocalLease {
    pub local: LocalIdentity,
    pub _held: Option<Box<dyn Send + Sync>>,
}
pub type IdentityFuture<'a> =
    Pin<Box<dyn Future<Output = Result<LocalLease, Failure>> + Send + 'a>>;
pub trait Transport: Send + Sync {
    fn local_identity(&self) -> IdentityFuture<'_>;
    // Implementations must verify the kernel server before sending even status,
    // retain process/image/pipe handles, and call the guard immediately before write.
    fn exchange<'a>(
        &'a self,
        expected: &'a Identity,
        bytes: Vec<u8>,
        guard: &'a (dyn Fn() -> bool + Send + Sync),
    ) -> ExchangeFuture<'a>;
}

pub struct ClientWrite {
    pin: parking_lot::RwLock<Option<Identity>>,
    pin_generation: std::sync::atomic::AtomicU64,
    transport: Arc<dyn Transport>,
    slots: tokio::sync::Semaphore,
}
impl ClientWrite {
    pub fn production() -> Self {
        #[cfg(not(test))]
        let pin = load_pin();
        #[cfg(test)]
        let pin = None; // Unit fixtures never inspect production pins.
        Self {
            pin: parking_lot::RwLock::new(pin),
            pin_generation: std::sync::atomic::AtomicU64::new(0),
            transport: Arc::new(NativeTransport),
            slots: tokio::sync::Semaphore::new(8),
        }
    }
    #[cfg(test)]
    pub fn fixture(pin: Option<Identity>, transport: Arc<dyn Transport>) -> Self {
        Self {
            pin: parking_lot::RwLock::new(pin),
            pin_generation: std::sync::atomic::AtomicU64::new(0),
            transport,
            slots: tokio::sync::Semaphore::new(8),
        }
    }
    pub fn is_pinned(&self) -> bool {
        self.pin.read().is_some()
    }
    pub fn pin_native(&self, identity: Identity) -> Result<(), Failure> {
        self.persist_pin(Some(identity))
    }
    pub fn unpin_native(&self) -> Result<(), Failure> {
        self.persist_pin(None)
    }
    fn persist_pin(&self, identity: Option<Identity>) -> Result<(), Failure> {
        let path = pin_path();
        let parent = path.parent().ok_or(Failure::known("invalid_config"))?;
        std::fs::create_dir_all(parent).map_err(|_| Failure::known("invalid_config"))?;
        let bytes =
            serde_json::to_string(&identity).map_err(|_| Failure::known("invalid_config"))?;
        let mut pin = self.pin.write();
        crate::settings::atomic_write(&path, &bytes)
            .map_err(|_| Failure::known("invalid_config"))?;
        *pin = identity;
        self.pin_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    async fn wire(
        &self,
        pin: &Identity,
        request: Value,
        guard: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, Failure> {
        if !guard() {
            return Err(Failure::known("device_unauthorized"));
        }
        if self.pin.read().as_ref() != Some(pin) {
            return Err(Failure::known("identity_changed"));
        }
        let bytes = serde_json::to_vec(&request).map_err(|_| Failure::known("invalid_request"))?;
        if bytes.is_empty() || bytes.len() > REQUEST_LIMIT {
            return Err(Failure::known("invalid_request"));
        }
        let combined = || guard() && self.pin.read().as_ref() == Some(pin);
        let bytes = self.transport.exchange(pin, bytes, &combined).await?;
        if !combined() {
            return Err(Failure::unknown("device_unauthorized"));
        }
        if bytes.is_empty() || bytes.len() > REPLY_LIMIT {
            return Err(Failure::unknown("invalid_response"));
        }
        let reply: Reply =
            serde_json::from_slice(&bytes).map_err(|_| Failure::unknown("invalid_response"))?;
        if reply.protocol != 1
            || reply.ok != (reply.data.is_some() && reply.error.is_none())
            || (!reply.ok && (reply.error.is_none() || reply.data.is_some()))
        {
            return Err(Failure::unknown("invalid_response"));
        }
        if let Some(error) = reply.error {
            let code = match error.code.as_str() {
                "invalid_request" => "invalid_request",
                "identity_unknown" => "identity_unknown",
                "identity_changed" => "identity_changed",
                "grant_required" => "grant_required",
                "revoked" => "revoked",
                "stale_session" => "stale_session",
                "scope_denied" => "scope_denied",
                "conflict" => "conflict",
                "not_draft" => "not_draft",
                "idempotency_conflict" => "idempotency_conflict",
                "not_found" => "not_found",
                "storage_unavailable" => "storage_unavailable",
                "outcome_unknown" => "outcome_unknown",
                _ => return Err(Failure::unknown("invalid_response")),
            };
            return Err(Failure {
                code,
                unknown: error.outcome_unknown || code == "outcome_unknown",
            });
        }
        Ok(reply.data.expect("checked envelope"))
    }
    async fn status(
        &self,
        pin: &Identity,
        local: &LocalIdentity,
        guard: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Status, Failure> {
        let data = self
            .wire(pin, json!({"op":"status","protocol":1}), guard)
            .await?;
        let status: Status =
            serde_json::from_value(data).map_err(|_| Failure::known("invalid_response"))?;
        if status.identity != local.identity
            || status.process_stamp != local.stamp()
            || status.server_epoch.is_empty()
            || status.server_epoch.len() > 120
        {
            return Err(Failure::known("identity_changed"));
        }
        if let Some(grant) = &status.grant {
            if grant.id.is_empty()
                || grant.id.len() > 120
                || grant.generation == 0
                || grant.revision == 0
                || grant.approved_at_ms == 0
                || grant.updated_at_ms < grant.approved_at_ms
                || !matches!(grant.state.as_str(), "approved" | "revoked")
            {
                return Err(Failure::known("invalid_response"));
            }
            if status.granted != (grant.state == "approved" && grant.identity == local.identity) {
                return Err(Failure::known("invalid_response"));
            }
        } else if status.granted {
            return Err(Failure::known("invalid_response"));
        }
        Ok(status)
    }
    fn session(status: &Status, scope: &str) -> Result<Session, Failure> {
        let grant = status
            .grant
            .as_ref()
            .ok_or(Failure::known("grant_required"))?;
        if grant.identity != status.identity {
            return Err(Failure::known("identity_changed"));
        }
        if !status.granted || grant.state != "approved" {
            return Err(Failure::known("revoked"));
        }
        if !match scope {
            "records" => grant.scopes.records,
            "sigil_drafts" => grant.scopes.sigil_drafts,
            "sigil_claims" => grant.scopes.sigil_claims,
            "sigil_run" => grant.scopes.sigil_run,
            _ => false,
        } {
            return Err(Failure::known("scope_denied"));
        }
        Ok(Session {
            server_epoch: status.server_epoch.clone(),
            process_stamp: status.process_stamp.clone(),
            grant_id: grant.id.clone(),
            generation: grant.generation,
        })
    }
    pub async fn availability(
        &self,
        guard: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Scopes, Failure> {
        let generation = self
            .pin_generation
            .load(std::sync::atomic::Ordering::SeqCst);
        let guarded = || {
            guard()
                && self
                    .pin_generation
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == generation
        };
        let pin = self
            .pin
            .read()
            .clone()
            .ok_or(Failure::known("pin_required"))?;
        let deadline = tokio::time::Instant::now() + BUDGET;
        let _slot = tokio::time::timeout_at(deadline, self.slots.acquire())
            .await
            .map_err(|_| Failure::known("timeout"))?
            .map_err(|_| Failure::known("unavailable"))?;
        tokio::time::timeout_at(deadline, async {
            let lease = self.transport.local_identity().await?;
            let status = self.status(&pin, &lease.local, &guarded).await?;
            let probe = status
                .grant
                .as_ref()
                .map(|g| {
                    if g.scopes.records {
                        "records"
                    } else if g.scopes.sigil_drafts {
                        "sigil_drafts"
                    } else if g.scopes.sigil_claims {
                        "sigil_claims"
                    } else {
                        "sigil_run"
                    }
                })
                .unwrap_or("sigil_drafts");
            Self::session(&status, probe)?;
            if !guarded() {
                return Err(Failure::known("device_unauthorized"));
            }
            Ok(status.grant.expect("authorized grant").scopes)
        })
        .await
        .map_err(|_| Failure::known("timeout"))?
    }
    pub async fn operation(
        &self,
        op: &str,
        request_id: &str,
        scope: &str,
        change: Option<Value>,
        guard: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, Failure> {
        if !matches!(op, "save" | "receipt") || !super::workbench::valid_request_id(request_id) {
            return Err(Failure::known("invalid_request"));
        }
        if (op == "save") != change.is_some() {
            return Err(Failure::known("invalid_request"));
        }
        let generation = self
            .pin_generation
            .load(std::sync::atomic::Ordering::SeqCst);
        let guarded = || {
            guard()
                && self
                    .pin_generation
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == generation
        };
        let pin = self
            .pin
            .read()
            .clone()
            .ok_or(Failure::known("pin_required"))?;
        let deadline = tokio::time::Instant::now() + BUDGET;
        let _slot = tokio::time::timeout_at(deadline, self.slots.acquire())
            .await
            .map_err(|_| Failure {
                code: "timeout",
                unknown: op == "receipt",
            })?
            .map_err(|_| Failure::known("unavailable"))?;
        let sent = std::sync::atomic::AtomicBool::new(false);
        let result = tokio::time::timeout_at(deadline, async {
            // Acquiring admission is a queue: recheck after it, not only before it.
            if !guarded() {
                return Err(Failure::known("device_unauthorized"));
            }
            let lease = self.transport.local_identity().await?;
            let local = &lease.local;
            let status = self.status(&pin, &local, &guarded).await?;
            let session = Self::session(&status, scope)?;
            let mut request =
                json!({"op":op,"protocol":1,"session":session,"request_id":request_id});
            if let Some(change) = change {
                request["change"] = change;
            }
            // Conservative reservation marker: any transport failure from here can
            // have lost a committed response. No subsequent save is ever sent.
            sent.store(true, std::sync::atomic::Ordering::SeqCst);
            let data = self.wire(&pin, request, &guarded).await?;
            // Neither a local cached result nor a sent save bypasses current grant state.
            let fresh = self.status(&pin, &local, &guarded).await?;
            if Self::session(&fresh, scope)? != session {
                return Err(Failure::unknown("stale_session"));
            }
            if !guarded() {
                return Err(Failure::unknown("device_unauthorized"));
            }
            Ok(data)
        })
        .await;
        match result {
            Ok(Ok(data)) => Ok(data),
            Ok(Err(mut e)) => {
                if op == "receipt" {
                    e.unknown = true;
                } else if sent.load(std::sync::atomic::Ordering::SeqCst)
                    && matches!(
                        e.code,
                        "identity_changed"
                            | "revoked"
                            | "stale_session"
                            | "scope_denied"
                            | "device_unauthorized"
                            | "timeout"
                            | "unavailable"
                            | "invalid_response"
                    )
                {
                    e.unknown = true;
                }
                Err(e)
            }
            Err(_) => Err(Failure {
                code: "timeout",
                unknown: sent.load(std::sync::atomic::Ordering::SeqCst) || op == "receipt",
            }),
        }
    }
}
fn pin_path() -> std::path::PathBuf {
    crate::paths::app_home().join("spellcast-native-pin-v1.json")
}
fn load_pin() -> Option<Identity> {
    if let Some(existing) = serde_json::from_slice(&std::fs::read(pin_path()).ok()?).ok() {
        return Some(existing);
    }
    machine_bootstrap_pin()
}

/// Durable pin without a native dialog. Set `CCGUI_MACHINE_PIN_SPELLCAST` to the
/// absolute path of `spellcast.exe` once on a server host; the pin file is written
/// under the app home and reused across sessions until unpin / identity change.
fn machine_bootstrap_pin() -> Option<Identity> {
    #[cfg(all(windows, not(test)))]
    {
        let raw = std::env::var("CCGUI_MACHINE_PIN_SPELLCAST").ok()?;
        let path = std::path::PathBuf::from(raw.trim());
        if !path.is_absolute() {
            return None;
        }
        if !path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("spellcast.exe"))
        {
            return None;
        }
        let identity = super::client_identity::identity_from_exe(&path).ok()?;
        // Persist immediately so subsequent launches do not depend on the env var.
        let bytes = serde_json::to_vec_pretty(&identity).ok()?;
        let target = pin_path();
        let parent = target.parent()?;
        std::fs::create_dir_all(parent).ok()?;
        let tmp = parent.join(format!(
            "spellcast-native-pin-v1.{}.tmp",
            std::process::id()
        ));
        std::fs::write(&tmp, &bytes).ok()?;
        std::fs::rename(&tmp, &target).ok()?;
        Some(identity)
    }
    #[cfg(not(all(windows, not(test))))]
    {
        None
    }
}
struct NativeTransport;
impl Transport for NativeTransport {
    fn local_identity(&self) -> IdentityFuture<'_> {
        Box::pin(async {
            #[cfg(all(windows, not(test)))]
            {
                tokio::task::spawn_blocking(|| {
                    let proof = super::client_identity::query_process(std::process::id())?;
                    Ok(LocalLease {
                        local: proof.local(),
                        _held: Some(Box::new(proof)),
                    })
                })
                .await
                .map_err(|_| Failure::known("identity_unknown"))?
            }
            #[cfg(any(not(windows), test))]
            {
                Err(Failure::known("identity_unknown"))
            }
        })
    }
    fn exchange<'a>(
        &'a self,
        expected: &'a Identity,
        bytes: Vec<u8>,
        guard: &'a (dyn Fn() -> bool + Send + Sync),
    ) -> ExchangeFuture<'a> {
        Box::pin(async move {
            #[cfg(windows)]
            {
                super::client_identity::exchange(expected, bytes, guard).await
            }
            #[cfg(not(windows))]
            {
                let _ = (expected, bytes, guard);
                Err(Failure::known("unsupported_platform"))
            }
        })
    }
}

pub async fn read_frame<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, Failure> {
    use tokio::io::AsyncReadExt;
    let size = reader
        .read_u32_le()
        .await
        .map_err(|_| Failure::unknown("unavailable"))? as usize;
    if size == 0 || size > REPLY_LIMIT {
        return Err(Failure::unknown("invalid_response"));
    }
    let mut bytes = vec![0; size];
    reader
        .read_exact(&mut bytes)
        .await
        .map_err(|_| Failure::unknown("invalid_response"))?;
    Ok(bytes)
}

#[cfg(test)]
#[path = "client_write_tests.rs"]
pub(crate) mod tests;
