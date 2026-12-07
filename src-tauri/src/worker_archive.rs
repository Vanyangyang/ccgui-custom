//! Read-only, profile-bound access to physically retired worker journals.
//! No process or executable liveness is required. Cached metadata describes the
//! validated snapshot at open; reads fail if any archive file subsequently changes.

use crate::runtime_events::{EventEnvelope, ReplayBatch};
use crate::task_worker::{Command, EngineCursor, Outcome, WorkerError, WorkerManifest, PROTOCOL};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{File, Metadata};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

const MANIFEST_BYTES: usize = 64 * 1024;
const EVENT_BYTES: usize = 128 * 1024 * 1024 + 1024;
const RECEIPT_BYTES: usize = 16 * 1024 * 1024;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_EVENTS: usize = 1_000_000;
const INDEX_BYTES: usize = 32 * 1024 * 1024;
const MAX_REQUESTS: usize = 8192;
const MAX_RUN_ALIASES: usize = 16384;
// Every command writes accepted + completed; retirement legitimately repeats
// its completed receipt after atomically retiring the manifest.
const MAX_RECEIPT_RECORDS: usize = MAX_REQUESTS * 3;
const MAX_WORKERS: usize = 65_536;
const MAX_CLEANUP_SCAN: usize = 131_072;
const MAX_INDEXED_PROFILES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TerminalOutcome {
    pub status: &'static str,
    pub run_id: String,
    pub engine: String,
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TerminalLookup {
    Outcome(TerminalOutcome),
    /// The unique retired archive for this run passed full integrity validation
    /// and contains no valid matching terminal event; retired archives are
    /// immutable so retrying cannot produce one.
    RetiredWithoutTerminal,
    /// No retired archive definitively settles this run (e.g., worker is still
    /// live, or no archive directory exists for this run).
    NotFound,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CleanupPolicy {
    pub dead_manifest_grace: Duration,
    pub max_archive_age: Duration,
    pub max_retained_archives: usize,
    pub min_protected_age: Duration,
}

impl Default for CleanupPolicy {
    fn default() -> Self {
        Self {
            dead_manifest_grace: Duration::from_secs(10 * 60),
            max_archive_age: Duration::from_secs(14 * 24 * 3600),
            max_retained_archives: 1000,
            min_protected_age: Duration::from_secs(24 * 3600),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CleanupReport {
    pub retired_dead_manifests: usize,
    pub removed_archives: usize,
}

struct IndexedLive {
    base_run_id: String,
    stamp: Stamp,
}

#[derive(Default)]
struct ProfileInventory {
    retired: HashMap<String, String>,
    by_run: HashMap<String, Vec<String>>,
    live: HashMap<String, IndexedLive>,
    live_by_run: HashMap<String, Vec<String>>,
}

impl ProfileInventory {
    fn push_index(map: &mut HashMap<String, Vec<String>>, run_id: &str, worker_id: &str) {
        let entry = map.entry(run_id.to_owned()).or_default();
        if !entry.iter().any(|existing| existing == worker_id) {
            entry.push(worker_id.to_owned());
        }
    }

    fn remove_index(map: &mut HashMap<String, Vec<String>>, run_id: &str, worker_id: &str) {
        if let Some(list) = map.get_mut(run_id) {
            list.retain(|existing| existing != worker_id);
            if list.is_empty() {
                map.remove(run_id);
            }
        }
    }

    fn insert_retired(&mut self, worker_id: String, base_run_id: String) {
        self.remove_live(&worker_id);
        if let Some(prev_run) = self.retired.insert(worker_id.clone(), base_run_id.clone()) {
            if prev_run != base_run_id {
                Self::remove_index(&mut self.by_run, &prev_run, &worker_id);
            }
        }
        Self::push_index(&mut self.by_run, &base_run_id, &worker_id);
    }

    fn insert_live(&mut self, worker_id: String, base_run_id: String, stamp: Stamp) {
        if let Some(prev) = self.live.insert(
            worker_id.clone(),
            IndexedLive {
                base_run_id: base_run_id.clone(),
                stamp,
            },
        ) {
            if prev.base_run_id != base_run_id {
                Self::remove_index(&mut self.live_by_run, &prev.base_run_id, &worker_id);
            }
        }
        Self::push_index(&mut self.live_by_run, &base_run_id, &worker_id);
    }

    fn remove_live(&mut self, worker_id: &str) {
        if let Some(prev) = self.live.remove(worker_id) {
            Self::remove_index(&mut self.live_by_run, &prev.base_run_id, worker_id);
        }
    }

    fn remove_retired(&mut self, worker_id: &str) {
        if let Some(prev_run) = self.retired.remove(worker_id) {
            Self::remove_index(&mut self.by_run, &prev_run, worker_id);
        }
    }

    fn remove_worker(&mut self, worker_id: &str) {
        self.remove_live(worker_id);
        self.remove_retired(worker_id);
    }
}

static RUN_INDEX: LazyLock<Mutex<HashMap<PathBuf, ProfileInventory>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn invalidate_index_profile(workers: &Path) {
    let mut guard = RUN_INDEX.lock().unwrap_or_else(|p| p.into_inner());
    guard.remove(workers);
}

fn invalidate_index_worker(workers: &Path, worker_id: &str) {
    let mut guard = RUN_INDEX.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(inv) = guard.get_mut(workers) {
        inv.remove_worker(worker_id);
    }
}

fn belongs_to_run(original: &str, requested: &str) -> bool {
    requested == original
        || requested
            .strip_prefix(original)
            .and_then(|suffix| suffix.strip_prefix("-c"))
            .is_some_and(|number| {
                !number.starts_with('0')
                    && number.bytes().all(|byte| byte.is_ascii_digit())
                    && number.parse::<u64>().is_ok()
            })
}

fn candidate_base_run_ids(requested: &str) -> [Option<&str>; 2] {
    let base = requested.rsplit_once("-c").and_then(|(prefix, number)| {
        (!prefix.is_empty()
            && !number.is_empty()
            && !number.starts_with('0')
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && number.parse::<u64>().is_ok())
        .then_some(prefix)
    });
    [Some(requested), base]
}

fn read_manifest_for_index(path: &Path) -> Result<(Stamp, WorkerManifest), String> {
    let meta =
        std::fs::symlink_metadata(path).map_err(|_| "Read archive manifest metadata failed")?;
    if !meta.is_file() || redirected(&meta) {
        return Err("Archive manifest must be a regular, non-redirected file".into());
    }
    let stamp = Stamp::from(&meta)?;
    if stamp.length > MANIFEST_BYTES as u64 {
        return Err("Retired worker manifest exceeds its size limit".into());
    }
    let mut file = File::open(path).map_err(|_| "Open archive manifest failed")?;
    if Stamp::from(
        &file
            .metadata()
            .map_err(|_| "Read open archive manifest metadata failed")?,
    )? != stamp
    {
        return Err("Archive manifest changed while opening".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Read retired worker manifest failed")?;
    if bytes.len() > MANIFEST_BYTES {
        return Err("Retired worker manifest exceeds its size limit".into());
    }
    let manifest: WorkerManifest =
        serde_json::from_slice(&bytes).map_err(|_| "Retired worker manifest is invalid")?;
    let after = std::fs::symlink_metadata(path)
        .map_err(|_| "Verify archive manifest metadata failed")?;
    if !after.is_file() || redirected(&after) || Stamp::from(&after)? != stamp {
        return Err("Archive manifest changed while reading".into());
    }
    Ok((stamp, manifest))
}

fn sync_inventory(workers: &Path, inv: &mut ProfileInventory) -> Result<(), String> {
    let mut seen = HashSet::new();
    for (index, entry) in std::fs::read_dir(workers)
        .map_err(|_| "Read worker archive inventory failed")?
        .enumerate()
    {
        if index >= MAX_WORKERS {
            return Err("Worker archive inventory exceeds its limit".into());
        }
        let entry = entry.map_err(|_| "Read worker archive entry failed")?;
        let Some(id) = entry
            .file_name()
            .to_str()
            .map(str::to_owned)
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        seen.insert(id.clone());
        // Already-indexed retired workers are immutable; skip all per-directory
        // syscalls until a specific run actually matches this worker.
        if inv.retired.contains_key(&id) {
            continue;
        }
        let dir = workers.join(&id);
        let Ok(dir_meta) = std::fs::symlink_metadata(&dir) else {
            inv.remove_live(&id);
            continue;
        };
        if !dir_meta.is_dir() || redirected(&dir_meta) {
            inv.remove_live(&id);
            continue;
        }
        let live_path = dir.join("manifest.json");
        match std::fs::symlink_metadata(&live_path) {
            Ok(meta) => {
                if meta.is_file() && !redirected(&meta) {
                    if let Ok(stamp) = Stamp::from(&meta) {
                        if inv.live.get(&id).is_some_and(|existing| existing.stamp == stamp) {
                            continue;
                        }
                    }
                    if let Ok((stamp, manifest)) = read_manifest_for_index(&live_path) {
                        if valid_id(&manifest.run_id) {
                            inv.insert_live(id, manifest.run_id, stamp);
                        }
                    }
                }
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                inv.remove_live(&id);
            }
            Err(_) => continue,
        }
        let retired_path = dir.join("manifest.retired.json");
        if let Ok(meta) = std::fs::symlink_metadata(&retired_path) {
            if meta.is_file() && !redirected(&meta) {
                if let Ok((_, manifest)) = read_manifest_for_index(&retired_path) {
                    if valid_id(&manifest.run_id) {
                        inv.insert_retired(id, manifest.run_id);
                    }
                }
            }
        }
    }
    let stale: Vec<String> = inv
        .retired
        .keys()
        .chain(inv.live.keys())
        .filter(|id| !seen.contains(*id))
        .cloned()
        .collect();
    for id in stale {
        inv.remove_worker(&id);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn terminal_outcome(
    profile: &Path,
    run_id: &str,
    engine: &str,
    session_id: &str,
    workspace_path: &str,
) -> Result<Option<TerminalOutcome>, String> {
    match lookup_terminal_outcome(profile, run_id, engine, session_id, workspace_path)? {
        TerminalLookup::Outcome(outcome) => Ok(Some(outcome)),
        TerminalLookup::RetiredWithoutTerminal | TerminalLookup::NotFound => Ok(None),
    }
}

/// Old journals do not persist workspace identity. The caller must independently
/// verify session ownership; this result attests only the identities it returns.
pub(crate) fn lookup_terminal_outcome(
    profile: &Path,
    run_id: &str,
    engine: &str,
    session_id: &str,
    workspace_path: &str,
) -> Result<TerminalLookup, String> {
    if !valid_id(run_id)
        || engine.is_empty()
        || engine.len() > 64
        || session_id.is_empty()
        || session_id.len() > 256
        || workspace_path.is_empty()
        || workspace_path.len() > 32768
        || [engine, session_id, workspace_path]
            .iter()
            .any(|value| value.contains('\0'))
        || !plain_absolute(profile)
    {
        return Err("Invalid worker terminal identity".into());
    }
    for ancestor in profile.ancestors() {
        checked_directory(ancestor)?;
    }
    let runtime = profile.join("runtime");
    let workers = runtime.join("task-workers");
    for directory in [&runtime, &workers] {
        match std::fs::symlink_metadata(directory) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(TerminalLookup::NotFound);
            }
            _ => checked_directory(directory)?,
        }
    }

    let candidates = candidate_base_run_ids(run_id);
    for attempt in 0..2 {
        let (live_ids, retired_ids) = {
            let mut guard = RUN_INDEX.lock().unwrap_or_else(|p| p.into_inner());
            if guard.len() >= MAX_INDEXED_PROFILES && !guard.contains_key(&workers) {
                if let Some(evict) = guard.keys().next().cloned() {
                    guard.remove(&evict);
                }
            }
            let inv = guard.entry(workers.clone()).or_default();
            sync_inventory(&workers, inv)?;
            let mut live_ids = Vec::new();
            let mut retired_ids = Vec::new();
            for key in candidates.iter().flatten() {
                if let Some(ids) = inv.live_by_run.get(*key) {
                    live_ids.extend(ids.iter().cloned());
                }
                if let Some(ids) = inv.by_run.get(*key) {
                    retired_ids.extend(ids.iter().cloned());
                }
            }
            (live_ids, retired_ids)
        };

        let mut stale_detected = false;
        for id in &live_ids {
            match std::fs::symlink_metadata(workers.join(id).join("manifest.json")) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    invalidate_index_worker(&workers, id);
                    stale_detected = true;
                }
                _ => return Ok(TerminalLookup::NotFound),
            }
        }
        if stale_detected && attempt == 0 {
            continue;
        }

        let mut verified_retired = Vec::new();
        for id in retired_ids {
            let dir = workers.join(&id);
            match std::fs::symlink_metadata(dir.join("manifest.json")) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Ok(TerminalLookup::NotFound),
            }
            match std::fs::symlink_metadata(dir.join("manifest.retired.json")) {
                Ok(_) => {
                    if !verified_retired.iter().any(|existing| existing == &id) {
                        verified_retired.push(id);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    invalidate_index_worker(&workers, &id);
                    stale_detected = true;
                }
                Err(_) => return Err("Read retired worker manifest failed".into()),
            }
        }
        if stale_detected && attempt == 0 {
            continue;
        }

        if verified_retired.len() > 1 {
            return Err("Worker terminal run has ambiguous archives".into());
        }
        let Some(id) = verified_retired.into_iter().next() else {
            return Ok(TerminalLookup::NotFound);
        };
        let archive = open(profile, &id)?;
        if !belongs_to_run(&archive.manifest.run_id, run_id) {
            invalidate_index_worker(&workers, &id);
            if attempt == 0 {
                continue;
            }
            return Ok(TerminalLookup::NotFound);
        }
        return match archive.terminal_outcome(run_id, engine, session_id)? {
            Some(outcome) => Ok(TerminalLookup::Outcome(outcome)),
            None => Ok(TerminalLookup::RetiredWithoutTerminal),
        };
    }
    Ok(TerminalLookup::NotFound)
}

fn latest_worker_activity(directory: &Path) -> Option<SystemTime> {
    let mut latest: Option<SystemTime> = None;
    for filename in [
        "manifest.json",
        "manifest.retired.json",
        "events.jsonl",
        "receipts.jsonl",
    ] {
        if let Ok(meta) = std::fs::symlink_metadata(directory.join(filename)) {
            if let Ok(modified) = meta.modified() {
                latest = Some(latest.map_or(modified, |prev| prev.max(modified)));
            }
        }
    }
    if latest.is_none() {
        latest = std::fs::symlink_metadata(directory)
            .ok()
            .and_then(|meta| meta.modified().ok());
    }
    latest
}

fn remove_retired_worker_dir(directory: &Path) -> bool {
    if checked_directory(directory).is_err() {
        return false;
    }
    match std::fs::symlink_metadata(directory.join("manifest.json")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return false,
    }
    for filename in [
        "manifest.retired.json",
        "manifest.pending",
        "events.jsonl",
        "receipts.jsonl",
    ] {
        let path = directory.join(filename);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !meta.is_file() || redirected(&meta) {
                    return false;
                }
                if std::fs::remove_file(&path).is_err() {
                    return false;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    std::fs::remove_dir(directory).is_ok()
}

/// Retire stale manifests belonging to confirmed dead worker processes and prune
/// expired retired archive directories beyond the retention policy.
/// Never touches live workers, protected worker IDs, redirected paths, or
/// directories containing unexpected files.
pub(crate) fn cleanup_task_workers(
    profile: &Path,
    protected_worker_ids: &HashSet<String>,
    policy: CleanupPolicy,
    now: SystemTime,
) -> Result<CleanupReport, String> {
    if !plain_absolute(profile) {
        return Err("Invalid cleanup profile".into());
    }
    for ancestor in profile.ancestors() {
        checked_directory(ancestor)?;
    }
    let runtime = profile.join("runtime");
    let workers = runtime.join("task-workers");
    for directory in [&runtime, &workers] {
        match std::fs::symlink_metadata(directory) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(CleanupReport::default());
            }
            _ => checked_directory(directory)?,
        }
    }

    let mut report = CleanupReport::default();
    let mut retired_entries: Vec<(String, PathBuf, SystemTime)> = Vec::new();

    for (index, entry) in std::fs::read_dir(&workers)
        .map_err(|_| "Read worker archive inventory failed")?
        .enumerate()
    {
        if index >= MAX_CLEANUP_SCAN {
            break;
        }
        let Ok(entry) = entry else { continue };
        let Some(id) = entry
            .file_name()
            .to_str()
            .map(str::to_owned)
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        if protected_worker_ids.contains(&id) {
            continue;
        }
        let dir = workers.join(&id);
        let Ok(dir_meta) = std::fs::symlink_metadata(&dir) else {
            continue;
        };
        if !dir_meta.is_dir() || redirected(&dir_meta) {
            continue;
        }
        let Some(activity) = latest_worker_activity(&dir) else {
            continue;
        };
        let age = now.duration_since(activity).unwrap_or_default();
        let live_path = dir.join("manifest.json");
        let retired_path = dir.join("manifest.retired.json");
        let has_live = matches!(std::fs::symlink_metadata(&live_path), Ok(_));
        let mut has_retired = matches!(std::fs::symlink_metadata(&retired_path), Ok(_));

        if has_live {
            if !has_retired && age >= policy.dead_manifest_grace {
                if checked_directory(&dir).is_ok() {
                    if let Ok(manifest) = crate::task_worker::read_manifest(&live_path) {
                        if manifest.protocol == PROTOCOL
                            && manifest.profile == profile
                            && manifest.worker_id == id
                        {
                            if let Err(error) =
                                crate::task_worker::validate_manifest(&manifest, profile)
                            {
                                if matches!(
                                    error.code.as_str(),
                                    "worker_not_running" | "worker_identity"
                                ) && matches!(
                                    std::fs::symlink_metadata(&retired_path),
                                    Err(e) if e.kind() == std::io::ErrorKind::NotFound
                                ) && std::fs::rename(&live_path, &retired_path).is_ok()
                                {
                                    report.retired_dead_manifests += 1;
                                    has_retired = true;
                                }
                            }
                        }
                    }
                }
            }
            if !has_retired {
                continue;
            }
            if matches!(std::fs::symlink_metadata(&live_path), Ok(_)) {
                continue;
            }
        }

        if has_retired {
            retired_entries.push((id, dir, activity));
        }
    }

    // Newest retired archives stay first so oldest ones are pruned once either
    // age or count budget is exceeded.
    retired_entries.sort_by(|a, b| b.2.cmp(&a.2));
    for (rank, (_id, dir, activity)) in retired_entries.into_iter().enumerate() {
        let age = now.duration_since(activity).unwrap_or_default();
        if age < policy.min_protected_age {
            continue;
        }
        if age > policy.max_archive_age || rank >= policy.max_retained_archives {
            if remove_retired_worker_dir(&dir) {
                report.removed_archives += 1;
            }
        }
    }

    if report.retired_dead_manifests > 0 || report.removed_archives > 0 {
        invalidate_index_profile(&workers);
    }
    Ok(report)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn hex_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
}

fn redirected(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes junctions and other reparse points, not just symbolic links.
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn checked_directory(path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "Read archive directory failed")?;
    if !metadata.is_dir()
        || redirected(&metadata)
        || dunce::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err("Archive directory must be a canonical, non-redirected directory".into());
    }
    Ok(())
}

fn checked_file(path: &Path) -> Result<Metadata, String> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|_| "Read archive file metadata failed")?;
    if !metadata.is_file()
        || redirected(&metadata)
        || dunce::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err("Archive file must be a regular, non-redirected file".into());
    }
    Ok(metadata)
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

impl Stamp {
    fn from(metadata: &Metadata) -> Result<Self, String> {
        Ok(Self {
            length: metadata.len(),
            modified: metadata
                .modified()
                .map_err(|_| "Archive modification time is unavailable")?,
            created: metadata.created().ok(),
        })
    }
}

struct GuardedFile {
    path: PathBuf,
    stamp: Stamp,
}

impl GuardedFile {
    fn open(path: PathBuf) -> Result<(Self, File), String> {
        let stamp = Stamp::from(&checked_file(&path)?)?;
        let file = File::open(&path).map_err(|_| "Open archive file failed")?;
        if Stamp::from(
            &file
                .metadata()
                .map_err(|_| "Read open archive metadata failed")?,
        )? != stamp
        {
            return Err("Archive file changed while opening".into());
        }
        Ok((Self { path, stamp }, file))
    }

    fn verify(&self) -> Result<(), String> {
        if Stamp::from(&checked_file(&self.path)?)? != self.stamp {
            return Err("Archive file changed or was truncated after indexing".into());
        }
        Ok(())
    }

    fn reader(&self) -> Result<File, String> {
        self.verify()?;
        let file = File::open(&self.path).map_err(|_| "Reopen archive file failed")?;
        if Stamp::from(
            &file
                .metadata()
                .map_err(|_| "Read open archive metadata failed")?,
        )? != self.stamp
        {
            return Err("Archive file changed while reopening".into());
        }
        Ok(file)
    }
}

#[derive(Clone, Copy)]
struct Record {
    offset: u64,
    length: u64,
}

struct ReceiptIndex {
    fingerprint: String,
    completed: Option<Record>,
}

#[derive(Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
enum ReceiptRecord {
    Accepted { id: String, fingerprint: String },
    Completed { id: String, outcome: Outcome },
}

/// Offsets only: a large journal never requires retaining its payload history.
/// The private manifest contains a credential and intentionally is not Debug.
pub struct Archive {
    profile: PathBuf,
    directory: PathBuf,
    manifest: WorkerManifest,
    manifest_file: GuardedFile,
    events_file: GuardedFile,
    receipts_file: GuardedFile,
    events: Vec<Record>,
    receipts: HashMap<String, ReceiptIndex>,
    session_id: Option<String>,
    run_ids: BTreeSet<String>,
    engine_cursor: Option<EngineCursor>,
}

pub fn open(profile: &Path, worker_id: &str) -> Result<Archive, String> {
    open_archive(profile, worker_id, false)
}

/// A worker can die before it renames its manifest or finishes the very last
/// write. Replay the complete prefix without altering either original journal.
pub(crate) fn open_finished(profile: &Path, worker_id: &str) -> Result<Archive, String> {
    open_archive(profile, worker_id, true)
}

fn open_archive(profile: &Path, worker_id: &str, allow_exited: bool) -> Result<Archive, String> {
    if !valid_id(worker_id) || !plain_absolute(profile) {
        return Err("Invalid archive profile or worker identifier".into());
    }
    // Reject redirects anywhere in the supplied profile, not just its last component.
    for ancestor in profile.ancestors() {
        checked_directory(ancestor)?;
    }
    let directory = profile.join("runtime").join("task-workers").join(worker_id);
    for path in [
        profile.join("runtime"),
        profile.join("runtime/task-workers"),
        directory.clone(),
    ] {
        checked_directory(&path)?;
    }

    let retired = directory.join("manifest.retired.json");
    let live_manifest = allow_exited && matches!(std::fs::symlink_metadata(&retired),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound);
    let manifest_path = if live_manifest { directory.join("manifest.json") } else { retired };
    let (manifest_file, mut manifest_reader) = GuardedFile::open(manifest_path)?;
    if manifest_file.stamp.length > MANIFEST_BYTES as u64 {
        return Err("Retired worker manifest exceeds its size limit".into());
    }
    let mut bytes = Vec::new();
    (&mut manifest_reader)
        .take(MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Read retired worker manifest failed")?;
    if bytes.len() > MANIFEST_BYTES {
        return Err("Retired worker manifest exceeds its size limit".into());
    }
    let manifest: WorkerManifest =
        serde_json::from_slice(&bytes).map_err(|_| "Retired worker manifest is invalid")?;
    if manifest.protocol != PROTOCOL
        || manifest.profile != profile
        || manifest.worker_id != worker_id
        || !valid_id(&manifest.run_id)
        || !hex_digest(&manifest.token)
        || !hex_digest(&manifest.schema_hash)
        || manifest.port == 0
        || !plain_absolute(&manifest.executable)
    {
        return Err("Retired worker manifest identity or protocol is invalid".into());
    }
    let exited = allow_exited && crate::task_worker::worker_process_exited(&manifest);
    if live_manifest && !exited {
        return Err("Worker process exit is unconfirmed".into());
    }
    // The schema can belong to an older host, and the executable may be gone.
    // Neither changes the meaning of the versioned immutable journal protocol.
    manifest_file.verify()?;

    let (events_file, events_reader) = GuardedFile::open(directory.join("events.jsonl"))?;
    let mut reader = BufReader::new(events_reader);
    let mut events = Vec::new();
    let mut line = Vec::new();
    let mut offset = 0u64;
    let mut session_id = None;
    let mut run_ids = BTreeSet::from([manifest.run_id.clone()]);
    let mut engine_cursor = None;
    while read_line(&mut reader, &mut line, EVENT_BYTES, exited)? {
        if events.len() >= MAX_EVENTS
            || (events.len() + 1) * std::mem::size_of::<Record>() > INDEX_BYTES
        {
            return Err("Worker archive event index capacity exceeded".into());
        }
        let event: EventEnvelope = serde_json::from_slice(&line[..line.len() - 1])
            .map_err(|_| "Worker archive event is invalid JSON")?;
        if event.stream_id != worker_id
            || event.seq != events.len() as u64 + 1
            || event.name.is_empty()
        {
            return Err("Worker archive event stream or contiguous sequence is invalid".into());
        }
        update_session(&event, &mut session_id);
        collect_run_ids(&event, &mut run_ids)?;
        if event.name == crate::event_sink::ENGINE_EVENT_NAME {
            for update in event.payload.as_array().into_iter().flatten() {
                EngineCursor::observe(&mut engine_cursor, update);
            }
        }
        if events.len() == events.capacity() {
            // Explicit growth stops at one million 16-byte records (16 MB),
            // rather than allowing a final geometric allocation past the cap.
            let capacity = events
                .capacity()
                .max(1)
                .saturating_mul(2)
                .min(MAX_EVENTS)
                .min(INDEX_BYTES / std::mem::size_of::<Record>());
            events
                .try_reserve_exact(capacity - events.len())
                .map_err(|_| "Allocate worker archive event index failed")?;
            if events
                .capacity()
                .saturating_mul(std::mem::size_of::<Record>())
                > INDEX_BYTES
            {
                return Err("Worker archive event index allocation exceeds its byte limit".into());
            }
        }
        events.push(Record {
            offset,
            length: line.len() as u64,
        });
        offset = offset
            .checked_add(line.len() as u64)
            .ok_or("Worker archive offset overflow")?;
    }
    if offset.checked_add(line.len() as u64) != Some(events_file.stamp.length) {
        return Err("Worker event archive changed during indexing".into());
    }
    events_file.verify()?;
    drop(line);

    let (receipts_file, receipts_reader) = GuardedFile::open(directory.join("receipts.jsonl"))?;
    let mut reader = BufReader::new(receipts_reader);
    let mut receipts: HashMap<String, ReceiptIndex> = HashMap::new();
    let mut count = 0;
    let mut offset = 0u64;
    // Release any event-sized allocation before scanning much smaller receipts.
    let mut line = Vec::new();
    while read_line(&mut reader, &mut line, RECEIPT_BYTES, exited)? {
        count += 1;
        if count > MAX_RECEIPT_RECORDS {
            return Err("Worker archive receipt record capacity exceeded".into());
        }
        let record = Record {
            offset,
            length: line.len() as u64,
        };
        let receipt: ReceiptRecord = serde_json::from_slice(&line[..line.len() - 1])
            .map_err(|_| "Worker archive receipt is invalid JSON")?;
        match receipt {
            ReceiptRecord::Accepted { id, fingerprint } => {
                if !valid_id(&id) || !hex_digest(&fingerprint) {
                    return Err("Worker archive receipt identity is invalid".into());
                }
                if let Some(existing) = receipts.get(&id) {
                    if existing.fingerprint != fingerprint {
                        return Err(
                            "Worker archive receipt identity has conflicting parameters".into()
                        );
                    }
                } else {
                    if receipts.len() >= MAX_REQUESTS {
                        return Err("Worker archive request capacity exceeded".into());
                    }
                    receipts.insert(
                        id,
                        ReceiptIndex {
                            fingerprint,
                            completed: None,
                        },
                    );
                }
            }
            ReceiptRecord::Completed { id, outcome: _ } => {
                if !valid_id(&id) {
                    return Err("Worker archive receipt identity is invalid".into());
                }
                let entry = receipts
                    .get_mut(&id)
                    .ok_or("Worker archive completion has no accepted request")?;
                entry.completed = Some(record);
            }
        }
        offset = offset
            .checked_add(line.len() as u64)
            .ok_or("Worker archive offset overflow")?;
    }
    if offset.checked_add(line.len() as u64) != Some(receipts_file.stamp.length) {
        return Err("Worker receipt archive changed during indexing".into());
    }
    let archive = Archive {
        profile: profile.to_path_buf(),
        directory,
        manifest,
        manifest_file,
        events_file,
        receipts_file,
        events,
        receipts,
        session_id,
        run_ids,
        engine_cursor,
    };
    archive.verify()?;
    Ok(archive)
}

impl Archive {
    pub(crate) fn terminal_outcome(
        &self,
        run_id: &str,
        engine: &str,
        session_id: &str,
    ) -> Result<Option<TerminalOutcome>, String> {
        self.verify()?;
        if !belongs_to_run(&self.manifest.run_id, run_id) {
            return Ok(None);
        }
        let mut terminal = None;
        let mut sequence = 0;
        let mut identity_matches = true;
        let mut after = 0;
        while after < self.head() {
            let page = self.replay(after, 512)?;
            after = page.through;
            for envelope in page.events {
                if envelope.name != crate::event_sink::ENGINE_EVENT_NAME {
                    continue;
                }
                let events = envelope
                    .payload
                    .as_array()
                    .ok_or("Invalid archived engine event batch")?;
                for event in events {
                    if event.get("runId").and_then(Value::as_str) != Some(run_id) {
                        continue;
                    }
                    let seq = event
                        .get("seq")
                        .and_then(Value::as_u64)
                        .filter(|seq| *seq > sequence)
                        .ok_or("Invalid archived native event sequence")?;
                    sequence = seq;
                    let source = event.get("sourceRunId");
                    if source.is_some_and(|value| value.as_str() != Some(&self.manifest.run_id))
                        || (run_id != self.manifest.run_id && source.is_none())
                    {
                        return Err(
                            "Archived continuation source is not bound to its worker".into()
                        );
                    }
                    identity_matches &= event.get("engine").and_then(Value::as_str) == Some(engine);
                    if let Some(session) = event.get("sessionId").filter(|value| !value.is_null()) {
                        identity_matches &= session.as_str() == Some(session_id);
                    }
                    let kind = event.get("kind").and_then(Value::as_str);
                    if kind == Some("session") {
                        identity_matches &=
                            event.get("data").and_then(Value::as_str) == Some(session_id);
                    }
                    let status = match kind {
                        Some("done") => {
                            let data = event
                                .get("data")
                                .and_then(Value::as_object)
                                .ok_or("Invalid archived done event")?;
                            match data.get("interrupted") {
                                Some(Value::Bool(true)) => "cancelled",
                                None | Some(Value::Bool(false)) => "completed",
                                _ => return Err("Invalid archived interruption flag".into()),
                            }
                        }
                        Some("error") if event.get("data").and_then(Value::as_str).is_some() => {
                            "failed"
                        }
                        Some("error") => return Err("Invalid archived error event".into()),
                        _ => continue,
                    };
                    // Do not borrow a session from another turn or a later
                    // session announcement to fill missing terminal identity.
                    identity_matches &=
                        event.get("sessionId").and_then(Value::as_str) == Some(session_id);
                    if terminal.replace(status).is_some() {
                        return Err("Worker run has multiple terminal events".into());
                    }
                }
            }
        }
        self.verify()?;
        match std::fs::symlink_metadata(self.directory.join("manifest.json")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("Worker archive still has a live manifest".into()),
        }
        Ok(terminal
            .filter(|_| identity_matches)
            .map(|status| TerminalOutcome {
                status,
                run_id: run_id.into(),
                engine: engine.into(),
                session_id: session_id.into(),
            }))
    }

    pub fn manifest(&self) -> &WorkerManifest {
        &self.manifest
    }
    pub fn head(&self) -> u64 {
        self.events.len() as u64
    }
    pub fn session_id(&self) -> Option<String> {
        self.session_id.clone()
    }
    pub fn run_ids(&self) -> Vec<String> {
        self.run_ids.iter().cloned().collect()
    }

    pub(crate) fn engine_cursor(&self) -> Option<&EngineCursor> {
        self.engine_cursor.as_ref()
    }

    fn verify(&self) -> Result<(), String> {
        for ancestor in self.directory.ancestors() {
            checked_directory(ancestor)?;
            if ancestor == self.profile {
                break;
            }
        }
        self.manifest_file.verify()?;
        self.events_file.verify()?;
        self.receipts_file.verify()?;
        Ok(())
    }

    pub fn replay(&self, after: u64, limit: usize) -> Result<ReplayBatch, String> {
        self.verify()?;
        if limit == 0 || limit > 512 {
            return Err("Expected 1 to 512 archive events".into());
        }
        if after > self.head() {
            return Err("Archive cursor exceeds the worker head".into());
        }
        let mut file = self.events_file.reader()?;
        let mut events = Vec::new();
        let mut total = 0usize;
        for record in self.events.iter().skip(after as usize).take(limit) {
            let length = usize::try_from(record.length)
                .map_err(|_| "Archive event length exceeds this platform")?;
            if !events.is_empty() && length > PAGE_BYTES.saturating_sub(total) {
                break;
            }
            let bytes = read_record(&mut file, *record, EVENT_BYTES)?;
            let event: EventEnvelope = serde_json::from_slice(&bytes[..bytes.len() - 1])
                .map_err(|_| "Worker archive event changed after indexing")?;
            if event.stream_id != self.manifest.worker_id
                || event.seq != after + events.len() as u64 + 1
            {
                return Err("Worker archive event identity changed after indexing".into());
            }
            total += length;
            events.push(event);
            if total >= PAGE_BYTES {
                break;
            }
        }
        self.verify()?;
        Ok(ReplayBatch {
            stream_id: self.manifest.worker_id.clone(),
            through: after + events.len() as u64,
            events,
        })
    }

    /// Mutation recovery must preserve the live worker's exact request-ID to
    /// command binding. A conflict is a known rejected Outcome, not uncertainty.
    pub fn receipt_for(
        &self,
        request_id: &str,
        command: &Command,
    ) -> Result<Option<Outcome>, String> {
        if !valid_id(request_id) {
            return Err("Invalid archive request identifier".into());
        }
        self.verify()?;
        let Some(entry) = self.receipts.get(request_id) else {
            return Ok(None);
        };
        let bytes =
            serde_json::to_vec(command).map_err(|_| "Encode archived worker command failed")?;
        let fingerprint = format!("{:x}", Sha256::digest(bytes));
        if entry.fingerprint != fingerprint {
            return Ok(Some(Err(WorkerError::new(
                "request_conflict",
                "Request ID was already used with different parameters",
            ))));
        }
        self.receipt(request_id)
    }

    /// Diagnostic lookup only; mutation callers must use receipt_for.
    pub fn receipt(&self, request_id: &str) -> Result<Option<Outcome>, String> {
        if !valid_id(request_id) {
            return Err("Invalid archive request identifier".into());
        }
        self.verify()?;
        let Some(entry) = self.receipts.get(request_id) else {
            return Ok(None);
        };
        let Some(record) = entry.completed else {
            return Ok(Some(Err(WorkerError::unknown("outcome_unknown",
                "Archived request was accepted without a durable completion; do not issue a new request ID"))));
        };
        let mut file = self.receipts_file.reader()?;
        let bytes = read_record(&mut file, record, RECEIPT_BYTES)?;
        let receipt: ReceiptRecord = serde_json::from_slice(&bytes[..bytes.len() - 1])
            .map_err(|_| "Worker archive receipt changed after indexing")?;
        self.verify()?;
        match receipt {
            ReceiptRecord::Completed { id, outcome } if id == request_id => Ok(Some(outcome)),
            _ => Err("Worker archive receipt identity changed after indexing".into()),
        }
    }
}

/// A bounded line reader rejects partial tails, blank records, and oversized
/// lines without allocating an unbounded read_until buffer.
fn read_line<R: BufRead>(reader: &mut R, line: &mut Vec<u8>, max: usize, allow_partial_tail: bool) -> Result<bool, String> {
    line.clear();
    loop {
        let available = reader
            .fill_buf()
            .map_err(|_| "Read archive journal failed")?;
        if available.is_empty() {
            return if line.is_empty() || allow_partial_tail {
                Ok(false)
            } else {
                Err("Worker archive has a partial final record".into())
            };
        }
        let end = available.iter().position(|byte| *byte == b'\n');
        let take = end.map_or(available.len(), |position| position + 1);
        if take > (max + 1).saturating_sub(line.len()) {
            return Err("Worker archive record exceeds its size limit".into());
        }
        let needed = line.len() + take;
        if line.capacity() < needed {
            let capacity = line
                .capacity()
                .max(8192)
                .saturating_mul(2)
                .max(needed)
                .min(max + 1);
            line.try_reserve_exact(capacity - line.len())
                .map_err(|_| "Allocate worker archive record failed")?;
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(take);
        if end.is_some() {
            if line.len() <= 1 {
                return Err("Worker archive contains an empty record".into());
            }
            return Ok(true);
        }
    }
}

fn read_record(file: &mut File, record: Record, max: usize) -> Result<Vec<u8>, String> {
    let length =
        usize::try_from(record.length).map_err(|_| "Archive record exceeds this platform")?;
    if length <= 1 || length > max + 1 {
        return Err("Archive index record length is invalid".into());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "Allocate archive record failed")?;
    bytes.resize(length, 0);
    file.seek(SeekFrom::Start(record.offset))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|_| "Read indexed archive record failed")?;
    if bytes.last() != Some(&b'\n') {
        return Err("Indexed archive record was truncated".into());
    }
    Ok(bytes)
}

fn update_session(event: &EventEnvelope, session: &mut Option<String>) {
    if event.name != crate::event_sink::ENGINE_EVENT_NAME {
        return;
    }
    if let Some(events) = event.payload.as_array() {
        for event in events {
            let candidate = event.get("sessionId").and_then(Value::as_str).or_else(|| {
                (event["kind"] == "session")
                    .then(|| event["data"].as_str())
                    .flatten()
            });
            if let Some(value) = candidate.filter(|value| !value.is_empty() && value.len() <= 256) {
                *session = Some(value.into());
            }
        }
    }
}

fn collect_run_ids(event: &EventEnvelope, aliases: &mut BTreeSet<String>) -> Result<(), String> {
    if event.name != crate::event_sink::ENGINE_EVENT_NAME {
        return Ok(());
    }
    if let Some(events) = event.payload.as_array() {
        for event in events {
            let Some(value) = event.get("runId") else {
                continue;
            };
            let id = value
                .as_str()
                .filter(|id| valid_id(id))
                .ok_or("Worker archive contains an invalid run alias")?;
            if !aliases.contains(id) {
                if aliases.len() >= MAX_RUN_ALIASES {
                    return Err("Worker archive run alias capacity exceeded".into());
                }
                aliases.insert(id.to_owned());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    struct Fixture {
        profile: PathBuf,
        directory: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let profile =
                std::env::temp_dir().join(format!("ccgui-worker-archive-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&profile).unwrap();
            let profile = dunce::canonicalize(profile).unwrap();
            let directory = profile.join("runtime/task-workers/worker-test");
            std::fs::create_dir_all(&directory).unwrap();
            let manifest = WorkerManifest {
                protocol: PROTOCOL,
                worker_id: "worker-test".into(),
                run_id: "run-test".into(),
                profile: profile.clone(),
                executable: profile.join("removed-old-worker.exe"),
                pid: 0,
                process_start_time: 0,
                port: 1,
                token: "a".repeat(64),
                schema_hash: "b".repeat(64),
            };
            std::fs::write(
                directory.join("manifest.retired.json"),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            std::fs::write(directory.join("events.jsonl"), []).unwrap();
            std::fs::write(directory.join("receipts.jsonl"), []).unwrap();
            Self { profile, directory }
        }
        fn append(&self, filename: &str, record: Value) {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(self.directory.join(filename))
                .unwrap();
            serde_json::to_writer(&mut file, &record).unwrap();
            file.write_all(b"\n").unwrap();
        }
        fn event(&self, seq: u64, payload: Value) {
            self.append("events.jsonl", json!({"stream_id":"worker-test","seq":seq,"name":"engine://event","payload":payload}));
        }
        fn open(&self) -> Result<Archive, String> {
            open(&self.profile, "worker-test")
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // Delete only this fixture's fixed files, then empty fixed directories.
            for file in ["manifest.json", "manifest.retired.json", "events.jsonl", "receipts.jsonl"] {
                let _ = std::fs::remove_file(self.directory.join(file));
            }
            let _ = std::fs::remove_dir(&self.directory);
            let _ = std::fs::remove_dir(self.profile.join("runtime/task-workers"));
            let _ = std::fs::remove_dir(self.profile.join("runtime"));
            let _ = std::fs::remove_dir(&self.profile);
        }
    }

    #[cfg(windows)]
    #[test]
    fn crashed_worker_replays_complete_records_and_preserves_torn_tails() {
        use std::os::windows::process::CommandExt;
        let fixture = Fixture::new();
        let live = fixture.directory.join("manifest.json");
        let retired = fixture.directory.join("manifest.retired.json");
        let mut manifest = crate::task_worker::read_manifest(&retired).unwrap();
        std::fs::remove_file(retired).unwrap();
        manifest.pid = std::process::id();
        let (exe, born) = crate::task_worker::process_identity(manifest.pid).unwrap();
        manifest.executable = exe;
        manifest.process_start_time = born;
        std::fs::write(&live, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(open_finished(&fixture.profile, "worker-test").err().unwrap().contains("exit is unconfirmed"));

        let mut child = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "exit 259"])
            .creation_flags(0x0800_0000)
            .spawn().unwrap();
        manifest.pid = child.id();
        assert_eq!(child.wait().unwrap().code(), Some(259));
        std::fs::write(&live, serde_json::to_vec(&manifest).unwrap()).unwrap();

        let partial_output = json!([{
            "runId":"run-test", "engine":"agy", "sessionId":"session-test",
            "seq":1, "kind":"delta", "data":"已收到的文本🧭"
        }]);
        fixture.event(1, partial_output.clone());
        for path in ["events.jsonl", "receipts.jsonl"] {
            std::fs::OpenOptions::new().append(true).open(fixture.directory.join(path))
                .unwrap().write_all(b"{\"unfinished\":").unwrap();
        }
        assert!(fixture.open().is_err());
        let archive = open_finished(&fixture.profile, "worker-test").unwrap();
        let replay = archive.replay(0, 64).unwrap();
        assert_eq!(archive.head(), 1);
        assert_eq!(replay.events[0].payload, partial_output);
        let cursor = archive.engine_cursor().unwrap();
        assert_eq!((cursor.seq, cursor.terminal), (1, false));
        assert_eq!(cursor.engine.as_deref(), Some("agy"));
        assert!(std::fs::read(fixture.directory.join("events.jsonl")).unwrap().ends_with(b"{\"unfinished\":"));
        drop(archive);
        std::fs::rename(live, fixture.directory.join("manifest.retired.json")).unwrap();
        assert!(fixture.open().is_err(), "the strict proof API still rejects a torn tail");
        assert_eq!(open_finished(&fixture.profile, "worker-test").unwrap().head(), 1);
    }

    #[test]
    fn terminal_query_matches_exact_native_identity_and_returns_metadata_only() {
        let fixture = Fixture::new();
        fixture.event(1, json!([
            {"runId":"run-test","sourceRunId":"run-test","engine":"claude","seq":1,"sessionId":null,"kind":"model","data":"model"},
            {"runId":"run-test","sourceRunId":"run-test","engine":"claude","seq":2,"sessionId":"session-test","kind":"done","data":{"usage":null}}
        ]));
        let query = |run, engine, session| {
            terminal_outcome(
                &fixture.profile,
                run,
                engine,
                session,
                "workspace-only-validated-by-caller",
            )
        };
        let result = query("run-test", "claude", "session-test")
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({"status":"completed","runId":"run-test","engine":"claude","sessionId":"session-test"})
        );
        assert_eq!(query("run-other", "claude", "session-test").unwrap(), None);
        assert_eq!(query("run-test", "codex", "session-test").unwrap(), None);
        assert_eq!(query("run-test", "claude", "other-session").unwrap(), None);
    }

    #[test]
    fn terminal_query_distinguishes_failure_cancellation_and_nonterminal_records() {
        for (kind, data, expected) in [
            ("done", json!({"interrupted":true}), Some("cancelled")),
            ("error", json!("private error text"), Some("failed")),
            ("throughput", json!({"status":"complete"}), None),
            ("turn_complete", json!({}), None),
        ] {
            let fixture = Fixture::new();
            fixture.event(1, json!([{"runId":"run-test","engine":"claude","seq":1,"sessionId":"session-test","kind":kind,"data":data}]));
            let result = terminal_outcome(
                &fixture.profile,
                "run-test",
                "claude",
                "session-test",
                "workspace",
            )
            .unwrap();
            assert_eq!(result.map(|outcome| outcome.status), expected);
        }
    }

    #[test]
    fn terminal_query_never_substitutes_continuation_for_original_or_unbound_alias() {
        for source in [None, Some("foreign"), Some("run-test")] {
            let fixture = Fixture::new();
            let mut event = json!({"runId":"run-test-c1","engine":"claude","seq":2,"sessionId":"session-test","kind":"done","data":{"usage":null}});
            if let Some(source) = source {
                event["sourceRunId"] = json!(source);
            }
            fixture.event(1, json!([event]));
            assert_eq!(
                terminal_outcome(
                    &fixture.profile,
                    "run-test",
                    "claude",
                    "session-test",
                    "workspace"
                )
                .unwrap(),
                None
            );
            let result = terminal_outcome(
                &fixture.profile,
                "run-test-c1",
                "claude",
                "session-test",
                "workspace",
            );
            if source == Some("run-test") {
                assert_eq!(result.unwrap().unwrap().status, "completed");
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn terminal_query_rejects_missing_conflicting_or_duplicate_terminal_identity() {
        for mutation in [
            "missing-session",
            "foreign-source",
            "duplicate",
            "bad-sequence",
            "bad-interrupted",
            "changed-session",
        ] {
            let fixture = Fixture::new();
            let mut event = json!({"runId":"run-test","sourceRunId":"run-test","engine":"claude","seq":1,"sessionId":"session-test","kind":"done","data":{"usage":null}});
            match mutation {
                "missing-session" => event["sessionId"] = Value::Null,
                "foreign-source" => event["sourceRunId"] = json!("foreign"),
                "bad-sequence" => event["seq"] = json!(0),
                "bad-interrupted" => event["data"]["interrupted"] = json!("true"),
                _ => {}
            }
            fixture.event(1, json!([event.clone()]));
            if mutation == "duplicate" {
                event["seq"] = json!(2);
                fixture.event(2, json!([event]));
            }
            if mutation == "changed-session" {
                fixture.event(2, json!([{"runId":"run-test","engine":"claude","seq":2,"sessionId":"foreign","kind":"session","data":"foreign"}]));
            }
            let result = terminal_outcome(
                &fixture.profile,
                "run-test",
                "claude",
                "session-test",
                "workspace",
            );
            assert!(matches!(result, Ok(None) | Err(_)), "{mutation}");
        }
    }

    #[test]
    fn terminal_query_requires_full_archive_validation_and_no_live_manifest() {
        for mutation in [
            "active",
            "corrupt-events",
            "corrupt-receipts",
            "duplicate-archive",
        ] {
            let fixture = Fixture::new();
            fixture.event(1, json!([{"runId":"run-test","engine":"claude","seq":1,"sessionId":"session-test","kind":"done","data":{}}]));
            match mutation {
                "active" => {
                    std::fs::copy(
                        fixture.directory.join("manifest.retired.json"),
                        fixture.directory.join("manifest.json"),
                    )
                    .unwrap();
                }
                "corrupt-events" => fixture.event(3, json!([])),
                "corrupt-receipts" => {
                    std::fs::write(fixture.directory.join("receipts.jsonl"), b"partial").unwrap();
                }
                "duplicate-archive" => {
                    let duplicate = fixture.directory.parent().unwrap().join("worker-duplicate");
                    std::fs::create_dir(&duplicate).unwrap();
                    std::fs::copy(
                        fixture.directory.join("manifest.retired.json"),
                        duplicate.join("manifest.retired.json"),
                    )
                    .unwrap();
                }
                _ => unreachable!(),
            }
            let result = terminal_outcome(
                &fixture.profile,
                "run-test",
                "claude",
                "session-test",
                "workspace",
            );
            assert!(matches!(result, Ok(None) | Err(_)), "{mutation}");
            let _ = std::fs::remove_file(fixture.directory.join("manifest.json"));
            let duplicate = fixture.directory.parent().unwrap().join("worker-duplicate");
            let _ = std::fs::remove_file(duplicate.join("manifest.retired.json"));
            let _ = std::fs::remove_dir(duplicate);
        }
    }

    #[test]
    fn replays_unicode_and_one_complete_nine_mib_event_without_process_or_executable() {
        let fixture = Fixture::new();
        fixture.event(1, json!([{"kind":"session","data":"session-中文"}]));
        let text = "中文😀".repeat(950_000);
        assert!(text.len() > 9 * 1024 * 1024);
        fixture.event(2, json!([{"kind":"delta","text":text}]));
        fixture.event(3, json!([{"kind":"done"}]));
        let archive = fixture.open().unwrap();
        assert_eq!(archive.head(), 3);
        assert_eq!(archive.session_id().as_deref(), Some("session-中文"));
        assert_eq!(archive.manifest().run_id, "run-test");
        assert_eq!(archive.replay(0, 512).unwrap().through, 1);
        let large = archive.replay(1, 512).unwrap();
        assert_eq!(large.through, 2);
        assert_eq!(large.events.len(), 1);
        assert_eq!(large.events[0].payload[0]["text"], text);
        assert_eq!(archive.replay(2, 512).unwrap().through, 3);
        assert!(archive.replay(3, 1).unwrap().events.is_empty());
        assert!(archive.replay(4, 1).is_err());
        assert!(archive.replay(0, 0).is_err());
        assert!(archive.replay(0, 513).is_err());
    }

    #[test]
    fn rejects_partial_tails_missing_duplicate_and_cross_stream_sequences() {
        for records in [vec![1, 3], vec![1, 1], vec![2]] {
            let fixture = Fixture::new();
            for seq in records {
                fixture.event(seq, json!("text"));
            }
            assert!(fixture.open().is_err());
        }
        let fixture = Fixture::new();
        fixture.event(1, json!("text"));
        let path = fixture.directory.join("events.jsonl");
        let length = std::fs::metadata(&path).unwrap().len();
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(length - 1)
            .unwrap();
        assert!(fixture.open().err().unwrap().contains("partial"));
        let fixture = Fixture::new();
        fixture.append(
            "events.jsonl",
            json!({"stream_id":"another-worker","seq":1,"name":"delta","payload":null}),
        );
        assert!(fixture.open().is_err());
    }

    #[test]
    fn returns_exact_last_completed_outcome_and_never_treats_accepted_as_unexecuted() {
        let fixture = Fixture::new();
        fixture.append(
            "receipts.jsonl",
            json!({"id":"complete","phase":"accepted","fingerprint":"a".repeat(64)}),
        );
        fixture.append(
            "receipts.jsonl",
            json!({"id":"complete","phase":"completed","outcome":{"Ok":{"text":"中文😀"}}}),
        );
        let last = WorkerError::unknown("receipt_unknown", "native failure");
        fixture.append(
            "receipts.jsonl",
            json!({"id":"complete","phase":"completed","outcome":{"Err":last}}),
        );
        fixture.append(
            "receipts.jsonl",
            json!({"id":"pending","phase":"accepted","fingerprint":"b".repeat(64)}),
        );
        let archive = fixture.open().unwrap();
        assert_eq!(archive.receipt("complete").unwrap(), Some(Err(last)));
        assert!(
            archive
                .receipt("pending")
                .unwrap()
                .unwrap()
                .unwrap_err()
                .outcome_unknown
        );
        assert_eq!(archive.receipt("absent").unwrap(), None);
        assert!(archive.receipt("../escape").is_err());
    }

    #[test]
    fn mutation_receipt_requires_the_exact_original_command_fingerprint() {
        let fixture = Fixture::new();
        let command = Command::Followup {
            prompt: "原文😀".into(),
            image_paths: Some(vec!["image.png".into()]),
        };
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&command).unwrap())
        );
        for id in ["complete", "pending"] {
            fixture.append(
                "receipts.jsonl",
                json!({"id":id,"phase":"accepted","fingerprint":fingerprint}),
            );
        }
        fixture.append(
            "receipts.jsonl",
            json!({"id":"complete","phase":"completed","outcome":{"Ok":{"sent":true}}}),
        );
        let archive = fixture.open().unwrap();
        assert_eq!(
            archive.receipt_for("complete", &command).unwrap(),
            Some(Ok(json!({"sent":true})))
        );
        assert!(
            archive
                .receipt_for("pending", &command)
                .unwrap()
                .unwrap()
                .unwrap_err()
                .outcome_unknown
        );
        let changed = Command::Followup {
            prompt: "changed".into(),
            image_paths: Some(vec!["image.png".into()]),
        };
        for id in ["complete", "pending"] {
            let conflict = archive
                .receipt_for(id, &changed)
                .unwrap()
                .unwrap()
                .unwrap_err();
            assert_eq!(conflict.code, "request_conflict");
            assert!(!conflict.outcome_unknown);
        }
        assert_eq!(archive.receipt_for("absent", &command).unwrap(), None);
        assert!(archive.receipt_for("../escape", &command).is_err());
        assert!(MAX_EVENTS * std::mem::size_of::<Record>() < INDEX_BYTES);
    }

    #[test]
    fn continuation_run_aliases_preserve_exact_followup_receipt_recovery() {
        let fixture = Fixture::new();
        fixture.event(
            1,
            json!([{"runId":"run-X-c1","kind":"delta","data":"continued 中文😀"}]),
        );
        fixture.event(2, json!([{"runId":"run-X-c1","kind":"done"},{"runId":"run-X-c2","kind":"delta","data":"next"}]));
        let command = Command::Followup {
            prompt: "already accepted".into(),
            image_paths: None,
        };
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&command).unwrap())
        );
        fixture.append(
            "receipts.jsonl",
            json!({"id":"followup-stable","phase":"accepted","fingerprint":fingerprint}),
        );
        fixture.append(
            "receipts.jsonl",
            json!({"id":"followup-stable","phase":"completed","outcome":{"Ok":true}}),
        );
        let archive = fixture.open().unwrap();
        assert_eq!(archive.run_ids(), vec!["run-X-c1", "run-X-c2", "run-test"]);
        assert_eq!(
            archive.receipt_for("followup-stable", &command).unwrap(),
            Some(Ok(json!(true)))
        );
    }

    #[test]
    fn run_aliases_reject_invalid_identifiers_and_overflow_without_truncation() {
        for id in [
            json!("../escape"),
            json!(""),
            json!(null),
            json!(17),
            json!("x".repeat(129)),
        ] {
            let fixture = Fixture::new();
            fixture.event(1, json!([{"runId":id,"kind":"done"}]));
            assert!(fixture.open().err().unwrap().contains("invalid run alias"));
        }
        let mut aliases: BTreeSet<String> =
            (0..MAX_RUN_ALIASES).map(|id| format!("run-{id}")).collect();
        let duplicate = EventEnvelope {
            stream_id: "worker-test".into(),
            seq: 1,
            name: "engine://event".into(),
            payload: json!([{"runId":"run-0"}]),
        };
        assert!(collect_run_ids(&duplicate, &mut aliases).is_ok());
        let extra = EventEnvelope {
            payload: json!([{"runId":"one-too-many"}]),
            ..duplicate
        };
        assert!(collect_run_ids(&extra, &mut aliases)
            .unwrap_err()
            .contains("capacity"));
        assert_eq!(aliases.len(), MAX_RUN_ALIASES);
        assert!(!aliases.contains("one-too-many"));
    }

    #[test]
    fn rejects_receipt_conflicts_or_completions_without_acceptance() {
        let fixture = Fixture::new();
        fixture.append(
            "receipts.jsonl",
            json!({"id":"request","phase":"accepted","fingerprint":"a".repeat(64)}),
        );
        fixture.append(
            "receipts.jsonl",
            json!({"id":"request","phase":"accepted","fingerprint":"b".repeat(64)}),
        );
        assert!(fixture.open().is_err());
        let fixture = Fixture::new();
        fixture.append(
            "receipts.jsonl",
            json!({"id":"request","phase":"completed","outcome":{"Ok":true}}),
        );
        assert!(fixture.open().is_err());
        let fixture = Fixture::new();
        std::fs::write(
            fixture.directory.join("receipts.jsonl"),
            b"{\"phase\":\"accepted\"",
        )
        .unwrap();
        assert!(fixture.open().err().unwrap().contains("partial"));
    }

    #[test]
    fn detects_event_receipt_and_manifest_changes_after_indexing() {
        for filename in ["events.jsonl", "receipts.jsonl", "manifest.retired.json"] {
            let fixture = Fixture::new();
            fixture.event(1, json!("first"));
            let archive = fixture.open().unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .open(fixture.directory.join(filename))
                .unwrap()
                .set_len(0)
                .unwrap();
            assert!(archive.replay(0, 1).is_err());
            assert!(archive.receipt("absent").is_err());
        }
    }

    #[test]
    fn rejects_scope_escape_and_manifest_identity_mismatch() {
        let fixture = Fixture::new();
        assert!(open(&fixture.profile, "../worker-test").is_err());
        assert!(open(&fixture.profile.join("runtime/.."), "worker-test").is_err());
        let manifest_path = fixture.directory.join("manifest.retired.json");
        let original: Value =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        for (key, value) in [
            ("workerId", json!("other-worker")),
            ("runId", json!("../other")),
            ("protocol", json!(PROTOCOL + 1)),
            ("profile", json!(fixture.profile.join("elsewhere"))),
        ] {
            let mut changed = original.clone();
            changed[key] = value;
            std::fs::write(&manifest_path, serde_json::to_vec(&changed).unwrap()).unwrap();
            assert!(fixture.open().is_err());
        }
    }

    #[test]
    fn bounded_line_reader_rejects_oversize_without_consuming_unbounded_input() {
        let mut reader = BufReader::new(&b"12345\n"[..]);
        assert!(read_line(&mut reader, &mut Vec::new(), 4, false).is_err());
        let mut reader = BufReader::new(&b"1234\n"[..]);
        assert!(read_line(&mut reader, &mut Vec::new(), 4, false).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_event_file_even_when_target_is_in_same_profile() {
        let fixture = Fixture::new();
        let path = fixture.directory.join("events.jsonl");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(fixture.directory.join("receipts.jsonl"), &path).unwrap();
        assert!(fixture.open().is_err());
    }

    #[test]
    fn lookup_distinguishes_retired_without_terminal_from_live_and_absent() {
        let fixture = Fixture::new();
        // Progress-only retired archive (no done/error terminal event): definitive.
        fixture.event(
            1,
            json!([{"runId":"run-test","engine":"agy","seq":1,"sessionId":"session-test","kind":"throughput","data":{"status":"streaming"}}]),
        );
        assert_eq!(
            lookup_terminal_outcome(
                &fixture.profile,
                "run-test",
                "agy",
                "session-test",
                "workspace"
            )
            .unwrap(),
            TerminalLookup::RetiredWithoutTerminal
        );
        // Unknown run_id with no archive directory is NotFound, not RetiredWithoutTerminal.
        assert_eq!(
            lookup_terminal_outcome(
                &fixture.profile,
                "run-never-existed",
                "agy",
                "session-test",
                "workspace"
            )
            .unwrap(),
            TerminalLookup::NotFound
        );
        // Re-adding a live manifest must switch lookup back to NotFound even after indexing.
        std::fs::copy(
            fixture.directory.join("manifest.retired.json"),
            fixture.directory.join("manifest.json"),
        )
        .unwrap();
        assert_eq!(
            lookup_terminal_outcome(
                &fixture.profile,
                "run-test",
                "agy",
                "session-test",
                "workspace"
            )
            .unwrap(),
            TerminalLookup::NotFound
        );
        std::fs::remove_file(fixture.directory.join("manifest.json")).unwrap();
        // Adding a duplicate retired archive after indexing must still fail as ambiguous.
        let duplicate = fixture.directory.parent().unwrap().join("worker-duplicate-idx");
        std::fs::create_dir(&duplicate).unwrap();
        std::fs::copy(
            fixture.directory.join("manifest.retired.json"),
            duplicate.join("manifest.retired.json"),
        )
        .unwrap();
        assert!(lookup_terminal_outcome(
            &fixture.profile,
            "run-test",
            "agy",
            "session-test",
            "workspace"
        )
        .is_err());
        let _ = std::fs::remove_file(duplicate.join("manifest.retired.json"));
        let _ = std::fs::remove_dir(&duplicate);
    }

    #[test]
    fn candidate_base_run_ids_matches_belongs_to_run() {
        for (original, requested) in [
            ("run-1", "run-1"),
            ("run-1", "run-1-c1"),
            ("run-1", "run-1-c42"),
            ("run-1", "run-1-c01"),
            ("run-1", "run-1-c"),
            ("run-1", "run-1-c1-c2"),
            ("run-1-c1", "run-1-c1-c2"),
            ("run-2", "run-1-c1"),
        ] {
            let candidates = candidate_base_run_ids(requested);
            let indexed_match = candidates.iter().flatten().any(|base| *base == original);
            assert_eq!(
                indexed_match,
                belongs_to_run(original, requested),
                "mismatch for original={original} requested={requested}"
            );
        }
    }

    #[test]
    fn cleanup_retires_dead_manifests_prunes_old_archives_and_respects_protections() {
        let fixture = Fixture::new();
        let workers = fixture.profile.join("runtime/task-workers");
        let make_worker = |id: &str, run_id: &str, retired: bool, extra_file: Option<&str>| {
            let dir = workers.join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let manifest = WorkerManifest {
                protocol: PROTOCOL,
                worker_id: id.into(),
                run_id: run_id.into(),
                profile: fixture.profile.clone(),
                executable: fixture.profile.join("dead-worker.exe"),
                pid: u32::MAX - 1,
                process_start_time: 1,
                port: 1,
                token: "a".repeat(64),
                schema_hash: "b".repeat(64),
            };
            let manifest_name = if retired {
                "manifest.retired.json"
            } else {
                "manifest.json"
            };
            std::fs::write(dir.join(manifest_name), serde_json::to_vec(&manifest).unwrap())
                .unwrap();
            std::fs::write(dir.join("events.jsonl"), []).unwrap();
            std::fs::write(dir.join("receipts.jsonl"), []).unwrap();
            if let Some(extra) = extra_file {
                std::fs::write(dir.join(extra), b"keep").unwrap();
            }
            dir
        };

        // 1. Dead live manifest -> retired (and pruned once past max_archive_age).
        let dead_dir = make_worker("worker-dead", "run-dead", false, None);
        // 2. Protected dead manifest -> untouched.
        let protected_dir = make_worker("worker-protected", "run-protected", false, None);
        // 3. Retired archive containing an unexpected user file -> not removed.
        let extra_dir = make_worker("worker-extra", "run-extra", true, Some("notes.txt"));
        // 4. Plain retired archive -> pruned by age.
        let old_dir = make_worker("worker-old", "run-old", true, None);

        let future_now = SystemTime::now() + Duration::from_secs(20 * 24 * 3600);
        let protected = HashSet::from(["worker-protected".to_string(), "worker-test".to_string()]);
        let policy = CleanupPolicy {
            dead_manifest_grace: Duration::from_secs(60),
            max_archive_age: Duration::from_secs(14 * 24 * 3600),
            max_retained_archives: 100,
            min_protected_age: Duration::from_secs(24 * 3600),
        };

        let report = cleanup_task_workers(&fixture.profile, &protected, policy, future_now).unwrap();
        assert_eq!(report.retired_dead_manifests, 1);
        // dead_dir (now retired & old) + old_dir should be removed; extra_dir stays because of notes.txt.
        assert_eq!(report.removed_archives, 2);
        assert!(!dead_dir.exists());
        assert!(!old_dir.exists());
        assert!(protected_dir.join("manifest.json").is_file());
        assert!(extra_dir.join("notes.txt").is_file());
        assert!(fixture.directory.join("manifest.retired.json").is_file());

        // Cleanup remaining test dirs so Fixture::drop cleanly removes parent dirs.
        for dir in [&protected_dir, &extra_dir] {
            for f in [
                "manifest.json",
                "manifest.retired.json",
                "events.jsonl",
                "receipts.jsonl",
                "notes.txt",
            ] {
                let _ = std::fs::remove_file(dir.join(f));
            }
            let _ = std::fs::remove_dir(dir);
        }
    }
}
