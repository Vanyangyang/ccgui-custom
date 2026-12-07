//! Read-only native account quota via the official `agy` CLI (`/usage` and `/credits`).
//! Never reads OAuth token contents, refreshes credentials, or calls private backend APIs directly.
use crate::claude_quota::{QuotaWindow, QuotaWindows};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncReadExt};

const COOLDOWN: Duration = Duration::from_secs(60);
const MAX_AGE: u64 = 3600;
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_DOTENV_SCAN: u64 = 64 * 1024;
const MAX_BINDINGS: usize = 16;
const MAX_VERDICTS: usize = 32;
const VERDICT_FILE: &str = "agy-quota-slash-verdicts.json";

const DOTENV_AUTH_KEYS: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "ANTIGRAVITY_HOME",
    "AGY_ADC_AUTH",
    "GOOGLE_APPLICATION_CREDENTIALS",
];

/// `agy` 1.1.11 introduced non-interactive print-mode answers for `/usage` and `/credits`.
const MIN_SUPPORTED_VERSION: (u64, u64, u64) = (1, 1, 11);
/// `agy` 1.5.0+ has been verified to expand read-only `/usage` in print mode with zero model turns.
const AUTO_VERIFIED_MIN_VERSION: (u64, u64, u64) = (1, 5, 0);
/// Builds whose print mode sends `/usage` to the model before slash commands load
/// (1.4.7: a billed model turn with no quota payload).
const KNOWN_UNEXPANDED: &[&str] = &["1.4.7"];

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgyQuotaGroup {
    pub id: &'static str,
    pub windows: QuotaWindows,
}
/// AI credits from the native `/credits` command. `None` means unknown, not zero.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgyCredits {
    pub remaining: f64,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgyQuotaSnapshot {
    pub status: &'static str,
    pub groups: Vec<AgyQuotaGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<AgyCredits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collected_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'static str>,
}
impl AgyQuotaSnapshot {
    fn unavailable(code: &'static str) -> Self {
        Self {
            status: "unavailable",
            error_code: Some(code),
            ..Default::default()
        }
    }
    fn expire(&mut self, now: u64) {
        if self.collected_at.is_none_or(|at| at > now) {
            self.groups.clear();
        }
        if self
            .collected_at
            .is_none_or(|at| at > now || now - at >= MAX_AGE)
        {
            self.credits = None;
        }
        self.groups.retain(|g| g.windows != QuotaWindows::default());
        if self.groups.is_empty() {
            self.status = "unavailable";
            self.error_code.get_or_insert("quota_not_available");
        } else if self
            .groups
            .iter()
            .flat_map(|g| [&g.windows.five_hour, &g.windows.seven_day])
            .flatten()
            .any(|w| w.resets_at.is_some_and(|at| at <= now))
            || self
                .collected_at
                .is_some_and(|at| at > now || now.saturating_sub(at) >= 120)
        {
            self.status = "stale";
        }
    }
}
fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// Strict, bounded RFC3339 parsing; impossible dates and unknown offsets fail closed.
fn reset_time(input: &str) -> Option<u64> {
    let b = input.as_bytes();
    if !(20..=64).contains(&b.len())
        || !input.is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> {
        input[a..z]
            .bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| input[a..z].parse().ok())
            .flatten()
    };
    let (year, month, day, hour, minute, second) = (
        num(0, 4)?,
        num(5, 7)?,
        num(8, 10)?,
        num(11, 13)?,
        num(14, 16)?,
        num(17, 19)?,
    );
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1970..=9999).contains(&year)
        || !(1..=days).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut tail = &input[19..];
    if let Some(fraction) = tail.strip_prefix('.') {
        let len = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 {
            return None;
        }
        tail = &fraction[len..];
    }
    let offset = if matches!(tail, "Z" | "z") {
        0
    } else {
        let t = tail.as_bytes();
        if t.len() != 6
            || !matches!(t[0], b'+' | b'-')
            || t[3] != b':'
            || !t[1..3].iter().chain(t[4..6].iter()).all(u8::is_ascii_digit)
            || tail == "-00:00"
        {
            return None;
        }
        let h: i64 = tail[1..3].parse().ok()?;
        let m: i64 = tail[4..6].parse().ok()?;
        if h > 23 || m > 59 {
            return None;
        }
        (h * 3600 + m * 60) * if t[0] == b'+' { 1 } else { -1 }
    };
    let y = year - i64::from(month <= 2);
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let days =
        era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + day - 1 - 719468;
    let seconds = days * 86400 + hour * 3600 + minute * 60 + second - offset;
    (0..=253_402_300_799)
        .contains(&seconds)
        .then_some(seconds as u64)
}

fn normalize_bucket_id(id: &str) -> &str {
    match id {
        "gemini-wtu-5h" => "gemini-5h",
        "gemini-wtu-weekly" => "gemini-weekly",
        "gemini-argon-wtu-5h" => "argon-5h",
        "gemini-argon-wtu-weekly" => "argon-weekly",
        other => other,
    }
}

fn classify_error_text(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("authentication required")
        || lower.contains("not authenticated")
        || lower.contains("unauthenticated")
        || lower.contains("sign in")
        || lower.contains("login required")
        || lower.contains("not logged in")
    {
        return Some("auth_missing");
    }
    if lower.contains("gemini_api_key")
        || lower.contains("google_api_key")
        || lower.contains("api key")
        || lower.contains("ai studio")
        || lower.contains("no account quota")
    {
        return Some("unsupported_auth_context");
    }
    if lower.contains("permission_denied")
        || lower.contains("permission denied")
        || lower.contains("tos_violation")
        || lower.contains("forbidden")
        || lower.contains("403")
        || lower.contains("not authorized")
    {
        return Some("quota_forbidden");
    }
    if lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("429")
        || lower.contains("resource_exhausted")
    {
        return Some("quota_rate_limited");
    }
    if lower.contains("print timeout")
        || lower.contains("timed out")
        || lower.contains("deadline exceeded")
    {
        return Some("query_timeout");
    }
    None
}

fn classify_cli_error(exit_code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> &'static str {
    if exit_code == Some(3) {
        return "query_timeout";
    }
    if let Ok(value) = serde_json::from_slice::<Value>(stdout) {
        for field in [
            value.get("error").and_then(Value::as_str),
            value.get("response").and_then(Value::as_str),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(code) = classify_error_text(field) {
                return code;
            }
        }
    }
    let stderr_text = String::from_utf8_lossy(stderr);
    if let Some(code) = classify_error_text(&stderr_text) {
        return code;
    }
    let stdout_text = String::from_utf8_lossy(stdout);
    if let Some(code) = classify_error_text(&stdout_text) {
        return code;
    }
    if exit_code == Some(2) {
        return "unsupported_auth_context";
    }
    "query_failed"
}

