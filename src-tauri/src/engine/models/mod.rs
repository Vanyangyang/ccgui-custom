//! Per-engine model catalog for the composer's model picker.
//!
//! Only the pi family (pi/omp) exposes a machine-readable catalog. Probe
//! chain, first success wins:
//!   1. `<bin> models --json` — richest shape (selector, display name,
//!      context window); omp-native, older pi may lack it.
//!   2. `<bin> --list-models --no-extensions` — fixed-width table
//!      `provider  model  ctx  max-out  thinking  images`; extensions slow
//!      the probe by ~10x (upstream evidence), so skip their boot.
//!   3. `<bin> --list-models` — bare retry for binaries that reject the flag.
//! Codex ships its catalog inside the binary: `codex debug models` renders
//! it as JSON (the picker's entries are the ones with `visibility: "list"`).
//! Fallback when the probe fails (old binary): the CLI's own config names
//! the active model — top-level `model = "…"` in $CODEX_HOME/config.toml.
//! Claude runs entirely on the CLI's own configuration: the catalog is
//! the built-in aliases `claude --model` resolves (the /model menu's
//! entries) in menu order; the configured default from ~/.claude/settings.json is named
//! in the "default" row's subtitle, and each alias names the concrete model
//! id the CLI binary's embedded registry resolves it to. No
//! relay probe: the /model menu is built into the CLI binary. The app's
//! provider channels never feed
//! it. Kimi keeps its own
//! provider registry — `kimi provider list --json` is the authoritative
//! selector catalog (and, offline, the `[models.*]` tables in
//! $KIMI_CODE_HOME/config.toml — `kimi -m` takes aliases, not relay ids).
//! Grok Build 2 reads its signed-in catalog from `grok models`. Grok 1
//! uses the configured aliases from $GROK_HOME/config.toml. The relay's
//! models_cache.json isn't a catalog of selectors accepted by `-m`.
//! agy probes structured JSON
//! (`agy --output-format json models`), with legacy TSV compatibility and
//! non-authoritative last-success/offline snapshots. OpenCode lists `provider/model` ids via `opencode
//! models` (ANSI table), with a generated fallback catalog when the probe
//! cannot run. Qoder has no list subcommand: its catalog only exists on the
//! ACP session/new result, so a temp-dir handshake probes it on demand and
//! caches the last success. Remaining engines are filled by the frontend
//! from the configured provider channels instead.

mod agy;
mod claude;
mod codex;
mod cursor;
mod grok;
mod kimi;
mod opencode;
mod pi;
mod qoder;
mod wsl;

#[cfg(all(test, windows))]
mod process_tests;

/// Claude launch-time model resolution: picker alias → the custom id its
/// ANTHROPIC_DEFAULT_<FAMILY>_MODEL override maps to (pass-through when
/// unmapped), so the request carries the model the picker displayed even
/// when the CLI build skips its own env remap.
pub(crate) fn resolve_claude_launch_model(selector: &str) -> String {
    claude::resolve_launch_model(selector)
}

pub(crate) fn resolve_claude_discussion_model(selector: &str) -> String {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "claude");
    let bin_path = super::resolve::find_cli_binary("claude", Some(&bin));
    claude::resolve_discussion_model(selector, bin_path.as_deref())
}

pub(crate) fn is_claude_alias(selector: &str) -> bool {
    claude::CLI_ALIASES.iter().any(|(id, _)| *id == selector)
}

use serde::Serialize;

/// Catalog probe budget; with extension boot skipped the call lands in ~1s,
/// this is pure slow-machine headroom.
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Run one catalog probe (`bin args…`) under the shared budget; stdout as
/// lossy UTF-8 on success. `probe` names the subcommand in error messages
/// ("models --json").
pub(super) async fn run_probe(bin: &str, args: &[&str], probe: &str) -> Result<String, String> {
    run_configured_probe(bin, args, probe, |_| {}).await
}

