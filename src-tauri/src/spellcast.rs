//! Opt-in, process-scoped access to Spellcast project knowledge.
//!
//! This module deliberately has no mutation, credential, arbitrary URL, or raw
//! JSON forwarding surface. The allowlist is loaded once during app startup.

use serde::{Deserialize, Serialize};
use std::{collections::HashSet, time::Duration};

pub mod workbench;
pub(crate) mod connection;
pub(crate) mod client_write;
#[cfg(windows)]
pub(crate) mod client_identity;

const READ_PROJECTS_ENV: &str = "CCGUI_SPELLCAST_READ_PROJECTS";
const ORIGIN: &str = "http://127.0.0.1:47194";
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_CONFIG_BYTES: usize = 64 * 1024;
const MAX_LABEL_BYTES: usize = 512;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

fn error(code: &str) -> String {
    format!("[spellcast:{code}]")
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectInfo {
    pub project_id: String,
    pub label: String,
}

#[derive(Debug, Serialize)]
pub struct AccessInfo {
    pub enabled: bool,
    pub projects: Vec<ProjectInfo>,
}

/// The web bridge may read this state, but cannot modify its startup allowlist.
pub struct SpellcastAccess {
    projects: Result<Vec<ProjectInfo>, ()>,
    client: Result<reqwest::Client, ()>,
    origin: reqwest::Url,
}

impl SpellcastAccess {
    pub fn from_env() -> Self {
        let config = match std::env::var(READ_PROJECTS_ENV) {
            Ok(value) => parse_projects(Some(&value)),
            Err(std::env::VarError::NotPresent) => Ok(Vec::new()),
            Err(std::env::VarError::NotUnicode(_)) => Err(()),
        };
        Self::new(config, ORIGIN, REQUEST_TIMEOUT)
    }

    fn new(projects: Result<Vec<ProjectInfo>, ()>, origin: &str, timeout: Duration) -> Self {
        Self {
            projects,
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(timeout)
                .build()
                .map_err(|_| ()),
            // All callers are internal constants or isolated loopback fixtures.
            origin: reqwest::Url::parse(origin).expect("internal Spellcast origin is valid"),
        }
    }

    pub fn info(&self) -> Result<AccessInfo, String> {
        let projects = self
            .projects
            .as_ref()
            .map_err(|_| error("invalid_config"))?;
        Ok(AccessInfo {
            enabled: !projects.is_empty(),
            projects: projects.clone(),
        })
    }

    pub async fn query(&self, request: ReadRequest) -> Result<QueryResult, String> {
        // Authorization precedes parameter validation, client use, and network IO.
        let projects = self
            .projects
            .as_ref()
            .map_err(|_| error("invalid_config"))?;
        if projects.is_empty() {
            return Err(error("disabled"));
        }
        if !projects
            .iter()
            .any(|project| project.project_id == request.project_id)
        {
            return Err(error("forbidden"));
        }
        request.validate()?;
        let client = self.client.as_ref().map_err(|_| error("unavailable"))?;
        let url = self.request_url(&request);
        let mut response = client.get(url).send().await.map_err(network_error)?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(error("forbidden")),
            404 => return Err(error("not_found")),
            _ => return Err(error("upstream")),
        }
        if response
            .content_length()
            .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
        {
            return Err(error("response_too_large"));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network_error)? {
            if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
                return Err(error("response_too_large"));
            }
            body.extend_from_slice(&chunk);
        }
        parse_response(&request, &body)
    }

    fn request_url(&self, request: &ReadRequest) -> reqwest::Url {
        let mut url = self.origin.clone();
        {
            let mut path = url
                .path_segments_mut()
                .expect("HTTP origin supports path segments");
            path.clear()
                .extend(["api", "projects", request.project_id.as_str()]);
            match request.view {
                ReadView::Records => {
                    path.push("records");
                }
                ReadView::Objects => {
                    path.push("objects");
                }
                ReadView::Record => {
                    path.extend(["records", request.id.as_deref().unwrap()]);
                }
                ReadView::History => {
                    path.extend(["history", "record", request.id.as_deref().unwrap()]);
                }
            }
        }
        if request.view == ReadView::Records {
            url.query_pairs_mut()
                .append_pair("query", request.query.as_deref().unwrap_or(""))
                .append_pair("status", request.status.as_deref().unwrap_or(""))
                .append_pair(
                    "archived",
                    if request.include_archived.unwrap_or(false) {
                        "true"
                    } else {
                        "false"
                    },
                );
        }
        url
    }
}

fn parse_projects(config: Option<&str>) -> Result<Vec<ProjectInfo>, ()> {
    let Some(config) = config else {
        return Ok(Vec::new());
    };
    if config.len() > MAX_CONFIG_BYTES {
        return Err(());
    }
    let projects: Vec<ProjectInfo> = serde_json::from_str(config).map_err(|_| ())?;
    if projects.len() > 32 {
        return Err(());
    }
    let mut seen = HashSet::new();
    for project in &projects {
        if !valid_project_id(&project.project_id)
            || project.label.trim().is_empty()
            || project.label.len() > MAX_LABEL_BYTES
            || project.label.chars().any(char::is_control)
            || !seen.insert(&project.project_id)
        {
            return Err(());
        }
    }
    Ok(projects)
}

fn valid_project_id(id: &str) -> bool {
    id.len() <= 256 && uuid::Uuid::parse_str(id).is_ok()
}