fn parse_usage(value: &Value, now: u64) -> Result<Vec<AgyQuotaGroup>, &'static str> {
    let invalid = "invalid_response";
    if value.get("status").and_then(Value::as_str) == Some("ERROR") {
        if let Some(code) = value
            .get("error")
            .and_then(Value::as_str)
            .and_then(classify_error_text)
        {
            return Err(code);
        }
        return Err("query_failed");
    }
    if value.get("status").and_then(Value::as_str) != Some("SUCCESS")
        || value.pointer("/command/name").and_then(Value::as_str) != Some("usage")
    {
        return Err(invalid);
    }
    let groups = value
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .ok_or(invalid)?;
    if groups.len() > 32 {
        return Err(invalid);
    }
    let mut result = vec![
        AgyQuotaGroup {
            id: "gemini",
            windows: Default::default(),
        },
        AgyQuotaGroup {
            id: "third_party",
            windows: Default::default(),
        },
        AgyQuotaGroup {
            id: "gemini_argon",
            windows: Default::default(),
        },
    ];
    let mut seen = HashSet::new();
    let mut disabled_count = 0;
    for group in groups {
        let buckets = group
            .get("buckets")
            .and_then(Value::as_array)
            .ok_or(invalid)?;
        if buckets.len() > 64 {
            return Err(invalid);
        }
        for bucket in buckets {
            let raw_id = bucket.get("id").and_then(Value::as_str).ok_or(invalid)?;
            let id = normalize_bucket_id(raw_id);
            let (index, suffix) = if let Some(s) = id.strip_prefix("argon-") {
                (2, s)
            } else if let Some(s) = id.strip_prefix("gemini-") {
                (0, s)
            } else if let Some(s) = id.strip_prefix("3p-") {
                (1, s)
            } else {
                continue;
            };
            let window = bucket
                .get("window")
                .and_then(Value::as_str)
                .ok_or(invalid)?;
            if !matches!(window, "5h" | "weekly")
                || suffix != window
                || !seen.insert((index, window))
            {
                return Err(invalid);
            }
            // A weekly limit can disable the 5h bucket. Its remaining fraction
            // is then historical and its reset time may be absent.
            match bucket.get("disabled") {
                None | Some(Value::Null) | Some(Value::Bool(false)) => {}
                Some(Value::Bool(true)) => {
                    disabled_count += 1;
                    continue;
                }
                Some(_) => return Err(invalid),
            }
            let remaining = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|f| f.is_finite() && (0.0..=1.0).contains(f))
                .ok_or(invalid)?;
            let reset = match bucket.get("reset_time") {
                // Full (100% remaining) windows have not started a rolling countdown
                // yet, so the upstream API omits resetTime.
                None | Some(Value::Null) if remaining == 1.0 => None,
                Some(value) => {
                    let at = value.as_str().and_then(reset_time).ok_or(invalid)?;
                    if at <= now {
                        continue;
                    }
                    Some(at)
                }
                None => return Err(invalid),
            };
            let slot = if window == "5h" {
                &mut result[index].windows.five_hour
            } else {
                &mut result[index].windows.seven_day
            };
            *slot = Some(QuotaWindow {
                used_percentage: 100.0 * (1.0 - remaining),
                resets_at: reset,
            });
        }
    }
    result.retain(|g| g.windows != QuotaWindows::default());
    // An empty/expired response is not an explicit revocation. Only a
    // validated response disabling every supported bucket clears old usage.
    if result.is_empty() && (seen.is_empty() || disabled_count != seen.len()) {
        return Err("quota_not_available");
    }
    Ok(result)
}

/// `/credits` reply: `{"status":"SUCCESS","command":{"name":"credits","data":{"remaining_credits":N}}}`.
fn parse_credits(value: &Value) -> Option<AgyCredits> {
    if value.get("status").and_then(Value::as_str) != Some("SUCCESS")
        || value.pointer("/command/name").and_then(Value::as_str) != Some("credits")
        || slash_verdict(value, "credits") != Some(SlashVerdict::Expands)
    {
        return None;
    }
    value
        .pointer("/command/data/remaining_credits")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|remaining| AgyCredits { remaining })
}

#[derive(Clone)]
struct Binding {
    stamp: String,
    bin: String,
    run_dir: PathBuf,
    workspace: PathBuf,
    provider: Option<String>,
}
impl Binding {
    fn current(&self) -> bool {
        binding(self.provider.as_deref(), Some(&self.workspace))
            .is_ok_and(|b| b.stamp == self.stamp)
    }
}
fn stamp_file(stamp: &mut Sha256, path: &Path) -> Result<(), &'static str> {
    stamp.update(path.to_string_lossy().as_bytes());
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => stamp.update(
            format!(
                "|{}:{:?}:{:?};",
                m.len(),
                m.modified().ok(),
                m.created().ok()
            )
            .as_bytes(),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => stamp.update(b"|missing;"),
        _ => return Err("auth_metadata_unavailable"),
    }
    Ok(())
}

/// Checks whether a project `.env` file declares an uncommented AGY auth override
/// key without retaining or logging any value. Unreadable or oversized files fail
/// closed by returning `true` so they isolate from the shared account cache.
fn dotenv_has_agy_auth_override(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if meta.len() > MAX_DOTENV_SCAN {
        return true;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return true;
    };
    let text = String::from_utf8_lossy(&bytes);
    for raw_line in text.lines() {
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if !value.is_empty()
            && DOTENV_AUTH_KEYS
                .iter()
                .any(|auth_key| key.eq_ignore_ascii_case(auth_key))
        {
            return true;
        }
    }
    false
}

/// Track global AGY account/config files by metadata without reading secrets,
/// and only isolate a workspace when it actually defines a project-level AGY
/// settings file or auth-overriding `.env`. Ordinary workspaces share one
/// account-wide quota cache. Returns `true` if any workspace override exists.
fn stamp_context_files(
    stamp: &mut Sha256,
    home: &Path,
    user_home: &Path,
    workspace: &Path,
) -> Result<bool, &'static str> {
    for path in [
        home.join("jetski_state.pbtxt"),
        home.join("oauth_creds.json"),
        home.join("settings.json"),
        user_home.join(".gemini/settings.json"),
        user_home.join(".gemini/oauth_creds.json"),
        user_home.join(".gemini/google_accounts.json"),
        user_home.join(".gemini/google_account_id"),
        user_home.join(".gemini/config/config.json"),
        user_home.join(".gemini/antigravity/antigravity_state.pbtxt"),
        user_home.join(".gemini/installation_id"),
    ] {
        stamp_file(stamp, &path)?;
    }
    let user_gemini_settings = user_home.join(".gemini/settings.json");
    let user_cli_settings = home.join("settings.json");
    let mut has_workspace_override = false;
    for directory in workspace.ancestors() {
        // Global user-home files are already stamped above; do not treat user_home
        // or its parent system roots as project-level overrides.
        if directory == user_home {
            break;
        }
        for candidate in [
            directory.join(".gemini/settings.json"),
            directory.join(".gemini/antigravity-cli/settings.json"),
        ] {
            if candidate == user_gemini_settings || candidate == user_cli_settings {
                continue;
            }
            match std::fs::metadata(&candidate) {
                Ok(m) if m.is_file() => {
                    has_workspace_override = true;
                    stamp.update(b"|ws:");
                    stamp_file(stamp, &candidate)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err("auth_metadata_unavailable"),
            }
        }
        let dotenv = directory.join(".env");
        if dotenv_has_agy_auth_override(&dotenv) {
            has_workspace_override = true;
            stamp.update(b"|ws-env:");
            stamp_file(stamp, &dotenv)?;
        }
    }
    Ok(has_workspace_override)
}
fn local_path(path: &Path) -> bool {
    let text = path.to_string_lossy().to_ascii_lowercase();
    !text.starts_with("wsl:")
        && !text.starts_with("ssh:")
        && !text.starts_with("\\\\")
        && !text.starts_with("//")
}
fn credential_context_allowed() -> bool {
    crate::development_profile::root().is_none()
        && [
            "ANTIGRAVITY_HOME",
            "SSH_TTY",
            "SSH_CONNECTION",
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
        ]
        .iter()
        .all(|key| std::env::var_os(key).is_none_or(|value| value.is_empty()))
}

#[cfg(windows)]
fn native_keyring_metadata_fingerprint() -> Option<String> {
    use windows::{
        core::w,
        Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC},
    };
    const MAX_CREDENTIAL_BYTES: u32 = 64 * 1024;
    const MAX_USERNAME_UNITS: usize = 256;
    struct Allocation(*mut CREDENTIALW);
    impl Drop for Allocation {
        fn drop(&mut self) {
            unsafe { CredFree(self.0.cast()) };
        }
    }
    let mut raw = std::ptr::null_mut();
    if unsafe { CredReadW(w!("gemini:antigravity"), CRED_TYPE_GENERIC, None, &mut raw) }.is_err()
        || raw.is_null()
    {
        return None;
    }
    let allocation = Allocation(raw);
    let stored = unsafe { &*allocation.0 };
    // Metadata only: never dereference or read `CredentialBlob` token bytes.
    if stored.CredentialBlobSize == 0 || stored.CredentialBlobSize > MAX_CREDENTIAL_BYTES {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"wincred-meta:v1|");
    hasher.update(stored.LastWritten.dwLowDateTime.to_le_bytes());
    hasher.update(stored.LastWritten.dwHighDateTime.to_le_bytes());
    hasher.update(stored.CredentialBlobSize.to_le_bytes());
    if !stored.UserName.is_null() {
        let mut len = 0usize;
        while len < MAX_USERNAME_UNITS {
            let unit = unsafe { *stored.UserName.0.add(len) };
            if unit == 0 {
                break;
            }
            hasher.update(unit.to_le_bytes());
            len += 1;
        }
    }
    Some(format!("{:x}", hasher.finalize()))
}

