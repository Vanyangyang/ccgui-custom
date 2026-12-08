//! Open the workspace folder in an external app (VS Code / Cursor / IntelliJ)
//! or reveal it in the OS file manager.
//!
//! Lean port of the legacy `workspaces/open_app.rs`: the preset catalog was
//! trimmed to the four curated header targets.

use std::path::{Path, PathBuf};

#[cfg(not(target_os = "macos"))]
use std::process::Stdio;

/// Expand a leading `~` and reject empty paths.
pub(crate) fn expand_user_path(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Path is empty".to_string());
    }
    if trimmed == "~" {
        return dirs::home_dir().ok_or_else(|| "Cannot determine home directory".to_string());
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        let home = dirs::home_dir().ok_or_else(|| "Cannot determine home directory".to_string())?;
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(trimmed))
}

/// Trim whitespace and one layer of wrapping quotes; empty → None.
fn normalize_target_value(value: Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .map(|trimmed| {
            if trimmed.len() >= 2 {
                let double = trimmed.starts_with('"') && trimmed.ends_with('"');
                let single = trimmed.starts_with('\'') && trimmed.ends_with('\'');
                if double || single {
                    return trimmed[1..trimmed.len() - 1].trim();
                }
            }
            trimmed
        })
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(target_os = "macos")]
fn format_exit_detail(code: Option<i32>) -> String {
    code.map(|value| format!("exit code {value}"))
        .unwrap_or_else(|| "terminated by signal".to_string())
}

/// CLI binaries the backend will spawn for "open with" (non-macOS).
/// Anything else is rejected: `app` comes over IPC and a free-form value
/// would be arbitrary command execution.
#[cfg(not(target_os = "macos"))]
const ALLOWED_CLI_BINS: &[&str] = &[
    "code",
    "code-insiders",
    "codium",
    "cursor",
    "idea",
    "idea64",
    "webstorm",
    "subl",
    "zed",
    "atom",
    "chrome",
    "google-chrome",
];

/// App names accepted for `open -a` on macOS (exact match after trimming).
#[cfg(target_os = "macos")]
const ALLOWED_MACOS_APPS: &[&str] = &[
    "Visual Studio Code",
    "Visual Studio Code - Insiders",
    "Cursor",
    "IntelliJ IDEA",
    "WebStorm",
    "Sublime Text",
    "Zed",
    "Xcode",
    "Finder",
    "Google Chrome",
];

/// Command names / install paths to try for an app, first match wins.
/// `open -a` resolves app bundles on macOS; elsewhere we need a real binary.
/// Returns None when the requested app is not whitelisted.
#[cfg(not(target_os = "macos"))]
fn open_app_command_candidates(app: &str) -> Option<Vec<String>> {
    let trimmed = app.trim();
    // Friendly aliases resolve onto the whitelisted binary names.
    let lowered = trimmed.to_ascii_lowercase();
    let mapped = match lowered.as_str() {
        "visual studio code" | "vs code" | "vscode" => "code",
        "intellij idea" | "intellij" => "idea",
        "google chrome" | "google-chrome" | "chrome" => {
            #[cfg(target_os = "windows")]
            {
                "chrome"
            }
            #[cfg(not(target_os = "windows"))]
            {
                "google-chrome"
            }
        }
        other => other,
    };
    if !ALLOWED_CLI_BINS.contains(&mapped) {
        return None;
    }
    let mut candidates = vec![mapped.to_string()];
    let mut push = |candidate: String| {
        if !candidate.is_empty()
            && !candidates
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&candidate))
        {
            candidates.push(candidate);
        }
    };
    match mapped {
        "chrome" =>
        {
            #[cfg(target_os = "windows")]
            for env in ["LOCALAPPDATA", "PROGRAMFILES", "PROGRAMFILES(X86)"] {
                if let Some(base) = std::env::var_os(env) {
                    let path = PathBuf::from(base).join("Google\\Chrome\\Application\\chrome.exe");
                    if path.is_file() {
                        push(path.to_string_lossy().to_string());
                    }
                }
            }
        }
        "google-chrome" => push("google-chrome-stable".to_string()),
        "code" => {
            push("code-insiders".to_string());
            #[cfg(target_os = "windows")]
            for (env, rel) in [
                ("LOCALAPPDATA", "Programs\\Microsoft VS Code\\Code.exe"),
                ("PROGRAMFILES", "Microsoft VS Code\\Code.exe"),
                ("PROGRAMFILES(X86)", "Microsoft VS Code\\Code.exe"),
            ] {
                if let Some(base) = std::env::var_os(env) {
                    let path = PathBuf::from(base).join(rel);
                    if path.is_file() {
                        push(path.to_string_lossy().to_string());
                    }
                }
            }
        }
        "cursor" => {
            #[cfg(target_os = "windows")]
            for (env, rel) in [
                ("LOCALAPPDATA", "Programs\\Cursor\\Cursor.exe"),
                ("PROGRAMFILES", "Cursor\\Cursor.exe"),
            ] {
                if let Some(base) = std::env::var_os(env) {
                    let path = PathBuf::from(base).join(rel);
                    if path.is_file() {
                        push(path.to_string_lossy().to_string());
                    }
                }
            }
        }
        "idea" => {
            #[cfg(target_os = "windows")]
            push("idea64".to_string());
        }
        _ => {}
    }
    Some(candidates)
}

