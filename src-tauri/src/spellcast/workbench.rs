//! Default-on local connection; device approval is checked throughout Web requests.
//!
//! Only explicit draft/editor operations exist here. No observer submission,
//! host routing, filesystem resources, or sigil lifecycle/execution routes.
#[path = "workbench_contract.rs"]
mod contract;
use contract::*;
pub use contract::{ApiError, ApiReply, WorkbenchMutation, WorkbenchRead};
pub(crate) use contract::valid_request_id;
use reqwest::{Method, Url};
#[cfg(test)]
use reqwest::header::HeaderValue;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::PathBuf, time::Duration};

const ORIGIN: &str = "http://127.0.0.1:47194";
const RESPONSE_LIMIT: usize = 2 * 1024 * 1024;
// Only the full Canvas GET needs a larger fixed wire budget. Field projections
// and every non-Canvas read / mutation response keep their existing limits.
const CANVAS_READ_LIMIT: usize = 8 * 1024 * 1024;
const REQUEST_LIMIT: usize = 1024 * 1024;
const LEDGER_LIMIT: i64 = 10_000;
const ERROR_RESPONSE_LIMIT: usize = 4 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct WorkbenchAccess {
    connection: super::connection::ConnectionPolicy,
    pub(crate) client_write: super::client_write::ClientWrite,
    client: Result<reqwest::Client, ()>,
    origin: Url,
    // Production always resolves a fixed application-owned filename. Only unit
    // tests can inject a scratch ledger path; requests cannot select one.
    ledger_path: Option<PathBuf>,
    mutation_lock: tokio::sync::Mutex<()>,
}

#[derive(Debug)]
struct Failure {
    code: &'static str,
    unknown: bool,
}
impl Failure {
    fn known(code: &'static str) -> Self {
        Self {
            code,
            unknown: false,
        }
    }
    fn uncertain(code: &'static str) -> Self {
        Self {
            code,
            unknown: true,
        }
    }
    fn reply(self, request_id: Option<&str>) -> ApiReply {
        ApiReply::failure(
            self.code,
            request_id.is_none() && matches!(self.code, "timeout" | "unavailable"),
            self.unknown,
            request_id,
        )
    }
}

