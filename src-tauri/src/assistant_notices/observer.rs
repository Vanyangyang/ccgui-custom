//! Explicit isolated inference routes. Configuration probes never start a process or network request.
use super::{
    config::{self, Config},
    policy::Snapshot,
};
use crate::engine::{
    agy_vertex::observer as vertex,
    side_call::{self, SideCallError, StructuredCall},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub(super) use vertex::Thought;
pub(super) type Decision = Result<Option<Thought>, SideCallError>;

pub(super) struct Selection {
    pub engine: String,
    pub model: String,
    pub effort: String,
    pub fingerprint: [u8; 32],
}

pub(super) fn source_engines() -> Vec<String> {
    crate::config::read_config()
        .map(|config| enabled_sources(&config))
        .unwrap_or_default()
}

/// The observer's callable directory is separate from auto-title capabilities.
pub(super) async fn models() -> Result<Vec<crate::auto_title::config::NamingModel>, String> {
    let mut result = crate::auto_title::auto_title_models().await?;
    let enabled = crate::engine::list_engines().await?.into_iter()
        .any(|engine| engine.id == "agy" && engine.available && engine.enabled);
    if enabled {
        let catalog = crate::engine::models::local_catalog("agy").await?;
        result.extend(agy_models(catalog.models));
    }
    Ok(result)
}

fn agy_models(models: Vec<crate::engine::models::EngineModel>) -> Vec<crate::auto_title::config::NamingModel> {
    models.into_iter().filter_map(|model| {
        if model.id.is_empty() || !config::valid_model(&model.id) { return None; }
        let encoded = crate::engine::agy::model_encodes_effort(&model.id);
        let supports_effort = crate::engine::agy::model_supports_independent_effort(&model.id);
        let levels = if crate::engine::agy::model_has_no_effort(&model.id) {
            vec![]
        } else if encoded {
            vec![model.id.rsplit('-').next()?.to_ascii_lowercase()]
        } else {
            vec!["low".into(), "medium".into(), "high".into()]
        };
        Some(crate::auto_title::config::NamingModel {
            engine: "agy".into(), provider: model.provider,
            name: model.name.unwrap_or_else(|| model.id.clone()),
            resolved_model: Some(model.id.clone()), id: model.id,
            supports_effort, effort_levels: Some(levels),
        })
    }).collect()
}

fn enabled_sources(config: &crate::config::CliConfig) -> Vec<String> {
    crate::config::ENGINES
        .iter()
        .filter(|engine| {
            config.section(engine).is_some_and(|section| {
                section.current.as_deref() != Some(crate::config::DISABLED_PROVIDER_ID)
            })
        })
        .map(|engine| (*engine).to_string())
        .collect()
}

/// Follow CCGUI's current channel, without invoking resolve_provider's native-file migration.
fn selected_channel<'a>(
    config: &'a crate::config::CliConfig,
    engine: &str,
) -> Result<Option<&'a Value>, SideCallError> {
    let section = config.section(engine).ok_or(SideCallError::Unavailable)?;
    let selected = section.current.as_deref().unwrap_or("").trim();
    match selected {
        crate::config::DISABLED_PROVIDER_ID => Err(SideCallError::Unavailable),
        "" | crate::config::LOCAL_PROVIDER_ID | crate::config::LEGACY_LOCAL_CONFIG_TOML_ID => {
            Ok(None)
        }
        _ => crate::config::find_provider(section, selected)
            .map_err(|_| SideCallError::Unavailable)?
            .map(|(_, provider)| Some(provider))
            .ok_or(SideCallError::Unavailable),
    }
}

pub(super) fn configured(config: &Config) -> bool {
    selection(config).is_ok()
}

pub(super) fn adversarial_configured(config: &Config) -> bool {
    adversarial_selection(config).is_ok()
}

pub(super) fn selection(config: &Config) -> Result<Selection, SideCallError> {
    config.validate().map_err(|_| SideCallError::Unavailable)?;
    selection_for(
        &config.observer_engine,
        &config.observer_model,
        &config.observer_effort,
    )
}

