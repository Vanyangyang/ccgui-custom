use super::*;

fn reported() -> (Fixture, String, String, String) {
    let f = basic();
    let (id, run) = spawn(&f, "budget-report");
    let raw = json!({"summary":"已完成 🚀", "acceptance":"测试通过，尚待主会话核验",
        "unresolved":"真实模型未启动", "artifacts":[{"path":"out/result.json","version":"v1"}],
        "evidence":[{"path":"out/sample.png"},{"path":"data:image/png;base64,FORBIDDEN"}]}).to_string();
    observe(&f, &run, "budget-child", "session", json!("budget-child"), 1);
    observe(&f, &run, "budget-child", "delta", json!(raw), 2);
    observe(&f, &run, "budget-child", "done", json!({}), 3);
    f.manager.finish(&run);
    (f, id, run, raw)
}

fn listed(f: &Fixture) -> Value {
    f.manager.list_response_with_options(&f.manager.inner.lock(), &f.parent, true, true).unwrap()
}

#[tokio::test]
async fn return_budget_real_list_wait_repeats_count_and_raw_history_is_unchanged() {
    let (f, id, _, raw) = reported();
    let first = listed(&f);
    let v = &first["branches"][0];
    assert_eq!(v["receipt"]["summary"], "已完成 🚀");
    assert_eq!(v["receipt"]["artifacts"][0]["version"], "v1");
    assert_eq!(v["receipt"]["evidence"].as_array().unwrap().len(), 1);
    assert!(v.get("result").is_none());
    assert!(v["delegation"].get("result").is_none());
    assert!(!first.to_string().contains("FORBIDDEN"));
    let mut previous = v["returnBudget"]["textBytes"].as_u64().unwrap();
    let mut exhausted = false;
    for _ in 0..40 {
        let response = f.manager.wait_for_children(&f.caller, &f.parent, &WaitArgs {
            branch_ids: Some(vec![id.clone()]), timeout_seconds: Some(0), include_task: Some(true),
        }).await.unwrap();
        let v = &response["branches"][0];
        let bytes = v["returnBudget"]["textBytes"].as_u64().unwrap();
        assert!(bytes >= previous && bytes <= return_budget::TEXT_LIMIT as u64);
        previous = bytes;
        exhausted |= v["returnBudgetExhausted"] == true;
    }
    assert!(exhausted);
    let final_usage = &f.manager.snapshot_memory().return_budgets[&id];
    eprintln!("return_budget_observation first_text_bytes={} first_image_references={} after_40_rereads_text_bytes={} after_40_rereads_image_references={} deliveries={} truncated_deliveries={} exhausted={}",
        v["returnBudget"]["textBytes"], v["returnBudget"]["imageReferences"],
        final_usage["textBytes"], final_usage["imageReferences"], final_usage["deliveries"],
        final_usage["truncatedDeliveries"], final_usage["exhausted"]);
    assert_eq!(branch(&f, &id).delegation.unwrap().result, raw);
    assert_eq!(f.manager.snapshot_memory().branches.iter().find(|b| b.id == id).unwrap().result, raw);
}