impl WorkbenchAccess {
    pub(crate) fn connection_generation(&self) -> Option<String> { self.connection.generation().ok() }
    pub(crate) fn connection_generation_matches(&self, generation: &Option<String>) -> bool {
        generation.is_some() && self.connection_generation() == *generation
    }
    pub(crate) fn connection_open(&self) -> bool { self.connection.choice().is_ok_and(|(enabled, _)| enabled) }
    pub(crate) async fn write_release_authorized<F: Fn() -> bool + Send + Sync>(&self, scope: &str, authorization: F) -> Result<(), &'static str> {
        self.guard(&authorization).map_err(|f| f.code)?;
        let scopes = self.client_write.availability(&|| self.guard(&authorization).is_ok()).await.map_err(|f| f.code)?;
        if !match scope { "records" => scopes.records, "sigil_drafts" => scopes.sigil_drafts, "sigil_claims" => scopes.sigil_claims, "sigil_run" => scopes.sigil_run, _ => false } { return Err("scope_denied"); }
        self.guard(&authorization).map_err(|f| f.code)
    }
    pub fn from_env() -> Self {
        let connection = super::connection::ConnectionPolicy::production();
        if connection.migrate_legacy().is_err() {
            eprintln!("[spellcast] could not persist the legacy connection choice");
        }
        let enabled = connection.choice().is_ok_and(|(enabled, _)| enabled);
        let mut access = Self::base(enabled, ORIGIN, None, TIMEOUT);
        access.connection = connection;
        access
    }

    #[cfg(test)]
    fn new(enabled: bool, _obsolete_key: Option<HeaderValue>, origin: &str, ledger_path: Option<PathBuf>, timeout: Duration) -> Self {
        Self::base(enabled, origin, ledger_path, timeout)
    }
    fn base(
        enabled: bool,
        origin: &str,
        ledger_path: Option<PathBuf>,
        timeout: Duration,
    ) -> Self {
        Self {
            connection: super::connection::ConnectionPolicy::Fixed(enabled),
            client_write: super::client_write::ClientWrite::production(),
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(timeout)
                .build()
                .map_err(|_| ()),
            origin: Url::parse(origin).expect("internal Spellcast origin"),
            ledger_path,
            mutation_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn info(&self) -> ApiReply {
        let (enabled, environment_disabled) = match self.connection.choice() {
            Ok(choice) => choice,
            Err(_) => return Failure::known("invalid_config").reply(None),
        };
        ApiReply::success(json!({"enabled": enabled, "connected":false,
            "environmentDisabled":environment_disabled,
            "recordWriteAvailable": false,
            "sigilWriteAvailable": false,
            "sigilClaimAvailable": false,
            "sigilRunAvailable": false}))
    }

    fn guard<F: Fn() -> bool>(&self, authorization: &F) -> Result<(), Failure> {
        if !authorization() {
            return Err(Failure::known("device_unauthorized"));
        }
        match self.connection.choice() {
            Ok((true, _)) => Ok(()),
            Ok((false, _)) => Err(Failure::known("disabled")),
            Err(_) => Err(Failure::known("invalid_config")),
        }
    }

    pub async fn status_authorized<F: Fn() -> bool + Send + Sync>(
        &self,
        authorization: F,
    ) -> ApiReply {
        if !authorization() {
            return Failure::known("device_unauthorized").reply(None);
        }
        let mut info = self.info();
        if !info.ok
            || info
                .data
                .as_ref()
                .is_some_and(|data| data["enabled"] == false)
        {
            return if authorization() {
                self.info()
            } else {
                Failure::known("device_unauthorized").reply(None)
            };
        }
        // A safe GET checks only the already-running service. No execution route,
        // subprocess, retry, or service launcher belongs to connection management.
        let probe = self
            .read_authorized(WorkbenchRead::Projects {}, &authorization)
            .await;
        if !authorization() {
            return Failure::known("device_unauthorized").reply(None);
        }
        // Discard the old snapshot if closed while the GET was in flight.
        info = self.info();
        let authority = self.client_write.availability(&|| self.guard(&authorization).is_ok()).await;
        if let Err(failure) = self.guard(&authorization) { return failure.reply(None); }
        if let Some(data) = info.data.as_mut() {
            if data["enabled"] == true {
                data["connected"] = json!(probe.ok);
                if let Some(error) = probe.error {
                    data["connectionError"] = json!(error.code);
                }
                match authority {
                    Ok(scopes) => { data["recordWriteAvailable"] = json!(scopes.records); data["sigilWriteAvailable"] = json!(scopes.sigil_drafts); data["sigilClaimAvailable"] = json!(scopes.sigil_claims); data["sigilRunAvailable"] = json!(scopes.sigil_run); data["writeState"] = json!("granted"); },
                    Err(failure) => { data["writeState"] = json!(failure.code); }
                }
                data["pinned"] = json!(self.client_write.is_pinned());
            }
        }
        info
    }

    pub async fn set_enabled_authorized<F: Fn() -> bool + Send + Sync>(
        &self,
        enabled: bool,
        authorization: F,
    ) -> ApiReply {
        if let Err(code) = self.connection.set(enabled, &authorization) {
            return Failure::known(code).reply(None);
        }
        self.status_authorized(authorization).await
    }

    pub async fn legacy_status_authorized<F: Fn() -> bool + Send + Sync>(
        &self,
        authorization: F,
    ) -> Result<super::AccessInfo, String> {
        if !authorization() {
            return Err(super::error("device_unauthorized"));
        }
        let (enabled, _) = self
            .connection
            .choice()
            .map_err(|_| super::error("invalid_config"))?;
        if !enabled {
            let (enabled, _) = self
                .connection
                .choice()
                .map_err(|_| super::error("invalid_config"))?;
            if !authorization() {
                return Err(super::error("device_unauthorized"));
            }
            return Ok(super::AccessInfo {
                enabled,
                projects: vec![],
            });
        }
        let data = legacy_reply(
            self.read_authorized(WorkbenchRead::Projects {}, &authorization)
                .await,
        )?;
        let projects = data["projects"]
            .as_array()
            .ok_or_else(|| super::error("invalid_response"))?
            .iter()
            .map(|project| super::ProjectInfo {
                project_id: project["id"].as_str().unwrap_or_default().to_owned(),
                label: project["name"].as_str().unwrap_or_default().to_owned(),
            })
            .collect();
        self.guard(&authorization)
            .map_err(|failure| super::error(failure.code))?;
        Ok(super::AccessInfo {
            enabled: true,
            projects,
        })
    }

    pub async fn legacy_query_authorized<F: Fn() -> bool + Send + Sync>(
        &self,
        request: super::ReadRequest,
        authorization: F,
    ) -> Result<Value, String> {
        self.guard(&authorization)
            .map_err(|failure| super::error(failure.code))?;
        request.validate()?;
        let request = match request.view {
            super::ReadView::Records => WorkbenchRead::Records {
                project_id: request.project_id,
                query: request.query,
                status: request.status,
                include_archived: request.include_archived,
            },
            super::ReadView::Objects => WorkbenchRead::Objects {
                project_id: request.project_id,
            },
            super::ReadView::Record => WorkbenchRead::Record {
                project_id: request.project_id,
                id: request.id.unwrap(),
            },
            super::ReadView::History => WorkbenchRead::History {
                project_id: request.project_id,
                id: request.id.unwrap(),
            },
        };
        legacy_reply(self.read_authorized(request, authorization).await)
    }

    pub async fn read(&self, request: WorkbenchRead) -> ApiReply {
        self.read_authorized(request, || true).await
    }

    pub async fn read_authorized<F: Fn() -> bool + Send + Sync>(
        &self,
        request: WorkbenchRead,
        authorization: F,
    ) -> ApiReply {
        self.read_device_authorized(request, "native", authorization).await
    }

    pub async fn read_device_authorized<F: Fn() -> bool + Send + Sync>(&self, request: WorkbenchRead, device: &str, authorization: F) -> ApiReply {
        let generation = self.connection_generation();
        let authorization = || authorization() && (!self.connection_open() || self.connection_generation_matches(&generation));
        let request_id = match &request {
            WorkbenchRead::MutationStatus { request_id } => Some(request_id.clone()),
            _ => None,
        };
        let reply = self.read_checked(request, device, &authorization).await;
        match self.guard(&authorization) {
            Ok(()) => reply,
            Err(mut failure) => {
                failure.unknown = request_id.is_some();
                failure.reply(request_id.as_deref())
            }
        }
    }

    async fn read_checked<F: Fn() -> bool + Send + Sync>(
        &self,
        request: WorkbenchRead,
        device: &str,
        authorization: F,
    ) -> ApiReply {
        if let Err(failure) = self.guard(&authorization) {
            return failure.reply(None);
        }
        if let WorkbenchRead::MutationStatus { request_id } = &request {
            if !valid_request_id(request_id) {
                return Failure::known("invalid_request").reply(None);
            }
            let receipt = self.recover_receipt(request_id, device, &authorization).await;
            return match self.guard(&authorization) {
                Ok(()) => receipt,
                Err(mut failure) => {
                    failure.unknown = true;
                    failure.reply(Some(request_id))
                }
            };
        }
        let (url, old_request) = match self.read_url(&request) {
            Ok(value) => value,
            Err(failure) => return failure.reply(None),
        };
        if let Err(failure) = self.guard(&authorization) {
            return failure.reply(None);
        }
        let response_limit = if matches!(&request, WorkbenchRead::Canvas {}) {
            CANVAS_READ_LIMIT
        } else {
            RESPONSE_LIMIT
        };
        let body = match self
            .http(Method::GET, url, None, false, None, response_limit)
            .await
        {
            Ok(body) => body,
            Err(mut failure) => {
                failure.unknown = false;
                return failure.reply(None);
            }
        };
        let result = match project_read(&request, old_request.as_ref(), &body) {
            Ok(value) => ApiReply::success(value),
            Err(failure) => failure.reply(None),
        };
        match self.guard(&authorization) {
            Ok(()) => result,
            Err(failure) => failure.reply(None),
        }
    }

    pub async fn mutate(&self, request: WorkbenchMutation) -> ApiReply {
        self.mutate_authorized(request, || true).await
    }

    pub async fn mutate_authorized<F>(
        &self,
        request: WorkbenchMutation,
        authorization: F,
    ) -> ApiReply
    where
        F: Fn() -> bool + Send + Sync,
    {
        self.mutate_device_authorized(request, "native", authorization).await
    }
    pub async fn mutate_device_authorized<F>(&self, request: WorkbenchMutation, device: &str, authorization: F) -> ApiReply
    where F: Fn() -> bool + Send + Sync {
        let generation = self.connection_generation();
        let authorization = || authorization() && (!self.connection_open() || self.connection_generation_matches(&generation));
        let request_id = request.request_id().to_owned();
        let reply = self.mutate_checked(request, device, &authorization).await;
        match self.guard(&authorization) {
            Ok(()) => reply,
            Err(mut failure) => {
                // Do not release content/receipts after close or revocation. The
                // durable outcome remains intact, and callers must not resend.
                failure.unknown = reply.ok
                    || reply
                        .error
                        .as_ref()
                        .is_some_and(|error| error.outcome_unknown);
                failure.reply(Some(&request_id))
            }
        }
    }

    async fn mutate_checked<F: Fn() -> bool + Send + Sync>(
        &self,
        request: WorkbenchMutation,
        device: &str,
        authorization: F,
    ) -> ApiReply {
        let request_id = request.request_id();
        if let Err(failure) = self.guard(&authorization) {
            return failure.reply(Some(request_id));
        }
        if !request.valid() {
            return Failure::known("invalid_request").reply(Some(request_id));
        }
        let canonical = match serde_json::to_vec(&request) {
            Ok(value) if value.len() <= REQUEST_LIMIT => value,
            _ => return Failure::known("invalid_request").reply(Some(request_id)),
        };
        let hash = format!("{:x}", Sha256::digest(&canonical));
        // The lock covers reservation, one HTTP attempt, and final receipt. Dropping
        // this future leaves a durable pending entry, which is never resent.
        let _guard = self.mutation_lock.lock().await;
        // A server-owned checker closes the revoke-while-queued race. Native IPC
        // supplies true; no request field can alter this authorization callback.
        if let Err(failure) = self.guard(&authorization) {
            return failure.reply(Some(request_id));
        }
        if request.is_delegated() {
            if !self.client_write.is_pinned() { return Failure::known("pin_required").reply(Some(request_id)); }
            // Fresh status before looking at a local cached receipt. A revoked
            // grant can never be bypassed by the durable ledger.
            if let Err(failure) = self.client_write.availability(&|| self.guard(&authorization).is_ok()).await {
                return Failure { code: failure.code, unknown: failure.unknown }.reply(Some(request_id));
            }
        }
        match self.reserve_device(request_id, &hash, device, &canonical) {
            Ok(Some(reply)) => return if request.is_delegated() && reply.ok { self.recover_receipt(request_id, device, &authorization).await } else { reply },
            Ok(None) => {}
            Err(failure) => return failure.reply(Some(request_id)),
        }
        if request.is_delegated() {
            let (scope, change) = delegated_change(&request).expect("delegated ClientWrite variants");
            let wire_id = delegated_request_id(device, request_id);
            let reply = match self.client_write.operation("save", &wire_id, scope, Some(change), &|| self.guard(&authorization).is_ok()).await {
                Ok(body) => delegated_result(&request, body).unwrap_or_else(|f| f.reply(Some(request_id))),
                Err(f) => Failure { code: f.code, unknown: f.unknown }.reply(Some(request_id)),
            };
            if self.finish_device(request_id, device, &reply).is_err() { return Failure::uncertain("ledger_unavailable").reply(Some(request_id)); }
            return reply;
        }
        let (url, payload) = match self.mutation_payload(&request) {
            Ok(value) => value,
            Err(failure) => return failure.reply(Some(request_id)),
        };
        // Approval may be revoked during durable reservation. Recheck directly
        // before handing the request to the HTTP client; no await separates them.
        if let Err(failure) = self.guard(&authorization) {
            let reply = failure.reply(Some(request_id));
            return if self.finish_device(request_id, device, &reply).is_ok() {
                reply
            } else {
                Failure::uncertain("ledger_unavailable").reply(Some(request_id))
            };
        }
        let reply = match self
            .http(
                Method::POST,
                url,
                Some(payload),
                false,
                Some(&request),
                RESPONSE_LIMIT,
            )
            .await
        {
            Ok(body) => match mutation_result(&request, &body) {
                Ok(reply) => reply,
                Err(failure) => failure.reply(Some(request_id)),
            },
            Err(failure) => failure.reply(Some(request_id)),
        };
        if self.finish_device(request_id, device, &reply).is_err() {
            // Pending was committed before HTTP. A failed final commit therefore
            // remains reserved across reload and cannot cause a duplicate bubble.
            return Failure::uncertain("ledger_unavailable").reply(Some(request_id));
        }
        reply
    }

    fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .expect("HTTP origin")
            .clear()
            .extend(segments);
        url
    }

    fn read_url(
        &self,
        request: &WorkbenchRead,
    ) -> Result<(Url, Option<crate::spellcast::ReadRequest>), Failure> {
        use crate::spellcast::{ReadRequest, ReadView};
        let mut old = None;
        let url = match request {
            WorkbenchRead::Projects {} => self.url(&["api", "projects"]),
            WorkbenchRead::Records {
                project_id,
                query,
                status,
                include_archived,
            } => {
                let req = ReadRequest {
                    project_id: project_id.clone(),
                    view: ReadView::Records,
                    id: None,
                    query: query.clone(),
                    status: status.clone(),
                    include_archived: *include_archived,
                };
                req.validate()
                    .map_err(|_| Failure::known("invalid_request"))?;
                let mut url = self.url(&["api", "projects", project_id, "records"]);
                url.query_pairs_mut()
                    .append_pair("query", query.as_deref().unwrap_or(""))
                    .append_pair("status", status.as_deref().unwrap_or(""))
                    .append_pair(
                        "archived",
                        if include_archived.unwrap_or(false) {
                            "true"
                        } else {
                            "false"
                        },
                    );
                old = Some(req);
                url
            }
            WorkbenchRead::Objects { project_id }
            | WorkbenchRead::Record { project_id, .. }
            | WorkbenchRead::History { project_id, .. } => {
                let (view, id) = match request {
                    WorkbenchRead::Objects { .. } => (ReadView::Objects, None),
                    WorkbenchRead::Record { id, .. } => (ReadView::Record, Some(id.clone())),
                    WorkbenchRead::History { id, .. } => (ReadView::History, Some(id.clone())),
                    _ => unreachable!(),
                };
                let req = ReadRequest {
                    project_id: project_id.clone(),
                    view,
                    id,
                    query: None,
                    status: None,
                    include_archived: None,
                };
                req.validate()
                    .map_err(|_| Failure::known("invalid_request"))?;
                let url = match view {
                    ReadView::Objects => self.url(&["api", "projects", project_id, "objects"]),
                    ReadView::Record => self.url(&[
                        "api",
                        "projects",
                        project_id,
                        "records",
                        req.id.as_deref().unwrap(),
                    ]),
                    ReadView::History => self.url(&[
                        "api",
                        "projects",
                        project_id,
                        "history",
                        "record",
                        req.id.as_deref().unwrap(),
                    ]),
                    _ => unreachable!(),
                };
                old = Some(req);
                url
            }
            WorkbenchRead::Canvas {} => self.url(&["api", "board"]),
            WorkbenchRead::Sigils {} => self.url(&["api", "sigils"]),
            WorkbenchRead::Sigil { id } => {
                if !valid_sigil_id(id) {
                    return Err(Failure::known("invalid_request"));
                }
                self.url(&["api", "sigils", id])
            }
            WorkbenchRead::BubbleEvents { since } => {
                let mut url = self.url(&["api", "events"]);
                url.query_pairs_mut()
                    .append_pair("since", &since.to_string());
                url
            }
            WorkbenchRead::MutationStatus { .. } => unreachable!(),
        };
        Ok((url, old))
    }

    fn mutation_payload(&self, request: &WorkbenchMutation) -> Result<(Url, Vec<u8>), Failure> {
        let (url, payload) = match request {
            WorkbenchMutation::PutRecord { .. } | WorkbenchMutation::SigilCreate { .. } | WorkbenchMutation::SigilPutPlan { .. } | WorkbenchMutation::SigilClaim { .. } | WorkbenchMutation::SigilStartStep { .. } | WorkbenchMutation::SigilReportStep { .. } | WorkbenchMutation::SigilExecute { .. } => return Err(Failure::known("invalid_request")),
            WorkbenchMutation::CanvasBatch {
                request_id,
                reads,
                operations,
            } => {
                let mut url = self.url(&["api", "canvas", "batch"]);
                // The full response includes the entire board after committing.
                // Request only the receipt; never retry a write in another mode.
                url.query_pairs_mut().append_pair("response", "receipt");
                (
                    url,
                    json!({"request_id":request_id,"reads":reads,"operations":operations}),
                )
            }
            WorkbenchMutation::BubbleCreate { fields, .. } => {
                let mut payload =
                    serde_json::to_value(fields).map_err(|_| Failure::known("invalid_request"))?;
                payload["wait"] = json!(0);
                (self.url(&["api", "bubble"]), payload)
            }
        };
        Ok((
            url,
            serde_json::to_vec(&payload).map_err(|_| Failure::known("invalid_request"))?,
        ))
    }

    async fn http(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        _obsolete_credential: bool,
        mutation_request: Option<&WorkbenchMutation>,
        response_limit: usize,
    ) -> Result<Vec<u8>, Failure> {
        let mutation = method == Method::POST;
        let client = self
            .client
            .as_ref()
            .map_err(|_| Failure::known("unavailable"))?;
        let mut request = client.request(method, url);
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let network = |source: reqwest::Error| Failure {
            code: if source.is_timeout() {
                "timeout"
            } else {
                "unavailable"
            },
            unknown: mutation,
        };
        let mut response = request.send().await.map_err(network)?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(Failure::known("forbidden")),
            404 => return Err(Failure::known("not_found")),
            409 => return Err(Failure::known("conflict")),
            400 | 422 if !mutation => return Err(Failure::known("invalid_request")),
            400 | 422 => {
                // Upstream write errors use text rather than structured codes.
                // Only source-verified pre-commit rejections can be classified
                // as known outcomes. Never retain/log the error body.
                if response
                    .content_length()
                    .is_some_and(|length| length > ERROR_RESPONSE_LIMIT as u64)
                {
                    return Err(Failure::uncertain("upstream"));
                }
                let mut error_body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(network)? {
                    if chunk.len() > ERROR_RESPONSE_LIMIT - error_body.len() {
                        return Err(Failure::uncertain("upstream"));
                    }
                    error_body.extend_from_slice(&chunk);
                }
                return Err(classify_write_error(mutation_request, &error_body));
            }
            _ => {
                return Err(Failure {
                    code: "upstream",
                    unknown: mutation,
                })
            }
        }
        if response
            .content_length()
            .is_some_and(|size| size > response_limit as u64)
        {
            return Err(Failure {
                code: "response_too_large",
                unknown: mutation,
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if chunk.len() > response_limit - bytes.len() {
                return Err(Failure {
                    code: "response_too_large",
                    unknown: mutation,
                });
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    fn ledger_path(&self) -> PathBuf {
        self.ledger_path
            .clone()
            .unwrap_or_else(|| crate::paths::app_home().join("spellcast-web-requests.sqlite3"))
    }

    fn open_ledger(&self, create: bool) -> Result<Option<Connection>, Failure> {
        let path = self.ledger_path();
        if !create && !path.exists() {
            return Ok(None);
        }
        if create {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|_| Failure::known("ledger_unavailable"))?;
            }
        }
        let flags = if create {
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
        } else {
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(path, flags)
            .map_err(|_| Failure::known("ledger_unavailable"))?;
        if create {
            conn.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS spellcast_web_requests (request_id TEXT PRIMARY KEY NOT NULL, body_hash TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','done','unknown')), result_json TEXT);
                CREATE TABLE IF NOT EXISTS spellcast_web_requests_v2 (request_id TEXT NOT NULL, device_id TEXT NOT NULL, body_hash TEXT NOT NULL, request_json TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','done','unknown')), result_json TEXT, PRIMARY KEY(device_id,request_id));")
                .map_err(|_| Failure::known("ledger_unavailable"))?;
        }
        Ok(Some(conn))
    }

    fn reserve(&self, request_id: &str, hash: &str) -> Result<Option<ApiReply>, Failure> {
        let request = serde_json::to_vec(&json!({"op":"canvas_batch","requestId":request_id,"reads":[],"operations":[]})).unwrap();
        self.reserve_device(request_id, hash, "native", &request)
    }

    fn reserve_device(&self, request_id: &str, hash: &str, device: &str, request_json: &[u8]) -> Result<Option<ApiReply>, Failure> {
        let mut conn = self
            .open_ledger(true)?
            .ok_or_else(|| Failure::known("ledger_unavailable"))?;
        let transaction = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| Failure::known("ledger_unavailable"))?;
        // Legacy rows have no trustworthy device owner. Retain their reservation
        // without exposing their result or adopting them into another device.
        let legacy: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM spellcast_web_requests WHERE request_id=?1)", [request_id], |r| r.get(0)).map_err(|_| Failure::known("ledger_unavailable"))?;
        if legacy { return Ok(Some(Failure::uncertain("outcome_unknown").reply(Some(request_id)))); }
        let previous: Option<(String, String, String, Option<String>)> = transaction.query_row(
            "SELECT device_id,body_hash,state,result_json FROM spellcast_web_requests_v2 WHERE request_id=?1 AND device_id=?2", params![request_id, device],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).optional().map_err(|_| Failure::known("ledger_unavailable"))?;
        if let Some((owner, previous_hash, state, result)) = previous {
            if owner != device { return Err(Failure::uncertain("not_found")); }
            if previous_hash != hash {
                return Err(Failure::known("request_id_conflict"));
            }
            return Ok(Some(cached_receipt(request_id, &state, result.as_deref())?));
        }
        let count: i64 = transaction
            .query_row("SELECT (SELECT COUNT(*) FROM spellcast_web_requests)+(SELECT COUNT(*) FROM spellcast_web_requests_v2)", [], |row| {
                row.get(0)
            })
            .map_err(|_| Failure::known("ledger_unavailable"))?;
        if count >= LEDGER_LIMIT {
            return Err(Failure::known("ledger_full"));
        }
        let request_json = std::str::from_utf8(request_json).map_err(|_| Failure::known("invalid_request"))?;
        transaction.execute("INSERT INTO spellcast_web_requests_v2(request_id,device_id,body_hash,request_json,state) VALUES(?1,?2,?3,?4,'pending')", params![request_id, device, hash, request_json])
            .map_err(|_| Failure::known("ledger_unavailable"))?;
        transaction
            .commit()
            .map_err(|_| Failure::known("ledger_unavailable"))?;
        Ok(None)
    }

    fn finish(&self, request_id: &str, reply: &ApiReply) -> Result<(), Failure> {
        self.finish_device(request_id, "native", reply)
    }
    fn finish_device(&self, request_id: &str, device: &str, reply: &ApiReply) -> Result<(), Failure> {
        let conn = self
            .open_ledger(true)?
            .ok_or_else(|| Failure::uncertain("ledger_unavailable"))?;
        let state = if reply
            .error
            .as_ref()
            .is_some_and(|error| error.outcome_unknown)
        {
            "unknown"
        } else {
            "done"
        };
        let result =
            serde_json::to_string(reply).map_err(|_| Failure::uncertain("ledger_unavailable"))?;
        let changed = conn.execute("UPDATE spellcast_web_requests_v2 SET state=?2,result_json=?3 WHERE request_id=?1 AND device_id=?4 AND state IN ('pending','unknown')", params![request_id, state, result, device])
            .map_err(|_| Failure::uncertain("ledger_unavailable"))?;
        if changed != 1 {
            return Err(Failure::uncertain("ledger_unavailable"));
        }
        Ok(())
    }

    fn receipt(&self, request_id: &str) -> Result<Option<ApiReply>, Failure> {
        self.receipt_device(request_id, "native")
    }
    fn receipt_device(&self, request_id: &str, device: &str) -> Result<Option<ApiReply>, Failure> {
        let Some(conn) = self.open_ledger(false)? else {
            return Ok(None);
        };
        let previous: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT state,result_json FROM spellcast_web_requests_v2 WHERE request_id=?1 AND device_id=?2",
                params![request_id, device],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| Failure::known("ledger_unavailable"))?;
        previous
            .map(|(state, result)| cached_receipt(request_id, &state, result.as_deref()))
            .transpose()
    }

    async fn recover_receipt<F: Fn() -> bool + Send + Sync>(&self, request_id: &str, device: &str, authorization: &F) -> ApiReply {
        let failure = |code| Failure::uncertain(code).reply(Some(request_id));
        let request = (|| -> Result<Option<WorkbenchMutation>, Failure> {
            let Some(conn) = self.open_ledger(false)? else { return Ok(None); };
            let raw: Option<String> = conn.query_row("SELECT request_json FROM spellcast_web_requests_v2 WHERE request_id=?1 AND device_id=?2", params![request_id, device], |r| r.get(0)).optional().map_err(|_| Failure::known("ledger_unavailable"))?;
            if raw.is_none() {
                let legacy: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM spellcast_web_requests WHERE request_id=?1)", [request_id], |r|r.get(0)).map_err(|_| Failure::known("ledger_unavailable"))?;
                if legacy { return Err(Failure::uncertain("outcome_unknown")); }
            }
            raw.map(|s| serde_json::from_str(&s).map_err(|_| Failure::known("ledger_unavailable"))).transpose()
        })();
        let request = match request { Ok(Some(request)) => request, Ok(None) => return failure("not_found"), Err(e) => return failure(e.code) };
        if !request.is_delegated() { return match self.receipt_device(request_id, device) { Ok(Some(reply)) => reply, Ok(None) => failure("not_found"), Err(e) => failure(e.code) }; }
        let (scope, _) = delegated_change(&request).expect("delegated variant");
        let wire_id = delegated_request_id(device, request_id);
        let result = self.client_write.operation("receipt", &wire_id, scope, None, &|| self.guard(&authorization).is_ok()).await;
        let data = match result { Ok(data) => data, Err(e) => return failure(e.code) };
        #[derive(serde::Deserialize)] #[serde(deny_unknown_fields)]
        struct Receipt { request_id: String, state: String, result: Option<Value> }
        let receipt: Receipt = match serde_json::from_value(data) { Ok(r) => r, Err(_) => return failure("invalid_response") };
        if receipt.request_id != wire_id { return failure("invalid_response"); }
        match (receipt.state.as_str(), receipt.result) {
            ("committed", Some(result)) => {
                let reply = match delegated_result(&request, result) { Ok(reply) => reply, Err(e) => return failure(e.code) };
                // Done receipts remain immutable; unknown/pending become done only
                // on an authenticated committed reply. not_found leaves them intact.
                if self.receipt_device(request_id, device).ok().flatten().is_some_and(|r| r.ok) { return reply; }
                if self.finish_device(request_id, device, &reply).is_err() { return failure("ledger_unavailable"); }
                reply
            },
            ("not_found", None) => failure("outcome_unknown"),
            _ => failure("invalid_response"),
        }
    }
}

fn delegated_change(request: &WorkbenchMutation) -> Option<(&'static str, Value)> {
    match request {
        WorkbenchMutation::PutRecord { project_id, id, expected_revision, fields, .. } => Some(("records", json!({"op":"put_record","project_id":project_id,"id":id,"expected_revision":expected_revision,"fields":fields}))),
        WorkbenchMutation::SigilCreate { plan, .. } => Some(("sigil_drafts", json!({"op":"sigil_create","plan":plan}))),
        WorkbenchMutation::SigilPutPlan { sigil_id, expected_revision, plan, .. } => Some(("sigil_drafts", json!({"op":"sigil_put_plan","id":sigil_id,"expected_revision":expected_revision,"plan":plan}))),
        WorkbenchMutation::SigilClaim { sigil_id, label, .. } => Some(("sigil_claims", json!({"op":"sigil_claim","id":sigil_id,"label":label}))),
        WorkbenchMutation::SigilStartStep { sigil_id, step_id, executor_epoch, .. } => {
            let mut change=json!({"op":"sigil_start_step","id":sigil_id,"step_id":step_id});
            if let Some(epoch)=executor_epoch { change["executor_epoch"]=json!(epoch); }
            Some(("sigil_run",change))
        },
        WorkbenchMutation::SigilReportStep { sigil_id, step_id, summary, evidence, executor_epoch, .. } => {
            let mut change=json!({"op":"sigil_report_step","id":sigil_id,"step_id":step_id,"summary":summary,"evidence":evidence});
            if let Some(epoch)=executor_epoch { change["executor_epoch"]=json!(epoch); }
            Some(("sigil_run",change))
        },
        WorkbenchMutation::SigilExecute { sigil_id, expected_revision, .. } => Some(("sigil_run", json!({"op":"sigil_execute","id":sigil_id,"expected_revision":expected_revision}))),
        _ => None,
    }
}
// Public, stable namespace isolation inside the application-wide upstream grant.
// Browser IDs are taken from the server connection, never from mutation JSON.
fn delegated_request_id(device: &str, request_id: &str) -> String {
    let owner = serde_json::to_vec(&(device, request_id)).expect("fixed strings");
    format!("ccgui-{:x}", Sha256::digest(owner))
}
fn delegated_result(request: &WorkbenchMutation, result: Value) -> Result<ApiReply, Failure> {
    if let WorkbenchMutation::SigilCreate { .. } | WorkbenchMutation::SigilPutPlan { .. } = request {
        if result["card_id"].as_str() != result["sigil_id"].as_str().map(|id| format!("sigil-{id}")).as_deref()
            || result["created"].as_bool() != Some(matches!(request, WorkbenchMutation::SigilCreate { .. })) { return Err(Failure::uncertain("invalid_response")); }
    }
    if let WorkbenchMutation::SigilClaim { sigil_id, .. }
    | WorkbenchMutation::SigilStartStep { sigil_id, .. }
    | WorkbenchMutation::SigilReportStep { sigil_id, .. }
    | WorkbenchMutation::SigilExecute { sigil_id, .. } = request
    {
        if result["sigil_id"].as_str() != Some(sigil_id.as_str()) {
            return Err(Failure::uncertain("invalid_response"));
        }
        if matches!(request, WorkbenchMutation::SigilClaim { .. })
            && !matches!(result["status"].as_str(), Some("accepted" | "waiting_handover"))
        {
            return Err(Failure::uncertain("invalid_response"));
        }
        if matches!(request, WorkbenchMutation::SigilExecute { .. })
            && result.get("sigil").is_none()
            && !matches!(result["status"].as_str(), Some("started"))
        {
            return Err(Failure::uncertain("invalid_response"));
        }
        return Ok(ApiReply::success(result));
    }
    let bytes = serde_json::to_vec(&result).map_err(|_| Failure::uncertain("invalid_response"))?;
    mutation_result(request, &bytes)
}

fn legacy_reply(reply: ApiReply) -> Result<Value, String> {
    if reply.ok {
        return reply.data.ok_or_else(|| super::error("invalid_response"));
    }
    Err(super::error(
        reply
            .error
            .as_ref()
            .map(|error| error.code.as_str())
            .unwrap_or("invalid_response"),
    ))
}

fn cached_receipt(
    request_id: &str,
    state: &str,
    result: Option<&str>,
) -> Result<ApiReply, Failure> {
    if state != "done" {
        return Ok(Failure::uncertain("outcome_unknown").reply(Some(request_id)));
    }
    serde_json::from_str(result.ok_or_else(|| Failure::uncertain("outcome_unknown"))?)
        .map_err(|_| Failure::uncertain("outcome_unknown"))
}
fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(bytes).map_err(|_| Failure::known("invalid_response"))
}