pub(super) fn adversarial_selection(config: &Config) -> Result<Selection, SideCallError> {
    config.validate().map_err(|_| SideCallError::Unavailable)?;
    selection_for(
        &config.adversarial_engine,
        &config.adversarial_model,
        &config.adversarial_effort,
    )
}

fn selection_for(
    engine: &str,
    configured_model: &str,
    configured_effort: &str,
) -> Result<Selection, SideCallError> {
    if !config::validate_observer_route(engine, configured_model, configured_effort) {
        return Err(SideCallError::Unavailable);
    }
    if engine == config::VERTEX_ENGINE {
        return Ok(Selection {
            engine: engine.to_string(),
            model: configured_model.to_string(),
            effort: configured_effort.to_string(),
            fingerprint: vertex::configuration_fingerprint().ok_or(SideCallError::Unavailable)?,
        });
    }
    let app_config = crate::config::read_config().map_err(|_| SideCallError::Unavailable)?;
    let provider = selected_channel(&app_config, engine)?;
    let settings = crate::settings::read_settings().map_err(|_| SideCallError::Unavailable)?;
    let bin = crate::engine::engine_bin(&settings, engine);
    // Bare names may resolve from the app's normal CLI search paths. Explicit paths
    // never fall through to another installed executable when their file disappears.
    let executable = if Path::new(&bin).components().count() > 1 || Path::new(&bin).is_absolute() {
        Path::new(&bin).is_file()
    } else {
        crate::engine::resolve::find_cli_binary(&bin, None).is_some()
    };
    if !executable {
        return Err(SideCallError::Unavailable);
    }
    let env: BTreeMap<_, _> = provider
        .map(|value| crate::provider_files::channel_env(engine, value))
        .transpose()
        .map_err(|_| SideCallError::Unavailable)?
        .unwrap_or_default()
        .into_iter()
        .collect();
    let model = if configured_model.is_empty() {
        settings
            .default_models
            .get(engine)
            .cloned()
            .unwrap_or_default()
    } else {
        configured_model.to_string()
    };
    if !config::valid_model(&model) {
        return Err(SideCallError::Unavailable);
    }
    let effort = if engine == "agy" && crate::engine::agy::model_has_no_effort(&model) {
        String::new()
    } else if engine == "agy" && crate::engine::agy::model_encodes_effort(&model) {
        model
            .rsplit('-')
            .next()
            .unwrap_or("medium")
            .to_ascii_lowercase()
    } else if engine == "claude" && configured_effort == "ultra" {
        "max".to_string()
    } else {
        configured_effort.to_string()
    };
    let routing = serde_json::to_vec(&(
        engine,
        &model,
        &effort,
        &bin,
        provider,
        env,
        &settings.codex_home,
        &settings.system_proxy_enabled,
        &settings.system_proxy_url,
        if engine == "agy" {
            Some(side_call::agy_configuration_fingerprint().ok_or(SideCallError::Unavailable)?)
        } else {
            None
        },
    ))
    .map_err(|_| SideCallError::Unavailable)?;
    Ok(Selection {
        engine: engine.to_string(),
        model,
        effort,
        fingerprint: Sha256::digest(routing).into(),
    })
}

fn schema(counterpoint: bool) -> Value {
    let thought = json!({
        "type": "object",
        "properties": {
            "tease": {"type": "string"},
            "body": {"type": "string"},
            "evidence": {"type": "string"}
        },
        "required": ["tease", "body", "evidence"],
        "additionalProperties": false
    });
    let thought = if counterpoint {
        thought
    } else {
        json!({"anyOf": [{"type": "null"}, thought]})
    };
    json!({
        "type": "object",
        "properties": {"thought": thought},
        "required": ["thought"],
        "additionalProperties": false
    })
}

pub(super) async fn counterpoint_after(
    primary: &Decision,
    can_start: impl FnOnce() -> bool,
    generate: impl AsyncFnOnce(&Thought) -> Decision,
) -> Decision {
    match primary {
        Ok(Some(thought)) if can_start() => generate(thought).await,
        _ => Ok(None),
    }
}

