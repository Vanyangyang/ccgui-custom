use serde::Serialize;
use serde_json::Value;
use sourcemap::SourceMap;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

const MAX_RENDERERS: usize = 6;
const MAX_STACKS: usize = 12;
const MAX_STACK_DEPTH: usize = 12;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RendererProfile {
    pid: u64,
    tid: u64,
    sample_window_ms: u64,
    samples: u64,
    app_stack_samples: u64,
    stacks: Vec<HotStack>,
}

impl RendererProfile {
    pub(super) fn has_app_stacks(&self) -> bool {
        !self.stacks.is_empty()
    }
}

#[derive(Serialize)]
struct HotStack {
    samples: u64,
    frames: Vec<Frame>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    function: String,
    bundle: Position,
    source: Option<Position>,
}

#[derive(Serialize)]
struct Position {
    file: String,
    line: u32,
    column: u32,
}

struct Profile<'a> {
    tid: u64,
    nodes: HashMap<u64, &'a Value>,
    elapsed_us: u64,
    samples: VecDeque<(u64, u64)>,
}

fn file_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
}

fn bundle_path(frame: &Value) -> Option<String> {
    let url = tauri::Url::parse(frame["url"].as_str()?).ok()?;
    let trusted_origin = match (url.scheme(), url.host_str()) {
        ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost")) => true,
        ("http", Some("localhost")) if cfg!(debug_assertions) && url.port() == Some(1420) => true,
        _ => false,
    };
    if !trusted_origin {
        return None;
    }
    let path = url.path().strip_prefix('/')?;
    let owned = path
        .strip_prefix("assets/")
        .is_some_and(|file| file_component(file) && file.ends_with(".js"))
        || (cfg!(debug_assertions)
            && path.starts_with("src/")
            && path.split('/').all(file_component));
    (owned && path.len() <= 240).then(|| path.to_owned())
}

fn repo_source(source: &str) -> Option<String> {
    let path = source.replace('\\', "/");
    let path = path.trim_start_matches("../");
    ((path.starts_with("src/") || path.starts_with("packages/"))
        && path.len() <= 260
        && path
            .split('/')
            .all(|part| part != "node_modules" && file_component(part)))
    .then(|| path.to_owned())
}

fn symbol(frame: &Value) -> Option<(&str, u32, u32)> {
    Some((
        frame["functionName"].as_str().unwrap_or(""),
        frame["lineNumber"].as_u64()?.try_into().ok()?,
        frame["columnNumber"].as_u64()?.try_into().ok()?,
    ))
}

fn frame_position(frame: &Value, asset: String, map: Option<&SourceMap>) -> Option<Frame> {
    let (function, line, column) = symbol(frame)?;
    let source = map.and_then(|map| {
        let token = map.lookup_token(line, column)?;
        Some(Position {
            file: repo_source(token.get_source()?)?,
            line: token.get_src_line() + 1,
            column: token.get_src_col() + 1,
        })
    });
    let function = if function.len() <= 100
        && function
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _.$<>-:[]()".contains(&b))
    {
        function.to_owned()
    } else {
        String::new()
    };
    Some(Frame {
        function,
        bundle: Position {
            file: asset,
            line: line.checked_add(1)?,
            column: column.checked_add(1)?,
        },
        source,
    })
}

