use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Catalog discovery for the composer's `/` picker (ported from
/// desktop-cc-gui's claude_commands.rs, extended past the two Claude
/// scopes to the global skill roots of the other CLIs the app drives:
/// Codex, the cross-agent `~/.agents`, Codex plugins, Cursor, and
/// Antigravity CLI). Two entry kinds share the one trigger and stay
/// distinct via `kind`:
///
/// - commands: `.claude/commands/**/*.md` (plus engine-advertised commands
///   such as AGY ACP `available_commands_update`) — the CLI expands
///   `/name args` itself when the prompt is sent;
/// - skills: `skills/<name>/SKILL.md` under each scanned root — likewise
///   invoked as `/name` by the CLI.
///
/// Markdown stays on disk; only the metadata the menu renders crosses IPC.

/// What a `/` picker entry is: a custom slash command (markdown under
/// `commands/`) or a skill (a `SKILL.md` directory under `skills/`). The
/// two are never interchangeable in the menu — icons, badges and section
/// grouping key off this field.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum SlashEntryKind {
    Command,
    Skill,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommandEntry {
    /// Slash-less name; commands join directory segments with `:`
    /// (`.claude/commands/aimax/plan.md` → `aimax:plan`), skills use the
    /// SKILL.md directory name.
    pub name: String,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
    /// "workspace" (project `.claude/`), "global" (CLI home), "plugin", or
    /// "engine" (runtime commands advertised by the engine, e.g. AGY ACP).
    pub source: String,
    pub kind: SlashEntryKind,
    /// Optional engine scope (e.g. `"agy"`). `None` means shared across engines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

/// Cold-start fallback for Antigravity CLI native slash commands observed in
/// `agy acp --stdio` `available_commands_update`. Used only when AGY is
/// installed locally and no live ACP snapshot has been cached yet.
const AGY_BUILTIN_SLASH_COMMANDS_FALLBACK: &[(&str, &str)] = &[
    ("boost", "Invoke the Boost multi-agent orchestrator for complex tasks."),
    ("browser", "Invoke a browser agent for web tasks."),
    (
        "compact",
        "Compact the conversation now (summarize history to free up the context window).",
    ),
    ("goal", "Run until the specified goal is completely finished."),
    ("grill-me", "Interview me to align on a plan."),
    (
        "learn",
        "Reflect on recent successes or corrections to capture reusable skills or rules.",
    ),
    ("plan", "Plan carefully before executing a task."),
    (
        "schedule",
        "Run an instruction on a recurring schedule or as a one-time timer.",
    ),
    (
        "swarm",
        "(Preview & Quota Heavy) Run a swarm of parallel agents collaborating on a shared message board.",
    ),
    (
        "teamwork",
        "Invoke a team of agents to autonomously tackle large projects.",
    ),
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AgyAcpCommandEntry {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    argument_hint: Option<String>,
}

struct ParsedFrontmatter {
    name: Option<String>,
    description: Option<String>,
    argument_hint: Option<String>,
    disable_slash_command: bool,
}

#[derive(Clone, Copy)]
enum BlockField {
    Description,
    ArgumentHint,
}

fn is_yaml_block_scalar(value: &str) -> bool {
    let trimmed = value.trim();
    let Some(rest) = trimmed
        .strip_prefix('>')
        .or_else(|| trimmed.strip_prefix('|'))
    else {
        return false;
    };
    rest.chars()
        .all(|ch| matches!(ch, '-' | '+' | '1'..='9'))
}

fn parse_bool_meta(value: &str) -> Option<bool> {
    match sanitize_meta_value(value)?.to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub(crate) fn sanitize_meta_value(value: &str) -> Option<String> {
    let mut val = value.trim().to_string();
    if val.len() >= 2 {
        let bytes = val.as_bytes();
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            val = val[1..val.len().saturating_sub(1)].to_string();
        }
    }
    let trimmed = val.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn parse_meta_line(
    line: &str,
    description: &mut Option<String>,
    argument_hint: &mut Option<String>,
) {
    let Some((key, value)) = line.split_once(':') else {
        return;
    };
    let key = key.trim().to_ascii_lowercase();
    let value = sanitize_meta_value(value);
    match key.as_str() {
        "description" => {
            if let Some(value) = value {
                *description = Some(value);
            }
        }
        "argument-hint" | "argument_hint" | "argumenthint" => {
            if let Some(value) = value {
                *argument_hint = Some(value);
            }
        }
        _ => {}
    }
}

/// YAML-ish frontmatter between `---` fences. Only the fields the menu
/// renders are read; supports single-line values and indented YAML block
/// scalars (`>`, `>-`, `|`, `|-`) plus slash-visibility flags.
/// Unterminated frontmatter means the file has none.
fn parse_command_frontmatter(content: &str) -> ParsedFrontmatter {
    let empty = || ParsedFrontmatter {
        name: None,
        description: None,
        argument_hint: None,
        disable_slash_command: false,
    };
    let mut segments = content.split_inclusive('\n');
    let Some(first_segment) = segments.next() else {
        return empty();
    };
    if first_segment.trim_end_matches(['\r', '\n']).trim() != "---" {
        return empty();
    }
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut argument_hint: Option<String> = None;
    let mut disable_slash_command = false;
    let mut block_field: Option<BlockField> = None;
    let mut block_lines: Vec<String> = Vec::new();

    let flush_block = |field: &mut Option<BlockField>,
                       lines: &mut Vec<String>,
                       description: &mut Option<String>,
                       argument_hint: &mut Option<String>| {
        let Some(target) = field.take() else {
            return;
        };
        let joined = lines
            .drain(..)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(value) = sanitize_meta_value(&joined) {
            match target {
                BlockField::Description => *description = Some(value),
                BlockField::ArgumentHint => *argument_hint = Some(value),
            }
        }
    };

    for segment in segments {
        let line = segment.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim();
        if trimmed == "---" {
            flush_block(
                &mut block_field,
                &mut block_lines,
                &mut description,
                &mut argument_hint,
            );
            return ParsedFrontmatter {
                name,
                description,
                argument_hint,
                disable_slash_command,
            };
        }
        let is_indented = line.starts_with(' ') || line.starts_with('\t');
        if block_field.is_some() {
            if trimmed.is_empty() {
                continue;
            }
            if is_indented {
                block_lines.push(trimmed.to_string());
                continue;
            }
            flush_block(
                &mut block_field,
                &mut block_lines,
                &mut description,
                &mut argument_hint,
            );
        }
        if trimmed.is_empty() || trimmed.starts_with('#') || is_indented {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "name" => {
                if let Some(value) = sanitize_meta_value(value) {
                    name = Some(value);
                }
            }
            "description" => {
                if is_yaml_block_scalar(value) {
                    block_field = Some(BlockField::Description);
                    block_lines.clear();
                } else if let Some(value) = sanitize_meta_value(value) {
                    description = Some(value);
                }
            }
            "argument-hint" | "argument_hint" | "argumenthint" => {
                if is_yaml_block_scalar(value) {
                    block_field = Some(BlockField::ArgumentHint);
                    block_lines.clear();
                } else if let Some(value) = sanitize_meta_value(value) {
                    argument_hint = Some(value);
                }
            }
            "disable-slash-command" | "disable_slash_command" => {
                if parse_bool_meta(value) == Some(true) {
                    disable_slash_command = true;
                }
            }
            "user-invocable" | "user_invocable" => {
                if parse_bool_meta(value) == Some(false) {
                    disable_slash_command = true;
                }
            }
            _ => {}
        }
    }
    empty()
}

/// Path-derived command name: workspace-relative segments join with `:`,
/// the file stem is the last segment, README files are documentation, not
/// commands.
fn derive_command_name(path: &Path, root: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts: Vec<String> = relative
        .components()
        .filter_map(|component| {
            component
                .as_os_str()
                .to_str()
                .map(|value| value.to_string())
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let file_name = parts.pop()?;
    let stem = Path::new(&file_name)
        .file_stem()
        .and_then(|value| value.to_str())?;
    if stem.eq_ignore_ascii_case("readme") {
        return None;
    }
    parts.push(stem.to_string());
    Some(parts.join(":"))
}

fn discover_commands_in(dir: &Path, root: &Path, source: &str) -> Vec<SlashCommandEntry> {
    let mut out: Vec<SlashCommandEntry> = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = std::fs::metadata(&path)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        if is_dir {
            out.extend(discover_commands_in(&path, root, source));
            continue;
        }
        let is_md = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("md"))
            .unwrap_or(false);
        if !is_md {
            continue;
        }
        if path
            .file_stem()
            .and_then(|value| value.to_str())
            .map(|stem| stem.eq_ignore_ascii_case("readme"))
            .unwrap_or(false)
        {
            continue;
        }
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(_) => continue,
        };
        let fm = parse_command_frontmatter(&content);
        if fm.disable_slash_command {
            continue;
        }
        let resolved = fm.name.or_else(|| derive_command_name(&path, root));
        let Some(resolved) = resolved else {
            continue;
        };
        let normalized = resolved.trim().trim_start_matches('/').to_string();
        if normalized.is_empty() {
            continue;
        }
        out.push(SlashCommandEntry {
            name: normalized,
            description: fm.description,
            argument_hint: fm.argument_hint,
            source: source.to_string(),
            kind: SlashEntryKind::Command,
            engine: None,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Merge source lists in priority order: the first source defining a
/// (lowercase) name wins, so workspace entries shadow global ones. Applied
/// per kind — a command and a skill may share a name without shadowing
/// each other.
fn merge_entries_by_priority(sources: Vec<Vec<SlashCommandEntry>>) -> Vec<SlashCommandEntry> {
    let mut merged: Vec<SlashCommandEntry> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for source in sources {
        for entry in source {
            if seen_names.insert(entry.name.to_ascii_lowercase()) {
                merged.push(entry);
            }
        }
    }
    merged.sort_by(|a, b| a.name.cmp(&b.name));
    merged
}

/// Command directories in priority order: the workspace's `.claude/commands`
/// first, then the CLI config home's `commands` (honors CLAUDE_CONFIG_DIR —
/// the same root the history scanner reads).
fn commands_dirs(workspace_root: &Path) -> Vec<(PathBuf, &'static str)> {
    let mut dirs: Vec<(PathBuf, &'static str)> = Vec::new();
    let workspace_dir = workspace_root.join(".claude").join("commands");
    if workspace_dir.is_dir() {
        dirs.push((workspace_dir, "workspace"));
    }
    let global_dir =
        crate::engine::engine_home(Some("CLAUDE_CONFIG_DIR"), ".claude").join("commands");
    if global_dir.is_dir() {
        dirs.push((global_dir, "global"));
    }
    dirs
}

/// Skill directories in priority order: the workspace's `.claude/skills`
/// first, then the global homes of every CLI the picker can drive —
/// Claude (`$CLAUDE_CONFIG_DIR/skills`), Codex (`$CODEX_HOME/skills` plus
/// its built-in `.system` tree), the cross-agent `~/.agents/skills`, and
/// Codex plugin-bundled skills under `$CODEX_HOME/plugins/cache`. `is_dir`
/// follows symlinks, so cc-switch-managed links inside these roots resolve.
fn skills_dirs(workspace_root: &Path) -> Vec<(PathBuf, &'static str)> {
    let mut dirs: Vec<(PathBuf, &'static str)> = Vec::new();
    let _ = crate::creator_skill::sync_self_update_skill_for_workspace(None, workspace_root);
    for workspace_dir in [
        workspace_root.join(".claude").join("skills"),
        workspace_root.join(".agents").join("skills"),
    ]
    .into_iter()
    .chain(crate::creator_skill::workspace_self_update_skill_roots(workspace_root))
    {
        if workspace_dir.is_dir() && !dirs.iter().any(|(existing, _)| existing == &workspace_dir) {
            dirs.push((workspace_dir, "workspace"));
        }
    }
    let claude_global =
        crate::engine::engine_home(Some("CLAUDE_CONFIG_DIR"), ".claude").join("skills");
    if claude_global.is_dir() {
        dirs.push((claude_global, "global"));
    }
    let codex_home = crate::engine::codex_home();
    let codex_skills = codex_home.join("skills");
    // `.system` holds Codex's built-in skills one level deeper than the
    // personal ones; both are global scope.
    for dir in [codex_skills, codex_home.join("skills").join(".system")] {
        if dir.is_dir() {
            dirs.push((dir, "global"));
        }
    }
    let agents_dir = crate::engine::engine_home(None, ".agents").join("skills");
    if agents_dir.is_dir() {
        dirs.push((agents_dir, "global"));
    }
    let cursor_dir = crate::engine::cursor::cursor_home().join("skills");
    if cursor_dir.is_dir() {
        dirs.push((cursor_dir, "global"));
    }
    dirs.extend(codex_plugin_skills_dirs(&codex_home));
    dirs
}

/// Read `[plugins]` in `$CODEX_HOME/config.toml` and collect plugin IDs
/// explicitly marked `enabled = false`. Missing/unreadable configs leave the
/// set empty so existing cache layouts stay discoverable.
fn disabled_codex_plugins(codex_home: &Path) -> HashSet<String> {
    let mut disabled = HashSet::new();
    let Ok(content) = std::fs::read_to_string(codex_home.join("config.toml")) else {
        return disabled;
    };
    let Ok(parsed) = content.parse::<toml::Value>() else {
        return disabled;
    };
    let Some(plugins) = parsed.get("plugins").and_then(toml::Value::as_table) else {
        return disabled;
    };
    for (plugin_id, value) in plugins {
        if value
            .as_table()
            .and_then(|table| table.get("enabled"))
            .and_then(toml::Value::as_bool)
            == Some(false)
        {
            disabled.insert(plugin_id.to_ascii_lowercase());
        }
    }
    disabled
}

fn is_disabled_codex_plugin_skills_dir(
    cache_root: &Path,
    skills_dir: &Path,
    disabled: &HashSet<String>,
) -> bool {
    if disabled.is_empty() {
        return false;
    }
    let Ok(rel) = skills_dir.strip_prefix(cache_root) else {
        return false;
    };
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(str::to_ascii_lowercase))
        .collect();
    match parts.as_slice() {
        [plugin, _version, skills] if skills == "skills" => disabled.contains(plugin),
        [marketplace, plugin, _version, skills] if skills == "skills" => {
            disabled.contains(&format!("{plugin}@{marketplace}")) || disabled.contains(plugin)
        }
        _ => false,
    }
}

/// Codex plugin skills: each plugin ships a `skills/` directory inside its
/// version dir under `plugins/cache`, and the nesting between `cache` and
/// the version dir isn't fixed — walk the tree (bounded) and collect every
/// `skills` directory found, excluding plugins explicitly disabled in
/// `$CODEX_HOME/config.toml`. Shared with the Skills hub page so the two
/// surfaces never disagree about which plugin skills exist.
pub(crate) fn codex_plugin_skills_dirs(codex_home: &Path) -> Vec<(PathBuf, &'static str)> {
    let cache = codex_home.join("plugins").join("cache");
    let disabled = disabled_codex_plugins(codex_home);
    let mut out: Vec<(PathBuf, &'static str)> = Vec::new();
    let mut stack = vec![(cache.clone(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 8 {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_dir = std::fs::metadata(&path)
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            if !is_dir {
                continue;
            }
            if entry.file_name() == "skills" {
                if !is_disabled_codex_plugin_skills_dir(&cache, &path, &disabled) {
                    out.push((path, "plugin"));
                }
            } else {
                stack.push((path, depth + 1));
            }
        }
    }
    out.sort();
    out
}

/// Discover skills directly under a skills dir: each child directory with
/// a `SKILL.md` is one skill. Name comes from the frontmatter `name:`
/// override, else the directory name; description from frontmatter. Skills
/// take no argument hint — the CLI resolves the body itself.
fn discover_skills_in(dir: &Path, source: &str) -> Vec<SlashCommandEntry> {
    let mut out: Vec<SlashCommandEntry> = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let skill_dir = entry.path();
        let is_dir = std::fs::metadata(&skill_dir)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        if !is_dir {
            continue;
        }
        let manifest = skill_dir.join("SKILL.md");
        let content = match std::fs::read_to_string(&manifest) {
            Ok(content) => content,
            Err(_) => continue,
        };
        let fm = parse_command_frontmatter(&content);
        if fm.disable_slash_command {
            continue;
        }
        let resolved = fm.name.or_else(|| {
            skill_dir
                .file_name()
                .and_then(|value| value.to_str())
                .map(|value| value.to_string())
        });
        let Some(resolved) = resolved else {
            continue;
        };
        let normalized = resolved.trim().trim_start_matches('/').to_string();
        if normalized.is_empty() {
            continue;
        }
        out.push(SlashCommandEntry {
            name: normalized,
            description: fm.description,
            argument_hint: None,
            source: source.to_string(),
            kind: SlashEntryKind::Skill,
            engine: None,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn agy_acp_commands_cache_path() -> PathBuf {
    crate::paths::app_home()
        .join("cache")
        .join("agy-acp-commands.json")
}

fn parse_available_commands_update(update: &serde_json::Value) -> Option<Vec<AgyAcpCommandEntry>> {
    if update.get("sessionUpdate").and_then(|v| v.as_str()) != Some("available_commands_update") {
        return None;
    }
    let items = update.get("availableCommands").and_then(|v| v.as_array())?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut parsed: Vec<AgyAcpCommandEntry> = Vec::new();
    for item in items {
        let Some(raw_name) = item.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = raw_name.trim().trim_start_matches('/').to_string();
        if name.is_empty() || !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let description = item
            .get("description")
            .and_then(|v| v.as_str())
            .and_then(sanitize_meta_value);
        let argument_hint = item
            .pointer("/input/hint")
            .or_else(|| item.get("argumentHint"))
            .or_else(|| item.get("argument_hint"))
            .and_then(|v| v.as_str())
            .and_then(sanitize_meta_value);
        parsed.push(AgyAcpCommandEntry {
            name,
            description,
            argument_hint,
        });
    }
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

/// Persist live Antigravity ACP `available_commands_update` entries so both the
/// GUI process and ephemeral `task-worker` processes share the latest catalog.
pub(crate) fn record_agy_acp_commands_from_update(update: &serde_json::Value) {
    let _ = record_agy_acp_commands_to_path(update, &agy_acp_commands_cache_path());
}

fn record_agy_acp_commands_to_path(update: &serde_json::Value, path: &Path) -> bool {
    let Some(entries) = parse_available_commands_update(update) else {
        return false;
    };
    let Ok(bytes) = serde_json::to_vec_pretty(&entries) else {
        return false;
    };
    if std::fs::read(path).ok().as_deref() == Some(bytes.as_slice()) {
        return false;
    }
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let tmp = path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    if std::fs::write(&tmp, &bytes).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    let renamed = std::fs::rename(&tmp, path).or_else(|_| {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path)
    });
    if renamed.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

fn load_agy_acp_commands_from_path(path: &Path) -> Option<Vec<AgyAcpCommandEntry>> {
    let bytes = std::fs::read(path).ok()?;
    let entries: Vec<AgyAcpCommandEntry> = serde_json::from_slice(&bytes).ok()?;
    if entries.is_empty() {
        None
    } else {
        Some(entries)
    }
}

fn agy_fallback_commands() -> Vec<AgyAcpCommandEntry> {
    AGY_BUILTIN_SLASH_COMMANDS_FALLBACK
        .iter()
        .map(|(name, desc)| AgyAcpCommandEntry {
            name: (*name).to_string(),
            description: Some((*desc).to_string()),
            argument_hint: None,
        })
        .collect()
}

/// Discover Antigravity CLI (AGY) scoped slash entries:
/// - user skills under `$ANTIGRAVITY_HOME/skills`
/// - built-in skills under `$ANTIGRAVITY_HOME/builtin/skills` (e.g. `swarm`),
///   filtered by frontmatter `disable-slash-command` and, once live ACP data
///   is cached, narrowed to commands AGY actually advertises on CLI surface
/// - native AGY slash commands from the cached ACP `available_commands_update`
///   (falling back to the known built-in set before the first live turn),
///   excluding entries already present as skills.
fn discover_agy_entries(
    existing_skill_names: &HashSet<String>,
    agy_home: &Path,
    cache_path: &Path,
) -> (Vec<SlashCommandEntry>, Vec<SlashCommandEntry>) {
    let cached_acp = load_agy_acp_commands_from_path(cache_path);
    if !agy_home.is_dir() && cached_acp.is_none() {
        return (Vec::new(), Vec::new());
    }

    let acp_names: Option<HashSet<String>> = cached_acp.as_ref().map(|items| {
        items
            .iter()
            .map(|item| item.name.to_ascii_lowercase())
            .collect()
    });

    let mut skill_sources: Vec<Vec<SlashCommandEntry>> = Vec::new();
    let user_skills_dir = agy_home.join("skills");
    if user_skills_dir.is_dir() {
        skill_sources.push(discover_skills_in(&user_skills_dir, "global"));
    }
    let builtin_skills_dir = agy_home.join("builtin").join("skills");
    if builtin_skills_dir.is_dir() {
        let mut builtin_skills = discover_skills_in(&builtin_skills_dir, "global");
        if let Some(allowed) = &acp_names {
            builtin_skills.retain(|entry| allowed.contains(&entry.name.to_ascii_lowercase()));
        }
        skill_sources.push(builtin_skills);
    }

    let mut agy_skills: Vec<SlashCommandEntry> = merge_entries_by_priority(skill_sources)
        .into_iter()
        .filter(|entry| !existing_skill_names.contains(&entry.name.to_ascii_lowercase()))
        .map(|mut entry| {
            entry.engine = Some("agy".to_string());
            entry
        })
        .collect();
    agy_skills.sort_by(|a, b| a.name.cmp(&b.name));

    let mut all_skill_names: HashSet<String> = existing_skill_names.clone();
    for skill in &agy_skills {
        all_skill_names.insert(skill.name.to_ascii_lowercase());
    }

    let acp_commands = cached_acp.unwrap_or_else(|| {
        if agy_home.is_dir() {
            agy_fallback_commands()
        } else {
            Vec::new()
        }
    });
    let mut agy_commands: Vec<SlashCommandEntry> = acp_commands
        .into_iter()
        .filter(|entry| !all_skill_names.contains(&entry.name.to_ascii_lowercase()))
        .map(|entry| SlashCommandEntry {
            name: entry.name,
            description: entry.description,
            argument_hint: entry.argument_hint,
            source: "engine".to_string(),
            kind: SlashEntryKind::Command,
            engine: Some("agy".to_string()),
        })
        .collect();
    agy_commands.sort_by(|a, b| a.name.cmp(&b.name));

    (agy_commands, agy_skills)
}

fn list_slash_commands_blocking(
    db: &crate::db::Db,
    path: &str,
) -> Result<Vec<SlashCommandEntry>, String> {
    let root = crate::files::ensure_allowed(path, db)?;
    let command_sources = commands_dirs(&root)
        .iter()
        .map(|(dir, source)| discover_commands_in(dir, dir, source))
        .collect();
    let skill_sources = skills_dirs(&root)
        .iter()
        .map(|(dir, source)| discover_skills_in(dir, source))
        .collect();
    // Commands first, skills after: the menu groups by kind in catalog
    // order, and per-kind merging keeps a same-named command and skill
    // from shadowing each other.
    let mut commands = merge_entries_by_priority(command_sources);
    let mut skills = merge_entries_by_priority(skill_sources);
    let existing_skill_names: HashSet<String> = skills
        .iter()
        .map(|entry| entry.name.to_ascii_lowercase())
        .collect();
    let (agy_commands, agy_skills) = discover_agy_entries(
        &existing_skill_names,
        &crate::engine::agy::agy_home(),
        &agy_acp_commands_cache_path(),
    );
    commands.extend(agy_commands);
    commands.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.engine.cmp(&b.engine)));
    skills.extend(agy_skills);
    skills.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.engine.cmp(&b.engine)));

    let mut merged = commands;
    merged.extend(skills);
    Ok(merged)
}

#[tauri::command]
pub async fn list_slash_commands(
    db: tauri::State<'_, Arc<crate::db::Db>>,
    path: String,
) -> Result<Vec<SlashCommandEntry>, String> {
    let db = Arc::clone(db.inner());
    tauri::async_runtime::spawn_blocking(move || list_slash_commands_blocking(&db, &path))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ccgui-slash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn derives_namespaced_names_from_directories() {
        let root = scratch_dir("derive");
        let nested = root.join("aimax");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("plan.md"), "# Plan\n").unwrap();
        fs::write(root.join("commit.md"), "# Commit\n").unwrap();
        fs::write(root.join("README.md"), "docs, not a command").unwrap();
        fs::write(root.join("notes.txt"), "not markdown").unwrap();

        let entries = discover_commands_in(&root, &root, "workspace");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["aimax:plan", "commit"]);
    }

    #[test]
    fn frontmatter_overrides_name_and_carries_description() {
        let root = scratch_dir("frontmatter");
        fs::write(
            root.join("x.md"),
            "---\nname: custom:run\ndescription: \"运行流程\"\nargument-hint: [target]\n---\nbody\n",
        )
        .unwrap();
        let entries = discover_commands_in(&root, &root, "global");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "custom:run");
        assert_eq!(entries[0].description.as_deref(), Some("运行流程"));
        assert_eq!(entries[0].argument_hint.as_deref(), Some("[target]"));
    }

    #[test]
    fn frontmatter_parses_yaml_block_scalars_and_skips_disabled_skills() {
        let root = scratch_dir("yaml-block");
        let swarm = root.join("native_swarm");
        fs::create_dir_all(&swarm).unwrap();
        fs::write(
            swarm.join("SKILL.md"),
            "---\nname: swarm\ndescription: >-\n  (Preview & Quota Heavy) Run a swarm:\n  several agents working in parallel.\nmetadata:\n  icon: hub\n---\nbody\n",
        )
        .unwrap();
        let monitor = root.join("swarm_monitor");
        fs::create_dir_all(&monitor).unwrap();
        fs::write(
            monitor.join("SKILL.md"),
            "---\nname: swarm_monitor\ndescription: >-\n  Internal monitor.\ndisable-slash-command: true\n---\nbody\n",
        )
        .unwrap();
        let hidden = root.join("hidden_skill");
        fs::create_dir_all(&hidden).unwrap();
        fs::write(
            hidden.join("SKILL.md"),
            "---\nname: hidden\ndescription: |\n  Hidden skill.\nuser-invocable: false\n---\nbody\n",
        )
        .unwrap();

        let entries = discover_skills_in(&root, "global");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "swarm");
        assert_eq!(
            entries[0].description.as_deref(),
            Some("(Preview & Quota Heavy) Run a swarm: several agents working in parallel.")
        );
    }

    #[test]
    fn workspace_shadows_global_on_name_collision() {
        let merged = merge_entries_by_priority(vec![
            vec![SlashCommandEntry {
                name: "plan".into(),
                description: Some("workspace".into()),
                argument_hint: None,
                source: "workspace".into(),
                kind: SlashEntryKind::Command,
                engine: None,
            }],
            vec![SlashCommandEntry {
                name: "Plan".into(),
                description: Some("global".into()),
                argument_hint: None,
                source: "global".into(),
                kind: SlashEntryKind::Command,
                engine: None,
            }],
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].description.as_deref(), Some("workspace"));
    }

    #[test]
    fn discovers_skills_from_skill_md_directories() {
        let root = scratch_dir("skills");
        let review = root.join("code-review");
        fs::create_dir_all(&review).unwrap();
        fs::write(
            review.join("SKILL.md"),
            "---\ndescription: \"审查代码\"\n---\nbody\n",
        )
        .unwrap();
        let named = root.join("renamed");
        fs::create_dir_all(&named).unwrap();
        fs::write(named.join("SKILL.md"), "---\nname: custom-skill\n---\n").unwrap();
        let no_manifest = root.join("no-manifest");
        fs::create_dir_all(&no_manifest).unwrap();
        fs::write(root.join("loose.md"), "not a skill dir").unwrap();

        let entries = discover_skills_in(&root, "workspace");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["code-review", "custom-skill"]);
        assert!(entries.iter().all(|e| e.kind == SlashEntryKind::Skill));
        assert_eq!(entries[0].description.as_deref(), Some("审查代码"));
        assert!(entries.iter().all(|e| e.argument_hint.is_none()));
    }

    #[test]
    fn discovers_agy_skills_and_acp_commands_without_duplicating_shared_skills() {
        let root = scratch_dir("agy-entries");
        let agy_home = root.join("antigravity-cli");
        let cache_path = root.join("cache").join("agy-acp-commands.json");

        // Builtin skills: swarm (exposed), automation (not advertised by ACP), swarm_monitor (disabled)
        for (dir, body) in [
            (
                "native_swarm",
                "---\nname: swarm\ndescription: >-\n  Run a swarm.\n---\n",
            ),
            (
                "automation",
                "---\nname: automation\ndescription: App-only automation.\n---\n",
            ),
            (
                "swarm_monitor",
                "---\nname: swarm_monitor\ndescription: Monitor.\ndisable-slash-command: true\n---\n",
            ),
        ] {
            let p = agy_home.join("builtin").join("skills").join(dir);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("SKILL.md"), body).unwrap();
        }
        // User skill under agy_home/skills (shared one should be deduplicated against existing_skill_names)
        for (dir, body) in [
            ("shared-skill", "---\nname: shared-skill\ndescription: Shared.\n---\n"),
            ("agy-only", "---\nname: agy-only\ndescription: AGY user skill.\n---\n"),
        ] {
            let p = agy_home.join("skills").join(dir);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("SKILL.md"), body).unwrap();
        }

        let existing: HashSet<String> = ["shared-skill".to_string()].into_iter().collect();

        // Cold start (before any ACP cache exists): fallback native commands + disk skills
        let (cold_cmds, cold_skills) = discover_agy_entries(&existing, &agy_home, &cache_path);
        assert!(cold_cmds.iter().any(|e| e.name == "teamwork" && e.engine.as_deref() == Some("agy")));
        assert!(cold_skills.iter().any(|e| e.name == "swarm" && e.engine.as_deref() == Some("agy")));
        assert!(cold_skills.iter().any(|e| e.name == "agy-only"));
        assert!(!cold_skills.iter().any(|e| e.name == "shared-skill"));
        assert!(!cold_skills.iter().any(|e| e.name == "swarm_monitor"));

        // Empty ACP update is ignored and does not write cache
        let empty_update = serde_json::json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": []
        });
        assert!(!record_agy_acp_commands_to_path(&empty_update, &cache_path));
        assert!(!cache_path.exists());

        // Live ACP update caches commands and narrows builtin skills to advertised ones
        let live_update = serde_json::json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                { "name": "teamwork", "description": "Invoke a team of agents.", "input": { "hint": "<task>" } },
                { "name": "swarm", "description": "Run a swarm." },
                { "name": "shared-skill", "description": "Shared." }
            ]
        });
        assert!(record_agy_acp_commands_to_path(&live_update, &cache_path));
        // Second identical write is a no-op
        assert!(!record_agy_acp_commands_to_path(&live_update, &cache_path));

        let (live_cmds, live_skills) = discover_agy_entries(&existing, &agy_home, &cache_path);
        assert_eq!(live_cmds.len(), 1);
        assert_eq!(live_cmds[0].name, "teamwork");
        assert_eq!(live_cmds[0].source, "engine");
        assert_eq!(live_cmds[0].engine.as_deref(), Some("agy"));
        assert_eq!(live_cmds[0].argument_hint.as_deref(), Some("<task>"));

        let skill_names: Vec<&str> = live_skills.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(skill_names, vec!["agy-only", "swarm"]);
    }

    #[test]
    fn bundled_creator_skill_is_discoverable_by_the_picker() {
        // 内置插件开发 skill：随应用分发（src-tauri/resources/skills，由
        // creator_skill.rs 装进各引擎的 skills 根）。这里用选择器自己的解析
        // 器读它——frontmatter 写坏等于 `/ccgui-plugin-creator` 从未存在，
        // 而那是用户可见功能，必须在仓库里就能拦住。
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("skills");
        let entries = discover_skills_in(&root, "bundled");
        let entry = entries
            .iter()
            .find(|e| e.name == "ccgui-plugin-creator")
            .expect("bundled creator skill must be discoverable");
        assert!(
            entry.kind == SlashEntryKind::Skill,
            "bundled creator skill must be a skill entry"
        );
        let description = entry.description.as_deref().unwrap_or_default();
        assert!(
            description.contains("插件"),
            "description drives skill triggering; got {description:?}"
        );
    }

    #[test]
    fn collects_plugin_skills_dirs_at_any_nesting() {
        let root = scratch_dir("plugin-cache");
        let cache = root.join("plugins").join("cache");
        // Two layouts seen in the wild: cache/<plugin>/<version>/skills and
        // cache/<marketplace>/<plugin>/<version>/skills.
        let flat = cache.join("gsd").join("1.2.0").join("skills");
        let nested = cache
            .join("market")
            .join("aimax")
            .join("0.3.1")
            .join("skills");
        fs::create_dir_all(&flat).unwrap();
        fs::create_dir_all(&nested).unwrap();
        // A `skills` file (not dir) and a version dir without skills are ignored.
        fs::write(cache.join("gsd").join("skills"), "not a dir").unwrap();
        fs::create_dir_all(cache.join("empty").join("9.9.9")).unwrap();

        let dirs = codex_plugin_skills_dirs(&root);
        let paths: Vec<&Path> = dirs.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(paths, vec![flat.as_path(), nested.as_path()]);
        assert!(dirs.iter().all(|(_, source)| *source == "plugin"));
        assert!(codex_plugin_skills_dirs(&root.join("missing")).is_empty());
    }

    #[test]
    fn codex_plugin_skills_dirs_skips_explicitly_disabled_plugins() {
        let root = scratch_dir("plugin-disabled");
        let cache = root.join("plugins").join("cache");
        let enabled_market = cache.join("market").join("keepme").join("1.0.0").join("skills");
        let disabled_market = cache.join("market").join("dropme").join("1.0.0").join("skills");
        let disabled_flat = cache.join("flatdrop").join("0.2.0").join("skills");
        let unmentioned_flat = cache.join("keepflat").join("0.1.0").join("skills");
        for dir in [&enabled_market, &disabled_market, &disabled_flat, &unmentioned_flat] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(
            root.join("config.toml"),
            r#"
[plugins."keepme@market"]
enabled = true

[plugins."dropme@market"]
enabled = false

[plugins.flatdrop]
enabled = false
"#,
        )
        .unwrap();

        let dirs = codex_plugin_skills_dirs(&root);
        let paths: Vec<&Path> = dirs.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(paths, vec![unmentioned_flat.as_path(), enabled_market.as_path()]);
    }
}
