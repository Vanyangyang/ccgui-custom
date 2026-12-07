use super::{
    checked_directory, checked_settings_value, confirm_protection, profile_root,
    protection_required, protection_template, ClaudeAccountDraft, ClaudeProfile, PREFIX,
    ROUTE_KEYS,
};
use crate::config::{self, ConfigStore, ProviderSection};
use serde::Serialize;
use serde_json::{Map, Value};
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

const INVALID_DIR: &str = "claude_profile_directory_invalid";
const SETTINGS_ERROR: &str = "claude_profile_settings_unverified";
const MAX_CANDIDATES: usize = 64;
const MAX_ENTRIES: usize = 512;
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Candidate {
    directory: PathBuf,
    name: String,
    has_login_file: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    registered_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Scan {
    directory: PathBuf,
    candidates: Vec<Candidate>,
    can_create: bool,
    truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExistingConfiguration {
    directory: PathBuf,
    has_settings: bool,
    has_history: bool,
    has_login_file: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Discovery {
    #[serde(skip_serializing_if = "Option::is_none")]
    existing: Option<ExistingConfiguration>,
    candidates: Vec<Candidate>,
}

pub(super) fn same_directory(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        let mut right = right.components();
        left.components().all(|left| {
            right.next().is_some_and(|right| {
                left.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
            })
        }) && right.next().is_none()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn is_local_path(path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let std::path::Prefix::Disk(_) = prefix.kind() else {
            return false;
        };
        if path.components().any(|component| {
            matches!(component, Component::Normal(name) if name.to_str().is_none_or(invalid_windows_name))
        }) {
            return false;
        }
        let Some(root) = path.ancestors().last() else {
            return false;
        };
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        // DRIVE_FIXED. A letter alone can be a mapped network drive.
        unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == 3 }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(windows)]
fn invalid_windows_name(name: &str) -> bool {
    if name.ends_with(['.', ' ']) || name.contains(':') || name.chars().any(char::is_control) {
        return true;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(*prefix).is_some_and(|unit| {
            matches!(
                unit,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn normal_metadata(path: &Path) -> Option<Metadata> {
    let metadata = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    (!metadata.file_type().is_symlink()).then_some(metadata)
}

pub(super) fn canonical_profile_directory(path: &Path) -> Option<PathBuf> {
    if !is_local_path(path) || !normal_metadata(path)?.is_dir() {
        return None;
    }
    let canonical = dunce::canonicalize(path).ok()?;
    (is_local_path(&canonical) && same_directory(&canonical, path)).then_some(canonical)
}

pub(super) fn reserved_directory(path: &Path) -> bool {
    let home = crate::paths::home_dir();
    if path.parent().is_none()
        || [&home, &crate::paths::app_home(), &profile_root()]
            .iter()
            .any(|root| same_directory(root, path))
    {
        return true;
    }
    [
        home.join(".claude"),
        crate::engine::engine_home(Some("CLAUDE_CONFIG_DIR"), ".claude"),
    ]
    .iter()
    .any(|reserved| {
        let reserved = dunce::canonicalize(reserved).unwrap_or_else(|_| reserved.clone());
        path.ancestors()
            .any(|parent| same_directory(&reserved, parent))
    })
}

fn original_managed_id(path: &Path) -> Option<String> {
    if !same_directory(path.parent()?, &profile_root()) {
        return None;
    }
    let uuid = uuid::Uuid::parse_str(path.file_name()?.to_str()?).ok()?;
    Some(format!("{PREFIX}{uuid}"))
}

fn profile_in<'a>(profiles: &'a [ClaudeProfile], directory: &Path) -> Option<&'a ClaudeProfile> {
    profiles
        .iter()
        .find(|profile| same_directory(&profile.directory, directory))
}

pub(super) fn has_login_file(directory: &Path) -> bool {
    normal_metadata(&directory.join(".credentials.json"))
        .is_some_and(|meta| meta.is_file() && meta.len() > 0)
}

fn candidate(section: &ProviderSection, directory: PathBuf) -> Option<Candidate> {
    if reserved_directory(&directory)
        || section
            .claude_account_drafts
            .iter()
            .any(|draft| same_directory(&draft.directory, &directory))
    {
        return None;
    }
    let active = profile_in(&section.claude_profiles, &directory);
    let archived = profile_in(&section.claude_archived_profiles, &directory);
    let has_login_file = has_login_file(&directory);
    let native_config = original_managed_id(&directory).is_none()
        && (normal_metadata(&directory.join(".claude.json")).is_some_and(|meta| meta.is_file())
            || (normal_metadata(&directory.join("settings.json"))
                .is_some_and(|meta| meta.is_file())
                && normal_metadata(&directory.join("projects")).is_some_and(|meta| meta.is_dir())));
    if active.is_none() && archived.is_none() && !has_login_file && !native_config {
        return None;
    }
    let name = active
        .or(archived)
        .map(|profile| profile.name.clone())
        .unwrap_or_else(|| {
            directory
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .take(80)
                .collect()
        });
    Some(Candidate {
        directory,
        name,
        has_login_file,
        registered_id: active.map(|profile| profile.id.clone()),
    })
}

fn accepts_new_account(path: &Path) -> bool {
    let Ok(mut entries) = fs::read_dir(path) else {
        return false;
    };
    match entries.next() {
        None => true,
        // An explicitly selected directory can be reused after an abandoned
        // setup left the generated settings behind. Discovery stays unchanged.
        Some(Ok(entry)) if entry.file_name() == "settings.json" && entries.next().is_none() => {
            let path = entry.path();
            if !normal_metadata(&path)
                .is_some_and(|meta| meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES)
            {
                return false;
            }
            let Ok(bytes) = fs::read(path) else {
                return false;
            };
            let Ok(settings) = serde_json::from_slice(&bytes) else {
                return false;
            };
            super::profile_protection_settings(&settings).is_ok_and(|protection| {
                merged_settings(&settings, &protection).is_ok_and(|protected| protected == settings)
            })
        }
        _ => false,
    }
}

fn prospective_directory(input: &Path) -> Option<PathBuf> {
    if !is_local_path(input)
        || !fs::symlink_metadata(input).is_err_and(|error| error.kind() == ErrorKind::NotFound)
    {
        return None;
    }
    let directory = canonical_profile_directory(input.parent()?)?.join(input.file_name()?);
    (!reserved_directory(&directory)).then_some(directory)
}

fn scan_directory(section: &ProviderSection, input: &Path) -> Result<Scan, String> {
    let Some(directory) = canonical_profile_directory(input) else {
        let directory = prospective_directory(input).ok_or(INVALID_DIR)?;
        return Ok(Scan {
            directory,
            candidates: Vec::new(),
            can_create: true,
            truncated: false,
        });
    };
    let mut candidates: Vec<_> = candidate(section, directory.clone()).into_iter().collect();
    let can_create = candidates.is_empty()
        && !reserved_directory(&directory)
        && !section
            .claude_account_drafts
            .iter()
            .any(|draft| same_directory(&draft.directory, &directory))
        && accepts_new_account(&directory);
    let mut entries = fs::read_dir(&directory).map_err(|_| INVALID_DIR)?;
    let mut truncated = false;
    for (index, entry) in entries.by_ref().enumerate() {
        if index == MAX_ENTRIES || candidates.len() == MAX_CANDIDATES {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        if let Some(candidate) =
            canonical_profile_directory(&entry.path()).and_then(|path| candidate(section, path))
        {
            candidates.push(candidate);
        }
    }
    candidates.sort_by(|left, right| left.directory.cmp(&right.directory));
    Ok(Scan {
        directory,
        candidates,
        can_create,
        truncated,
    })
}

fn existing_configuration(input: &Path) -> Option<ExistingConfiguration> {
    let directory = canonical_profile_directory(input)?;
    let has_settings = ["settings.json", ".claude.json"].into_iter().any(|name| {
        normal_metadata(&directory.join(name)).is_some_and(|metadata| metadata.is_file())
    });
    let has_history =
        normal_metadata(&directory.join("projects")).is_some_and(|metadata| metadata.is_dir());
    let has_login_file = has_login_file(&directory);
    (has_settings || has_history || has_login_file).then_some(ExistingConfiguration {
        directory,
        has_settings,
        has_history,
        has_login_file,
    })
}

fn discover_directories(
    section: &ProviderSection,
    home: &Path,
    official_directory: &Path,
    managed_root: &Path,
) -> Discovery {
    let existing = existing_configuration(official_directory);
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut include = |entry: Candidate| {
        if candidates.len() < MAX_CANDIDATES
            && entry.registered_id.is_none()
            && !existing
                .as_ref()
                .is_some_and(|official| same_directory(&official.directory, &entry.directory))
            && !candidates
                .iter()
                .any(|prior| same_directory(&prior.directory, &entry.directory))
        {
            candidates.push(entry);
        }
    };
    if let Ok(entries) = fs::read_dir(home) {
        for entry in entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(".claude-"))
            })
            .take(MAX_ENTRIES)
        {
            if let Some(entry) =
                canonical_profile_directory(&entry.path()).and_then(|path| candidate(section, path))
            {
                include(entry);
            }
        }
    }
    for root in std::iter::once(managed_root).chain(section.claude_profile_scan_root.as_deref()) {
        if let Ok(scan) = scan_directory(section, root) {
            for entry in scan.candidates {
                include(entry);
            }
        }
    }
    candidates.sort_by(|left, right| left.directory.cmp(&right.directory));
    Discovery {
        existing,
        candidates,
    }
}

#[tauri::command]
pub(crate) async fn claude_profile_discover() -> Result<Discovery, String> {
    protection_required()?;
    let config = config::read_config()?;
    Ok(discover_directories(
        &config.claude,
        &crate::paths::home_dir(),
        &crate::engine::engine_home(Some("CLAUDE_CONFIG_DIR"), ".claude"),
        &profile_root(),
    ))
}

#[tauri::command]
pub(crate) async fn claude_profile_scan(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    directory: String,
) -> Result<Scan, String> {
    protection_required()?;
    let section = config::read_config()?.claude;
    let scan = scan_directory(&section, Path::new(directory.trim()))?;
    if section.claude_profile_scan_root.as_ref() != Some(&scan.directory) {
        config::mutate_claude_accounts(&store, |section| {
            section.claude_profile_scan_root = Some(scan.directory.clone());
            Ok(())
        })?;
        config::announce_config(state.emitters.as_ref(), "claude");
    }
    Ok(scan)
}

fn merged_settings(existing: &Value, protection: &Map<String, Value>) -> Result<Value, String> {
    checked_settings_value(existing)?;
    let mut merged = existing.as_object().ok_or(SETTINGS_ERROR)?.clone();
    for (key, required) in protection {
        match key.as_str() {
            "hooks" => {
                let hooks = merged
                    .entry(key)
                    .or_insert_with(|| Value::Object(Map::new()));
                let hooks = hooks.as_object_mut().ok_or(SETTINGS_ERROR)?;
                for (event, entries) in required.as_object().ok_or(SETTINGS_ERROR)? {
                    let handlers = hooks
                        .entry(event)
                        .or_insert_with(|| Value::Array(Vec::new()));
                    let handlers = handlers.as_array_mut().ok_or(SETTINGS_ERROR)?;
                    for needed in entries.as_array().ok_or(SETTINGS_ERROR)? {
                        if !handlers.contains(needed) {
                            handlers.push(needed.clone());
                        }
                    }
                }
            }
            "env" => {
                let env = merged
                    .entry(key)
                    .or_insert_with(|| Value::Object(Map::new()));
                let env = env.as_object_mut().ok_or(SETTINGS_ERROR)?;
                env.extend(required.as_object().ok_or(SETTINGS_ERROR)?.clone());
            }
            _ => {
                if merged
                    .get(key)
                    .is_some_and(|configured| configured != required)
                {
                    return Err(SETTINGS_ERROR.into());
                }
                merged.insert(key.clone(), required.clone());
            }
        }
    }
    Ok(Value::Object(merged))
}

/// Dropped before releasing the configuration lock if saving the catalog fails.
struct SettingsWrite {
    path: PathBuf,
    previous: Option<Vec<u8>>,
    written: Vec<u8>,
    committed: bool,
}

impl Drop for SettingsWrite {
    fn drop(&mut self) {
        if self.committed || !settings_match(&self.path, Some(&self.written)) {
            return;
        }
        if let Some(previous) = self.previous.as_deref() {
            let _ = replace_settings(&self.path, previous, Some(&self.written));
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn settings_match(path: &Path, previous: Option<&[u8]>) -> bool {
    match previous {
        Some(bytes) => normal_metadata(path).is_some_and(|meta| {
            meta.is_file()
                && meta.len() == bytes.len() as u64
                && fs::read(path).as_deref().ok() == Some(bytes)
        }),
        None => fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound),
    }
}

fn replace_settings(path: &Path, bytes: &[u8], previous: Option<&[u8]>) -> io::Result<()> {
    let temp = path.with_file_name(format!(".ccgui-settings-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| {
        if !settings_match(path, previous) {
            return Err(io::Error::other(
                "settings changed while registering the directory",
            ));
        }
        publish_settings_file(&temp, path, previous.is_some())
    });
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(windows)]
fn publish_settings_file(temp: &Path, path: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{MoveFileW, ReplaceFileW, REPLACE_FILE_FLAGS};

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let next = wide(temp);
    let target = wide(path);
    let next = PCWSTR(next.as_ptr());
    let target = PCWSTR(target.as_ptr());
    // Preserve the existing file's security descriptor. A new file must not
    // overwrite a path the user created while the registration was in flight.
    unsafe {
        if replace {
            ReplaceFileW(
                target,
                next,
                PCWSTR::null(),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        } else {
            MoveFileW(next, target)
        }
    }
    .map_err(io::Error::other)
}

#[cfg(not(windows))]
fn publish_settings_file(temp: &Path, path: &Path, replace: bool) -> io::Result<()> {
    if replace {
        fs::set_permissions(temp, fs::metadata(path)?.permissions())?;
        fs::rename(temp, path)
    } else {
        fs::hard_link(temp, path)?;
        let _ = fs::remove_file(temp);
        Ok(())
    }
}

fn protect_directory(
    directory: &Path,
    protection: &Map<String, Value>,
) -> Result<Option<SettingsWrite>, String> {
    let path = directory.join("settings.json");
    let previous = match fs::symlink_metadata(&path) {
        Ok(_)
            if normal_metadata(&path)
                .is_some_and(|meta| meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES) =>
        {
            Some(fs::read(&path).map_err(|_| SETTINGS_ERROR)?)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        _ => return Err(SETTINGS_ERROR.into()),
    };
    let existing = match previous.as_deref() {
        Some(bytes) => serde_json::from_slice(bytes).map_err(|_| SETTINGS_ERROR)?,
        None => Value::Object(Map::new()),
    };
    let updated = merged_settings(&existing, protection)?;
    if updated == existing {
        return Ok(None);
    }
    let written = serde_json::to_vec_pretty(&updated).map_err(|_| SETTINGS_ERROR)?;
    replace_settings(&path, &written, previous.as_deref()).map_err(|_| SETTINGS_ERROR)?;
    Ok(Some(SettingsWrite {
        path,
        previous,
        written,
        committed: false,
    }))
}

struct CreatedDirectory {
    path: PathBuf,
    committed: bool,
}

impl Drop for CreatedDirectory {
    fn drop(&mut self) {
        if !self.committed && canonical_profile_directory(&self.path).is_some() {
            let _ = fs::remove_dir(&self.path);
        }
    }
}

struct RegistrationWrite {
    // Restore or remove settings before trying to remove a newly created directory.
    settings: Option<SettingsWrite>,
    directory: Option<CreatedDirectory>,
}

impl RegistrationWrite {
    fn commit(mut self) {
        if let Some(settings) = self.settings.as_mut() {
            settings.committed = true;
        }
        if let Some(directory) = self.directory.as_mut() {
            directory.committed = true;
        }
    }
}

fn select_directory(
    input: &Path,
    create: bool,
) -> Result<(PathBuf, Option<CreatedDirectory>), String> {
    if let Some(directory) = canonical_profile_directory(input) {
        return Ok((directory, None));
    }
    let directory = create
        .then(|| prospective_directory(input))
        .flatten()
        .ok_or(INVALID_DIR)?;
    fs::create_dir(&directory).map_err(|_| "claude_profile_directory_failed")?;
    let created = CreatedDirectory {
        path: directory.clone(),
        committed: false,
    };
    let canonical = canonical_profile_directory(&directory).ok_or(INVALID_DIR)?;
    Ok((canonical, Some(created)))
}

fn validate_available_name(section: &ProviderSection, name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("claude_profile_invalid_name".into());
    }
    if section.claude_profiles.len() >= 32
        || section
            .claude_profiles
            .iter()
            .any(|profile| profile.name.eq_ignore_ascii_case(name))
        || section
            .claude_local_account_name
            .as_deref()
            .is_some_and(|local| local.eq_ignore_ascii_case(name))
    {
        return Err("claude_profile_name_in_use_or_limit".into());
    }
    Ok(())
}

fn register_directory(
    section: &mut ProviderSection,
    input: &Path,
    name: &str,
    create: bool,
    protection: &Map<String, Value>,
) -> Result<(ClaudeProfile, RegistrationWrite), String> {
    if !section.claude_account_drafts.is_empty() {
        return Err("claude_profile_onboarding_in_progress".into());
    }
    validate_available_name(section, name)?;
    let (directory, created) = select_directory(input, create)?;
    if reserved_directory(&directory) || profile_in(&section.claude_profiles, &directory).is_some()
    {
        return Err("claude_profile_directory_in_use".into());
    }
    let archived = section
        .claude_archived_profiles
        .iter()
        .position(|profile| same_directory(&profile.directory, &directory));
    let eligible = if create {
        accepts_new_account(&directory)
    } else {
        candidate(section, directory.clone()).is_some()
    };
    if !eligible {
        return Err("claude_profile_directory_not_profile".into());
    }
    let id = archived
        .map(|index| section.claude_archived_profiles[index].id.clone())
        .or_else(|| original_managed_id(&directory))
        .unwrap_or_else(|| format!("{PREFIX}{}", uuid::Uuid::new_v4()));
    if section
        .claude_profiles
        .iter()
        .any(|profile| profile.id == id)
    {
        return Err("claude_profile_directory_in_use".into());
    }
    check_profile_local_settings(&directory)?;
    let settings = protect_directory(&directory, protection)?;
    let profile = ClaudeProfile {
        id,
        name: name.into(),
        directory,
    };
    section.claude_account_drafts.push(ClaudeAccountDraft::new(
        profile.clone(),
        uuid::Uuid::new_v4().to_string(),
    ));
    Ok((
        profile,
        RegistrationWrite {
            settings,
            directory: created,
        },
    ))
}

fn promote_verified_draft(
    section: &mut ProviderSection,
    id: &str,
    directory: &Path,
    attempt: &str,
) -> Result<bool, String> {
    if section
        .claude_profiles
        .iter()
        .any(|profile| profile.id == id && same_directory(&profile.directory, directory))
    {
        return Ok(false);
    }
    let index = section
        .claude_account_drafts
        .iter()
        .position(|draft| {
            draft.id == id
                && draft.attempt == attempt
                && same_directory(&draft.directory, directory)
        })
        .ok_or("claude_profile_route_changed")?;
    validate_available_name(section, &section.claude_account_drafts[index].name)?;
    if section
        .claude_profiles
        .iter()
        .any(|profile| profile.id == id || same_directory(&profile.directory, directory))
    {
        return Err("claude_profile_directory_in_use".into());
    }
    let profile = section.claude_account_drafts.remove(index).into_profile();
    section
        .claude_archived_profiles
        .retain(|archived| archived.id != id);
    section.claude_profiles.push(profile);
    Ok(true)
}

fn allocate_directory(
    section: &mut ProviderSection,
    root: &Path,
    name: &str,
    protection: &Map<String, Value>,
) -> Result<(ClaudeProfile, RegistrationWrite), String> {
    fs::create_dir_all(root).map_err(|_| "claude_profile_directory_failed")?;
    let root = canonical_profile_directory(root).ok_or("claude_profile_directory_failed")?;
    let directory = root.join(uuid::Uuid::new_v4().to_string());
    register_directory(section, &directory, name, true, protection)
}

#[tauri::command]
pub(crate) async fn claude_profile_create(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    name: String,
) -> Result<ClaudeProfile, String> {
    protection_required()?;
    let protection = protection_template()?;
    let (profile, changes) = config::mutate_claude_accounts(&store, |section| {
        allocate_directory(section, &profile_root(), name.trim(), &protection)
    })?;
    changes.commit();
    config::announce_config(state.emitters.as_ref(), "claude");
    Ok(profile)
}

#[tauri::command]
pub(crate) async fn claude_profile_register(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    directory: String,
    name: String,
    create: bool,
) -> Result<ClaudeProfile, String> {
    protection_required()?;
    let protection = protection_template()?;
    let (profile, changes) = config::mutate_claude_accounts(&store, |section| {
        register_directory(
            section,
            Path::new(directory.trim()),
            name.trim(),
            create,
            &protection,
        )
    })?;
    changes.commit();
    config::announce_config(state.emitters.as_ref(), "claude");
    Ok(profile)
}

fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum AuthAction {
    #[default]
    Login,
    SetupToken,
}

fn auth_script(directory: &Path, binary: &Path, action: AuthAction, confirm: bool) -> String {
    let routes = ROUTE_KEYS
        .iter()
        .filter(|key| **key != "CLAUDE_CONFIG_DIR")
        .map(|key| format!("'Env:{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let proxy_environment = crate::proxy::approved_proxy_environment()
        .into_iter()
        // Windows environment keys are case-insensitive.
        .filter(|(key, _)| key.as_bytes()[0].is_ascii_uppercase())
        .map(|(key, value)| format!("$env:{key} = {}\n", powershell_quote(value)))
        .collect::<String>();
    let prepare = format!(
        "Remove-Item -LiteralPath {routes} -ErrorAction SilentlyContinue\n\
         $env:CLAUDE_CONFIG_DIR = {}\n\
         {proxy_environment}\
         Set-Location -LiteralPath $env:CLAUDE_CONFIG_DIR -ErrorAction Stop\n",
        powershell_quote(&directory.to_string_lossy()),
    );
    let (arguments, prompt) = match action {
        AuthAction::Login => (
            "auth login",
            "Press Enter to start official Claude login, or Ctrl+C to cancel",
        ),
        AuthAction::SetupToken => (
            "setup-token",
            "Press Enter to generate a Claude setup token, or Ctrl+C to cancel",
        ),
    };
    let command = format!(
        "& {} {arguments}",
        powershell_quote(&binary.to_string_lossy())
    );
    if confirm {
        format!(
            "{prepare}Write-Host ('CLAUDE_CONFIG_DIR = ' + $env:CLAUDE_CONFIG_DIR)\n\
             Write-Host ('HTTPS_PROXY = ' + $env:HTTPS_PROXY)\n\
             Write-Host {}\nif ((Read-Host {}) -eq '') {{ {command} }}",
            powershell_quote(&command),
            powershell_quote(prompt),
        )
    } else {
        format!("{prepare}{command}")
    }
}

struct LoginTarget {
    directory: PathBuf,
    binary: PathBuf,
    draft_attempt: Option<String>,
}

fn login_target(id: &str) -> Result<LoginTarget, String> {
    protection_required()?;
    let section = config::read_config()?.claude;
    let (profile, draft_attempt) = if let Some(profile) = section
        .claude_profiles
        .into_iter()
        .find(|profile| profile.id == id)
    {
        (profile, None)
    } else {
        let draft = section
            .claude_account_drafts
            .into_iter()
            .find(|draft| draft.id == id)
            .ok_or("claude_profile_missing")?;
        let attempt = draft.attempt.clone();
        (draft.into_profile(), Some(attempt))
    };
    let directory = checked_directory(&profile)?;
    validate_protected_settings(&directory)?;
    super::validate_workspace_configuration(&directory)?;
    let settings = crate::settings::read_settings()?;
    let bin = settings
        .bin_override("claude")
        .map(PathBuf::from)
        .ok_or("claude_profile_protection_required")?;
    Ok(LoginTarget {
        directory,
        binary: bin,
        draft_attempt,
    })
}

pub(super) fn validate_protected_settings(directory: &Path) -> Result<(), String> {
    let file = directory.join("settings.json");
    if !normal_metadata(&file)
        .is_some_and(|meta| meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES)
    {
        return Err(SETTINGS_ERROR.into());
    }
    super::checked_settings(&file)?;
    check_profile_local_settings(directory)?;
    confirm_protection(&file)
}

fn check_profile_local_settings(directory: &Path) -> Result<(), String> {
    let path = directory.join("settings.local.json");
    match fs::symlink_metadata(&path) {
        Ok(_)
            if normal_metadata(&path)
                .is_some_and(|meta| meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES) =>
        {
            super::checked_settings(&path)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(SETTINGS_ERROR.into()),
    }
}

#[tauri::command]
pub(crate) async fn claude_profile_login_command(id: String) -> Result<String, String> {
    let LoginTarget {
        directory, binary, ..
    } = login_target(&id)?;
    // A copied command uses the same approved binary as the launch shortcut.
    crate::launch_protection::verify_profile_firewall(&binary).await?;
    Ok(auth_script(&directory, &binary, AuthAction::Login, false))
}

#[tauri::command]
pub(crate) async fn claude_profile_open_powershell(
    id: String,
    action: Option<AuthAction>,
) -> Result<(), String> {
    let LoginTarget {
        directory, binary, ..
    } = login_target(&id)?;
    crate::launch_protection::verify_profile_firewall(&binary).await?;
    super::verify_approved_proxy_available().await?;
    open_powershell(
        &directory,
        &auth_script(&directory, &binary, action.unwrap_or_default(), true),
    )
}

#[tauri::command]
pub(crate) async fn claude_profile_check_login(
    state: tauri::State<'_, crate::AppState>,
    store: tauri::State<'_, ConfigStore>,
    id: String,
) -> Result<bool, String> {
    let LoginTarget {
        directory,
        binary,
        draft_attempt,
    } = login_target(&id)?;
    let Some(credential_stamp) = login_file_stamp(&directory) else {
        return Ok(false);
    };
    crate::launch_protection::verify_profile_firewall(&binary).await?;
    super::verify_approved_proxy_available().await?;
    // Check the official CLI's status in this directory, separately from the
    // interactive terminal. The only value returned to the caller is a boolean.
    if !super::read_native_login_status(&binary, &directory, &directory).await? {
        return Ok(false);
    }
    if let Some(attempt) = draft_attempt {
        let promoted = config::mutate_claude_accounts(&store, |section| {
            if canonical_profile_directory(&directory).is_none() {
                return Err(INVALID_DIR.into());
            }
            validate_protected_settings(&directory)?;
            super::validate_workspace_configuration(&directory)?;
            if login_file_stamp(&directory).as_ref() != Some(&credential_stamp) {
                return Err("claude_profile_login_check_failed".into());
            }
            promote_verified_draft(section, &id, &directory, &attempt)
        })?;
        if promoted {
            config::announce_config(state.emitters.as_ref(), "claude");
            crate::history::reader::rescan_sessions(state);
        }
    }
    Ok(true)
}

fn login_file_stamp(directory: &Path) -> Option<(u64, std::time::SystemTime)> {
    let metadata = normal_metadata(&directory.join(".credentials.json"))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return None;
    }
    Some((metadata.len(), metadata.modified().ok()?))
}

#[cfg(windows)]
fn open_powershell(directory: &Path, script: &str) -> Result<(), String> {
    use base64::Engine;
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_CONSOLE, PROCESS_INFORMATION, STARTUPINFOW,
    };

    let encoded = base64::engine::general_purpose::STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let executable = crate::launch_protection::powershell_exe();
    let mut command = OsString::from("\"");
    command.push(&executable);
    command.push(format!(
        "\" -NoLogo -NoProfile -NoExit -EncodedCommand {encoded}"
    ));
    let wide = |value: &OsStr| value.encode_wide().chain([0]).collect::<Vec<_>>();
    let executable = wide(executable.as_os_str());
    let directory = wide(directory.as_os_str());
    let mut command = wide(&command);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();

    // Use the new console's standard streams. Inheriting host handles could
    // expose an official CLI token through a redirected host log.
    unsafe {
        CreateProcessW(
            PCWSTR(executable.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE,
            None,
            PCWSTR(directory.as_ptr()),
            &startup,
            &mut child,
        )
        .map_err(|_| "claude_profile_powershell_failed".to_owned())?;
        let _ = CloseHandle(child.hThread);
        let _ = CloseHandle(child.hProcess);
    }
    Ok(())
}

#[cfg(not(windows))]
fn open_powershell(_directory: &Path, _script: &str) -> Result<(), String> {
    Err("claude_profile_protection_required".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("claude-profile-scan-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(dunce::canonicalize(path).unwrap())
        }

        fn directory(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture_protection() -> Map<String, Value> {
        super::super::profile_protection_settings(&json!({
            "hooks": {"UserPromptSubmit": [{"hooks": [
                {"type": "command", "command": "node C:/claude-supervisor/scripts/hook.mjs --prompt-gate"}
            ]}]},
            "permissions": {"deny": ["Bash(curl:*)"]},
            "env": {"CLAUDE_CODE_OAUTH_TOKEN": "fixture-only"},
        })).unwrap()
    }

    #[test]
    fn abandoned_settings_only_directory_is_reusable_when_explicitly_selected() {
        let scratch = Scratch::new();
        let directory = scratch.directory("selected");
        let protection = fixture_protection();
        let mut section = ProviderSection::default();
        let (draft, changes) =
            register_directory(&mut section, &directory, "First", true, &protection).unwrap();
        changes.commit();
        assert!(!scan_directory(&section, &directory).unwrap().can_create);

        super::super::discard_account_draft(&mut section, &draft.id).unwrap();
        assert!(directory.join("settings.json").is_file());
        assert!(scan_directory(&section, &scratch.0)
            .unwrap()
            .candidates
            .is_empty());
        assert!(scan_directory(&section, &directory).unwrap().can_create);
        let unrelated = scratch.directory("unrelated");
        fs::write(unrelated.join("settings.json"), b"{}").unwrap();
        assert!(!scan_directory(&section, &unrelated).unwrap().can_create);
        let (_, changes) =
            register_directory(&mut section, &directory, "Second", true, &protection).unwrap();
        assert!(changes.settings.is_none());
        changes.commit();
        assert!(section.claude_profiles.is_empty());
        assert_eq!(section.claude_account_drafts[0].name, "Second");
    }

    #[test]
    fn promotion_keeps_legacy_draft_if_the_formal_list_conflicts() {
        let scratch = Scratch::new();
        let directory = scratch.directory("selected");
        let draft = ClaudeProfile {
            id: "draft".into(),
            name: "Selected".into(),
            directory: directory.clone(),
        };
        let mut section = ProviderSection {
            claude_account_drafts: vec![ClaudeAccountDraft::new(draft, "attempt".into())],
            claude_profiles: (0..32)
                .map(|index| ClaudeProfile {
                    id: format!("existing-{index}"),
                    name: format!("Existing {index}"),
                    directory: scratch.0.join(format!("existing-{index}")),
                })
                .collect(),
            ..ProviderSection::default()
        };
        let promote = |section: &mut ProviderSection| {
            promote_verified_draft(section, "draft", &directory, "attempt")
        };
        assert_eq!(
            promote(&mut section).unwrap_err(),
            "claude_profile_name_in_use_or_limit"
        );
        section.claude_profiles.truncate(1);
        section.claude_profiles[0].name = "SELECTED".into();
        assert_eq!(
            promote(&mut section).unwrap_err(),
            "claude_profile_name_in_use_or_limit"
        );
        section.claude_profiles[0].name = "Other".into();
        section.claude_profiles[0].directory = directory.clone();
        assert_eq!(
            promote(&mut section).unwrap_err(),
            "claude_profile_directory_in_use"
        );
        assert_eq!(section.claude_account_drafts.len(), 1);
        section.claude_profiles.clear();
        assert!(promote(&mut section).unwrap());
    }

    #[test]
    fn discovery_reports_the_existing_official_directory_and_only_local_profile_candidates() {
        let scratch = Scratch::new();
        let official = scratch.directory(".claude");
        let settings = official.join("settings.json");
        fs::write(&settings, r#"{"model":"sonnet"}"#).unwrap();
        fs::create_dir(official.join("projects")).unwrap();
        let work = scratch.directory(".claude-work");
        fs::write(work.join(".credentials.json"), "fixture-only").unwrap();
        let unrelated = scratch.directory("unrelated");
        fs::write(unrelated.join(".credentials.json"), "fixture-only").unwrap();
        let retained_root = scratch.directory("past-selection");
        let retained = scratch.directory("past-selection/second");
        fs::write(retained.join(".claude.json"), "{}").unwrap();
        let managed = scratch.0.join("managed");
        let section = ProviderSection {
            claude_profile_scan_root: Some(retained_root),
            ..ProviderSection::default()
        };

        let found = discover_directories(&section, &scratch.0, &official, &managed);
        let official_status = found.existing.unwrap();
        assert_eq!(official_status.directory, official);
        assert!(official_status.has_settings && official_status.has_history);
        assert!(!official_status.has_login_file);
        assert_eq!(
            found
                .candidates
                .into_iter()
                .map(|item| item.directory)
                .collect::<Vec<_>>(),
            vec![work, retained]
        );
        assert_eq!(
            fs::read_to_string(settings).unwrap(),
            r#"{"model":"sonnet"}"#
        );
        assert!(!managed.exists());
    }

    #[test]
    fn new_profiles_are_allocated_below_the_managed_root_without_copying_login() {
        let scratch = Scratch::new();
        let root = scratch.0.join("managed");
        let mut section = ProviderSection::default();
        let protection = fixture_protection();
        let (a, first) = allocate_directory(&mut section, &root, "Account A", &protection).unwrap();
        first.commit();
        assert!(matches!(
            allocate_directory(&mut section, &root, "Account B", &protection),
            Err(error) if error == "claude_profile_onboarding_in_progress"
        ));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert!(section.claude_profiles.is_empty());
        let abandoned = section.claude_account_drafts.remove(0);
        section
            .claude_account_drafts
            .push(ClaudeAccountDraft::new(a.clone(), "new-attempt".into()));
        assert!(
            promote_verified_draft(&mut section, &a.id, &a.directory, &abandoned.attempt).is_err()
        );
        assert!(
            promote_verified_draft(&mut section, &a.id, &root.join("another"), "new-attempt")
                .is_err()
        );
        assert!(section.claude_profiles.is_empty());
        assert!(promote_verified_draft(&mut section, &a.id, &a.directory, "new-attempt").unwrap());
        assert!(!promote_verified_draft(&mut section, &a.id, &a.directory, "new-attempt").unwrap());
        let (b, second) =
            allocate_directory(&mut section, &root, "Account B", &protection).unwrap();
        second.commit();
        assert_ne!(a.id, b.id);
        assert_ne!(a.directory, b.directory);
        for (profile, name) in [(&a, "Account A"), (&b, "Account B")] {
            assert_eq!(profile.directory.parent(), Some(root.as_path()));
            assert_eq!(profile.name, name);
            assert!(profile.directory.join("settings.json").is_file());
            assert!(!profile.directory.join(".credentials.json").exists());
        }
        let reloaded: ProviderSection =
            serde_json::from_slice(&serde_json::to_vec(&section).unwrap()).unwrap();
        assert_eq!(reloaded.claude_account_drafts[0].id, b.id);
        assert_eq!(reloaded.claude_profiles, vec![a]);
    }

    #[test]
    fn scans_only_the_selected_directory_and_direct_claude_candidates() {
        let scratch = Scratch::new();
        let profile = scratch.directory("logged-in");
        fs::write(profile.join(".credentials.json"), "fixture-only").unwrap();
        let generic = scratch.directory("generic");
        fs::write(generic.join("settings.json"), "{}").unwrap();
        let nested = scratch.directory("generic/deep");
        fs::write(nested.join(".claude.json"), "{}").unwrap();
        let empty = scratch.directory("empty");
        let section = ProviderSection::default();
        let scan = scan_directory(&section, &scratch.0).unwrap();
        assert_eq!(scan.candidates.len(), 1);
        assert_eq!(scan.candidates[0].directory, profile);
        assert!(scan.candidates[0].has_login_file);
        assert!(scan.candidates[0].registered_id.is_none());
        assert!(!scan.can_create);
        assert!(scan_directory(&section, &empty).unwrap().can_create);
        assert!(!profile.join("settings.json").exists());
        assert!(!generic.join(".credentials.json").exists());
    }

    #[test]
    fn registration_preserves_settings_and_reuses_archived_id_after_reload() {
        let scratch = Scratch::new();
        let directory = scratch.directory("official-account");
        let file = directory.join("settings.json");
        let login = directory.join(".credentials.json");
        fs::write(&login, "fixture-only").unwrap();
        fs::write(&file, r#"{"model":"sonnet","env":{"USER_SETTING":"keep"}}"#).unwrap();
        let mut section = ProviderSection::default();
        let protection = fixture_protection();
        let (original, changes) =
            register_directory(&mut section, &directory, "Account A", false, &protection).unwrap();
        changes.commit();
        let data: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(data["model"], "sonnet");
        assert_eq!(data["env"]["USER_SETTING"], "keep");
        assert!(data["env"].get("CLAUDE_CODE_OAUTH_TOKEN").is_none());
        assert_eq!(fs::read_to_string(&login).unwrap(), "fixture-only");
        assert!(
            register_directory(&mut section, &directory, "Duplicate", false, &protection).is_err()
        );
        let attempt = section.claude_account_drafts[0].attempt.clone();
        assert!(promote_verified_draft(&mut section, &original.id, &directory, &attempt).unwrap());
        section
            .claude_archived_profiles
            .push(section.claude_profiles.remove(0));
        section.claude_profile_scan_root = Some(scratch.0.clone());
        let mut reloaded: ProviderSection =
            serde_json::from_slice(&serde_json::to_vec(&section).unwrap()).unwrap();
        assert_eq!(reloaded.claude_profile_scan_root, Some(scratch.0.clone()));
        let (restored, changes) = register_directory(
            &mut reloaded,
            &directory,
            "Account A restored",
            false,
            &protection,
        )
        .unwrap();
        assert_eq!(restored.id, original.id);
        assert!(changes.settings.is_none());
        changes.commit();
        assert!(reloaded.claude_profiles.is_empty());
        assert_eq!(reloaded.claude_archived_profiles, vec![original]);
        let attempt = reloaded.claude_account_drafts[0].attempt.clone();
        assert!(promote_verified_draft(&mut reloaded, &restored.id, &directory, &attempt).unwrap());
        assert!(reloaded.claude_archived_profiles.is_empty());
        assert_eq!(reloaded.claude_profiles, vec![restored]);
    }

    #[test]
    fn restores_storage_on_failed_catalog_save_and_refuses_conflicting_proxy() {
        let scratch = Scratch::new();
        let directory = scratch.directory("existing");
        let file = directory.join("settings.json");
        let original = "{\n  \"model\": \"sonnet\"\n}";
        fs::write(&file, original).unwrap();
        let protection = fixture_protection();
        let edit = protect_directory(&directory, &protection).unwrap().unwrap();
        assert_ne!(fs::read_to_string(&file).unwrap(), original);
        drop(edit);
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        let bad = r#"{"env":{"HTTPS_PROXY":"http://127.0.0.1:1"}}"#;
        fs::write(&file, bad).unwrap();
        assert!(protect_directory(&directory, &protection).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), bad);
    }

    #[test]
    fn prepares_the_selected_directory_and_proxy_and_waits_for_enter() {
        let login = auth_script(
            Path::new("C:/Claude/O'Brien $work"),
            Path::new("C:/Apps/Claude Code/claude.exe"),
            AuthAction::Login,
            true,
        );
        assert!(login.contains("'C:/Claude/O''Brien $work'"));
        assert!(login.contains(crate::proxy::APPROVED_LAUNCH_PROXY));
        assert!(login.contains("'Env:CLAUDE_CODE_OAUTH_TOKEN'"));
        assert!(login.contains("if ((Read-Host"));
        assert!(login.ends_with("{ & 'C:/Apps/Claude Code/claude.exe' auth login }"));
        let copied = auth_script(
            Path::new("C:/Claude/account-b"),
            Path::new("C:/Apps/claude.exe"),
            AuthAction::Login,
            false,
        );
        assert!(copied.ends_with("& 'C:/Apps/claude.exe' auth login"));
    }

    #[test]
    fn offers_setup_token_in_the_same_protected_terminal_without_capturing_output() {
        let action: AuthAction = serde_json::from_str(r#""setup-token""#).unwrap();
        let script = auth_script(
            Path::new("C:/Claude/account-b"),
            Path::new("C:/Apps/claude.exe"),
            action,
            true,
        );
        assert!(script.contains("$env:CLAUDE_CONFIG_DIR = 'C:/Claude/account-b'"));
        assert!(script.contains(crate::proxy::APPROVED_LAUNCH_PROXY));
        assert!(script.contains("Read-Host 'Press Enter to generate a Claude setup token"));
        assert!(script.ends_with("{ & 'C:/Apps/claude.exe' setup-token }"));
        assert!(!script.contains("auth login"));
        assert!(serde_json::from_str::<AuthAction>(r#""--print""#).is_err());
    }

    #[test]
    fn rejects_overrides_in_the_local_profile_file_and_rolls_back_new_directories() {
        let scratch = Scratch::new();
        let existing = scratch.directory("external");
        let local_settings = existing.join("settings.local.json");
        fs::write(existing.join(".claude.json"), "{}").unwrap();
        fs::write(&local_settings, r#"{"env":{"NO_PROXY":"*"}}"#).unwrap();
        let mut section = ProviderSection::default();
        let protection = fixture_protection();
        assert!(
            register_directory(&mut section, &existing, "Existing", false, &protection).is_err()
        );
        assert!(section.claude_profiles.is_empty());
        assert!(!existing.join("settings.json").exists());
        let created = scratch.0.join("new-account");
        let scan = scan_directory(&section, &created).unwrap();
        assert!(scan.can_create);
        assert!(!created.exists());
        let (_, changes) =
            register_directory(&mut section, &created, "New", true, &protection).unwrap();
        assert!(created.join("settings.json").is_file());
        drop(changes);
        assert!(!created.exists());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_windows_aliases_and_reserved_roots_as_profile_targets() {
        assert!(reserved_directory(&crate::paths::home_dir()));
        assert!(reserved_directory(&crate::paths::app_home()));
        assert!(reserved_directory(&profile_root()));
        for name in ["NUL", "con.json", "Com1", "lpt³", "folder. ", "folder:ads"] {
            assert!(invalid_windows_name(name), "{name}");
        }
        assert!(!invalid_windows_name("claude-account"));
    }
}
