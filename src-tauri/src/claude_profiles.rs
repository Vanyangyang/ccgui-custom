use crate::config::{self, ConfigStore, ProviderSection};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) mod onboarding;

pub(crate) const PREFIX: &str = "__claude_profile__";
pub(crate) const AUTOMATED_ACCOUNT_UNAVAILABLE: &str =
    "CLAUDE_ACCOUNT_UNAVAILABLE: the Claude account configured in Collaboration settings was removed or is unavailable; select another account in Settings -> Collaboration";
const ROUTE_KEYS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClaudeProfile {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) directory: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClaudeAccountDraft {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) directory: PathBuf,
    attempt: String,
}

impl ClaudeAccountDraft {
    pub(crate) fn new(profile: ClaudeProfile, attempt: String) -> Self {
        Self {
            id: profile.id,
            name: profile.name,
            directory: profile.directory,
            attempt,
        }
    }

    fn into_profile(self) -> ClaudeProfile {
        ClaudeProfile {
            id: self.id,
            name: self.name,
            directory: self.directory,
        }
    }
}

fn discard_account_draft(section: &mut ProviderSection, id: &str) -> Result<(), String> {
    if section
        .claude_profiles
        .iter()
        .any(|profile| profile.id == id)
    {
        return Err("claude_profile_route_changed".into());
    }
    section.claude_account_drafts.retain(|draft| draft.id != id);
    Ok(())
}

pub(crate) fn is_profile_id(id: &str) -> bool {
    id.starts_with(PREFIX)
}

pub(crate) fn profile_root() -> PathBuf {
    crate::paths::app_home().join("claude-profiles")
}

fn checked_directory(profile: &ClaudeProfile) -> Result<PathBuf, String> {
    profile
        .id
        .strip_prefix(PREFIX)
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .ok_or("claude_profile_missing")?;
    onboarding::canonical_profile_directory(&profile.directory)
        .filter(|directory| {
            onboarding::same_directory(directory, &profile.directory)
                && !onboarding::reserved_directory(directory)
        })
        .ok_or_else(|| "claude_profile_missing".into())
}

fn from_section(section: &ProviderSection, id: &str) -> Result<Option<ClaudeProfile>, String> {
    if !is_profile_id(id) {
        return Ok(None);
    }
    let profile = section
        .claude_profiles
        .iter()
        .find(|profile| profile.id == id)
        .ok_or("claude_profile_missing")?;
    checked_directory(profile)?;
    Ok(Some(profile.clone()))
}

pub(crate) fn find(id: &str) -> Result<Option<ClaudeProfile>, String> {
    if !is_profile_id(id) {
        return Ok(None);
    }
    from_section(&config::read_config()?.claude, id)
}

pub(crate) fn effective_profile(provider: Option<&str>) -> Result<Option<ClaudeProfile>, String> {
    match provider.filter(|id| !id.trim().is_empty()) {
        Some(id) => find(id.trim()),
        None => explicit_provider(None).map(|_| None),
    }
}

fn configured_automated_provider_in_section(
    section: &ProviderSection,
    configured: Option<&str>,
    engine: &str,
) -> Result<Option<String>, String> {
    if engine != "claude" {
        return Ok(None);
    }
    let Some(raw) = configured.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if raw == config::LOCAL_PROVIDER_ID {
        return Ok(Some(config::LOCAL_PROVIDER_ID.to_string()));
    }
    if is_profile_id(raw) {
        from_section(section, raw)
            .ok()
            .flatten()
            .ok_or_else(|| AUTOMATED_ACCOUNT_UNAVAILABLE.to_string())?;
        return Ok(Some(raw.to_string()));
    }
    Err(AUTOMATED_ACCOUNT_UNAVAILABLE.into())
}

