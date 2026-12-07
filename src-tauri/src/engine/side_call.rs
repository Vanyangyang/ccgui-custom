//! One-shot, isolated completions for host features (auto_title).
//!
//! Claude uses the same binary, channel env and settings overlay as a chat send, so
//! routing, auth and the user's proxy settings apply exactly as they do to a
//! conversation. Everything a conversation carries beyond that is switched
//! off: no session file (it would surface as a sidebar row and trigger its
//! own naming), no hooks (user SessionStart hooks would run and inject their
//! context on every call), no MCP servers, skills or tools. The answer comes
//! back through `--json-schema` structured output. Codex uses a pure Responses
//! request with no tools; Pi uses an isolated print transport. Both keep their
//! authentication/routing and parsing inside their own modules below.

use super::{claude_channel, command_for_binary, BuiltCommand};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

mod codex;
mod agy;
pub(crate) use agy::structured as agy_structured;
pub(crate) use agy::handoff as agy_handoff;
pub(crate) use agy::configuration_fingerprint as agy_configuration_fingerprint;
pub(crate) use agy::NativeMemoryCall as AgyNativeMemoryCall;
pub(crate) use agy::cleanup_orphans as cleanup_agy_observer_orphans;
pub(crate) mod diagnostics;
mod pi;

/// Final structured answer cap: keep extracted structured payloads bounded.
const MAX_OUTPUT: usize = 256 * 1024;
/// Streaming protocol wire buffer cap (aligned with Codex SSE 8 MiB budget) so
/// long stream-json / thinking / init envelopes never falsely truncate a valid answer.
const MAX_STREAM_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_STDERR: usize = 64 * 1024;
/// Sentinel value for side calls that run without a wall-clock or idle timeout
/// (e.g. session `/handoff` distillation, which is explicitly cancellable by the user).
pub(crate) const NO_TIMEOUT: Duration = Duration::MAX;

pub(crate) fn is_unbounded_timeout(timeout: Duration) -> bool {
    timeout == NO_TIMEOUT
}

pub(crate) fn bounded_timeout(timeout: Duration) -> Option<Duration> {
    (!is_unbounded_timeout(timeout)).then_some(timeout)
}

/// Bound silent stalls on subprocess stdout for bounded side calls.
const STDOUT_IDLE_TIMEOUT: Duration = Duration::from_secs(180);

/// Lives outside the runner's await so aborting the caller removes its own
/// channel credentials just as a normal return does.
struct StagedFiles(Vec<PathBuf>);

impl Drop for StagedFiles {
    fn drop(&mut self) {
        super::cleanup_staged_files(&self.0);
    }
}

pub(crate) struct StructuredCall<'a> {
    pub system_prompt: &'a str,
    /// Written to stdin as the single user message.
    pub input: &'a str,
    pub json_schema: &'a Value,
    /// Source-native selector (a Claude alias, Codex id or Pi provider/model).
    pub model: &'a str,
    pub provider_id: Option<&'a str>,
    pub effort: &'a str,
    pub timeout: Duration,
}

pub(crate) fn resolve_model(
    selector: &str,
    provider: Option<&Value>,
    env: &HashMap<String, String>,
) -> Option<String> {
    claude_channel::resolve_model(Some(selector), provider, env)
}

/// Capability of the resolved model, rather than its remappable family alias.
/// Unknown relay models get no effort override; their CLI/channel default wins.
pub(crate) fn model_supports_effort(model: &str) -> bool {
    let model = model.strip_suffix("[1m]").unwrap_or(model);
    if matches!(model, "sonnet" | "opus" | "fable") {
        return true;
    }
    // First effort-capable releases. Newer releases in these families retain
    // effort; Haiku and older models do not. Aliases use the installed CLI.
    for (family, first_minor) in [("opus", 5), ("sonnet", 6), ("fable", 0)] {
        if let Some(version) = model.strip_prefix(&format!("claude-{family}-")) {
            let mut parts = version.split('-');
            let major = parts.next().and_then(|s| s.parse::<u32>().ok());
            let minor = parts
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            return major.is_some_and(|major| major > 4 || (major == 4 && minor >= first_minor));
        }
    }
    false
}

fn effective_effort<'a>(
    call: &'a StructuredCall<'_>,
    model: Option<&str>,
) -> Result<Option<&'a str>, SideCallError> {
    if !model.is_some_and(model_supports_effort) {
        return Ok(None);
    }
    let trimmed = call.effort.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    super::claude::normalize_effort(trimmed)
        .map(Some)
        .map_err(|_| {
            diagnostics::record("claude_invalid_effort");
            SideCallError::InvalidRequest
        })
}

#[derive(Debug)]
pub(crate) struct SideCallOutput {
    pub structured: Value,
    // Preserved as call metadata; separate naming accounting is not enabled.
    #[allow(dead_code)]
    pub usage: Option<Value>,
}

/// Failure classes callers map onto their own user-facing codes. Output is
/// never logged: stderr may echo prompt content or channel credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SideCallError {
    /// Deterministic caller/parameter contract violation (model, effort, payload bounds).
    InvalidRequest,
    /// The selected source is disabled, unsupported or cannot resolve routing/auth.
    Unavailable,
    Timeout,
    /// The CLI ran but produced no usable structured result.
    BadOutput,
    Failed,
}