fn classify_write_error(request: Option<&WorkbenchMutation>, bytes: &[u8]) -> Failure {
    #[derive(serde::Deserialize)]
    struct ErrorBody {
        error: String,
    }
    let Ok(body) = serde_json::from_slice::<ErrorBody>(bytes) else {
        return Failure::uncertain("upstream");
    };
    let message = body.error.as_str();
    match request {
        Some(WorkbenchMutation::PutRecord {
            id,
            expected_revision,
            ..
        }) => {
            if message == "这个 request_id 已用于不同的请求或执行者。" {
                return Failure::known("request_id_conflict");
            }
            if revision_error(
                message,
                "记录 revision 已变化；当前是 ",
                "，请求的是 ",
                "。",
                *expected_revision,
            ) || (*expected_revision == 0
                && message == format!("记录 {id} 已存在，更新需要当前 revision。"))
                || (*expected_revision > 0
                    && message
                        == format!("记录 {id} 尚不存在，创建时 expected_revision 必须是 0。"))
            {
                return Failure::known("conflict");
            }
        }
        Some(WorkbenchMutation::SigilCreate { .. })
        | Some(WorkbenchMutation::SigilPutPlan { .. }) => {
            if message == "request_id 已用于另一项法阵操作；请为新的操作换一个 request_id。"
            {
                return Failure::known("request_id_conflict");
            }
            if let Some(WorkbenchMutation::SigilPutPlan {
                expected_revision, ..
            }) = request
            {
                if revision_error(
                    message,
                    "法阵已经变化（当前版本 ",
                    "，请求基于 ",
                    "）；请重新读取后再改。",
                    *expected_revision,
                ) {
                    return Failure::known("conflict");
                }
            }
        }
        Some(WorkbenchMutation::CanvasBatch { .. }) => {
            if message == "这个 request_id 已用于另一个不同的请求；请换一个 request_id。"
            {
                return Failure::known("request_id_conflict");
            }
        }
        _ => {}
    }
    // This may be a persistence or post-commit processing error. Its text is
    // deliberately omitted from the reply and the persisted receipt.
    Failure::uncertain("upstream")
}