/// Resolve the optional explicit Claude account configured for automated
/// launches (`task_spawn` and `session_create`). Fails closed when a pinned
/// managed profile was removed or its directory is invalid; never silently
/// falls back to another account.
pub(crate) fn configured_automated_provider(
    settings: &crate::settings::AppSettings,
    engine: &str,
) -> Result<Option<String>, String> {
    if engine != "claude" {
        return Ok(None);
    }
    let Some(raw) = settings
        .leader_claude_account
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let section = config::read_config()
        .map_err(|_| AUTOMATED_ACCOUNT_UNAVAILABLE.to_string())?
        .claude;
    configured_automated_provider_in_section(&section, Some(raw), engine)
}

pub(crate) fn explicit_provider(provider: Option<String>) -> Result<String, String> {
    if let Some(id) = provider.filter(|id| !id.trim().is_empty()) {
        return Ok(id.trim().to_string());
    }
    let section = config::read_config()?.claude;
    let selected = section
        .current
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    if let Some(id) = selected {
        if is_profile_id(id) {
            return Err("claude_profile_session_bound".into());
        }
        if matches!(
            id,
            config::LOCAL_PROVIDER_ID
                | config::LEGACY_LOCAL_CONFIG_TOML_ID
                | config::DISABLED_PROVIDER_ID
        ) || config::find_provider(&section, id)?.is_some()
        {
            return Ok(id.to_string());
        }
    }
    Ok(config::LOCAL_PROVIDER_ID.to_string())
}

pub(crate) fn session_route(
    db: &crate::db::Db,
    session: Option<&str>,
    requested: Option<String>,
) -> Result<Option<String>, String> {
    let explicit = requested.as_deref().is_some_and(|id| !id.trim().is_empty());
    let selected = explicit_provider(requested)?;
    let Some(session) = session else {
        return Ok(Some(selected));
    };
    let bound = db.session_provider("claude", session)?;
    if let Some(id) = bound.as_deref().filter(|id| is_profile_id(id)) {
        if explicit && selected != id {
            return Err("claude_profile_session_bound".into());
        }
        return Ok(bound);
    }
    if is_profile_id(&selected) {
        if explicit {
            return Err("claude_profile_session_bound".into());
        }
        return Ok(Some(
            bound.unwrap_or_else(|| config::LOCAL_PROVIDER_ID.to_string()),
        ));
    }
    Ok(Some(selected))
}

pub(crate) fn directories() -> Vec<ClaudeProfile> {
    config::read_config()
        .map(|config| {
            config
                .claude
                .claude_profiles
                .into_iter()
                .filter(|profile| checked_directory(profile).is_ok())
                .collect()
        })
        .unwrap_or_default()
}

fn protection_required() -> Result<(), String> {
    if !cfg!(windows) || crate::paths::is_dev_profile() || !crate::proxy::strict_launch_proxy() {
        return Err("claude_profile_protection_required".into());
    }
    Ok(())
}

fn protection_template() -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or("claude_profile_settings_unverified")?;
    let path = home.join(".claude/settings.json");
    let bytes = std::fs::read(path).map_err(|_| "claude_profile_settings_unverified")?;
    let source: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "claude_profile_settings_unverified")?;
    profile_protection_settings(&source)
}

fn profile_protection_settings(
    source: &serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let mut settings = serde_json::Map::new();
    let hooks = source
        .get("hooks")
        .and_then(serde_json::Value::as_object)
        .ok_or("claude_profile_settings_unverified")?;
    let has_gate = hooks
        .get("UserPromptSubmit")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            entry
                .get("hooks")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
        })
        .any(|hook| {
            hook.get("command")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|command| {
                    let normalized = command.replace('\\', "/").to_ascii_lowercase();
                    normalized.contains("claude-supervisor/scripts/hook.mjs")
                        && normalized.contains("--prompt-gate")
                })
        });
    if !has_gate
        || source
            .get("disableAllHooks")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        return Err("claude_profile_settings_unverified".into());
    }
    // Keep the existing safety controls. CLI auth and the user's environment
    // are not part of this template. The prompt hook uses the app's approved
    // local proxy environment from the profile settings as well.
    for name in ["hooks", "permissions", "sandbox"] {
        if let Some(value) = source.get(name) {
            settings.insert(name.to_string(), value.clone());
        }
    }
    let env: serde_json::Map<_, _> = crate::proxy::approved_proxy_environment()
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.into()))
        .collect();
    settings.insert("env".into(), env.into());
    Ok(settings)
}