async fn run_configured_probe(
    bin: &str,
    args: &[&str],
    probe: &str,
    configure: impl FnOnce(&mut tokio::process::Command),
) -> Result<String, String> {
    let mut cmd = super::command_for_binary(bin);
    crate::proxy::configure_cursor_command_proxy(&mut cmd);
    configure(&mut cmd);
    for arg in args {
        cmd.arg(arg);
    }
    // Match output()'s stdio defaults while retaining the child for Job assignment.
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    super::hide_console(&mut cmd);
    let child = cmd.spawn().map_err(|e| format!("failed to run {bin}: {e}"))?;
    // Keep descendants owned even if a wrapper exits before its output closes.
    #[cfg(windows)]
    let _job = super::job::assign_kill_on_close(&child);
    let output = tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| format!("{bin} {probe} timed out"))?
        .map_err(|e| format!("failed to run {bin}: {e}"))?;
    if !output.status.success() {
        return Err(format!("{bin} {probe} exited with {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub(super) async fn grok_cli_major(bin: &str) -> Result<Option<u32>, String> {
    let output = run_configured_probe(bin, &["--version"], "--version", |cmd| {
        cmd.env("GROK_DISABLE_AUTOUPDATER", "1");
    })
    .await?;
    Ok(grok::parse_cli_major(&output))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineModel {
    /// Selector accepted by `--model` ("provider/model").
    pub id: String,
    /// Display name when the catalog carries one (JSON probe only).
    pub name: Option<String>,
    /// Secondary line under the name (e.g. "Custom Opus model"), mirroring
    /// the CLI's own /model menu descriptions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub provider: String,
    /// Context window parsed from the table ("131.1K" -> 131_100).
    pub context_window: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCatalog {
    pub models: Vec<EngineModel>,
    /// True when `models` is exactly what the CLI's model flag resolves
    /// (config/registry/binary-derived). A stored pick outside it cannot
    /// run, so the frontend resets it to the leading entry.
    pub authoritative: bool,
    /// True when the catalog was produced for a remote workspace (WSL
    /// distro): the frontend must NOT merge local provider/custom models
    /// into it — only the distro CLI's own list is runnable there.
    #[serde(default)]
    pub remote: bool,
    /// Models whose native Codex catalog advertises Fast (`priority`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub codex_fast_models: Vec<String>,
    /// Models whose native Codex catalog advertises the Ultrafast service tier.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub codex_ultrafast_models: Vec<String>,
}

impl EngineCatalog {
    fn authoritative(models: Vec<EngineModel>) -> Self {
        Self {
            models,
            authoritative: true,
            remote: false,
            codex_fast_models: Vec::new(),
            codex_ultrafast_models: Vec::new(),
        }
    }

    /// Catalog sourced from inside a remote workspace; even when empty it
    /// suppresses the frontend's local-config fallback.
    fn authoritative_remote(models: Vec<EngineModel>) -> Self {
        Self {
            models,
            authoritative: true,
            remote: true,
            codex_fast_models: Vec::new(),
            codex_ultrafast_models: Vec::new(),
        }
    }

    pub(crate) fn supports_codex_service_tier(&self, model: &str, tier: &str) -> bool {
        let models = match tier {
            "priority" => &self.codex_fast_models,
            "ultrafast" => &self.codex_ultrafast_models,
            _ => return false,
        };
        models.iter().any(|id| id == model)
    }
}

#[tauri::command]
pub async fn list_engine_models(
    state: tauri::State<'_, crate::AppState>,
    engine: String,
    workspace: Option<String>,
) -> Result<EngineCatalog, String> {
    // WSL 工作区:模型目录必须来自发行版内的 CLI(探针 bin),不是本机。
    if let Some(ws) = workspace.as_deref() {
        if let Some(transport) =
            crate::engine::wsl_transport::transport_for_workspace(&state.db, ws)
        {
            match engine.as_str() {
                "pi" | "omp" => {
                    return Ok(wsl::pi_family_catalog_remote(engine.as_str(), &transport).await);
                }
                "codex" => {
                    return Ok(wsl::codex_catalog_remote(&transport).await);
                }
                "kimi" => {
                    return Ok(wsl::kimi_catalog_remote(&transport).await);
                }
                "claude" => {
                    return Ok(wsl::claude_catalog_remote(&transport).await);
                }
                // 其余引擎暂无远程 catalog 命令形态(grok/dsh/agy 等
                // 是本机推导):空目录 + remote 旗标,前端不掺本机配置 ——
                // 发行版里的 CLI 用自己配置里的默认模型。
                _ => return Ok(EngineCatalog::authoritative_remote(Vec::new())),
            }
        }
    }
    local_catalog(&engine).await
}

/// Local CLI catalog shared by chat and host features. Remote workspace
/// catalogs must continue to go through `list_engine_models` above.
pub(crate) async fn local_catalog(engine: &str) -> Result<EngineCatalog, String> {
    match engine {
        "codex" => Ok(codex_catalog().await),
        "kimi" => Ok(kimi_catalog().await),
        "grok" => grok_catalog().await,
        "claude" => Ok(claude_catalog()),
        "pi" | "omp" => Ok(pi_family_catalog(engine).await),
        "dsh" => dsh_catalog().await,
        "agy" => Ok(agy_catalog().await),
        "cursor" => Ok(cursor_catalog().await),
        "opencode" => Ok(opencode_catalog().await),
        "qoder" => qoder_catalog("qoder").await,
        "qoder-cn" => qoder_catalog("qoder-cn").await,
        // Unknown engine: no CLI-sourced catalog — the frontend fills the
        // picker from the configured provider channels.
        _ => Ok(EngineCatalog::authoritative(Vec::new())),
    }
}

/// The naming picker lists only Pi models the CLI can authenticate, without
/// merging unauthenticated configuration entries or starting user extensions.
pub(crate) async fn pi_naming_catalog() -> Result<Vec<(EngineModel, bool)>, String> {
    let context = PiNamingContext::load()?;
    let cwd = pi_naming_directory()?;
    let _cleanup = PiNamingDirectory(cwd.clone());
    pi_naming_catalog_for(&context, &cwd, PROBE_TIMEOUT)
        .await
        .map_err(|error| format!("Pi naming catalog: {error:?}"))
}

struct PiNamingDirectory(std::path::PathBuf);

impl Drop for PiNamingDirectory {
    fn drop(&mut self) {
        super::cleanup_staged_files(std::slice::from_ref(&self.0));
    }
}

/// The catalog and request share one channel snapshot. Pi channels support
/// native environment overrides, not the other engines' config documents.
pub(crate) struct PiNamingContext {
    pub bin: String,
    pub env: std::collections::HashMap<String, String>,
}

impl PiNamingContext {
    pub(crate) fn load() -> Result<Self, String> {
        Self::load_for(None)
    }

    pub(crate) fn load_for(provider_id: Option<&str>) -> Result<Self, String> {
        crate::config::ensure_engine_enabled("pi")?;
        let settings = crate::settings::read_settings()?;
        let provider = crate::config::resolve_provider("pi", provider_id)?;
        Ok(Self {
            bin: super::engine_bin(&settings, "pi"),
            env: match provider.as_ref() {
                Some(provider) => pi_naming_channel_env(provider)?,
                None => Default::default(),
            },
        })
    }
}

fn pi_naming_channel_env(
    provider: &serde_json::Value,
) -> Result<std::collections::HashMap<String, String>, String> {
    let unsupported = ["apiKey", "baseUrl", "model", "auth", "config", "models"];
    if unsupported.iter().any(|key| provider.get(*key).is_some())
        || provider.get("settingsConfig").is_some_and(|settings| {
            !settings
                .as_object()
                .is_some_and(|object| object.keys().all(|key| key == "env"))
        })
    {
        return Err("Pi naming cannot apply this channel configuration".into());
    }
    let env = crate::provider_files::channel_env("pi", provider)?;
    // A selected channel whose routing cannot be applied must not run on
    // native credentials instead. Refuse discarded/unsupported env entries.
    for source in [provider.get("env"), provider.pointer("/settingsConfig/env")]
        .into_iter()
        .flatten()
    {
        let source = source
            .as_object()
            .ok_or("Pi channel env must be an object")?;
        if source.iter().any(|(key, value)| {
            !value.is_null()
                && !value.as_str().is_some_and(|s| s.trim().is_empty())
                && !env.contains_key(key)
        }) {
            return Err("Pi naming cannot apply this channel environment".into());
        }
    }
    if env.is_empty() {
        return Err("Pi naming channel has no native environment overrides".into());
    }
    Ok(env)
}

pub(crate) fn pi_naming_directory() -> Result<std::path::PathBuf, String> {
    let cwd = crate::paths::app_home()
        .join("side-call")
        .join(format!("pi-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&cwd).map_err(|_| "Cannot create private Pi naming directory")?;
    Ok(cwd)
}

pub(crate) async fn pi_naming_catalog_for(
    context: &PiNamingContext,
    cwd: &std::path::Path,
    timeout: std::time::Duration,
) -> Result<Vec<(EngineModel, bool)>, super::side_call::SideCallError> {
    let text = run_probe_with_env(
        &context.bin,
        &[
            "--list-models",
            "--no-extensions",
            "--offline",
            "--no-tools",
            "--no-session",
            "--no-skills",
            "--no-prompt-templates",
            "--no-context-files",
            "--no-themes",
            "--no-approve",
        ],
        &context.env,
        cwd,
        timeout.min(PROBE_TIMEOUT),
    )
    .await?;
    Ok(pi::parse_list_models_with_effort(&text))
}

/// Naming-only probes use the same bounded process-tree runner as requests.
/// Ordinary chat model probes retain their existing behavior above.
async fn run_probe_with_env(
    bin: &str,
    args: &[&str],
    env: &std::collections::HashMap<String, String>,
    cwd: &std::path::Path,
    timeout: std::time::Duration,
) -> Result<String, super::side_call::SideCallError> {
    fn parse(
        stdout: &[u8],
    ) -> Result<super::side_call::SideCallOutput, super::side_call::SideCallError> {
        let text =
            std::str::from_utf8(stdout).map_err(|_| super::side_call::SideCallError::BadOutput)?;
        Ok(super::side_call::SideCallOutput {
            structured: serde_json::Value::String(text.into()),
            usage: None,
        })
    }
    let mut command = super::command_for_binary(bin);
    command.args(args).envs(env);
    super::side_call::run_with_parser("pi-models", command, cwd, "", timeout, parse)
        .await
        .map(|result| result.structured.as_str().unwrap_or_default().to_string())
}

/// Use the selected AGY binary for the live catalog; offline fallback never
/// asserts that a saved model has become invalid.
async fn agy_catalog() -> EngineCatalog {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "agy");
    agy::agy_catalog(&bin).await
}

async fn cursor_catalog() -> EngineCatalog {
    cursor::cursor_catalog().await
}

async fn opencode_catalog() -> EngineCatalog {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "opencode");
    opencode::opencode_catalog(&bin).await
}

async fn qoder_catalog(engine: &'static str) -> Result<EngineCatalog, String> {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, engine);
    qoder::qoder_catalog(engine, &bin).await
}

async fn dsh_catalog() -> Result<EngineCatalog, String> {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let origin = crate::dsh_host::configured_origin(&settings);
    let catalog =
        crate::dsh_host::host_call(&origin, "session/modelCatalog", serde_json::json!({}))
            .await
            .map_err(|_| {
                format!("DSH host 未运行（{origin}）。在设置 → DeepSeek Harness 里启动后再试。")
            })?;
    Ok(EngineCatalog::authoritative(flatten_llm_models(
        &catalog,
        catalog.get("default"),
    )))
}

/// `session/modelCatalog` value `{groups: [{id, name, models: [{id, name,
/// description, default}]}], default: {provider, model}}` → flat catalog
/// entries with `provider/model` selector ids. The host's current model
/// (`default`) or the group-marked default leads.
fn flatten_llm_models(
    catalog: &serde_json::Value,
    describe: Option<&serde_json::Value>,
) -> Vec<EngineModel> {
    let current = describe.and_then(|value| {
        let provider = value.get("provider")?.as_str()?.trim();
        let model = value.get("model")?.as_str()?.trim();
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some(format!("{provider}/{model}"))
    });
    let mut models = Vec::new();
    let mut default_id = current;
    for group in catalog
        .get("groups")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        let provider = group
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .trim();
        for model in group
            .get("models")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let model_id = model
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            if provider.is_empty() || model_id.is_empty() {
                continue;
            }
            let id = format!("{provider}/{model_id}");
            if default_id.is_none()
                && model.get("default").and_then(serde_json::Value::as_bool) == Some(true)
            {
                default_id = Some(id.clone());
            }
            models.push(EngineModel {
                id,
                name: model
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty() && *name != model_id)
                    .map(str::to_string),
                description: model
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string),
                provider: provider.to_string(),
                context_window: None,
            });
        }
    }
    // The frontend auto-selects the leading entry when nothing is pinned:
    // make it the host's current (or the catalog's default) model.
    if let Some(default_id) = default_id {
        if let Some(index) = models.iter().position(|model| model.id == default_id) {
            models.rotate_left(index);
        }
    }
    models
}