#[test]
fn return_budget_preserves_readable_non_approval_questions_and_exact_options() {
    let f = basic();
    let (id, run) = spawn(&f, "budget-question");
    observe(&f, &run, "question-child", "session", json!("question-child"), 1);
    let questions = json!([{"header":"方案", "question":"选择哪个方案？", "options":[
        {"label":"方案 A", "description":"保留原文"}, {"label":"方案 B", "description":"使用摘要"}]}]);
    observe(&f, &run, "question-child", "question", json!({"requestId":"q1","input":{"questions":questions}}), 2);
    let response = listed(&f);
    assert_eq!(response["branches"][0]["pendingQuestions"][0]["questions"], questions);
    assert_eq!(response["branches"][0]["pendingQuestions"][0]["isApproval"], false);
    assert!(response["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap() > 0);
    assert_eq!(branch(&f, &id).pending_questions[0].questions, questions);
}

#[test]
fn return_budget_concurrent_queries_are_atomic_and_recovery_does_not_reset() {
    let (f, _, _, _) = reported();
    let handles: Vec<_> = (0..16).map(|_| {
        let manager = f.manager.clone();
        let parent = f.parent.clone();
        std::thread::spawn(move || manager.list_response(&manager.inner.lock(), &parent).unwrap())
    }).collect();
    let mut counts: Vec<u64> = handles.into_iter().map(|h| h.join().unwrap()["branches"][0]
        ["returnBudget"]["deliveries"].as_u64().unwrap()).collect();
    counts.sort();
    assert_eq!(counts, (1..=16).collect::<Vec<_>>());
    let before = listed(&f)["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap();
    let restarted = LeaderManager::with_services(f.manager.db.clone(),
        Arc::new(crate::engine::ProcessRegistry::default()), Arc::new(FakeEmitter::default()),
        Arc::new(|| 1_000_000), Arc::new(|_,_,_| Ok(()))).unwrap();
    let after = restarted.list_response(&restarted.inner.lock(), &f.parent).unwrap();
    assert!(after["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap() >= before);
    assert_eq!(after["branches"][0]["returnBudget"]["deliveries"], 18);
}

#[test]
fn return_budget_handoff_uses_original_task_ledger() {
    let (f, original, _, held) = handoff_fixture();
    let first = listed(&f);
    let before = first["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap();
    let (next, run, _, _) = handoff(&f, &original, &held.request_id, "budget-handoff", "summary").unwrap().unwrap();
    settle(&f, &next.id, &run, "budget-successor");
    let inner = f.manager.inner.lock();
    let response = f.manager.budget_response_locked(&inner, &f.parent,
        json!({"branch":encoded(&inner.branches[&next.id].branch).unwrap()})).unwrap();
    assert_eq!(response["branch"]["returnBudget"]["taskId"], original);
    assert!(response["branch"]["returnBudget"]["textBytes"].as_u64().unwrap() > before);
}

#[test]
fn return_budget_wakeup_claim_charges_exact_utf8_prompt_and_cancels_over_budget() {
    let (f, id, _, raw) = reported();
    let notice = f.manager.parent_wakeups().unwrap().remove(0);
    let prompt = "协作完成 🚀";
    assert_eq!(f.manager.claim_parent_wakeups_with_prompt(&[notice.id.clone()], "wake", Some(prompt)).unwrap(), vec![notice.id]);
    let response = listed(&f);
    let view = &response["branches"][0];
    let mut payload = view.clone();
    payload.as_object_mut().unwrap().remove("returnBudget");
    assert_eq!(view["returnBudget"]["textBytes"].as_u64().unwrap() as usize,
        serde_json::to_vec(&payload).unwrap().len() + prompt.len());
    assert_eq!(branch(&f, &id).result, raw);

    let (g, id, _, raw) = reported();
    let notice = g.manager.parent_wakeups().unwrap().remove(0);
    assert!(g.manager.claim_parent_wakeups_with_prompt(&[notice.id], "too-large", Some(&"x".repeat(return_budget::TEXT_LIMIT + 1))).unwrap().is_empty());
    assert!(g.manager.parent_wakeups().unwrap().is_empty());
    assert_eq!(branch(&g, &id).result, raw);
}

#[test]
fn return_budget_bypass_question_and_image_reference_counts_share_the_same_ledger() {
    let (f, _, _, _) = reported();
    let child = identity("codex", "budget-child", &f.parent.workspace_path);
    let question = f.manager.budget_managed_question(&child, &f.parent, "问题 🚀").unwrap();
    assert_eq!(question, "问题 🚀");
    let mut last = Value::Null;
    for _ in 0..10 {
        last = f.manager.budget_chat_return(&f.parent, &child, json!({"raw":"SECRET"})).unwrap();
        assert!(!last.to_string().contains("SECRET"));
    }
    assert_eq!(last["branch"]["returnBudget"]["imageReferences"], 8);
    assert_eq!(last["branch"]["returnBudget"]["deliveries"], 11);
    assert!(last["branch"]["receipt"]["evidence"].as_array().unwrap().is_empty());
}

#[test]
fn return_budget_legacy_branch_json_needs_no_new_fields_or_history_rewrite() {
    let (f, id, _, raw) = reported();
    let mut old = encoded(&branch(&f, &id)).unwrap();
    for key in ["handoffFrom", "handoffTo", "parentWorkspacePath"] { old.as_object_mut().unwrap().remove(key); }
    let restored: LeaderBranch = serde_json::from_value(old).unwrap();
    assert_eq!(restored.result, raw);
    assert!(restored.handoff_from.is_none());
    let mut inner = f.manager.inner.lock();
    inner.branches.get_mut(&id).unwrap().branch = restored;
    let value = f.manager.list_response(&inner, &f.parent).unwrap();
    assert_eq!(value["branches"][0]["returnBudget"]["deliveries"], 1);
}

#[test]
fn return_budget_exact_questions_preserve_request_text_and_reject_without_spending() {
    let (f, id, _, _) = reported();
    let child = identity("codex", "budget-child", &f.parent.workspace_path);
    let text = "问题一？\n\n问题二 🚀";
    f.manager.budget_managed_question_exact(&child, &f.parent, text).unwrap();
    let before = f.manager.snapshot_memory().return_budgets[&id]["textBytes"].as_u64().unwrap();
    assert_eq!(before as usize, text.len());
    assert!(f.manager.budget_managed_question_exact(&child, &f.parent, &"问".repeat(2000)).is_err());
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"], before);
    f.manager.budget_managed_question_exact(&child, &f.parent, "更短的问题").unwrap();
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"].as_u64().unwrap() as usize,
        text.len() + "更短的问题".len());
}

#[test]
fn return_budget_failure_receipts_do_not_disclose_task_data_to_an_untrusted_caller() {
    let (f, id, _, _) = reported();
    let mut caller = f.caller.clone();
    caller.run_id = "untrusted".into();
    let error = f.manager.budget_dispatch_error(&caller, &f.parent, &json!({"branch_id":id}), "native failure").unwrap_err();
    assert!(error.contains("trusted local run"));
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"], 0);
}

#[test]
fn return_budget_handoff_actual_run_is_charged_once_and_new_run_retries_charge_again() {
    let (f, id, _, raw) = reported();
    let text = "## 合并回执\n\n- Task done 🚀\n- Test passed\n";
    let prepared = f.manager.prepare_handoff_summary(&[id.clone()], text).unwrap();
    assert_eq!(prepared, text.trim());
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"], 0);
    let payload = prepared.split('\n').map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n");
    f.manager.admit_handoff_return("send-1", "draft", &[id.clone()], &prepared, &payload).unwrap();
    f.manager.admit_handoff_return("send-1", "draft", &[id.clone()], &prepared, &payload).unwrap();
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"].as_u64().unwrap() as usize, payload.len());
    assert!(f.manager.admit_handoff_return("send-1", "other-draft", &[id.clone()], &prepared, &payload).is_err());
    f.manager.admit_handoff_return("send-2", "draft", &[id.clone()], &prepared, &payload).unwrap();
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"].as_u64().unwrap() as usize, payload.len() * 2);
    let long = "长段落 🚀\n".repeat(3000);
    let bounded = f.manager.prepare_handoff_summary(&[id.clone()], &long).unwrap();
    assert!(bounded.len() <= 24 * 1024 + 3072);
    assert!(bounded.contains("Collaboration return truncated"));
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"].as_u64().unwrap() as usize, payload.len() * 2);
    assert_eq!(branch(&f, &id).result, raw);
}

#[test]
fn return_budget_handoff_preserves_code_links_filenames_and_full_summary_while_stripping_inline_media() {
    let (f, id, _, _) = reported();
    let rich = concat!(
        "## 交接摘要\n\n",
        "- 修复了 `fn load<T>(x: Result<T, String>) -> Option<Vec<T>>`\n",
        "- 参考 [架构说明](docs/specs/chat-and-streaming.md) 与图标 `assets/logo.svg`、`preview.png`\n",
        "- 行内图应被剥离：![截图](https://example.com/a.png) 以及 data:image/png;base64,iVBORw0KGgo=\n",
        "\n### 原文精确锚点\n- `src-tauri/src/leader/return_budget.rs`\n"
    );
    let prepared = f.manager.prepare_handoff_summary(&[id.clone()], rich).unwrap();
    assert!(prepared.contains("Result<T, String>"));
    assert!(prepared.contains("-> Option<Vec<T>>"));
    assert!(prepared.contains("[架构说明](docs/specs/chat-and-streaming.md)"));
    assert!(prepared.contains("`assets/logo.svg`"));
    assert!(prepared.contains("`preview.png`"));
    assert!(prepared.contains("### 原文精确锚点"));
    assert!(!prepared.contains("![截图]"));
    assert!(!prepared.contains("data:image/png;base64,"));
    assert!(prepared.contains("[omitted media]"));
    assert!(!prepared.contains("Collaboration return truncated"));

    // Full ~20 KiB Chinese handoff summary + anchors survives untouched and admits
    // even when the user appends a nextTask or edits the quoted draft.
    let mut full = "中文关键背景与精确决策记录。".repeat(480);
    full.push_str("\n\n### 原文精确锚点\n- `src/features/chat/session-cleanup.ts`");
    assert!(full.len() > 18_000 && full.len() < 24 * 1024);
    let prepared_full = f.manager.prepare_handoff_summary(&[id.clone()], &full).unwrap();
    assert_eq!(prepared_full, full.trim());
    let quoted_with_next_task = format!(
        "请基于以下交接摘要继续：\n\n{}\n\n接下来请运行回归测试并修复剩余问题。",
        prepared_full.split('\n').map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n")
    );
    f.manager
        .admit_handoff_return("send-full-1", "draft-full", &[id.clone()], &prepared_full, &quoted_with_next_task)
        .unwrap();
    assert_eq!(f.manager.snapshot_memory().return_budgets[&id]["textBytes"], 4096);

    // User-edited draft without inline media is also admitted.
    let edited_quote = format!(
        "> ## 人工补充后的交接摘要\n> 保留关键路径 `src/features/chat/session-cleanup.ts`\n\n请继续处理。"
    );
    f.manager
        .admit_handoff_return("send-edited-1", "draft-edited", &[id.clone()], &prepared_full, &edited_quote)
        .unwrap();
    // Genuine budget exhaustion still rejects with HANDOFF_RETURN_BUDGET_EXHAUSTED.
    for round in 0..7 {
        let _ = f.manager.admit_handoff_return(
            &format!("send-drain-{round}"),
            "draft-full",
            &[id.clone()],
            &prepared_full,
            &quoted_with_next_task,
        );
    }
    let err = f.manager
        .admit_handoff_return("send-over-limit", "draft-full", &[id.clone()], &prepared_full, &quoted_with_next_task)
        .unwrap_err();
    assert!(err.contains("HANDOFF_RETURN_BUDGET_EXHAUSTED"), "unexpected err: {err}");
}

#[test]
fn return_budget_blocks_grandchild_and_sibling_bypass_but_preserves_independent_chats() {
    let (f, id, _, _) = reported();
    let child = identity("codex", "budget-child", &f.parent.workspace_path);
    let mut grandchild = branch(&f, &id);
    grandchild.id = "budget-grandchild".into();
    grandchild.session_id = Some("grandchild-chat".into());
    grandchild.parent_engine = child.engine.clone();
    grandchild.parent_session_id = child.session_id.clone();
    let grandchild_identity = identity("codex", "grandchild-chat", &f.parent.workspace_path);
    let mut inner = f.manager.inner.lock();
    let mut record = inner.branches[&id].clone();
    record.branch = grandchild;
    inner.branches.insert("budget-grandchild".into(), record);
    let mut sibling = inner.branches[&id].clone();
    sibling.branch.id = "budget-sibling".into();
    sibling.branch.session_id = Some("sibling-chat".into());
    inner.branches.insert("budget-sibling".into(), sibling);
    drop(inner);
    assert!(f.manager.budget_chat_return(&f.parent, &grandchild_identity, json!({"raw":"SECRET"})).unwrap_err().contains("DIRECT_OWNER"));
    assert!(f.manager.budget_managed_question(&grandchild_identity, &f.parent, "SECRET").unwrap_err().contains("DIRECT_OWNER"));
    assert!(f.manager.budget_managed_question(&child, &identity("codex", "sibling-chat", &f.parent.workspace_path), "SECRET").unwrap_err().contains("DIRECT_OWNER"));
    let independent = identity("codex", "independent", &f.parent.workspace_path);
    assert_eq!(f.manager.budget_chat_return(&f.parent, &independent, json!({"raw":"independent reply"})).unwrap(), json!({"raw":"independent reply"}));
}

#[test]
fn return_budget_wakeup_batch_allocates_all_bytes_and_repeated_claims_cannot_reset_usage() {
    let (f, first, _, _) = reported();
    let (second, run) = spawn(&f, "budget-second");
    settle(&f, &second, &run, "second-budget-child");
    let ids: Vec<_> = f.manager.parent_wakeups().unwrap().into_iter().map(|n| n.id).collect();
    assert_eq!(ids.len(), 2);
    let prompt = "两项协作完成 🚀\n检查结构化回执。";
    assert_eq!(f.manager.claim_parent_wakeups_with_prompt(&ids, "batch-wake", Some(prompt)).unwrap().len(), 2);
    let snapshot = f.manager.snapshot_memory();
    assert_eq!(snapshot.return_budgets[&first]["textBytes"].as_u64().unwrap()
        + snapshot.return_budgets[&second]["textBytes"].as_u64().unwrap(), prompt.len() as u64);
    assert_eq!(f.manager.claim_parent_wakeups_with_prompt(&ids, "batch-wake", Some(prompt)).unwrap().len(), 2);
    let snapshot = f.manager.snapshot_memory();
    assert_eq!(snapshot.return_budgets[&first]["textBytes"].as_u64().unwrap()
        + snapshot.return_budgets[&second]["textBytes"].as_u64().unwrap(), 2 * prompt.len() as u64);
    assert!(f.manager.claim_parent_wakeups_with_prompt(&[ids[0].clone(), ids[0].clone()], "duplicate", Some(prompt)).is_err());
}

#[test]
fn receipt_marks_declared_artifacts_missing_only_inside_the_assigned_workspace() {
    let root = std::env::temp_dir().join(format!("ccgui-receipt-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(root.join("out")).unwrap();
    std::fs::write(root.join("out").join("present.png"), b"x").unwrap();
    let workspace = root.to_string_lossy().into_owned();
    let inside_missing = root.join("out").join("absent.json").to_string_lossy().into_owned();
    let inside_present = root.join("out").join("present.png").to_string_lossy().into_owned();
    let outside = std::env::temp_dir().join("ccgui-receipt-elsewhere.txt").to_string_lossy().into_owned();
    let report = json!({"summary":"done", "artifacts":[
        {"path":"out/present.png"}, {"path":"out/absent.json"}, {"path":"./out/present.png"},
        {"path":inside_present}, {"path":inside_missing}, {"path":outside},
        {"path":"../escape.txt"}, {"path":"memory://project/42"}, {"path":"https://example.test/a"},
    ]}).to_string();
    let view = |state: &str| json!({"state": state, "workspacePath": workspace, "result": report});

    let settled = return_budget::receipt(&view("completed"));
    let missing: Vec<bool> = settled["artifacts"].as_array().unwrap().iter()
        .map(|artifact| artifact.get("missing") == Some(&json!(true))).collect();
    assert_eq!(missing, [false, true, false, false, true, false, false, false, false]);

    let running = return_budget::receipt(&view("running"));
    assert!(running["artifacts"].as_array().unwrap().iter().all(|artifact| artifact.get("missing").is_none()));
    let unknown_root = json!({"state":"completed", "workspacePath": root.join("gone").to_string_lossy(), "result": report});
    assert!(return_budget::receipt(&unknown_root)["artifacts"].as_array().unwrap().iter()
        .all(|artifact| artifact.get("missing").is_none()));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn receipt_reads_the_closing_report_with_or_without_a_fence() {
    let report = r#"{"summary":"完成","artifacts":[{"path":"out/a.md"}],"acceptance":"ok","unresolved":""}"#;
    let parse = |result: String| return_budget::receipt(&json!({"state":"completed", "result": result}));
    let structured = |result: String| {
        let receipt = parse(result);
        assert_eq!(receipt["sourceFormat"], "structured", "{receipt}");
        assert_eq!(receipt["summary"], "完成");
        assert_eq!(receipt["artifacts"][0]["path"], "out/a.md");
    };
    // Prose followed by an unfenced report: previously degraded to an excerpt.
    structured(format!("已写入报告。\n\n{report}"));
    structured(format!("说明\n```json\n{report}\n```\n"));
    structured(format!("说明\n```\n{report}\n```"));
    // A ```json example earlier in the prose must not replace the closing report.
    structured(format!("配置示例：\n```json\n{{\"port\": 8080}}\n```\n结论如下。\n{report}"));
    structured(report.to_string());
    // Trailing braces that are not a report stay an excerpt.
    let plain = parse("模板变量写作 {name}".into());
    assert_eq!(plain["sourceFormat"], "bounded_excerpt");
    let unrelated = parse("结果对象 {\"port\": 8080}".into());
    assert_eq!(unrelated["sourceFormat"], "bounded_excerpt");
}


#[test]
fn receipt_names_parent_directory_matches_instead_of_passing_them_silently() {
    let repo = std::env::temp_dir().join(format!("ccgui-receipt-repo-{}", uuid::Uuid::new_v4().simple()));
    for dir in [".git", "plan", "game", ".agents"] {
        std::fs::create_dir_all(repo.join(dir)).unwrap();
    }
    for file in ["plan/AGENTS.md", "game/AGENTS.md", ".agents/routing.md", "README.md"] {
        std::fs::write(repo.join(file), b"x").unwrap();
    }
    let workspace = repo.join("plan");
    let absolute = |relative: &str| relative.split('/').fold(repo.clone(), |path, part| path.join(part)).to_string_lossy().into_owned();
    let outside = std::env::temp_dir().join("ccgui-receipt-outside.md").to_string_lossy().into_owned();
    let report = json!({"summary":"done", "artifacts":[
        {"path":"AGENTS.md"}, {"path":absolute("game/AGENTS.md")},
        // Repository-relative reports from a session assigned to plan/.
        {"path":"plan/AGENTS.md"}, {"path":"game/AGENTS.md"}, {"path":"./.agents/routing.md"},
        // plan/README.md does not exist; the root README must not pass silently.
        {"path":"README.md"},
        {"path":"game/absent.md"}, {"path":absolute("game/absent.md")},
        {"path":outside}, {"path":"../game/AGENTS.md"},
    ]}).to_string();
    let receipt = return_budget::receipt(&json!({
        "state":"completed", "workspacePath": workspace.to_string_lossy(), "result": report,
    }));
    let artifacts = receipt["artifacts"].as_array().unwrap();
    let missing: Vec<bool> = artifacts.iter().map(|a| a.get("missing") == Some(&json!(true))).collect();
    assert_eq!(missing, [false, false, false, false, false, false, true, true, false, false]);
    let resolved: Vec<Option<&str>> = artifacts.iter().map(|a| a.get("resolvedPath").and_then(Value::as_str)).collect();
    assert_eq!(resolved[..2], [None, None], "workspace-relative and absolute reports need no annotation");
    assert_eq!(resolved[2], Some(absolute("plan/AGENTS.md").as_str()));
    assert_eq!(resolved[3], Some(absolute("game/AGENTS.md").as_str()));
    assert_eq!(resolved[4], Some(absolute(".agents/routing.md").as_str()));
    assert_eq!(resolved[5], Some(absolute("README.md").as_str()));
    assert!(resolved[6..].iter().all(Option::is_none));
    std::fs::remove_dir_all(&repo).unwrap();
}