fn revision_error(
    message: &str,
    prefix: &str,
    separator: &str,
    suffix: &str,
    requested_revision: u64,
) -> bool {
    let Some((current, expected)) = message
        .strip_prefix(prefix)
        .and_then(|value| value.strip_suffix(suffix))
        .and_then(|value| value.split_once(separator))
    else {
        return false;
    };
    let (Ok(current_number), Ok(expected_number)) =
        (current.parse::<u64>(), expected.parse::<u64>())
    else {
        return false;
    };
    current_number > 0
        && current_number != expected_number
        && expected_number == requested_revision
        && current_number.to_string() == current
        && expected_number.to_string() == expected
}
fn value<T: Serialize>(value: T) -> Result<Value, Failure> {
    serde_json::to_value(value).map_err(|_| Failure::known("invalid_response"))
}
fn unique<'a>(ids: impl Iterator<Item = &'a str>, valid: fn(&str) -> bool) -> bool {
    let mut seen = HashSet::new();
    ids.into_iter().all(|id| valid(id) && seen.insert(id))
}
fn normalized_sigil(sigil: SigilViewRaw) -> Result<Value, Failure> {
    if !valid_sigil_id(&sigil.id)
        || sigil.revision == 0
        || !unique(
            sigil.plan.steps.iter().map(|step| step.id.as_str()),
            valid_sigil_id,
        )
    {
        return Err(Failure::known("invalid_response"));
    }
    let mut value=json!({"id":sigil.id,"plan":sigil.plan,"state":sigil.state,"revision":sigil.revision});
    if let Some(epoch)=sigil.executor_epoch { value["executor_epoch"]=json!(epoch); }
    Ok(value)
}

