//! The centered, owned window showing one already-stored pair of perspectives.
use super::*;
use tauri::{
    LogicalSize, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use uuid::Uuid;

pub(super) const LABEL: &str = "assistant-notice-debate";
const REVIEW_CHANGED: &str = "assistant-notices://debate-changed";
const REVIEW_WIDTH: f64 = 720.0;
const INITIAL_HEIGHT: f64 = 320.0;
const MIN_CONTENT_HEIGHT: f64 = 180.0;
const MAX_CONTENT_HEIGHT: f64 = 720.0;
const WORK_AREA_RESERVE: u32 = 64;

#[derive(Clone)]
pub(super) struct Review {
    pub(super) notice_id: String,
    pub(super) live: bool,
    pub(super) window_token: Uuid,
    pub(super) first_content_fit: bool,
}

#[derive(Serialize)]
pub(crate) struct ReviewData {
    notice: Notice,
    live: bool,
    status: Status,
}

pub(super) fn review_gate(window: &tauri::Window) -> Result<(), String> {
    if window.label() != LABEL || crate::paths::is_dev_profile() {
        Err("unsupported_window".into())
    } else {
        Ok(())
    }
}

fn centered_axis(origin: i32, owner_size: u32, window_size: u32, work: Option<(i32, u32)>) -> i32 {
    let centered = i64::from(origin) + (i64::from(owner_size) - i64::from(window_size)) / 2;
    let constrained = work.map_or(centered, |(start, size)| {
        let start = i64::from(start);
        centered.clamp(start, start + i64::from(size.saturating_sub(window_size)))
    });
    constrained.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn place(window: &WebviewWindow, main: &WebviewWindow) -> tauri::Result<()> {
    let monitor = main.current_monitor()?;
    let area = monitor.as_ref().map(|m| m.work_area());
    let scale = monitor.as_ref().map_or(1.0, |m| m.scale_factor());
    let fits = |pixels: u32, preferred: f64| {
        preferred.min((f64::from(pixels.saturating_sub(WORK_AREA_RESERVE)) / scale).max(1.0))
    };
    let (width, height) = area.map_or((REVIEW_WIDTH, INITIAL_HEIGHT), |area| {
        (
            fits(area.size.width, REVIEW_WIDTH),
            fits(area.size.height, INITIAL_HEIGHT),
        )
    });
    let origin = main.outer_position()?;
    let owner = main.outer_size()?;
    window.set_position(origin)?;
    window.set_size(LogicalSize::new(width, height))?;
    let size = window.outer_size()?;
    window.set_position(PhysicalPosition::new(
        centered_axis(
            origin.x,
            owner.width,
            size.width,
            area.map(|a| (a.position.x, a.size.width)),
        ),
        centered_axis(
            origin.y,
            owner.height,
            size.height,
            area.map(|a| (a.position.y, a.size.height)),
        ),
    ))
}

fn content_height_pixels(height: f64, scale: f64, work_height: Option<u32>, chrome: u32) -> u32 {
    let fitted = (height.clamp(MIN_CONTENT_HEIGHT, MAX_CONTENT_HEIGHT) * scale).ceil() as u32;
    work_height.map_or(fitted, |work_height| {
        fitted.min(
            work_height
                .saturating_sub(WORK_AREA_RESERVE)
                .saturating_sub(chrome)
                .max(1),
        )
    })
}

fn resized_top(
    top: i32,
    previous_height: u32,
    next_height: u32,
    work: Option<(i32, u32)>,
    first_fit: bool,
) -> i32 {
    let anchor_height = if first_fit {
        previous_height
    } else {
        next_height
    };
    centered_axis(top, anchor_height, next_height, work)
}

fn fit_content_height(
    window: &tauri::Window,
    requested_height: f64,
    first_fit: bool,
) -> tauri::Result<()> {
    let inner = window.inner_size()?;
    let outer = window.outer_size()?;
    let chrome = outer.height.saturating_sub(inner.height);
    let monitor = window.current_monitor()?;
    let area = monitor.as_ref().map(|m| m.work_area());
    let height = content_height_pixels(
        requested_height,
        window.scale_factor()?,
        area.map(|a| a.size.height),
        chrome,
    );
    if height == inner.height {
        return Ok(());
    }
    let position = window.outer_position()?;
    let y = resized_top(
        position.y,
        outer.height,
        height.saturating_add(chrome),
        area.map(|a| (a.position.y, a.size.height)),
        first_fit,
    );
    window.set_size(PhysicalSize::new(inner.width, height))?;
    if y != position.y {
        window.set_position(PhysicalPosition::new(position.x, y))?;
    }
    Ok(())
}

fn clear_review(service: &Service, window_token: Uuid) {
    let mut inner = service.inner.lock();
    if inner
        .debate_review
        .as_ref()
        .is_some_and(|review| review.window_token == window_token)
    {
        let review = inner.debate_review.take().expect("matching review");
        if review.live {
            if let Some(store) = &service.store {
                let _ = Service::release_hold(store, &mut inner, &review.notice_id, now());
            }
        }
    }
}

fn build(
    service: &Arc<Service>,
    main: &WebviewWindow,
    token: Uuid,
    zh: bool,
) -> tauri::Result<WebviewWindow> {
    let builder =
        WebviewWindowBuilder::new(&service.app, LABEL, WebviewUrl::App("index.html".into()));
    #[cfg(feature = "test-harness")]
    let builder = if let Some(paths) = service
        .app
        .try_state::<super::native_fixture::FixturePaths>()
    {
        builder.data_directory(paths.overlay_data.with_file_name("webview-debate"))
    } else {
        builder
    };
    let window = builder
        .parent(main)?
        .initialization_script("window.location.hash = '#/assistant-notice-debate';")
        .title(if zh {
            "对比旁白观点"
        } else {
            "Compare aside perspectives"
        })
        .inner_size(REVIEW_WIDTH, INITIAL_HEIGHT)
        .visible(false)
        .skip_taskbar(true)
        .minimizable(false)
        .maximizable(false)
        .build()?;
    let weak = Arc::downgrade(service);
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            if let Some(service) = weak.upgrade() {
                tauri::async_runtime::spawn(async move { clear_review(&service, token) });
            }
        }
    });
    Ok(window)
}