fn confirm_protection(path: &Path) -> Result<(), String> {
    let expected = protection_template()?;
    let input = std::fs::read(path).map_err(|_| "claude_profile_settings_unverified")?;
    let actual: serde_json::Value =
        serde_json::from_slice(&input).map_err(|_| "claude_profile_settings_unverified")?;
    let hooks_preserved = expected["hooks"].as_object().is_some_and(|required| {
        required.iter().all(|(event, handlers)| {
            let entries = actual
                .get("hooks")
                .and_then(|hooks| hooks.get(event))
                .and_then(serde_json::Value::as_array);
            handlers.as_array().is_some_and(|handlers| {
                entries
                    .is_some_and(|entries| handlers.iter().all(|handler| entries.contains(handler)))
            })
        })
    });
    let env_preserved = expected["env"].as_object().is_some_and(|required| {
        required
            .iter()
            .all(|(key, value)| actual.get("env").and_then(|env| env.get(key)) == Some(value))
    });
    if !hooks_preserved
        || !env_preserved
        || ["permissions", "sandbox"].into_iter().any(|name| {
            expected
                .get(name)
                .is_some_and(|value| actual.get(name) != Some(value))
        })
    {
        return Err("claude_profile_settings_unverified".into());
    }
    Ok(())
}

fn checked_settings(path: &Path) -> Result<(), String> {
    let input = match std::fs::read(path) {
        Ok(input) if input.len() <= 1024 * 1024 => input,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => return Err("claude_profile_settings_unverified".into()),
    };
    let settings: serde_json::Value =
        serde_json::from_slice(&input).map_err(|_| "claude_profile_settings_unverified")?;
    checked_settings_value(&settings)
}

fn checked_settings_value(settings: &serde_json::Value) -> Result<(), String> {
    if !settings.is_object()
        || settings
            .get("disableAllHooks")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        || settings
            .get("apiKeyHelper")
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.is_empty())
        || settings
            .get("forceLoginMethod")
            .and_then(|value| value.as_str())
            .is_some_and(|value| value != "claudeai")
    {
        return Err("claude_profile_settings_unverified".into());
    }
    if let Some(env) = settings.get("env") {
        let env = env
            .as_object()
            .ok_or("claude_profile_settings_unverified")?;
        for (key, value) in env {
            let Some(value) = value.as_str() else {
                return Err("claude_profile_settings_unverified".into());
            };
            if ROUTE_KEYS.iter().any(|name| key.eq_ignore_ascii_case(name)) && !value.is_empty() {
                return Err("claude_profile_settings_unverified".into());
            }
            let allowed = match key.to_ascii_uppercase().as_str() {
                "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" => {
                    value == crate::proxy::APPROVED_LAUNCH_PROXY
                }
                "NO_PROXY" => value
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .all(|item| matches!(item, "" | "localhost" | "127.0.0.1" | "::1" | "[::1]")),
                _ => true,
            };
            if !allowed {
                return Err("claude_profile_settings_unverified".into());
            }
        }
    }
    Ok(())
}

fn validate_local(profile: &ClaudeProfile, workspace: &Path) -> Result<(), String> {
    let root = checked_directory(profile)?;
    if !onboarding::has_login_file(&root) {
        return Err("claude_profile_login_required".into());
    }
    onboarding::validate_protected_settings(&root)?;
    validate_workspace_configuration(workspace)
}

