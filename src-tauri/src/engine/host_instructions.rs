//! Host role guidance is additional context, not a replacement for the user's
//! instructions. A file keeps multiline guidance out of Windows command shims.
use std::io::Write;
use std::path::{Path, PathBuf};

pub(super) const STAGING_DIRECTORY: &str = "leader-role-staging";

const CHAT_PRESENTATION: &str = include_str!("../../../src/features/html-answer/capability-instructions.txt");

/// Engines whose ordinary chat renderer supports this protocol; keep aligned
/// with `supportsHtmlAnswer` in the html-answer frontend. Compose
/// with the existing role context: Codex keeps configured developer
/// instructions, Claude appends it to the system prompt, and AGY loads it from
/// its per-run host plugin rules.
const PRESENTATION_ENGINES: [&str; 3] = ["codex", "claude", "agy"];

pub(super) fn with_plugin_instructions(host: Option<String>, plugin: Option<String>) -> Option<String> {
    match (host, plugin) {
        (Some(host), Some(plugin)) => Some(format!("{host}\n\n{plugin}")),
        (host, None) => host,
        (None, plugin) => plugin,
    }
}

pub(crate) fn with_workspace_routing(host: Option<String>, routing: Option<String>) -> Option<String> {
    match (host, routing.filter(|text| !text.is_empty())) {
        (Some(host), Some(routing)) => Some(format!("{host}\n\n{routing}")),
        (host, None) => host,
        (None, Some(routing)) => Some(routing),
    }
}

pub(crate) fn with_group_roster(host: Option<String>, roster: Option<String>) -> Option<String> {
    match (host, roster.filter(|text| !text.is_empty())) {
        (Some(host), Some(roster)) => Some(format!("{host}\n\n{roster}")),
        (host, None) => host,
        (None, Some(roster)) => Some(roster),
    }
}

pub(super) fn with_chat_presentation(engine: &str, ordinary_chat: bool, role: Option<String>) -> Option<String> {
    append_presentation(engine, ordinary_chat, role, CHAT_PRESENTATION)
}

/// Collaboration sessions report to their main session through receipts,
/// which never carry HTML views, so they keep only the image, task-label and
/// chat-link conventions that follow the view guidance.
pub(super) fn with_collaborator_presentation(engine: &str, ordinary_chat: bool, role: Option<String>) -> Option<String> {
    append_presentation(engine, ordinary_chat, role, collaborator_presentation())
}

fn collaborator_presentation() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let opening = CHAT_PRESENTATION.find('\n').map(|end| &CHAT_PRESENTATION[..=end]);
        let conventions = CHAT_PRESENTATION.find("\nImages:").map(|start| &CHAT_PRESENTATION[start + 1..]);
        match (opening, conventions) {
            (Some(opening), Some(conventions)) => format!("{opening}{conventions}"),
            // Never drop guidance if the source file is restructured.
            _ => CHAT_PRESENTATION.to_string(),
        }
    })
}

fn append_presentation(engine: &str, ordinary_chat: bool, role: Option<String>, presentation: &str) -> Option<String> {
    if !ordinary_chat || !PRESENTATION_ENGINES.contains(&engine) { return role; }
    Some(match role.filter(|text| !text.is_empty()) {
        Some(text) => format!("{text}\n\n{presentation}"),
        None => presentation.to_string(),
    })
}

fn strip_optional_workspace_routing(text: &str) -> &str {
    let header = crate::workspace_projects::WORKSPACE_ROUTING_HEADER;
    if text == header || (text.starts_with(&format!("{header}\n")) && !text.contains("\n\n")) {
        return "";
    }
    let marker = format!("\n\n{header}\n");
    if let Some((prefix, tail)) = text.rsplit_once(&marker) {
        // Only strip when the routing block is the final optional section,
        // never when plugin policies or group rosters follow it.
        if !tail.contains("\n\n") {
            return prefix;
        }
    }
    text
}