#[cfg(not(target_os = "macos"))]
fn open_with_app_candidates(
    app: &str,
    args: &[String],
    path: &str,
    target_label: &str,
) -> Result<(), String> {
    let Some(candidates) = open_app_command_candidates(app) else {
        return Err(format!(
            "Failed to open app ({target_label}): app is not allowed"
        ));
    };
    let mut last_not_found: Option<std::io::Error> = None;
    for candidate in candidates {
        let mut cmd = std::process::Command::new(&candidate);
        cmd.args(args).arg(path);
        // Editor candidates can be console apps (.cmd shims); don't pop a
        // console window for them.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());
        match cmd.spawn() {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                last_not_found = Some(error);
            }
            Err(error) => {
                return Err(format!("Failed to open app ({target_label}): {error}"));
            }
        }
    }
    let detail = last_not_found
        .map(|error| error.to_string())
        .unwrap_or_else(|| "program not found".to_string());
    Err(format!("Failed to open app ({target_label}): {detail}"))
}

/// Open a folder (or file) in an external application by name.
#[tauri::command]
pub(crate) async fn open_workspace_in(
    path: String,
    app: Option<String>,
    args: Vec<String>,
) -> Result<(), String> {
    let app = normalize_target_value(app).ok_or_else(|| "Missing app".to_string())?;
    let target_label = format!("app `{app}`");

    #[cfg(target_os = "macos")]
    {
        if !ALLOWED_MACOS_APPS.contains(&app.as_str()) {
            return Err(format!(
                "Failed to open app ({target_label}): app is not allowed"
            ));
        }
        let mut cmd = tokio::process::Command::new("open");
        cmd.arg("-a").arg(&app).arg(&path);
        if !args.is_empty() {
            cmd.arg("--args").args(&args);
        }
        let status = cmd
            .status()
            .await
            .map_err(|error| format!("Failed to open app ({target_label}): {error}"))?;
        if status.success() {
            return Ok(());
        }
        return Err(format!(
            "Failed to open app ({target_label} returned {}).",
            format_exit_detail(status.code())
        ));
    }

    #[cfg(not(target_os = "macos"))]
    {
        open_with_app_candidates(&app, &args, &path, &target_label)
    }
}

fn is_local_video_path(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::path::{Component, Prefix};

        let mut components = path.components();
        if !matches!(
            components.next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        ) || components.any(|part| {
            matches!(part, Component::Normal(name) if name.to_string_lossy().contains(':'))
        }) {
            return false;
        }
    }
    path.is_absolute()
        && path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
            // Keep in sync with the chat video link classifier.
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "mpeg"
                    | "mpg" | "m2ts" | "flv" | "ogv" | "3gp"
            )
        })
}

fn resolve_local_video(path: &Path) -> Result<PathBuf, String> {
    if !is_local_video_path(path) {
        return Err("Expected an absolute local video file path".to_string());
    }
    let path = dunce::canonicalize(path).map_err(|error| error.to_string())?;
    // Shell dispatch follows file associations. Validate the target again after
    // resolving symlinks so a video link cannot dispatch an executable target.
    if !is_local_video_path(&path) || !path.is_file() {
        return Err("The selected path does not point to a local video file".to_string());
    }
    Ok(path)
}

