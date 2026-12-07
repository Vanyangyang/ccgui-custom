//! Account quotas come from Codex's official app-server, independently of token usage.
//! Cache keys use local account identity and normalized configuration hashes; credentials are never persisted or logged.
use crate::claude_quota::{QuotaAccount, QuotaWindow, QuotaWindows};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
mod persistence;

const COOLDOWN: Duration = Duration::from_secs(120);
const MAX_CACHE_AGE: u64 = 3600;
const MAX_BINDINGS: usize = 16;
pub(crate) const OBSERVATION_EVENT: &str = "codex-quota://observation";

/// Only validated percentages/timestamps cross the worker boundary. No auth
/// paths, account identity, raw app-server params or credentials enter a journal.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    stamp: String,
    observed_at_ms: u64,
    update: ObservationUpdate,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum ObservationUpdate {
    Limits { windows: QuotaWindows },
    AccountChanged,
}

/// Read-only credit balance. The balance string is display text from the
/// official usage read and is validated before it crosses IPC.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CodexCredits {
    pub has_credits: bool,
    pub unlimited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<String>,
}

/// Count of available rate-limit reset chances. This module never redeems one.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CodexResetCredits {
    pub available_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_expires_at: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CodexQuotaSnapshot {
    pub status: &'static str,
    pub windows: QuotaWindows,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<QuotaAccount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<CodexCredits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_credits: Option<CodexResetCredits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collected_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'static str>,
}

impl CodexQuotaSnapshot {
    fn unavailable(code: &'static str) -> Self {
        Self {
            status: "unavailable",
            error_code: Some(code),
            ..Default::default()
        }
    }

    fn expire(&mut self, now: u64) {
        if self.collected_at.is_none_or(|at| at > now) {
            self.windows = QuotaWindows::default();
        }
        if self.collected_at.is_none_or(|at| at > now || now - at >= MAX_CACHE_AGE) {
            self.credits = None;
            self.reset_credits = None;
        }
        if self.windows == QuotaWindows::default() {
            self.status = "unavailable";
            self.error_code.get_or_insert("quota_not_available");
        } else if [&self.windows.five_hour, &self.windows.seven_day]
            .into_iter().flatten().any(|w| w.resets_at.is_some_and(|at| at <= now))
            || self
            .collected_at
            .is_some_and(|at| at > now || now.saturating_sub(at) >= COOLDOWN.as_secs())
        {
            self.status = "stale";
        }
    }
}

#[derive(Default)]
pub(crate) struct QueryResult {
    pub windows: QuotaWindows,
    pub account: Option<QuotaAccount>,
    pub credits: Option<CodexCredits>,
    pub reset_credits: Option<CodexResetCredits>,
}

#[derive(Clone)]
pub(crate) struct Binding {
    stamp: String,
    legacy_stamp: Option<String>,
    auth_identity: Option<String>,
    provider: Option<String>,
    pub home: PathBuf,
    pub run_dir: PathBuf,
    pub workspace: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BindingStatus { Current, Changed, Unavailable }

impl From<bool> for BindingStatus {
    fn from(current: bool) -> Self {
        if current { Self::Current } else { Self::Changed }
    }
}

impl Binding {
    pub(crate) fn status(&self) -> BindingStatus {
        match binding(self.provider.as_deref(), Some(&self.workspace)) {
            Ok(other) => self.compare(&other),
            Err(_) => BindingStatus::Unavailable,
        }
    }

    fn compare(&self, other: &Binding) -> BindingStatus {
        if other.stamp == self.stamp { return BindingStatus::Current; }
        // A partial auth/config rewrite or a route change cannot by itself
        // prove that the previously saved account was revoked.
        match (&self.auth_identity, &other.auth_identity) {
            (Some(old), Some(new)) if old != new => BindingStatus::Changed,
            _ => BindingStatus::Unavailable,
        }
    }

    pub(crate) fn current(&self) -> bool {
        self.status() == BindingStatus::Current
    }
}

fn native_provider(provider: Option<&str>) -> bool {
    let Ok(config) = crate::config::read_config() else {
        return false;
    };
    let Some(section) = config.section("codex") else {
        return false;
    };
    let id = provider
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| section.current.as_deref().unwrap_or("").trim());
    matches!(
        id,
        "" | crate::config::LOCAL_PROVIDER_ID | crate::config::LEGACY_LOCAL_CONFIG_TOML_ID
    )
}

/// Validate the effective provider too: a local channel can still select a relay.
pub(crate) fn official_config(config: &Value) -> bool {
    let Some(object) = config.as_object() else {
        return false;
    };
    // Keyring/auto/external auth may change without touching auth.json. Do not
    // reuse account labels or usage when this metadata binding cannot verify it.
    if object
        .get("cli_auth_credentials_store")
        .is_some_and(|v| !v.is_null() && v.as_str() != Some("file"))
    {
        return false;
    }
    if object
        .get("model_provider")
        .is_some_and(|v| !v.is_null() && v.as_str() != Some("openai"))
    {
        return false;
    }
    if object.get("chatgpt_base_url").is_some_and(|v| {
        !v.is_null()
            && !matches!(
                v.as_str(),
                Some("https://chatgpt.com/backend-api") | Some("https://chatgpt.com/backend-api/")
            )
    }) {
        return false;
    }
    if let Some(provider) = config.pointer("/model_providers/openai") {
        if !provider.is_object()
            || [
                "base_url",
                "env_key",
                "experimental_bearer_token",
                "http_headers",
                "env_http_headers",
                "auth",
            ]
            .iter()
            .any(|key| provider.get(key).is_some_and(|v| !v.is_null()))
            || provider
                .get("requires_openai_auth")
                .and_then(Value::as_bool)
                == Some(false)
        {
            return false;
        }
    }
    if let Some(profile) = object.get("profile").and_then(Value::as_str) {
        let Some(selected) = config.get("profiles").and_then(|p| p.get(profile)) else {
            return false;
        };
        if selected.get("profile").is_some() || !official_config(selected) {
            return false;
        }
    }
    true
}

fn stamp_file_metadata(stamp: &mut String, path: &Path) -> Result<(), &'static str> {
    stamp.push_str(&path.to_string_lossy());
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            stamp.push_str(&format!("|{}:{:?};", meta.len(), meta.modified().ok()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => stamp.push_str("|missing;"),
        _ => return Err("auth_metadata_unavailable"),
    }
    Ok(())
}

/// Extract only a stable local account identity. Tokens and claims stay in
/// memory; unsupported authentication formats retain the older metadata key.
fn stable_auth_identity(bytes: &[u8]) -> Option<String> {
    use base64::Engine;

    let auth: Value = serde_json::from_slice(bytes).ok()?;
    if auth.get("auth_mode").is_some_and(|v| !v.is_null() && v.as_str() != Some("chatgpt"))
        || ["OPENAI_API_KEY", "agent_identity", "personal_access_token", "bedrock_api_key", "bedrock_access_keys"]
            .iter().any(|key| auth.get(*key).is_some_and(|v| !v.is_null()))
        || !auth.pointer("/tokens/access_token").and_then(Value::as_str).is_some_and(|v| !v.is_empty())
    {
        return None;
    }
    let valid_identity = |s: &str| !s.is_empty() && s.len() <= 1024 && s.trim() == s && !s.chars().any(char::is_control);
    let account = auth.pointer("/tokens/account_id").and_then(Value::as_str).filter(|s| valid_identity(s))?;
    let token = auth.pointer("/tokens/id_token").and_then(Value::as_str)?;
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if header.is_empty() || payload.is_empty() || signature.is_empty() || parts.next().is_some() { return None; }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&decoded).ok()?;
    let subject = claims.get("sub").and_then(Value::as_str).filter(|s| valid_identity(s))?;
    let mut hash = Sha256::new();
    hash.update(b"ccgui-codex-account-v1\0");
    for value in [account, subject] {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    Some(format!("{:x}", hash.finalize()))
}

/// Return the old metadata fragment as well, so an exactly matching cache can
/// be migrated. Check the file on both sides of the read to avoid associating
/// one account's old metadata with a different account during a switch.
fn stamp_file(stamp: &mut String, path: &Path) -> Result<(String, Option<String>), &'static str> {
    use std::io::Read;

    const MAX_AUTH_BYTES: u64 = 128 * 1024;
    let mut legacy = String::new();
    stamp_file_metadata(&mut legacy, path)?;
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path)
        .and_then(|file| file.take(MAX_AUTH_BYTES + 1).read_to_end(&mut bytes));
    let mut after = String::new();
    stamp_file_metadata(&mut after, path)?;
    if legacy != after { return Err("auth_metadata_unavailable"); }
    let identity = read.ok().filter(|_| bytes.len() <= MAX_AUTH_BYTES as usize)
        .and_then(|_| stable_auth_identity(&bytes));
    if let Some(identity) = identity.as_ref() {
        stamp.push_str(&format!("{}|identity-v1:{identity};", path.to_string_lossy()));
    } else {
        stamp.push_str(&legacy);
    }
    Ok((legacy, identity))
}