/// Built-in availability/presentation hints carry no task ownership. They may
/// be omitted when another host takes an ordinary conversation; managed task
/// instructions and any unknown custom guidance still require this host.
pub(super) fn requires_local_host(instructions: Option<&str>) -> bool {
    let Some(text) = instructions.filter(|text| !text.is_empty()) else { return false; };
    let stripped = strip_optional_workspace_routing(text);
    if stripped.is_empty() {
        return false;
    }
    let ordinary = crate::leader::unscoped_task_instructions();
    stripped != CHAT_PRESENTATION
        && stripped != ordinary
        && stripped != format!("{ordinary}\n\n{CHAT_PRESENTATION}")
}

fn stage(root: &Path, instructions: &str) -> Result<PathBuf, String> {
    if std::fs::symlink_metadata(root).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("Leader instruction staging root must not be a symlink".into());
    }
    std::fs::create_dir_all(root).map_err(|_| "Cannot create Leader instruction staging directory")?;
    let path = root.join(format!("{}.txt", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|_| "Cannot create Leader instruction file")?;
    if let Err(error) = file.write_all(instructions.as_bytes()) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(format!("Cannot write Leader instruction file: {error}"));
    }
    Ok(path)
}

pub(super) fn append_claude(
    built: &mut super::BuiltCommand,
    instructions: &str,
) -> Result<(), String> {
    if instructions.is_empty() { return Ok(()); }
    let path = stage(&crate::paths::app_home().join(STAGING_DIRECTORY), instructions)?;
    built.command.arg("--append-system-prompt-file").arg(&path);
    built.cleanup_files.push(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_policy_preserves_role_presentation_and_staging_cleanup() {
        for engine in crate::plugin_caps::FIXED_INSTRUCTIONS_ENGINES {
            let native = with_chat_presentation(engine, true, Some("managed-child role".into()));
            let combined = with_plugin_instructions(native, Some("plugin policy v2".into())).unwrap();
            assert!(combined.starts_with("managed-child role\n\n"));
            assert_eq!(combined.matches(CHAT_PRESENTATION).count(), 1);
            assert_eq!(combined.matches("plugin policy v2").count(), 1);
            let root = std::env::temp_dir().join(format!("ccgui-plugin-role-{}", uuid::Uuid::new_v4()));
            let file = stage(&root, &combined).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), combined);
            crate::engine::cleanup_staged_files(&[file.clone()]);
            assert!(!file.exists());
            std::fs::remove_dir(root).unwrap();
        }
    }

    #[test]
    fn optional_host_hints_do_not_impersonate_a_managed_task_scope() {
        for hints in [None, Some(String::new()), Some(CHAT_PRESENTATION.into()),
            Some(crate::leader::unscoped_task_instructions()),
            with_chat_presentation("codex", true, Some(crate::leader::unscoped_task_instructions()))] {
            assert!(!requires_local_host(hints.as_deref()));
        }
        for role in ["Keep this private task scope".into(), crate::leader::owned_task_instructions()] {
            assert!(requires_local_host(Some(&role)));
            assert!(requires_local_host(with_chat_presentation("codex", true, Some(role)).as_deref()));
        }
        let plain = with_chat_presentation("codex", true, Some(crate::leader::unscoped_task_instructions()));
        assert!(!requires_local_host(with_group_roster(plain.clone(), None).as_deref()));
        let routing = format!("{}\nProject: Demo\n- [Current] Plan (G:/demo/plan)", crate::workspace_projects::WORKSPACE_ROUTING_HEADER);
        assert!(!requires_local_host(Some(&routing)));
        assert!(requires_local_host(with_plugin_instructions(Some(routing.clone()), Some("plugin policy".into())).as_deref()));
        assert!(requires_local_host(with_group_roster(Some(routing.clone()), Some("[CCGUI Collaboration Group Roster (read-only)]\n- [Anchor] A".into())).as_deref()));
        let with_routing = with_workspace_routing(plain.clone(), Some(routing.clone()));
        assert!(!requires_local_host(with_routing.as_deref()));
        assert!(!requires_local_host(with_workspace_routing(Some(crate::leader::unscoped_task_instructions()), Some(routing.clone())).as_deref()));
        assert!(requires_local_host(with_workspace_routing(Some(crate::leader::owned_task_instructions()), Some(routing.clone())).as_deref()));
        assert!(requires_local_host(with_group_roster(with_routing, Some("[CCGUI Collaboration Group Roster (read-only)]\n- [Anchor] A".into())).as_deref()));
        assert!(requires_local_host(with_group_roster(plain, Some("[CCGUI Collaboration Group Roster (read-only)]\n- [Anchor] A".into())).as_deref()));
    }

    #[test]
    fn presentation_context_is_scoped_and_preserves_role_guidance() {
        for engine in ["cursor", "gemini"] {
            assert_eq!(with_chat_presentation(engine, true, Some("role".into())), Some("role".into()));
        }
        for engine in PRESENTATION_ENGINES {
            assert_eq!(with_chat_presentation(engine, false, Some("role".into())), Some("role".into()));
            assert_eq!(with_chat_presentation(engine, false, None), None);
            assert_eq!(with_chat_presentation(engine, true, None), Some(CHAT_PRESENTATION.into()));
            assert_eq!(with_chat_presentation(engine, true, Some("role".into())), Some(format!("role\n\n{CHAT_PRESENTATION}")));
        }
        assert_eq!(with_chat_presentation("claude", true, Some("Leader".into())).unwrap(),
            format!("Leader

{CHAT_PRESENTATION}"));
        let plain = with_chat_presentation("codex", true, None).unwrap();
        assert!(plain.contains("ccgui-html"));
        assert_eq!(with_chat_presentation("codex", true, Some(String::new())).unwrap(), plain);
        assert_eq!(with_chat_presentation("codex", true, Some("Leader 🧭".into())).unwrap(), format!("Leader 🧭\n\n{plain}"));
    }

    #[test]
    fn staged_instructions_preserve_multiline_unicode_and_shell_text() {
        let root = std::env::temp_dir().join(format!("ccgui-leader-role-{}", uuid::Uuid::new_v4()));
        let text = "推进目标 🧭\n父会话：%PATH% `echo` $(id)\n保留自主判断。";
        let first = stage(&root, text).unwrap();
        let second = stage(&root, "other").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), text);
        assert!(first.starts_with(&root));
        crate::engine::cleanup_staged_files(&[first.clone(), second.clone()]);
        assert!(!first.exists() && !second.exists());
        std::fs::remove_dir(&root).unwrap();
    }
}