pub(super) fn profiles(
    trace: &str,
    tail: Duration,
    mut load_map: impl FnMut(&str) -> Option<SourceMap>,
) -> Result<Vec<RendererProfile>, serde_json::Error> {
    let analysis_window_us = tail.as_micros().min(u64::MAX as u128) as u64;
    let document: Value = serde_json::from_str(trace)?;
    let Some(events) = document["traceEvents"].as_array() else {
        return Ok(Vec::new());
    };
    let threads: HashSet<_> = events
        .iter()
        .filter_map(|event| {
            (event["name"] == "thread_name" && event["args"]["name"] == "CrRendererMain")
                .then(|| Some((event["pid"].as_u64()?, event["tid"].as_u64()?)))?
        })
        .collect();
    let identity = |event: &Value| -> Option<(u64, String)> {
        Some((event["pid"].as_u64()?, event["id"].as_str()?.to_owned()))
    };
    let mut profiles: HashMap<_, _> = events
        .iter()
        .filter_map(|event| {
            if event["name"] != "Profile" {
                return None;
            }
            let key = identity(event)?;
            let tid = event["tid"].as_u64()?;
            threads.contains(&(key.0, tid)).then(|| {
                (
                    key,
                    Profile {
                        tid,
                        nodes: HashMap::new(),
                        elapsed_us: 0,
                        samples: VecDeque::new(),
                    },
                )
            })
        })
        .collect();
    for event in events
        .iter()
        .filter(|event| event["name"] == "ProfileChunk")
    {
        let Some(profile) = identity(event).and_then(|key| profiles.get_mut(&key)) else {
            continue;
        };
        let data = &event["args"]["data"];
        let cpu = &data["cpuProfile"];
        if let Some(nodes) = cpu["nodes"].as_array() {
            for node in nodes {
                if let Some(id) = node["id"].as_u64() {
                    profile.nodes.insert(id, node);
                }
            }
        }
        if let (Some(samples), Some(deltas)) =
            (cpu["samples"].as_array(), data["timeDeltas"].as_array())
        {
            for (id, delta) in samples.iter().zip(deltas) {
                profile.elapsed_us = profile
                    .elapsed_us
                    .saturating_add(delta.as_u64().unwrap_or(0));
                while profile.samples.front().is_some_and(|(at, _)| {
                    profile.elapsed_us.saturating_sub(*at) > analysis_window_us
                }) {
                    profile.samples.pop_front();
                }
                if let Some(id) = id.as_u64() {
                    profile.samples.push_back((profile.elapsed_us, id));
                }
            }
        }
    }
    let mut profiles: Vec<_> = profiles.into_iter().collect();
    profiles.sort_unstable_by_key(|((pid, _), profile)| {
        (std::cmp::Reverse(profile.samples.len()), *pid, profile.tid)
    });
    let mut maps = HashMap::new();
    let mut output = Vec::new();
    for ((pid, _), profile) in profiles.into_iter().take(MAX_RENDERERS) {
        let samples = profile.samples.len() as u64;
        let sample_window_ms = profile
            .samples
            .front()
            .map_or(0, |(at, _)| (profile.elapsed_us - at) / 1000);
        let mut hits = HashMap::<u64, u64>::new();
        for (_, id) in profile.samples {
            *hits.entry(id).or_default() += 1;
        }
        let mut by_hits: Vec<_> = hits.into_iter().collect();
        by_hits.sort_unstable_by_key(|(id, hits)| (std::cmp::Reverse(*hits), *id));
        let mut app_stack_samples = 0;
        let mut stacks = Vec::new();
        for (mut id, hits) in by_hits {
            let mut frames = Vec::new();
            let mut app_stack = false;
            for _ in 0..64 {
                let Some(node) = profile.nodes.get(&id) else {
                    break;
                };
                let frame = &node["callFrame"];
                if let Some(asset) = bundle_path(frame) {
                    app_stack = true;
                    if stacks.len() >= MAX_STACKS {
                        break;
                    }
                    let map = maps
                        .entry(asset.clone())
                        .or_insert_with(|| load_map(&asset));
                    if let Some(frame) = frame_position(frame, asset, map.as_ref()) {
                        frames.push(frame);
                        if frames.len() >= MAX_STACK_DEPTH {
                            break;
                        }
                    }
                }
                let Some(parent) = node["parent"].as_u64() else {
                    break;
                };
                id = parent;
            }
            if app_stack {
                app_stack_samples += hits;
            }
            if !frames.is_empty() {
                stacks.push(HotStack {
                    samples: hits,
                    frames,
                });
            }
        }
        if samples > 0 {
            output.push(RendererProfile {
                pid,
                tid: profile.tid,
                sample_window_ms,
                samples,
                app_stack_samples,
                stacks,
            });
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_recent_app_stacks_with_source_positions_and_no_external_urls() {
        let trace = json!({"traceEvents": [
            {"name":"thread_name","pid":11,"tid":12,"args":{"name":"CrRendererMain"}},
            {"name":"Profile","pid":11,"tid":12,"id":"0x1"},
            {"name":"ProfileChunk","pid":11,"tid":99,"id":"0x1","args":{"data":{
                "timeDeltas":[5,11000000,500,500,500],
                "cpuProfile":{"nodes":[
                    {"id":1,"callFrame":{"url":"http://tauri.localhost/assets/chat-abc.js","functionName":"renderTimeline","lineNumber":1,"columnNumber":0}},
                    {"id":2,"callFrame":{"url":"https://example.invalid/private.js?secret=1","functionName":"secret","lineNumber":0,"columnNumber":0},"parent":1},
                    {"id":3,"callFrame":{"url":"blob:http://tauri.localhost/private","lineNumber":0,"columnNumber":0}}
                ],"samples":[1,2,2,1,3]}
            }}}
        ]});
        let profiles = profiles(&trace.to_string(), Duration::from_secs(10), |asset| {
            assert_eq!(asset, "assets/chat-abc.js");
            SourceMap::from_slice(br#"{"version":3,"sources":["../src/chat/timeline.tsx"],"names":[],"mappings":";AAMK"}"#).ok()
        }).unwrap();
        let output = serde_json::to_value(profiles).unwrap();
        assert_eq!(output[0]["tid"], 12);
        assert_eq!(output[0]["samples"], 4);
        assert_eq!(output[0]["appStackSamples"], 3);
        assert_eq!(output[0]["stacks"][0]["samples"], 2);
        assert_eq!(
            output[0]["stacks"][0]["frames"][0]["source"],
            json!({"file":"src/chat/timeline.tsx","line":7,"column":6})
        );
        assert!(!output.to_string().contains("secret"));
        assert!(!output.to_string().contains("private"));
    }
}