async fn codex_catalog() -> EngineCatalog {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "codex");
    if let Ok(mut catalog) = codex::run_codex_debug_models(&bin).await {
        if !catalog.models.is_empty() {
            let configured = codex::codex_config_model();
            // The explicit CLI setting overrides its catalog default (e.g.
            // a configured 1M window). max_context_window alone is capability,
            // not the window this request actually uses.
            if let Some(window) = configured.as_ref().and_then(|model| model.context_window) {
                for model in &mut catalog.models {
                    model.context_window = Some(window);
                }
            }
            catalog.models = with_default_first(catalog.models, configured);
            return catalog;
        }
    }
    EngineCatalog::authoritative(codex::codex_config_model().into_iter().collect())
}

async fn kimi_catalog() -> EngineCatalog {
    // The CLI's own registry is ground truth for `-m` aliases; the
    // config's [models.*] tables are the offline equivalent (same alias
    // semantics), then the CLI's configured default as a single-entry
    // fallback. No relay probe: `kimi -m` takes aliases, not raw API ids.
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "kimi");
    if let Ok(models) = kimi::run_kimi_provider_list(&bin).await {
        if !models.is_empty() {
            return EngineCatalog::authoritative(with_default_first(
                models,
                kimi::kimi_default_model(),
            ));
        }
    }
    let local = kimi::kimi_local_models();
    if !local.is_empty() {
        return EngineCatalog::authoritative(local);
    }
    EngineCatalog::authoritative(kimi::kimi_default_model().into_iter().collect())
}

