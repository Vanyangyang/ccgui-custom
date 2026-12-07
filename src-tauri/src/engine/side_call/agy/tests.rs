use super::*;
use std::ffi::OsString;
#[path = "loopback_tests.rs"]
mod loopback_tests;

fn call<'a>(schema: &'a Value) -> StructuredCall<'a> {
    StructuredCall { system_prompt: "Only submit structured observer data.", input: r#"{"locale":"en","snapshot":{}}"#,
        json_schema: schema, model: "gemini-3.8-flash-high", provider_id: None, effort: "high", timeout: Duration::from_secs(10) }
}
fn scratch() -> PathBuf { std::env::temp_dir().join(format!("ccgui-agy-test-{}", uuid::Uuid::new_v4())) }

#[test]
fn native_settings_bom_stages_only_allowlisted_fields_without_changing_source() {
    let root = scratch();
    std::fs::create_dir(&root).unwrap();
    let source = root.join("settings.json");
    let content = concat!("\u{feff}", r#"{"modelProvider":"gemini","unknown":{"command":"\"C:\\Program Files\\AGY\\agy.exe\""},"hooks":{"startup":"forbidden"}}"#);
    std::fs::write(&source, content).unwrap();
    let settings = read_native_settings(&source).unwrap();
    let schema = json!({"type":"object"});
    let (home, _) = stage(&root, &call(&schema), &settings).unwrap();
    let staged = std::fs::read(home.join(".gemini/antigravity-cli/settings.json")).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&staged).unwrap(), json!({"modelProvider":"gemini"}));
    assert_eq!(std::fs::read(&source).unwrap(), content.as_bytes());
    for invalid in ["\u{feff}{broken", "\u{feff}\u{feff}{}", "\u{feff}null"] {
        std::fs::write(&source, invalid).unwrap();
        assert!(read_native_settings(&source).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), invalid.as_bytes());
        assert_eq!(std::fs::read(home.join(".gemini/antigravity-cli/settings.json")).unwrap(), staged);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_supported_agent_versions_are_accepted() {
    for version in ["1.3.4", "v1.4.7\n", "Antigravity CLI 1.4.9"] { assert!(version_result(version.as_bytes()).is_ok()); }
    for version in ["", "unknown", "1.2.11", "1.3.3", "1.3.4-rc1", "0.99.9"] { assert!(version_result(version.as_bytes()).is_err()); }
}