#[tauri::command]
pub(crate) async fn assistant_notices_open_debate(
    window: tauri::Window,
    state: tauri::State<'_, Arc<Service>>,
    id: String,
    live_debate: Option<bool>,
) -> Result<(), String> {
    gate(&window, false)?;
    let _transition = state.debate_window_gate.lock().await;
    let main = state
        .app
        .get_webview_window(MAIN)
        .ok_or("window_unavailable")?;
    let existing = state.app.get_webview_window(LABEL);
    let (token, zh) = {
        let mut inner = state.inner.lock();
        let store = state.usable(&inner)?;
        let at = now();
        let item = store
            .get(&id)?
            .filter(|item| item.kind == NoticeKind::Aside && item.entries.len() == 2)
            .ok_or("notice_unavailable")?;
        let live = live_debate == Some(true) && inner.active_debate(&item, at);
        let prior = inner.debate_review.clone();
        let token = prior
            .as_ref()
            .filter(|_| existing.is_some())
            .map_or_else(Uuid::new_v4, |review| review.window_token);
        inner.debate_review = Some(Review {
            notice_id: id.clone(),
            live,
            window_token: token,
            first_content_fit: true,
        });
        if live {
            if let Err(error) = Service::hold(store, &mut inner, &id, true, at) {
                inner.debate_review = prior;
                return Err(error);
            }
        }
        if let Some(prior) = prior.filter(|review| review.live && (!live || review.notice_id != id))
        {
            let _ = Service::release_hold(store, &mut inner, &prior.notice_id, at);
        }
        (token, inner.locale == "zh-CN")
    };
    let result = (|| -> tauri::Result<()> {
        if main.is_minimized()? {
            main.unminimize()?;
        }
        if !main.is_visible()? {
            main.show()?;
        }
        let window = match existing {
            Some(window) => window,
            None => build(&state, &main, token, zh)?,
        };
        place(&window, &main)?;
        window.emit(REVIEW_CHANGED, ())?;
        window.show()?;
        window.set_focus()?;
        window.as_ref().set_focus()
    })();
    if let Err(error) = result {
        eprintln!("[assistant-notices] comparison window failed: {error}");
        clear_review(&state, token);
        if let Some(window) = state.app.get_webview_window(LABEL) {
            let _ = window.destroy();
        }
        return Err("window_unavailable".into());
    }
    // Shutdown may race the asynchronous webview creation.
    let stopped = state.inner.lock().stopped;
    if stopped {
        if let Some(window) = state.app.get_webview_window(LABEL) {
            let _ = window.destroy();
        }
        return Err("stopped".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn assistant_notices_debate_current(
    window: tauri::Window,
    state: tauri::State<'_, Arc<Service>>,
) -> Result<Option<ReviewData>, String> {
    review_gate(&window)?;
    let inner = state.inner.lock();
    let store = state.usable(&inner)?;
    let Some(review) = &inner.debate_review else {
        return Ok(None);
    };
    Ok(store.get(&review.notice_id)?.map(|notice| ReviewData {
        live: review.live && inner.active_debate(&notice, now()),
        notice,
        status: inner.status(),
    }))
}

#[tauri::command]
pub(crate) async fn assistant_notices_debate_close(window: tauri::Window) -> Result<(), String> {
    review_gate(&window)?;
    window.close().map_err(|_| "window_unavailable".into())
}

#[tauri::command]
pub(crate) async fn assistant_notices_debate_size(
    window: tauri::Window,
    state: tauri::State<'_, Arc<Service>>,
    id: String,
    height: f64,
) -> Result<(), String> {
    review_gate(&window)?;
    if !height.is_finite() || height <= 0.0 {
        return Err("invalid_size".into());
    }
    let _transition = state.debate_window_gate.lock().await;
    let first_fit = {
        let inner = state.inner.lock();
        state.usable(&inner)?;
        inner
            .debate_review_for(&id)
            .ok_or("notice_unavailable")?
            .first_content_fit
    };
    fit_content_height(&window, height, first_fit).map_err(|_| "window_unavailable")?;
    if first_fit {
        if let Some(review) = state.inner.lock().debate_review.as_mut() {
            review.first_content_fit = false;
        }
    }
    Ok(())
}

pub(super) async fn close_if_reviewing(service: &Service, token: Uuid, id: &str) {
    let _transition = service.debate_window_gate.lock().await;
    let matches = service
        .inner
        .lock()
        .debate_review_for(id)
        .is_some_and(|review| review.window_token == token);
    if matches {
        if let Some(window) = service.app.get_webview_window(LABEL) {
            let _ = window.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_on_the_owner_and_uses_the_monitors_work_area() {
        assert_eq!(centered_axis(100, 1000, 720, Some((0, 1920))), 240);
        assert_eq!(centered_axis(-1800, 1400, 720, Some((-1920, 1920))), -1460);
        assert_eq!(centered_axis(1780, 240, 720, Some((0, 1920))), 1200);
        assert_eq!(centered_axis(-50, 600, 720, Some((0, 640))), 0);
    }

    #[test]
    fn caps_review_height_at_the_monitor_work_area_and_nominal_limit() {
        assert_eq!(content_height_pixels(410.0, 1.25, Some(1200), 40), 513);
        assert_eq!(content_height_pixels(3200.0, 1.25, Some(1200), 40), 900);
        assert_eq!(content_height_pixels(3200.0, 1.25, Some(840), 40), 736);
        assert_eq!(content_height_pixels(95.0, 1.0, None, 30), 180);
    }

    #[test]
    fn centers_the_first_fit_and_only_adjusts_the_top_when_needed_afterward() {
        let work = Some((0, 1000));
        assert_eq!(resized_top(360, 320, 540, work, true), 250);
        assert_eq!(resized_top(360, 320, 540, work, false), 360);
        assert_eq!(resized_top(360, 540, 720, work, false), 280);
        assert_eq!(resized_top(280, 720, 320, work, false), 280);
    }
}