pub(crate) async fn claude_structured(
    call: StructuredCall<'_>,
) -> Result<SideCallOutput, SideCallError> {
    if let Some(limit) = bounded_timeout(call.timeout) {
        diagnostics::deadline(limit);
    }
    diagnostics::active_phase("claude_prepare");
    let selected = crate::claude_profiles::explicit_provider(call.provider_id.map(str::to_owned))
        .map_err(|_| {
            diagnostics::record("claude_profile_resolve");
            SideCallError::Unavailable
        })?;
    let profile = crate::claude_profiles::find(&selected).map_err(|_| {
        diagnostics::record("claude_profile_lookup");
        SideCallError::Unavailable
    })?;
    let is_managed_profile = profile.is_some();
    let (mut built, cwd) = build(
        &StructuredCall {
            provider_id: Some(&selected),
            ..call
        },
        is_managed_profile,
    )?;
    if let Some(profile) = profile {
        diagnostics::active_phase("claude_profile_verify");
        let bin = built.command.as_std().get_program().to_string_lossy().into_owned();
        let route = async {
            crate::claude_profiles::configure(&mut built.command, &profile, &cwd)?;
            crate::claude_profiles::verify_send(&profile, &cwd, &bin).await
        }
        .await;
        if route.is_err() {
            diagnostics::record("claude_profile_verify");
            super::cleanup_staged_files(&built.cleanup_files);
            return Err(SideCallError::Unavailable);
        }
        return tokio::select! {
            result = run_built(built, &cwd, call.input, call.timeout) => result,
            () = crate::claude_profiles::wait_for_proxy_loss() => {
                diagnostics::record("claude_proxy_lost");
                Err(SideCallError::Unavailable)
            }
        };
    }
    run_built(built, &cwd, call.input, call.timeout).await
}

pub(crate) async fn structured(
    engine: &str,
    call: StructuredCall<'_>,
) -> Result<SideCallOutput, SideCallError> {
    let limit = bounded_timeout(call.timeout);
    let fut = async move {
        match engine {
            "claude" => claude_structured(call).await,
            "codex" if call.model.is_empty() => {
                let catalog = super::models::local_catalog("codex").await.map_err(|_| SideCallError::Unavailable)?;
                let model = catalog.models.first().ok_or(SideCallError::Unavailable)?;
                codex::structured(StructuredCall { model: &model.id, ..call }).await
            }
            "codex" => codex::structured(call).await,
            "pi" => pi::structured(call).await,
            _ => Err(SideCallError::Unavailable),
        }
    };
    match limit {
        Some(limit) => tokio::time::timeout(limit, fut).await.map_err(|_| SideCallError::Timeout)?,
        None => fut.await,
    }
}

async fn run_built(
    mut built: BuiltCommand,
    cwd: &Path,
    input: &str,
    timeout: Duration,
) -> Result<SideCallOutput, SideCallError> {
    let _cleanup = StagedFiles(std::mem::take(&mut built.cleanup_files));
    run(built.command, cwd, input, timeout).await
}

fn build(
    call: &StructuredCall<'_>,
    managed_profile: bool,
) -> Result<(BuiltCommand, std::path::PathBuf), SideCallError> {
    let unavailable = |stage: &'static str, error: String| {
        diagnostics::record(stage);
        eprintln!("[side-call] claude {stage}: {error}");
        SideCallError::Unavailable
    };
    crate::config::ensure_engine_enabled("claude").map_err(|e| unavailable("claude_disabled", e))?;
    let provider = crate::config::resolve_provider("claude", call.provider_id)
        .map_err(|e| unavailable("claude_channel", e))?;
    let mut channel_env = provider
        .as_ref()
        .map(|p| crate::provider_files::channel_env("claude", p))
        .transpose()
        .map_err(|e| unavailable("claude_channel_env", e))?
        .unwrap_or_default();
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "claude");
    let (command, model) = channel_command_for(&bin, call, provider.as_ref(), &mut channel_env, managed_profile)?;
    let mut built = BuiltCommand {
        command,
        stdin_payload: None,
        keep_stdin_open: false,
        cleanup_files: Vec::new(),
        mcp_restore: None,
        preassigned_session_id: None,
    };
    let mut host_settings = Map::new();
    host_settings.insert("disableAllHooks".into(), Value::Bool(true));
    host_settings.insert("ultracode".into(), Value::Bool(false));
    host_settings.insert("workflowKeywordTriggerEnabled".into(), Value::Bool(false));
    match provider.as_ref() {
        Some(provider) => claude_channel::apply_side_call(
            &mut built,
            provider,
            &channel_env,
            model.as_deref(),
            &host_settings,
        )
        .map_err(|e| {
            super::cleanup_staged_files(&built.cleanup_files);
            unavailable("claude_channel_overlay", e)
        })?,
        None => {
            built
                .command
                .arg("--settings")
                .arg(Value::Object(host_settings).to_string());
        }
    }
    // An empty private directory: no project CLAUDE.md, no project settings
    // or auto-memory from whichever workspace the session belongs to.
    let cwd = crate::paths::app_home().join("side-call");
    std::fs::create_dir_all(&cwd).map_err(|e| {
        super::cleanup_staged_files(&built.cleanup_files);
        unavailable("claude_cwd", e.to_string())
    })?;
    Ok((built, cwd))
}

#[cfg(test)]
fn channel_command(
    bin: &str,
    call: &StructuredCall<'_>,
    provider: Option<&Value>,
    channel_env: &mut HashMap<String, String>,
) -> (tokio::process::Command, Option<String>) {
    channel_command_for(bin, call, provider, channel_env, false).expect("valid test effort")
}

fn channel_command_for(
    bin: &str,
    call: &StructuredCall<'_>,
    provider: Option<&Value>,
    channel_env: &mut HashMap<String, String>,
    managed_profile: bool,
) -> Result<(tokio::process::Command, Option<String>), SideCallError> {
    let model = if managed_profile && provider.is_none() {
        // Managed Claude accounts use their own CLAUDE_CONFIG_DIR; do not remap
        // aliases through the default ~/.claude/settings.json.
        let trimmed = call.model.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    } else {
        resolve_model(call.model, provider, channel_env)
    };
    let effort = effective_effort(call, model.as_deref())?;
    // The process and staged settings must agree. Unsupported models must
    // not inherit the parent's or channel's effort override.
    channel_env.remove("CLAUDE_CODE_EFFORT_LEVEL");
    if let Some(effort) = effort {
        channel_env.insert("CLAUDE_CODE_EFFORT_LEVEL".into(), effort.into());
    }
    let mut command = isolated_command_with_effort(bin, call, model.as_deref(), effort);
    for (key, value) in channel_env.iter() {
        command.env(key, value);
    }
    Ok((command, model))
}