fn project_read(
    request: &WorkbenchRead,
    old: Option<&crate::spellcast::ReadRequest>,
    bytes: &[u8],
) -> Result<Value, Failure> {
    if let Some(old) = old {
        return value(
            super::parse_response(old, bytes).map_err(|_| Failure::known("invalid_response"))?,
        );
    }
    match request {
        WorkbenchRead::Projects {} => {
            let projects: Vec<ProjectSummary> = decode(bytes)?;
            if !unique(projects.iter().map(|p| p.id.as_str()), valid_project_id)
                || projects.iter().any(|p| p.revision == 0)
            {
                return Err(Failure::known("invalid_response"));
            }
            Ok(json!({"projects":projects}))
        }
        WorkbenchRead::Canvas {} => {
            let mut board: BoardView = decode(bytes)?;
            if !unique(
                board.canvas.objects.iter().map(|o| o.id.as_str()),
                valid_canvas_id,
            ) || !unique(
                board.canvas.items.iter().map(|o| o.item_id.as_str()),
                valid_canvas_id,
            ) || !unique(
                board.canvas.compositions.iter().map(|o| o.id.as_str()),
                valid_canvas_id,
            ) || !unique(
                board.canvas.annotations.iter().map(|o| o.id.as_str()),
                valid_canvas_id,
            ) || !unique(board.nodes.iter().map(|o| o.id.as_str()), valid_canvas_id)
                || !unique(board.replies.iter().map(|o| o.id.as_str()), valid_canvas_id)
                || board.canvas.annotations.iter().any(|a| {
                    !valid_canvas_id(&a.anchor.object_id)
                        || a.anchor.content_revision == 0
                        || a.revision == 0
                })
            {
                return Err(Failure::known("invalid_response"));
            }
            // Spellcast 0.4.28 CanvasLayout::sync mirrors a legacy node/reply's
            // actual revision, including its valid zero starting version. Never
            // rebase it or drop the object: accept zero only with the exact
            // existing zero-version reference. Native objects still start at 1.
            let zero_nodes: HashSet<&str> = board
                .nodes
                .iter()
                .filter(|node| node.revision == 0)
                .map(|node| node.id.as_str())
                .collect();
            let zero_replies: HashSet<&str> = board
                .replies
                .iter()
                .filter(|reply| reply.revision == 0)
                .map(|reply| reply.id.as_str())
                .collect();
            if board.canvas.objects.iter().any(|object| {
                object.content_revision == 0
                    && !match &object.content {
                        ContentView::Node { id } => zero_nodes.contains(id.as_str()),
                        ContentView::Reply { id } => zero_replies.contains(id.as_str()),
                        _ => false,
                    }
            }) {
                return Err(Failure::known("invalid_response"));
            }
            for object in &mut board.canvas.objects {
                if let ContentView::Image { src, .. } = &mut object.content {
                    if !safe_image(src) {
                        src.clear();
                    }
                }
            }
            value(board)
        }
        WorkbenchRead::Sigils {} => {
            let sigils: Vec<SigilSummary> = decode(bytes)?;
            if !unique(sigils.iter().map(|s| s.id.as_str()), valid_sigil_id)
                || sigils.iter().any(|s| s.revision == 0)
            {
                return Err(Failure::known("invalid_response"));
            }
            Ok(json!({"sigils":sigils}))
        }
        WorkbenchRead::Sigil { id } => {
            let envelope: SigilEnvelope = decode(bytes)?;
            if envelope.sigil.id != *id
                || envelope.lights.len() != envelope.sigil.plan.steps.len()
                || envelope
                    .sigil
                    .plan
                    .steps
                    .iter()
                    .any(|step| !envelope.lights.contains_key(&step.id))
            {
                return Err(Failure::known("invalid_response"));
            }
            Ok(json!({"sigil":normalized_sigil(envelope.sigil)?,"lights":envelope.lights}))
        }
        WorkbenchRead::BubbleEvents { since } => {
            let events: EventsView = decode(bytes)?;
            let mut previous = *since;
            for event in &events.events {
                if event.seq <= previous
                    || event.seq > events.last_seq
                    || event
                        .bubble_id
                        .as_deref()
                        .is_some_and(|id| !valid_canvas_id(id))
                {
                    return Err(Failure::known("invalid_response"));
                }
                previous = event.seq;
            }
            value(events)
        }
        _ => Err(Failure::known("invalid_request")),
    }
}

