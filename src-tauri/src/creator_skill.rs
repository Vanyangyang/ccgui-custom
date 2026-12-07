//! 内置 skill 的落盘器：把随应用分发的插件开发、自更新 skill 同步进各 CLI 的
//! skills 根，由相应 CLI 通过自然语言或 skill 命令发现。
//!
//! 为什么必须落到 CLI 自己的根：skill 是 CLI 的原生能力——composer 的 `/`
//! 选择器只是把磁盘上的 skill 显示出来，真正加载并触发它的仍是 CLI
//! （`$CLAUDE_CONFIG_DIR/skills`、`$CODEX_HOME/skills`、`~/.agents/skills`，
//! 见 slash_commands.rs 的扫描根）。宿主自己在别处塞一份，引擎看不到，等于
//! 假成功。
//!
//! 幂等与不越权（每次启动跑一次，成本是一次目录读）：
//!
//! - 目标目录不存在 → 写入全部文件 + `.ccgui-managed.json` 标记；
//! - 标记是本应用写的、且内容哈希与随包分发的一致 → 一个字节都不写；
//! - 标记存在但哈希变了（应用升级换代 skill 内容）→ 覆盖我们写的文件，
//!   并删掉上一版托管、这一版不再有的文件；
//! - 目录存在但没有我们的标记（用户或别的工具的同名 skill）→ 完全不动，
//!   报 conflict（用户自有内容优先）。
//!
//! 目标根只在对应引擎的 home 已存在时写入：不替用户创建 `~/.claude`
//! 之类的目录，避免在没装该 CLI 的机器上留垃圾。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

/// 随包分发的 skill 目录名（= SKILL.md frontmatter 的 name）。
pub const SKILL_ID: &str = "ccgui-plugin-creator";
pub const SELF_UPDATE_SKILL_ID: &str = "ccgui-self-update";
pub const COLLAB_SKILL_ID: &str = "ccgui-collab";
pub const GLOBAL_BUNDLED_SKILL_IDS: &[&str] = &[SKILL_ID, COLLAB_SKILL_ID];
pub const BUNDLED_SKILL_IDS: &[&str] = &[SKILL_ID, SELF_UPDATE_SKILL_ID, COLLAB_SKILL_ID];