fn validate_workspace_configuration(workspace: &Path) -> Result<(), String> {
    if !workspace.is_absolute() || !crate::claude_quota::local_workspace_auth_is_default(workspace)
    {
        return Err("claude_profile_local_required".into());
    }
    for parent in workspace.ancestors() {
        let settings = parent.join(".claude");
        checked_settings(&settings.join("settings.json"))?;
        checked_settings(&settings.join("settings.local.json"))?;
    }
    for key in ["ProgramFiles", "ProgramData"] {
        if let Some(path) = std::env::var_os(key) {
            let managed = PathBuf::from(path).join("ClaudeCode");
            checked_settings(&managed.join("managed-settings.json"))?;
            // Claude Code may merge additional managed files. Check, without
            // overriding, every readable descriptor in the managed directory.
            let directory = managed.join("managed-settings.d");
            match std::fs::read_dir(directory) {
                Ok(entries) => {
                    for entry in entries {
                        let path = entry
                            .map_err(|_| "claude_profile_settings_unverified")?
                            .path();
                        if path.extension().is_some_and(|ext| ext == "json") {
                            checked_settings(&path)?;
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("claude_profile_settings_unverified".into()),
            }
        }
    }
    Ok(())
}

pub(crate) fn configure(
    command: &mut tokio::process::Command,
    profile: &ClaudeProfile,
    workspace: &Path,
) -> Result<(), String> {
    protection_required()?;
    validate_local(profile, workspace)?;
    apply_command_environment(command, &profile.directory);
    Ok(())
}

fn apply_command_environment(command: &mut tokio::process::Command, directory: &Path) {
    for key in ROUTE_KEYS {
        command.env_remove(key);
    }
    command.env("CLAUDE_CONFIG_DIR", directory);
    command.envs(crate::proxy::approved_proxy_environment());
}

#[derive(Clone)]
pub(crate) struct RunningProfile {
    profile: ClaudeProfile,
    workspace: PathBuf,
    bin: PathBuf,
}

impl RunningProfile {
    pub(crate) async fn verify(&self) -> Result<(), String> {
        protection_required()?;
        let Some(current) = find(&self.profile.id)? else {
            return Err("claude_profile_route_changed".into());
        };
        if current.id != self.profile.id
            || !onboarding::same_directory(&current.directory, &self.profile.directory)
        {
            return Err("claude_profile_route_changed".into());
        }
        validate_local(&self.profile, &self.workspace)?;
        crate::launch_protection::verify_profile_firewall(&self.bin).await?;
        verify_approved_proxy_available().await
    }
}

pub(crate) async fn verify_send(
    profile: &ClaudeProfile,
    workspace: &Path,
    bin: &str,
) -> Result<RunningProfile, String> {
    protection_required()?;
    let route = RunningProfile {
        profile: profile.clone(),
        workspace: workspace.to_owned(),
        bin: PathBuf::from(bin),
    };
    route.verify().await?;
    verify_native_login(&route.bin, &profile.directory, workspace).await?;
    Ok(route)
}

fn official_login_status(directory: &Path, bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    value.get("loggedIn").and_then(serde_json::Value::as_bool) == Some(true)
        && value.get("authMethod").and_then(serde_json::Value::as_str) == Some("claude.ai")
        && value
            .get("configDirectory")
            .and_then(serde_json::Value::as_str)
            .and_then(|path| dunce::canonicalize(path).ok())
            .as_deref()
            == Some(directory)
}

async fn verify_native_login(bin: &Path, directory: &Path, workspace: &Path) -> Result<(), String> {
    if matches!(
        read_native_login_status(bin, directory, workspace).await,
        Ok(true)
    ) {
        Ok(())
    } else {
        Err("claude_profile_login_required".into())
    }
}

async fn read_native_login_status(
    bin: &Path,
    directory: &Path,
    workspace: &Path,
) -> Result<bool, String> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    const MAX_LOGIN_STATUS: usize = 16 * 1024;
    let mut command = tokio::process::Command::new(bin);
    command
        .args(["auth", "status"])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    apply_command_environment(&mut command, directory);
    let valid = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut child = command.spawn()?;
        let mut bytes = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            stdout
                .take(MAX_LOGIN_STATUS as u64 + 1)
                .read_to_end(&mut bytes)
                .await?;
        }
        if bytes.len() > MAX_LOGIN_STATUS {
            return Err(std::io::Error::other(
                "login status exceeded its size limit",
            ));
        }
        Ok(child.wait().await?.success() && official_login_status(directory, &bytes))
    })
    .await;
    valid
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| "claude_profile_login_check_failed".into())
}