/// Open a video selected in the desktop chat, including files outside the
/// workspace. This command is only registered with the desktop IPC handler.
#[tauri::command]
pub(crate) async fn open_local_video(
    window: tauri::WebviewWindow,
    path: String,
    choose_app: bool,
) -> Result<(), String> {
    let path = tauri::async_runtime::spawn_blocking(move || {
        let path = resolve_local_video(Path::new(&path))?;
        if !choose_app {
            tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|error| error.to_string())?;
        }
        Ok::<_, String>(path)
    })
    .await
    .map_err(|error| error.to_string())??;

    if choose_app {
        choose_video_app(window, path).await
    } else {
        Ok(())
    }
}

#[cfg(target_os = "windows")]
async fn choose_video_app(window: tauri::WebviewWindow, path: PathBuf) -> Result<(), String> {
    use windows::{
        core::{HSTRING, HRESULT, PCWSTR},
        Win32::{
            Foundation::ERROR_CANCELLED,
            UI::Shell::{SHOpenWithDialog, OAIF_EXEC, OPENASINFO},
        },
    };

    let (send, receive) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    window
        .run_on_main_thread(move || {
            let result = owner.hwnd().map_err(|error| error.to_string()).and_then(|hwnd| {
                let path = HSTRING::from(path.as_os_str());
                let options = OPENASINFO {
                    pcszFile: PCWSTR(path.as_ptr()),
                    pcszClass: PCWSTR::null(),
                    oaifInFlags: OAIF_EXEC,
                };
                // The callback runs on the window's UI thread, and `path` lives
                // until the modal shell dialog has returned.
                match unsafe { SHOpenWithDialog(Some(hwnd), &options) } {
                    Ok(()) => Ok(()),
                    Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(()),
                    Err(error) => Err(error.to_string()),
                }
            });
            let _ = send.send(result);
        })
        .map_err(|error| error.to_string())?;
    receive.await.map_err(|error| error.to_string())?
}

#[cfg(not(target_os = "windows"))]
async fn choose_video_app(_window: tauri::WebviewWindow, _path: PathBuf) -> Result<(), String> {
    Err("The system app picker is only available on Windows".to_string())
}

/// `/select,` argument for `explorer.exe`. Explorer parses the raw command
/// line itself, so the path is quoted *inside* the switch: Rust's default
/// argument escaping wraps the whole switch instead, which ends the path at
/// the first space and makes Explorer fall back to the default folder
/// (`…\Sublime Text 4\patch.zip` opened 文档).
#[cfg(target_os = "windows")]
fn explorer_select_arg(path: &str) -> String {
    format!("/select,\"{path}\"")
}

/// Reveal a local path in the OS file manager (Finder / Explorer / …).
///
/// Windows uses `explorer /select,…` rather than the opener plugin: the
/// plugin's SHOpenFolderAndSelectItems can fail with non-FILE_NOT_FOUND
/// HRESULTs that it silently swallows, which presents as "click does nothing".
#[tauri::command]
pub(crate) async fn reveal_in_file_manager(path: String) -> Result<(), String> {
    let expanded = expand_user_path(&path)?;
    // dunce: strip the \\?\ prefix std::fs::canonicalize adds on Windows;
    // `explorer /select` cannot parse UNC-prefixed paths.
    let canonical = dunce::canonicalize(&expanded)
        .map_err(|error| format!("Failed to resolve path `{path}`: {error}"))?;

    #[cfg(target_os = "macos")]
    {
        let status = tokio::process::Command::new("open")
            .arg("-R")
            .arg(&canonical)
            .status()
            .await
            .map_err(|error| format!("Failed to reveal in Finder: {error}"))?;
        if status.success() {
            return Ok(());
        }
        return Err(format!(
            "Failed to reveal in Finder ({}).",
            format_exit_detail(status.code())
        ));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // `raw_arg` hands Explorer the command line verbatim so the quoted
        // switch survives (see explorer_select_arg).
        // `spawn` (not `status`): explorer often exits non-zero on success.
        std::process::Command::new("explorer")
            .raw_arg(explorer_select_arg(&canonical.to_string_lossy()))
            .spawn()
            .map_err(|error| format!("Failed to open Explorer: {error}"))?;
        return Ok(());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        tauri_plugin_opener::reveal_item_in_dir(&canonical)
            .map_err(|error| format!("Failed to reveal in file manager: {error}"))
    }
}