/// 资源目录内的父目录（与 tauri.conf.json 的 resources 映射一致）。
const SKILLS_DIR: &str = "skills";
/// 托管标记：没有它就认为目标目录不是本应用写的。
const META_FILE: &str = ".ccgui-managed.json";
const MANAGED_BY: &str = "ccgui";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillAction {
    /// 新装或刷新（应用升级后内容变化）。
    Written,
    /// 已是最新，本次没有写入。
    Current,
    /// 目标目录被非本应用的内容占用，刻意不动。
    Conflict,
    /// 读写失败（权限、磁盘）；错误在 `error` 字段。
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillTargetReport {
    /// 目标 skills 根（`<engine home>/skills`）。
    pub root: String,
    /// 本次操作的 skill 目录绝对路径。
    pub path: String,
    pub action: SkillAction,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInstallReport {
    /// 随包资源里 skill 的目录；None = 打包缺资源（打包 bug，不是用户问题）。
    pub source: Option<String>,
    pub targets: Vec<SkillTargetReport>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedMeta {
    managed_by: String,
    skill: String,
    /// 写入时源树的哈希：与当前源一致则整次安装零写入。
    source_hash: String,
    /// 本应用写进该目录的文件（相对路径），刷新时用于清理上一版多出的文件。
    files: Vec<String>,
}

fn meta_path(skill_dir: &Path) -> PathBuf {
    skill_dir.join(META_FILE)
}

/// 读取整个源树（相对路径 + 字节）。跳过托管标记本身；拒绝含 `..` 的路径
/// ——资源树来自安装包，这个判断是纵深防御，不靠它挡攻击。
fn collect_tree(root: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let mut out: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            std::fs::read_dir(&dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(|e| e.to_string())?;
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            if !file_type.is_file() {
                // 符号链接等特殊文件不随包分发，跳过而不是跟随。
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_path_buf();
            if rel.file_name().is_some_and(|name| name == META_FILE) {
                continue;
            }
            if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
                continue;
            }
            let bytes =
                std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            out.push((rel, bytes));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// 源树内容哈希（含相对路径，避免改名后哈希不变）。
fn tree_hash(files: &[(PathBuf, Vec<u8>)]) -> String {
    let mut hasher = Sha256::new();
    for (rel, bytes) in files {
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update([0u8]);
        hasher.update(bytes);
        hasher.update([0u8]);
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
fn read_meta(skill_dir: &Path) -> Option<ManagedMeta> {
    read_skill_meta(skill_dir, SKILL_ID)
}

fn read_skill_meta(skill_dir: &Path, skill_id: &str) -> Option<ManagedMeta> {
    let content = std::fs::read_to_string(meta_path(skill_dir)).ok()?;
    let meta: ManagedMeta = serde_json::from_str(&content).ok()?;
    (meta.managed_by == MANAGED_BY && meta.skill == skill_id).then_some(meta)
}

fn write_tree(skill_dir: &Path, files: &[(PathBuf, Vec<u8>)], hash: &str, skill_id: &str) -> Result<(), String> {
    for (rel, bytes) in files {
        let target = skill_dir.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        std::fs::write(&target, bytes).map_err(|e| format!("write {}: {e}", target.display()))?;
    }
    let meta = ManagedMeta {
        managed_by: MANAGED_BY.to_string(),
        skill: skill_id.to_string(),
        source_hash: hash.to_string(),
        files: files
            .iter()
            .map(|(rel, _)| rel.to_string_lossy().to_string())
            .collect(),
    };
    let json = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    // 标记最后写：中途失败时残留的旧标记会让下次启动重写，而不是误判为最新。
    std::fs::write(meta_path(skill_dir), json)
        .map_err(|e| format!("write {}: {e}", meta_path(skill_dir).display()))?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn install_skill_into(skill_dir: &Path, source: &Path) -> Result<SkillAction, String> {
    install_named_skill_into(skill_dir, source, SKILL_ID)
}

/// 把 `source` 同步到 `skill_dir`。判定规则见模块头注释。
fn install_named_skill_into(skill_dir: &Path, source: &Path, skill_id: &str) -> Result<SkillAction, String> {
    let files = collect_tree(source)?;
    if files.is_empty() {
        return Err(format!("bundled skill {} is empty", source.display()));
    }
    let hash = tree_hash(&files);

    match std::fs::symlink_metadata(skill_dir) {
        Ok(meta) if !meta.is_dir() => {
            // 同名路径是文件：不是我们的东西，不碰。
            return Ok(SkillAction::Conflict);
        }
        Ok(_) => {}
        Err(_) => {
            std::fs::create_dir_all(skill_dir)
                .map_err(|e| format!("create {}: {e}", skill_dir.display()))?;
            write_tree(skill_dir, &files, &hash, skill_id)?;
            return Ok(SkillAction::Written);
        }
    }

    let Some(meta) = read_skill_meta(skill_dir, skill_id) else {
        return Ok(SkillAction::Conflict);
    };
    if meta.source_hash == hash {
        return Ok(SkillAction::Current);
    }
    write_tree(skill_dir, &files, &hash, skill_id)?;
    // 清理上一版托管、这一版不再分发的文件（只删标记里列过的路径）。
    let shipped: Vec<String> = files
        .iter()
        .map(|(rel, _)| rel.to_string_lossy().to_string())
        .collect();
    for stale in meta.files.iter().filter(|f| !shipped.contains(f)) {
        let path = skill_dir.join(stale);
        if path.starts_with(skill_dir) {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(SkillAction::Written)
}

#[cfg(test)]
pub(crate) fn skill_source_root(resource_dir: Option<&Path>) -> Option<PathBuf> {
    named_skill_source_root(resource_dir, SKILL_ID)
}

/// 随包 skill 的源目录：resource dir 优先，开发/测试回落到 CARGO_MANIFEST_DIR。
fn named_skill_source_root(resource_dir: Option<&Path>, skill_id: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(root) = resource_dir {
        candidates.push(root.join(SKILLS_DIR).join(skill_id));
        candidates.push(root.join("resources").join(SKILLS_DIR).join(skill_id));
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(dir) = executable.parent() {
            if cfg!(target_os = "macos") {
                if let Some(contents) = dir.parent() {
                    candidates.push(contents.join("Resources").join(SKILLS_DIR).join(skill_id));
                }
            }
            candidates.push(dir.join(SKILLS_DIR).join(skill_id));
        }
    }
    #[cfg(any(test, debug_assertions))]
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(SKILLS_DIR)
            .join(skill_id),
    );
    candidates
        .into_iter()
        .find(|c| c.join("SKILL.md").is_file())
}

/// 要同步的 skills 根：引擎 home 已存在才写（不替用户创建引擎目录）。
///
/// 根列表来自 skills hub 的目标表——那里定义“哪些 CLI 读哪个目录”。两处
/// 共用同一份解析，内置 skill 才真能在每个已安装的 CLI 里被 `/` 触发；
/// 在别处塞一份引擎看不到的副本等于假成功。
pub(crate) fn engine_skill_roots() -> Vec<PathBuf> {
    crate::skills_hub::installed_engine_skill_roots()
}

/// 识别 `ccgui-custom` 源码工作区根（支持在仓库根目录或其子目录下发起会话）。
pub(crate) fn self_update_workspace_root(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let canonical = dunce::canonicalize(path).ok();
    for candidate in canonical.as_deref().into_iter().chain(std::iter::once(path)) {
        for ancestor in candidate.ancestors() {
            if ancestor.join("scripts").join("self-update-build.mjs").is_file()
                && ancestor.join("src-tauri").join("tauri.conf.json").is_file()
            {
                return Some(ancestor.to_path_buf());
            }
            if ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("ccgui-custom"))
            {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

/// `ccgui-self-update` 仅同步到 `ccgui-custom` 仓库自身的项目级 skills 目录（已在 `.gitignore` 中忽略）。
pub(crate) fn workspace_self_update_skill_roots(workspace_root: &Path) -> Vec<PathBuf> {
    let Some(repo_root) = self_update_workspace_root(workspace_root) else {
        return Vec::new();
    };
    if !repo_root.is_dir() {
        return Vec::new();
    }
    vec![
        repo_root.join(".claude").join("skills"),
        repo_root.join(".agents").join("skills"),
    ]
}

/// 移除某目录中由本应用托管的指定 skill；若无匹配的 `.ccgui-managed.json` 标记则完全不动。
pub(crate) fn remove_managed_skill_into(skill_dir: &Path, skill_id: &str) -> Result<bool, String> {
    match std::fs::symlink_metadata(skill_dir) {
        Ok(meta) if meta.is_dir() => {}
        _ => return Ok(false),
    }
    let Some(meta) = read_skill_meta(skill_dir, skill_id) else {
        return Ok(false);
    };
    for rel in &meta.files {
        let rel_path = Path::new(rel);
        if rel_path.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        let target = skill_dir.join(rel_path);
        if target.starts_with(skill_dir) {
            let _ = std::fs::remove_file(&target);
            let mut parent = target.parent();
            while let Some(dir) = parent {
                if dir == skill_dir || !dir.starts_with(skill_dir) {
                    break;
                }
                if std::fs::remove_dir(dir).is_err() {
                    break;
                }
                parent = dir.parent();
            }
        }
    }
    let _ = std::fs::remove_file(meta_path(skill_dir));
    let _ = std::fs::remove_dir(skill_dir);
    Ok(true)
}

pub(crate) fn remove_managed_skill_from_global_roots(skill_id: &str) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for root in engine_skill_roots() {
        let skill_dir = root.join(skill_id);
        if remove_managed_skill_into(&skill_dir, skill_id).unwrap_or(false) {
            removed.push(skill_dir);
        }
    }
    removed
}

/// 同步到全部引擎根；单个目标失败不影响其它目标（启动路径不抛错）。
pub fn install(resource_dir: Option<&Path>) -> SkillInstallReport {
    install_named(resource_dir, SKILL_ID)
}

fn install_named(resource_dir: Option<&Path>, skill_id: &str) -> SkillInstallReport {
    install_named_to_roots(resource_dir, skill_id, engine_skill_roots())
}

fn install_named_to_roots(
    resource_dir: Option<&Path>,
    skill_id: &str,
    roots: Vec<PathBuf>,
) -> SkillInstallReport {
    let source = named_skill_source_root(resource_dir, skill_id);
    let Some(source) = source else {
        return SkillInstallReport {
            source: None,
            targets: Vec::new(),
        };
    };
    let mut targets = Vec::new();
    for root in roots {
        let skill_dir = root.join(skill_id);
        let (action, error) = match install_named_skill_into(&skill_dir, &source, skill_id) {
            Ok(action) => (action, None),
            Err(message) => (SkillAction::Failed, Some(message)),
        };
        targets.push(SkillTargetReport {
            root: root.to_string_lossy().to_string(),
            path: skill_dir.to_string_lossy().to_string(),
            action,
            error,
        });
    }
    SkillInstallReport {
        source: Some(source.to_string_lossy().to_string()),
        targets,
    }
}

/// 仅当 `workspace_root` 位于 `ccgui-custom` 仓库内时，把 `ccgui-self-update` 同步到该仓库的项目级 skills 目录。
pub(crate) fn sync_self_update_skill_for_workspace(
    resource_dir: Option<&Path>,
    workspace_root: &Path,
) -> SkillInstallReport {
    install_named_to_roots(
        resource_dir,
        SELF_UPDATE_SKILL_ID,
        workspace_self_update_skill_roots(workspace_root),
    )
}

/// Read the exact trusted registration, without guessing a repository ancestor.
/// A profile without registration files must remain untouched by this lookup.
pub(crate) fn registered_self_update_source_root(profile_root: &Path) -> Result<Option<PathBuf>, String> {
    registered_self_update_source_root_inner(profile_root, true)
}

fn registered_self_update_source_root_inner(profile_root: &Path, strict: bool) -> Result<Option<PathBuf>, String> {
    let registration = profile_root.join("runtime-updates");
    match std::fs::symlink_metadata(&registration) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("could not read local self-update registration".into()),
        Ok(metadata) => {
            #[cfg(windows)]
            let linked = {
                use std::os::windows::fs::MetadataExt;
                metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
            };
            #[cfg(not(windows))]
            let linked = metadata.file_type().is_symlink();
            if !metadata.is_dir() || linked {
                return Err("could not read local self-update registration".into());
            }
        }
    }
    let mut configured = false;
    for file in ["channel.json", "default-source-root.txt"] {
        match std::fs::symlink_metadata(registration.join(file)) {
            Ok(metadata) => {
                if file == "channel.json" && (!metadata.is_file() || metadata.file_type().is_symlink()) {
                    return Err("could not read local self-update registration".into());
                }
                configured = true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            // Defer legacy hint errors until we know whether the authoritative
            // channel already has a source root and therefore ignores the hint.
            Err(_) if file == "default-source-root.txt" => configured = true,
            Err(_) => return Err("could not read local self-update registration".into()),
        }
    }
    if !configured {
        return Ok(None);
    }
    let store = crate::live_update::UpdateStore::open(
        profile_root,
        crate::live_update::Limits::default(),
    )
    .map_err(|_| "could not open local self-update registration".to_string())?;
    let channel = store
        .channel_status()
        .map_err(|_| "could not read local self-update registration".to_string())?;
    if let Some(source) = channel.default_source_root {
        let path = Path::new(&source);
        if !path.is_absolute() || !path.is_dir() {
            return if strict { Err("invalid local self-update source root".into()) } else { Ok(None) };
        }
        return Ok(Some(path.to_path_buf()));
    }
    if strict {
        // channel_status intentionally ignores an absent/invalid legacy hint.
        // Authorization must distinguish explicit damage from no registration.
        use std::io::Read;
        match std::fs::File::open(registration.join("default-source-root.txt")) {
            Ok(input) => {
                let mut value = String::new();
                input.take(65_537).read_to_string(&mut value)
                    .map_err(|_| "could not read local self-update registration")?;
                if value.len() > 65_536 || !value.trim().is_empty() {
                    return Err("invalid local self-update source root".into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("could not read local self-update registration".into()),
        }
    }
    Ok(None)
}

fn registered_self_update_workspace(profile_root: &Path) -> Result<Option<PathBuf>, String> {
    Ok(registered_self_update_source_root_inner(profile_root, false)?
        .and_then(|path| self_update_workspace_root(&path)))
}

/// 启动时逐个同步全局内置 skill，清理旧版遗留在全局 CLI 目录的 `ccgui-self-update`，
/// 并将 `ccgui-self-update` 同步到 `ccgui-custom` 工作区本地目录。
pub(crate) fn install_at_startup(app: &tauri::AppHandle) {
    use tauri::Manager;
    let resource_dir = app.path().resource_dir().ok();
    for skill_id in GLOBAL_BUNDLED_SKILL_IDS {
        log_install_report(skill_id, install_named(resource_dir.as_deref(), skill_id));
    }
    for removed in remove_managed_skill_from_global_roots(SELF_UPDATE_SKILL_ID) {
        eprintln!(
            "[bundled-skill:{SELF_UPDATE_SKILL_ID}] removed global copy at {}",
            removed.display()
        );
    }
    match registered_self_update_workspace(&crate::paths::app_home()) {
        Ok(Some(repo_root)) => log_install_report(
            SELF_UPDATE_SKILL_ID,
            sync_self_update_skill_for_workspace(resource_dir.as_deref(), &repo_root),
        ),
        Ok(None) => {}
        Err(error) => eprintln!("[bundled-skill:{SELF_UPDATE_SKILL_ID}] {error}; skip workspace sync"),
    }
}

fn log_install_report(skill_id: &str, report: SkillInstallReport) {
    if report.source.is_none() {
        eprintln!("[bundled-skill:{skill_id}] resource is missing; skip install");
        return;
    }
    for target in &report.targets {
        match (target.action, &target.error) {
            (SkillAction::Written, _) => {
                eprintln!("[bundled-skill:{skill_id}] installed into {}", target.path);
            }
            (SkillAction::Conflict, _) => {
                eprintln!(
                    "[bundled-skill:{skill_id}] {} exists without a matching managed marker; left untouched",
                    target.path
                );
            }
            (SkillAction::Failed, Some(error)) => {
                eprintln!("[bundled-skill:{skill_id}] {} failed: {error}", target.path);
            }
            _ => {}
        }
    }
}

/// 前端入口（插件中心的「创建插件」按钮在开新会话前调用）：返回每个目标的
/// 结果，让 UI 能如实说明"装了/已是最新/被占用"。
#[tauri::command]
pub fn creator_skill_install(app: tauri::AppHandle) -> SkillInstallReport {
    use tauri::Manager;
    let resource_dir = app.path().resource_dir().ok();
    install(resource_dir.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn self_update_source(scratch: &Scratch) -> PathBuf {
        let source = scratch.dir.join("self-update-source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("SKILL.md"), b"---\nname: ccgui-self-update\n---\nfixture v1\n").unwrap();
        source
    }

    #[test]
    fn two_bundled_skills_install_with_separate_identity_and_upgrade_independently() {
        let scratch = Scratch::new("two-bundled-skills");
        let creator_source = scratch.source();
        let update_source = self_update_source(&scratch);
        let creator = scratch.target();
        let update = creator.parent().unwrap().join(SELF_UPDATE_SKILL_ID);
        assert_eq!(install_skill_into(&creator, &creator_source).unwrap(), SkillAction::Written);
        assert_eq!(install_named_skill_into(&update, &update_source, SELF_UPDATE_SKILL_ID).unwrap(), SkillAction::Written);
        let original_creator = std::fs::read(creator.join("SKILL.md")).unwrap();
        let creator_hash = read_meta(&creator).unwrap().source_hash;
        assert_eq!(read_skill_meta(&update, SELF_UPDATE_SKILL_ID).unwrap().skill, SELF_UPDATE_SKILL_ID);
        assert!(read_skill_meta(&update, SKILL_ID).is_none());
        assert!(read_skill_meta(&creator, SELF_UPDATE_SKILL_ID).is_none());
        std::fs::write(update_source.join("SKILL.md"), b"---\nname: ccgui-self-update\n---\nfixture v2\n").unwrap();
        assert_eq!(install_named_skill_into(&update, &update_source, SELF_UPDATE_SKILL_ID).unwrap(), SkillAction::Written);
        assert_eq!(std::fs::read(update.join("SKILL.md")).unwrap(), std::fs::read(update_source.join("SKILL.md")).unwrap());
        assert_eq!(std::fs::read(creator.join("SKILL.md")).unwrap(), original_creator);
        assert_eq!(read_meta(&creator).unwrap().source_hash, creator_hash);
        assert_eq!(install_skill_into(&creator, &creator_source).unwrap(), SkillAction::Current);
        assert_eq!(install_named_skill_into(&update, &update_source, SELF_UPDATE_SKILL_ID).unwrap(), SkillAction::Current);
    }

    #[test]
    fn self_update_foreign_directory_does_not_block_creator_installation() {
        let scratch = Scratch::new("self-update-foreign");
        let creator_source = scratch.source();
        let update_source = self_update_source(&scratch);
        let creator = scratch.target();
        let update = creator.parent().unwrap().join(SELF_UPDATE_SKILL_ID);
        std::fs::create_dir_all(&update).unwrap();
        std::fs::write(update.join("SKILL.md"), b"user-owned instructions").unwrap();
        assert_eq!(install_named_skill_into(&update, &update_source, SELF_UPDATE_SKILL_ID).unwrap(), SkillAction::Conflict);
        assert_eq!(std::fs::read(update.join("SKILL.md")).unwrap(), b"user-owned instructions");
        assert!(!meta_path(&update).exists());
        assert_eq!(install_skill_into(&creator, &creator_source).unwrap(), SkillAction::Written);
    }

    #[test]
    fn creator_marker_cannot_authorize_overwriting_a_self_update_directory() {
        let scratch = Scratch::new("bundled-identity-conflict");
        let creator_source = scratch.source();
        let update_source = self_update_source(&scratch);
        let update = scratch.target().parent().unwrap().join(SELF_UPDATE_SKILL_ID);
        // Simulate a misplaced creator copy carrying a valid marker for the wrong skill.
        install_skill_into(&update, &creator_source).unwrap();
        let before = std::fs::read(update.join("SKILL.md")).unwrap();
        assert_eq!(install_named_skill_into(&update, &update_source, SELF_UPDATE_SKILL_ID).unwrap(), SkillAction::Conflict);
        assert_eq!(std::fs::read(update.join("SKILL.md")).unwrap(), before);
        assert_eq!(read_meta(&update).unwrap().skill, SKILL_ID);
    }

    #[test]
    fn source_resolution_keeps_bundled_resource_identities_separate() {
        let scratch = Scratch::new("bundled-source-identities");
        let resources = scratch.dir.join("resources");
        for id in BUNDLED_SKILL_IDS {
            let source = resources.join(SKILLS_DIR).join(id);
            std::fs::create_dir_all(&source).unwrap();
            std::fs::write(source.join("SKILL.md"), format!("---\nname: {id}\n---\n")).unwrap();
            assert_eq!(named_skill_source_root(Some(&resources), id), Some(source));
        }
        assert_eq!(skill_source_root(Some(&resources)), Some(resources.join(SKILLS_DIR).join(SKILL_ID)));
    }

    struct Scratch {
        dir: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("ccgui-creator-skill-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }

        fn source(&self) -> PathBuf {
            let source = self.dir.join("source");
            std::fs::write(self.dir.join("placeholder"), b"").unwrap();
            std::fs::create_dir_all(source.join("references")).unwrap();
            std::fs::write(
                source.join("SKILL.md"),
                b"---\nname: ccgui-plugin-creator\n---\n",
            )
            .unwrap();
            std::fs::write(source.join("references/sdk-api.md"), b"# sdk\n").unwrap();
            source
        }

        fn target(&self) -> PathBuf {
            self.dir.join("home/skills").join(SKILL_ID)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// 环境变量转向：设置 HOME/CLAUDE_CONFIG_DIR/CODEX_HOME 并在 drop 时恢复，
    /// 避免测试碰到开发机真实的引擎配置目录。调用方必须持有 HOME_ENV_LOCK。
    struct EnvSteer {
        previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvSteer {
        fn apply(vars: &[(&'static str, &Path)]) -> Self {
            // 引擎 home 的全部 env 变量参与 `engine_skill_roots` 解析：开发机上
            // 真实设置的 GROK_HOME 等不能把测试的写入引到 scratch 之外。
            const KEYS: [&str; 14] = [
                "HOME",
                "USERPROFILE",
                "CLAUDE_CONFIG_DIR",
                "CODEX_HOME",
                "CURSOR_CONFIG_DIR",
                "KIMI_CODE_HOME",
                "GROK_HOME",
                "PI_CODING_AGENT_DIR",
                "OMP_CODING_AGENT_DIR",
                "DSH_HOME",
                "ANTIGRAVITY_HOME",
                "GEMINI_DIR",
                "XDG_CONFIG_HOME",
                "HERMES_HOME",
            ];
            let previous = KEYS
                .into_iter()
                .map(|key| (key, std::env::var_os(key)))
                .collect();
            for key in KEYS {
                std::env::remove_var(key);
            }
            for (key, value) in vars {
                std::env::set_var(key, value);
            }
            Self { previous }
        }
    }

    impl Drop for EnvSteer {
        fn drop(&mut self) {
            for (key, value) in &self.previous {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    #[test]
    fn installs_when_target_is_missing_then_stays_current() {
        let scratch = Scratch::new("install");
        let source = scratch.source();
        let target = scratch.target();

        assert_eq!(
            install_skill_into(&target, &source).unwrap(),
            SkillAction::Written
        );
        assert_eq!(
            std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
            std::fs::read_to_string(source.join("SKILL.md")).unwrap()
        );
        assert!(read_meta(&target).is_some(), "marker must be written");

        // 第二次：内容一致 → 不重写（用 mtime 证明确实没动文件）。
        let before = std::fs::metadata(target.join("SKILL.md"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            install_skill_into(&target, &source).unwrap(),
            SkillAction::Current
        );
        let after = std::fs::metadata(target.join("SKILL.md"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after, "current install must not touch files");
    }

    #[test]
    fn refreshes_managed_copy_and_drops_files_no_longer_shipped() {
        let scratch = Scratch::new("refresh");
        let source = scratch.source();
        let target = scratch.target();
        assert_eq!(
            install_skill_into(&target, &source).unwrap(),
            SkillAction::Written
        );

        // 源换代：改内容、删一个文件、加一个文件。
        std::fs::write(
            source.join("SKILL.md"),
            b"---\nname: ccgui-plugin-creator\n---\nv2\n",
        )
        .unwrap();
        std::fs::remove_file(source.join("references/sdk-api.md")).unwrap();
        std::fs::write(source.join("references/permissions.md"), b"# perms\n").unwrap();
        // 用户自己在目录里放的文件必须留下（不在我们标记的清单里）。
        std::fs::write(target.join("user-notes.md"), b"mine\n").unwrap();

        assert_eq!(
            install_skill_into(&target, &source).unwrap(),
            SkillAction::Written
        );
        assert!(std::fs::read_to_string(target.join("SKILL.md"))
            .unwrap()
            .contains("v2"));
        assert!(
            !target.join("references/sdk-api.md").exists(),
            "stale managed file must go"
        );
        assert!(target.join("references/permissions.md").exists());
        assert!(
            target.join("user-notes.md").exists(),
            "unmanaged file must survive"
        );
        assert_eq!(read_meta(&target).unwrap().files.len(), 2);
    }

    #[test]
    fn leaves_foreign_directory_untouched() {
        let scratch = Scratch::new("conflict");
        let source = scratch.source();
        let target = scratch.target();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("SKILL.md"), b"user's own skill\n").unwrap();

        assert_eq!(
            install_skill_into(&target, &source).unwrap(),
            SkillAction::Conflict
        );
        assert_eq!(
            std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
            "user's own skill\n"
        );
        assert!(!meta_path(&target).exists());

        // 同名路径是个文件时同样不动它。
        let file_target = scratch.dir.join("as-file");
        std::fs::write(&file_target, b"x").unwrap();
        assert_eq!(
            install_skill_into(&file_target, &source).unwrap(),
            SkillAction::Conflict
        );
    }

    #[test]
    fn engine_roots_follow_configured_homes_and_skip_missing_ones() {
        let _guard = crate::paths::HOME_ENV_LOCK.lock();
        let scratch = Scratch::new("roots");
        let claude = scratch.dir.join("claude-home");
        let codex = scratch.dir.join("codex-home");
        let agents = scratch.dir.join("agents-home");

        // 三个 home 都不存在 → 一个目标都不写（不替用户创建引擎目录）。
        std::fs::create_dir_all(&agents).unwrap();
        let steer = EnvSteer::apply(&[
            ("CLAUDE_CONFIG_DIR", &claude),
            ("CODEX_HOME", &codex),
            ("HOME", &agents),
        ]);
        let roots = engine_skill_roots();
        assert!(
            roots.is_empty(),
            "no engine home exists → no targets: {roots:?}"
        );
        drop(steer);

        // 建好三个 home → 三个目标，各取自己的 skills 根。
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::create_dir_all(agents.join(".agents")).unwrap();
        let _steer = EnvSteer::apply(&[
            ("CLAUDE_CONFIG_DIR", &claude),
            ("CODEX_HOME", &codex),
            ("HOME", &agents),
        ]);
        let roots = engine_skill_roots();
        assert!(roots.contains(&claude.join("skills")), "{roots:?}");
        assert!(roots.contains(&codex.join("skills")), "{roots:?}");
        assert!(
            roots.contains(&agents.join(".agents").join("skills")),
            "{roots:?}"
        );
    }

    #[test]
    fn install_writes_every_engine_root_then_reports_current() {
        let _guard = crate::paths::HOME_ENV_LOCK.lock();
        let scratch = Scratch::new("install-all");
        let claude = scratch.dir.join("claude");
        let codex = scratch.dir.join("codex");
        let home = scratch.dir.join("home");
        for dir in [&claude, &codex] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(home.join(".agents")).unwrap();
        let _steer = EnvSteer::apply(&[
            ("CLAUDE_CONFIG_DIR", &claude),
            ("CODEX_HOME", &codex),
            ("HOME", &home),
        ]);

        // 打包资源目录形状：<resource_dir>/skills/<id>/…
        let resource_dir = scratch.dir.join("resource_dir");
        let bundled = resource_dir.join(SKILLS_DIR).join(SKILL_ID);
        std::fs::create_dir_all(bundled.join("references")).unwrap();
        std::fs::write(
            bundled.join("SKILL.md"),
            b"---\nname: ccgui-plugin-creator\n---\n",
        )
        .unwrap();
        std::fs::write(bundled.join("references/sdk-api.md"), b"# sdk\n").unwrap();

        let report = install(Some(&resource_dir));
        assert_eq!(
            report.source.as_deref(),
            Some(bundled.to_string_lossy().as_ref())
        );
        assert_eq!(report.targets.len(), 3, "{:?}", report.targets);
        for target in &report.targets {
            assert!(target.action == SkillAction::Written, "{:?}", target);
            let dir = Path::new(&target.path);
            assert!(dir.join("SKILL.md").is_file(), "{}", target.path);
            assert!(
                dir.join("references/sdk-api.md").is_file(),
                "{}",
                target.path
            );
            assert!(dir.join(META_FILE).is_file(), "{}", target.path);
        }

        // 第二次启动：三个根都报 current（内容哈希一致，零写入）。
        let again = install(Some(&resource_dir));
        assert!(again
            .targets
            .iter()
            .all(|t| t.action == SkillAction::Current));
    }

    #[test]
    fn prefers_packaged_resource_dir_over_dev_fallback() {
        let scratch = Scratch::new("source");
        let resource = scratch.dir.join("resource_dir");
        let bundled = resource.join("skills").join(SKILL_ID);
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(bundled.join("SKILL.md"), b"---\nname: packaged\n---\n").unwrap();
        assert_eq!(skill_source_root(Some(&resource)).unwrap(), bundled);

        // 资源目录里没有 skill（开发模式 / 打包缺资源）：回落到本仓的开发树。
        let empty = scratch.dir.join("no-skills");
        std::fs::create_dir_all(&empty).unwrap();
        let fallback = skill_source_root(Some(&empty)).expect("dev fallback must resolve");
        assert!(fallback.ends_with(Path::new("resources").join(SKILLS_DIR).join(SKILL_ID)));
        assert!(fallback.join("SKILL.md").is_file());
    }

    #[test]
    fn bundled_skill_resource_exists_in_repo() {
        // 打包资源缺失只会在运行时暴露，这里先在本仓把门（含 SKILL.md 与
        // 生成的 SDK 参考；生成物是否最新由前端 vitest 断言）。
        let root =
            skill_source_root(None).expect("bundled skill must resolve from CARGO_MANIFEST_DIR");
        assert!(root.join("SKILL.md").is_file());
        assert!(root.join("references/sdk-api.md").is_file());
    }

    #[test]
    fn startup_workspace_is_absent_for_a_fresh_profile() {
        let scratch = Scratch::new("startup-fresh-profile");
        assert_eq!(registered_self_update_workspace(&scratch.dir).unwrap(), None);
        assert!(!scratch.dir.join("runtime-updates").exists());
        assert!(!scratch.dir.join(".claude").exists());
        assert!(!scratch.dir.join(".agents").exists());
    }

    #[test]
    fn startup_workspace_uses_valid_local_registration() {
        let scratch = Scratch::new("startup-registered-workspace");
        let workspace = scratch.dir.join("checkout");
        std::fs::create_dir_all(workspace.join("scripts")).unwrap();
        std::fs::create_dir_all(workspace.join("src-tauri")).unwrap();
        std::fs::write(workspace.join("scripts/self-update-build.mjs"), b"// fixture").unwrap();
        std::fs::write(workspace.join("src-tauri/tauri.conf.json"), b"{}").unwrap();
        let profile = scratch.dir.join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        assert_eq!(registered_self_update_workspace(&profile).unwrap(), None);
        std::fs::create_dir_all(profile.join("runtime-updates")).unwrap();
        std::fs::write(
            profile.join("runtime-updates/default-source-root.txt"),
            workspace.to_string_lossy().as_bytes(),
        ).unwrap();
        assert_eq!(
            registered_self_update_workspace(&profile).unwrap(),
            Some(dunce::canonicalize(workspace).unwrap()),
        );
    }

    #[test]
    fn startup_workspace_ignores_invalid_missing_and_relative_registrations() {
        let scratch = Scratch::new("startup-invalid-registration");
        assert_eq!(registered_self_update_workspace(&scratch.dir).unwrap(), None);
        std::fs::create_dir_all(scratch.dir.join("runtime-updates")).unwrap();
        let unrecognized = scratch.dir.join("other-project");
        std::fs::create_dir_all(unrecognized.join("src-tauri")).unwrap();
        std::fs::write(unrecognized.join("src-tauri/tauri.conf.json"), b"{}").unwrap();
        let missing = scratch.dir.join("missing/ccgui-custom");
        let values = [
            String::new(),
            "relative/ccgui-custom".to_string(),
            "https://example.invalid/ccgui-custom".to_string(),
            missing.to_string_lossy().into_owned(),
            unrecognized.to_string_lossy().into_owned(),
        ];
        for value in values {
            std::fs::write(
                scratch.dir.join("runtime-updates/default-source-root.txt"),
                &value,
            ).unwrap();
            assert_eq!(registered_self_update_workspace(&scratch.dir).unwrap(), None);
            // Persisted channels can also carry the optional root directly.
            std::fs::write(
                scratch.dir.join("runtime-updates/channel.json"),
                serde_json::to_vec(&serde_json::json!({
                    "version": 1, "working": [], "ready": [],
                    "updateRequest": null, "batch": null, "defaultSourceRoot": value,
                })).unwrap(),
            ).unwrap();
            assert_eq!(registered_self_update_workspace(&scratch.dir).unwrap(), None);
            std::fs::remove_file(scratch.dir.join("runtime-updates/channel.json")).unwrap();
        }
    }

    #[test]
    fn startup_workspace_registration_errors_do_not_expose_paths() {
        let scratch = Scratch::new("startup-registration-error");
        assert_eq!(registered_self_update_workspace(&scratch.dir).unwrap(), None);
        std::fs::create_dir_all(scratch.dir.join("runtime-updates")).unwrap();
        std::fs::write(scratch.dir.join("runtime-updates/channel.json"), b"invalid json").unwrap();
        assert_eq!(
            registered_self_update_workspace(&scratch.dir).unwrap_err(),
            "could not read local self-update registration",
        );
    }

    #[test]
    fn self_update_skill_is_scoped_to_ccgui_custom_and_cleaned_from_global_roots() {
        let scratch = Scratch::new("self-update-workspace-scope");
        let resource_dir = scratch.dir.join("resource_dir");
        let bundled = resource_dir.join(SKILLS_DIR).join(SELF_UPDATE_SKILL_ID);
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(
            bundled.join("SKILL.md"),
            b"---\nname: ccgui-self-update\n---\nscoped\n",
        )
        .unwrap();

        let other_workspace = scratch.dir.join("spellcast");
        std::fs::create_dir_all(&other_workspace).unwrap();
        assert_eq!(self_update_workspace_root(&other_workspace), None);
        let ignored = sync_self_update_skill_for_workspace(Some(&resource_dir), &other_workspace);
        assert!(ignored.targets.is_empty());
        assert!(!other_workspace.join(".claude").exists());
        assert!(!other_workspace.join(".agents").exists());

        let ccgui_workspace = scratch.dir.join("ccgui-custom");
        let nested_subdir = ccgui_workspace.join("src-tauri").join("src").join("engine");
        std::fs::create_dir_all(&nested_subdir).unwrap();
        let report = sync_self_update_skill_for_workspace(Some(&resource_dir), &nested_subdir);
        assert_eq!(report.targets.len(), 2);
        assert!(ccgui_workspace
            .join(".claude/skills")
            .join(SELF_UPDATE_SKILL_ID)
            .join("SKILL.md")
            .is_file());
        assert!(ccgui_workspace
            .join(".agents/skills")
            .join(SELF_UPDATE_SKILL_ID)
            .join("SKILL.md")
            .is_file());

        // Legacy global managed copy is removed cleanly; foreign directory is untouched.
        let global_managed = scratch.dir.join("global-skills").join(SELF_UPDATE_SKILL_ID);
        assert_eq!(
            install_named_skill_into(&global_managed, &bundled, SELF_UPDATE_SKILL_ID).unwrap(),
            SkillAction::Written
        );
        assert!(remove_managed_skill_into(&global_managed, SELF_UPDATE_SKILL_ID).unwrap());
        assert!(!global_managed.exists());

        let foreign = scratch.dir.join("foreign-skills").join(SELF_UPDATE_SKILL_ID);
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("SKILL.md"), b"user-owned\n").unwrap();
        assert!(!remove_managed_skill_into(&foreign, SELF_UPDATE_SKILL_ID).unwrap());
        assert!(foreign.join("SKILL.md").is_file());
    }
}