#[cfg(test)]
mod collaborator_presentation_tests {
    use super::*;

    #[test]
    fn collaboration_sessions_keep_conventions_without_the_view_guidance() {
        let trimmed = collaborator_presentation();
        assert!(trimmed.starts_with("<ccgui-presentation-capabilities>"));
        assert!(trimmed.trim_end().ends_with("</ccgui-presentation-capabilities>"));
        for kept in ["Images:", "Task labels:", "Chat links:"] {
            assert!(trimmed.contains(kept), "missing {kept}");
        }
        for dropped in ["ccgui-html", "HTML view", "--ccgui-"] {
            assert!(!trimmed.contains(dropped), "HTML view guidance must not reach collaboration sessions: {dropped}");
        }
        assert!(trimmed.len() * 2 < CHAT_PRESENTATION.len(), "trimmed={} full={}", trimmed.len(), CHAT_PRESENTATION.len());

        let child = with_collaborator_presentation("agy", true, Some(crate::leader::managed_child_instructions())).unwrap();
        assert_eq!(child, format!("{}\n\n{trimmed}", crate::leader::managed_child_instructions()));
        assert!(requires_local_host(Some(&child)), "collaboration sessions stay on the local host");
        assert_eq!(with_collaborator_presentation("claude", false, Some("role".into())), Some("role".into()));
        // Main sessions keep the full guidance.
        assert!(with_chat_presentation("claude", true, Some("role".into())).unwrap().contains("ccgui-html"));
    }
}