fn stamp_config(stamp: &mut String, path: &Path) -> Result<(), &'static str> {
    stamp.push_str(&path.to_string_lossy());
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let config: toml::Value =
                toml::from_str(&text).map_err(|_| "unsupported_auth_context")?;
            let mut value = serde_json::to_value(config).map_err(|_| "unsupported_auth_context")?;
            if !official_config(&value) {
                return Err("provider_auth_unavailable");
            }
            strip_display_model_options(&mut value);
            let normalized = serde_json::to_vec(&value).map_err(|_| "unsupported_auth_context")?;
            stamp.push_str(&format!("|{:x};", Sha256::digest(normalized)));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => stamp.push_str("|missing;"),
        Err(_) => return Err("auth_metadata_unavailable"),
    }
    Ok(())
}

fn strip_display_model_options(config: &mut Value) {
    let Some(object) = config.as_object_mut() else { return; };
    for key in ["model", "model_reasoning_effort", "model_reasoning_summary", "model_verbosity", "service_tier"] {
        object.remove(key);
    }
    if let Some(profiles) = object.get_mut("profiles").and_then(Value::as_object_mut) {
        for profile in profiles.values_mut() {
            strip_display_model_options(profile);
        }
    }
}

/// Only isolate a workspace when it actually contains a project-level
/// `.codex/config.toml` above it (stopping at `user_home` or `home`). Ordinary
/// workspaces share one account-wide quota cache and cooldown.
fn stamp_workspace_configs(
    stamp: &mut String,
    home: &Path,
    user_home: Option<&Path>,
    workspace: &Path,
) -> Result<bool, &'static str> {
    let global_config = home.join("config.toml");
    let mut has_override = false;
    for ancestor in workspace.ancestors() {
        if ancestor == home || user_home.is_some_and(|uh| ancestor == uh) {
            break;
        }
        let config = ancestor.join(".codex/config.toml");
        if config == global_config {
            continue;
        }
        match std::fs::metadata(&config) {
            Ok(meta) if meta.is_file() => {
                has_override = true;
                stamp.push_str("|ws:");
                stamp_config(stamp, &config)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("auth_metadata_unavailable"),
        }
    }
    Ok(has_override)
}

pub(crate) fn binding(
    provider: Option<&str>,
    workspace: Option<&Path>,
) -> Result<Binding, &'static str> {
    if !native_provider(provider) {
        return Err("custom_channel");
    }
    // These override the native account/provider independently of the GUI channel.
    if [
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "CHATGPT_BASE_URL",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
    {
        return Err("provider_auth_unavailable");
    }
    let home = crate::engine::codex_home();
    if !home.join("auth.json").is_file() {
        return Err("auth_metadata_unavailable");
    }
    let workspace = workspace.unwrap_or(&home);
    let name = workspace.to_string_lossy().to_lowercase();
    if name.starts_with("wsl:")
        || name.starts_with("ssh:")
        || name.starts_with("\\\\wsl")
        || !workspace.is_absolute()
    {
        return Err("unsupported_auth_context");
    }
    let workspace = std::fs::canonicalize(workspace).map_err(|_| "unsupported_auth_context")?;
    let canonical_home = std::fs::canonicalize(&home).unwrap_or_else(|_| home.clone());
    let user_home = crate::development_profile::home()
        .or_else(dirs::home_dir)
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    let mut stamp = format!("{}|", home.display());
    let mut legacy_stamp = stamp.clone();
    let (legacy_auth, auth_identity) = stamp_file(&mut stamp, &home.join("auth.json"))?;
    legacy_stamp.push_str(&legacy_auth);
    let mut config_stamp = String::new();
    stamp_config(&mut config_stamp, &home.join("config.toml"))?;
    let has_workspace_override = stamp_workspace_configs(
        &mut config_stamp,
        &canonical_home,
        user_home.as_deref(),
        &workspace,
    )?;
    stamp.push_str(&config_stamp);
    legacy_stamp.push_str(&config_stamp);
    let stamp = format!("{:x}", Sha256::digest(stamp.as_bytes()));
    let legacy_stamp = format!("{:x}", Sha256::digest(legacy_stamp.as_bytes()));
    let run_dir = if has_workspace_override {
        workspace.clone()
    } else {
        home.clone()
    };
    Ok(Binding {
        legacy_stamp: (legacy_stamp != stamp).then_some(legacy_stamp),
        auth_identity,
        stamp,
        provider: provider.map(str::to_owned),
        home,
        run_dir,
        workspace,
    })
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn parse_window(value: &Value, now: u64) -> Option<(u64, QuotaWindow)> {
    let duration = value.get("windowDurationMins")?.as_u64()?;
    if !matches!(duration, 300 | 10080) {
        return None;
    }
    let used = value.get("usedPercent")?.as_f64()?;
    if !used.is_finite() || !(0.0..=100.0).contains(&used) {
        return None;
    }
    let reset = match value.get("resetsAt").filter(|v| !v.is_null()) {
        Some(value) => {
            let time = value.as_u64()?;
            // JavaScript Date range; epoch seconds must remain representable.
            if time <= now || time > 8_640_000_000_000 {
                return None;
            }
            Some(time)
        }
        None => None,
    };
    Some((
        duration,
        QuotaWindow {
            used_percentage: used,
            resets_at: reset,
        },
    ))
}

/// Only the Codex bucket is relevant; never combine a model-specific bucket
/// with the main subscription or assume that `secondary` always means weekly.
pub(crate) fn parse_limits(value: &Value, now: u64) -> Option<QuotaWindows> {
    let limits = if let Some(buckets) = value.get("rateLimitsByLimitId").filter(|v| !v.is_null()) {
        buckets.get("codex")?
    } else {
        value.get("rateLimits")?
    };
    if limits
        .get("limitId")
        .and_then(Value::as_str)
        .is_some_and(|id| id != "codex")
    {
        return None;
    }
    if !limits.is_object() {
        return None;
    }
    let mut windows = QuotaWindows::default();
    for key in ["primary", "secondary"] {
        if let Some((duration, window)) = limits.get(key).and_then(|v| parse_window(v, now)) {
            let slot = if duration == 300 {
                &mut windows.five_hour
            } else {
                &mut windows.seven_day
            };
            // Contradictory duplicate windows cannot be shown as an exact value.
            if slot.is_some() {
                return None;
            }
            *slot = Some(window);
        }
    }
    Some(windows)
}

/// Credit balance and reset-chance count from the usage read. Both are
/// informational: absence stays `None` and is never shown as zero.
pub(crate) fn parse_credits(
    value: &Value,
    now: u64,
) -> (Option<CodexCredits>, Option<CodexResetCredits>) {
    let bucket = if let Some(buckets) = value.get("rateLimitsByLimitId").filter(|v| !v.is_null()) {
        buckets.get("codex")
    } else {
        value.get("rateLimits")
    };
    let credits = bucket
        .and_then(|b| b.get("credits"))
        .filter(|c| c.is_object())
        .and_then(|c| {
            let has_credits = c.get("hasCredits")?.as_bool()?;
            let unlimited = c.get("unlimited").and_then(Value::as_bool).unwrap_or(false);
            let balance = c
                .get("balance")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|b| {
                    !b.is_empty()
                        && b.len() <= 32
                        && b.chars().all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '-' | ','))
                })
                .map(str::to_owned);
            Some(CodexCredits { has_credits, unlimited, balance })
        });
    let reset_credits = value
        .get("rateLimitResetCredits")
        .filter(|v| v.is_object())
        .and_then(|summary| {
            let available_count = summary.get("availableCount")?.as_u64()?;
            let next_expires_at = summary
                .get("credits")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|c| c.get("status").and_then(Value::as_str) == Some("available"))
                .filter_map(|c| c.get("expiresAt").and_then(Value::as_u64))
                .filter(|at| *at > now && *at <= 8_640_000_000_000)
                .min();
            Some(CodexResetCredits { available_count, next_expires_at })
        });
    (credits, reset_credits)
}

pub(crate) fn parse_account(value: &Value) -> Result<Option<QuotaAccount>, &'static str> {
    let account = value.get("account").ok_or("provider_auth_unavailable")?;
    if account.get("type").and_then(Value::as_str) != Some("chatgpt") {
        return Err("provider_auth_unavailable");
    }
    let Some(plan) = account
        .get("planType")
        .and_then(Value::as_str)
        .filter(|p| !p.trim().is_empty() && p.len() <= 128)
    else {
        return Ok(None);
    };
    let email = account
        .get("email")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= 320)
        .map(str::to_owned);
    Ok(Some(QuotaAccount {
        email,
        plan: plan.to_owned(),
    }))
}

