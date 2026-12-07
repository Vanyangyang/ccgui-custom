use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, WindowEvent};

const CURRENT_VERSION: u32 = 1;
pub const DEFAULT_INNER_WIDTH: f64 = 1400.0;
pub const DEFAULT_INNER_HEIGHT: f64 = 900.0;
pub const MIN_INNER_WIDTH: f64 = 900.0;
pub const MIN_INNER_HEIGHT: f64 = 600.0;
const MIN_VALID_OUTER_DIMENSION: u32 = 200;
const DEBOUNCE_MS: u64 = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MainWindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MainWindowState {
    #[serde(default = "default_version")]
    pub version: u32,
    pub normal: MainWindowBounds,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<String>,
    #[serde(default = "default_dpi")]
    pub dpi: f64,
}

fn default_version() -> u32 {
    CURRENT_VERSION
}

fn default_dpi() -> f64 {
    1.0
}

#[derive(Debug, Clone)]
struct WindowSample {
    minimized: bool,
    maximized: bool,
    outer: Option<MainWindowBounds>,
    monitor: Option<String>,
    dpi: f64,
    fallback_normal: Option<MainWindowBounds>,
}

struct Tracker {
    enabled: AtomicBool,
    revision: AtomicU64,
    latest: Mutex<Option<MainWindowState>>,
    last_saved: Mutex<Option<MainWindowState>>,
}

impl Tracker {
    fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            revision: AtomicU64::new(0),
            latest: Mutex::new(None),
            last_saved: Mutex::new(None),
        }
    }
}

static TRACKER: OnceLock<Tracker> = OnceLock::new();
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn tracker() -> &'static Tracker {
    TRACKER.get_or_init(Tracker::new)
}

pub fn state_path() -> PathBuf {
    crate::paths::app_home().join("window-state.json")
}

fn is_fixture_mode() -> bool {
    #[cfg(feature = "test-harness")]
    {
        crate::test_harness::runtime_fixture_enabled()
    }
    #[cfg(not(feature = "test-harness"))]
    {
        false
    }
}

fn valid_dpi(dpi: f64) -> f64 {
    if dpi.is_finite() && dpi > 0.0 && dpi <= 8.0 {
        dpi
    } else {
        1.0
    }
}

fn sanitize_loaded(mut state: MainWindowState) -> Option<MainWindowState> {
    if state.version != CURRENT_VERSION {
        return None;
    }
    if state.normal.width < MIN_VALID_OUTER_DIMENSION
        || state.normal.height < MIN_VALID_OUTER_DIMENSION
    {
        return None;
    }
    state.dpi = valid_dpi(state.dpi);
    Some(state)
}

pub fn load_from_path(path: &Path) -> Option<MainWindowState> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: MainWindowState = serde_json::from_str(&raw).ok()?;
    sanitize_loaded(parsed)
}

pub fn save_to_path(path: &Path, state: &MainWindowState) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create window-state dir: {e}"))?;
    }
    let payload = serde_json::to_string_pretty(state)
        .map_err(|e| format!("serialize window-state: {e}"))?;
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        "window-state.json.tmp.{}.{}",
        std::process::id(),
        seq
    ));
    std::fs::write(&tmp, &payload).map_err(|e| format!("write window-state tmp: {e}"))?;
    if std::fs::rename(&tmp, path).is_err() {
        let write_result = std::fs::write(path, &payload);
        let _ = std::fs::remove_file(&tmp);
        write_result.map_err(|e| format!("write window-state: {e}"))?;
    }
    Ok(())
}

/// Default centered physical bounds when we have no prior normal rectangle.
pub fn default_bounds(work: &MainWindowBounds, dpi: f64) -> MainWindowBounds {
    let scale = valid_dpi(dpi);
    let width = ((DEFAULT_INNER_WIDTH * scale).round() as u32)
        .min(work.width.max(1))
        .max(1);
    let height = ((DEFAULT_INNER_HEIGHT * scale).round() as u32)
        .min(work.height.max(1))
        .max(1);
    MainWindowBounds {
        x: (work.x as i64 + work.width.saturating_sub(width) as i64 / 2) as i32,
        y: (work.y as i64 + work.height.saturating_sub(height) as i64 / 2) as i32,
        width,
        height,
    }
}