fn mutation_result(request: &WorkbenchMutation, bytes: &[u8]) -> Result<ApiReply, Failure> {
    let result = (|| -> Result<ApiReply, Failure> {
        match request {
            WorkbenchMutation::PutRecord {
                project_id,
                id,
                expected_revision,
                ..
            } => {
                let result: RecordEnvelope = decode(bytes)?;
                if !result.record.valid_for(project_id, Some(id))
                    || expected_revision.checked_add(1) != Some(result.record.revision)
                {
                    return Err(Failure::known("invalid_response"));
                }
                Ok(ApiReply::success(
                    json!({"record":result.record,"replayed":result.replayed}),
                ))
            }
            WorkbenchMutation::CanvasBatch {
                request_id,
                reads,
                operations,
            } => {
                // response=receipt returns the bare CanvasBatchResult. An old
                // server may ignore the query and return {result, board}; that
                // incompatible response must remain unknown, never be resent.
                let result: BatchResult = decode(bytes)?;
                let mut keys = HashSet::new();
                if result.request_id != *request_id
                    || result
                        .targets
                        .iter()
                        .any(|t| !valid_canvas_id(&t.id) || !keys.insert((t.kind, &t.id)))
                    || result.targets.is_empty()
                    || reads
                        .iter()
                        .any(|read| !keys.contains(&(read.kind, &read.id)))
                    || operations.iter().any(|operation| {
                        canvas_operation_kinds(operation).iter().any(|kind| {
                            !result.targets.iter().any(|target| {
                                target.kind == *kind && target.id == canvas_operation_id(operation)
                            })
                        })
                    })
                {
                    return Err(Failure::known("invalid_response"));
                }
                let applied = matches!(&result.status, BatchStatus::Applied);
                if applied
                    && result
                        .targets
                        .iter()
                        .any(|target| !matches!(&target.status, TargetState::Ready))
                {
                    return Err(Failure::known("invalid_response"));
                }
                let data = value(result)?;
                if applied {
                    Ok(ApiReply::success(data))
                } else {
                    let mut reply = Failure::known("conflict").reply(Some(request_id));
                    reply.data = Some(data);
                    Ok(reply)
                }
            }
            WorkbenchMutation::SigilCreate { .. } | WorkbenchMutation::SigilPutPlan { .. } => {
                let result: SigilMutationEnvelope = decode(bytes)?;
                if result.sigil_id != result.sigil.id
                    || result.deleted
                    || !matches!(&result.sigil.state, SigilState::Draft)
                    || matches!(request, WorkbenchMutation::SigilPutPlan { sigil_id, .. } if sigil_id != &result.sigil_id)
                    || match request {
                        WorkbenchMutation::SigilCreate { .. } => result.sigil.revision != 1,
                        WorkbenchMutation::SigilPutPlan {
                            expected_revision, ..
                        } => expected_revision.checked_add(1) != Some(result.sigil.revision),
                        _ => false,
                    }
                {
                    return Err(Failure::known("invalid_response"));
                }
                Ok(ApiReply::success(
                    json!({"sigil":normalized_sigil(result.sigil)?,"created":result.created,"replayed":result.replayed}),
                ))
            }
            WorkbenchMutation::BubbleCreate { fields, .. } => {
                let result: BubbleEnvelope = decode(bytes)?;
                if !valid_canvas_id(&result.bubble.id)
                    || result.bubble.node_id != fields.node_id
                    || !matches!(
                        result.outcome.as_str(),
                        "accepted"
                            | "pending"
                            | "not_shown"
                            | "poked"
                            | "replied"
                            | "dismissed"
                            | "expired"
                    )
                {
                    return Err(Failure::known("invalid_response"));
                }
                Ok(ApiReply::success(
                    json!({"bubble":result.bubble,"outcome":result.outcome,"last_seq":result.last_seq}),
                ))
            }
            WorkbenchMutation::SigilClaim { .. }
            | WorkbenchMutation::SigilStartStep { .. }
            | WorkbenchMutation::SigilReportStep { .. }
            | WorkbenchMutation::SigilExecute { .. } => {
                Err(Failure::known("invalid_request"))
            }
        }
    })();
    result.map_err(|failure| Failure::uncertain(failure.code))
}

