//! Restricted AGY side calls. No ordinary chat launch or history indexing.
//! The CLI retains its internal finish/task bookkeeping and auxiliary title call.
use super::{SideCallError, SideCallOutput, StructuredCall};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::{Path, PathBuf}, time::Duration};
use tokio::process::Command;
use tokio::time::Instant;

const AGENT: &str = "ccgui-notice";
// Full Handoff maps contain at most 64,000 Unicode scalars plus bounded metadata.
const MAX_HANDOFF_INPUT_BYTES: usize = 512 * 1024;
mod staging;
pub(crate) use staging::cleanup_orphans;
pub(super) use staging::{before_spawn, spawned};
const AGENT_HEADER: &str = "---\nname: ccgui-notice\ndescription: Restricted structured observer\nmainAgent: true\nsubagent: false\nmodel: inherit\ntools: [finish]\nexcludeDefaultComponents: true\ninheritCustomizations: false\ninheritMcp: false\ncommandExecutionPolicy: \"off\"\n---\n";

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    model_provider: Option<String>,
}

struct Context {
    bin: String,
    env: HashMap<String, String>,
    settings: NativeSettings,
}

const VERSION_CACHE_LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
struct BinFingerprint {
    path: String,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn bin_fingerprint(bin: &str) -> Option<BinFingerprint> {
    let path = crate::engine::resolve::resolve_launchable_cli_binary(bin);
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(BinFingerprint {
        path,
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

pub(crate) fn configuration_fingerprint() -> Option<[u8;32]> {
    let context = context(None).ok()?;
    fingerprint(&context)
}

fn fingerprint(context: &Context) -> Option<[u8; 32]> {
    let fp = bin_fingerprint(&context.bin)?;
    let environment = context.env.iter().collect::<std::collections::BTreeMap<_,_>>();
    let bytes = serde_json::to_vec(&(&fp.path,fp.len,fp.modified,&context.settings,environment)).ok()?;
    Some(Sha256::digest(bytes).into())
}

/// Pins the native subscription route for a bounded, isolated memory call.
pub(crate) struct NativeMemoryCall {
    context: Context,
    fingerprint: [u8; 32],
}

impl NativeMemoryCall {
    pub(crate) fn open() -> Result<Self, SideCallError> {
        crate::config::ensure_engine_enabled("agy").map_err(|_| SideCallError::Unavailable)?;
        let mut context = context(Some(crate::config::LOCAL_PROVIDER_ID))?;
        context.settings.model_provider = Some("antigravity".into());
        let fingerprint = fingerprint(&context).ok_or(SideCallError::Unavailable)?;
        Ok(Self { context, fingerprint })
    }

    pub(crate) fn fingerprint(&self) -> String {
        format!("{:x}", sha2::digest::Output::<Sha256>::from(self.fingerprint))
    }

    pub(crate) async fn run(self, call: StructuredCall<'_>) -> Result<SideCallOutput, SideCallError> {
        if !valid_call(&call, 16 * 1024, 256) {
            return Err(SideCallError::InvalidRequest);
        }
        if fingerprint(&self.context) != Some(self.fingerprint) {
            return Err(SideCallError::Unavailable);
        }
        Box::pin(execute(self.context, call)).await
    }
}

/// Cancellation closes the process job before this guard drops, but Windows
/// may release SQLite/log handles slightly later. Retry only this owned root.
struct PrivateStaging {
    root: PathBuf,
    lease: Option<std::fs::File>,
}
impl Drop for PrivateStaging {
    fn drop(&mut self) {
        // Closing the lease also works on process death; startup can reclaim it.
        let lease = self.lease.take();
        if remove_staging(&self.root) { return; }
        let root = self.root.clone();
        let _ = std::thread::Builder::new().name("agy-observer-cleanup".into()).spawn(move || {
            let _lease = lease;
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                if remove_staging(&root) { return; }
            }
            eprintln!("[side-call] agy temporary cleanup incomplete");
        });
    }
}
fn remove_staging(path: &Path) -> bool {
    staging::remove_payload_then_markers(path)
}

fn read_native_settings(file: &Path) -> Result<NativeSettings, SideCallError> {
    let fail = || SideCallError::Unavailable;
    match std::fs::metadata(file) {
        Ok(metadata) if metadata.len() <= 256 * 1024 => {
            let bytes = std::fs::read(file).map_err(|_| fail())?;
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|_| fail())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(NativeSettings::default()),
        _ => Err(fail()),
    }
}

fn context(provider_id: Option<&str>) -> Result<Context, SideCallError> {
    let fail = |stage: &'static str| {
        super::diagnostics::record(stage);
        SideCallError::Unavailable
    };
    let config = crate::config::read_config().map_err(|_| fail("agy_config_read"))?;
    let section = config.section("agy").ok_or_else(|| fail("agy_section_missing"))?;
    let selected = provider_id.or(section.current.as_deref()).unwrap_or("").trim();
    if selected == crate::config::DISABLED_PROVIDER_ID { return Err(fail("agy_disabled")); }
    let native = matches!(selected, "" | crate::config::LOCAL_PROVIDER_ID | crate::config::LEGACY_LOCAL_CONFIG_TOML_ID);
    let (settings, env) = if native {
        let file = crate::engine::agy::agy_home().join("settings.json");
        let settings = read_native_settings(&file).map_err(|_| fail("agy_native_settings"))?;
        if settings.model_provider.as_deref().is_some_and(|provider| !matches!(provider, "gemini" | "antigravity")) {
            return Err(fail("agy_provider_unsupported"));
        }
        (settings, HashMap::new())
    } else {
        let (_, provider) = crate::config::find_provider(section, selected)
            .map_err(|_| fail("agy_channel"))?
            .ok_or_else(|| fail("agy_channel"))?;
        let env = crate::provider_files::channel_env("agy", provider)
            .map_err(|_| fail("agy_channel_env"))?;
        // Never fall back from an incomplete BYOK channel to the subscription.
        if env.get("GEMINI_API_KEY").is_none_or(|key| key.trim().is_empty())
            || env.get("GOOGLE_GEMINI_BASE_URL").is_none_or(|url| url.trim().is_empty()) {
            return Err(fail("agy_byok_incomplete"));
        }
        (NativeSettings { model_provider: Some("gemini".into()) }, env)
    };
    let settings_app = crate::settings::read_settings().map_err(|_| fail("agy_app_settings"))?;
    let bin = crate::engine::engine_bin(&settings_app, "agy");
    Ok(Context { bin, env, settings })
}

/// Child-local homes keep even live AGY indexes outside the host scanner's roots.
pub(super) fn isolate_homes(command: &mut Command, home: &Path) {
    for key in ["HOME", "USERPROFILE"] { command.env(key, home); }
    for (key, suffix) in [
        ("APPDATA", "AppData/Roaming"), ("LOCALAPPDATA", "AppData/Local"),
        ("XDG_CONFIG_HOME", ".config"), ("XDG_DATA_HOME", ".local/share"),
        ("XDG_CACHE_HOME", ".cache"), ("ANTIGRAVITY_GEMINI_DIR", ".gemini"),
        ("ANTIGRAVITY_HOME", ".gemini/antigravity-cli"),
        ("TMP", "tmp"), ("TEMP", "tmp"),
    ] { command.env(key, home.join(suffix)); }
    command.env("ANTIGRAVITY_CONFIG_REL_DIR", "config");
    command.env_remove("AGY_HOME");
    command.env_remove("ANTIGRAVITY_APP_DATA_DIR");
    crate::engine::agy::configure_background_command(command);
}

fn stage(root: &Path, call: &StructuredCall<'_>, settings: &NativeSettings) -> Result<(PathBuf, PathBuf), SideCallError> {
    let home = root.join("home");
    let cwd = root.join("workspace");
    for directory in [cwd.clone(), home.join("tmp"), home.join(".gemini/config/agents"), home.join(".gemini/antigravity-cli")] {
        std::fs::create_dir_all(directory).map_err(|_| SideCallError::Unavailable)?;
    }
    std::fs::write(home.join(".gemini/config/agents/ccgui-notice.md"), format!("{AGENT_HEADER}\n{}\n", call.system_prompt))
        .map_err(|_| SideCallError::Unavailable)?;
    std::fs::write(home.join(".gemini/antigravity-cli/settings.json"), serde_json::to_vec(settings).map_err(|_| SideCallError::Unavailable)?)
        .map_err(|_| SideCallError::Unavailable)?;
    Ok((home, cwd))
}

fn command(context: &Context, home: &Path) -> Command {
    let mut command = crate::engine::command_for_binary(&context.bin);
    command.envs(&context.env);
    if matches!(context.settings.model_provider.as_deref(), Some("gemini" | "antigravity")) {
        for key in ["AGY_ADC_AUTH", "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_GENAI_USE_VERTEXAI"] { command.env_remove(key); }
    }
    if context.settings.model_provider.as_deref() == Some("antigravity") {
        for key in ["GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_GEMINI_BASE_URL"] { command.env_remove(key); }
    }
    isolate_homes(&mut command, home);
    command
}

fn request_command(context: &Context, home: &Path, call: &StructuredCall<'_>) -> Command {
    let mut command = command(context, home);
    command.args(["--app_data_dir", "antigravity-cli", "--agent", AGENT,
        "--disable-slash-commands", "--input-format", "stream-json", "--output-format", "stream-json",
        "--json-schema"]).arg(call.json_schema.to_string());
    // The shared outer deadline kills the tree. No CLI partial-success timeout.
    command.args(["--print-timeout", "0"]);
    if !call.model.is_empty() { command.arg("--model").arg(call.model); }
    if let Some(effort) = crate::engine::agy::effort_flag(Some(call.effort), call.model) {
        command.arg("--effort").arg(effort);
    }
    command
}

fn version_result(stdout: &[u8]) -> Result<SideCallOutput, SideCallError> {
    let text = std::str::from_utf8(stdout).map_err(|_| SideCallError::Unavailable)?;
    let supported = text.split_whitespace().any(|word| {
        let version = word.trim_start_matches('v').split('.').map(str::parse::<u32>).collect::<Result<Vec<_>, _>>();
        version.is_ok_and(|v| v.len() == 3 && (v[0], v[1], v[2]) >= (1, 3, 4))
    });
    if !supported { return Err(SideCallError::Unavailable); }
    Ok(SideCallOutput { structured: json!({}), usage: None })
}

fn parse_result(stdout: &[u8]) -> Result<SideCallOutput, SideCallError> {
    let text = std::str::from_utf8(stdout).map_err(|_| {
        super::diagnostics::record("agy_result_utf8");
        SideCallError::BadOutput
    })?;
    let mut initialized = false;
    let mut result = None;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let event: Value = serde_json::from_str(line).map_err(|_| {
            super::diagnostics::record("agy_result_json");
            SideCallError::BadOutput
        })?;
        match event.get("event").and_then(Value::as_str) {
            Some("init") => {
                if initialized || event.pointer("/init/agent").and_then(Value::as_str) != Some(AGENT) {
                    super::diagnostics::record("agy_init_agent");
                    return Err(SideCallError::Unavailable);
                }
                initialized = true;
            }
            Some("result") if initialized && result.is_none() => {
                let payload = event.get("result").ok_or_else(|| {
                    super::diagnostics::record("agy_result_missing");
                    SideCallError::BadOutput
                })?;
                if payload.get("status").and_then(Value::as_str) != Some("SUCCESS")
                    || payload.get("error").is_some_and(|value| !value.is_null())
                {
                    super::diagnostics::record("agy_result_error");
                    return Err(SideCallError::Failed);
                }
                let structured = payload
                    .get("structured_output")
                    .filter(|value| value.is_object())
                    .cloned()
                    .ok_or_else(|| {
                        super::diagnostics::record("agy_structured_missing");
                        SideCallError::BadOutput
                    })?;
                if serde_json::to_vec(&structured).map_or(true, |b| b.len() > super::MAX_OUTPUT) {
                    super::diagnostics::record("final_text_limit");
                    return Err(SideCallError::BadOutput);
                }
                result = Some(SideCallOutput {
                    structured,
                    usage: payload.get("usage").cloned(),
                });
            }
            Some("step_update") if initialized && result.is_none() => {}
            _ => {
                super::diagnostics::record("agy_unexpected_event");
                return Err(SideCallError::BadOutput);
            }
        }
    }
    result.ok_or_else(|| {
        super::diagnostics::record("agy_result_incomplete");
        SideCallError::BadOutput
    })
}

fn valid_call(call: &StructuredCall<'_>, input_limit: usize, model_limit: usize) -> bool {
    call.input.len() <= input_limit && call.system_prompt.len() <= 16 * 1024
        && !call.model.is_empty() && call.model.len() <= model_limit && !call.model.starts_with('-')
        && !call.model.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn valid_effort(model: &str, effort: &str, allow_empty: bool) -> bool {
    if crate::engine::agy::model_has_no_effort(model) {
        matches!(effort, "" | "low" | "medium" | "high")
    } else if crate::engine::agy::model_encodes_effort(model) {
        (allow_empty && effort.is_empty())
            || model
                .rsplit('-')
                .next()
                .is_some_and(|level| level.eq_ignore_ascii_case(effort))
    } else {
        (allow_empty && effort.is_empty())
            || matches!(effort, "low" | "medium" | "high")
            || (allow_empty && effort == "xhigh")
    }
}

pub(crate) async fn structured(call: StructuredCall<'_>) -> Result<SideCallOutput, SideCallError> {
    if let Some(limit) = super::bounded_timeout(call.timeout) {
        super::diagnostics::deadline(limit);
    }
    super::diagnostics::active_phase("agy_validate");
    if !valid_call(&call, 16 * 1024, 256) {
        super::diagnostics::record("agy_invalid_request");
        eprintln!("[side-call] agy invalid_request: call bounds or model syntax rejected");
        return Err(SideCallError::InvalidRequest);
    }
    if !valid_effort(call.model, call.effort, false) {
        super::diagnostics::record("agy_invalid_effort");
        eprintln!("[side-call] agy invalid_request: effort rejected for model={}", call.model);
        return Err(SideCallError::InvalidRequest);
    }
    let context = context(call.provider_id)?;
    execute(context, call).await
}

pub(crate) async fn handoff(call: StructuredCall<'_>) -> Result<SideCallOutput, SideCallError> {
    if let Some(limit) = super::bounded_timeout(call.timeout) {
        super::diagnostics::deadline(limit);
    }
    super::diagnostics::active_phase("agy_validate");
    let official = crate::config::LOCAL_PROVIDER_ID;
    if !valid_call(&call, MAX_HANDOFF_INPUT_BYTES, 512)
        || call.provider_id.is_some_and(|provider| provider != official)
        || !valid_effort(call.model, call.effort, true)
    {
        super::diagnostics::record("agy_invalid_request");
        return Err(SideCallError::InvalidRequest);
    }
    crate::config::ensure_engine_enabled("agy").map_err(|_| {
        super::diagnostics::record("agy_disabled");
        SideCallError::Unavailable
    })?;
    execute(context(Some(official))?, call).await
}

async fn execute(context: Context, call: StructuredCall<'_>) -> Result<SideCallOutput, SideCallError> {
    staging::cleanup_orphans();
    let root = std::env::temp_dir().join(format!("ccgui-observer-agy-{}", uuid::Uuid::new_v4()));
    execute_in(context, call, &root).await
}

fn remember_verified_version(cache: &mut Vec<BinFingerprint>, fp: BinFingerprint) {
    cache.retain(|entry| entry != &fp);
    cache.push(fp);
    if cache.len() > VERSION_CACHE_LIMIT {
        cache.remove(0);
    }
}

async fn ensure_supported_version(
    context: &Context,
    home: &Path,
    cwd: &Path,
    timeout: Duration,
) -> Result<(), SideCallError> {
    static VERIFIED: std::sync::OnceLock<std::sync::Mutex<Vec<BinFingerprint>>> =
        std::sync::OnceLock::new();
    let before = bin_fingerprint(&context.bin);
    if let Some(fp) = &before {
        let cache = VERIFIED
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cache.contains(fp) {
            return Ok(());
        }
    }
    let mut version = command(context, home);
    version.arg("--version");
    super::run_with_parser_in_home(
        "agy",
        version,
        cwd,
        "",
        Duration::from_secs(5).min(timeout),
        version_result,
        Some(home),
    )
    .await?;
    if let (Some(before), Some(after)) = (before, bin_fingerprint(&context.bin)) {
        if before == after {
            let mut cache = VERIFIED
                .get_or_init(Default::default)
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            remember_verified_version(&mut cache, after);
        }
    }
    Ok(())
}

async fn execute_in(context: Context, call: StructuredCall<'_>, root: &Path) -> Result<SideCallOutput, SideCallError> {
    let deadline = super::bounded_timeout(call.timeout).map(|limit| Instant::now() + limit);
    super::diagnostics::active_phase("agy_staging");
    let _cleanup = staging::create(root).map_err(|e| {
        super::diagnostics::record("agy_staging");
        e
    })?;
    let (home, cwd) = stage(&root, &call, &context.settings).map_err(|e| {
        super::diagnostics::record("agy_staging");
        e
    })?;
    super::diagnostics::active_phase("agy_version_check");
    ensure_supported_version(&context, &home, &cwd, call.timeout).await.map_err(|e| {
        super::diagnostics::record("agy_version_check");
        e
    })?;
    let input = format!("{}\n", json!({"event":"user","message":{"content":call.input}}));
    let remaining = match deadline {
        Some(deadline) => deadline.checked_duration_since(Instant::now()).ok_or_else(|| {
            super::diagnostics::timed_out();
            SideCallError::Timeout
        })?,
        None => super::NO_TIMEOUT,
    };
    super::run_with_parser_in_home("agy", request_command(&context, &home, &call), &cwd, &input, remaining, parse_result, Some(&home)).await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod handoff_effort_tests {
    use super::valid_effort;

    #[test]
    fn handoff_accepts_xhigh_for_independent_effort_models_while_structured_stays_strict() {
        assert!(valid_effort("gemini-custom", "xhigh", true));
        assert!(valid_effort("gemini-custom", "", true));
        assert!(!valid_effort("gemini-custom", "xhigh", false));
        assert!(!valid_effort("gemini-custom", "bogus", true));
    }
}