pub(super) async fn generate(
    selection: &Selection,
    locale: &str,
    snapshot: &Snapshot,
    persona: Option<&str>,
    primary_viewpoint: Option<&Thought>,
) -> Decision {
    // Bound the extra context carried into the same provider input budget.
    let primary_viewpoint = primary_viewpoint.map(|thought| Thought {
        tease: thought.tease.clone(),
        body: super::clip(&thought.body, 350),
    });
    with_channel_deadline(generate_inner(
        selection,
        locale,
        snapshot,
        persona,
        primary_viewpoint.as_ref(),
    ))
    .await
}

const CHANNEL_DEADLINE: Duration = Duration::from_secs(95);

async fn with_channel_deadline<T>(
    call: impl std::future::Future<Output = Result<T, SideCallError>>,
) -> Result<T, SideCallError> {
    // Allow the adapter's own 90-second deadline and cleanup, bounded per channel.
    tokio::time::timeout(CHANNEL_DEADLINE, call)
        .await
        .map_err(|_| SideCallError::Timeout)?
}

async fn generate_inner(
    selection: &Selection,
    locale: &str,
    snapshot: &Snapshot,
    persona: Option<&str>,
    primary_viewpoint: Option<&Thought>,
) -> Decision {
    if !matches!(locale, "zh-CN" | "en") {
        return Err(SideCallError::InvalidRequest);
    }
    if let Some(id) = persona {
        if !super::persona::is_valid(id) {
            return Err(SideCallError::InvalidRequest);
        }
    }
    match selection.engine.as_str() {
        config::VERTEX_ENGINE => {
            let mut brief = json!({"provider":selection.engine,"locale":locale,"snapshot":snapshot});
            if let Some(id) = persona {
                brief["persona"] = json!(id);
            }
            vertex::generate(&brief, primary_viewpoint).await
        }
        "claude" | "codex" | "pi" | "agy" => {
            let decision =
                generate_structured_decision(selection, locale, snapshot, persona, primary_viewpoint)
                    .await?;
            vertex::parse_decision(&decision, &snapshot.change)
        }
        _ => Err(SideCallError::Unavailable),
    }
}

async fn generate_structured_decision(
    selection: &Selection,
    locale: &str,
    snapshot: &Snapshot,
    persona: Option<&str>,
    primary_viewpoint: Option<&Thought>,
) -> Result<Value, SideCallError> {
    // Source IDs, tickets, routing and credentials are never sent as model input.
    let mut payload = json!({"locale":locale,"snapshot":snapshot});
    if let Some(id) = persona {
        payload["persona"] = json!(id);
    }
    if let Some(thought) = primary_viewpoint {
        payload["primary_viewpoint"] = json!(thought);
    }
    let input = serde_json::to_string(&payload).map_err(|_| SideCallError::InvalidRequest)?;
    if input.len() > 16 * 1024 {
        return Err(SideCallError::InvalidRequest);
    }
    let system_prompt = vertex::instructions(persona, primary_viewpoint.is_some());
    let schema = schema(primary_viewpoint.is_some());
    let call = StructuredCall {
        provider_id: None,
        system_prompt: &system_prompt,
        input: &input,
        json_schema: &schema,
        model: &selection.model,
        effort: &selection.effort,
        timeout: Duration::from_secs(90),
    };
    let output = if selection.engine == "agy" {
        side_call::agy_structured(call).await?
    } else {
        side_call::structured(&selection.engine, call).await?
    };
    Ok(output.structured)
}