async fn grok_catalog() -> Result<EngineCatalog, String> {
    let local = grok::grok_local_models();
    // Installing a CLI doesn't authorize it in an isolated profile or
    // re-enable a CLI the user has turned off.
    if !crate::development_profile::automatic_integrations_allowed()
        || crate::config::read_config()?
            .section("grok")
            .and_then(|section| section.current.as_deref())
            == Some(crate::config::DISABLED_PROVIDER_ID)
    {
        return Ok(EngineCatalog::authoritative(local));
    }
    let settings = crate::settings::read_settings()?;
    let bin = super::engine_bin(&settings, "grok");
    match grok_cli_major(&bin).await {
        Ok(Some(2..)) => {}
        Ok(_) => return Ok(EngineCatalog::authoritative(local)),
        Err(_) => return Ok(EngineCatalog {
            authoritative: false,
            ..EngineCatalog::authoritative(local)
        }),
    }
    let output = run_configured_probe(&bin, &["models"], "models", |cmd| {
        cmd.env("GROK_DISABLE_AUTOUPDATER", "1");
    })
    .await?;
    let models = grok::parse_live_models(&output)?;
    Ok(EngineCatalog::authoritative(grok::merge_live_models(models, local)))
}

pub(crate) fn claude_catalog() -> EngineCatalog {
    // CLI-sourced, and every entry is something `claude --model`
    // resolves — authoritative, so the frontend resets stale stored
    // picks (e.g. leftovers from the removed channel probe). The binary
    // path feeds the embedded-registry read (alias → concrete model id).
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, "claude");
    let bin_path = super::resolve::find_cli_binary("claude", Some(&bin));
    EngineCatalog::authoritative(claude::claude_models(bin_path.as_deref()))
}

