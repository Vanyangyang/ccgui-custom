use super::recording::{Heartbeat, Recording};
use super::{timestamp_ms, trace_profile, MetricsState, PerformanceDiagnostics, RendererSample};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{Manager, WebviewWindow, WindowEvent};
use tokio::sync::oneshot;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
    DevToolsProtocolEventReceivedEventHandler,
};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

const POLL: Duration = Duration::from_secs(2);
const STALL: Duration = Duration::from_secs(10);
const TRACE_WINDOW: Duration = Duration::from_secs(30);
const INPUT_CAPTURE_INTERVAL: Duration = Duration::from_secs(30);
const INPUT_PROFILE_TAIL: Duration = Duration::from_secs(25);
const RETRY: Duration = Duration::from_secs(30);
const CDP_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_TRACE_BYTES: usize = 8 * 1024 * 1024;
const TRACE_EVENT: &str = "Tracing.tracingComplete";
// The trace is armed while the renderer is responsive. Ending it and reading
// its stream go through the browser process even while JavaScript is stuck.
const TRACE_PARAMS: &str = r#"{"transferMode":"ReturnAsStream","traceConfig":{"recordMode":"recordContinuously","traceBufferSizeInKb":2048,"includedCategories":["disabled-by-default-v8.cpu_profiler"],"excludedCategories":["*"]}}"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum CaptureTrigger {
    HeartbeatTimeout,
    InputDelay,
}

struct Capture {
    trigger: CaptureTrigger,
    heartbeat: Heartbeat,
    slow_input: Option<Heartbeat>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InputEvidence {
    received_at_ms: u64,
    sample: RendererSample,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StallReport {
    schema_version: u32,
    trigger: CaptureTrigger,
    detected_at_ms: u64,
    renderer_silent_ms: u64,
    last_renderer_received_at_ms: u64,
    last_renderer: RendererSample,
    #[serde(skip_serializing_if = "Option::is_none")]
    slow_input: Option<InputEvidence>,
    native: Option<PerformanceDiagnostics>,
    version: String,
    frontend_fingerprint: Option<&'static str>,
    trace_window_ms: Option<u64>,
    trace_status: &'static str,
    trace_data_loss: Option<bool>,
    profiles: Vec<trace_profile::RendererProfile>,
}

pub(crate) fn install(window: &WebviewWindow) {
    let state = window.state::<MetricsState>();
    let (Some(recording), Ok(hwnd)) = (state.recording.clone(), window.hwnd()) else {
        return;
    };
    let handle = hwnd.0 as usize;
    let alive = Arc::new(AtomicBool::new(true));
    let window_alive = alive.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            window_alive.store(false, Ordering::Release);
        }
    });
    let window = window.clone();
    tauri::async_runtime::spawn(watch(window, handle, recording, alive));
}