#[cfg(test)]
fn isolated_command(
    bin: &str,
    call: &StructuredCall<'_>,
    model: Option<&str>,
) -> tokio::process::Command {
    let effort = effective_effort(call, model).expect("valid test effort");
    isolated_command_with_effort(bin, call, model, effort)
}

fn isolated_command_with_effort(
    bin: &str,
    call: &StructuredCall<'_>,
    model: Option<&str>,
    effort: Option<&str>,
) -> tokio::process::Command {
    let mut command = command_for_binary(bin);
    command.env("CLAUDE_CODE_ENTRYPOINT", "ccgui");
    command.args([
        "-p",
        "--output-format",
        "json",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--mcp-config",
        r#"{"mcpServers":{}}"#,
        "--disable-slash-commands",
        "--tools",
        "",
        "--system-prompt",
        call.system_prompt,
        "--json-schema",
    ]);
    command.arg(call.json_schema.to_string());
    if let Some(model) = model {
        command.arg("--model").arg(model);
    }
    command.env_remove("CLAUDE_CODE_EFFORT_LEVEL");
    if let Some(effort) = effort {
        command.arg("--effort").arg(effort);
        command.env("CLAUDE_CODE_EFFORT_LEVEL", effort);
    }
    command
}

/// The tree and root are owned together, including when a future is dropped
/// while writing stdin or reading a pipe. No reader tasks outlive this guard.
struct ProcessGuard {
    child: tokio::process::Child,
    #[cfg(unix)]
    pid: Option<u32>,
    #[cfg(windows)]
    job: Option<std::sync::Arc<super::job::KillOnCloseJob>>,
}

impl ProcessGuard {
    fn new(child: tokio::process::Child) -> Self {
        Self {
            #[cfg(unix)]
            pid: child.id(),
            #[cfg(windows)]
            job: super::job::assign_kill_on_close(&child),
            child,
        }
    }

    fn stop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.take() {
            super::kill_process_group(pid);
        }
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            drop(job);
        } else if let Some(pid) = self.child.id() {
            // The job can be refused by an enclosing host job. Keep the
            // existing tree-walk fallback while the root is still alive.
            super::kill_process_group(pid);
        }
        let _ = self.child.start_kill();
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn read_stdout_bounded(
    mut pipe: impl AsyncRead + Unpin,
    cap: usize,
    idle_timeout: Option<Duration>,
) -> Result<Vec<u8>, SideCallError> {
    let mut collected = Vec::new();
    let mut chunk = [0u8; 8192];
    diagnostics::body_started();
    loop {
        diagnostics::active_phase("stdout_wait");
        let read_result = match idle_timeout {
            Some(idle) => match tokio::time::timeout(idle, pipe.read(&mut chunk)).await {
                Ok(res) => res,
                Err(_) => {
                    diagnostics::record("stdout_idle_timeout");
                    return Err(SideCallError::Timeout);
                }
            },
            None => pipe.read(&mut chunk).await,
        };
        let read = match read_result {
            Ok(n) => n,
            Err(_) => {
                diagnostics::record("stdout_read");
                return Err(SideCallError::Failed);
            }
        };
        if read == 0 {
            return Ok(collected);
        }
        diagnostics::received_bytes(read);
        if read > cap - collected.len() {
            diagnostics::record("stdout_limit");
            return Err(SideCallError::BadOutput);
        }
        collected.extend_from_slice(&chunk[..read]);
    }
}

/// Retain the first `retain_cap` bytes of stderr for diagnostics and keep draining
/// to EOF so chatty CLI warnings never deadlock or kill an otherwise healthy call.
async fn drain_stderr_bounded(
    mut pipe: impl AsyncRead + Unpin,
    retain_cap: usize,
) -> Result<(Vec<u8>, usize), SideCallError> {
    let mut retained = Vec::new();
    let mut total = 0usize;
    let mut chunk = [0u8; 8192];
    loop {
        let read = match pipe.read(&mut chunk).await {
            Ok(0) => return Ok((retained, total)),
            Ok(n) => n,
            Err(_) => return Ok((retained, total)),
        };
        total = total.saturating_add(read);
        if retained.len() < retain_cap {
            let take = (retain_cap - retained.len()).min(read);
            retained.extend_from_slice(&chunk[..take]);
        }
    }
}

async fn run(
    command: tokio::process::Command,
    cwd: &Path,
    input: &str,
    timeout: Duration,
) -> Result<SideCallOutput, SideCallError> {
    run_with_parser("claude", command, cwd, input, timeout, parse_result).await
}

pub(super) async fn run_with_parser(
    engine: &str,
    command: tokio::process::Command,
    cwd: &Path,
    input: &str,
    timeout: Duration,
    parse: fn(&[u8]) -> Result<SideCallOutput, SideCallError>,
) -> Result<SideCallOutput, SideCallError> {
    run_with_parser_in_home(engine, command, cwd, input, timeout, parse, None).await
}