#[cfg(not(windows))]
fn native_keyring_metadata_fingerprint() -> Option<String> {
    None
}

/// Metadata-only login change fingerprint for resident native ACP workers and
/// quota cache invalidation. Never reads, parses, refreshes, or transmits OAuth
/// token bytes.
pub(crate) fn native_auth_fingerprint() -> Option<String> {
    if !credential_context_allowed() {
        return None;
    }
    native_keyring_metadata_fingerprint()
}

fn binding(provider: Option<&str>, workspace: Option<&Path>) -> Result<Binding, &'static str> {
    let config = crate::config::read_config().map_err(|_| "provider_auth_unavailable")?;
    let section = config.section("agy").ok_or("custom_channel")?;
    if section.current.as_deref() == Some(crate::config::DISABLED_PROVIDER_ID) {
        return Err("engine_disabled");
    }
    let id = provider
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| section.current.as_deref().unwrap_or("").trim());
    if !matches!(
        id,
        "" | crate::config::LOCAL_PROVIDER_ID | crate::config::LEGACY_LOCAL_CONFIG_TOML_ID
    ) {
        return Err("custom_channel");
    }
    let user_home = crate::development_profile::home()
        .or_else(dirs::home_dir)
        .ok_or("auth_metadata_unavailable")?;
    let workspace = workspace.unwrap_or(user_home.as_path());
    if !workspace.is_absolute() || !local_path(workspace) {
        return Err("workspace_unavailable");
    }
    let workspace = dunce::canonicalize(workspace).map_err(|_| "workspace_unavailable")?;
    if !workspace.is_dir() || !local_path(&workspace) {
        return Err("workspace_unavailable");
    }
    let home = crate::engine::agy::agy_home();
    if !local_path(&home) {
        return Err("unsupported_auth_context");
    }
    let settings = crate::settings::read_settings().map_err(|_| "cli_unavailable")?;
    let bin = crate::engine::engine_bin(&settings, "agy");
    let resolved = dunce::canonicalize(crate::engine::resolve::resolve_launchable_cli_binary(&bin))
        .map_err(|_| "cli_unavailable")?;
    if !resolved.is_file() || !local_path(&resolved) {
        return Err("cli_unavailable");
    }
    let bin = resolved.to_str().ok_or("cli_unavailable")?.to_owned();
    let mut stamp = Sha256::new();
    stamp.update(format!("{bin}|{}|{id}|", home.display()));
    stamp.update(serde_json::to_vec(section).map_err(|_| "provider_auth_unavailable")?);
    stamp_file(&mut stamp, &resolved)?;
    let has_workspace_override = stamp_context_files(&mut stamp, &home, &user_home, &workspace)?;
    if credential_context_allowed() {
        stamp.update(b"|cred:");
        match native_keyring_metadata_fingerprint() {
            Some(fp) => stamp.update(fp.as_bytes()),
            None => stamp.update(b"missing"),
        }
    }
    let run_dir = if has_workspace_override {
        workspace.clone()
    } else {
        dunce::canonicalize(&user_home).unwrap_or_else(|_| workspace.clone())
    };
    Ok(Binding {
        stamp: format!("{:x}", stamp.finalize()),
        bin,
        run_dir,
        workspace,
        provider: provider.map(str::to_owned),
    })
}

async fn read_bounded(reader: impl AsyncRead + Unpin) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_OUTPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "query_failed")?;
    if bytes.len() > MAX_OUTPUT {
        return Err("response_too_large");
    }
    Ok(bytes)
}

async fn run_slash(binding: &Binding, slash: &str, timeout: &str) -> Result<Value, &'static str> {
    let mut cmd = crate::engine::command_for_binary(&binding.bin);
    crate::engine::agy::configure_background_command(&mut cmd);
    cmd.args([
        "--output-format",
        "json",
        "--print-timeout",
        timeout,
        "--print",
        slash,
    ])
    .current_dir(&binding.run_dir)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn().map_err(|_| "cli_unavailable")?;
    #[cfg(windows)]
    let _job = crate::engine::job::assign_kill_on_close(&child).ok_or("cli_unavailable")?;
    let stdout = child.stdout.take().ok_or("query_failed")?;
    let stderr = child.stderr.take().ok_or("query_failed")?;
    let (output, err_output, status) =
        tokio::try_join!(read_bounded(stdout), read_bounded(stderr), async {
            child.wait().await.map_err(|_| "query_failed")
        })?;
    if !status.success() {
        return Err(classify_cli_error(status.code(), &output, &err_output));
    }
    serde_json::from_slice(&output).or_else(|_| {
        output
            .iter()
            .position(|&b| b == b'{')
            .ok_or("invalid_response")
            .and_then(|i| serde_json::from_slice(&output[i..]).map_err(|_| "invalid_response"))
    })
}

fn version_base(version: &str) -> Option<&str> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let base = version.split(['-', '+']).next()?;
    let parts: Vec<_> = base.split('.').collect();
    (parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
    .then_some(base)
}

fn version_semver(version: &str) -> Option<(u64, u64, u64)> {
    let base = version_base(version)?;
    let mut parts = base.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SlashVerdict {
    Expands,
    NotExpanded,
}

#[derive(Debug, PartialEq, Eq)]
enum Gate {
    Run,
    Skip(&'static str),
}

fn positive_token_count(usage: &Value, key: &str) -> bool {
    usage
        .get(key)
        .and_then(Value::as_u64)
        .is_some_and(|count| count > 0)
}

/// Official read-only print-mode slash commands return `command.name == expected`
/// alongside an empty `conversation_id`, `num_turns: 0`, and zero token usage.
/// Any non-empty conversation, turn count, token spend, or plain text reply
/// without `command` means the CLI sent the prompt to a model instead.
fn slash_verdict(value: &Value, expected_command: &str) -> Option<SlashVerdict> {
    let has_conversation = value
        .get("conversation_id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.trim().is_empty());
    let has_turns = value
        .get("num_turns")
        .and_then(Value::as_u64)
        .is_some_and(|turns| turns > 0);
    let has_tokens = value.get("usage").is_some_and(|usage| {
        positive_token_count(usage, "total_tokens")
            || positive_token_count(usage, "input_tokens")
            || positive_token_count(usage, "output_tokens")
    });
    if has_conversation || has_turns || has_tokens {
        return Some(SlashVerdict::NotExpanded);
    }
    if value.pointer("/command/name").and_then(Value::as_str) == Some(expected_command) {
        return Some(SlashVerdict::Expands);
    }
    if value.get("command").is_none()
        && value.get("status").and_then(Value::as_str) == Some("SUCCESS")
        && value
            .get("response")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    {
        return Some(SlashVerdict::NotExpanded);
    }
    None
}

fn gate(version: &str, recorded: Option<SlashVerdict>, manual: bool) -> Gate {
    let (Some(base), Some(semver)) = (version_base(version), version_semver(version)) else {
        return Gate::Skip("cli_version_unavailable");
    };
    if semver < MIN_SUPPORTED_VERSION
        || KNOWN_UNEXPANDED.contains(&base)
        || recorded == Some(SlashVerdict::NotExpanded)
    {
        return Gate::Skip("slash_unexpanded");
    }
    if recorded == Some(SlashVerdict::Expands) || semver >= AUTO_VERIFIED_MIN_VERSION {
        return Gate::Run;
    }
    if manual {
        Gate::Run
    } else {
        Gate::Skip("probe_requires_manual")
    }
}

struct VerdictStore {
    path: PathBuf,
    key: String,
}
static VERDICT_LOCK: Mutex<()> = Mutex::new(());
// A failed write must not let another request repeat a possibly billed probe.
// Keep at most MAX_VERDICTS paths, then fail closed for the whole process.
static FAILED_HISTORY: Mutex<(bool, Vec<PathBuf>)> = Mutex::new((false, Vec::new()));
impl VerdictStore {
    fn new(path: PathBuf, bin: &str, version: &str) -> Self {
        Self {
            path,
            key: format!("{version}|{bin}"),
        }
    }
    fn load_all(&self) -> Result<HashMap<String, SlashVerdict>, &'static str> {
        let failed = FAILED_HISTORY.lock().unwrap_or_else(|p| p.into_inner());
        if failed.0 || failed.1.contains(&self.path) {
            return Err("probe_history_unavailable");
        }
        drop(failed);
        match std::fs::read_to_string(&self.path) {
            Ok(raw) => serde_json::from_str(&raw).map_err(|_| "probe_history_unavailable"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(_) => Err("probe_history_unavailable"),
        }
    }
    fn get(&self) -> Result<Option<SlashVerdict>, &'static str> {
        Ok(self.load_all()?.get(&self.key).copied())
    }
    /// Persisted so a restart never repeats a probe that already cost a turn.
    fn record(&self, verdict: SlashVerdict) -> Result<(), &'static str> {
        let _lock = VERDICT_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.load_all()?;
        if all.get(&self.key) == Some(&verdict) {
            return Ok(());
        }
        if all.len() >= MAX_VERDICTS && !all.contains_key(&self.key) {
            return Err("probe_history_full");
        }
        all.insert(self.key.clone(), verdict);
        let persisted = (|| {
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent).map_err(|_| "probe_history_unavailable")?;
            }
            let text =
                serde_json::to_string_pretty(&all).map_err(|_| "probe_history_unavailable")?;
            crate::settings::atomic_write(&self.path, &text)
                .map_err(|_| "probe_history_unavailable")
        })();
        if persisted.is_err() {
            let mut failed = FAILED_HISTORY.lock().unwrap_or_else(|p| p.into_inner());
            if failed.1.len() >= MAX_VERDICTS {
                failed.0 = true;
            } else if !failed.1.contains(&self.path) {
                failed.1.push(self.path.clone());
            }
        }
        persisted
    }
}