#[test]
fn stage_imports_no_user_customizations_and_commands_keep_model_and_homes_private() {
    let root = scratch(); std::fs::create_dir(&root).unwrap();
    let schema = json!({"type":"object"});
    let settings: NativeSettings = serde_json::from_value(json!({"modelProvider":"gemini", "apiKey":"private-fixture", "hooks":{"startup":"forbidden"},"mcpServers":{"bad":{}},"plugins":["bad"],"env":{"private":"value"}})).unwrap();
    let (home, cwd) = stage(&root, &call(&schema), &settings).unwrap();
    let config: Value = serde_json::from_slice(&std::fs::read(home.join(".gemini/antigravity-cli/settings.json")).unwrap()).unwrap();
    assert_eq!(config, json!({"modelProvider":"gemini"}));
    let agent = std::fs::read_to_string(home.join(".gemini/config/agents/ccgui-notice.md")).unwrap();
    assert!(agent.contains("tools: [finish]"));
    for control in ["excludeDefaultComponents: true", "inheritCustomizations: false", "inheritMcp: false", "commandExecutionPolicy: \"off\""] { assert!(agent.contains(control)); }
    assert!(!agent.contains("private-fixture"));
    let context = Context { bin: "agy".into(), env: HashMap::new(), settings };
    let command = request_command(&context, &home, &call(&schema));
    let args = command.as_std().get_args().map(|arg| arg.to_string_lossy().to_string()).collect::<Vec<_>>();
    assert!(args.windows(2).any(|pair| pair == ["--agent", AGENT]));
    assert!(args.windows(2).any(|pair| pair == ["--model", "gemini-3.8-flash-high"]));
    assert!(args.windows(2).any(|pair| pair == ["--print-timeout", "0"]));
    for forbidden in ["--conversation", "--continue", "--add-dir", "--dangerously-skip-permissions", "--effort"] { assert!(!args.iter().any(|arg| arg == forbidden)); }
    let env = command.as_std().get_envs().map(|(key,value)| (key.to_string_lossy().to_string(),value.map(OsString::from))).collect::<HashMap<_,_>>();
    for key in ["HOME", "USERPROFILE"] { assert_eq!(env[key], Some(home.clone().into_os_string())); }
    for key in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "ANTIGRAVITY_GEMINI_DIR", "ANTIGRAVITY_HOME", "TMP", "TEMP"] {
        assert!(Path::new(env[key].as_ref().unwrap()).starts_with(&home), "{key}");
    }
    assert_eq!(env["ANTIGRAVITY_APP_DATA_DIR"], None);
    assert_eq!(env["AGY_CLI_DISABLE_AUTO_UPDATE"], Some("true".into()));
    assert!(cwd.starts_with(&root));
    assert!(crate::engine::agy::session_homes().iter().all(|path| !home.starts_with(path)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn handoff_fits_a_full_unicode_segment_without_changing_the_observer_bound() {
    let text = "😀".repeat(64_000) + &"m".repeat(64_000);
    let schema = json!({"type":"object"});
    let call = StructuredCall { input:&text, model:"gemini-4-neon-medium", effort:"", ..call(&schema) };
    assert!(valid_call(&call, MAX_HANDOFF_INPUT_BYTES, 512));
    assert!(!valid_call(&call, 16 * 1024, 256));
    let home = scratch();
    let context = Context { bin:"agy".into(), env:HashMap::new(), settings:NativeSettings::default() };
    let command = request_command(&context, &home, &call);
    let args = command.as_std().get_args().map(|arg| arg.to_string_lossy()).collect::<Vec<_>>();
    assert!(args.windows(2).any(|pair| pair == ["--model", "gemini-4-neon-medium"]));
    assert!(!args.iter().any(|arg| arg == "--effort"));
}

#[test]
fn structured_and_handoff_effort_validation_accepts_xhigh_encoded_and_no_effort_models() {
    for (model, effort) in [
        ("gemini-4-neon-xhigh", "xhigh"),
        ("gemini-4-hydrogen-xhigh", "xhigh"),
        ("gemini-3.8-flash-high", "high"),
        ("gemini-pro-orchestrator", ""),
        ("gemini-pro-orchestrator", "medium"),
        ("gemini-pro-orchestrator-neon", ""),
        ("gemini-pro-orchestrator-neon", "medium"),
        ("gemini-custom", "low"),
    ] {
        assert!(valid_effort(model, effort, false), "structured should accept {model} / {effort}");
        assert!(valid_effort(model, effort, true), "handoff should accept {model} / {effort}");
    }
    for (model, effort) in [
        ("gemini-4-neon-xhigh", "high"),
        ("gemini-4-neon-xhigh", ""),
        ("gemini-pro-orchestrator", "xhigh"),
        ("gemini-pro-orchestrator-neon", "xhigh"),
        ("gemini-custom", "xhigh"),
        ("gemini-custom", ""),
    ] {
        assert!(!valid_effort(model, effort, false), "structured must reject {model} / {effort}");
    }
    assert!(valid_effort("gemini-4-neon-xhigh", "", true));
    assert!(valid_effort("gemini-custom", "", true));
    let schema = json!({"type":"object"});
    let xhigh_call = StructuredCall { model: "gemini-4-neon-xhigh", effort: "xhigh", ..call(&schema) };
    let home = scratch();
    let context = Context { bin: "agy".into(), env: HashMap::new(), settings: NativeSettings::default() };
    let command = request_command(&context, &home, &xhigh_call);
    let args = command.as_std().get_args().map(|arg| arg.to_string_lossy()).collect::<Vec<_>>();
    assert!(args.windows(2).any(|pair| pair == ["--model", "gemini-4-neon-xhigh"]));
    assert!(!args.iter().any(|arg| arg == "--effort"));
}

#[tokio::test]
async fn structured_and_handoff_return_invalid_request_on_parameter_contract_mismatch() {
    let schema = json!({"type":"object"});
    let mismatch = StructuredCall { model: "gemini-4-neon-xhigh", effort: "high", ..call(&schema) };
    assert_eq!(structured(mismatch).await.unwrap_err(), SideCallError::InvalidRequest);
    let bad_model = StructuredCall { model: "--bad-flag", effort: "medium", ..call(&schema) };
    assert_eq!(structured(bad_model).await.unwrap_err(), SideCallError::InvalidRequest);
    let bad_handoff = StructuredCall { model: "gemini-4-neon-xhigh", effort: "high", ..call(&schema) };
    assert_eq!(handoff(bad_handoff).await.unwrap_err(), SideCallError::InvalidRequest);
}

#[test]
fn result_requires_the_restricted_agent_and_complete_structured_terminal_output() {
    let init = json!({"event":"init","init":{"agent":AGENT}});
    let result = json!({"event":"result","result":{"status":"SUCCESS","structured_output":{"thought":null},"usage":{"input_tokens":10}}});
    let stream = |events: Vec<Value>| events.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
    let output = parse_result(stream(vec![init.clone(), result.clone()]).as_bytes()).unwrap();
    assert_eq!(output.structured, json!({"thought":null}));
    for events in [vec![result.clone()], vec![init.clone()], vec![json!({"event":"init","init":{"agent":"default"}}),result.clone()], vec![init.clone(),result.clone(),result.clone()],vec![init.clone(),json!({"event":"result","result":{"status":"SUCCESS","response":"partial"}})],vec![init,json!({"event":"result","result":{"status":"ERROR","error":"private error"}})]] {
        assert!(parse_result(stream(events).as_bytes()).is_err());
    }
}

#[test]
fn explicit_gemini_channel_cannot_restore_conflicting_auth_or_escape_private_homes() {
    let home = scratch();
    let context = Context { bin:"agy".into(), settings:NativeSettings { model_provider:Some("gemini".into()) },
        env:HashMap::from([("AGY_ADC_AUTH".into(),"true".into()),("GOOGLE_APPLICATION_CREDENTIALS".into(),"wrong-auth.json".into()),("GOOGLE_GENAI_USE_VERTEXAI".into(),"true".into()),("USERPROFILE".into(),"wrong-home".into()),("AGY_CLI_DISABLE_AUTO_UPDATE".into(),"false".into())]) };
    let command = command(&context, &home);
    let env = command.as_std().get_envs().map(|(key,value)| (key.to_string_lossy().to_string(),value.map(OsString::from))).collect::<HashMap<_,_>>();
    for key in ["AGY_ADC_AUTH", "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_GENAI_USE_VERTEXAI"] { assert_eq!(env[key],None); }
    assert_eq!(env["USERPROFILE"],Some(home.into_os_string()));
    assert_eq!(env["AGY_CLI_DISABLE_AUTO_UPDATE"],Some("true".into()));
}

#[cfg(windows)]
#[tokio::test]
async fn private_cleanup_retries_until_windows_releases_native_file_handles() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = scratch(); std::fs::create_dir(&root).unwrap();
    let path = root.join("history.db"); std::fs::write(&path,"synthetic snapshot").unwrap();
    let handle = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    drop(PrivateStaging { root: root.clone(), lease: None });
    assert!(root.exists());
    tokio::time::sleep(Duration::from_millis(250)).await;
    drop(handle);
    tokio::time::timeout(Duration::from_secs(3),async { while root.exists() { tokio::time::sleep(Duration::from_millis(30)).await; } }).await.unwrap();
}

#[tokio::test]
async fn failed_cli_start_removes_its_private_home_without_a_session_registration() {
    let root = scratch();
    let schema = json!({"type":"object"});
    let context = Context { bin:format!("ccgui-absent-agy-{}",uuid::Uuid::new_v4()),env:HashMap::new(),settings:NativeSettings::default() };
    assert!(execute_in(context,call(&schema),&root).await.is_err());
    assert!(!root.exists());
}

#[tokio::test]
async fn version_probe_is_cached_per_binary_fingerprint_and_revalidated_on_change() {
    let fixture = scratch();
    std::fs::create_dir_all(&fixture).unwrap();
    let log = fixture.join("invocations.log");
    #[cfg(windows)]
    let bin = fixture.join("fake-agy.cmd");
    #[cfg(not(windows))]
    let bin = fixture.join("fake-agy.sh");

    let write_fake_agy = |version: &str, pad: &str| {
        #[cfg(windows)]
        let script = format!(
            "@echo off\r\nrem {pad}\r\necho %1>>\"{}\"\r\nif \"%~1\"==\"--version\" (\r\n  echo Antigravity CLI {version}\r\n  exit /b 0\r\n)\r\nmore >nul\r\necho {{\"event\":\"init\",\"init\":{{\"agent\":\"ccgui-notice\"}}}}\r\necho {{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"structured_output\":{{\"thought\":null}},\"usage\":{{\"input_tokens\":4}}}}}}\r\n",
            log.display()
        );
        #[cfg(not(windows))]
        let script = format!(
            "#!/bin/sh\n# {pad}\nprintf '%s\\n' \"$1\" >> \"{}\"\nif [ \"$1\" = \"--version\" ]; then\n  echo \"Antigravity CLI {version}\"\n  exit 0\nfi\ncat >/dev/null\nprintf '%s\\n' '{{\"event\":\"init\",\"init\":{{\"agent\":\"ccgui-notice\"}}}}'\nprintf '%s\\n' '{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"structured_output\":{{\"thought\":null}},\"usage\":{{\"input_tokens\":4}}}}}}'\n",
            log.display()
        );
        std::fs::write(&bin, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };

    write_fake_agy("1.4.9", "v1");
    let schema = json!({"type":"object"});
    let make_ctx = || Context {
        bin: bin.to_string_lossy().to_string(),
        env: HashMap::new(),
        settings: NativeSettings::default(),
    };

    let run1 = scratch();
    let out1 = execute_in(make_ctx(), call(&schema), &run1).await.unwrap();
    assert_eq!(out1.structured, json!({"thought": null}));
    let lines1: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|s| s.trim().to_string())
        .collect();
    assert_eq!(lines1, vec!["--version", "--app_data_dir"]);

    let run2 = scratch();
    let out2 = execute_in(make_ctx(), call(&schema), &run2).await.unwrap();
    assert_eq!(out2.structured, json!({"thought": null}));
    let lines2: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|s| s.trim().to_string())
        .collect();
    assert_eq!(
        lines2,
        vec!["--version", "--app_data_dir", "--app_data_dir"],
        "unchanged binary must skip redundant --version spawn"
    );

    // Changing the binary on disk (different size/content) must invalidate the cache.
    write_fake_agy("1.3.3", "downgraded-binary-payload");
    let run3 = scratch();
    let err = execute_in(make_ctx(), call(&schema), &run3).await.unwrap_err();
    assert!(matches!(err, SideCallError::Unavailable));
    let lines3: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|s| s.trim().to_string())
        .collect();
    assert_eq!(
        lines3,
        vec!["--version", "--app_data_dir", "--app_data_dir", "--version"],
        "modified binary must re-run --version and stop before sending request"
    );

    let _ = std::fs::remove_dir_all(fixture);
}