#[derive(Default)]
struct Entry {
    binding: Option<Binding>,
    snapshot: Option<CodexQuotaSnapshot>,
    observed_at_ms: u64,
    auth_checked_at_ms: u64,
    last_attempt: Option<Instant>,
    revision: u64,
    auth_revision: u64,
    verified: bool,
    identity_hash: Option<String>,
}

#[derive(Default)]
pub struct CodexQuotaState {
    cache: Mutex<HashMap<String, Entry>>,
    query: tokio::sync::Mutex<()>,
    changed: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    persistence_path: Option<PathBuf>,
    persistence_enabled: std::sync::atomic::AtomicBool,
    persistence_loaded: std::sync::atomic::AtomicBool,
    persistence_dirty: std::sync::atomic::AtomicBool,
    persistence_warned: std::sync::atomic::AtomicBool,
    post_turn_scheduled: std::sync::atomic::AtomicBool,
}
pub static STATE: LazyLock<Arc<CodexQuotaState>> =
    LazyLock::new(|| Arc::new(CodexQuotaState {
        persistence_path: if cfg!(any(test, feature = "test-harness")) {
            None
        } else if crate::paths::is_dev_profile() || dirs::home_dir().is_some() {
            Some(crate::paths::app_home().join("codex-quota-cache.json"))
        } else { None },
        ..Default::default()
    }));

fn identity_hash(account: Option<&QuotaAccount>) -> Option<String> {
    account.and_then(|a| a.email.as_ref())
        .map(|email| format!("{:x}", Sha256::digest(email.as_bytes())))
}

fn merge_account(old: Option<&QuotaAccount>, new: Option<QuotaAccount>) -> Option<QuotaAccount> {
    new.map(|mut account| {
        if account.email.is_none() { account.email = old.and_then(|a| a.email.clone()); }
        account
    }).or_else(|| old.cloned())
}

/// Missing windows retain their original age, never the newer window's age.
fn merge_windows(old: Option<&CodexQuotaSnapshot>, mut windows: QuotaWindows, at: u64)
    -> (QuotaWindows, u64, bool)
{
    let mut retained = false;
    if let Some(old) = old {
        for (new, previous) in [(&mut windows.five_hour, &old.windows.five_hour),
            (&mut windows.seven_day, &old.windows.seven_day)] {
            if new.is_none() && previous.is_some() {
                *new = previous.clone();
                retained = true;
            }
        }
        if retained { return (windows, old.collected_at.unwrap_or(at).min(at), true); }
    }
    (windows, at, false)
}

pub(crate) fn install_events(app: &tauri::AppHandle) {
    use crate::event_sink::Emit;
    use tauri::Manager;
    // Only the native host owns the disk cache. Workers publish sanitized
    // observations; they must never restore or overwrite host persistence.
    STATE.persistence_enabled.store(true, std::sync::atomic::Ordering::Relaxed);
    let emitters = Arc::clone(&app.state::<crate::AppState>().emitters);
    *STATE.changed.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(move || {
        emitters.emit_json("codex-quota://changed", "null");
    }));
}