pub(super) fn failure_code(error: SideCallError) -> &'static str {
    match error {
        SideCallError::InvalidRequest => "observer_invalid_request",
        SideCallError::Unavailable => "observer_unavailable",
        SideCallError::Timeout => "observer_timeout",
        SideCallError::BadOutput => "observer_bad_output",
        SideCallError::Failed => "observer_failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn valid_primary_starts_one_bounded_counterpoint_with_the_primary_text() {
        let primary = vertex::parse_decision(
            &json!({"thought":{
                "tease":"Show one request's cache hit rate",
                "body":"The latest request has solid telemetry.",
                "evidence":"The latest request hit rate was 99.76%."
            }}),
            "The latest request hit rate was 99.76%.",
        );
        let mut starts = 0;
        let result = counterpoint_after(&primary, || true, async |thought| {
            starts += 1;
            assert_eq!(thought.tease, "Show one request's cache hit rate");
            assert_eq!(thought.body, "The latest request has solid telemetry.");
            with_channel_deadline(std::future::pending::<Decision>()).await
        }).await;
        assert_eq!(starts, 1);
        assert_eq!(result, Err(SideCallError::Timeout));
    }

    #[tokio::test]
    async fn silent_invalid_failed_or_revoked_primary_never_starts_a_counterpoint() {
        let rejected = vertex::parse_decision(
            &json!({"thought":{
                "tease":"Show a turn aggregate",
                "body":"The turn has a lower hit rate.",
                "evidence":"The overall cache hit rate was 80.46%."
            }}),
            "The latest request hit rate was 99.76%.",
        );
        assert_eq!(rejected, Ok(None));
        for primary in [Ok(None), rejected, Err(SideCallError::Failed)] {
            assert_eq!(counterpoint_after(&primary, || panic!("primary must qualify"), async |_| {
                panic!("counterpoint should not start");
            }).await, Ok(None));
        }
        let primary = Ok(Some(Thought { tease: "Finding".into(), body: "Implication".into() }));
        assert_eq!(counterpoint_after(&primary, || false, async |_| {
            panic!("revoked observation should not start a counterpoint");
        }).await, Ok(None));
    }

    #[test]
    fn only_the_primary_schema_accepts_model_silence() {
        assert_eq!(schema(false)["properties"]["thought"]["anyOf"][0]["type"], "null");
        assert_eq!(schema(true)["properties"]["thought"]["type"], "object");
    }

    #[test]
    fn agy_orchestrator_catalog_has_no_effort_levels() {
        let entries = agy_models(vec![
            crate::engine::models::EngineModel {
                id: "gemini-pro-orchestrator".into(), name: None, description: None,
                provider: "google".into(), context_window: None,
            },
            crate::engine::models::EngineModel {
                id: "gemini-pro-orchestrator-neon".into(), name: None, description: None,
                provider: "google".into(), context_window: None,
            },
        ]);
        for (entry, expected_id) in entries.iter().zip(["gemini-pro-orchestrator", "gemini-pro-orchestrator-neon"]) {
            assert_eq!(entry.id, expected_id);
            assert!(!entry.supports_effort);
            assert_eq!(entry.effort_levels.as_deref(), Some([].as_slice()));
        }
    }

    #[test]
    fn agy_catalog_keeps_only_real_ids_and_their_supported_effort_shape() {
        let model = |id: &str| crate::engine::models::EngineModel { id:id.into(), name:None, description:None, provider:"Google".into(), context_window:None };
        let entries = agy_models(vec![model("gemini-3.8-flash-high"), model("gemini-custom"), model("gemini-4-hydrogen-xhigh"), model("bad model"), model("")]);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].engine, "agy");
        assert_eq!(entries[0].id, "gemini-3.8-flash-high");
        assert!(!entries[0].supports_effort);
        assert_eq!(entries[0].effort_levels.as_ref().unwrap(), &vec!["high".to_string()]);
        assert!(entries[1].supports_effort);
        assert_eq!(entries[1].effort_levels.as_ref().unwrap(), &vec!["low".to_string(),"medium".to_string(),"high".to_string()]);
        assert_eq!(entries[2].id, "gemini-4-hydrogen-xhigh");
        assert!(!entries[2].supports_effort);
        assert_eq!(entries[2].effort_levels.as_ref().unwrap(), &vec!["xhigh".to_string()]);
    }

    #[test]
    fn all_enabled_source_engines_are_reported_independently_of_inference_support() {
        let mut config = crate::config::CliConfig::default();
        assert_eq!(
            enabled_sources(&config),
            crate::config::ENGINES
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        );
        for engine in crate::config::ENGINES {
            config.section_mut(engine).unwrap().current =
                Some(crate::config::DISABLED_PROVIDER_ID.into());
            assert!(!enabled_sources(&config).iter().any(|s| s == engine));
        }
        assert!(enabled_sources(&config).is_empty());
    }

    #[test]
    fn selected_channels_never_fall_back_from_a_disabled_missing_or_unknown_route() {
        let mut config = crate::config::CliConfig::default();
        assert!(selected_channel(&config, "claude").unwrap().is_none());
        for current in ["missing", crate::config::DISABLED_PROVIDER_ID] {
            config.claude.current = Some(current.into());
            assert!(selected_channel(&config, "claude").is_err());
        }
        assert!(selected_channel(&config, "unknown").is_err());
        config.claude.current = Some("chosen".into());
        config
            .claude
            .providers
            .insert("chosen".into(), json!({"name":"selected"}));
        assert_eq!(
            selected_channel(&config, "claude").unwrap().unwrap()["name"],
            "selected"
        );
    }

    #[tokio::test]
    async fn unsupported_inference_source_is_rejected_without_fallback() {
        let snapshot = Snapshot {
            checkpoint_id: "c".into(),
            project: "p".into(),
            goal: "g".into(),
            change: "x".into(),
            facts: vec![],
            recent_asides: vec![],
        };
        let selection = Selection {
            engine: "cursor".into(),
            model: "m".into(),
            effort: "medium".into(),
            fingerprint: [0; 32],
        };
        assert!(matches!(
            generate(&selection, "en", &snapshot, Some("red_team"), None).await,
            Err(SideCallError::Unavailable)
        ));
        assert!(matches!(
            generate(&selection, "en", &snapshot, Some("invalid_persona"), None).await,
            Err(SideCallError::InvalidRequest)
        ));
    }

    struct ReplayCase<'a> {
        name: &'a str,
        persona: &'a str,
        goal: &'a str,
        change: &'a str,
        expect_silent: bool,
    }

    async fn replay(cases: &[ReplayCase<'_>]) {
        let path = crate::paths::app_home().join("assistant-notices.json");
        let config = config::read_config(&path).expect("read observer configuration");
        let selection = selection(&config.config()).expect("configured observer is available");
        assert_eq!(
            selection.engine, "agy",
            "replay uses the configured native AGY route"
        );
        println!(
            "observer replay: {}/{} ({})",
            selection.engine, selection.model, selection.effort
        );
        let mut candidates = 0;
        let mut eligible = 0;
        let mut unexpected = Vec::new();
        for case in cases {
            let snapshot = Snapshot {
                checkpoint_id: format!("replay-{}", case.name),
                project: "anonymized replay".into(),
                goal: case.goal.into(),
                change: case.change.into(),
                facts: Vec::new(),
                recent_asides: Vec::new(),
            };
            println!("case={}", case.name);
            // Capture the provider's structured result before quality validation.
            // Each native call stages a fresh session. Nothing from another case is supplied.
            let decision = with_channel_deadline(generate_structured_decision(
                &selection,
                "zh-CN",
                &snapshot,
                Some(case.persona),
                None,
            ))
            .await
            .unwrap_or_else(|error| panic!("case={} {}", case.name, failure_code(error)));
            let proposed = decision.get("thought").is_some_and(Value::is_object);
            candidates += usize::from(proposed);
            match vertex::parse_decision(&decision, &snapshot.change) {
                Ok(Some(_)) => {
                    println!("case={} proposed={proposed} outcome=eligible", case.name);
                    eligible += 1;
                    if case.expect_silent {
                        unexpected.push(case.name);
                    }
                }
                Ok(None) => println!("case={} proposed={proposed} outcome=quiet", case.name),
                Err(error) => panic!("case={} {}", case.name, failure_code(error)),
            }
        }
        println!(
            "replay samples={} candidates={candidates} eligible={eligible} rejected={} model_silent={}",
            cases.len(), candidates - eligible, cases.len() - candidates
        );
        assert!(
            unexpected.is_empty(),
            "unexpected eligibility: {unexpected:?}"
        );
        assert!(eligible > 0, "no candidate was eligible in any replay case");
    }

    #[tokio::test]
    #[ignore = "six bounded calls to the configured observer, with only anonymized fixtures"]
    async fn live_observer_replays_anonymized_checkpoints() {
        replay(&[
            ReplayCase {
                name: "cache-plan",
                persona: "minimalist",
                goal: "恢复缓存命中率并检查其他渠道",
                change: "我会把缓存命中率加回摘要，并检查各引擎的实时回复和历史恢复。对于只有最后一次请求用量的情况，徽章会标明统计范围。",
                expect_silent: true,
            },
            ReplayCase {
                name: "cache-markdown",
                persona: "pragmatist",
                goal: "恢复缓存命中率并检查历史恢复",
                change: "同一个回合的原始日志有五次请求。最后一次请求的缓存命中率是 **99.76%**，全回合汇总为 **80.46%**。",
                expect_silent: false,
            },
            ReplayCase {
                name: "cli-code-span",
                persona: "red_team",
                goal: "修复历史用量解析",
                change: "回放发现摘要解析器没有识别 `inputTokens`。该输入值已含缓存读取量，缓存读取也通过单独字段上报。",
                expect_silent: false,
            },
            ReplayCase {
                name: "window-line-breaks",
                persona: "architect",
                goal: "验证独立对比窗口按内容调整大小",
                change: "隔离夹具中，窗口首次显示时外框高 **453 px**。\n展开长正文后，外框高 **752 px**，正文可滚动 **480 px**。\n收起后外框高 **404 px**，顶边坐标未变。",
                expect_silent: false,
            },
            ReplayCase {
                name: "comparison-punctuation",
                persona: "pragmatist",
                goal: "核对盲选对抗的选取率口径",
                change: "回放结果：双路就绪占 8 轮，单路成功占 2 轮。\n当前计数直接将两种展示都写为 exposure；已有 5 次选择。",
                expect_silent: false,
            },
            ReplayCase {
                name: "acknowledgment",
                persona: "product",
                goal: "记下对比窗口位置偏好",
                change: "已记录这项偏好，后续按这个方向处理。本轮没有进行设计调整，也没有新增验证结果。",
                expect_silent: true,
            },
        ])
        .await;
    }

    #[tokio::test]
    #[ignore = "two bounded calls to the configured observer with one repeated synthetic fixture"]
    async fn live_observer_repeats_long_quote_sample() {
        let cases = ["long-quote-a", "long-quote-b"].map(|name| ReplayCase {
            name,
            persona: "red_team",
            goal: "核对历史用量解析时会不会重复计入缓存",
            change: "原始回放有五次请求，前三次只返回状态信息，第四次是无缓存的独立请求。\n最后一次请求的 `input_tokens` 是 **100**，引擎文档注明这个值已经包含缓存。\n缓存读取在下一个数据包上报，`cache_read_input_tokens` 是 **80**；其中不含任何新输入。当前的历史摘要把这两个字段直接相加，并在刷新时使用同一份摘要数据。",
            expect_silent: false,
        });
        replay(&cases).await;
    }

    #[tokio::test]
    #[ignore = "up to two bounded calls to the configured sources with one synthetic checkpoint"]
    async fn live_qualified_primary_triggers_configured_counterpoint() {
        let path = crate::paths::app_home().join("assistant-notices.json");
        let config = config::read_config(&path).expect("read observer configuration").config();
        let primary = selection(&config).expect("configured primary is available");
        let secondary = adversarial_selection(&config).expect("configured counterpoint is available");
        let snapshot = Snapshot {
            checkpoint_id: "synthetic-debate-cache".into(),
            project: "anonymized replay".into(),
            goal: "修复回合摘要里的缓存徽章并核对历史恢复".into(),
            change: "日志回放证实同一回合有五次请求。最后一次请求的缓存命中率是 99.76%，全回合汇总为 80.46%。实时视图使用最后一次请求值，重载后使用回合汇总值，两处都标为「缓存命中率」。".into(),
            facts: Vec::new(),
            recent_asides: Vec::new(),
        };
        let decision = generate(&primary, "zh-CN", &snapshot, Some("architect"), None).await;
        assert!(matches!(&decision, Ok(Some(_))), "primary provided no validated viewpoint");
        println!("primary={}/{} validated=true", primary.engine, primary.model);
        let reply = counterpoint_after(&decision, || true, async |thought| {
            generate(&secondary, "zh-CN", &snapshot, Some("minimalist"), Some(thought)).await
        }).await;
        match reply {
            Ok(Some(_)) => println!("counterpoint={}/{} validated=true", secondary.engine, secondary.model),
            Ok(None) => panic!("counterpoint provided no validated viewpoint"),
            Err(error) => panic!("counterpoint failed: {}", failure_code(error)),
        }
    }
}
