use super::{timestamp_ms, Sample};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_SAMPLE_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SAMPLE_FILES: usize = 4;
const MAX_PENDING_CHECKPOINTS: usize = 4;
#[cfg(windows)]
const MAX_STALL_FILES: usize = 6;
#[cfg(windows)]
const SLOW_INPUT_MS: f64 = 1000.0;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererSample {
    pub at: u64,
    pub hidden: bool,
    context_available: bool,
    context: RendererContext,
    counters: RendererCounters,
    durations: RendererDurations,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slowest_input: Option<InputTiming>,
}

impl RendererSample {
    #[cfg(windows)]
    fn has_slow_input(&self) -> bool {
        [
            self.durations.input_queue_delay.as_ref(),
            self.durations.input_to_next_paint.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|duration| duration.max_ms >= SLOW_INPUT_MS)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InputTiming {
    started_at_ms: u64,
    queue_ms: f64,
    processing_ms: f64,
    presentation_ms: f64,
    total_ms: f64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RendererContext {
    sessions: u64,
    messages: u64,
    streaming: u64,
    active_messages: u64,
    live_text_units: u64,
    live_thinking_units: u64,
    timeline_mounted: u64,
    mounted_process_items: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RendererCounters {
    engine_events: Option<u64>,
    tool_events: Option<u64>,
    text_events: Option<u64>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DurationSummary {
    count: u64,
    total_ms: f64,
    max_ms: f64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RendererDurations {
    engine_batch: Option<DurationSummary>,
    live_render_commit: Option<DurationSummary>,
    event_loop_lag: Option<DurationSummary>,
    long_task: Option<DurationSummary>,
    input_queue_delay: Option<DurationSummary>,
    input_processing: Option<DurationSummary>,
    input_presentation_delay: Option<DurationSummary>,
    input_to_next_paint: Option<DurationSummary>,
    leader_snapshot_wait: Option<DurationSummary>,
    leader_snapshot_publish: Option<DurationSummary>,
}

#[derive(Clone)]
pub(super) struct Heartbeat {
    #[cfg(windows)]
    pub(super) received: Instant,
    pub(super) received_at_ms: u64,
    pub(super) sample: RendererSample,
}

#[derive(Default)]
struct WindowSamples {
    generation: u64,
    latest: Option<Heartbeat>,
    pending: VecDeque<Heartbeat>,
    #[cfg(windows)]
    slow_input: Option<Heartbeat>,
}

#[derive(Default)]
struct SampleFiles {
    segment: u64,
    open: Option<(File, usize)>,
}

pub(super) struct Recording {
    directory: PathBuf,
    run_id: String,
    windows: Mutex<WindowSamples>,
    files: Mutex<SampleFiles>,
}

impl Recording {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            run_id: format!(
                "{:013}-{}-{}",
                timestamp_ms(),
                std::process::id(),
                uuid::Uuid::new_v4().simple(),
            ),
            windows: Mutex::default(),
            files: Mutex::default(),
        }
    }

    pub(super) fn checkpoint(&self, sample: RendererSample) {
        let heartbeat = Heartbeat {
            #[cfg(windows)]
            received: Instant::now(),
            received_at_ms: timestamp_ms(),
            sample,
        };
        let mut windows = self.windows.lock();
        windows.latest = Some(heartbeat.clone());
        #[cfg(windows)]
        if heartbeat.sample.hidden {
            windows.slow_input = None;
        } else if heartbeat.sample.has_slow_input() {
            // Keep a qualifying checkpoint until the native watcher observes it.
            windows.slow_input = Some(heartbeat.clone());
        }
        if windows.pending.len() >= MAX_PENDING_CHECKPOINTS {
            windows.pending.pop_front();
        }
        windows.pending.push_back(heartbeat);
    }

    pub(super) fn clear_checkpoints(&self) {
        let mut windows = self.windows.lock();
        *windows = WindowSamples {
            generation: windows.generation.wrapping_add(1),
            ..Default::default()
        };
    }

    #[cfg(windows)]
    pub(super) fn take_watch_checkpoints(&self) -> (u64, Option<Heartbeat>, Option<Heartbeat>) {
        let mut windows = self.windows.lock();
        (
            windows.generation,
            windows.latest.clone(),
            windows.slow_input.take(),
        )
    }

    #[cfg(windows)]
    pub(super) fn generation(&self) -> u64 {
        self.windows.lock().generation
    }

    pub(super) fn sample(&self, native: &Sample) -> io::Result<()> {
        let renderer = std::mem::take(&mut self.windows.lock().pending);
        let checkpoints: Vec<_> = renderer
            .into_iter()
            .map(|heartbeat| {
                serde_json::json!({
                    "receivedAtMs": heartbeat.received_at_ms,
                    "sample": heartbeat.sample,
                })
            })
            .collect();
        let mut row = serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "runId": self.run_id,
            "native": native,
            "rendererCheckpoints": checkpoints,
        }))?;
        row.push(b'\n');
        let mut files = self.files.lock();
        if files
            .open
            .as_ref()
            .is_none_or(|(_, bytes)| *bytes + row.len() > MAX_SAMPLE_FILE_BYTES)
        {
            fs::create_dir_all(&self.directory)?;
            let path = self.directory.join(format!(
                "samples-{}-{:06}.jsonl",
                self.run_id, files.segment
            ));
            files.segment += 1;
            files.open = Some((
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)?,
                0,
            ));
            prune(
                &self.directory,
                "samples-",
                ".jsonl",
                MAX_SAMPLE_FILES,
                Some(&path),
            );
        }
        let (file, bytes) = files.open.as_mut().expect("sample file opened above");
        if let Err(error) = file.write_all(&row) {
            // A partial final line belongs to this file. The next sample starts a new segment.
            files.open = None;
            return Err(error);
        }
        *bytes += row.len();
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn stall_path(&self, detected_at_ms: u64) -> PathBuf {
        self.directory
            .join(format!("stall-{detected_at_ms:013}-{}.json", self.run_id))
    }

    #[cfg(windows)]
    pub(super) fn write_stall(&self, path: &Path, report: &impl Serialize) -> Result<(), String> {
        fs::create_dir_all(&self.directory).map_err(|error| error.to_string())?;
        let json = serde_json::to_string(report).map_err(|error| error.to_string())?;
        crate::settings::atomic_write(path, &json)?;
        prune(
            &self.directory,
            "stall-",
            ".json",
            MAX_STALL_FILES,
            Some(path),
        );
        prune(&self.directory, "stall-", ".tmp", MAX_STALL_FILES, None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("ccgui-perf-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn checkpoint(at: u64) -> RendererSample {
        serde_json::from_value(json!({
            "at": at, "hidden": false, "contextAvailable": true,
            "context":{"sessions":1,"messages":0,"streaming":1,"activeMessages":0,"liveTextUnits":0,"liveThinkingUnits":0,"timelineMounted":1,"mountedProcessItems":0},
            "counters":{"engineEvents":31},
            "durations":{"eventLoopLag":{"count":1,"totalMs":1200.5,"maxMs":1200.5}}
        })).unwrap()
    }

    #[test]
    fn keeps_completed_samples_across_runs_and_bounds_rotated_files() {
        let directory = TestDirectory::new();
        let path = &directory.0;
        let sample = Sample::unavailable("test");
        {
            let recording = Recording::new(path.clone());
            recording.checkpoint(checkpoint(100));
            recording.checkpoint(checkpoint(200));
            recording.sample(&sample).unwrap();
            recording.sample(&sample).unwrap();
        }
        let old = fs::read_dir(path).unwrap().next().unwrap().unwrap().path();
        let next = Recording::new(path.clone());
        next.checkpoint(checkpoint(300));
        next.clear_checkpoints();
        next.sample(&sample).unwrap();
        let rows: Vec<Value> = fs::read_to_string(&old)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows[0]["rendererCheckpoints"][0]["sample"]["at"], 100);
        assert_eq!(rows[0]["rendererCheckpoints"][1]["sample"]["at"], 200);
        assert!(rows[1]["rendererCheckpoints"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(fs::read_dir(path).unwrap().count(), 2);
        let unrelated = path.join("keep.json");
        fs::write(&unrelated, "{}").unwrap();
        for _ in 0..MAX_SAMPLE_FILES + 1 {
            next.files.lock().open.as_mut().unwrap().1 = MAX_SAMPLE_FILE_BYTES;
            next.sample(&sample).unwrap();
        }
        assert_eq!(fs::read_dir(path).unwrap().count(), MAX_SAMPLE_FILES + 1);
        assert!(unrelated.exists());
    }

    #[cfg(windows)]
    #[test]
    fn slow_input_survives_a_fresh_heartbeat_and_is_consumed_once() {
        let directory = TestDirectory::new();
        let recording = Recording::new(directory.0.clone());
        let duration = |max_ms| DurationSummary {
            count: 1,
            total_ms: max_ms,
            max_ms,
        };
        let mut sample = checkpoint(100);
        sample.durations.input_queue_delay = Some(duration(999.0));
        recording.checkpoint(sample.clone());
        assert!(recording.take_watch_checkpoints().2.is_none());

        sample.durations.input_to_next_paint = Some(duration(1000.0));
        recording.checkpoint(sample.clone());
        recording.checkpoint(checkpoint(200));
        let (_, latest, input) = recording.take_watch_checkpoints();
        assert_eq!(latest.unwrap().sample.at, 200);
        assert_eq!(input.unwrap().sample.at, 100);
        assert!(recording.take_watch_checkpoints().2.is_none());

        sample.durations.input_to_next_paint = None;
        sample.durations.input_queue_delay = Some(duration(15_680.8));
        recording.checkpoint(sample.clone());
        assert!(recording.take_watch_checkpoints().2.is_some());
        recording.checkpoint(sample.clone());
        sample.hidden = true;
        recording.checkpoint(sample);
        assert!(recording.take_watch_checkpoints().2.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn stall_report_survives_another_run_and_accepts_capture_update() {
        let directory = TestDirectory::new();
        let path = {
            let recording = Recording::new(directory.0.clone());
            let path = recording.stall_path(timestamp_ms());
            recording
                .write_stall(&path, &json!({"traceStatus":"collecting"}))
                .unwrap();
            recording
                .write_stall(
                    &path,
                    &json!({"traceStatus":"captured","profiles":[{"samples":12}]}),
                )
                .unwrap();
            path
        };
        Recording::new(directory.0.clone())
            .sample(&Sample::unavailable("test"))
            .unwrap();
        let saved: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved["traceStatus"], "captured");
        assert_eq!(saved["profiles"][0]["samples"], 12);
    }
}

fn prune(directory: &Path, prefix: &str, suffix: &str, retain: usize, current: Option<&Path>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry.file_name().to_str().is_some_and(|name| {
                    name.strip_prefix(prefix)
                        .and_then(|name| name.strip_suffix(suffix))
                        .is_some_and(|id| {
                            id.contains('-')
                                && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                        })
                })
        })
        .collect();
    files.sort_unstable_by_key(|entry| entry.file_name());
    let excess = files.len().saturating_sub(retain);
    for path in files
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| Some(path.as_path()) != current)
        .take(excess)
    {
        let _ = fs::remove_file(path);
    }
}