// Local IDs are upstream free text. Preserve Unicode and namespaced IDs while
// excluding URL delimiters, control characters, and URL dot segments.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id != "."
        && id != ".."
        && id.trim() == id
        && !id
            .chars()
            .any(|character| character.is_control() || "/\\?#%".contains(character))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadView {
    Records,
    Objects,
    Record,
    History,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadRequest {
    pub project_id: String,
    pub view: ReadView,
    pub id: Option<String>,
    pub query: Option<String>,
    pub status: Option<String>,
    pub include_archived: Option<bool>,
}

impl ReadRequest {
    fn validate(&self) -> Result<(), String> {
        let needs_id = matches!(self.view, ReadView::Record | ReadView::History);
        if !valid_project_id(&self.project_id)
            || (needs_id && !self.id.as_deref().is_some_and(valid_id))
            || (!needs_id && self.id.is_some())
            || self.query.as_ref().is_some_and(|query| query.len() > 512)
            || self.status.as_deref().is_some_and(|status| {
                !matches!(
                    status,
                    "" | "planned" | "active" | "blocked" | "done" | "cancelled"
                )
            })
            || (self.view != ReadView::Records
                && (self.query.is_some()
                    || self.status.is_some()
                    || self.include_archived.is_some()))
        {
            return Err(error("invalid_request"));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordStatus {
    Planned,
    Active,
    Blocked,
    Done,
    Cancelled,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SourceReference {
    pub label: String,
    pub uri: String,
    pub version: String,
}

/// Explicit DTOs discard upstream provenance and unknown fields at every depth.
#[derive(Debug, Deserialize, Serialize)]
pub struct WorkRecord {
    pub id: String,
    pub project_id: String,
    pub revision: u64,
    pub archived: bool,
    pub title: String,
    pub goal: String,
    pub scope: String,
    pub status: RecordStatus,
    pub result: String,
    pub boundaries: String,
    pub next_step: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    pub references: Vec<SourceReference>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl WorkRecord {
    fn valid_for(&self, project_id: &str, id: Option<&str>) -> bool {
        self.project_id == project_id
            && valid_id(&self.id)
            && self.revision > 0
            && id.map_or(true, |id| self.id == id)
            && self.object_id.as_deref().map_or(true, valid_id)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DevelopmentObject {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub kind: String,
    pub revision: u64,
    pub archived: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryKind {
    Record,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct RecordHistory {
    pub kind: HistoryKind,
    pub project_id: String,
    pub id: String,
    pub revision: u64,
    pub at_ms: u64,
    pub operation: String,
    pub snapshot: WorkRecord,
}

#[derive(Debug, Serialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum QueryResult {
    Records { records: Vec<WorkRecord> },
    Objects { objects: Vec<DevelopmentObject> },
    Record { record: WorkRecord },
    History { history: Vec<RecordHistory> },
}

fn parse_response(request: &ReadRequest, body: &[u8]) -> Result<QueryResult, String> {
    let invalid = || error("invalid_response");
    match request.view {
        ReadView::Records => {
            let records: Vec<WorkRecord> = serde_json::from_slice(body).map_err(|_| invalid())?;
            let mut ids = HashSet::new();
            if records.iter().any(|record| {
                !record.valid_for(&request.project_id, None) || !ids.insert(&record.id)
            }) {
                return Err(invalid());
            }
            Ok(QueryResult::Records { records })
        }
        ReadView::Objects => {
            let objects: Vec<DevelopmentObject> =
                serde_json::from_slice(body).map_err(|_| invalid())?;
            let mut ids = HashSet::new();
            if objects.iter().any(|object| {
                object.project_id != request.project_id
                    || !valid_id(&object.id)
                    || object.revision == 0
                    || !ids.insert(&object.id)
            }) {
                return Err(invalid());
            }
            Ok(QueryResult::Objects { objects })
        }
        ReadView::Record => {
            let record: WorkRecord = serde_json::from_slice(body).map_err(|_| invalid())?;
            if !record.valid_for(&request.project_id, request.id.as_deref()) {
                return Err(invalid());
            }
            Ok(QueryResult::Record { record })
        }
        ReadView::History => {
            let history: Vec<RecordHistory> =
                serde_json::from_slice(body).map_err(|_| invalid())?;
            let mut revisions = HashSet::new();
            if history.iter().any(|item| {
                item.project_id != request.project_id
                    || Some(item.id.as_str()) != request.id.as_deref()
                    || !item
                        .snapshot
                        .valid_for(&request.project_id, request.id.as_deref())
                    || item.revision == 0
                    || item.revision != item.snapshot.revision
                    || !revisions.insert(item.revision)
            }) {
                return Err(invalid());
            }
            Ok(QueryResult::History { history })
        }
    }
}

fn network_error(source: reqwest::Error) -> String {
    error(if source.is_timeout() {
        "timeout"
    } else {
        "unavailable"
    })
}

#[tauri::command]
pub async fn spellcast_status(state: tauri::State<'_, workbench::WorkbenchAccess>) -> Result<AccessInfo, String> {
    state.legacy_status_authorized(|| true).await
}

#[tauri::command]
pub async fn spellcast_query(
    state: tauri::State<'_, workbench::WorkbenchAccess>,
    request: ReadRequest,
) -> Result<serde_json::Value, String> {
    state.legacy_query_authorized(request, || true).await
}

#[cfg(test)]
#[path = "spellcast/tests.rs"]
mod tests;
