//! Conversation quota cache. Usage windows come from the official CLI stream.
//! This module does not spawn a quota process or read credential contents.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_OUTPUT: usize = 256 * 1024;
const COOLDOWN: Duration = Duration::from_secs(120);
#[cfg(test)]
const MAX_CACHE_AGE: u64 = 3600;
const MAX_PERSISTED_BYTES: usize = 16 * 1024;
const CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    pub used_percentage: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}
#[derive(Clone, Debug, Default, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindows {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<QuotaWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<QuotaWindow>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuotaAccount {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub plan: String,
}
// A separate disk schema deliberately excludes status/errors, auth metadata,
// credential contents and raw protocol output. Unknown fields fail closed.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedQuota {
    version: u32,
    account_fingerprint: String,
    account: Option<PersistedAccount>,
    windows: PersistedWindows,
    collected_at: Option<u64>,
    source: Option<PersistedSource>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedAccount {
    email: Option<String>,
    plan: String,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedWindows {
    five_hour: Option<PersistedWindow>,
    seven_day: Option<PersistedWindow>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedWindow {
    used_percentage: f64,
    resets_at: Option<u64>,
}
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
enum PersistedSource {
    #[serde(rename = "native_control")]
    Control,
    #[serde(rename = "native_stream")]
    Stream,
}
fn account_fingerprint(stamp: &str) -> String {
    format!("{:x}", Sha256::digest(stamp.as_bytes()))
}
impl PersistedQuota {
    fn from_snapshot(stamp: &str, snapshot: &ClaudeQuotaSnapshot) -> Option<Self> {
        let window = |w: &QuotaWindow| PersistedWindow {
            used_percentage: w.used_percentage,
            resets_at: w.resets_at,
        };
        Some(Self {
            version: CACHE_SCHEMA_VERSION,
            account_fingerprint: account_fingerprint(stamp),
            account: snapshot.account.as_ref().map(|a| PersistedAccount {
                email: a.email.clone(),
                plan: a.plan.clone(),
            }),
            windows: PersistedWindows {
                five_hour: snapshot.windows.five_hour.as_ref().map(window),
                seven_day: snapshot.windows.seven_day.as_ref().map(window),
            },
            collected_at: snapshot.collected_at,
            source: match snapshot.source {
                Some("native_control") => Some(PersistedSource::Control),
                Some("native_stream") => Some(PersistedSource::Stream),
                None => None,
                _ => return None,
            },
        })
    }
    fn snapshot(&self, stamp: &str, now: u64) -> Option<ClaudeQuotaSnapshot> {
        if self.version != CACHE_SCHEMA_VERSION
            || self.account_fingerprint != account_fingerprint(stamp)
            || self.collected_at.is_some_and(|at| at > now)
        {
            return None;
        }
        let valid_display = |text: &str, max| {
            !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
        };
        if self.account.as_ref().is_some_and(|account| {
            !valid_display(&account.plan, 128)
                || account.plan == "Claude API"
                || account.email.as_ref().is_some_and(|email| !valid_display(email, 320))
        }) {
            return None;
        }
        let mut windows = QuotaWindows::default();
        for (stored, target) in [
            (&self.windows.five_hour, &mut windows.five_hour),
            (&self.windows.seven_day, &mut windows.seven_day),
        ] {
            if let Some(w) = stored {
                if !w.used_percentage.is_finite()
                    || !(0.0..=100.0).contains(&w.used_percentage)
                    || w.resets_at.is_some_and(|at| at > 253_402_300_799)
                    || self.collected_at.is_none()
                    || self.source.is_none()
                {
                    return None;
                }
                *target = Some(QuotaWindow {
                    used_percentage: w.used_percentage,
                    resets_at: w.resets_at,
                });
            }
        }
        let mut snapshot = ClaudeQuotaSnapshot {
            status: "ready",
            windows,
            account: self.account.as_ref().map(|a| QuotaAccount {
                email: a.email.clone(),
                plan: a.plan.clone(),
            }),
            collected_at: self.collected_at,
            source: self.source.map(|source| match source {
                PersistedSource::Control => "native_control",
                PersistedSource::Stream => "native_stream",
            }),
            error_code: None,
        };
        snapshot.expire(now);
        Some(snapshot)
    }
}
fn read_persisted(path: &std::path::Path) -> Option<PersistedQuota> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take((MAX_PERSISTED_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() > MAX_PERSISTED_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
fn write_persisted(path: &std::path::Path, content: &str) -> Result<(), ()> {
    use std::io::Write;
    let parent = path.parent().ok_or(())?;
    std::fs::create_dir_all(parent).map_err(|_| ())?;
    // Unlike settings' shared .tmp path, independent app processes must each
    // own their temporary file. Rename publishes a complete record atomically.
    let temporary = parent.join(format!(".claude-quota-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|_| ())?;
    let result = file.write_all(content.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| std::fs::rename(&temporary, path));
    if result.is_err() { let _ = std::fs::remove_file(&temporary); }
    result.map_err(|_| ())
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeQuotaSnapshot {
    pub status: &'static str,
    pub windows: QuotaWindows,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<QuotaAccount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collected_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'static str>,
}
impl ClaudeQuotaSnapshot {
    fn unavailable(code: &'static str) -> Self {
        Self {
            status: "unavailable",
            windows: QuotaWindows::default(),
            account: None,
            collected_at: None,
            source: None,
            error_code: Some(code),
        }
    }
    fn expire(&mut self, now: u64) {
        // 【对话额度】上次窗口一直留到下一次对话额度替换它。超过一小时或重置时间到了也不清空。
        if self.windows == QuotaWindows::default() {
            self.status = "unavailable";
            self.error_code.get_or_insert("quota_not_available");
        } else if self.status == "ready"
            && self
                .collected_at
                .is_some_and(|at| now.saturating_sub(at) > COOLDOWN.as_secs())
        {
            self.status = "stale";
        }
    }
}
#[derive(Default)]
struct Cache {
    stamp: Option<String>,
    snapshot: Option<ClaudeQuotaSnapshot>,
    persistence_loaded: bool,
    // Remember content, not just second-resolution collected_at: another worker
    // can publish a different observation in the same second. An unchanged disk
    // record must never undo a newer in-memory observation after a write failure.
    last_persisted: Option<PersistedQuota>,
}
impl Cache {
    fn bind(&mut self, stamp: &str) {
        if self.stamp.as_deref() != Some(stamp) {
            *self = Self {
                stamp: Some(stamp.to_owned()),
                ..Self::default()
            };
        }
    }
}
#[derive(Default)]
pub struct ClaudeQuotaState {
    cache: Mutex<Cache>,
    changed: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    persistence_path: Option<std::path::PathBuf>,
    previous_managed_path: Option<std::path::PathBuf>,
    persistence_warned: std::sync::atomic::AtomicBool,
}

fn profile_persistence_path() -> Option<std::path::PathBuf> {
    if crate::paths::is_dev_profile() || dirs::home_dir().is_some() {
        Some(crate::paths::app_home().join("claude-quota-cache.json"))
    } else {
        None
    }
}
pub static STATE: LazyLock<Arc<ClaudeQuotaState>> =
    LazyLock::new(|| Arc::new(ClaudeQuotaState {
        persistence_path: if cfg!(any(test, feature = "test-harness")) {
            None
        } else {
            profile_persistence_path()
        },
        ..ClaudeQuotaState::default()
    }));

// Each registered identity has its own memory and disk cache. The bounded map
// only evicts idle cache handles; persisted observations survive eviction.
static MANAGED_STATES: LazyLock<Mutex<std::collections::BTreeMap<String, Arc<ClaudeQuotaState>>>> =
    LazyLock::new(|| Mutex::new(std::collections::BTreeMap::new()));

fn managed_state(profile: &crate::claude_profiles::ClaudeProfile) -> Arc<ClaudeQuotaState> {
    let file = format!("ccgui-quota-{}.json", account_fingerprint(&profile.id));
    let previous = profile.id.strip_prefix(crate::claude_profiles::PREFIX)
        .filter(|uuid| crate::claude_profiles::profile_root().join(uuid) == profile.directory)
        .map(|_| profile.directory.join(&file));
    managed_state_at(crate::paths::app_home().join("claude-quota").join(file), previous)
}

fn managed_state_at(path: std::path::PathBuf, previous_managed_path: Option<std::path::PathBuf>) -> Arc<ClaudeQuotaState> {
    let key = path.to_string_lossy().into_owned();
    let mut states = MANAGED_STATES.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(state) = states.get(&key) { return state.clone(); }
    if states.len() >= 64 {
        states.retain(|_, state| Arc::strong_count(state) > 1);
    }
    let state = Arc::new(ClaudeQuotaState {
        persistence_path: Some(path),
        previous_managed_path,
        ..ClaudeQuotaState::default()
    });
    state.set_notifier(|| STATE.notify_changed());
    // Concurrent readers may temporarily occupy every slot; do not grow the map.
    if states.len() < 64 { states.insert(key, state.clone()); }
    state
}

/// The caller supplies a registry-validated profile. Credential contents are
/// never opened: identity changes are detected solely from file metadata.
pub(crate) fn managed_stamp(profile: &crate::claude_profiles::ClaudeProfile) -> Option<String> {
    let mut stamp = format!("managed:{}:{}", profile.id, profile.directory.display());
    for name in [".credentials.json", "settings.json", "settings.local.json"] {
        let path = profile.directory.join(name);
        if name != ".credentials.json" && !settings_auth_is_default(&path) { return None; }
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && (name != ".credentials.json" || meta.len() > 0) => {
                stamp.push_str(&format!("|{name}:{}:{:?}:{:?}", meta.len(), meta.modified().ok(), meta.created().ok()));
            }
            Err(error) if name != ".credentials.json" && error.kind() == std::io::ErrorKind::NotFound => {
                stamp.push_str(&format!("|{name}:missing"));
            }
            _ => return None,
        }
    }
    Some(stamp)
}

fn managed_channel_unchanged(profile_id: &str, stamp: &str, workspace: Option<&Path>) -> bool {
    workspace.is_none_or(local_workspace_auth_is_default)
        && crate::claude_profiles::find(profile_id).ok().flatten()
            .and_then(|profile| managed_stamp(&profile)).as_deref() == Some(stamp)
}

pub(crate) fn ingest_profile_stream(profile_id: &str, stamp: &str, workspace: &Path, value: &Value) {
    let Ok(Some(profile)) = crate::claude_profiles::find(profile_id) else { return; };
    if managed_stamp(&profile).as_deref() != Some(stamp)
        || !local_workspace_auth_is_default(workspace) { return; }
    let Some(windows) = parse_stream(value, now_seconds()) else { return; };
    managed_state(&profile).ingest_bound_checked(stamp, windows, || {
        managed_channel_unchanged(profile_id, stamp, Some(workspace))
    });
}

/// Never emit quota values or account metadata on the global event channel.
/// Every consumer re-reads through the account/project-validated cache command.
pub(crate) fn install_events(emitters: Arc<crate::event_sink::BroadcastEmit>) {
    STATE.install_events(emitters);
}
fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Read routing configuration only. Explicit custom, disabled, missing and stale
/// provider ids fail closed; unlike send resolution this has no migration writes.
pub(crate) fn native_provider(provider: Option<&str>) -> bool {
    let Ok(config) = crate::config::read_config() else {
        return false;
    };
    let Some(section) = config.section("claude") else {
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
/// Metadata only: changes to the native auth/config channel invalidate snapshots.
/// No credential bytes, account names or tokens are read or returned.
pub(crate) fn account_stamp() -> Option<String> {
    // The native protected quota worker belongs to the user's stable auth
    // channel. An independent dev profile must never consult or launch it.
    if crate::paths::is_dev_profile() { return None; }
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from)?;
    if !default_auth_environment() || !settings_auth_is_default(&home.join(".claude/settings.json"))
    {
        return None;
    }
    let mut stamp = home.to_string_lossy().into_owned();
    for path in [
        home.join(".claude/.credentials.json"),
        home.join(".claude/settings.json"),
    ] {
        match std::fs::metadata(path) {
            Ok(meta) => {
                stamp.push_str(&format!("|{}:{:?}", meta.len(), meta.modified().ok()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                stamp.push_str("|missing")
            }
            Err(_) => return None,
        }
    }
    Some(stamp)
}

const AUTH_OVERRIDES: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
];

fn default_auth_environment() -> bool {
    AUTH_OVERRIDES
        .iter()
        .all(|key| std::env::var_os(key).is_none_or(|value| value.is_empty()))
}

fn env_override_present(skip_oauth_token: bool) -> bool {
    AUTH_OVERRIDES.iter().any(|key| {
        if skip_oauth_token && *key == "CLAUDE_CODE_OAUTH_TOKEN" {
            return false;
        }
        std::env::var_os(key).is_some_and(|value| !value.is_empty())
    })
}

/// 【对话额度】setup-token 只留下哈希。标记和缓存都不保存令牌原文。
fn oauth_quota_stamp(token: &str) -> Option<String> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    Some(format!("oauth:{:x}", Sha256::digest(token.as_bytes())))
}

/// 原生 Claude 渠道的对话额度标记。浏览器登录沿用认证文件摘要；
/// 只有 `CLAUDE_CODE_OAUTH_TOKEN` 挡住默认登录时，改用令牌哈希。
/// 自定义渠道、云厂商和 API key 不进入这份订阅缓存。
pub(crate) fn conversation_stamp() -> Option<String> {
    if crate::paths::is_dev_profile() {
        return None;
    }
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from)?;
    if !settings_auth_is_default(&home.join(".claude/settings.json")) {
        return None;
    }
    if let Some(stamp) = std::env::var("CLAUDE_CODE_OAUTH_TOKEN")
        .ok()
        .as_deref()
        .and_then(oauth_quota_stamp)
    {
        if env_override_present(true) {
            return None;
        }
        return Some(stamp);
    }
    account_stamp()
}

fn auth_env_is_default(env: Option<&Value>) -> bool {
    env.and_then(Value::as_object).is_none_or(|env| {
        env.iter().all(|(key, value)| {
            !AUTH_OVERRIDES
                .iter()
                .any(|name| name.eq_ignore_ascii_case(key))
                || value.is_null()
                || value.as_str() == Some("")
        })
    })
}

fn settings_auth_is_default(path: &std::path::Path) -> bool {
    match std::fs::read(path) {
        Ok(bytes) if bytes.len() <= MAX_OUTPUT => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .is_some_and(|settings| auth_env_is_default(settings.get("env"))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        _ => false,
    }
}

pub(crate) fn local_workspace_auth_is_default(workspace: &std::path::Path) -> bool {
    let name = workspace.to_string_lossy().to_ascii_lowercase();
    if name.starts_with("wsl:") || name.starts_with("ssh:") || name.starts_with("\\\\wsl") {
        return false;
    }
    let mut directory = Some(workspace);
    while let Some(path) = directory {
        if !settings_auth_is_default(&path.join(".claude/settings.json"))
            || !settings_auth_is_default(&path.join(".claude/settings.local.json"))
        {
            return false;
        }
        directory = path.parent();
    }
    true
}
pub(crate) fn ingest_stream(stamp: &str, value: &Value) {
    // 【对话额度】用本次对话记下的标记核对。setup-token 的哈希也算同一条原生渠道。
    if conversation_stamp().as_deref() != Some(stamp) {
        return;
    }
    let Some(windows) = parse_stream(value, now_seconds()) else {
        return;
    };
    if windows == QuotaWindows::default() {
        return;
    }
    STATE.ingest_bound_checked(stamp, windows, || conversation_stamp().as_deref() == Some(stamp));
}
fn window(value: &Value, now: u64) -> Option<QuotaWindow> {
    let utilization = value.get("utilization")?.as_f64()?;
    if !utilization.is_finite() || utilization < 0.0 || utilization > 1.0 {
        return None;
    }
    let resets_at = match value.get("resetsAt") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_u64()?),
    };
    if resets_at.is_some_and(|at| at <= now) {
        return None;
    }
    Some(QuotaWindow {
        used_percentage: utilization * 100.0,
        resets_at,
    })
}
pub(crate) fn parse_stream(value: &Value, now: u64) -> Option<QuotaWindows> {
    if value.get("type")?.as_str()? != "rate_limit_event" {
        return None;
    }
    // 【对话额度】优先沿用流里的 unifiedWindows。字段在场时即使比例无效也返回空窗口，
    // 避免把 0–1 以外的利用率误当成百分比，或落到状态行字段。没有这份字段时，
    // 改读 CLI 从响应头填给状态行的 rate_limits（used_percentage + Unix resets_at）。
    if let Some(windows) = value.pointer("/rate_limit_info/unifiedWindows").and_then(Value::as_object) {
        return Some(QuotaWindows {
            five_hour: windows.get("five_hour").and_then(|v| window(v, now)),
            seven_day: windows.get("seven_day").and_then(|v| window(v, now)),
        });
    }
    value
        .get("rate_limits")
        .or_else(|| value.pointer("/rate_limit_info/rate_limits"))
        .and_then(|limits| statusline_windows(limits, now))
}

/// ccstatusline 与本机 statusline-command.sh 使用的窗口：百分比 0–100，重置时间是 Unix 秒。
fn statusline_windows(limits: &Value, now: u64) -> Option<QuotaWindows> {
    let limits = limits.as_object()?;
    let parsed = QuotaWindows {
        five_hour: limits.get("five_hour").and_then(|v| statusline_window(v, now)),
        seven_day: limits.get("seven_day").and_then(|v| statusline_window(v, now)),
    };
    (parsed != QuotaWindows::default()).then_some(parsed)
}

fn statusline_window(value: &Value, now: u64) -> Option<QuotaWindow> {
    let used = value.get("used_percentage").and_then(Value::as_f64)?;
    if !used.is_finite() || !(0.0..=100.0).contains(&used) {
        return None;
    }
    let resets_at = match value.get("resets_at") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_u64().or_else(|| value.as_f64().map(|n| n as u64))?),
    };
    if resets_at.is_some_and(|at| at <= now) {
        return None;
    }
    Some(QuotaWindow {
        used_percentage: used,
        resets_at,
    })
}
impl ClaudeQuotaState {
    // Called with the cache mutex held: restore/write cannot race a newer update
    // in this process. Binding changes reset the lazy-load state.
    fn bind_cache(&self, cache: &mut Cache, stamp: &str) {
        cache.bind(stamp);
        if !cache.persistence_loaded {
            cache.persistence_loaded = true;
            self.refresh_persisted(cache, stamp);
        }
    }
    fn refresh_persisted(&self, cache: &mut Cache, stamp: &str) {
        let Some(path) = self.persistence_path.as_deref() else { return; };
        let stored = read_persisted(path).or_else(|| {
            // Older internally-created profiles have a snapshot inside their
            // directory. Keep reading it until a new event populates app storage.
            // Once app storage exists, never resurrect a superseded snapshot.
            if path.symlink_metadata().is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
                self.previous_managed_path.as_deref().and_then(read_persisted)
            } else {
                None
            }
        });
        let Some(record) = stored else {
            return;
        };
        let Some(snapshot) = record.snapshot(stamp, now_seconds()) else { return; };
        if cache.last_persisted.as_ref() == Some(&record) { return; }
        // Account-validated new disk content is authoritative for equal-second
        // observations, but a late writer must not move collection time backwards.
        if cache.snapshot.as_ref().is_none_or(|current| snapshot.collected_at >= current.collected_at) {
            cache.snapshot = Some(snapshot);
        }
        cache.last_persisted = Some(record);
    }
    fn persist_cache(&self, cache: &mut Cache) -> Result<(), ()> {
        let Some(path) = self.persistence_path.as_deref() else { return Ok(()); };
        let (Some(stamp), Some(snapshot)) = (cache.stamp.as_deref(), cache.snapshot.as_ref()) else {
            return Ok(());
        };
        let record = PersistedQuota::from_snapshot(stamp, snapshot).ok_or(())?;
        let now = now_seconds();
        record.snapshot(stamp, now).ok_or(())?;
        // Best effort across independent processes: do not replace an already
        // newer observation for this account. Equal-second writers can still
        // race; the cache mutex guarantees ordering within this process only.
        if let Some(disk) = read_persisted(path).filter(|disk| disk.snapshot(stamp, now).is_some()) {
            if disk.collected_at > record.collected_at {
                return Ok(());
            }
        }
        let content = serde_json::to_string(&record).map_err(|_| ())?;
        if content.len() > MAX_PERSISTED_BYTES { return Err(()); }
        write_persisted(path, &content)?;
        cache.last_persisted = Some(record);
        Ok(())
    }
    fn persist_or_warn(&self, cache: &mut Cache) {
        if self.persist_cache(cache).is_err()
            && !self.persistence_warned.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            eprintln!("[claude-quota] cache persistence failed; using in-memory cache");
        }
    }
    fn set_notifier(&self, notifier: impl Fn() + Send + Sync + 'static) {
        *self.changed.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(notifier));
    }
    pub(crate) fn install_events(&self, emitters: Arc<crate::event_sink::BroadcastEmit>) {
        use crate::event_sink::Emit;
        let emitters = Arc::downgrade(&emitters);
        self.set_notifier(move || {
            if let Some(emitters) = emitters.upgrade() {
                emitters.emit_json("claude-quota://changed", "null");
            }
        });
    }
    fn notify_changed(&self) {
        if let Some(notify) = self
            .changed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            notify();
        }
    }
    #[cfg(test)]
    pub(crate) fn ingest_bound(&self, stamp: &str, windows: QuotaWindows) {
        self.ingest_bound_checked(stamp, windows, || true);
    }
    fn ingest_bound_checked(&self, stamp: &str, windows: QuotaWindows, channel_unchanged: impl Fn() -> bool) {
        if windows == QuotaWindows::default() {
            return;
        }
        if !channel_unchanged() { return; }
        {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            self.bind_cache(&mut cache, stamp);
            if !channel_unchanged() { return; }
            // Another app process may have independently initialized identity
            // since our first (empty) binding. Passive packets contain no
            // identity fields and must not erase that matching disk identity.
            let account = cache.snapshot.as_ref().and_then(|s| s.account.clone()).or_else(|| {
                self.persistence_path.as_deref().and_then(read_persisted)
                    .and_then(|record| record.snapshot(stamp, now_seconds()))
                    .and_then(|snapshot| snapshot.account)
            });
            if !channel_unchanged() { return; }
            cache.snapshot = Some(ClaudeQuotaSnapshot {
                status: "ready",
                windows,
                account,
                collected_at: Some(now_seconds()),
                source: Some("native_stream"),
                error_code: None,
            });
            // A disk failure must not discard a valid live observation. The
            // IPC result makes no durability claim; never log account data.
            self.persist_or_warn(&mut cache);
        }
        self.notify_changed();
    }
    fn cached_bound(
        &self,
        stamp: &str,
        channel_unchanged: impl Fn() -> bool,
    ) -> ClaudeQuotaSnapshot {
        if !channel_unchanged() {
            return ClaudeQuotaSnapshot::unavailable("auth_changed");
        }
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        self.bind_cache(&mut cache, stamp);
        // Normal conversations run in independent workers. Their invalidation
        // event (or the periodic/focus fallback) must read their latest disk
        // observation rather than this host's first-loaded memory snapshot.
        self.refresh_persisted(&mut cache, stamp);
        let mut result = cache
            .snapshot
            .clone()
            .unwrap_or_else(|| ClaudeQuotaSnapshot::unavailable("not_loaded"));
        result.expire(now_seconds());
        if !channel_unchanged() {
            return ClaudeQuotaSnapshot::unavailable("auth_changed");
        }
        result
    }
    async fn read(
        &self,
        provider: Option<&str>,
        cache_only: bool,
        workspace: Option<&std::path::Path>,
    ) -> ClaudeQuotaSnapshot {
        match crate::claude_profiles::effective_profile(provider) {
            Ok(Some(profile)) => {
                let Some(stamp) = managed_stamp(&profile) else {
                    return ClaudeQuotaSnapshot::unavailable("auth_metadata_unavailable");
                };
                return managed_state(&profile).cached_bound(&stamp, || {
                    workspace.is_none_or(local_workspace_auth_is_default)
                        && crate::claude_profiles::effective_profile(provider).ok().flatten()
                            .and_then(|current| managed_stamp(&current)).as_deref() == Some(stamp.as_str())
                });
            }
            Err(_) => return ClaudeQuotaSnapshot::unavailable("auth_changed"),
            Ok(None) => {}
        }
        if !native_provider(provider) {
            return ClaudeQuotaSnapshot::unavailable("custom_channel");
        }
        let Some(stamp) = conversation_stamp() else {
            return ClaudeQuotaSnapshot::unavailable("auth_metadata_unavailable");
        };
        let channel_unchanged = || {
            native_provider(provider)
                && conversation_stamp().as_deref() == Some(stamp.as_str())
                && workspace.is_none_or(local_workspace_auth_is_default)
        };
        // 【对话额度】不再启动 get_usage 子进程。手动刷新和定时检查都只读
        // 正常对话 rate_limit_event 写入的缓存。主对话代理仍由应用环境继承。
        let _ = cache_only;
        self.cached_bound(&stamp, channel_unchanged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn known_window() -> QuotaWindows {
        QuotaWindows {
            five_hour: Some(QuotaWindow {
                used_percentage: 80.0,
                resets_at: Some(now_seconds() + 3600),
            }),
            seven_day: None,
        }
    }
    fn known_account() -> QuotaAccount {
        QuotaAccount {
            email: Some("reader@example.com".to_owned()),
            plan: "Claude Team".to_owned(),
        }
    }
    struct QuotaScratch(std::path::PathBuf);
    impl QuotaScratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("ccgui-quota-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> std::path::PathBuf { self.0.join("claude-quota-cache.json") }
        fn state(&self) -> ClaudeQuotaState {
            ClaudeQuotaState {
                persistence_path: Some(self.path()),
                ..ClaudeQuotaState::default()
            }
        }
        fn write(&self, record: &Value) {
            std::fs::write(self.path(), serde_json::to_vec(record).unwrap()).unwrap();
        }
    }
    impl Drop for QuotaScratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    fn persisted_fixture() -> Value {
        serde_json::to_value(PersistedQuota::from_snapshot("account-a", &ClaudeQuotaSnapshot {
            status: "ready",
            windows: known_window(),
            account: Some(known_account()),
            collected_at: Some(now_seconds()),
            source: Some("native_control"),
            error_code: None,
        }).unwrap()).unwrap()
    }
    fn managed_fixture(root: &QuotaScratch, id: &str) -> crate::claude_profiles::ClaudeProfile {
        let directory = root.0.join(id);
        std::fs::create_dir_all(&directory).unwrap();
        // Deliberately not JSON: quota validation must never parse credentials.
        std::fs::write(directory.join(".credentials.json"), b"offline-opaque-credential-fixture").unwrap();
        crate::claude_profiles::ClaudeProfile { id: id.to_owned(), name: format!("Offline {id}"), directory }
    }

    #[test]
    fn managed_offline_metadata_rejects_missing_credentials_and_auth_overrides() {
        let root = QuotaScratch::new();
        let profile = managed_fixture(&root, "a");
        let original = managed_stamp(&profile).unwrap();
        assert!(!original.contains("offline-opaque-credential-fixture"));
        std::fs::write(profile.directory.join(".credentials.json"), [b'x'; 100]).unwrap();
        assert_ne!(managed_stamp(&profile).as_deref(), Some(original.as_str()));
        std::fs::write(profile.directory.join("settings.local.json"), br#"{"env":{"ANTHROPIC_API_KEY":"fixture"}}"#).unwrap();
        assert!(managed_stamp(&profile).is_none());
        std::fs::remove_file(profile.directory.join("settings.local.json")).unwrap();
        std::fs::remove_file(profile.directory.join(".credentials.json")).unwrap();
        assert!(managed_stamp(&profile).is_none());
    }

    #[test]
    fn managed_offline_isolates_profiles_and_restores_worker_disk_in_host() {
        let root = QuotaScratch::new();
        let a = managed_fixture(&root, "a");
        let b = managed_fixture(&root, "b");
        let stamp_a = managed_stamp(&a).unwrap();
        let stamp_b = managed_stamp(&b).unwrap();
        assert_ne!(stamp_a, stamp_b);
        let worker = managed_state_at(root.0.join("app-cache/a.json"), None);
        let other = managed_state_at(root.0.join("app-cache/b.json"), None);
        assert!(!Arc::ptr_eq(&worker, &other));
        assert_ne!(worker.persistence_path, other.persistence_path);
        assert_eq!(other.cached_bound(&stamp_b, || true).windows, QuotaWindows::default());
        let host = ClaudeQuotaState { persistence_path: worker.persistence_path.clone(), ..ClaudeQuotaState::default() };
        assert_eq!(host.cached_bound(&stamp_a, || true).windows, QuotaWindows::default());
        let event = serde_json::json!({"type":"rate_limit_event","rate_limits":{"five_hour":{"used_percentage":37}}});
        worker.ingest_bound_checked(&stamp_a, parse_stream(&event, now_seconds()).unwrap(), || managed_stamp(&a).as_deref() == Some(&stamp_a));
        assert_eq!(host.cached_bound(&stamp_a, || true).windows.five_hour.unwrap().used_percentage, 37.0);
        assert_eq!(other.cached_bound(&stamp_b, || true).windows, QuotaWindows::default());
        assert_eq!(host.cached_bound(&stamp_b, || true).windows, QuotaWindows::default());
        let disk = std::fs::read_to_string(worker.persistence_path.as_ref().unwrap()).unwrap();
        assert!(!disk.contains("offline-opaque-credential-fixture"));
        assert_eq!(std::fs::read_dir(&a.directory).unwrap().count(), 1);
    }

    #[test]
    fn managed_offline_rejects_late_events_and_workspace_override() {
        let root = QuotaScratch::new();
        let profile = managed_fixture(&root, "a");
        let stamp = managed_stamp(&profile).unwrap();
        let state = managed_state_at(root.0.join("app-cache/a.json"), None);
        state.ingest_bound_checked(&stamp, known_window(), || false);
        assert!(!state.persistence_path.as_ref().unwrap().exists());
        let checks = std::sync::atomic::AtomicUsize::new(0);
        state.ingest_bound_checked(&stamp, known_window(), || {
            checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0
        });
        assert!(state.cache.lock().unwrap().snapshot.is_none());
        assert!(!state.persistence_path.as_ref().unwrap().exists());
        std::fs::remove_file(profile.directory.join(".credentials.json")).unwrap();
        state.ingest_bound_checked(&stamp, known_window(), || managed_stamp(&profile).as_deref() == Some(&stamp));
        assert!(!state.persistence_path.as_ref().unwrap().exists());
        // A missing registry entry cannot accept a packet, even with a formerly
        // valid stamp. No real account or CLI is required for this assertion.
        assert!(!managed_channel_unchanged(&profile.id, &stamp, None));
        let workspace = root.0.join("workspace");
        std::fs::create_dir_all(workspace.join(".claude")).unwrap();
        std::fs::write(workspace.join(".claude/settings.json"), br#"{"env":{"ANTHROPIC_BASE_URL":"https://invalid.example"}}"#).unwrap();
        assert!(!local_workspace_auth_is_default(&workspace));
        assert_eq!(state.cached_bound(&stamp, || false).error_code, Some("auth_changed"));
    }

    #[test]
    fn managed_offline_keeps_previous_cache_until_app_storage_is_populated() {
        let root = QuotaScratch::new();
        let profile = managed_fixture(&root, "a");
        let stamp = managed_stamp(&profile).unwrap();
        let old_path = profile.directory.join("old-cache.json");
        let old = ClaudeQuotaState { persistence_path: Some(old_path.clone()), ..ClaudeQuotaState::default() };
        let previous = known_window();
        old.ingest_bound_checked(&stamp, previous.clone(), || true);
        let old_bytes = std::fs::read(&old_path).unwrap();
        let new_path = root.0.join("app-cache/a.json");
        let current = managed_state_at(new_path.clone(), Some(old_path.clone()));
        assert_eq!(current.cached_bound(&stamp, || true).windows, previous);
        assert!(!new_path.exists());
        let update = serde_json::json!({"type":"rate_limit_event","rate_limits":{"five_hour":{"used_percentage":54}}});
        current.ingest_bound_checked(&stamp, parse_stream(&update, now_seconds()).unwrap(), || true);
        let reopened = ClaudeQuotaState {
            persistence_path: Some(new_path),
            previous_managed_path: Some(old_path.clone()),
            ..ClaudeQuotaState::default()
        };
        assert_eq!(reopened.cached_bound(&stamp, || true).windows.five_hour.unwrap().used_percentage, 54.0);
        assert_eq!(std::fs::read(old_path).unwrap(), old_bytes);
    }
    #[test]
    fn restart_restores_quota_from_a_fingerprinted_record() {
        let scratch = QuotaScratch::new();
        let state = scratch.state();
        state.ingest_bound("account-a", known_window());
        let original = state.cached_bound("account-a", || true);
        let record: Value = serde_json::from_slice(&std::fs::read(scratch.path()).unwrap()).unwrap();
        assert_eq!(record["accountFingerprint"], account_fingerprint("account-a"));
        assert!(!record.to_string().contains("account-a"));
        assert_eq!(record.as_object().unwrap().len(), 6);
        assert!(record.get("status").is_none());
        assert!(record.get("errorCode").is_none());
        let restarted = scratch.state();
        assert_eq!(restarted.cached_bound("account-a", || true), original);
        assert!(ClaudeQuotaState::default().persistence_path.is_none());
        assert!(STATE.persistence_path.is_none());
    }

    #[cfg(feature = "test-harness")]
    #[test]
    fn development_profile_quota_cache_persists_only_in_selected_fixture_root() {
        let fixture = crate::test_harness::TestHarness::new().unwrap();
        let production = fixture.root().join(".ccgui-next/claude-quota-cache.json");
        std::fs::write(&production, b"production-fixture-sentinel").unwrap();
        let profile = dunce::simplified(fixture.root()).join("quota-development");
        fixture.use_profile(&profile).unwrap();
        crate::paths::ensure_dirs().unwrap();
        let state = ClaudeQuotaState {
            persistence_path: profile_persistence_path(),
            ..ClaudeQuotaState::default()
        };
        assert_eq!(state.persistence_path.as_deref(), Some(profile.join("claude-quota-cache.json").as_path()));
        state.ingest_bound("fake-account", known_window());
        let original = state.cached_bound("fake-account", || true);
        assert!(profile.join("claude-quota-cache.json").is_file());
        let restarted = ClaudeQuotaState {
            persistence_path: profile_persistence_path(),
            ..ClaudeQuotaState::default()
        };
        assert_eq!(restarted.cached_bound("fake-account", || true), original);
        assert_eq!(std::fs::read(&production).unwrap(), b"production-fixture-sentinel");
        assert!(STATE.persistence_path.is_none(), "global test quota state must stay non-persistent");
    }
    #[test]
    fn restart_expires_numbers_but_keeps_identity_and_original_collection_time() {
        let scratch = QuotaScratch::new();
        let mut record = persisted_fixture();
        let old = now_seconds() - MAX_CACHE_AGE;
        record["collectedAt"] = json!(old);
        scratch.write(&record);
        let reply = scratch.state().cached_bound("account-a", || true);
        assert_eq!(reply.status, "stale");
        assert_eq!(reply.account, Some(known_account()));
        assert!(reply.windows.five_hour.is_some());
        assert_eq!(reply.collected_at, Some(old));
        assert_eq!(reply.error_code, None);
        record["collectedAt"] = json!(now_seconds() - COOLDOWN.as_secs() - 1);
        scratch.write(&record);
        let stale = scratch.state().cached_bound("account-a", || true);
        assert_eq!(stale.status, "stale");
        assert!(stale.windows.five_hour.is_some());
        record["windows"]["fiveHour"]["resetsAt"] = json!(now_seconds());
        scratch.write(&record);
        let reset = scratch.state().cached_bound("account-a", || true);
        assert!(reset.windows.five_hour.is_some());
        assert_eq!(reset.account, Some(known_account()));
    }
    #[test]
    fn running_host_observes_worker_quota_without_restart() {
        let scratch = QuotaScratch::new();
        let host = scratch.state();
        let worker = scratch.state();
        assert_eq!(host.cached_bound("account-a", || true).error_code, Some("not_loaded"));
        let windows = known_window();
        worker.ingest_bound("account-a", windows.clone());
        assert_eq!(host.cached_bound("account-a", || true).windows, windows);
    }
    #[test]
    fn running_host_observes_changed_disk_quota_even_in_same_second() {
        let scratch = QuotaScratch::new();
        let mut record = persisted_fixture();
        scratch.write(&record);
        let host = scratch.state();
        let original = host.cached_bound("account-a", || true);
        record["windows"]["fiveHour"]["usedPercentage"] = json!(42.0);
        scratch.write(&record);
        let updated = host.cached_bound("account-a", || true);
        assert_eq!(updated.windows.five_hour.unwrap().used_percentage, 42.0);
        assert_eq!(updated.collected_at, original.collected_at);
    }
    #[test]
    fn persistence_refresh_rechecks_auth_and_resets_observation_on_binding_change() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let scratch = QuotaScratch::new();
        let state = scratch.state();
        assert_eq!(state.cached_bound("account-a", || true).error_code, Some("not_loaded"));
        scratch.write(&persisted_fixture());
        assert_eq!(state.cached_bound("account-a", || true).account, Some(known_account()));
        assert_eq!(state.cached_bound("account-b", || true).account, None);
        assert_eq!(state.cached_bound("account-a", || true).account, Some(known_account()));
        let checks = AtomicUsize::new(0);
        let denied = scratch.state().cached_bound("account-a", || checks.fetch_add(1, Ordering::SeqCst) == 0);
        assert_eq!(denied.error_code, Some("auth_changed"));
        assert_eq!(denied.account, None);
        assert_eq!(denied.windows, QuotaWindows::default());
        let rejected = scratch.state();
        assert_eq!(rejected.cached_bound("account-a", || false).account, None);
        assert!(!rejected.cache.lock().unwrap().persistence_loaded);
    }
    #[test]
    fn persistence_refresh_rejects_older_invalid_and_other_account_records() {
        let scratch = QuotaScratch::new();
        let original = persisted_fixture();
        scratch.write(&original);
        let host = scratch.state();
        let expected = host.cached_bound("account-a", || true);
        for (key, value) in [
            ("collectedAt", json!(original["collectedAt"].as_u64().unwrap() - 1)),
            ("collectedAt", json!(now_seconds() + 3600)),
            ("accountFingerprint", json!(account_fingerprint("account-b"))),
        ] {
            let mut record = original.clone();
            record[key] = value;
            record["windows"]["fiveHour"]["usedPercentage"] = json!(1.0);
            scratch.write(&record);
            assert_eq!(host.cached_bound("account-a", || true), expected);
        }
        for bytes in [b"{malformed".to_vec(), vec![b' '; MAX_PERSISTED_BYTES + 1]] {
            std::fs::write(scratch.path(), bytes).unwrap();
            assert_eq!(host.cached_bound("account-a", || true), expected);
        }
        std::fs::remove_file(scratch.path()).unwrap();
        assert_eq!(host.cached_bound("account-a", || true), expected);
    }
    #[test]
    fn unchanged_disk_cannot_undo_live_usage_after_failed_persistence() {
        let scratch = QuotaScratch::new();
        let original = persisted_fixture();
        scratch.write(&original);
        let state = scratch.state();
        state.cached_bound("account-a", || true);
        let mut intermediate = known_window();
        intermediate.five_hour.as_mut().unwrap().used_percentage = 30.0;
        state.ingest_bound("account-a", intermediate);
        let original: Value = serde_json::from_slice(&std::fs::read(scratch.path()).unwrap()).unwrap();
        std::fs::remove_file(scratch.path()).unwrap();
        std::fs::create_dir(scratch.path()).unwrap(); // Force the atomic publish to fail.
        let mut fresh = known_window();
        fresh.five_hour.as_mut().unwrap().used_percentage = 42.0;
        state.ingest_bound("account-a", fresh.clone());
        // Force the equal-second case even if this test crosses a clock tick.
        state.cache.lock().unwrap().snapshot.as_mut().unwrap().collected_at = original["collectedAt"].as_u64();
        std::fs::remove_dir(scratch.path()).unwrap();
        scratch.write(&original);
        for _ in 0..2 {
            assert_eq!(state.cached_bound("account-a", || true).windows, fresh);
        }
    }
    #[test]
    fn persisted_schema_rejects_invalid_future_and_oversized_records() {
        let scratch = QuotaScratch::new();
        let valid = persisted_fixture();
        let mut invalid = Vec::new();
        for (key, value) in [
            ("version", json!(2)),
            ("collectedAt", json!(now_seconds() + 3600)),
            ("collectedAt", json!("123")),
            ("collectedAt", Value::Null),
            ("source", json!("unknown")),
            ("source", Value::Null),
            ("accountFingerprint", account_fingerprint("account-b").into()),
            ("credentials", json!("forbidden")),
        ] {
            let mut altered = valid.clone();
            altered[key] = value;
            invalid.push(altered);
        }
        for value in [json!(-1), json!(101), json!("80"), Value::Null] {
            let mut altered = valid.clone();
            altered["windows"]["fiveHour"]["usedPercentage"] = value;
            invalid.push(altered);
        }
        for (field, value) in [("resetsAt", json!(u64::MAX)), ("resetsAt", json!(-1)), ("raw", json!(true))] {
            let mut altered = valid.clone();
            altered["windows"]["fiveHour"][field] = value;
            invalid.push(altered);
        }
        for (field, value) in [("plan", json!("Claude API")), ("plan", json!("x".repeat(129))), ("email", json!("a\nb")), ("token", json!("forbidden"))] {
            let mut altered = valid.clone();
            altered["account"][field] = value;
            invalid.push(altered);
        }
        for record in invalid {
            scratch.write(&record);
            let reply = scratch.state().cached_bound("account-a", || true);
            assert_eq!(reply.account, None, "{record}");
            assert_eq!(reply.windows, QuotaWindows::default(), "{record}");
        }
        for bytes in [b"{malformed".to_vec(), vec![b' '; MAX_PERSISTED_BYTES + 1]] {
            std::fs::write(scratch.path(), bytes).unwrap();
            assert_eq!(scratch.state().cached_bound("account-a", || true).account, None);
        }
        let mut zero = valid;
        zero["windows"]["fiveHour"]["usedPercentage"] = json!(0);
        scratch.write(&zero);
        assert_eq!(scratch.state().cached_bound("account-a", || true).windows.five_hour.unwrap().used_percentage, 0.0);
    }
    #[test]
    fn independent_passive_process_keeps_identity_initialized_after_its_empty_binding() {
        let scratch = QuotaScratch::new();
        let passive_process = scratch.state();
        assert_eq!(passive_process.cached_bound("account-a", || true).account, None);
        // Another process persists an identity after this one bound an empty cache.
        scratch.write(&persisted_fixture());
        let fresh = QuotaWindows {
            five_hour: Some(QuotaWindow { used_percentage: 0.0, resets_at: None }),
            seven_day: None,
        };
        passive_process.ingest_bound("account-a", fresh.clone());
        let restored = scratch.state().cached_bound("account-a", || true);
        assert_eq!(restored.account, Some(known_account()));
        assert_eq!(restored.windows, fresh);
        assert_eq!(restored.source, Some("native_stream"));
    }
    #[test]
    fn auth_change_during_passive_update_cannot_overwrite_persisted_identity() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let scratch = QuotaScratch::new();
        let original = persisted_fixture();
        scratch.write(&original);
        let state = scratch.state();
        let checks = AtomicUsize::new(0);
        state.ingest_bound_checked("account-a", known_window(), || checks.fetch_add(1, Ordering::SeqCst) < 2);
        let unchanged: Value = serde_json::from_slice(&std::fs::read(scratch.path()).unwrap()).unwrap();
        assert_eq!(unchanged, original);
    }
    #[test]
    fn failed_persistence_keeps_live_account_and_usage_and_cleans_temporary_files() {
        let scratch = QuotaScratch::new();
        scratch.write(&persisted_fixture());
        let state = scratch.state();
        let loaded = state.cached_bound("account-a", || true);
        assert_eq!(loaded.account, Some(known_account()));
        std::fs::remove_file(scratch.path()).unwrap();
        std::fs::create_dir(scratch.path()).unwrap(); // Rename over a directory must fail.
        state.ingest_bound("account-a", known_window());
        assert_eq!(state.cached_bound("account-a", || true).status, "ready");
        assert!(state.persist_cache(&mut state.cache.lock().unwrap()).is_err());
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
        assert_eq!(state.cached_bound("account-a", || true).account, loaded.account);
        assert_eq!(state.cached_bound("account-a", || true).source, Some("native_stream"));
    }
    #[test]
    fn older_live_observation_does_not_reverse_newer_persisted_observation() {
        let scratch = QuotaScratch::new();
        let latest = persisted_fixture();
        scratch.write(&latest);
        let state = scratch.state();
        let mut cache = state.cache.lock().unwrap();
        state.bind_cache(&mut cache, "account-a");
        let snapshot = cache.snapshot.as_mut().unwrap();
        snapshot.collected_at = Some(latest["collectedAt"].as_u64().unwrap() - 1);
        snapshot.windows.five_hour.as_mut().unwrap().used_percentage = 10.0;
        assert!(state.persist_cache(&mut cache).is_ok());
        let unchanged: Value = serde_json::from_slice(&std::fs::read(scratch.path()).unwrap()).unwrap();
        assert_eq!(unchanged, latest);
    }
    #[test]
    fn passive_updates_notify_and_feed_cache_reads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let state = ClaudeQuotaState::default();
        let notifications = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&notifications);
        state.set_notifier(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        state.ingest_bound("account-a", QuotaWindows::default());
        assert_eq!(notifications.load(Ordering::SeqCst), 0);
        state.ingest_bound("account-a", known_window());
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
        let cached = state.cached_bound("account-a", || true);
        assert_eq!(cached.status, "ready");
        assert_eq!(cached.source, Some("native_stream"));
        assert_eq!(cached.windows, known_window());
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
        let other = state.cached_bound("account-b", || true);
        assert_eq!(other.windows, QuotaWindows::default());
        assert_eq!(other.collected_at, None);
    }
    #[test]
    fn cache_only_reply_rechecks_auth_and_workspace_and_ages_without_network() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let state = ClaudeQuotaState::default();
        state.ingest_bound("account-a", known_window());
        let checks = AtomicUsize::new(0);
        let changed =
            state.cached_bound("account-a", || checks.fetch_add(1, Ordering::SeqCst) == 0);
        assert_eq!(changed.error_code, Some("auth_changed"));
        assert_eq!(changed.windows, QuotaWindows::default());
        let mut aged = state.cached_bound("account-a", || true);
        let at = aged.collected_at.unwrap();
        aged.expire(at + COOLDOWN.as_secs() + 1);
        assert_eq!(aged.status, "stale");
        assert!(aged.windows.five_hour.is_some());
        aged.expire(at + 601);
        assert_eq!(aged.status, "stale");
        assert!(aged.windows.five_hour.is_some());
        aged.expire(at + MAX_CACHE_AGE);
        assert_eq!(aged.status, "stale");
        assert!(aged.windows.five_hour.is_some());
        assert_eq!(aged.error_code, None);
    }

    #[test]
    fn stream_unified_window_utilization_is_a_fraction() {
        let stream = |n| json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":n,"resetsAt":2000000000}}}});
        assert_eq!(
            parse_stream(&stream(0.8), 0)
                .unwrap()
                .five_hour
                .unwrap()
                .used_percentage,
            80.0
        );
        assert!(parse_stream(&stream(80.0), 0).unwrap().five_hour.is_none());
    }
    #[test]
    fn statusline_rate_limits_use_header_percent_and_unix_reset() {
        let event = json!({
            "type": "rate_limit_event",
            "rate_limits": {
                "five_hour": {"used_percentage": 42.5, "resets_at": 2_000_000_000},
                "seven_day": {"used_percentage": 15, "resets_at": 2_100_000_000}
            }
        });
        let parsed = parse_stream(&event, 0).unwrap();
        assert_eq!(parsed.five_hour.as_ref().unwrap().used_percentage, 42.5);
        assert_eq!(parsed.five_hour.as_ref().unwrap().resets_at, Some(2_000_000_000));
        assert_eq!(parsed.seven_day.as_ref().unwrap().used_percentage, 15.0);
        let token = "sk-ant-oat01-test-token";
        let stamp = oauth_quota_stamp(token).unwrap();
        assert!(!stamp.contains(token));
        assert_eq!(stamp.len(), "oauth:".len() + 64);
        let scratch = QuotaScratch::new();
        let state = scratch.state();
        state.ingest_bound_checked(&stamp, parsed.clone(), || true);
        assert_eq!(state.cached_bound(&stamp, || true).windows, parsed);
        let raw = std::fs::read_to_string(scratch.path()).unwrap();
        assert!(!raw.contains(token));
    }
    #[test]
    fn null_unknown_malformed_and_expired_windows_never_invent_zero() {
        assert!(window(&json!({"utilization":0.5,"resetsAt":10}), 10).is_none());
        assert!(window(&json!({"utilization":0.5,"resetsAt":-1}), 0).is_none());
        let without_reset = window(&json!({"utilization":0.0,"resetsAt":null}), 0).unwrap();
        assert_eq!(without_reset.resets_at, None);
    }
    #[test]
    fn alternate_auth_channels_are_rejected_instead_of_silently_replaced() {
        assert!(!auth_env_is_default(Some(
            &serde_json::json!({"anthropic_api_key":"alternate-context"})
        )));
        assert!(auth_env_is_default(None));
        assert!(auth_env_is_default(Some(
            &serde_json::json!({"HTTPS_PROXY": "http://127.0.0.1:7897"})
        )));
        for key in AUTH_OVERRIDES {
            let mut env = serde_json::Map::new();
            env.insert(
                (*key).to_owned(),
                Value::String("alternate-context".to_owned()),
            );
            assert!(!auth_env_is_default(Some(&Value::Object(env))), "{key}");
        }
        assert!(!local_workspace_auth_is_default(std::path::Path::new(
            "wsl://Ubuntu/project"
        )));
        assert!(!local_workspace_auth_is_default(std::path::Path::new(
            "ssh://server/project"
        )));
    }
}
#[tauri::command]
pub async fn claude_quota_read(
    state: tauri::State<'_, Arc<ClaudeQuotaState>>,
    provider_id: Option<String>,
    force: Option<bool>,
    cache_only: Option<bool>,
    workspace_path: Option<String>,
) -> Result<ClaudeQuotaSnapshot, String> {
    // 【对话额度】force 只保留 IPC 兼容，不能再触发 CLI。
    let _ = force;
    if workspace_path
        .as_ref()
        .is_some_and(|path| !local_workspace_auth_is_default(std::path::Path::new(path)))
    {
        return Ok(ClaudeQuotaSnapshot::unavailable("unsupported_auth_context"));
    }
    // 【对话额度】force 与 cache_only 都不再启动 CLI。调用方只拿到对话缓存。
    Ok(tokio::time::timeout(
        Duration::from_secs(29),
        state.read(
            provider_id.as_deref(),
            cache_only.unwrap_or(false),
            workspace_path.as_deref().map(std::path::Path::new),
        ),
    )
    .await
    .unwrap_or_else(|_| ClaudeQuotaSnapshot::unavailable("query_timeout")))
}