impl CodexQuotaState {
    fn discard_binding(&self, stamp: &str) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        self.restore(&mut cache);
        cache.remove(stamp);
        self.persist_revocation(&cache);
    }

    fn register_binding(&self, binding: &Binding) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        self.restore(&mut cache);
        // Only the exact old key for the current auth file and config is safe
        // to migrate. An email match alone cannot identify a workspace/account.
        let migrated = if !cache.contains_key(&binding.stamp) {
            binding.legacy_stamp.as_ref().and_then(|old| cache.remove(old)).is_some_and(|entry| {
                cache.insert(binding.stamp.clone(), entry);
                true
            })
        } else {
            false
        };
        if cache.len() >= MAX_BINDINGS && !cache.contains_key(&binding.stamp) {
            if let Some(oldest) = cache.iter().min_by_key(|(_, entry)| entry.last_attempt).map(|(key, _)| key.clone()) {
                cache.remove(&oldest);
            }
        }
        cache.entry(binding.stamp.clone()).or_default().binding = Some(binding.clone());
        if migrated { self.persist(&cache); }
    }

    fn notify(&self) {
        if let Some(callback) = self
            .changed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            callback();
        }
    }

    fn cached<S: Into<BindingStatus>>(&self, stamp: &str, current: impl Fn() -> S) -> CodexQuotaSnapshot {
        match current().into() {
            BindingStatus::Current => {}
            BindingStatus::Changed => {
                self.invalidate_account_at(stamp, now_millis());
                return CodexQuotaSnapshot::unavailable("auth_changed");
            }
            BindingStatus::Unavailable => return CodexQuotaSnapshot::unavailable("auth_metadata_unavailable"),
        }
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        self.restore(&mut cache);
        if self.persistence_dirty.load(std::sync::atomic::Ordering::Relaxed) {
            self.persist(&cache);
        }
        let mut result = cache.get(stamp)
            .and_then(|entry| entry.snapshot.clone())
            .unwrap_or_else(|| CodexQuotaSnapshot::unavailable("not_loaded"));
        drop(cache);
        result.expire(now_seconds());
        match current().into() {
            BindingStatus::Current => {}
            BindingStatus::Changed => {
                self.invalidate_account_at(stamp, now_millis());
                return CodexQuotaSnapshot::unavailable("auth_changed");
            }
            BindingStatus::Unavailable => return CodexQuotaSnapshot::unavailable("auth_metadata_unavailable"),
        }
        result
    }

    fn query_binding_failure(&self, stamp: &str, status: BindingStatus) -> Option<CodexQuotaSnapshot> {
        match status {
            BindingStatus::Current => None,
            BindingStatus::Changed => {
                self.discard_binding(stamp);
                Some(CodexQuotaSnapshot::unavailable("auth_changed"))
            }
            BindingStatus::Unavailable => {
                if let Some(entry) = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get_mut(stamp) {
                    entry.last_attempt = None;
                }
                Some(CodexQuotaSnapshot::unavailable("auth_metadata_unavailable"))
            }
        }
    }

    #[cfg(test)]
    fn ingest(&self, stamp: &str, windows: QuotaWindows, current: impl Fn() -> bool) {
        self.ingest_at(stamp, windows, now_millis(), current);
    }

    fn ingest_at(
        &self,
        stamp: &str,
        windows: QuotaWindows,
        observed_at_ms: u64,
        current: impl Fn() -> bool,
    ) {
        // A sparse notification with no supported window is not a revocation.
        // Keep the last validated sample and its original freshness timestamp.
        if windows == QuotaWindows::default() || !current() {
            return;
        }
        {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            // A query must first verify the effective config and ChatGPT auth.
            let Some(entry) = cache.get_mut(stamp).filter(|e| e.verified) else {
                return;
            };
            if observed_at_ms < entry.observed_at_ms || !current() {
                return;
            }
            let (windows, collected_at, retained) = merge_windows(entry.snapshot.as_ref(), windows, observed_at_ms / 1000);
            entry.snapshot = Some(CodexQuotaSnapshot {
                status: if retained { "stale" } else { "ready" },
                windows,
                account: entry.snapshot.as_ref().and_then(|s| s.account.clone()),
                credits: entry.snapshot.as_ref().and_then(|s| s.credits.clone()),
                reset_credits: entry.snapshot.as_ref().and_then(|s| s.reset_credits.clone()),
                collected_at: Some(collected_at),
                source: Some("codex_app_server"),
                error_code: None,
            });
            entry.revision = entry.revision.wrapping_add(1);
            entry.observed_at_ms = observed_at_ms;
            self.persist(&cache);
        }
        self.notify();
    }

    async fn read_bound<S: Into<BindingStatus>>(
        &self,
        stamp: &str,
        query: impl std::future::Future<Output = Result<QueryResult, &'static str>>,
        current: impl Fn() -> S,
    ) -> CodexQuotaSnapshot {
        let _query = self.query.lock().await;
        if let Some(failure) = self.query_binding_failure(stamp, current().into()) { return failure; }
        let (revision, auth_revision, query_started_at_ms) = {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            self.restore(&mut cache);
            if cache.len() >= MAX_BINDINGS && !cache.contains_key(stamp) {
                if let Some(oldest) = cache.iter().min_by_key(|(_, entry)| entry.last_attempt).map(|(key, _)| key.clone()) {
                    cache.remove(&oldest);
                }
            }
            let entry = cache.entry(stamp.to_owned()).or_default();
            if entry.last_attempt.is_some_and(|at| at.elapsed() < COOLDOWN) {
                drop(cache);
                return self.cached(stamp, current);
            }
            entry.last_attempt = Some(Instant::now());
            (entry.revision, entry.auth_revision, now_millis())
        };
        let result = tokio::time::timeout(Duration::from_secs(25), query)
            .await
            .unwrap_or(Err("query_timeout"));
        if let Some(failure) = self.query_binding_failure(stamp, current().into()) { return failure; }
        let snapshot = {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            match current().into() {
                BindingStatus::Current => {}
                BindingStatus::Changed => {
                    cache.remove(stamp);
                    self.persist_revocation(&cache);
                    return CodexQuotaSnapshot::unavailable("auth_changed");
                }
                BindingStatus::Unavailable => {
                    if let Some(entry) = cache.get_mut(stamp) { entry.last_attempt = None; }
                    return CodexQuotaSnapshot::unavailable("auth_metadata_unavailable");
                }
            }
            let entry = cache.entry(stamp.to_owned()).or_default();
            if entry.auth_revision != auth_revision {
                return CodexQuotaSnapshot::unavailable("auth_changed");
            }
            let mut revoke_persisted = false;
            let snapshot = match result {
                Ok(result) => {
                    let new_identity = identity_hash(result.account.as_ref());
                    let identity_changed = entry.identity_hash.as_ref().zip(new_identity.as_ref())
                        .is_some_and(|(old, new)| old != new);
                    if identity_changed {
                        entry.snapshot = None;
                        revoke_persisted = true;
                    }
                    if new_identity.is_some() { entry.identity_hash = new_identity; }
                    let account = merge_account(entry.snapshot.as_ref().and_then(|s| s.account.as_ref()), result.account);
                    entry.verified = true;
                    // Worker delivery can lag behind the query. Observations
                    // created during it remain newer than its baseline, even
                    // when they arrive after this future has completed.
                    entry.observed_at_ms = entry.observed_at_ms.max(query_started_at_ms);
                    entry.auth_checked_at_ms = query_started_at_ms;
                    if entry.revision != revision && !identity_changed {
                        let mut latest = entry
                            .snapshot
                            .clone()
                            .unwrap_or_else(|| CodexQuotaSnapshot::unavailable("not_loaded"));
                        // Passive data wins wherever present, but a partial
                        // notification must not discard another query window.
                        let baseline = CodexQuotaSnapshot {
                            windows: result.windows,
                            collected_at: Some(query_started_at_ms / 1000),
                            ..Default::default()
                        };
                        let (windows, at, filled) = merge_windows(
                            Some(&baseline), std::mem::take(&mut latest.windows),
                            latest.collected_at.unwrap_or(query_started_at_ms / 1000),
                        );
                        latest.windows = windows;
                        if filled {
                            latest.collected_at = Some(at);
                            latest.status = "stale";
                        }
                        latest.account = account;
                        latest.credits = result.credits;
                        latest.reset_credits = result.reset_credits;
                        latest
                    } else if result.windows == QuotaWindows::default() {
                        // A successful account read with sparse limits does not
                        // replace the last usage sample or renew its timestamp.
                        let mut latest = entry.snapshot.clone()
                            .unwrap_or_else(|| CodexQuotaSnapshot::unavailable("quota_not_available"));
                        latest.account = account;
                        latest.credits = result.credits;
                        latest.reset_credits = result.reset_credits;
                        latest.status = "stale";
                        latest
                    } else {
                        let (windows, collected_at, retained) = merge_windows(entry.snapshot.as_ref(), result.windows, now_seconds());
                        CodexQuotaSnapshot {
                            status: if retained { "stale" } else { "ready" },
                            windows,
                            account,
                            credits: result.credits,
                            reset_credits: result.reset_credits,
                            collected_at: Some(collected_at),
                            source: Some("codex_app_server"),
                            error_code: None,
                        }
                    }
                }
                Err(code)
                    if matches!(
                        code,
                        "provider_auth_unavailable" | "unsupported_auth_context" | "auth_changed"
                    ) =>
                {
                    entry.verified = false;
                    entry.identity_hash = None;
                    revoke_persisted = true;
                    entry.observed_at_ms = entry.observed_at_ms.max(query_started_at_ms);
                    entry.auth_checked_at_ms = query_started_at_ms;
                    CodexQuotaSnapshot::unavailable(code)
                }
                Err(code) => {
                    let mut latest = entry
                        .snapshot
                        .clone()
                        .unwrap_or_else(|| CodexQuotaSnapshot::unavailable(code));
                    if entry.revision == revision {
                        latest.status = "stale";
                        latest.error_code = Some(code);
                    }
                    latest
                }
            };
            entry.snapshot = Some(snapshot.clone());
            entry.revision = entry.revision.wrapping_add(1);
            if revoke_persisted { self.persist_revocation(&cache); }
            else { self.persist(&cache); }
            snapshot
        };
        self.notify();
        let mut snapshot = snapshot;
        snapshot.expire(now_seconds());
        if let Some(failure) = self.query_binding_failure(stamp, current().into()) { return failure; }
        snapshot
    }

    #[cfg(test)]
    fn invalidate_account(&self, stamp: &str) {
        self.invalidate_account_at(stamp, now_millis());
    }

    fn invalidate_account_at(&self, stamp: &str, observed_at_ms: u64) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            self.restore(&mut cache);
            if let Some(entry) = cache.get_mut(stamp) {
                if observed_at_ms < entry.auth_checked_at_ms {
                    return;
                }
                entry.snapshot = Some(CodexQuotaSnapshot::unavailable("auth_changed"));
                entry.observed_at_ms = entry.observed_at_ms.max(observed_at_ms);
                entry.auth_checked_at_ms = observed_at_ms;
                entry.verified = false;
                entry.identity_hash = None;
                entry.auth_revision = entry.auth_revision.wrapping_add(1);
                entry.revision = entry.revision.wrapping_add(1);
                entry.last_attempt = None;
            }
            self.persist_revocation(&cache);
        }
        self.notify();
    }

    fn accept_observation(&self, observation: Observation, current: impl Fn() -> bool) {
        let now = now_millis();
        if observation.observed_at_ms == 0
            || observation.observed_at_ms > now
            || now - observation.observed_at_ms >= MAX_CACHE_AGE * 1000
            || !current()
        {
            return;
        }
        match observation.update {
            ObservationUpdate::Limits { windows } => {
                if [&windows.five_hour, &windows.seven_day]
                    .into_iter()
                    .flatten()
                    .any(|window| {
                        !window.used_percentage.is_finite()
                            || !(0.0..=100.0).contains(&window.used_percentage)
                            || window.resets_at.is_some_and(|reset| reset <= now / 1000)
                    })
                {
                    return;
                }
                self.ingest_at(
                    &observation.stamp,
                    windows,
                    observation.observed_at_ms,
                    current,
                );
            }
            ObservationUpdate::AccountChanged => {
                self.invalidate_account_at(&observation.stamp, observation.observed_at_ms)
            }
        }
    }

    fn publish_notification(
        &self,
        binding: &Binding,
        method: &str,
        params: &Value,
        sink: &crate::event_sink::EventSink,
        current: impl Fn() -> bool,
    ) {
        if !current() {
            return;
        }
        if let Some(observation) = observation(binding, method, params) {
            self.accept_observation(observation.clone(), &current);
            if current() {
                if let Ok(payload) = serde_json::to_string(&observation) {
                    sink.emit_codex_quota_observation(&payload);
                }
            }
        }
    }

    fn ingest_worker_payload(&self, payload: &Value, current: impl Fn(&Binding) -> bool) {
        let Ok(mut observation) = serde_json::from_value::<Observation>(payload.clone()) else {
            return;
        };
        let binding = {
            let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            cache.get(&observation.stamp).and_then(|entry| entry.binding.clone()).or_else(|| {
                // A worker started before an update can still emit the former
                // metadata key. Accept only its post-verification observations
                // for the exact old binding, never an old journal replay.
                cache.values().find_map(|entry| {
                    let binding = entry.binding.as_ref()?;
                    (entry.verified
                        && observation.observed_at_ms >= entry.auth_checked_at_ms
                        && binding.legacy_stamp.as_deref() == Some(observation.stamp.as_str()))
                        .then(|| binding.clone())
                })
            })
        };
        if let Some(binding) = binding {
            observation.stamp = binding.stamp.clone();
            self.accept_observation(observation, || current(&binding));
        }
    }
}

fn observation(binding: &Binding, method: &str, params: &Value) -> Option<Observation> {
    let update = match method {
        "account/rateLimits/updated" => ObservationUpdate::Limits {
            windows: parse_limits(params, now_seconds())?,
        },
        "account/updated" if account_notification_invalidates(params) => ObservationUpdate::AccountChanged,
        _ => return None,
    };
    Some(Observation {
        stamp: binding.stamp.clone(),
        observed_at_ms: now_millis(),
        update,
    })
}