async fn watch(
    window: WebviewWindow,
    handle: usize,
    recording: Arc<Recording>,
    alive: Arc<AtomicBool>,
) {
    let mut armed = None;
    let mut arming: Option<(u64, Reply)> = None;
    let mut generation = 0;
    let mut reported_heartbeat = None;
    let mut next_input_capture = Instant::now();
    let mut next_arm = Instant::now();
    let mut last_poll = Instant::now();
    while alive.load(Ordering::Acquire) {
        tokio::time::sleep(POLL).await;
        if !alive.load(Ordering::Acquire) {
            break;
        }
        let now = Instant::now();
        let delayed_poll = now.duration_since(last_poll) > STALL;
        last_poll = now;
        let enabled = window.state::<MetricsState>().enabled().unwrap_or(false);
        let visible = {
            let hwnd = HWND(handle as *mut _);
            unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
        };
        let (current_generation, heartbeat, slow_input) = recording.take_watch_checkpoints();
        if generation != current_generation {
            generation = current_generation;
            next_input_capture = now;
            if armed.take().is_some() {
                discard_trace(&window).await;
            }
        }
        let heartbeat = heartbeat.filter(|heartbeat| !heartbeat.sample.hidden);
        if let Some((requested_generation, pending)) = arming.as_mut() {
            match pending.try_recv() {
                Ok(Ok(_)) => {
                    let current = *requested_generation == generation;
                    arming = None;
                    if !current {
                        discard_trace(&window).await;
                        continue;
                    }
                    armed = Some(now);
                }
                Ok(Err(_)) | Err(oneshot::error::TryRecvError::Closed) => {
                    arming = None;
                    next_arm = now + RETRY;
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        if !enabled || !visible || heartbeat.is_none() {
            if armed.take().is_some() {
                discard_trace(&window).await;
            }
            continue;
        }
        let Some(heartbeat) = heartbeat else { continue };
        let slow_input = slow_input.filter(|input| input.received.elapsed() < STALL);
        if heartbeat.received.elapsed() >= STALL {
            // Give the page a tick to resume after system sleep or suspension.
            if !delayed_poll && reported_heartbeat != Some(heartbeat.received) {
                reported_heartbeat = Some(heartbeat.received);
                let capture = Capture {
                    trigger: CaptureTrigger::HeartbeatTimeout,
                    heartbeat,
                    slow_input,
                };
                record_stall(&window, &recording, capture, armed.take(), generation).await;
            }
            continue;
        }
        if slow_input.is_some() && now >= next_input_capture {
            next_input_capture = now + INPUT_CAPTURE_INTERVAL;
            let capture = Capture {
                trigger: CaptureTrigger::InputDelay,
                heartbeat,
                slow_input,
            };
            record_stall(&window, &recording, capture, armed.take(), generation).await;
            continue;
        }
        if armed.is_some_and(|started: Instant| started.elapsed() >= TRACE_WINDOW)
            && heartbeat.received.elapsed() <= POLL * 2
        {
            armed = None;
            discard_trace(&window).await;
        }
        if armed.is_none()
            && arming.is_none()
            && now >= next_arm
            && heartbeat.received.elapsed() <= POLL * 2
        {
            // Starting a trace may wait for a blocked renderer. Keep watching for
            // a hang, and account for the request even if its reply arrives late.
            match request(&window, "Tracing.start", TRACE_PARAMS.into()) {
                Ok(receiver) => arming = Some((generation, receiver)),
                Err(_) => next_arm = now + RETRY,
            }
        }
    }
}

async fn record_stall(
    window: &WebviewWindow,
    recording: &Arc<Recording>,
    capture: Capture,
    armed: Option<Instant>,
    generation: u64,
) {
    let Capture {
        trigger,
        heartbeat,
        slow_input,
    } = capture;
    let tail = if matches!(trigger, CaptureTrigger::InputDelay) {
        INPUT_PROFILE_TAIL
    } else {
        STALL
    };
    let detected_at_ms = timestamp_ms();
    let path = recording.stall_path(detected_at_ms);
    let mut report = StallReport {
        schema_version: 1,
        trigger,
        detected_at_ms,
        renderer_silent_ms: heartbeat.received.elapsed().as_millis() as u64,
        last_renderer_received_at_ms: heartbeat.received_at_ms,
        last_renderer: heartbeat.sample,
        slow_input: slow_input.map(|input| InputEvidence {
            received_at_ms: input.received_at_ms,
            sample: input.sample,
        }),
        native: window.state::<MetricsState>().report().ok(),
        version: window.package_info().version.to_string(),
        frontend_fingerprint: crate::frontend_assets::compiled_fingerprint(),
        trace_window_ms: armed.map(|started| started.elapsed().as_millis() as u64),
        trace_status: if armed.is_some() {
            "collecting"
        } else {
            "traceNotArmed"
        },
        trace_data_loss: None,
        profiles: Vec::new(),
    };
    save(recording, &path, &report).await;
    if armed.is_none() {
        return;
    }

    let result = async {
        let stream = end_trace(window).await?;
        report.trace_data_loss = Some(stream.data_loss_occurred);
        let trace = read_trace(window, &stream.stream).await;
        close_stream(window, &stream.stream).await;
        let trace = trace?;
        let assets = window.app_handle().asset_resolver();
        tauri::async_runtime::spawn_blocking(move || {
            trace_profile::profiles(&trace, tail, |asset| {
                let map = assets.get(format!("{asset}.map"))?;
                sourcemap::SourceMap::from_slice(&map.bytes).ok()
            })
            .map_err(|_| "invalidTrace")
        })
        .await
        .map_err(|_| "profileAnalysisFailed")?
    }
    .await;
    if recording.generation() != generation
        || !window.state::<MetricsState>().enabled().unwrap_or(false)
    {
        return;
    }
    match result {
        Ok(profiles) => {
            report.trace_status = if profiles.is_empty() {
                "noRendererSamples"
            } else if profiles
                .iter()
                .any(trace_profile::RendererProfile::has_app_stacks)
            {
                "captured"
            } else {
                "noAppCodeFrames"
            };
            report.profiles = profiles;
        }
        Err(error) => report.trace_status = error,
    }
    save(recording, &path, &report).await;
}

async fn save(recording: &Arc<Recording>, path: &std::path::Path, report: &StallReport) {
    let Ok(report) = serde_json::to_value(report) else {
        return;
    };
    let recording = recording.clone();
    let path = path.to_owned();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = recording.write_stall(&path, &report) {
            eprintln!("[metrics] could not save renderer stall report: {error}");
        }
    })
    .await;
}

type Reply = oneshot::Receiver<Result<String, &'static str>>;

fn request(
    window: &WebviewWindow,
    method: &'static str,
    parameters: String,
) -> Result<Reply, &'static str> {
    let (reply, receive) = oneshot::channel();
    window
        .with_webview(move |webview| {
            let Ok(view) = (unsafe { webview.controller().CoreWebView2() }) else {
                return;
            };
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |status, json| {
                    let _ = reply.send(status.map(|_| json).map_err(|_| "traceCommandFailed"));
                    Ok(())
                },
            ));
            let _ = unsafe {
                view.CallDevToolsProtocolMethod(
                    &HSTRING::from(method),
                    &HSTRING::from(parameters),
                    &handler,
                )
            };
        })
        .map_err(|_| "traceDispatchFailed")?;
    Ok(receive)
}