async fn pi_family_catalog(engine: &str) -> EngineCatalog {
    let settings = crate::settings::read_settings().unwrap_or_default();
    let bin = super::engine_bin(&settings, engine);
    let configured = pi::configured_models(engine).unwrap_or_default();
    if let Ok(models) = pi::run_models_json(&bin).await {
        if !models.is_empty() {
            return EngineCatalog::authoritative(pi::merge_configured_models(models, configured));
        }
    }
    // Fresh binaries skip extension boot; old ones fall back to a bare run.
    for extra in [&["--no-extensions"][..], &[][..]] {
        if let Ok(models) = pi::run_list_models(&bin, extra).await {
            if !models.is_empty() {
                return EngineCatalog::authoritative(pi::merge_configured_models(
                    models, configured,
                ));
            }
        }
    }
    // A missing/broken CLI is not an error here: the picker falls back to
    // provider-config models.
    EngineCatalog::authoritative(configured)
}

/// Top-level `key = "…"` only: stop at the first `[table]` header so a
/// same-named key inside a table never leaks in. Handles both TOML string
/// quote styles and trailing comments; a full TOML parse is overkill for
/// one scalar.
fn parse_top_level_toml_string(content: &str, key: &str) -> Option<String> {
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let value = value.trim_start();
        for quote in ['"', '\''] {
            if let Some(rest) = value.strip_prefix(quote) {
                if let Some(end) = rest.find(quote) {
                    let model = rest[..end].trim();
                    if !model.is_empty() {
                        return Some(model.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Single-entry catalog from one top-level TOML string key in
/// `<home>/config.toml` (codex `model`, kimi `default_model`).
pub(super) fn config_toml_model(
    home: &std::path::Path,
    key: &str,
    provider: &str,
) -> Option<EngineModel> {
    let content = std::fs::read_to_string(home.join("config.toml")).ok()?;
    let id = parse_top_level_toml_string(&content, key)?;
    Some(EngineModel {
        id,
        name: None,
        description: None,
        provider: provider.to_string(),
        context_window: None,
    })
}

/// Which entry keys feed each EngineModel field — the alias-table skeleton
/// is shared by grok and kimi, only these key names differ.
pub(super) struct AliasFields {
    /// First string-valued key wins; a label equal to the alias is dropped.
    pub name_keys: &'static [&'static str],
    pub context_keys: &'static [&'static str],
    /// Per-entry provider override; absent → the engine default.
    pub provider_key: Option<&'static str>,
}

/// `[<table>."<alias>"]` TOML tables → catalog entries, sorted by alias.
/// Callers extract the default first (their key shapes differ) and promote
/// it with `promote_default`.
pub(super) fn alias_table_catalog(
    root: &toml::Value,
    table: &str,
    default_provider: &str,
    fields: &AliasFields,
) -> Vec<EngineModel> {
    let mut models: Vec<EngineModel> = root
        .get(table)
        .and_then(toml::Value::as_table)
        .map(|table| {
            table
                .iter()
                .map(|(alias, entry)| {
                    let name = fields
                        .name_keys
                        .iter()
                        .find_map(|key| entry.get(key).and_then(toml::Value::as_str))
                        .map(str::trim)
                        .filter(|n| !n.is_empty() && *n != alias.as_str())
                        .map(str::to_string);
                    let provider = fields
                        .provider_key
                        .and_then(|key| entry.get(key).and_then(toml::Value::as_str))
                        .unwrap_or(default_provider)
                        .to_string();
                    let context_window = fields
                        .context_keys
                        .iter()
                        .find_map(|key| entry.get(key).and_then(toml::Value::as_integer))
                        .and_then(|n| u64::try_from(n).ok());
                    EngineModel {
                        id: alias.clone(),
                        name,
                        description: None,
                        provider,
                        context_window,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models
}

/// Move the entry matching `default` to the front (in-place no-op when the
/// default is unknown or unlisted).
pub(super) fn promote_default(models: &mut Vec<EngineModel>, default: Option<&str>) {
    if let Some(default) = default {
        if let Some(index) = models.iter().position(|m| m.id == default) {
            let entry = models.remove(index);
            models.insert(0, entry);
        }
    }
}

/// The frontend auto-selects the first catalog entry when the user has no
/// stored pick, so the CLI's effective default leads: moved to the front
/// when already listed, prepended when the catalog doesn't name it.
pub(super) fn with_default_first(
    models: Vec<EngineModel>,
    default: Option<EngineModel>,
) -> Vec<EngineModel> {
    let Some(default) = default else {
        return models;
    };
    let mut models = models;
    match models.iter().position(|m| m.id == default.id) {
        Some(0) => models,
        Some(i) => {
            let entry = models.remove(i);
            models.insert(0, entry);
            models
        }
        None => {
            models.insert(0, default);
            models
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_naming_channel_applies_only_native_env_and_refuses_unroutable_channels() {
        let provider = serde_json::json!({"name":"fixture","settingsConfig":{"env":{"PI_CODING_AGENT_DIR":"fixture-home","OPENAI_API_KEY":"fixture-key"}},"env":{"XAI_API_KEY":"fixture-other-key"}});
        let env = pi_naming_channel_env(&provider).unwrap();
        assert_eq!(
            env.get("PI_CODING_AGENT_DIR").map(String::as_str),
            Some("fixture-home")
        );
        assert_eq!(
            env.get("OPENAI_API_KEY").map(String::as_str),
            Some("fixture-key")
        );
        assert_eq!(
            env.get("XAI_API_KEY").map(String::as_str),
            Some("fixture-other-key")
        );
        for provider in [
            serde_json::json!({"name":"empty"}),
            serde_json::json!({"apiKey":"fixture-key","baseUrl":"https://fixture.invalid"}),
            serde_json::json!({"settingsConfig":{"config":"native document"}}),
            serde_json::json!({"settingsConfig":{"env":[]}}),
            serde_json::json!({"env":{"OPENAI_API_KEY":{}}}),
            serde_json::json!({"env":{"OPENAI_API_KEY":"fixture-key","NODE_OPTIONS":"fixture-loader"}}),
        ] {
            assert!(pi_naming_channel_env(&provider).is_err());
        }
    }

    #[test]
    fn private_pi_naming_directory_is_removed_when_its_guard_drops() {
        let cwd = std::env::temp_dir().join(format!("ccgui-pi-naming-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&cwd).unwrap();
        {
            let _guard = PiNamingDirectory(cwd.clone());
            std::fs::write(cwd.join("fixture"), "test").unwrap();
        }
        assert!(!cwd.exists());
    }

    // Spawn the test binary as a CLI fixture. The harness diagnostics are
    // deliberately mixed with its table, just like Pi's empty-auth message.
    #[test]
    fn fake_pi_models_process() {
        let Ok(mode) = std::env::var("CCGUI_PI_PROBE_FIXTURE") else {
            return;
        };
        if mode == "hang" {
            std::thread::sleep(std::time::Duration::from_secs(10));
            return;
        }
        use std::io::Read;
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        assert!(input.is_empty());
        if mode == "empty" {
            println!(
                "No models available. Use /login to log into a provider via OAuth or API key. See:"
            );
        } else {
            let model = std::env::var("CCGUI_PI_CHANNEL_MODEL").unwrap();
            println!("fixture {model} 128K 8K yes no");
        }
    }

    #[tokio::test]
    async fn naming_probe_uses_channel_env_and_empty_catalog_stays_empty() {
        let cwd = std::env::temp_dir().join(format!("ccgui-pi-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&cwd).unwrap();
        let _guard = PiNamingDirectory(cwd.clone());
        let bin = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let args = [
            "--exact",
            "engine::models::tests::fake_pi_models_process",
            "--nocapture",
        ];
        for mode in ["table", "empty"] {
            let env = std::collections::HashMap::from([
                ("CCGUI_PI_PROBE_FIXTURE".into(), mode.into()),
                ("CCGUI_PI_CHANNEL_MODEL".into(), "channel-model".into()),
            ]);
            let output =
                run_probe_with_env(&bin, &args, &env, &cwd, std::time::Duration::from_secs(5))
                    .await
                    .unwrap();
            let models = pi::parse_list_models_with_effort(&output);
            if mode == "empty" {
                assert!(models.is_empty());
            } else {
                assert_eq!(models.len(), 1);
                assert_eq!(models[0].0.id, "fixture/channel-model");
                assert!(models[0].1);
            }
        }
    }

    #[tokio::test]
    async fn naming_probe_enforces_its_budget() {
        let cwd =
            std::env::temp_dir().join(format!("ccgui-pi-probe-timeout-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&cwd).unwrap();
        let _guard = PiNamingDirectory(cwd.clone());
        let bin = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let env =
            std::collections::HashMap::from([("CCGUI_PI_PROBE_FIXTURE".into(), "hang".into())]);
        let result = run_probe_with_env(
            &bin,
            &[
                "--exact",
                "engine::models::tests::fake_pi_models_process",
                "--nocapture",
            ],
            &env,
            &cwd,
            std::time::Duration::from_millis(100),
        )
        .await;
        assert!(matches!(
            result,
            Err(super::super::side_call::SideCallError::Timeout)
        ));
    }

    #[test]
    fn top_level_model_stops_at_first_table() {
        let toml = "\
model_provider = \"OpenAI\"
model = \"gpt-5.6-sol\"   # active
review_model = 'gpt-5.6-mini'

[model_providers.OpenAI]
model = \"must-not-leak\"
";
        assert_eq!(
            parse_top_level_toml_string(toml, "model"),
            Some("gpt-5.6-sol".to_string())
        );
        assert_eq!(
            parse_top_level_toml_string("[features]\nmodel = \"x\"", "model"),
            None
        );
        assert_eq!(parse_top_level_toml_string("model = ''", "model"), None);
    }

    #[test]
    fn default_entry_leads_the_catalog() {
        let listed = vec![
            EngineModel {
                id: "a".to_string(),
                name: None,
                description: None,
                provider: "p".to_string(),
                context_window: None,
            },
            EngineModel {
                id: "b".to_string(),
                name: None,
                description: None,
                provider: "p".to_string(),
                context_window: None,
            },
        ];
        let default = || EngineModel {
            id: "b".to_string(),
            name: None,
            description: None,
            provider: "p".to_string(),
            context_window: None,
        };
        let ids: Vec<String> = with_default_first(listed.clone(), Some(default()))
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["b", "a"]);
        // Absent from the catalog: prepended, not dropped.
        let absent = EngineModel {
            id: "z".to_string(),
            name: None,
            description: None,
            provider: "p".to_string(),
            context_window: None,
        };
        let ids: Vec<String> = with_default_first(listed.clone(), Some(absent))
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["z", "a", "b"]);
        // No default known: order untouched.
        let ids: Vec<String> = with_default_first(listed, None)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["a", "b"]);
    }
}