const HTML_PREVIEW_DIR_NAME: &str = "ccgui-html-preview";
const MAX_HTML_PREVIEW_BYTES: usize = 512 * 1024;
const MAX_HTML_PREVIEW_FILES: usize = 24;

fn validate_html_preview(html: &str) -> Result<(), String> {
    if html.trim().is_empty() {
        return Err("HTML preview content is empty".to_string());
    }
    if html.len() > MAX_HTML_PREVIEW_BYTES {
        return Err(format!(
            "HTML preview exceeds maximum size of {MAX_HTML_PREVIEW_BYTES} bytes"
        ));
    }
    let lower = html.to_ascii_lowercase();
    if !lower.contains("content-security-policy") {
        return Err("HTML preview must include a Content-Security-Policy header".to_string());
    }
    if lower.contains("<script") {
        return Err("HTML preview must not contain script tags".to_string());
    }
    Ok(())
}

fn html_preview_filename(html: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    let digest = Sha256::digest(html.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("plan-{hex}.html")
}

fn prune_html_preview_dir(dir: &Path, keep_path: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let keep_name = keep_path.file_name();
    let mut others: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name() == keep_name {
            continue;
        }
        let is_html = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html"));
        if !is_html {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata
            .modified()
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        others.push((modified, path));
    }

    let max_others = MAX_HTML_PREVIEW_FILES.saturating_sub(1);
    if others.len() <= max_others {
        return;
    }
    others.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let remove_count = others.len() - max_others;
    for (_, old_path) in others.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(old_path);
    }
}

/// Validate and write a static HTML preview document into `dir`, pruning the
/// oldest `.html` preview files once the directory exceeds 24 entries.
fn write_html_preview_file(dir: &Path, html: &str) -> Result<PathBuf, String> {
    validate_html_preview(html)?;
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("Failed to create HTML preview directory: {error}"))?;
    let path = dir.join(html_preview_filename(html));
    std::fs::write(&path, html.as_bytes())
        .map_err(|error| format!("Failed to write HTML preview file: {error}"))?;
    prune_html_preview_dir(dir, &path);
    Ok(path)
}