/// App-server sends ChatGPT status at initialization/routing readiness too.
/// The file/config binding still guards identity changes independently; only
/// an explicit non-ChatGPT (or unknown) mode revokes that bound subscription.
pub(crate) fn account_notification_invalidates(params: &Value) -> bool {
    params.get("authMode").and_then(Value::as_str) != Some("chatgpt")
}

pub(crate) fn ingest_notification(
    binding: &Binding,
    method: &str,
    params: &Value,
    sink: &crate::event_sink::EventSink,
) {
    STATE.publish_notification(binding, method, params, sink, || binding.current());
}

/// Only the native host's authenticated worker poll calls this, once per journal
/// event. Client replay preserves the envelope without reapplying its effects.
pub(crate) fn ingest_worker_observation(payload: &Value) {
    STATE.ingest_worker_payload(payload, Binding::current);
}

fn non_retryable_post_turn_error(code: &str) -> bool {
    matches!(
        code,
        "auth_changed"
            | "auth_metadata_unavailable"
            | "provider_auth_unavailable"
            | "custom_channel"
            | "unsupported_auth_context"
            | "cli_unavailable"
            | "protection_unavailable"
    )
}

fn recently_observed(stamp: &str, within_secs: u64) -> bool {
    let now = now_seconds();
    STATE
        .cache
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(stamp)
        .and_then(|entry| entry.snapshot.as_ref())
        .and_then(|snapshot| snapshot.collected_at)
        .is_some_and(|at| at <= now && now.saturating_sub(at) < within_secs)
}