static LIVE: std::sync::LazyLock<
    parking_lot::Mutex<std::collections::HashMap<String, RunningProfile>>,
> = std::sync::LazyLock::new(|| parking_lot::Mutex::new(std::collections::HashMap::new()));

pub(crate) struct LiveProfileGuard(String);

impl Drop for LiveProfileGuard {
    fn drop(&mut self) {
        LIVE.lock().remove(&self.0);
    }
}

pub(crate) fn register_live(run_id: &str, route: RunningProfile) -> LiveProfileGuard {
    LIVE.lock().insert(run_id.to_owned(), route);
    LiveProfileGuard(run_id.to_owned())
}

pub(crate) fn running_profile(run_id: &str) -> Option<RunningProfile> {
    LIVE.lock().get(run_id).cloned()
}

pub(crate) async fn wait_for_proxy_loss() {
    monitor_listener(approved_proxy_address(), std::time::Duration::from_secs(2)).await;
}

fn approved_proxy_address() -> std::net::SocketAddr {
    crate::proxy::APPROVED_LAUNCH_PROXY
        .trim_start_matches("http://")
        .parse::<std::net::SocketAddr>()
        .expect("approved proxy listener")
}

async fn proxy_listening(addr: std::net::SocketAddr, timeout: std::time::Duration) -> bool {
    tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr))
        .await
        .is_ok_and(|result| result.is_ok())
}

async fn verify_approved_proxy_available() -> Result<(), String> {
    if proxy_listening(approved_proxy_address(), std::time::Duration::from_secs(2)).await {
        Ok(())
    } else {
        Err("claude_profile_proxy_unavailable".into())
    }
}