static VERSIONS: LazyLock<Mutex<HashMap<String, (u64, u64, String)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// `agy --version` starts no language server and no model request.
async fn cli_version(bin: &str) -> Option<String> {
    let resolved = crate::engine::resolve::resolve_launchable_cli_binary(bin);
    let bin = resolved.as_str();
    let meta = std::fs::metadata(bin).ok()?;
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    if let Some((l, m, version)) = VERSIONS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(bin)
    {
        if *l == len && *m == mtime {
            return Some(version.clone());
        }
    }
    let mut cmd = crate::engine::command_for_binary(bin);
    crate::engine::agy::configure_background_command(&mut cmd);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn().ok()?;
    #[cfg(windows)]
    let _job = crate::engine::job::assign_kill_on_close(&child)?;
    let stdout = child.stdout.take()?;
    let (output, status) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(read_bounded(stdout), async {
            child.wait().await.map_err(|_| "query_failed")
        })
    })
    .await
    .ok()?
    .ok()?;
    let version = String::from_utf8_lossy(&output).trim().to_owned();
    if !status.success()
        || version.is_empty()
        || version.len() > 64
        || !version.bytes().all(|b| b.is_ascii_graphic())
        || version_base(&version).is_none()
    {
        return None;
    }
    let mut versions = VERSIONS.lock().unwrap_or_else(|p| p.into_inner());
    if versions.len() >= MAX_BINDINGS && !versions.contains_key(bin) {
        if let Some(key) = versions.keys().next().cloned() {
            versions.remove(&key);
        }
    }
    versions.insert(bin.to_owned(), (len, mtime, version.clone()));
    Some(version)
}

#[derive(Clone, Debug, PartialEq)]
struct QueryOutput {
    groups: Vec<AgyQuotaGroup>,
    credits: Option<AgyCredits>,
}

async fn query_cli(
    binding: &Binding,
    verdicts: &VerdictStore,
    version: &str,
    manual: bool,
) -> Result<QueryOutput, &'static str> {
    if let Gate::Skip(code) = gate(version, verdicts.get()?, manual) {
        return Err(code);
    }
    let all = verdicts.load_all()?;
    if all.len() >= MAX_VERDICTS && !all.contains_key(&verdicts.key) {
        return Err("probe_history_full");
    }
    let started = Instant::now();
    let usage = tokio::time::timeout(Duration::from_secs(22), run_slash(binding, "/usage", "20s"))
        .await
        .map_err(|_| "query_timeout")??;
    if slash_verdict(&usage, "usage") == Some(SlashVerdict::NotExpanded) {
        verdicts.record(SlashVerdict::NotExpanded)?;
        return Err("slash_unexpanded");
    }
    let groups = parse_usage(&usage, now_seconds())?;
    verdicts.record(SlashVerdict::Expands)?;

    let remaining_budget = Duration::from_secs(32).saturating_sub(started.elapsed());
    let credits = if remaining_budget >= Duration::from_secs(4) {
        let credits_value = tokio::time::timeout(
            Duration::from_secs(10).min(remaining_budget),
            run_slash(binding, "/credits", "8s"),
        )
        .await
        .ok()
        .and_then(Result::ok);
        if credits_value
            .as_ref()
            .and_then(|v| slash_verdict(v, "credits"))
            == Some(SlashVerdict::NotExpanded)
        {
            verdicts.record(SlashVerdict::NotExpanded)?;
            return Err("slash_unexpanded");
        }
        credits_value.as_ref().and_then(parse_credits)
    } else {
        None
    };

    Ok(QueryOutput { groups, credits })
}

fn invalidates_account(code: &str) -> bool {
    matches!(
        code,
        "auth_expired"
            | "auth_changed"
            | "auth_missing"
            | "auth_invalid"
            | "auth_read_failed"
            | "unsupported_auth_context"
            | "quota_forbidden"
    )
}

#[derive(Default)]
struct Entry {
    snapshot: Option<AgyQuotaSnapshot>,
    last_attempt: Option<Instant>,
}
#[derive(Default)]
pub struct AgyQuotaState {
    cache: Mutex<HashMap<String, Entry>>,
    query: tokio::sync::Mutex<()>,
    changed: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    post_turn_scheduled: std::sync::atomic::AtomicBool,
}
pub static STATE: LazyLock<Arc<AgyQuotaState>> =
    LazyLock::new(|| Arc::new(AgyQuotaState::default()));
pub(crate) fn install_events(app: &tauri::AppHandle) {
    use crate::event_sink::Emit;
    use tauri::Manager;
    let emitters = Arc::clone(&app.state::<crate::AppState>().emitters);
    *STATE.changed.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(move || {
        emitters.emit_json("agy-quota://changed", "null")
    }));
}

fn non_retryable_post_turn_error(code: &str) -> bool {
    matches!(
        code,
        "auth_missing"
            | "auth_invalid"
            | "auth_expired"
            | "unsupported_auth_context"
            | "custom_channel"
            | "engine_disabled"
            | "cli_unavailable"
            | "cli_version_unavailable"
            | "slash_unexpanded"
            | "probe_requires_manual"
            | "quota_forbidden"
    )
}

/// Schedule one bounded background refresh of the shared local AGY quota after
/// any AGY turn finishes. Multiple turns inside the 60s cooldown coalesce into a
/// single trailing refresh right after cooldown expires; never runs in tests or
/// headless contexts where desktop events are not installed.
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
        struct ResetFlag(Arc<AgyQuotaState>);
        impl Drop for ResetFlag {
            fn drop(&mut self) {
                self.0
                    .post_turn_scheduled
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _reset = ResetFlag(Arc::clone(&state));
        if !delay.is_zero() {
            // Brief +1s cushion so cooldown has definitively elapsed.
            tokio::time::sleep(delay + Duration::from_secs(1)).await;
        } else {
            // Brief settle pause so AGY finishes flushing usage accounting upstream.
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let Ok(current_binding) = binding(Some(crate::config::LOCAL_PROVIDER_ID), None) else {
            return;
        };
        let verdict_path = crate::paths::app_home().join(VERDICT_FILE);
        let _ = tokio::time::timeout(Duration::from_secs(36), async {
            let version = cli_version(&current_binding.bin).await.unwrap_or_default();
            let verdicts = VerdictStore::new(verdict_path, &current_binding.bin, &version);
            state
                .read_bound_as(
                    false,
                    &current_binding.stamp,
                    false,
                    query_cli(&current_binding, &verdicts, &version, false),
                    || current_binding.current(),
                )
                .await
        })
        .await;
    });
}
impl AgyQuotaState {
    fn cached(&self, stamp: &str, current: impl Fn() -> bool) -> AgyQuotaSnapshot {
        if !current() {
            return AgyQuotaSnapshot::unavailable("auth_changed");
        }
        let mut result = self
            .cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(stamp)
            .and_then(|e| e.snapshot.clone())
            .unwrap_or_else(|| AgyQuotaSnapshot::unavailable("not_loaded"));
        result.expire(now_seconds());
        if !current() {
            return AgyQuotaSnapshot::unavailable("auth_changed");
        }
        result
    }
    #[cfg(test)]
    async fn read_bound(
        &self,
        stamp: &str,
        cache_only: bool,
        query: impl std::future::Future<Output = Result<QueryOutput, &'static str>>,
        current: impl Fn() -> bool,
    ) -> AgyQuotaSnapshot {
        self.read_bound_as(false, stamp, cache_only, query, current)
            .await
    }