pub(super) async fn run_with_parser_in_home(
    engine: &str,
    mut command: tokio::process::Command,
    cwd: &Path,
    input: &str,
    timeout: Duration,
    parse: fn(&[u8]) -> Result<SideCallOutput, SideCallError>,
    isolated_home: Option<&Path>,
) -> Result<SideCallOutput, SideCallError> {
    command
        .current_dir(cwd)
        .env("PATH", super::resolve::cli_search_path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    super::hide_console(&mut command);
    crate::development_profile::enforce_homes(&mut command);
    if let Some(home) = isolated_home {
        // Apply last: a debug profile must not redirect an observer into a
        // scanned history root or import its user customizations.
        agy::isolate_homes(&mut command, home);
        agy::before_spawn(home)?;
    }
    if let Some(limit) = bounded_timeout(timeout) {
        diagnostics::deadline(limit);
    }
    diagnostics::active_phase("cli_spawn");
    let child = command.spawn().map_err(|e| {
        diagnostics::record("cli_spawn");
        eprintln!("[side-call] {engine} spawn failed: {e}");
        SideCallError::Unavailable
    })?;
    let mut process = ProcessGuard::new(child);
    if let Some(home) = isolated_home {
        #[cfg(windows)]
        if process.job.is_some() {
            agy::spawned(home, process.child.id())?;
        }
        #[cfg(not(windows))]
        agy::spawned(home, process.child.id())?;
    }
    let mut stdin = process.child.stdin.take().ok_or_else(|| {
        diagnostics::record("cli_stdio");
        SideCallError::Failed
    })?;
    let stdout = process.child.stdout.take().ok_or_else(|| {
        diagnostics::record("cli_stdio");
        SideCallError::Failed
    })?;
    let stderr = process.child.stderr.take().ok_or_else(|| {
        diagnostics::record("cli_stdio");
        SideCallError::Failed
    })?;
    let idle_timeout = bounded_timeout(timeout).map(|_| STDOUT_IDLE_TIMEOUT);
    let run_io = async {
        // Poll writes and both readers together: a CLI can emit diagnostics
        // before accepting stdin, and neither pipe may fill and deadlock it.
        tokio::try_join!(
            async {
                diagnostics::active_phase("stdin_write");
                stdin.write_all(input.as_bytes()).await.map_err(|_| {
                    diagnostics::record("stdin_write");
                    SideCallError::Failed
                })?;
                drop(stdin);
                Ok::<(), SideCallError>(())
            },
            read_stdout_bounded(stdout, MAX_STREAM_OUTPUT, idle_timeout),
            drain_stderr_bounded(stderr, MAX_STDERR),
            async {
                process.child.wait().await.map_err(|_| {
                    diagnostics::record("cli_wait");
                    SideCallError::Failed
                })
            },
        )
    };
    let collected = match bounded_timeout(timeout) {
        Some(limit) => tokio::time::timeout(limit, run_io).await,
        None => Ok(run_io.await),
    };
    let (_, stdout, (_stderr_sample, stderr_total), status) = match collected {
        Ok(Ok(output)) => output,
        error => {
            process.stop();
            // Reap the killed root before returning; Drop is the backstop if
            // the caller aborts during this final wait as well.
            let _ = tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await;
            return Err(match error {
                Err(_) => {
                    diagnostics::timed_out();
                    SideCallError::Timeout
                }
                Ok(Err(error)) => error,
                Ok(Ok(_)) => unreachable!(),
            });
        }
    };
    if !status.success() {
        diagnostics::record("cli_exit_nonzero");
        eprintln!(
            "[side-call] {engine} exited {status} (stderr {stderr_total} bytes)"
        );
        return Err(SideCallError::Failed);
    }
    diagnostics::active_phase("parse_result");
    let parsed = parse(&stdout);
    if parsed.is_err() {
        diagnostics::record("parse_result");
        // Exit status and the stderr length only: stderr may quote the prompt.
        eprintln!(
            "[side-call] {engine} exited {} without a structured result (stderr {stderr_total} bytes)",
            status
        );
    }
    parsed
}

/// `--output-format json` prints one result object; its `structured_output`
/// is the schema-validated answer.
fn parse_result(stdout: &[u8]) -> Result<SideCallOutput, SideCallError> {
    let text = String::from_utf8_lossy(stdout);
    let value: Value = text
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .ok_or(SideCallError::BadOutput)?;
    if value.get("type").and_then(Value::as_str) != Some("result")
        || value.get("is_error").and_then(Value::as_bool) == Some(true)
        || value.get("subtype").and_then(Value::as_str) != Some("success")
    {
        return Err(SideCallError::Failed);
    }
    let structured = value
        .get("structured_output")
        .filter(|v| v.is_object())
        .cloned()
        .ok_or(SideCallError::BadOutput)?;
    if serde_json::to_vec(&structured).map_or(true, |bytes| bytes.len() > MAX_OUTPUT) {
        diagnostics::record("final_text_limit");
        return Err(SideCallError::BadOutput);
    }
    Ok(SideCallOutput {
        structured,
        usage: value.get("usage").cloned(),
    })
}

pub(crate) fn cleanup_cursor_side_call_workspace(cursor_home: &Path, workspace: &Path) {
    let raw = workspace.to_string_lossy().to_string();
    let trimmed = raw.trim_end_matches(['/', '\\']).to_string();
    let mut slugs = Vec::new();
    for spelling in [&raw, &trimmed] {
        for lowercase in [true, false] {
            let slug = crate::history::discovery::cursor_encode_project_slug(spelling, lowercase);
            if !slug.is_empty() && !slugs.contains(&slug) {
                slugs.push(slug);
            }
        }
    }
    let projects_base = cursor_home.join("projects");
    for slug in slugs {
        let proj_dir = projects_base.join(&slug);
        if let Ok(entries) = std::fs::read_dir(proj_dir.join("agent-transcripts")) {
            for entry in entries.flatten() {
                let path = entry.path();
                let sid = if path.is_dir() {
                    path.file_name().and_then(|n| n.to_str()).map(str::to_string)
                } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    path.file_stem().and_then(|s| s.to_str()).map(str::to_string)
                } else {
                    None
                };
                if let Some(sid) = sid {
                    super::sidechat::cleanup_cursor_session_in(cursor_home, &sid);
                }
            }
        }
        if proj_dir.is_dir() {
            let _ = std::fs::remove_dir_all(&proj_dir);
        }
    }
}

struct CursorSideCallCleanup {
    cursor_home: PathBuf,
    workspace: PathBuf,
    remove_workspace_dir: bool,
}

impl Drop for CursorSideCallCleanup {
    fn drop(&mut self) {
        cleanup_cursor_side_call_workspace(&self.cursor_home, &self.workspace);
        if self.remove_workspace_dir {
            let _ = std::fs::remove_dir_all(&self.workspace);
        }
    }
}