async fn monitor_listener(addr: std::net::SocketAddr, interval: std::time::Duration) {
    loop {
        tokio::time::sleep(interval).await;
        if !proxy_listening(addr, interval).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn claude_profiles_stops_monitoring_on_proxy_disconnect() {
        use std::time::Duration;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let watchdog = tokio::spawn(monitor_listener(addr, Duration::from_millis(250)));
        let (connection, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(!watchdog.is_finished());
        drop(connection);
        drop(listener);
        tokio::time::timeout(Duration::from_secs(5), watchdog)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn claude_profiles_probe_only_checks_the_existing_proxy_listener() {
        use std::time::Duration;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let timeout = Duration::from_secs(3);
        assert!(proxy_listening(address, timeout).await);
        drop(listener);
        assert!(!proxy_listening(address, timeout).await);
    }

    #[test]
    fn claude_profiles_copies_the_approved_hooks_without_copying_authentication() {
        let source = serde_json::json!({
            "env": {"CLAUDE_CODE_OAUTH_TOKEN": "offline-placeholder"},
            "hooks": {
                "UserPromptSubmit": [{"hooks":[{"type":"command","command":"node C:/plugins/claude-supervisor/scripts/hook.mjs --prompt-gate"}]}],
                "PreToolUse": [{"hooks":[{"type":"command","command":"node safety-fixture.mjs"}]}]
            },
            "permissions": {"deny":["Bash(curl:*)"]}
        });
        let required = profile_protection_settings(&source).unwrap();
        assert_eq!(required["hooks"], source["hooks"]);
        assert_eq!(required["permissions"], source["permissions"]);
        assert_eq!(
            required["env"]["HTTPS_PROXY"],
            crate::proxy::APPROVED_LAUNCH_PROXY
        );
        assert!(required["env"].get("CLAUDE_CODE_OAUTH_TOKEN").is_none());
        assert!(profile_protection_settings(&serde_json::json!({"hooks":{}})).is_err());
    }

    #[test]
    fn claude_profiles_rejects_route_and_proxy_overrides() {
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        for settings in [
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://example.test"}}"#,
            r#"{"env":{"no_proxy":"*","HTTPS_PROXY":"http://127.0.0.1:7897"}}"#,
            r#"{"env":{"https_proxy":"http://127.0.0.1:9999"}}"#,
            r#"{"forceLoginMethod":"console"}"#,
        ] {
            std::fs::write(&path, settings).unwrap();
            assert!(checked_settings(&path).is_err());
        }
        std::fs::write(
            &path,
            r#"{"env":{"HTTP_PROXY":"http://127.0.0.1:7897","NO_PROXY":"localhost,::1"}}"#,
        )
        .unwrap();
        assert!(checked_settings(&path).is_ok());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn claude_profiles_changes_auth_directory_but_keeps_the_approved_proxy() {
        use std::ffi::OsStr;
        let capture = |directory: &Path| {
            let mut command = tokio::process::Command::new("unused-fixture");
            command.env("CLAUDE_CODE_OAUTH_TOKEN", "offline-placeholder");
            command.env("HTTPS_PROXY", "http://127.0.0.1:7");
            command.env("NO_PROXY", "*");
            apply_command_environment(&mut command, directory);
            command
                .as_std()
                .get_envs()
                .map(|(key, value)| (key.to_ascii_uppercase(), value.map(OsStr::to_os_string)))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let mut a = capture(Path::new("profile-a"));
        let mut b = capture(Path::new("profile-b"));
        assert_ne!(
            a.remove(OsStr::new("CLAUDE_CONFIG_DIR")),
            b.remove(OsStr::new("CLAUDE_CONFIG_DIR"))
        );
        assert_eq!(a, b);
        assert_eq!(a.get(OsStr::new("CLAUDE_CODE_OAUTH_TOKEN")), Some(&None));
        assert_eq!(
            a.get(OsStr::new("HTTPS_PROXY"))
                .and_then(|value| value.as_deref()),
            Some(OsStr::new(crate::proxy::APPROVED_LAUNCH_PROXY)),
        );
    }

    #[test]
    fn claude_profiles_keeps_the_session_route_bound_in_storage() {
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&directory).unwrap();
        let a = format!("{PREFIX}{}", uuid::Uuid::new_v4());
        let b = format!("{PREFIX}{}", uuid::Uuid::new_v4());
        let db = crate::db::Db::open_at(&directory.join("app.db")).unwrap();
        db.remember_session_provider("claude", "a-session", &a, 1)
            .unwrap();
        db.remember_session_provider("claude", "b-session", &b, 2)
            .unwrap();
        assert_eq!(
            session_route(&db, Some("a-session"), Some(a.clone())).unwrap(),
            Some(a.clone())
        );
        assert_eq!(
            session_route(&db, Some("b-session"), Some(b.clone())).unwrap(),
            Some(b.clone())
        );
        assert!(session_route(&db, Some("a-session"), Some(b.clone())).is_err());
        assert!(session_route(&db, Some("legacy-session"), Some(b.clone())).is_err());
        assert!(db
            .remember_session_provider("claude", "a-session", config::LOCAL_PROVIDER_ID, 3)
            .is_err());
        assert_eq!(db.session_provider("claude", "a-session").unwrap(), Some(a));
        drop(db);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn claude_profiles_accepts_only_official_login_in_the_selected_directory() {
        let directory = dunce::canonicalize(std::env::temp_dir()).unwrap();
        let status = |method: &str| {
            serde_json::to_vec(&serde_json::json!({
                "loggedIn": true, "authMethod": method, "configDirectory": directory,
            }))
            .unwrap()
        };
        assert!(official_login_status(&directory, &status("claude.ai")));
        assert!(!official_login_status(&directory, &status("oauth_token")));
        assert!(!official_login_status(&directory, &status("api_key")));
        assert!(!official_login_status(
            &directory.join("other"),
            &status("claude.ai")
        ));
        assert!(!official_login_status(
            &directory,
            br#"{"loggedIn":true,"authMethod":"claude.ai"}"#
        ));
    }

    #[test]
    fn claude_profiles_discard_cannot_unregister_an_already_verified_account() {
        let active = ClaudeProfile {
            id: "active".into(),
            name: "Active".into(),
            directory: PathBuf::from("C:/Claude/active"),
        };
        let draft = ClaudeProfile {
            id: "draft".into(),
            name: "Draft".into(),
            directory: PathBuf::from("C:/Claude/draft"),
        };
        let mut section = ProviderSection {
            claude_profiles: vec![active.clone()],
            claude_account_drafts: vec![ClaudeAccountDraft::new(draft, "attempt".into())],
            ..ProviderSection::default()
        };
        assert!(discard_account_draft(&mut section, &active.id).is_err());
        assert_eq!(section.claude_account_drafts.len(), 1);
        discard_account_draft(&mut section, "draft").unwrap();
        assert!(section.claude_account_drafts.is_empty());
        assert_eq!(section.claude_profiles, vec![active]);
        assert!(section.claude_archived_profiles.is_empty());
    }

    #[test]
    fn claude_profiles_rename_supports_local_and_managed_accounts_with_uniqueness() {
        let mut section = ProviderSection {
            claude_profiles: vec![
                ClaudeProfile {
                    id: format!("{PREFIX}{}", uuid::Uuid::new_v4()),
                    name: "Work".into(),
                    directory: PathBuf::from("C:/Claude/work"),
                },
                ClaudeProfile {
                    id: format!("{PREFIX}{}", uuid::Uuid::new_v4()),
                    name: "Backup".into(),
                    directory: PathBuf::from("C:/Claude/backup"),
                },
            ],
            ..ProviderSection::default()
        };
        let work_id = section.claude_profiles[0].id.clone();
        // Local account accepts custom name, rejects conflicts/control chars, and resets on blank.
        rename_account(&mut section, config::LOCAL_PROVIDER_ID, "  Main Personal  ").unwrap();
        assert_eq!(
            section.claude_local_account_name.as_deref(),
            Some("Main Personal")
        );
        assert_eq!(
            rename_account(&mut section, config::LOCAL_PROVIDER_ID, "work").unwrap_err(),
            "claude_profile_name_in_use_or_limit"
        );
        assert_eq!(
            rename_account(&mut section, config::LOCAL_PROVIDER_ID, "bad\nname").unwrap_err(),
            "claude_profile_invalid_name"
        );
        // Managed account rejects empty name, conflicts with local/other managed, and allows self-case change.
        assert_eq!(
            rename_account(&mut section, &work_id, "   ").unwrap_err(),
            "claude_profile_invalid_name"
        );
        assert_eq!(
            rename_account(&mut section, &work_id, "main personal").unwrap_err(),
            "claude_profile_name_in_use_or_limit"
        );
        assert_eq!(
            rename_account(&mut section, &work_id, "BACKUP").unwrap_err(),
            "claude_profile_name_in_use_or_limit"
        );
        rename_account(&mut section, &work_id, "WORK").unwrap();
        assert_eq!(section.claude_profiles[0].name, "WORK");
        rename_account(&mut section, &work_id, "Studio").unwrap();
        assert_eq!(section.claude_profiles[0].name, "Studio");
        // Missing profile rejected.
        assert_eq!(
            rename_account(&mut section, "__claude_profile__missing", "Other").unwrap_err(),
            "claude_profile_missing"
        );
        // Blank clears local account custom name back to default.
        rename_account(&mut section, config::LOCAL_PROVIDER_ID, "   ").unwrap();
        assert_eq!(section.claude_local_account_name, None);
    }

    #[test]
    fn claude_profiles_automated_provider_resolves_pinned_account_and_fails_closed_when_removed() {
        let dir = dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("claude-auto-provider-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let id = format!("{PREFIX}{}", uuid::Uuid::new_v4());
        let missing_id = format!("{PREFIX}{}", uuid::Uuid::new_v4());
        let section = ProviderSection {
            claude_profiles: vec![ClaudeProfile {
                id: id.clone(),
                name: "Collab Account".into(),
                directory: dir.clone(),
            }],
            ..ProviderSection::default()
        };
        assert_eq!(
            configured_automated_provider_in_section(&section, None, "claude").unwrap(),
            None
        );
        assert_eq!(
            configured_automated_provider_in_section(
                &section,
                Some(config::LOCAL_PROVIDER_ID),
                "claude"
            )
            .unwrap(),
            Some(config::LOCAL_PROVIDER_ID.to_string())
        );
        assert_eq!(
            configured_automated_provider_in_section(&section, Some(&id), "claude").unwrap(),
            Some(id.clone())
        );
        // Non-Claude engines ignore the Claude collaboration account setting.
        assert_eq!(
            configured_automated_provider_in_section(&section, Some(&missing_id), "codex").unwrap(),
            None
        );
        // Removed or unknown managed profile fails closed instead of falling back.
        let err = configured_automated_provider_in_section(&section, Some(&missing_id), "claude")
            .unwrap_err();
        assert!(err.starts_with("CLAUDE_ACCOUNT_UNAVAILABLE:"));
        std::fs::remove_dir(dir).unwrap();
    }
}

#[tauri::command]
pub(crate) fn claude_profile_discard_draft(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    id: String,
) -> Result<(), String> {
    config::mutate_claude_accounts(&store, |section| discard_account_draft(section, &id))?;
    config::announce_config(state.emitters.as_ref(), "claude");
    Ok(())
}

fn valid_account_label(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
}

fn rename_account(section: &mut ProviderSection, id: &str, name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if id == config::LOCAL_PROVIDER_ID {
        if trimmed.is_empty() {
            section.claude_local_account_name = None;
            return Ok(());
        }
        if !valid_account_label(trimmed) {
            return Err("claude_profile_invalid_name".into());
        }
        if section
            .claude_profiles
            .iter()
            .any(|profile| profile.name.eq_ignore_ascii_case(trimmed))
        {
            return Err("claude_profile_name_in_use_or_limit".into());
        }
        section.claude_local_account_name = Some(trimmed.to_string());
        return Ok(());
    }
    if !valid_account_label(trimmed) {
        return Err("claude_profile_invalid_name".into());
    }
    if section
        .claude_local_account_name
        .as_deref()
        .is_some_and(|local| local.eq_ignore_ascii_case(trimmed))
        || section
            .claude_profiles
            .iter()
            .any(|profile| profile.id != id && profile.name.eq_ignore_ascii_case(trimmed))
    {
        return Err("claude_profile_name_in_use_or_limit".into());
    }
    let profile = section
        .claude_profiles
        .iter_mut()
        .find(|profile| profile.id == id)
        .ok_or("claude_profile_missing")?;
    profile.name = trimmed.to_string();
    Ok(())
}

#[tauri::command]
pub(crate) fn claude_profile_rename(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    id: String,
    name: String,
) -> Result<(), String> {
    config::mutate_claude_accounts(&store, |section| rename_account(section, id.trim(), &name))?;
    config::announce_config(state.emitters.as_ref(), "claude");
    Ok(())
}

#[tauri::command]
pub(crate) fn claude_profile_forget(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    id: String,
) -> Result<(), String> {
    config::mutate_claude_accounts(&store, |section| {
        if let Some(index) = section
            .claude_profiles
            .iter()
            .position(|profile| profile.id == id)
        {
            let archived = section.claude_profiles.remove(index);
            section.claude_archived_profiles.push(archived);
        }
        // Keep the removed ID as a tombstone in any existing selection.
        // A subsequent send must fail, never fall through to another login.
        Ok(())
    })?;
    config::announce_config(state.emitters.as_ref(), "claude");
    Ok(())
}