/// Fit saved physical outer bounds onto a target monitor work area, scaling
/// across DPI changes and clamping so the window stays fully reachable.
pub fn fit_bounds(
    normal: &MainWindowBounds,
    old_dpi: f64,
    dpi: f64,
    work: &MainWindowBounds,
) -> MainWindowBounds {
    let target_dpi = valid_dpi(dpi);
    let source_dpi = valid_dpi(old_dpi);
    let ratio = target_dpi / source_dpi;
    let min_w = ((MIN_INNER_WIDTH * target_dpi).round() as u32)
        .min(work.width.max(1))
        .max(1);
    let min_h = ((MIN_INNER_HEIGHT * target_dpi).round() as u32)
        .min(work.height.max(1))
        .max(1);
    let width = ((normal.width as f64 * ratio).round() as u32)
        .clamp(min_w, work.width.max(1));
    let height = ((normal.height as f64 * ratio).round() as u32)
        .clamp(min_h, work.height.max(1));
    let max_x = work.x as i64 + work.width.saturating_sub(width) as i64;
    let max_y = work.y as i64 + work.height.saturating_sub(height) as i64;
    MainWindowBounds {
        x: (normal.x as i64).clamp(work.x as i64, max_x) as i32,
        y: (normal.y as i64).clamp(work.y as i64, max_y) as i32,
        width,
        height,
    }
}

fn contains_center(work: &MainWindowBounds, bounds: &MainWindowBounds) -> bool {
    let cx = bounds.x as i64 + (bounds.width as i64 / 2);
    let cy = bounds.y as i64 + (bounds.height as i64 / 2);
    cx >= work.x as i64
        && cx < work.x as i64 + work.width as i64
        && cy >= work.y as i64
        && cy < work.y as i64 + work.height as i64
}

fn select_monitor_index(
    saved: &MainWindowState,
    monitors: &[(Option<String>, MainWindowBounds)],
    primary_index: Option<usize>,
) -> Option<usize> {
    if monitors.is_empty() {
        return None;
    }
    if let Some(target_name) = saved.monitor.as_ref() {
        if let Some(idx) = monitors
            .iter()
            .position(|(name, _)| name.as_ref() == Some(target_name))
        {
            return Some(idx);
        }
    }
    if let Some(idx) = monitors
        .iter()
        .position(|(_, work)| contains_center(work, &saved.normal))
    {
        return Some(idx);
    }
    if let Some(idx) = primary_index.filter(|&i| i < monitors.len()) {
        return Some(idx);
    }
    Some(0)
}

fn merge_sample(
    previous: Option<&MainWindowState>,
    sample: WindowSample,
) -> Option<MainWindowState> {
    if sample.minimized {
        return None;
    }
    let dpi = valid_dpi(sample.dpi);
    if sample.maximized {
        // Maximization must preserve the last non-maximized rectangle so
        // un-maximizing after relaunch returns to the user's normal size.
        if let Some(prev) = previous {
            let mut next = prev.clone();
            next.version = CURRENT_VERSION;
            next.maximized = true;
            if sample.monitor.is_some() {
                next.monitor = sample.monitor;
            }
            return Some(next);
        }
        let normal = sample.fallback_normal?;
        return Some(MainWindowState {
            version: CURRENT_VERSION,
            normal,
            maximized: true,
            monitor: sample.monitor,
            dpi,
        });
    }
    let outer = sample.outer?;
    if outer.width < MIN_VALID_OUTER_DIMENSION || outer.height < MIN_VALID_OUTER_DIMENSION {
        return None;
    }
    Some(MainWindowState {
        version: CURRENT_VERSION,
        normal: outer,
        maximized: false,
        monitor: sample.monitor,
        dpi,
    })
}

fn work_bounds(monitor: &tauri::Monitor) -> MainWindowBounds {
    let area = monitor.work_area();
    MainWindowBounds {
        x: area.position.x,
        y: area.position.y,
        width: area.size.width,
        height: area.size.height,
    }
}