/// Write a sanitized, script-free HTML preview document to a temporary file
/// and open it in the user's default system browser.
#[tauri::command]
pub(crate) async fn open_html_preview(html: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = std::env::temp_dir().join(HTML_PREVIEW_DIR_NAME);
        let path = write_html_preview_file(&dir, &html)?;
        tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_static_html(body: &str) -> String {
        format!(
            "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\"></head><body>{body}</body></html>"
        )
    }

    fn unique_preview_test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "ccgui-html-preview-test-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn html_preview_rejects_empty_and_oversized_documents() {
        let dir = unique_preview_test_dir("size");
        assert!(write_html_preview_file(&dir, "").is_err());
        assert!(write_html_preview_file(&dir, "   \n\t  ").is_err());

        let oversized_body = "x".repeat(MAX_HTML_PREVIEW_BYTES);
        let oversized = sample_static_html(&oversized_body);
        assert!(oversized.len() > MAX_HTML_PREVIEW_BYTES);
        assert!(write_html_preview_file(&dir, &oversized).is_err());
        assert!(!dir.exists());

        let exact_wrapper = sample_static_html("");
        let exact_body = "a".repeat(MAX_HTML_PREVIEW_BYTES - exact_wrapper.len());
        let exact_doc = sample_static_html(&exact_body);
        assert_eq!(exact_doc.len(), MAX_HTML_PREVIEW_BYTES);
        let written = write_html_preview_file(&dir, &exact_doc).expect("512 KiB boundary allowed");
        assert!(written.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_preview_rejects_missing_csp_or_script_tags() {
        let dir = unique_preview_test_dir("security");

        let no_csp = "<!doctype html><html><head></head><body><p>Hello</p></body></html>";
        assert!(write_html_preview_file(&dir, no_csp).is_err());

        let with_script = sample_static_html("<script>alert(1)</script>");
        assert!(write_html_preview_file(&dir, &with_script).is_err());

        let with_upper_script = sample_static_html("<SCRIPT src=\"https://evil.test/x.js\"></SCRIPT>");
        assert!(write_html_preview_file(&dir, &with_upper_script).is_err());

        assert!(!dir.exists());
    }

    #[test]
    fn html_preview_writes_hashed_file_and_prunes_oldest_over_limit() {
        let dir = unique_preview_test_dir("prune");
        std::fs::create_dir_all(&dir).unwrap();
        let unrelated = dir.join("keep.txt");
        std::fs::write(&unrelated, b"unrelated").unwrap();

        let oldest_html = sample_static_html("<p>plan-0</p>");
        let oldest_path = write_html_preview_file(&dir, &oldest_html).expect("write oldest");
        let name = oldest_path
            .file_name()
            .and_then(|value| value.to_str())
            .expect("utf-8 filename");
        assert!(name.starts_with("plan-"));
        assert!(name.ends_with(".html"));
        assert_eq!(name.len(), "plan-".len() + 16 + ".html".len());
        assert_eq!(std::fs::read_to_string(&oldest_path).unwrap(), oldest_html);

        // Deterministic filename for identical content.
        let repeat_path = write_html_preview_file(&dir, &oldest_html).expect("idempotent write");
        assert_eq!(repeat_path, oldest_path);

        // Ensure strictly newer mtime before generating 25 additional previews.
        std::thread::sleep(std::time::Duration::from_millis(25));

        let mut latest_path = oldest_path.clone();
        for i in 1..=25 {
            let doc = sample_static_html(&format!("<p>plan-{i}</p>"));
            latest_path = write_html_preview_file(&dir, &doc).expect("write preview");
        }

        let html_files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))
            })
            .collect();

        assert_eq!(html_files.len(), MAX_HTML_PREVIEW_FILES);
        assert!(!oldest_path.exists(), "oldest preview should be pruned");
        assert!(latest_path.exists(), "latest preview should be kept");
        assert!(unrelated.exists(), "non-html files must not be pruned");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_open_accepts_only_absolute_video_paths() {
        let root = std::env::current_dir().unwrap();
        assert!(is_local_video_path(&root.join("视频 #1.MP4")));
        assert!(!is_local_video_path(Path::new("relative.mp4")));
        assert!(!is_local_video_path(&root.join("demo.mp4.exe")));
        assert!(!is_local_video_path(&root.join("source.ts")));
        assert!(resolve_local_video(&root.join("missing-test-video.mp4")).is_err());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn system_open_rejects_windows_network_paths_and_alternate_streams() {
        assert!(!is_local_video_path(Path::new(r"\\server\share\demo.mp4")));
        assert!(!is_local_video_path(Path::new(r"\\?\UNC\server\share\demo.mp4")));
        assert!(!is_local_video_path(Path::new(r"C:\folder\demo.exe:stream.mp4")));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn explorer_select_argument_quotes_the_path_for_explorer() {
        assert_eq!(
            explorer_select_arg("S:\\AIWorker\\Sublime Text 4\\patch.zip"),
            "/select,\"S:\\AIWorker\\Sublime Text 4\\patch.zip\""
        );
        // Space-free paths keep the same quoted shape (Explorer accepts it).
        assert_eq!(
            explorer_select_arg("C:\\tmp\\a.zip"),
            "/select,\"C:\\tmp\\a.zip\""
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn chrome_aliases_resolve_to_platform_launch_candidates() {
        for alias in ["Google Chrome", "chrome", "google-chrome"] {
            let candidates = open_app_command_candidates(alias).expect("Chrome is allowed");
            #[cfg(target_os = "windows")]
            assert_eq!(candidates[0], "chrome");
            #[cfg(not(target_os = "windows"))]
            assert_eq!(candidates, vec!["google-chrome", "google-chrome-stable"]);
        }
        assert!(open_app_command_candidates("chrome --remote-debugging-port=9222").is_none());
        assert!(open_app_command_candidates("powershell").is_none());
        assert_eq!(open_app_command_candidates("VS Code").unwrap()[0], "code");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn chrome_is_an_allowed_macos_application() {
        assert!(ALLOWED_MACOS_APPS.contains(&"Google Chrome"));
    }
}