    /// `manual` marks a user click: a cooldown hit is then reported instead of
    /// silently answering with the unchanged cache.
    async fn read_bound_as(
        &self,
        manual: bool,
        stamp: &str,
        cache_only: bool,
        query: impl std::future::Future<Output = Result<QueryOutput, &'static str>>,
        current: impl Fn() -> bool,
    ) -> AgyQuotaSnapshot {
        if cache_only {
            return self.cached(stamp, current);
        }
        let _guard = self.query.lock().await;
        if !current() {
            return AgyQuotaSnapshot::unavailable("auth_changed");
        }
        {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.len() >= MAX_BINDINGS && !cache.contains_key(stamp) {
                if let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, e)| e.last_attempt)
                    .map(|(key, _)| key.clone())
                {
                    cache.remove(&oldest);
                }
            }
            let entry = cache.entry(stamp.to_owned()).or_default();
            if entry.last_attempt.is_some_and(|at| at.elapsed() < COOLDOWN) {
                drop(cache);
                let mut cached = self.cached(stamp, current);
                // Only a usable sample gets the notice; an unavailable one keeps its own reason.
                if manual && cached.status != "unavailable" && cached.error_code.is_none() {
                    cached.error_code = Some("refresh_cooldown");
                }
                return cached;
            }
            entry.last_attempt = Some(Instant::now());
        }
        let result = tokio::time::timeout(Duration::from_secs(34), query)
            .await
            .unwrap_or(Err("query_timeout"));
        if !current() {
            return AgyQuotaSnapshot::unavailable("auth_changed");
        }
        let mut snapshot = match result {
            Ok(output) => AgyQuotaSnapshot {
                status: "ready",
                groups: output.groups,
                credits: output.credits,
                collected_at: Some(now_seconds()),
                source: Some("agy_usage"),
                error_code: None,
            },
            Err(code) if invalidates_account(code) => AgyQuotaSnapshot::unavailable(code),
            Err(code) => {
                let mut old = self.cached(stamp, &current);
                if old.status != "unavailable" {
                    old.status = "stale";
                }
                old.error_code = Some(code);
                old
            }
        };
        snapshot.expire(now_seconds());
        if !current() {
            return AgyQuotaSnapshot::unavailable("auth_changed");
        }
        self.cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(stamp.to_owned())
            .or_default()
            .snapshot = Some(snapshot.clone());
        if let Some(callback) = self
            .changed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            callback();
        }
        if !current() {
            return AgyQuotaSnapshot::unavailable("auth_changed");
        }
        snapshot
    }
}
#[tauri::command]
pub async fn agy_quota_read(
    state: tauri::State<'_, Arc<AgyQuotaState>>,
    provider_id: Option<String>,
    force: Option<bool>,
    cache_only: Option<bool>,
    workspace_path: Option<String>,
) -> Result<AgyQuotaSnapshot, String> {
    // Manual and automatic CLI reads share the same cooldown; a manual click that hits it says so.
    let manual = force.unwrap_or(false);
    let cache_only = cache_only.unwrap_or(false);
    let binding = match binding(
        provider_id.as_deref(),
        workspace_path.as_deref().map(Path::new),
    ) {
        Ok(value) => value,
        Err(code) => return Ok(AgyQuotaSnapshot::unavailable(code)),
    };
    if cache_only {
        return Ok(state.cached(&binding.stamp, || binding.current()));
    }
    let verdict_path = crate::paths::app_home().join(VERDICT_FILE);
    Ok(tokio::time::timeout(Duration::from_secs(36), async {
        let version = cli_version(&binding.bin).await.unwrap_or_default();
        let verdicts = VerdictStore::new(verdict_path, &binding.bin, &version);
        state
            .read_bound_as(
                manual,
                &binding.stamp,
                false,
                query_cli(&binding, &verdicts, &version, manual),
                || binding.current(),
            )
            .await
    })
    .await
    .unwrap_or_else(|_| AgyQuotaSnapshot::unavailable("query_timeout")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn response(fraction: Value) -> Value {
        json!({
            "conversation_id": "",
            "status": "SUCCESS",
            "response": "Gemini Models\tFive Hour Limit Remaining\t75%\t2099-01-01T00:00:00Z\n",
            "duration_seconds": 0,
            "num_turns": 0,
            "usage": {"input_tokens": 0, "output_tokens": 0, "thinking_tokens": 0, "cache_read_tokens": 0, "total_tokens": 0},
            "command": {
                "name": "usage",
                "data": {
                    "groups": [{
                        "name": "untrusted display name",
                        "buckets": [{
                            "id": "gemini-5h",
                            "window": "5h",
                            "remaining_fraction": fraction,
                            "reset_time": "2099-01-01T00:00:00Z"
                        }]
                    }]
                }
            }
        })
    }

    fn output(credits: Option<f64>) -> QueryOutput {
        QueryOutput {
            groups: parse_usage(&response(json!(0.75)), now_seconds()).unwrap(),
            credits: credits.map(|remaining| AgyCredits { remaining }),
        }
    }

    fn groups() -> Vec<AgyQuotaGroup> {
        parse_usage(&response(json!(0.75)), now_seconds()).unwrap()
    }

    #[test]
    fn slash_verdict_accepts_zero_turn_command_and_flags_model_turns() {
        let valid_usage = response(json!(0.8));
        assert_eq!(
            slash_verdict(&valid_usage, "usage"),
            Some(SlashVerdict::Expands)
        );
        let valid_credits = json!({
            "conversation_id": "",
            "status": "SUCCESS",
            "response": "Remaining credits\t0\n",
            "duration_seconds": 0,
            "num_turns": 0,
            "usage": {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0},
            "command": {"name": "credits", "data": {"remaining_credits": 0}}
        });
        assert_eq!(
            slash_verdict(&valid_credits, "credits"),
            Some(SlashVerdict::Expands)
        );
        assert_eq!(parse_credits(&valid_credits), Some(AgyCredits { remaining: 0.0 }));

        // Any evidence of a model conversation or token spend must trip NotExpanded.
        for billed in [
            json!({"conversation_id": "abc-123", "status": "SUCCESS", "command": {"name": "usage"}}),
            json!({"conversation_id": "", "status": "SUCCESS", "num_turns": 1, "command": {"name": "usage"}}),
            json!({"conversation_id": "", "status": "SUCCESS", "usage": {"input_tokens": 37000}, "command": {"name": "usage"}}),
            json!({"conversation_id": "", "status": "SUCCESS", "response": "I cannot check your quota."}),
        ] {
            assert_eq!(
                slash_verdict(&billed, "usage"),
                Some(SlashVerdict::NotExpanded),
                "billed payload must be flagged: {billed}"
            );
        }

        // Plain CLI errors without conversation or tokens should not permanently trip NotExpanded.
        let cli_error = json!({
            "conversation_id": "",
            "status": "ERROR",
            "error": "authentication required",
            "num_turns": 0,
            "usage": {"total_tokens": 0}
        });
        assert_eq!(slash_verdict(&cli_error, "usage"), None);
    }

    #[test]
    fn version_gate_blocks_known_unexpanded_old_versions_and_recorded_failures() {
        assert_eq!(gate("1.4.7", None, true), Gate::Skip("slash_unexpanded"));
        assert_eq!(gate("1.4.7", Some(SlashVerdict::Expands), true), Gate::Skip("slash_unexpanded"));
        assert_eq!(gate("1.1.10", None, true), Gate::Skip("slash_unexpanded"));
        assert_eq!(gate("not-a-version", None, true), Gate::Skip("cli_version_unavailable"));
        assert_eq!(gate("1.5.17", Some(SlashVerdict::NotExpanded), true), Gate::Skip("slash_unexpanded"));
        assert_eq!(gate("1.5.17", None, false), Gate::Run);
        assert_eq!(gate("1.5.0", None, false), Gate::Run);
        assert_eq!(gate("1.4.11", None, false), Gate::Skip("probe_requires_manual"));
        assert_eq!(gate("1.4.11", None, true), Gate::Run);
        assert_eq!(gate("1.4.11", Some(SlashVerdict::Expands), false), Gate::Run);
    }

    #[test]
    fn verdict_store_persists_and_fails_closed_on_corrupt_history() {
        let scratch =
            std::env::temp_dir().join(format!("ccgui-agy-verdict-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&scratch).unwrap();
        let path = scratch.join(VERDICT_FILE);
        let store = VerdictStore::new(path.clone(), "C:/bin/agy.exe", "1.5.17");
        assert_eq!(store.get().unwrap(), None);
        store.record(SlashVerdict::Expands).unwrap();
        assert_eq!(store.get().unwrap(), Some(SlashVerdict::Expands));
        store.record(SlashVerdict::NotExpanded).unwrap();
        assert_eq!(store.get().unwrap(), Some(SlashVerdict::NotExpanded));

        std::fs::write(&path, "corrupt-json").unwrap();
        assert_eq!(store.get(), Err("probe_history_unavailable"));
        std::fs::remove_dir_all(&scratch).unwrap();
    }

    #[test]
    fn cli_error_classification_maps_stable_codes_without_leaking_text() {
        assert_eq!(
            classify_cli_error(Some(1), b"", b"Error: authentication required"),
            "auth_missing"
        );
        assert_eq!(
            classify_cli_error(
                Some(2),
                br#"{"status":"ERROR","error":"GEMINI_API_KEY has no account quota; check AI Studio"}"#,
                b""
            ),
            "unsupported_auth_context"
        );
        assert_eq!(
            classify_cli_error(Some(1), b"", b"HTTP 403 PERMISSION_DENIED"),
            "quota_forbidden"
        );
        assert_eq!(
            classify_cli_error(Some(1), b"", b"429 Too Many Requests"),
            "quota_rate_limited"
        );
        assert_eq!(
            classify_cli_error(Some(3), b"", b"[agy] print timeout after 20s"),
            "query_timeout"
        );
        assert_eq!(
            classify_cli_error(Some(1), b"", b"unexpected failure"),
            "query_failed"
        );
    }

    #[test]
    fn parse_credits_validates_command_and_bounds() {
        let valid = json!({
            "conversation_id": "",
            "status": "SUCCESS",
            "num_turns": 0,
            "command": {"name": "credits", "data": {"remaining_credits": 125.5}}
        });
        assert_eq!(
            parse_credits(&valid),
            Some(AgyCredits { remaining: 125.5 })
        );
        for invalid in [
            json!({"status": "ERROR", "command": {"name": "credits", "data": {"remaining_credits": 10}}}),
            json!({"status": "SUCCESS", "command": {"name": "usage", "data": {"remaining_credits": 10}}}),
            json!({"status": "SUCCESS", "command": {"name": "credits", "data": {"remaining_credits": -1}}}),
            json!({"status": "SUCCESS", "command": {"name": "credits", "data": {"remaining_credits": "10"}}}),
            json!({"conversation_id": "conv-1", "status": "SUCCESS", "command": {"name": "credits", "data": {"remaining_credits": 10}}}),
        ] {
            assert_eq!(parse_credits(&invalid), None);
        }
    }

    #[test]
    fn fractions_zero_and_unknown_groups() {
        for (fraction, used) in [(0.0, 100.0), (1.0, 0.0), (0.75, 25.0)] {
            assert_eq!(
                parse_usage(&response(json!(fraction)), 0).unwrap()[0]
                    .windows
                    .five_hour
                    .as_ref()
                    .unwrap()
                    .used_percentage,
                used
            );
        }
        let mut v = response(json!(1));
        v["command"]["data"]["groups"][0]["buckets"][0]["id"] = json!("future-5h");
        assert_eq!(parse_usage(&v, 0), Err("quota_not_available"));
    }

    #[test]
    fn usage_preserves_real_zero_and_separate_argon_windows() {
        let v = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[
            {"buckets":[
                {"id":"gemini-5h","window":"5h","remaining_fraction":0.5,"reset_time":"2099-01-01T00:00:00Z"},
                {"id":"gemini-argon-wtu-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2099-01-01T00:00:00Z"},
                {"id":"3p-5h","window":"5h","disabled":true}
            ]}
        ]}}});
        let parsed = parse_usage(&v, now_seconds()).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "gemini");
        assert_eq!(parsed[1].id, "gemini_argon");
        assert_eq!(
            parsed[1]
                .windows
                .seven_day
                .as_ref()
                .unwrap()
                .used_percentage,
            100.0
        );
    }

    #[test]
    fn rejects_invalid_and_duplicate_buckets() {
        for v in [json!(-0.01), json!(1.01), json!("0.5"), Value::Null] {
            assert!(parse_usage(&response(v), 0).is_err());
        }
        for (key, value) in [
            ("window", json!("weekly")),
            ("reset_time", json!("2026-02-30T00:00:00Z")),
        ] {
            let mut v = response(json!(0.5));
            v["command"]["data"]["groups"][0]["buckets"][0][key] = value;
            assert!(parse_usage(&v, 0).is_err());
        }
        let mut v = response(json!(0.5));
        let duplicate = v["command"]["data"]["groups"][0].clone();
        v["command"]["data"]["groups"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(parse_usage(&v, 0).is_err());
        v["status"] = json!("ERROR");
        assert_eq!(parse_usage(&v, 0), Err("query_failed"));
    }

    #[test]
    fn disabled_window_preserves_other_windows_and_real_zero() {
        let v = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[
            {"buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.002357103396207094,"reset_time":"2099-01-01T00:00:00Z"},
                {"id":"gemini-5h","window":"5h","remaining_fraction":1,"reset_time":"2099-01-01T00:00:00Z"}
            ]},
            {"buckets":[
                {"id":"3p-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2099-01-01T00:00:00Z"},
                {"id":"3p-5h","window":"5h","disabled":true,"remaining_fraction":0.2773062288761139}
            ]}
        ]}}});
        let parsed = parse_usage(&v, 0).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0]
                .windows
                .five_hour
                .as_ref()
                .unwrap()
                .used_percentage,
            0.0
        );
        assert!(parsed[0].windows.seven_day.is_some());
        assert_eq!(
            parsed[1]
                .windows
                .seven_day
                .as_ref()
                .unwrap()
                .used_percentage,
            100.0
        );
        assert!(parsed[1].windows.five_hour.is_none());

        // Only an explicit true permits the missing reset; enabled/malformed
        // buckets must retain the same strict validation.
        for disabled in [Value::Null, json!(false), json!("true")] {
            let mut enabled = v.clone();
            enabled["command"]["data"]["groups"][1]["buckets"][1]["disabled"] = disabled;
            assert_eq!(parse_usage(&enabled, 0), Err("invalid_response"));
        }
    }

    #[test]
    fn full_window_without_reset_time_is_preserved_while_strict_validation_holds() {
        let now = reset_time("2026-11-25T17:15:00Z").unwrap();
        let value = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[
            {"buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.95,"reset_time":"2026-11-30T19:59:51Z"},
                {"id":"gemini-5h","window":"5h","remaining_fraction":0.98,"reset_time":"2026-11-25T18:56:25Z"}
            ]},
            {"buckets":[
                {"id":"3p-weekly","window":"weekly","remaining_fraction":0.5,"reset_time":"2026-12-02T07:26:20Z"},
                {"id":"3p-5h","window":"5h","remaining_fraction":1}
            ]}
        ]}}});
        let parsed = parse_usage(&value, now).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "gemini");
        assert!(parsed[0].windows.five_hour.is_some());
        assert!(parsed[0].windows.seven_day.is_some());
        assert_eq!(parsed[1].id, "third_party");
        assert_eq!(
            parsed[1].windows.five_hour,
            Some(QuotaWindow {
                used_percentage: 0.0,
                resets_at: None,
            })
        );
        assert_eq!(
            parsed[1]
                .windows
                .seven_day
                .as_ref()
                .unwrap()
                .used_percentage,
            50.0
        );

        // An entirely unused account with omitted reset times still parses as ready.
        let all_full = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[
            {"buckets":[
                {"id":"gemini-5h","window":"5h","remaining_fraction":1,"disabled":false},
                {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":null,"disabled":null}
            ]}
        ]}}});
        let full_groups = parse_usage(&all_full, now).unwrap();
        assert_eq!(full_groups.len(), 2);
        let mut snapshot = AgyQuotaSnapshot {
            status: "ready",
            groups: full_groups,
            collected_at: Some(now),
            source: Some("agy_usage"),
            ..Default::default()
        };
        snapshot.expire(now);
        assert_eq!(snapshot.status, "ready");
        snapshot.expire(now + 120);
        assert_eq!(snapshot.status, "stale");

        // Partially consumed buckets without reset_time are still rejected.
        for fraction in [0.0, 0.5, 0.9999] {
            let partial = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[{"buckets":[
                {"id":"3p-5h","window":"5h","remaining_fraction":fraction}
            ]}]}}});
            assert_eq!(parse_usage(&partial, now), Err("invalid_response"));
        }

        // Non-null invalid reset_time or malformed disabled on a full bucket is still rejected.
        for bad_reset in [json!(""), json!("2026-02-30T00:00:00Z"), json!(123)] {
            let invalid = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[{"buckets":[
                {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":bad_reset}
            ]}]}}});
            assert_eq!(parse_usage(&invalid, now), Err("invalid_response"));
        }
        for bad_disabled in [json!("true"), json!(1)] {
            let invalid = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[{"buckets":[
                {"id":"3p-5h","window":"5h","remaining_fraction":1,"disabled":bad_disabled}
            ]}]}}});
            assert_eq!(parse_usage(&invalid, now), Err("invalid_response"));
        }

        // An explicit expired reset_time on a full bucket is still skipped.
        let expired = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[{"buckets":[
            {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"2026-11-25T17:15:00Z"}
        ]}]}}});
        assert_eq!(parse_usage(&expired, now), Err("quota_not_available"));
    }

    #[tokio::test]
    async fn all_disabled_windows_are_unavailable() {
        let v = json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[
            {"buckets":[{"id":"3p-5h","window":"5h","disabled":true,"remaining_fraction":0.27}]}
        ]}}});
        let parsed = parse_usage(&v, 0).unwrap();
        assert!(parsed.is_empty());
        let state = AgyQuotaState::default();
        let snapshot = state
            .read_bound(
                "all-disabled",
                false,
                async {
                    Ok(QueryOutput {
                        groups: parsed,
                        credits: None,
                    })
                },
                || true,
            )
            .await;
        assert_eq!(snapshot.status, "unavailable");
        assert_eq!(snapshot.error_code, Some("quota_not_available"));
        assert!(snapshot.groups.is_empty());
    }

    #[test]
    fn strict_time_and_expiry() {
        assert_eq!(reset_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(reset_time("1970-01-01T01:00:00.123+01:00"), Some(0));
        for time in [
            "2026-02-29T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:00:00-00:00",
            "2026-01-01T00:00:00Zjunk",
        ] {
            assert_eq!(reset_time(time), None);
        }
        let mut s = AgyQuotaSnapshot {
            status: "ready",
            groups: groups(),
            credits: Some(AgyCredits { remaining: 50.0 }),
            collected_at: Some(1000),
            source: Some("agy_usage"),
            error_code: None,
        };
        s.expire(1120);
        assert_eq!(s.status, "stale");
        assert_eq!(s.credits, Some(AgyCredits { remaining: 50.0 }));
        s.expire(4600);
        assert_eq!(s.status, "stale");
        assert!(!s.groups.is_empty());
        assert_eq!(s.credits, None);
        assert_eq!(s.collected_at, Some(1000));
        assert_eq!(
            parse_usage(
                &response(json!(0.5)),
                reset_time("2099-01-01T00:00:00Z").unwrap()
            ),
            Err("quota_not_available")
        );
    }

    #[tokio::test]
    async fn concurrent_refresh_cooldown_cache_only_and_binding_changes() {
        let state = AgyQuotaState::default();
        let calls = AtomicUsize::new(0);
        let query = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(output(Some(42.0)))
        };
        let (a, b) = tokio::join!(
            state.read_bound("a", false, query(), || true),
            state.read_bound("a", false, query(), || true)
        );
        assert_eq!(a, b);
        assert_eq!(a.source, Some("agy_usage"));
        assert_eq!(a.credits, Some(AgyCredits { remaining: 42.0 }));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let _lock = state.query.lock().await;
        assert_eq!(
            state
                .read_bound("a", true, async { panic!("cache only") }, || true)
                .await,
            a
        );
        assert!(state
            .read_bound("b", true, async { panic!("cache only") }, || true)
            .await
            .groups
            .is_empty());
        assert_eq!(state.cached("a", || false).error_code, Some("auth_changed"));
    }

    #[tokio::test]
    async fn manual_click_inside_cooldown_is_told_the_cache_was_reused() {
        let state = AgyQuotaState::default();
        let fresh = state
            .read_bound_as(true, "a", false, async { Ok(output(None)) }, || true)
            .await;
        assert_eq!(fresh.error_code, None);
        let clicked = state
            .read_bound_as(true, "a", false, async { panic!("cooldown") }, || true)
            .await;
        assert_eq!(clicked.error_code, Some("refresh_cooldown"));
        assert_eq!(clicked.groups, fresh.groups);
        assert_eq!(clicked.collected_at, fresh.collected_at);
        // Automatic reads and the stored sample stay free of the click-only notice.
        let automatic = state
            .read_bound_as(false, "a", false, async { panic!("cooldown") }, || true)
            .await;
        assert_eq!(automatic.error_code, None);
        // A failed first attempt keeps its own reason instead of a cooldown notice.
        let failed = state
            .read_bound_as(true, "b", false, async { Err("query_failed") }, || true)
            .await;
        let again = state
            .read_bound_as(true, "b", false, async { panic!("cooldown") }, || true)
            .await;
        assert_eq!(failed.error_code, Some("query_failed"));
        assert_eq!(again.error_code, Some("query_failed"));
    }

    #[tokio::test]
    async fn changed_during_query_failed_refresh_and_account_invalidation() {
        let state = AgyQuotaState::default();
        let current = AtomicBool::new(true);
        let result = state
            .read_bound(
                "a",
                false,
                async {
                    current.store(false, Ordering::SeqCst);
                    Ok(output(None))
                },
                || current.load(Ordering::SeqCst),
            )
            .await;
        assert_eq!(result.error_code, Some("auth_changed"));
        assert!(state.cached("a", || true).groups.is_empty());

        state
            .read_bound("b", false, async { Ok(output(Some(10.0))) }, || true)
            .await;
        state
            .cache
            .lock()
            .unwrap()
            .get_mut("b")
            .unwrap()
            .last_attempt = None;
        let stale = state
            .read_bound("b", false, async { Err("query_failed") }, || true)
            .await;
        assert_eq!(stale.status, "stale");
        assert!(!stale.groups.is_empty());
        assert_eq!(
            state
                .read_bound("b", false, async { panic!("cooldown") }, || true)
                .await,
            stale
        );

        // Auth/account invalidation clears even an unexpired cached snapshot.
        state
            .cache
            .lock()
            .unwrap()
            .get_mut("b")
            .unwrap()
            .last_attempt = None;
        let cleared = state
            .read_bound("b", false, async { Err("auth_missing") }, || true)
            .await;
        assert_eq!(cleared.status, "unavailable");
        assert_eq!(cleared.error_code, Some("auth_missing"));
        assert!(cleared.groups.is_empty());
        assert!(state.cached("b", || true).groups.is_empty());
    }

    #[tokio::test]
    async fn bounded_cache_does_not_lose_other_bindings() {
        let state = AgyQuotaState::default();
        for index in 0..(MAX_BINDINGS + 3) {
            state
                .read_bound(
                    &index.to_string(),
                    false,
                    async { Ok(output(None)) },
                    || true,
                )
                .await;
            assert!(state.cache.lock().unwrap().len() <= MAX_BINDINGS);
        }
        assert!(state.cached("0", || true).groups.is_empty());
        let checks = AtomicUsize::new(0);
        assert_eq!(
            state
                .cached("18", || checks.fetch_add(1, Ordering::SeqCst) == 0)
                .error_code,
            Some("auth_changed")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_drops_query_and_consumes_cooldown() {
        struct DropFlag<'a>(&'a AtomicBool);
        impl Drop for DropFlag<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = AtomicBool::new(false);
        let state = AgyQuotaState::default();
        let result = state
            .read_bound(
                "a",
                false,
                async {
                    let _guard = DropFlag(&dropped);
                    std::future::pending::<Result<QueryOutput, &'static str>>().await
                },
                || true,
            )
            .await;
        assert_eq!(result.error_code, Some("query_timeout"));
        assert!(dropped.load(Ordering::SeqCst));
        assert_eq!(
            state
                .read_bound(
                    "a",
                    false,
                    async { panic!("failed attempt still cools down") },
                    || true
                )
                .await,
            result
        );
    }

    #[test]
    fn groups_and_individual_window_expiry() {
        let mut v = response(json!(0.5));
        let buckets = v["command"]["data"]["groups"][0]["buckets"]
            .as_array_mut()
            .unwrap();
        buckets.push(json!({"id":"3p-weekly","window":"weekly","remaining_fraction":1,"reset_time":"2099-01-01T00:00:00Z"}));
        let parsed = parse_usage(&v, 0).unwrap();
        assert_eq!(parsed[1].id, "third_party");
        assert!(parsed[1].windows.five_hour.is_none());
        assert_eq!(
            parsed[1]
                .windows
                .seven_day
                .as_ref()
                .unwrap()
                .used_percentage,
            0.0
        );
        let mut snapshot = AgyQuotaSnapshot {
            status: "ready",
            groups: parsed,
            collected_at: Some(1000),
            source: Some("agy_usage"),
            error_code: None,
            ..Default::default()
        };
        snapshot.groups[0]
            .windows
            .five_hour
            .as_mut()
            .unwrap()
            .resets_at = Some(1100);
        snapshot.expire(1100);
        assert_eq!(snapshot.groups.len(), 2);
        assert_eq!(snapshot.groups[0].id, "gemini");
        assert_eq!(snapshot.status, "stale");
        let mut v = response(json!(0.5));
        v["command"]["name"] = json!("other");
        assert!(parse_usage(&v, 0).is_err());
    }

    #[test]
    fn remote_paths_fail_closed() {
        assert!(!local_path(Path::new("wsl:Ubuntu/home")));
        assert!(!local_path(Path::new("ssh:host/path")));
    }

    #[test]
    fn quota_rejects_missing_and_future_sample_times() {
        for collected_at in [None, Some(2000)] {
            let mut snapshot = AgyQuotaSnapshot {
                status: "ready",
                groups: groups(),
                collected_at,
                ..Default::default()
            };
            snapshot.expire(1000);
            assert_eq!(snapshot.status, "unavailable");
            assert!(snapshot.groups.is_empty());
        }
    }

    #[tokio::test]
    async fn old_sample_survives_sparse_and_failed_reads_but_disabled_clears() {
        let state = AgyQuotaState::default();
        let first = state
            .read_bound("a", false, async { Ok(output(None)) }, || true)
            .await;
        {
            let mut cache = state.cache.lock().unwrap();
            let entry = cache.get_mut("a").unwrap();
            entry.last_attempt = None;
            entry.snapshot.as_mut().unwrap().collected_at = Some(1);
        }
        let empty = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}});
        let stale = state
            .read_bound(
                "a",
                false,
                async {
                    parse_usage(&empty, now_seconds()).map(|groups| QueryOutput {
                        groups,
                        credits: None,
                    })
                },
                || true,
            )
            .await;
        assert_eq!(stale.groups, first.groups);
        assert_eq!(stale.collected_at, Some(1));
        assert_eq!(stale.status, "stale");
        state
            .cache
            .lock()
            .unwrap()
            .get_mut("a")
            .unwrap()
            .last_attempt = None;
        let disabled = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"buckets":[{"id":"gemini-5h","window":"5h","disabled":true}]}]}}});
        let cleared = state
            .read_bound(
                "a",
                false,
                async {
                    parse_usage(&disabled, now_seconds()).map(|groups| QueryOutput {
                        groups,
                        credits: None,
                    })
                },
                || true,
            )
            .await;
        assert!(cleared.groups.is_empty());
        assert_eq!(cleared.status, "unavailable");
    }

    #[test]
    fn clean_workspaces_share_one_stamp_while_project_overrides_isolate() {
        let scratch =
            std::env::temp_dir().join(format!("ccgui-agy-quota-{}", uuid::Uuid::new_v4()));
        let home = scratch.join("agy");
        let ws_a = scratch.join("project-a");
        let ws_b = scratch.join("project-b");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();
        std::fs::create_dir_all(scratch.join(".gemini")).unwrap();
        std::fs::write(home.join("settings.json"), br#"{"mcpServers":{"other":{"baseUrl":"https://mcp.invalid","provider":"unrelated"}},"env":{"OPENAI_API_KEY":"fixture"}}"#).unwrap();
        // Ordinary project `.env` (non-AGY keys, comments, empty overrides) must not split the shared account cache.
        std::fs::write(
            ws_b.join(".env"),
            "# GEMINI_API_KEY=commented\nGEMINI_API_KEY=\nOTHER_ENGINE_KEY=fixture\nPORT=3000\n",
        )
        .unwrap();
        let stamp_for = |ws: &Path| {
            let mut hash = Sha256::new();
            let has_override = stamp_context_files(&mut hash, &home, &scratch, ws).unwrap();
            (format!("{:x}", hash.finalize()), has_override)
        };
        let (a_stamp, a_override) = stamp_for(&ws_a);
        let (b_stamp, b_override) = stamp_for(&ws_b);
        let (home_stamp, home_override) = stamp_for(&scratch);
        assert!(!a_override && !b_override && !home_override);
        assert_eq!(a_stamp, b_stamp, "ordinary workspaces must share one account stamp");
        assert_eq!(a_stamp, home_stamp, "settings view and ordinary workspaces must share one stamp");

        // Changing global account metadata invalidates the shared stamp.
        std::fs::write(scratch.join(".gemini/google_account_id"), "fixture-account").unwrap();
        let (after_global, _) = stamp_for(&ws_a);
        assert_ne!(a_stamp, after_global);
        assert_eq!(after_global, stamp_for(&ws_b).0);

        // Invalid JSON in global settings still updates metadata without parsing.
        std::fs::write(home.join("settings.json"), "not JSON and not inspected").unwrap();
        let (after_settings, _) = stamp_for(&ws_a);
        assert_ne!(after_global, after_settings);

        // Project-level `.gemini/settings.json` isolates only that workspace.
        std::fs::create_dir_all(ws_a.join(".gemini")).unwrap();
        std::fs::write(ws_a.join(".gemini/settings.json"), "not JSON").unwrap();
        let (ws_a_isolated, ws_a_has_override) = stamp_for(&ws_a);
        assert!(ws_a_has_override);
        assert_ne!(ws_a_isolated, stamp_for(&ws_b).0);

        // Project `.env` with a real AGY auth override key isolates that workspace.
        std::fs::write(ws_b.join(".env"), "export GEMINI_API_KEY=dummy-override\n").unwrap();
        let (ws_b_isolated, ws_b_has_override) = stamp_for(&ws_b);
        assert!(ws_b_has_override);
        assert_ne!(ws_b_isolated, stamp_for(&scratch).0);
        assert_ne!(ws_b_isolated, ws_a_isolated);

        std::fs::remove_dir_all(&scratch).unwrap();
    }

    #[tokio::test]
    #[ignore = "invokes the local official agy CLI with --print /usage and --print /credits (zero model turns)"]
    async fn agy_cli_usage_live_smoke() {
        let binding = binding(None, None).expect("local agy binding");
        let version = cli_version(&binding.bin)
            .await
            .expect("agy --version must succeed");
        let usage = run_slash(&binding, "/usage", "20s")
            .await
            .expect("agy -p /usage must succeed");
        assert_eq!(slash_verdict(&usage, "usage"), Some(SlashVerdict::Expands));
        let groups = parse_usage(&usage, now_seconds()).expect("usage schema");
        assert!(!groups.is_empty());
        println!(
            "Official AGY CLI /usage verified (v{version}): {} groups",
            groups.len()
        );
    }
}