fn canvas_operation_id(operation: &CanvasOperation) -> &str {
    match operation {
        CanvasOperation::Create { id, .. }
        | CanvasOperation::PatchContent { id, .. }
        | CanvasOperation::Place { id, .. }
        | CanvasOperation::Compose { id, .. }
        | CanvasOperation::Annotate { id, .. }
        | CanvasOperation::RemoveAnnotation { id, .. }
        | CanvasOperation::Ungroup { id, .. } => id,
    }
}

fn canvas_operation_kinds(operation: &CanvasOperation) -> &'static [TargetKind] {
    match operation {
        CanvasOperation::Create { .. } => &[TargetKind::Content, TargetKind::Presentation],
        CanvasOperation::PatchContent { .. } => &[TargetKind::Content],
        CanvasOperation::Place { .. } => &[TargetKind::Presentation],
        CanvasOperation::Compose { .. } | CanvasOperation::Ungroup { .. } => {
            &[TargetKind::Composition]
        }
        CanvasOperation::Annotate { .. } | CanvasOperation::RemoveAnnotation { .. } => {
            &[TargetKind::Annotation]
        }
    }
}

#[tauri::command]
pub async fn spellcast_native_pin(window: tauri::WebviewWindow, app: tauri::AppHandle, state: tauri::State<'_, WorkbenchAccess>) -> Result<bool, String> {
    #[cfg(windows)] { super::client_identity::pin_native_window(window, app, state).await }
    #[cfg(not(windows))] { let _ = (window, app, state); Err("unsupported_platform".into()) }
}
#[tauri::command]
pub async fn spellcast_native_unpin(window: tauri::WebviewWindow, app: tauri::AppHandle, state: tauri::State<'_, WorkbenchAccess>) -> Result<bool, String> {
    #[cfg(windows)] { super::client_identity::unpin_native_window(window, app, state).await }
    #[cfg(not(windows))] { let _ = (window, app, state); Err("unsupported_platform".into()) }
}
#[tauri::command]
pub async fn spellcast_workbench_status(
    state: tauri::State<'_, WorkbenchAccess>,
) -> Result<ApiReply, String> {
    Ok(state.status_authorized(|| true).await)
}
#[tauri::command]
pub async fn spellcast_workbench_set_enabled(
    app: tauri::AppHandle,
    state: tauri::State<'_, WorkbenchAccess>,
    enabled: bool,
) -> Result<ApiReply, String> {
    let reply = state.set_enabled_authorized(enabled, || true).await;
    crate::settings::announce_settings(&app);
    Ok(reply)
}
#[tauri::command]
pub async fn spellcast_workbench_read(
    state: tauri::State<'_, WorkbenchAccess>,
    request: WorkbenchRead,
) -> Result<ApiReply, String> {
    Ok(state.inner().read(request).await)
}
#[tauri::command]
pub async fn spellcast_workbench_mutate(
    state: tauri::State<'_, WorkbenchAccess>,
    request: WorkbenchMutation,
) -> Result<ApiReply, String> {
    Ok(state.inner().mutate(request).await)
}

#[cfg(test)]
#[path = "workbench_tests.rs"]
mod tests;