/// One-shot Cursor CLI text call (`cursor-agent -p --output-format stream-json --mode ask`)
/// running in an isolated per-call `<app_home>/side-call/cursor-<uuid>` directory so
/// concurrent calls never delete each other's Cursor project state.
pub(crate) async fn cursor_text_call(
    model: &str,
    input: &str,
    timeout: Duration,
) -> Result<String, SideCallError> {
    if let Some(limit) = bounded_timeout(timeout) {
        diagnostics::deadline(limit);
    }
    diagnostics::active_phase("cursor_prepare");
    let settings = crate::settings::read_settings().unwrap_or_default();
    super::cursor::ensure_model_selected(&settings, Some(model)).map_err(|_| {
        diagnostics::record("cursor_model_unavailable");
        SideCallError::Unavailable
    })?;
    let bin = super::engine_bin(&settings, "cursor");
    let cwd = crate::paths::app_home()
        .join("side-call")
        .join(format!("cursor-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&cwd).map_err(|_| {
        diagnostics::record("cursor_workspace_create");
        SideCallError::Unavailable
    })?;
    let cursor_home = super::cursor::cursor_home();
    let _cleanup_guard = CursorSideCallCleanup {
        cursor_home,
        workspace: cwd.clone(),
        remove_workspace_dir: true,
    };
    let command = cursor_text_command(&bin, model, &cwd);
    let output = run_with_parser(
        "cursor",
        command,
        &cwd,
        input,
        timeout,
        parse_cursor_text_result,
    )
    .await?;
    output
        .structured
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            diagnostics::record("cursor_empty_result");
            SideCallError::BadOutput
        })
}

fn cursor_text_command(bin: &str, model: &str, cwd: &Path) -> tokio::process::Command {
    let mut command = command_for_binary(bin);
    crate::proxy::configure_cursor_command_proxy(&mut command);
    // Side-call callers supply a CLI slug, not a chat picker composite ID.
    // In particular keep -low/-fast suffixes and never substitute another model.
    command.args([
        "-p",
        "--output-format",
        "stream-json",
        "--trust",
        "--mode",
        "ask",
        "--model",
        model,
        "--workspace",
    ]);
    command.arg(cwd.as_os_str());
    command
}

fn parse_cursor_text_result(stdout: &[u8]) -> Result<SideCallOutput, SideCallError> {
    parse_cursor_text_result_in(stdout, &super::cursor::cursor_home())
}