async fn call(
    window: &WebviewWindow,
    method: &'static str,
    parameters: String,
) -> Result<String, &'static str> {
    response(request(window, method, parameters)?).await?
}

async fn response<T>(receive: oneshot::Receiver<T>) -> Result<T, &'static str> {
    tokio::time::timeout(CDP_TIMEOUT, receive)
        .await
        .map_err(|_| "traceTimedOut")?
        .map_err(|_| "traceClosed")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TraceStream {
    stream: String,
    #[serde(default)]
    data_loss_occurred: bool,
}

async fn end_trace(window: &WebviewWindow) -> Result<TraceStream, &'static str> {
    let (registered, registration) = oneshot::channel();
    let (complete, result) = oneshot::channel();
    window
        .with_webview(move |webview| {
            let Ok(view) = (unsafe { webview.controller().CoreWebView2() }) else {
                return;
            };
            let Ok(receiver) =
                (unsafe { view.GetDevToolsProtocolEventReceiver(&HSTRING::from(TRACE_EVENT)) })
            else {
                return;
            };
            let mut complete = Some(complete);
            let handler =
                DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                    if let (Some(complete), Some(args)) = (complete.take(), args) {
                        let mut raw = PWSTR::null();
                        unsafe { args.ParameterObjectAsJson(&mut raw)? };
                        let _ = complete.send(CoTaskMemPWSTR::from(raw).to_string());
                    }
                    Ok(())
                }));
            let mut token = 0;
            if unsafe { receiver.add_DevToolsProtocolEventReceived(&handler, &mut token) }.is_ok() {
                if registered.send(token).is_err() {
                    let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
                }
            }
        })
        .map_err(|_| "traceDispatchFailed")?;
    let token = response(registration).await?;
    let stopped = async {
        call(window, "Tracing.end", "{}".into()).await?;
        let json = response(result).await?;
        serde_json::from_str(&json).map_err(|_| "traceStreamUnavailable")
    }
    .await;
    let _ = window.with_webview(move |webview| {
        let Ok(view) = (unsafe { webview.controller().CoreWebView2() }) else {
            return;
        };
        if let Ok(receiver) =
            unsafe { view.GetDevToolsProtocolEventReceiver(&HSTRING::from(TRACE_EVENT)) }
        {
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
    });
    stopped
}

async fn discard_trace(window: &WebviewWindow) {
    if let Ok(stream) = end_trace(window).await {
        close_stream(window, &stream.stream).await;
    }
}

async fn close_stream(window: &WebviewWindow, handle: &str) {
    let _ = call(window, "IO.close", json!({ "handle": handle }).to_string()).await;
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chunk {
    data: String,
    eof: bool,
    #[serde(default)]
    base64_encoded: bool,
}

async fn read_trace(window: &WebviewWindow, handle: &str) -> Result<String, &'static str> {
    let parameters = json!({ "handle": handle, "size": 128 * 1024 }).to_string();
    let mut bytes = Vec::new();
    for _ in 0..96 {
        let output = call(window, "IO.read", parameters.clone()).await?;
        let chunk: Chunk = serde_json::from_str(&output).map_err(|_| "invalidTraceStream")?;
        let next = if chunk.base64_encoded {
            base64::engine::general_purpose::STANDARD
                .decode(chunk.data)
                .map_err(|_| "invalidTraceStream")?
        } else {
            chunk.data.into_bytes()
        };
        if bytes.len() + next.len() > MAX_TRACE_BYTES {
            break;
        }
        bytes.extend_from_slice(&next);
        if chunk.eof {
            return String::from_utf8(bytes).map_err(|_| "invalidTraceStream");
        }
    }
    Err("traceLimitExceeded")
}