/// Fallback refresh of the shared local Codex quota after any Codex turn finishes.
/// Official conversations usually push `account/rateLimits/updated` directly; if a
/// recent push already arrived (< 20s), this skips spawning an extra app-server.
/// Multiple turns inside the 120s cooldown coalesce into a single trailing refresh.
pub(crate) fn schedule_post_turn_refresh() {
    if cfg!(test) {
        return;
    }
    let has_listener = STATE
        .changed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_some();
    if !has_listener {
        return;
    }
    let Ok(bound) = binding(Some(crate::config::LOCAL_PROVIDER_ID), None) else {
        return;
    };
    if recently_observed(&bound.stamp, 20) {
        return;
    }
    let delay = {
        let cache = STATE.cache.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = cache.get(&bound.stamp) {
            if entry
                .snapshot
                .as_ref()
                .and_then(|snap| snap.error_code)
                .is_some_and(non_retryable_post_turn_error)
            {
                return;
            }
            entry
                .last_attempt
                .and_then(|at| COOLDOWN.checked_sub(at.elapsed()))
                .unwrap_or(Duration::ZERO)
        } else {
            Duration::ZERO
        }
    };
    if STATE
        .post_turn_scheduled
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        )
        .is_err()
    {
        return;
    }
    let state = Arc::clone(&STATE);
    tauri::async_runtime::spawn(async move {
        struct ResetFlag(Arc<CodexQuotaState>);
        impl Drop for ResetFlag {
            fn drop(&mut self) {
                self.0
                    .post_turn_scheduled
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _reset = ResetFlag(Arc::clone(&state));
        if !delay.is_zero() {
            tokio::time::sleep(delay + Duration::from_secs(1)).await;
        } else {
            // Wait briefly for a trailing `account/rateLimits/updated` notification.
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let Ok(current) = binding(Some(crate::config::LOCAL_PROVIDER_ID), None) else {
            return;
        };
        if recently_observed(&current.stamp, 20) {
            return;
        }
        state.register_binding(&current);
        let _ = tokio::time::timeout(
            Duration::from_secs(29),
            state.read_bound(
                &current.stamp,
                crate::engine::codex_app::read_account_quota(&current),
                || current.status(),
            ),
        )
        .await;
    });
}

#[tauri::command]
pub async fn codex_quota_read(
    state: tauri::State<'_, Arc<CodexQuotaState>>,
    provider_id: Option<String>,
    force: Option<bool>,
    cache_only: Option<bool>,
    workspace_path: Option<String>,
) -> Result<CodexQuotaSnapshot, String> {
    let _ = force; // Explicit refresh cannot bypass the shared cooldown.
    let binding = match binding(
        provider_id.as_deref(),
        workspace_path.as_deref().map(Path::new),
    ) {
        Ok(binding) => binding,
        Err(code) => return Ok(CodexQuotaSnapshot::unavailable(code)),
    };
    state.register_binding(&binding);
    if cache_only.unwrap_or(false) {
        return Ok(state.cached(&binding.stamp, || binding.status()));
    }
    Ok(tokio::time::timeout(
        Duration::from_secs(29),
        state.read_bound(
            &binding.stamp,
            crate::engine::codex_app::read_account_quota(&binding),
            || binding.status(),
        ),
    )
    .await
    .unwrap_or_else(|_| CodexQuotaSnapshot::unavailable("query_timeout")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn limits(primary: Value, secondary: Value) -> Value {
        json!({"rateLimits":{"limitId":"codex","primary":primary,"secondary":secondary}})
    }
    fn window(minutes: u64, percent: f64) -> Value {
        json!({"windowDurationMins":minutes,"usedPercent":percent,"resetsAt":2000})
    }
    pub(super) fn query(percent: f64) -> QueryResult {
        QueryResult {
            windows: QuotaWindows {
                five_hour: None,
                seven_day: Some(QuotaWindow {
                    used_percentage: percent,
                    resets_at: Some(now_seconds() + 10000),
                }),
            },
            account: Some(QuotaAccount {
                email: Some("fixture@example.test".into()),
                plan: "pro".into(),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn codex_credits_and_reset_chances_are_parsed_read_only() {
        let value = json!({
            "rateLimits": {"limitId":"codex","credits":{"hasCredits":true,"unlimited":false,"balance":"12.50"}},
            "rateLimitResetCredits": {"availableCount": 2, "credits": [
                {"id":"a","status":"available","expiresAt": 5000},
                {"id":"b","status":"redeemed","expiresAt": 3000},
                {"id":"c","status":"available","expiresAt": 4000}]}
        });
        let (credits, resets) = parse_credits(&value, 1000);
        let credits = credits.unwrap();
        assert!(credits.has_credits && !credits.unlimited);
        assert_eq!(credits.balance.as_deref(), Some("12.50"));
        let resets = resets.unwrap();
        assert_eq!(resets.available_count, 2);
        assert_eq!(resets.next_expires_at, Some(4000));
        // Missing or malformed data is unknown, never zero; hostile balance text is dropped.
        assert_eq!(parse_credits(&json!({"rateLimits":{}}), 1000), (None, None));
        let hostile = json!({"rateLimits":{"credits":{"hasCredits":true,"unlimited":false,"balance":"<b>9</b>"}}});
        assert_eq!(parse_credits(&hostile, 1000).0.unwrap().balance, None);
    }

    #[test]
    fn codex_weekly_window_can_be_primary_and_missing_is_not_zero() {
        let parsed = parse_limits(&limits(window(10080, 0.0), Value::Null), 1000).unwrap();
        assert_eq!(parsed.seven_day.unwrap().used_percentage, 0.0);
        assert!(parsed.five_hour.is_none());
        let both = parse_limits(&limits(window(10080, 53.0), window(300, 12.5)), 1000).unwrap();
        assert_eq!(both.seven_day.unwrap().used_percentage, 53.0);
        assert_eq!(both.five_hour.unwrap().used_percentage, 12.5);
        assert_eq!(
            parse_limits(&limits(Value::Null, Value::Null), 1000),
            Some(QuotaWindows::default())
        );
        assert!(parse_limits(&json!({}), 1000).is_none());
    }

    #[test]
    fn codex_quota_rejects_invalid_expired_and_unrelated_windows() {
        for value in [
            window(300, -1.0),
            window(300, 101.0),
            window(15, 20.0),
            json!({"windowDurationMins":10080,"usedPercent":10,"resetsAt":1000}),
            json!({"windowDurationMins":10080,"usedPercent":10,"resetsAt":"2000"}),
        ] {
            assert_eq!(
                parse_limits(&limits(value, Value::Null), 1000),
                Some(QuotaWindows::default())
            );
        }
        assert!(parse_limits(&limits(window(300, 1.0), window(300, 2.0)), 1000).is_none());
        assert!(parse_limits(
            &json!({"rateLimits":{"limitId":"codex_other","primary":window(300,2.0)}}),
            1000
        )
        .is_none());
        let multi = json!({"rateLimits":{"primary":window(300,99.0)},"rateLimitsByLimitId":{
            "codex":{"primary":window(10080,25.0)},"codex_other":{"primary":window(300,88.0)}}});
        let result = parse_limits(&multi, 1000).unwrap();
        assert!(result.five_hour.is_none());
        assert_eq!(result.seven_day.unwrap().used_percentage, 25.0);
    }

    #[test]
    fn codex_quota_account_only_copies_subscription_display_fields() {
        assert_eq!(
            parse_account(&json!({"account":{"type":"apiKey"}})).unwrap_err(),
            "provider_auth_unavailable"
        );
        let result = parse_account(&json!({"account":{"type":"chatgpt","email":"user@example.test","planType":"plus","token":"do-not-copy"}})).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({"email":"user@example.test","plan":"plus"})
        );
        assert_eq!(
            parse_account(&json!({"account":{"type":"chatgpt"}})).unwrap(),
            None
        );
    }

    #[test]
    fn codex_quota_official_channel_may_not_hide_a_custom_provider() {
        assert!(official_config(&json!({})));
        assert!(official_config(&json!({"model_provider":"openai"})));
        assert!(!official_config(&json!({"model_provider":"relay"})));
        assert!(!official_config(
            &json!({"chatgpt_base_url":"https://relay.example"})
        ));
        assert!(!official_config(
            &json!({"model_providers":{"openai":{"env_key":"SECRET"}}})
        ));
        assert!(!official_config(
            &json!({"profile":"relay","profiles":{"relay":{"model_provider":"relay"}}})
        ));
        assert!(official_config(
            &json!({"profile":"coding","profiles":{"coding":{"model":"gpt-test"}}})
        ));
        assert!(official_config(
            &json!({"cli_auth_credentials_store":"file"})
        ));
        for mode in ["keyring", "auto", "ephemeral"] {
            assert!(!official_config(
                &json!({"cli_auth_credentials_store":mode})
            ));
        }
    }

    #[test]
    fn config_stamp_ignores_only_known_model_options_and_still_validates_auth() {
        let path = std::env::temp_dir().join(format!("ccgui-quota-{}.toml", uuid::Uuid::new_v4()));
        let stamp = |text: &str| {
            std::fs::write(&path, text).unwrap();
            let mut result = String::new();
            stamp_config(&mut result, &path).map(|_| result)
        };
        let baseline = stamp("model='first'\nmodel_reasoning_effort='high'\n[profiles.coding]\nmodel='first'\nservice_tier='fast'\n").unwrap();
        assert_eq!(baseline, stamp("model='second'\nmodel_reasoning_effort='low'\n[profiles.coding]\nmodel='second'\nservice_tier='default'\n").unwrap());
        assert_ne!(baseline, stamp("forced_chatgpt_workspace_id='different'\n[profiles.coding]\n").unwrap());
        assert_ne!(baseline, stamp("unknown_auth_setting='different'\n[profiles.coding]\n").unwrap());
        assert_eq!(stamp("model_provider='relay'"), Err("provider_auth_unavailable"));
        assert_eq!(stamp("cli_auth_credentials_store='keyring'"), Err("provider_auth_unavailable"));
        let empty = stamp("").unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut missing = String::new();
        stamp_config(&mut missing, &path).unwrap();
        assert_ne!(empty, missing);
    }

    #[test]
    fn codex_quota_auth_stamp_survives_token_refresh_but_isolates_identity() {
        use base64::Engine;

        let path = std::env::temp_dir().join(format!("ccgui-quota-auth-{}.json", uuid::Uuid::new_v4()));
        let stamp = |account: &str, subject: &str, token: &str| {
            let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&json!({"sub": subject})).unwrap());
            std::fs::write(&path, serde_json::to_vec(&json!({
                "auth_mode": "chatgpt",
                "tokens": {"account_id": account, "access_token": token,
                    "id_token": format!("header.{claims}.signature")}
            })).unwrap()).unwrap();
            let mut result = String::new();
            stamp_file(&mut result, &path).unwrap();
            result
        };
        let first = stamp("workspace-a", "user-a", "old-token");
        let refreshed = stamp("workspace-a", "user-a", "a-much-longer-refreshed-token");
        let other_workspace = stamp("workspace-b", "user-a", "a-much-longer-refreshed-token");
        let other_user = stamp("workspace-a", "user-b", "a-much-longer-refreshed-token");
        std::fs::remove_file(path).unwrap();
        assert_eq!(first, refreshed, "refreshing tokens must not discard the same account's cache");
        assert_ne!(first, other_workspace);
        assert_ne!(first, other_user);
        for secret in ["workspace-a", "user-a", "old-token"] {
            assert!(!first.contains(secret));
        }
    }

    #[test]
    fn codex_quota_stable_auth_identity_rejects_unsupported_or_incomplete_auth() {
        use base64::Engine;
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"sub":"user-a"}"#);
        let valid = json!({"auth_mode":"chatgpt", "tokens": {
            "account_id":"workspace-a", "access_token":"secret", "id_token":format!("header.{claims}.signature")
        }});
        assert!(stable_auth_identity(&serde_json::to_vec(&valid).unwrap()).is_some());
        let mut variants = Vec::new();
        let mut api_key = valid.clone(); api_key["OPENAI_API_KEY"] = json!("key"); variants.push(api_key);
        let mut other_mode = valid.clone(); other_mode["auth_mode"] = json!("apikey"); variants.push(other_mode);
        let mut missing_account = valid.clone(); missing_account["tokens"]["account_id"] = Value::Null; variants.push(missing_account);
        let mut missing_access = valid.clone(); missing_access["tokens"]["access_token"] = Value::Null; variants.push(missing_access);
        let mut invalid_claims = valid.clone(); invalid_claims["tokens"]["id_token"] = json!("not-a-jwt"); variants.push(invalid_claims);
        for variant in variants {
            assert!(stable_auth_identity(&serde_json::to_vec(&variant).unwrap()).is_none());
        }
    }

    #[tokio::test]
    async fn codex_quota_merges_concurrent_reads_and_enforces_cooldown() {
        let state = CodexQuotaState::default();
        let calls = AtomicUsize::new(0);
        let request = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(query(25.0))
        };
        let (a, b) = tokio::join!(
            state.read_bound("account-a", request(), || true),
            state.read_bound("account-a", request(), || true)
        );
        assert_eq!(a, b);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(state.read_bound("account-a", request(), || true).await, a);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let other = state
            .read_bound("account-b", async { Ok(query(72.0)) }, || true)
            .await;
        assert_eq!(other.windows.seven_day.unwrap().used_percentage, 72.0);
        assert_eq!(state.cached("account-a", || true), a);
    }

    #[tokio::test]
    async fn codex_quota_cache_reads_do_not_wait_for_network() {
        let state = CodexQuotaState::default();
        let _guard = state.query.lock().await;
        assert_eq!(state.cached("new", || true).error_code, Some("not_loaded"));
        state.ingest("unverified", query(99.0).windows, || true);
        assert!(state.cache.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn codex_quota_does_not_replace_new_passive_data_with_old_refresh() {
        let state = CodexQuotaState::default();
        state
            .read_bound("a", async { Ok(query(10.0)) }, || true)
            .await;
        state
            .cache
            .lock()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .last_attempt = None;
        let response = state
            .read_bound(
                "a",
                async {
                    state.ingest("a", query(60.0).windows, || true);
                    Ok(query(20.0))
                },
                || true,
            )
            .await;
        assert_eq!(response.windows.seven_day.unwrap().used_percentage, 60.0);
        assert!(response.account.is_some());
    }

    #[tokio::test]
    async fn codex_quota_auth_change_discards_in_flight_and_cached_data() {
        let state = CodexQuotaState::default();
        let current = AtomicBool::new(true);
        let result = state
            .read_bound(
                "a",
                async {
                    current.store(false, Ordering::SeqCst);
                    Ok(query(30.0))
                },
                || current.load(Ordering::SeqCst),
            )
            .await;
        assert_eq!(result.error_code, Some("auth_changed"));
        assert!(result.account.is_none());
        assert_eq!(state.cached("a", || false).windows, QuotaWindows::default());
        assert_eq!(state.cached("a", || true).error_code, Some("not_loaded"));
    }

    #[tokio::test]
    async fn codex_quota_account_notification_invalidates_an_in_flight_refresh() {
        let state = CodexQuotaState::default();
        let result = state
            .read_bound(
                "a",
                async {
                    state.invalidate_account("a");
                    Ok(query(30.0))
                },
                || true,
            )
            .await;
        assert_eq!(result.error_code, Some("auth_changed"));
        assert_eq!(state.cached("a", || true).error_code, Some("auth_changed"));
        state.ingest("a", query(55.0).windows, || true);
        assert!(state.cached("a", || true).account.is_none());
        // The new identity is allowed to refresh immediately, independently of
        // the old account's cooldown, and only then accepts passive windows.
        let fresh = state
            .read_bound("a", async { Ok(query(60.0)) }, || true)
            .await;
        assert_eq!(fresh.windows.seven_day.unwrap().used_percentage, 60.0);
    }

    #[tokio::test]
    async fn codex_quota_failure_keeps_only_valid_same_account_values() {
        let state = CodexQuotaState::default();
        state
            .read_bound("a", async { Ok(query(50.0)) }, || true)
            .await;
        state
            .cache
            .lock()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .last_attempt = None;
        let stale = state
            .read_bound("a", async { Err("query_failed") }, || true)
            .await;
        assert_eq!(stale.status, "stale");
        assert_eq!(
            stale.windows.seven_day.as_ref().unwrap().used_percentage,
            50.0
        );
        state
            .cache
            .lock()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .last_attempt = None;
        let signed_out = state
            .read_bound("a", async { Err("provider_auth_unavailable") }, || true)
            .await;
        assert!(signed_out.account.is_none());
        assert_eq!(signed_out.windows, QuotaWindows::default());
    }

    #[test]
    fn codex_quota_expiration_does_not_fabricate_new_allowances() {
        let mut snapshot = CodexQuotaSnapshot {
            status: "ready",
            windows: query(40.0).windows,
            account: None,
            collected_at: Some(1000),
            source: Some("codex_app_server"),
            error_code: None,
            ..Default::default()
        };
        snapshot.windows.seven_day.as_mut().unwrap().resets_at = Some(1200);
        snapshot.expire(1120);
        assert_eq!(snapshot.status, "stale");
        snapshot.expire(1200);
        snapshot.expire(100_000);
        assert_eq!(snapshot.status, "stale");
        assert_eq!(snapshot.windows.seven_day.unwrap().used_percentage, 40.0);
        assert_eq!(snapshot.collected_at, Some(1000));
    }

    #[test]
    fn quota_rejects_missing_and_future_sample_times() {
        for collected_at in [None, Some(2000)] {
            let mut snapshot = CodexQuotaSnapshot {
                status: "ready", windows: query(40.0).windows, collected_at,
                ..Default::default()
            };
            snapshot.expire(1000);
            assert_eq!(snapshot.status, "unavailable");
            assert_eq!(snapshot.windows, QuotaWindows::default());
        }
    }

    #[tokio::test]
    async fn sparse_refresh_preserves_old_sample_but_never_another_account() {
        let state = CodexQuotaState::default();
        let first = state.read_bound("a", async { Ok(query(45.0)) }, || true).await;
        {
            let mut cache = state.cache.lock().unwrap();
            let entry = cache.get_mut("a").unwrap();
            entry.last_attempt = None;
            entry.snapshot.as_mut().unwrap().collected_at = Some(1);
        }
        let sparse = state.read_bound("a", async { Ok(QueryResult::default()) }, || true).await;
        assert_eq!(sparse.windows, first.windows);
        assert_eq!(sparse.account, first.account);
        assert_eq!(sparse.collected_at, Some(1));
        assert_eq!(sparse.status, "stale");
        state.cache.lock().unwrap().get_mut("a").unwrap().last_attempt = None;
        let changed = state.read_bound("a", async { Ok(QueryResult {
            account: Some(QuotaAccount { email: Some("different@example.test".into()), plan: "plus".into() }),
            ..Default::default()
        }) }, || true).await;
        assert_eq!(changed.windows, QuotaWindows::default());
    }

    #[tokio::test]
    async fn cache_capacity_evicts_only_one_binding() {
        let state = CodexQuotaState::default();
        for n in 0..=MAX_BINDINGS {
            state.read_bound(&n.to_string(), async { Ok(query(20.0)) }, || true).await;
        }
        assert_eq!(state.cache.lock().unwrap().len(), MAX_BINDINGS);
        assert!(state.cached(&MAX_BINDINGS.to_string(), || true).windows.seven_day.is_some());
    }

    pub(super) fn fixture_binding() -> Binding {
        Binding {
            stamp: format!("{:x}", Sha256::digest(b"fixture-metadata")),
            legacy_stamp: None,
            auth_identity: Some(format!("{:x}", Sha256::digest(b"fixture-account"))),
            provider: None,
            home: PathBuf::from("fixture-home"),
            run_dir: PathBuf::from("fixture-workspace"),
            workspace: PathBuf::from("fixture-workspace"),
        }
    }

    #[test]
    fn clean_workspaces_share_one_stamp_while_project_config_isolates() {
        let scratch =
            std::env::temp_dir().join(format!("ccgui-codex-quota-{}", uuid::Uuid::new_v4()));
        let home = scratch.join(".codex");
        let ws_a = scratch.join("project-a");
        let ws_b = scratch.join("project-b");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();
        std::fs::write(home.join("config.toml"), "model = 'gpt-6.2-sol'\n").unwrap();

        let stamp_for = |ws: &Path| {
            let mut out = String::new();
            let has_override =
                stamp_workspace_configs(&mut out, &home, Some(&scratch), ws).unwrap();
            (out, has_override)
        };

        let (a_stamp, a_override) = stamp_for(&ws_a);
        let (b_stamp, b_override) = stamp_for(&ws_b);
        let (home_stamp, home_override) = stamp_for(&home);
        assert!(!a_override && !b_override && !home_override);
        assert_eq!(a_stamp, b_stamp, "ordinary workspaces must share one codex account stamp");
        assert_eq!(a_stamp, home_stamp, "settings view and ordinary workspaces must share one stamp");

        // Adding a project-level `.codex/config.toml` isolates only that workspace.
        std::fs::create_dir_all(ws_a.join(".codex")).unwrap();
        std::fs::write(
            ws_a.join(".codex/config.toml"),
            "forced_chatgpt_workspace_id = 'org-special'\n",
        )
        .unwrap();
        let (ws_a_isolated, ws_a_override) = stamp_for(&ws_a);
        assert!(ws_a_override);
        assert_ne!(ws_a_isolated, stamp_for(&ws_b).0);

        // Non-official provider override in a project config fails closed.
        std::fs::create_dir_all(ws_b.join(".codex")).unwrap();
        std::fs::write(ws_b.join(".codex/config.toml"), "model_provider = 'relay'\n").unwrap();
        let mut rejected = String::new();
        assert_eq!(
            stamp_workspace_configs(&mut rejected, &home, Some(&scratch), &ws_b),
            Err("provider_auth_unavailable")
        );

        std::fs::remove_dir_all(&scratch).unwrap();
    }

    #[test]
    fn binding_distinguishes_changed_identity_from_unavailable_metadata() {
        let original = fixture_binding();
        let mut other = original.clone();
        assert!(matches!(original.compare(&other), BindingStatus::Current));
        other.stamp = "different-route".into();
        assert!(matches!(original.compare(&other), BindingStatus::Unavailable));
        other.auth_identity = None;
        assert!(matches!(original.compare(&other), BindingStatus::Unavailable));
        other.auth_identity = Some("different-account".into());
        assert!(matches!(original.compare(&other), BindingStatus::Changed));
    }

    #[tokio::test]
    async fn chatgpt_status_keeps_verified_quota_and_accepts_later_usage() {
        let state = CodexQuotaState::default();
        let binding = fixture_binding();
        state.read_bound(&binding.stamp, async { Ok(query(35.0)) }, || true).await;
        let before = state.cached(&binding.stamp, || true);
        if let Some(update) = observation(&binding, "account/updated", &json!({"authMode":"chatgpt","planType":"pro"})) {
            state.accept_observation(update, || true);
        }
        assert_eq!(state.cached(&binding.stamp, || true), before);
        state.ingest(&binding.stamp, query(40.0).windows, || true);
        assert_eq!(state.cached(&binding.stamp, || true).windows.seven_day.unwrap().used_percentage, 40.0);
        // Metadata/config invalidation continues to hide an old account.
        assert_eq!(state.cached(&binding.stamp, || false).error_code, Some("auth_changed"));
    }

    #[tokio::test]
    async fn sparse_usage_does_not_clear_quota_or_refresh_its_age() {
        let state = CodexQuotaState::default();
        state.read_bound("a", async { Ok(query(35.0)) }, || true).await;
        let before = state.cached("a", || true);
        state.ingest_at("a", QuotaWindows::default(), now_millis() + 1, || true);
        assert_eq!(state.cached("a", || true), before);
    }

    #[test]
    fn account_mode_changes_remain_fail_closed() {
        let binding = fixture_binding();
        for params in [json!({"authMode":null}), json!({"authMode":"apikey"}), json!({"authMode":"unknown"}), json!({})] {
            assert!(account_notification_invalidates(&params));
            assert!(matches!(observation(&binding, "account/updated", &params).unwrap().update, ObservationUpdate::AccountChanged));
        }
        assert!(!account_notification_invalidates(&json!({"authMode":"chatgpt"})));
    }

    #[tokio::test]
    async fn prior_worker_binding_accepts_only_post_verification_observations() {
        let host = CodexQuotaState::default();
        let mut binding = fixture_binding();
        let old_stamp = format!("{:x}", Sha256::digest(b"legacy-worker-binding"));
        binding.legacy_stamp = Some(old_stamp.clone());
        host.register_binding(&binding);
        let payload = |observed_at_ms, percentage| serde_json::to_value(Observation {
            stamp: old_stamp.clone(), observed_at_ms,
            update: ObservationUpdate::Limits { windows: query(percentage).windows },
        }).unwrap();
        host.ingest_worker_payload(&payload(now_millis(), 90.0), |_| true);
        assert_eq!(host.cached(&binding.stamp, || true).error_code, Some("not_loaded"));
        host.read_bound(&binding.stamp, async { Ok(query(10.0)) }, || true).await;
        let checked = host.cache.lock().unwrap()[&binding.stamp].auth_checked_at_ms;
        host.ingest_worker_payload(&payload(checked - 1, 70.0), |_| true);
        assert_eq!(host.cached(&binding.stamp, || true).windows.seven_day.unwrap().used_percentage, 10.0);
        host.ingest_worker_payload(&payload(now_millis(), 40.0), |_| false);
        assert_eq!(host.cached(&binding.stamp, || true).windows.seven_day.unwrap().used_percentage, 10.0);
        host.ingest_worker_payload(&payload(now_millis(), 50.0), |_| true);
        assert_eq!(host.cached(&binding.stamp, || true).windows.seven_day.unwrap().used_percentage, 50.0);
    }

    #[tokio::test]
    async fn worker_without_gui_cache_publishes_only_sanitized_quota_to_verified_host() {
        #[derive(Default)]
        struct Collector(Mutex<Vec<(String, Value)>>);
        impl crate::event_sink::Emit for Collector {
            fn emit_json(&self, name: &str, raw: &str) {
                self.0
                    .lock()
                    .unwrap()
                    .push((name.into(), serde_json::from_str(raw).unwrap()));
            }
        }
        let worker = CodexQuotaState::default();
        let host = CodexQuotaState::default();
        let binding = fixture_binding();
        host.register_binding(&binding);
        host.read_bound(&binding.stamp, async { Ok(query(10.0)) }, || true)
            .await;
        let collector = Arc::new(Collector::default());
        let sink = crate::event_sink::EventSink::new(collector.clone());
        let params = json!({"rateLimits":{"limitId":"codex","primary":{
            "windowDurationMins":10080,"usedPercent":64.0,"resetsAt":now_seconds()+1000,
            "secret":"do-not-publish"}},"account":{"email":"do-not-publish"},"token":"do-not-publish"});
        worker.publish_notification(
            &binding,
            "account/rateLimits/updated",
            &params,
            &sink,
            || true,
        );
        assert!(
            worker.cache.lock().unwrap().is_empty(),
            "worker must not require or create a GUI cache"
        );
        let published = collector.0.lock().unwrap();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].0, OBSERVATION_EVENT);
        let raw = published[0].1.to_string();
        for secret in [
            "do-not-publish",
            "fixture-home",
            "fixture-workspace",
            "fixture-metadata",
            "email",
            "token",
        ] {
            assert!(!raw.contains(secret), "unsafe journal field: {secret}");
        }
        host.ingest_worker_payload(&published[0].1, |_| true);
        let result = host.cached(&binding.stamp, || true);
        assert_eq!(result.windows.seven_day.unwrap().used_percentage, 64.0);
        assert_eq!(
            result.account.unwrap().email.as_deref(),
            Some("fixture@example.test")
        );
    }

    #[tokio::test]
    async fn worker_replay_cannot_refresh_old_data_or_invalidate_a_newer_query() {
        let host = CodexQuotaState::default();
        let binding = fixture_binding();
        host.register_binding(&binding);
        host.read_bound(&binding.stamp, async { Ok(query(55.0)) }, || true)
            .await;
        let initial = host.cached(&binding.stamp, || true);
        let recorded = host.cache.lock().unwrap()[&binding.stamp].observed_at_ms;
        for update in [
            ObservationUpdate::Limits {
                windows: query(5.0).windows,
            },
            ObservationUpdate::AccountChanged,
        ] {
            let payload = serde_json::to_value(Observation {
                stamp: binding.stamp.clone(),
                observed_at_ms: recorded - 1,
                update,
            })
            .unwrap();
            host.ingest_worker_payload(&payload, |_| true);
            assert_eq!(host.cached(&binding.stamp, || true), initial);
        }
        let fresh = Observation {
            stamp: binding.stamp.clone(),
            observed_at_ms: now_millis(),
            update: ObservationUpdate::Limits {
                windows: query(80.0).windows,
            },
        };
        host.ingest_worker_payload(&serde_json::to_value(&fresh).unwrap(), |_| false);
        assert_eq!(
            host.cached(&binding.stamp, || true),
            initial,
            "changed auth context must be rejected"
        );
        let mut other = fresh.clone();
        other.stamp = "another-account".into();
        host.ingest_worker_payload(&serde_json::to_value(other).unwrap(), |_| true);
        assert_eq!(host.cached(&binding.stamp, || true), initial);
        for at in [now_millis() + 60_000, now_millis() - MAX_CACHE_AGE * 1000] {
            let mut invalid = fresh.clone();
            invalid.observed_at_ms = at;
            host.ingest_worker_payload(&serde_json::to_value(invalid).unwrap(), |_| true);
            assert_eq!(host.cached(&binding.stamp, || true), initial);
        }
        let change = Observation {
            stamp: binding.stamp.clone(),
            observed_at_ms: now_millis(),
            update: ObservationUpdate::AccountChanged,
        };
        host.ingest_worker_payload(&serde_json::to_value(change).unwrap(), |_| true);
        host.ingest_worker_payload(&serde_json::to_value(fresh).unwrap(), |_| true);
        assert_eq!(
            host.cached(&binding.stamp, || true).error_code,
            Some("auth_changed")
        );
        assert!(host.cached(&binding.stamp, || true).account.is_none());
    }

    #[tokio::test]
    async fn delayed_worker_observations_from_during_a_query_are_not_old_replay() {
        let host = CodexQuotaState::default();
        let binding = fixture_binding();
        host.register_binding(&binding);
        let mut limits = None;
        let mut account_changed = None;
        host.read_bound(
            &binding.stamp,
            async {
                tokio::time::sleep(Duration::from_millis(2)).await;
                account_changed = Some(Observation {
                    stamp: binding.stamp.clone(),
                    observed_at_ms: now_millis(),
                    update: ObservationUpdate::AccountChanged,
                });
                tokio::time::sleep(Duration::from_millis(2)).await;
                limits = Some(Observation {
                    stamp: binding.stamp.clone(),
                    observed_at_ms: now_millis(),
                    update: ObservationUpdate::Limits {
                        windows: query(80.0).windows,
                    },
                });
                tokio::time::sleep(Duration::from_millis(2)).await;
                Ok(query(10.0))
            },
            || true,
        )
        .await;
        // Both were produced during the query; reverse delivery also must not
        // let a newer window's timestamp suppress an account invalidation.
        host.ingest_worker_payload(&serde_json::to_value(limits.unwrap()).unwrap(), |_| true);
        assert_eq!(
            host.cached(&binding.stamp, || true)
                .windows
                .seven_day
                .unwrap()
                .used_percentage,
            80.0
        );
        host.ingest_worker_payload(
            &serde_json::to_value(account_changed.unwrap()).unwrap(),
            |_| true,
        );
        assert_eq!(
            host.cached(&binding.stamp, || true).error_code,
            Some("auth_changed")
        );
    }

    #[tokio::test]
    #[ignore = "explicit live read-only Codex account query; no model turn"]
    async fn live_native_codex_quota_query() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let binding = binding(Some(crate::config::LOCAL_PROVIDER_ID), Some(root))
            .expect("native Codex binding");
        let result = crate::engine::codex_app::read_account_quota(&binding)
            .await
            .expect("official account quota response");
        assert!(
            result.account.is_some(),
            "subscription identity is available"
        );
        assert_ne!(
            result.windows,
            QuotaWindows::default(),
            "at least one supported quota window"
        );
        println!(
            "Verified native Codex account quota: 5h={}, weekly={}",
            result.windows.five_hour.is_some(),
            result.windows.seven_day.is_some()
        );
    }
}