pub(crate) fn parse_cursor_text_result_in(
    stdout: &[u8],
    cursor_home: &Path,
) -> Result<SideCallOutput, SideCallError> {
    let text = String::from_utf8_lossy(stdout);
    let mut assistant_chunks = String::new();
    let mut result_text: Option<String> = None;
    let mut usage: Option<Value> = None;
    let mut saw_success = false;
    let mut session_ids = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(sid) = value
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !session_ids.iter().any(|existing| existing == sid) {
                session_ids.push(sid.to_string());
            }
        }
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let subtype = value.get("subtype").and_then(Value::as_str).unwrap_or("");
        match kind {
            "assistant" => {
                if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
                    let chunk: String = blocks
                        .iter()
                        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                        .filter_map(|b| b.get("text").and_then(Value::as_str))
                        .collect();
                    if !chunk.is_empty() {
                        // Without --stream-partial-output each assistant event is a full block,
                        // or if multiple arrive we keep the latest complete summary block.
                        if value.get("timestamp_ms").is_none() {
                            assistant_chunks = chunk;
                        } else {
                            assistant_chunks.push_str(&chunk);
                        }
                    }
                }
            }
            "result" => {
                let failed = value.get("is_error").and_then(Value::as_bool) == Some(true)
                    || (!subtype.is_empty() && subtype != "success");
                if failed {
                    for sid in &session_ids {
                        super::sidechat::cleanup_cursor_session_in(cursor_home, sid);
                    }
                    return Err(SideCallError::Failed);
                }
                saw_success = true;
                usage = value.get("usage").cloned();
                if let Some(res) = value
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    result_text = Some(res.to_string());
                }
            }
            _ => {}
        }
    }

    for sid in &session_ids {
        super::sidechat::cleanup_cursor_session_in(cursor_home, sid);
    }

    let final_text = result_text
        .or_else(|| {
            let trimmed = assistant_chunks.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .filter(|_| saw_success || !assistant_chunks.trim().is_empty())
        .ok_or_else(|| {
            diagnostics::record("cursor_bad_output");
            SideCallError::BadOutput
        })?;
    if final_text.len() > MAX_OUTPUT {
        diagnostics::record("final_text_limit");
        return Err(SideCallError::BadOutput);
    }

    Ok(SideCallOutput {
        structured: serde_json::json!({ "text": final_text }),
        usage,
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_cursor_command_preserves_exact_slug_and_ask_mode() {
        for model in ["grok-4.7-low-fast", "grok-4.7-low", "future-model-unknown"] {
            let command = cursor_text_command("cursor-agent", model, Path::new("private-side-call"));
            let args: Vec<_> = command.as_std().get_args().map(|s| s.to_string_lossy().into_owned()).collect();
            let value = |flag| args.iter().position(|arg| arg == flag).map(|index| args[index + 1].as_str());
            assert_eq!(value("--model"), Some(model));
            assert_eq!(value("--mode"), Some("ask"));
            assert_eq!(value("--workspace"), Some("private-side-call"));
        }
    }
    use std::io::{Read, Write};

    const FIXTURE: &str = "engine::side_call::tests::fake_claude_process";

    #[test]
    fn naming_settings_reach_actual_command_and_override_channel_effort() {
        use crate::auto_title::config::NamingConfig;
        let schema = serde_json::json!({"type": "object"});
        let provider = serde_json::json!({"settingsConfig": {}});
        for (model, effort, resolved, expected_effort) in [
            (None, None, "sonnet", Some("xhigh")),
            (
                Some("opus"),
                Some("xhigh"),
                "claude-opus-5-5",
                Some("xhigh"),
            ),
            (Some("opus"), Some("ultra"), "claude-opus-5-5", Some("max")),
            (Some("bogus"), Some("bogus"), "sonnet", Some("xhigh")),
            (Some("haiku"), Some("max"), "claude-haiku-4-5", None),
            (Some("sonnet"), Some("high"), "claude-sonnet-4-5", None),
            (Some("opus"), Some("high"), "gemini-3.8-flash", None),
        ] {
            let settings = crate::settings::AppSettings {
                auto_title_enabled: Some(false),
                auto_title_model: model.map(str::to_string),
                auto_title_effort: effort.map(str::to_string),
                default_models: HashMap::from([("claude".into(), "chat-model".into())]),
                default_efforts: HashMap::from([("claude".into(), "medium".into())]),
                ..Default::default()
            };
            let naming = NamingConfig::from_settings(&settings);
            let call = naming.request("fixture conversation", &schema);
            let mut env = HashMap::from([
                (
                    format!("ANTHROPIC_DEFAULT_{}_MODEL", naming.model.to_uppercase()),
                    resolved.to_string(),
                ),
                ("CLAUDE_CODE_EFFORT_LEVEL".into(), "medium".into()),
            ]);
            let (command, actual_model) =
                channel_command("fixture-claude", &call, Some(&provider), &mut env);
            let args: Vec<_> = command
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let value = |flag: &str| {
                args.iter()
                    .position(|a| a == flag)
                    .map(|i| args[i + 1].as_str())
            };
            assert_eq!(actual_model.as_deref(), Some(resolved));
            assert_eq!(value("--model"), Some(resolved));
            assert_eq!(value("--effort"), expected_effort);
            assert_eq!(
                env.get("CLAUDE_CODE_EFFORT_LEVEL").map(String::as_str),
                expected_effort
            );
            let process_env = command
                .as_std()
                .get_envs()
                .find(|(k, _)| *k == "CLAUDE_CODE_EFFORT_LEVEL")
                .and_then(|(_, v)| v)
                .map(|v| v.to_str().unwrap());
            assert_eq!(process_env, expected_effort);
            assert!(args.iter().any(|a| a == "--no-session-persistence"));
            assert_eq!(settings.auto_title_enabled, Some(false));
            assert_eq!(settings.default_models["claude"], "chat-model");
            assert_eq!(settings.default_efforts["claude"], "medium");
        }
    }

    #[test]
    fn resolved_model_capabilities_exclude_haiku_old_releases_and_unknown_relays() {
        for model in [
            "haiku",
            "claude-haiku-4-5-20251001",
            "claude-sonnet-4-5",
            "claude-opus-4-1",
            "relay-sonnet",
            "default",
        ] {
            assert!(!model_supports_effort(model), "{model}");
        }
        for model in [
            "sonnet",
            "opus",
            "fable",
            "claude-sonnet-4-6",
            "claude-opus-4-5-20251101",
            "claude-opus-5-5[1m]",
        ] {
            assert!(model_supports_effort(model), "{model}");
        }
    }

    struct FixtureDir(PathBuf);

    impl FixtureDir {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("ccgui-side-call-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn built(&self, mode: &str) -> (BuiltCommand, PathBuf, PathBuf) {
            let staged = self.0.join("private-channel.json");
            let unrelated = self.0.join("another-call.json");
            std::fs::write(&staged, b"fake channel credential").unwrap();
            std::fs::write(&unrelated, b"another call owns this").unwrap();
            let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", FIXTURE, "--ignored", "--nocapture"])
                .env("CCGUI_SIDE_CALL_FIXTURE", &self.0)
                .env("CCGUI_SIDE_CALL_MODE", mode);
            (
                BuiltCommand {
                    command,
                    stdin_payload: None,
                    keep_stdin_open: false,
                    cleanup_files: vec![staged.clone()],
                    mcp_restore: None,
                    preassigned_session_id: None,
                },
                staged,
                unrelated,
            )
        }
    }

    impl Drop for FixtureDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs only as a fake CLI subprocess. It never reads application config,
    /// credentials, transcripts or a real model. Long-lived modes deliberately
    /// keep a descendant alive to verify the production tree cleanup too.
    #[test]
    #[ignore = "fake CLI subprocess for side-call regressions"]
    fn fake_claude_process() {
        let Some(dir) = std::env::var_os("CCGUI_SIDE_CALL_FIXTURE") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let mode = std::env::var("CCGUI_SIDE_CALL_MODE").unwrap();
        if mode == "descendant" {
            std::fs::write(dir.join("descendant.pid"), std::process::id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(30));
            return;
        }
        std::fs::write(dir.join("root.pid"), std::process::id().to_string()).unwrap();
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        if matches!(
            mode.as_str(),
            "hang" | "oversized_stdout"
        ) {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", FIXTURE, "--ignored", "--nocapture"])
                .env("CCGUI_SIDE_CALL_MODE", "descendant")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x08000000);
            }
            let _descendant = command.spawn().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !dir.join("descendant.pid").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "descendant startup timed out"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            if mode == "oversized_stdout" {
                std::io::stdout()
                    .write_all(&vec![b'x'; MAX_STREAM_OUTPUT + 1])
                    .unwrap();
                std::io::stdout().flush().unwrap();
            }
            std::thread::sleep(Duration::from_secs(30));
            return;
        }
        if mode == "oversized_stderr" {
            std::io::stderr()
                .write_all(&vec![b'w'; MAX_STDERR * 2 + 17])
                .unwrap();
            std::io::stderr().flush().unwrap();
            println!(
                "\n{}",
                serde_json::json!({
                    "type": "result", "subtype": "success", "is_error": false,
                    "structured_output": { "action": "keep", "title": "chatty-stderr" }
                })
            );
            std::io::stdout().flush().unwrap();
            return;
        }
        if mode == "success" || mode == "nonzero" {
            println!(
                "\n{}",
                serde_json::json!({
                    "type": "result", "subtype": "success", "is_error": false,
                    "structured_output": { "action": "keep", "title": "fixture" }
                })
            );
            std::io::stdout().flush().unwrap();
            if mode == "nonzero" {
                std::process::exit(7);
            }
        } else {
            println!("\ninvalid result");
        }
    }

    async fn wait_for_tree(dir: &Path) -> Vec<u32> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let pids: Option<Vec<u32>> = ["root.pid", "descendant.pid"]
                .iter()
                .map(|name| std::fs::read_to_string(dir.join(name)).ok()?.parse().ok())
                .collect();
            if let Some(pids) = pids {
                return pids;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fake CLI tree did not start"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn assert_tree_stopped(pids: &[u32]) {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let pids: Vec<_> = pids.iter().copied().map(Pid::from_u32).collect();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut system = System::new();
        loop {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&pids),
                true,
                ProcessRefreshKind::nothing(),
            );
            if pids.iter().all(|pid| system.process(*pid).is_none()) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fake CLI process survived: {pids:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn command_disables_conversation_features_and_preserves_schema_and_model() {
        let schema =
            serde_json::json!({"type": "object", "properties": {"title": {"type": "string"}}});
        for model in ["sonnet", "haiku", "relay-sonnet"] {
            let call = StructuredCall {
                provider_id: None,
                system_prompt: "fixture system prompt",
                input: "fixture input",
                json_schema: &schema,
                model,
                effort: "low",
                timeout: Duration::from_secs(5),
            };
            let command = isolated_command("fixture-claude", &call, Some(model));
            let args: Vec<_> = command
                .as_std()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            for flag in [
                "-p",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--disable-slash-commands",
            ] {
                assert!(args.iter().any(|arg| arg == flag), "missing {flag}");
            }
            let value =
                |flag: &str| args[args.iter().position(|arg| arg == flag).unwrap() + 1].as_str();
            assert_eq!(value("--output-format"), "json");
            assert_eq!(value("--mcp-config"), r#"{"mcpServers":{}}"#);
            assert_eq!(value("--tools"), "");
            assert_eq!(value("--json-schema"), schema.to_string());
            assert_eq!(value("--model"), model);
            if model_supports_effort(model) {
                assert_eq!(value("--effort"), "low");
            } else {
                assert!(!args.iter().any(|arg| arg == "--effort"));
            }
            assert_eq!(value("--system-prompt"), call.system_prompt);
            assert!(!args.iter().any(|arg| arg.contains("dangerously")
                || arg == "--resume"
                || arg == "--session-id"));
            assert!(!args.iter().any(|arg| arg == call.input));
        }
    }

    #[tokio::test]
    async fn successful_and_failed_calls_remove_only_their_staged_file() {
        for (mode, error) in [
            ("success", None),
            ("bad", Some(SideCallError::BadOutput)),
            ("nonzero", Some(SideCallError::Failed)),
        ] {
            let dir = FixtureDir::new();
            let (built, staged, unrelated) = dir.built(mode);
            let result = run_built(built, &dir.0, "fixture input", Duration::from_secs(10)).await;
            assert_eq!(result.as_ref().err().copied(), error);
            if mode == "success" {
                assert_eq!(result.unwrap().structured["title"], "fixture");
            }
            assert!(!staged.exists());
            assert!(unrelated.exists());
        }
    }

    #[tokio::test]
    async fn spawn_failure_removes_the_staged_file() {
        let dir = FixtureDir::new();
        let (mut built, staged, unrelated) = dir.built("success");
        built.command = tokio::process::Command::new(dir.0.join("nonexistent-cli"));
        assert_eq!(
            run_built(built, &dir.0, "fixture", Duration::from_secs(1))
                .await
                .unwrap_err(),
            SideCallError::Unavailable
        );
        assert!(!staged.exists());
        assert!(unrelated.exists());
    }

    #[tokio::test]
    async fn oversized_stdout_stops_the_tree_and_chatty_stderr_still_succeeds() {
        let dir = FixtureDir::new();
        let (built, staged, unrelated) = dir.built("oversized_stdout");
        let result = run_built(built, &dir.0, "fixture", Duration::from_secs(10)).await;
        assert_eq!(result.unwrap_err(), SideCallError::BadOutput);
        let pids = wait_for_tree(&dir.0).await;
        assert_tree_stopped(&pids).await;
        assert!(!staged.exists());
        assert!(unrelated.exists());

        let dir = FixtureDir::new();
        let (built, staged, unrelated) = dir.built("oversized_stderr");
        let result = run_built(built, &dir.0, "fixture", Duration::from_secs(10))
            .await
            .expect("stderr over 64 KiB must keep draining without killing the call");
        assert_eq!(result.structured["title"], "chatty-stderr");
        assert!(!staged.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn claude_side_call_rejects_unsupported_effort_instead_of_rewriting_to_low() {
        let schema = serde_json::json!({"type": "object"});
        for bad in ["none", "off", "minimal", "bogus"] {
            let call = StructuredCall {
                provider_id: None,
                system_prompt: "prompt",
                input: "input",
                json_schema: &schema,
                model: "opus",
                effort: bad,
                timeout: Duration::from_secs(5),
            };
            assert_eq!(
                effective_effort(&call, Some("claude-opus-5-5")).unwrap_err(),
                SideCallError::InvalidRequest,
                "effort={bad}"
            );
        }
        let empty = StructuredCall {
            provider_id: None,
            system_prompt: "prompt",
            input: "input",
            json_schema: &schema,
            model: "opus",
            effort: "",
            timeout: Duration::from_secs(5),
        };
        assert_eq!(effective_effort(&empty, Some("claude-opus-5-5")).unwrap(), None);
    }

    #[test]
    fn claude_managed_profile_skips_default_native_alias_remap() {
        let schema = serde_json::json!({"type": "object"});
        let call = StructuredCall {
            provider_id: Some("claude_profile_work"),
            system_prompt: "prompt",
            input: "input",
            json_schema: &schema,
            model: "sonnet",
            effort: "medium",
            timeout: Duration::from_secs(5),
        };
        let mut env = HashMap::new();
        let (cmd, model) = channel_command_for("fixture-claude", &call, None, &mut env, true).unwrap();
        assert_eq!(model.as_deref(), Some("sonnet"));
        let args: Vec<_> = cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|w| w == ["--model", "sonnet"]));
    }

    #[tokio::test]
    async fn read_stdout_bounded_times_out_on_idle_pipe_and_accepts_large_wire_payload() {
        let (tx, rx) = tokio::io::duplex(64);
        let err = read_stdout_bounded(rx, MAX_STREAM_OUTPUT, Some(Duration::from_millis(40)))
            .await
            .unwrap_err();
        assert_eq!(err, SideCallError::Timeout);
        drop(tx);

        // Large wire payload (>256 KiB, <8 MiB) succeeds at pipe layer.
        let large = vec![b' '; MAX_OUTPUT + 4096];
        let mut cursor = std::io::Cursor::new(large.clone());
        let read = read_stdout_bounded(&mut cursor, MAX_STREAM_OUTPUT, Some(Duration::from_secs(1)))
            .await
            .unwrap();
        assert_eq!(read.len(), large.len());
    }

    #[tokio::test]
    async fn timeout_removes_credentials_and_stops_the_tree() {
        let dir = FixtureDir::new();
        let (built, staged, unrelated) = dir.built("hang");
        let result = run_built(built, &dir.0, "fixture", Duration::from_secs(2)).await;
        assert_eq!(result.unwrap_err(), SideCallError::Timeout);
        let pids = wait_for_tree(&dir.0).await;
        assert_tree_stopped(&pids).await;
        assert!(!staged.exists());
        assert!(unrelated.exists());
    }

    #[tokio::test]
    async fn abort_removes_credentials_and_stops_the_tree() {
        let dir = FixtureDir::new();
        let (built, staged, unrelated) = dir.built("hang");
        let cwd = dir.0.clone();
        let task = tokio::spawn(async move {
            run_built(built, &cwd, "fixture", Duration::from_secs(30)).await
        });
        let pids = wait_for_tree(&dir.0).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_tree_stopped(&pids).await;
        assert!(!staged.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn parses_the_structured_answer_of_a_successful_result() {
        let out = br#"{"type":"result","subtype":"success","is_error":false,"structured_output":{"action":"keep","title":"t","reason":"r"},"usage":{"output_tokens":3}}"#;
        let parsed = parse_result(out).unwrap();
        assert_eq!(parsed.structured["action"], "keep");
        assert_eq!(parsed.usage.unwrap()["output_tokens"], 3);
    }

    #[test]
    fn errors_and_missing_structure_are_not_answers() {
        let error = br#"{"type":"result","subtype":"error_during_execution","is_error":true}"#;
        assert_eq!(parse_result(error).unwrap_err(), SideCallError::Failed);
        let plain = br#"{"type":"result","subtype":"success","is_error":false,"result":"hi"}"#;
        assert_eq!(parse_result(plain).unwrap_err(), SideCallError::BadOutput);
        assert_eq!(
            parse_result(b"not json").unwrap_err(),
            SideCallError::BadOutput
        );
    }

    #[test]
    fn cursor_side_call_parses_text_and_cleans_up_ephemeral_sessions() {
        let root = std::env::temp_dir().join(format!("ccgui-cursor-sidecall-{}", uuid::Uuid::new_v4()));
        let cursor_home = root.join("cursor-home");
        let side_ws = root.join("side-call");
        std::fs::create_dir_all(&side_ws).unwrap();

        let slug = crate::history::discovery::cursor_encode_project_slug(
            &side_ws.to_string_lossy(),
            true,
        );
        let sid = "ephemeral-sid-1234";
        let chat_dir = cursor_home.join("chats/md5bucket").join(sid);
        let transcript_dir = cursor_home
            .join("projects")
            .join(&slug)
            .join("agent-transcripts")
            .join(sid);
        std::fs::create_dir_all(&chat_dir).unwrap();
        std::fs::create_dir_all(&transcript_dir).unwrap();
        std::fs::write(transcript_dir.join(format!("{sid}.jsonl")), b"{}").unwrap();

        let stream = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({"type":"system","subtype":"init","session_id":sid,"model":"Grok 4.7"}),
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"- **目标与背景**：交接压缩"}]}}),
            serde_json::json!({"type":"result","subtype":"success","is_error":false,"session_id":sid,"result":"- **目标与背景**：交接压缩"})
        );
        let parsed = parse_cursor_text_result_in(stream.as_bytes(), &cursor_home).unwrap();
        assert_eq!(parsed.structured["text"], "- **目标与背景**：交接压缩");
        assert!(!chat_dir.exists(), "chat dir should be removed immediately");
        assert!(
            !transcript_dir.exists(),
            "transcript dir should be removed immediately"
        );

        cleanup_cursor_side_call_workspace(&cursor_home, &side_ws);
        assert!(!cursor_home.join("projects").join(&slug).exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test(start_paused = true)]
    async fn unbounded_timeout_skips_stdout_idle_cutoff() {
        assert!(is_unbounded_timeout(NO_TIMEOUT));
        assert!(bounded_timeout(NO_TIMEOUT).is_none());
        assert_eq!(bounded_timeout(Duration::from_secs(30)), Some(Duration::from_secs(30)));

        let (mut writer, reader) = tokio::io::duplex(256);
        let producer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(900)).await;
            let _ = writer.write_all(b"delayed-ok").await;
        });
        let collected = read_stdout_bounded(reader, 1024, None).await.unwrap();
        producer.await.unwrap();
        assert_eq!(collected, b"delayed-ok");
    }
}