fn sample_window(window: &WebviewWindow) -> Option<WindowSample> {
    let minimized = window.is_minimized().ok()?;
    if minimized {
        return Some(WindowSample {
            minimized: true,
            maximized: false,
            outer: None,
            monitor: None,
            dpi: 1.0,
            fallback_normal: None,
        });
    }
    let maximized = window.is_maximized().ok()?;
    let dpi = window.scale_factor().ok().map(valid_dpi).unwrap_or(1.0);
    let current_monitor = window.current_monitor().ok().flatten();
    let monitor_name = current_monitor.as_ref().and_then(|m| m.name().cloned());
    let fallback_normal = current_monitor
        .as_ref()
        .map(|m| default_bounds(&work_bounds(m), m.scale_factor()));
    let outer = if maximized {
        None
    } else {
        let pos = window.outer_position().ok()?;
        let size = window.outer_size().ok()?;
        Some(MainWindowBounds {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        })
    };
    Some(WindowSample {
        minimized: false,
        maximized,
        outer,
        monitor: monitor_name,
        dpi,
        fallback_normal,
    })
}

/// Peek whether a valid persisted main-window state exists (used to decide
/// whether the main window should be built hidden before applying bounds).
pub fn peek_saved_state() -> Option<MainWindowState> {
    if is_fixture_mode() {
        return None;
    }
    load_from_path(&state_path())
}

fn apply_saved_state(window: &WebviewWindow, saved: &MainWindowState) -> Result<MainWindowState, String> {
    let monitors = window.available_monitors().map_err(|e| e.to_string())?;
    let primary = window.primary_monitor().map_err(|e| e.to_string())?;
    let monitor_entries: Vec<(Option<String>, MainWindowBounds)> = monitors
        .iter()
        .map(|m| (m.name().cloned(), work_bounds(m)))
        .collect();
    let primary_index = primary.as_ref().and_then(|p| {
        let p_area = work_bounds(p);
        monitors
            .iter()
            .position(|m| m.name() == p.name() && work_bounds(m) == p_area)
    });
    let idx = select_monitor_index(saved, &monitor_entries, primary_index)
        .ok_or_else(|| "main_window_monitor_unavailable".to_string())?;
    let monitor = &monitors[idx];
    let work = monitor_entries[idx].1;
    let monitor_dpi = valid_dpi(monitor.scale_factor());
    let bounds = fit_bounds(&saved.normal, saved.dpi, monitor_dpi, &work);

    // Move first so border measurements use the destination monitor's DPI.
    window
        .set_position(PhysicalPosition::new(bounds.x, bounds.y))
        .map_err(|e| e.to_string())?;
    let outer = window.outer_size().map_err(|e| e.to_string())?;
    let inner = window.inner_size().map_err(|e| e.to_string())?;
    let frame_w = outer.width.saturating_sub(inner.width);
    let frame_h = outer.height.saturating_sub(inner.height);
    let target_inner_w = bounds.width.saturating_sub(frame_w).max(1);
    let target_inner_h = bounds.height.saturating_sub(frame_h).max(1);
    window
        .set_size(PhysicalSize::new(target_inner_w, target_inner_h))
        .map_err(|e| e.to_string())?;
    window
        .set_position(PhysicalPosition::new(bounds.x, bounds.y))
        .map_err(|e| e.to_string())?;

    let actual_pos = window.outer_position().unwrap_or(PhysicalPosition::new(bounds.x, bounds.y));
    let actual_size = window.outer_size().unwrap_or(PhysicalSize::new(bounds.width, bounds.height));
    if saved.maximized {
        window.maximize().map_err(|e| e.to_string())?;
    }

    Ok(MainWindowState {
        version: CURRENT_VERSION,
        normal: MainWindowBounds {
            x: actual_pos.x,
            y: actual_pos.y,
            width: actual_size.width.max(MIN_VALID_OUTER_DIMENSION),
            height: actual_size.height.max(MIN_VALID_OUTER_DIMENSION),
        },
        maximized: saved.maximized,
        monitor: monitor.name().cloned(),
        dpi: monitor_dpi,
    })
}

/// Apply saved main-window geometry (if present) and arm event tracking.
pub fn restore_and_enable(window: &WebviewWindow, saved: Option<MainWindowState>) {
    if is_fixture_mode() {
        return;
    }
    let t = tracker();
    if let Some(saved) = saved {
        match apply_saved_state(window, &saved) {
            Ok(restored) => {
                *t.latest.lock() = Some(restored.clone());
                *t.last_saved.lock() = Some(restored);
            }
            Err(error) => {
                eprintln!("[window-state] restore failed, using default bounds: {error}");
                *t.latest.lock() = Some(saved.clone());
                *t.last_saved.lock() = Some(saved);
            }
        }
    } else if let Some(sample) = sample_window(window) {
        if let Some(initial) = merge_sample(None, sample) {
            *t.latest.lock() = Some(initial);
        }
    }
    t.enabled.store(true, Ordering::Release);
}

fn record_sample(window: &WebviewWindow) -> Option<MainWindowState> {
    let sample = sample_window(window)?;
    let t = tracker();
    let mut guard = t.latest.lock();
    let next = merge_sample(guard.as_ref(), sample)?;
    if guard.as_ref() == Some(&next) {
        return None;
    }
    *guard = Some(next.clone());
    Some(next)
}

fn persist_if_changed(state: MainWindowState) {
    let t = tracker();
    let mut saved = t.last_saved.lock();
    if saved.as_ref() == Some(&state) {
        return;
    }
    if let Err(error) = save_to_path(&state_path(), &state) {
        eprintln!("[window-state] save failed: {error}");
        return;
    }
    *saved = Some(state);
}

/// Immediately sample (if window still exists) and flush the latest state to disk.
pub fn flush_main_window(app: &AppHandle) {
    if is_fixture_mode() {
        return;
    }
    let t = tracker();
    if !t.enabled.load(Ordering::Acquire) {
        return;
    }
    t.revision.fetch_add(1, Ordering::AcqRel);
    if let Some(window) = app.get_webview_window("main") {
        let _ = record_sample(&window);
    }
    let snapshot = t.latest.lock().clone();
    if let Some(state) = snapshot {
        persist_if_changed(state);
    }
}

pub fn handle_window_event(window: &tauri::Window, event: &WindowEvent) {
    if window.label() != "main" || is_fixture_mode() {
        return;
    }
    let t = tracker();
    if !t.enabled.load(Ordering::Acquire) {
        return;
    }
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let Some(webview) = window.app_handle().get_webview_window("main") else {
                return;
            };
            if record_sample(&webview).is_none() {
                return;
            }
            let rev = t.revision.fetch_add(1, Ordering::AcqRel) + 1;
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)).await;
                let t = tracker();
                if t.revision.load(Ordering::Acquire) != rev {
                    return;
                }
                let snapshot = t.latest.lock().clone();
                if let Some(state) = snapshot {
                    persist_if_changed(state);
                }
            });
        }
        WindowEvent::CloseRequested { .. } => {
            flush_main_window(window.app_handle());
        }
        WindowEvent::Destroyed => {
            t.revision.fetch_add(1, Ordering::AcqRel);
            let snapshot = t.latest.lock().clone();
            if let Some(state) = snapshot {
                persist_if_changed(state);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(x: i32, y: i32, width: u32, height: u32) -> MainWindowBounds {
        MainWindowBounds { x, y, width, height }
    }

    #[test]
    fn fit_bounds_preserves_in_range_window_and_scales_across_dpi() {
        let screen = work(0, 0, 2560, 1440);
        let saved = work(120, 80, 1400, 900);
        assert_eq!(fit_bounds(&saved, 1.0, 1.0, &screen), saved);

        // Moving from 100% DPI monitor to 150% DPI monitor scales dimensions.
        let hidpi = work(0, 0, 3840, 2160);
        assert_eq!(
            fit_bounds(&saved, 1.0, 1.5, &hidpi),
            work(120, 80, 2100, 1350)
        );
    }

    #[test]
    fn fit_bounds_clamps_disconnected_offscreen_window_into_work_area() {
        let primary = work(0, 0, 1920, 1040);
        // Previously on a disconnected right-hand monitor at x=2400.
        let offscreen = work(2400, -120, 2200, 1200);
        let fitted = fit_bounds(&offscreen, 1.0, 1.0, &primary);
        assert_eq!(fitted, work(0, 0, 1920, 1040));

        // Partially off bottom-right edge gets pulled back fully onscreen.
        let shifted = work(1500, 700, 1200, 800);
        assert_eq!(fit_bounds(&shifted, 1.0, 1.0, &primary), work(720, 240, 1200, 800));
    }

    #[test]
    fn select_monitor_prefers_name_then_center_then_primary() {
        let left = (Some("DISPLAY1".into()), work(0, 0, 1920, 1080));
        let right = (Some("DISPLAY2".into()), work(1920, 0, 2560, 1440));
        let monitors = vec![left, right];

        let by_name = MainWindowState {
            version: CURRENT_VERSION,
            normal: work(100, 100, 1200, 800),
            maximized: false,
            monitor: Some("DISPLAY2".into()),
            dpi: 1.0,
        };
        assert_eq!(select_monitor_index(&by_name, &monitors, Some(0)), Some(1));

        let by_center = MainWindowState {
            version: CURRENT_VERSION,
            normal: work(2100, 100, 1200, 800),
            maximized: false,
            monitor: Some("REMOVED".into()),
            dpi: 1.0,
        };
        assert_eq!(select_monitor_index(&by_center, &monitors, Some(0)), Some(1));

        let fallback_primary = MainWindowState {
            version: CURRENT_VERSION,
            normal: work(9000, 9000, 1200, 800),
            maximized: false,
            monitor: Some("REMOVED".into()),
            dpi: 1.0,
        };
        assert_eq!(select_monitor_index(&fallback_primary, &monitors, Some(0)), Some(0));
    }

    #[test]
    fn merge_sample_ignores_minimized_and_preserves_normal_bounds_when_maximized() {
        let initial = MainWindowState {
            version: CURRENT_VERSION,
            normal: work(150, 90, 1320, 860),
            maximized: false,
            monitor: Some("DISPLAY1".into()),
            dpi: 1.25,
        };
        // Minimized events must never overwrite normal or maximized state.
        let min_sample = WindowSample {
            minimized: true,
            maximized: false,
            outer: Some(work(-32000, -32000, 160, 28)),
            monitor: None,
            dpi: 1.0,
            fallback_normal: None,
        };
        assert_eq!(merge_sample(Some(&initial), min_sample), None);

        // Maximizing keeps the previous normal bounds and DPI intact.
        let max_sample = WindowSample {
            minimized: false,
            maximized: true,
            outer: None,
            monitor: Some("DISPLAY2".into()),
            dpi: 1.5,
            fallback_normal: Some(work(0, 0, 1400, 900)),
        };
        let merged = merge_sample(Some(&initial), max_sample).expect("maximized state");
        assert_eq!(merged.normal, initial.normal);
        assert_eq!(merged.dpi, initial.dpi);
        assert!(merged.maximized);
        assert_eq!(merged.monitor.as_deref(), Some("DISPLAY2"));
    }

    #[test]
    fn load_and_save_roundtrip_and_rejects_corrupt_or_tiny_bounds() {
        let dir = std::env::temp_dir().join(format!(
            "ccgui-window-state-test-{}",
            std::process::id()
        ));
        let path = dir.join("window-state.json");
        let _ = std::fs::remove_dir_all(&dir);

        let state = MainWindowState {
            version: CURRENT_VERSION,
            normal: work(240, 120, 1500, 960),
            maximized: true,
            monitor: Some("DISPLAY1".into()),
            dpi: 1.25,
        };
        save_to_path(&path, &state).expect("save");
        assert_eq!(load_from_path(&path), Some(state));

        std::fs::write(&path, "{not valid json").expect("corrupt");
        assert_eq!(load_from_path(&path), None);

        let tiny = MainWindowState {
            version: CURRENT_VERSION,
            normal: work(0, 0, 40, 40),
            maximized: false,
            monitor: None,
            dpi: 1.0,
        };
        save_to_path(&path, &tiny).expect("save tiny");
        assert_eq!(load_from_path(&path), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
