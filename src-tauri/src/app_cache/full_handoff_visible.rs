//! Text projection for handoff only. Never mutate history or infer image contents.

use crate::history::Message;
use serde_json::Value;
use std::{borrow::Cow, sync::LazyLock};

const IMAGE_OMITTED: &str = "[image payload omitted from handoff]";
const WORKFLOW_RECOVERY_OMITTED: &str = "[session-local workflow recovery omitted]";
const MAX_WORKFLOW_SCRIPT_INLINE_CHARS: usize = 512;

fn visible_text(text: &str) -> Cow<'_, str> {
    // Handle data URLs embedded in prose, Markdown and string-valued tool output.
    // Do not guess whether arbitrary long strings are base64: they may be text.
    static IMAGE_DATA_URL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(
        r"(?i)data:image/[a-z0-9.+-]+(?:;[a-z0-9._+-]+=[a-z0-9._+-]+)*;base64,[a-z0-9+/_=-]+"
    ).expect("valid image data URL pattern"));
    IMAGE_DATA_URL.replace_all(text, IMAGE_OMITTED)
}

fn strip_workflow_recovery(text: &str) -> Cow<'_, str> {
    static RECOVERY_TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?is)<recovery\b[^>]*>.*?</recovery>")
            .expect("valid recovery tag pattern")
    });
    RECOVERY_TAG.replace_all(text, WORKFLOW_RECOVERY_OMITTED)
}

fn is_workflow_tool_name(name: &str) -> bool {
    matches!(name.trim(), "Workflow" | "RunWorkflow")
}

fn extract_workflow_name_from_script(script: &str) -> Option<String> {
    static NAME_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?m)\b(?:workflowName|name)\s*[:=]\s*["'`]([^"'`\r\n]{1,120})["'`]"#)
            .expect("valid workflow name pattern")
    });
    NAME_RE
        .captures(script)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn project_workflow_args(value: &Value) -> Value {
    let projected = visible_value(value, false);
    let Value::Object(mut fields) = projected else {
        return projected;
    };
    if let Some(script) = fields.get("script").and_then(Value::as_str).map(str::to_owned) {
        if script.chars().count() > MAX_WORKFLOW_SCRIPT_INLINE_CHARS {
            let char_count = script.chars().count();
            if !fields.contains_key("workflowName") && !fields.contains_key("name") {
                if let Some(inferred) = extract_workflow_name_from_script(&script) {
                    fields.insert("workflowName".into(), Value::String(inferred));
                }
            }
            fields.insert(
                "script".into(),
                Value::String(format!("[workflow script omitted; {char_count} chars]")),
            );
        }
    }
    Value::Object(fields)
}

pub(super) fn sanitize_visible_value(value: &Value) -> Value {
    visible_value(value, false)
}

fn image_object(fields: &serde_json::Map<String, Value>) -> bool {
    fields.get("type").and_then(Value::as_str).is_some_and(|kind| {
        matches!(kind, "image" | "input_image" | "inputImage" | "image_url" | "image_generation_call" | "imageGeneration")
            || kind.starts_with("image/")
    }) || ["mimeType", "mime_type", "media_type"].iter().any(|key| {
        fields.get(*key).and_then(Value::as_str).is_some_and(|mime| mime.starts_with("image/"))
    })
}

fn visible_value(value: &Value, image: bool) -> Value {
    match value {
        Value::String(text) => Value::String(visible_text(text).into_owned()),
        Value::Array(values) => Value::Array(values.iter().map(|value| visible_value(value, image)).collect()),
        Value::Object(fields) => {
            let image = image || image_object(fields);
            let native_image = matches!(fields.get("type").and_then(Value::as_str), Some("image_generation_call" | "imageGeneration"));
            Value::Object(fields.iter().map(|(key, value)| {
                let payload = value.is_string() && ((image && matches!(key.as_str(),
                    "data" | "base64" | "b64_json" | "image_base64" | "imageBase64" | "bytesBase64Encoded"))
                    || (native_image && key == "result"));
                let projected = if payload { Value::String(IMAGE_OMITTED.into()) }
                    else { visible_value(value, image && matches!(key.as_str(), "source" | "image")) };
                (key.clone(), projected)
            }).collect())
        }
        _ => value.clone(),
    }
}

pub(super) fn visible_row(message: &Message) -> Option<String> {
    if !matches!(message.role.as_str(), "user" | "assistant" | "tool" | "auto_review") { return None; }
    let text = visible_text(&message.text);
    // Claude ultracode delivers asynchronous workflow completions as user-role
    // `<task-notification>` messages containing session-local `<recovery>` tags
    // (`resumeFromRunId`) that are invalid in the next session. Strip recovery
    // handles and re-label as workflow_result so models do not treat them as
    // user instructions.
    if message.role == "user" && text.contains("<task-notification>") {
        let cleaned = strip_workflow_recovery(&text);
        let mut obj = serde_json::json!({
            "seq": message.seq,
            "role": "workflow_result",
            "kind": "task_notification",
            "text": cleaned,
            "images": message.images.iter().map(|image| visible_text(image)).collect::<Vec<_>>(),
        });
        if let Some(todos) = &message.todos {
            obj["todos"] = serde_json::json!(todos);
        }
        return Some(obj.to_string());
    }
    let projected_args = message.args.as_ref().map(|value| {
        if message.role == "tool" && is_workflow_tool_name(&text) {
            project_workflow_args(value)
        } else {
            visible_value(value, false)
        }
    });
    // Retain captions, paths, MIME types and surrounding tool details. Only
    // recognized image encodings (and verbose Workflow JS scripts) are omitted,
    // before byte accounting/chunking.
    let mut row = serde_json::json!({
        "seq": message.seq, "role": message.role, "text": text,
        "toolName": if message.role == "tool" { Some(&text) } else { None },
        "path": message.path,
        "args": projected_args,
        "result": message.result.as_ref().map(|value| visible_value(value, false)),
        "images": message.images.iter().map(|image| visible_text(image)).collect::<Vec<_>>(),
    });
    if let Some(todos) = &message.todos {
        row["todos"] = serde_json::json!(todos);
    }
    Some(row.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_image_formats_keep_metadata_and_adjacent_text() {
        let original = json!({
            "arbitraryWrapper": {"details": [
                {"type": "text", "text": "E_VALIDATION_PENDING 中文😀"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "CLAUDE_BINARY"}, "caption": "background candidate"},
                {"type": "image", "mimeType": "image/jpeg", "data": "MCP_BINARY", "path": "G:\\images\\candidate.jpg"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
                {"type": "inputImage", "imageUrl": "data:image/webp;base64,BBBB"},
                {"file": {"type": "image/jpeg", "base64": "FILE_BINARY", "name": "preview.jpg"}},
                {"type": "imageGeneration", "result": "NATIVE_BINARY", "savedPath": "G:\\images\\native.png"}
            ]},
            "data": "ordinary application data", "base64": "ordinary field outside an image",
            "longText": "a".repeat(100_000)
        });
        let projected = visible_value(&original, false);
        let result = projected.to_string();
        for payload in ["CLAUDE_BINARY", "MCP_BINARY", "FILE_BINARY", "NATIVE_BINARY", "data:image/"] {
            assert!(!result.contains(payload), "encoded image leaked: {payload}");
        }
        assert_eq!(projected["arbitraryWrapper"]["details"][0], original["arbitraryWrapper"]["details"][0]);
        assert_eq!(projected["arbitraryWrapper"]["details"][1]["caption"], "background candidate");
        assert_eq!(projected["arbitraryWrapper"]["details"][1]["source"]["media_type"], "image/png");
        assert_eq!(projected["arbitraryWrapper"]["details"][2]["path"], original["arbitraryWrapper"]["details"][2]["path"]);
        assert_eq!(projected["arbitraryWrapper"]["details"][5]["file"]["name"], "preview.jpg");
        assert_eq!(projected["arbitraryWrapper"]["details"][6]["savedPath"], original["arbitraryWrapper"]["details"][6]["savedPath"]);
        for key in ["data", "base64", "longText"] { assert_eq!(projected[key], original[key]); }
        assert_eq!(original["arbitraryWrapper"]["details"][1]["source"]["data"], "CLAUDE_BINARY");
    }

    #[test]
    fn embedded_image_data_urls_preserve_prose_markdown_and_remote_references() {
        let text = "中文😀 ![candidate](data:image/png;base64,QUJDRA==)\nlatest correction: use `G:\\images\\background.png`.\nDATA:image/jpeg;charset=utf-8;base64,YWJj, done.\nhttps://example.test/image.png data:text/plain;base64,YWJj";
        let expected = format!("中文😀 ![candidate]({IMAGE_OMITTED})\nlatest correction: use `G:\\images\\background.png`.\n{IMAGE_OMITTED}, done.\nhttps://example.test/image.png data:text/plain;base64,YWJj");
        assert_eq!(visible_text(text), expected);
        assert_eq!(visible_text(&expected), expected);
        let ordinary = "keep intact: code, paths, emoji 中文😀 and base64 QUJDRA==";
        assert!(matches!(visible_text(ordinary), Cow::Borrowed(_)));
    }

    #[test]
    fn claude_workflow_script_folding_task_notification_sanitization_and_auto_review() {
        let long_script = format!("const workflowName = \"audit-pipeline\";\n{}", "console.log('step');\n".repeat(40));
        let workflow_tool = Message {
            seq: 1,
            role: "tool".into(),
            text: "Workflow".into(),
            ts: None,
            path: None,
            args: Some(json!({
                "script": long_script,
                "runId": "wf_deadbeef",
                "scriptPath": "/tmp/wf.js"
            })),
            result: Some(json!({"status": "completed", "summary": "2/2 passed"})),
            todos: None,
            usage: None,
            model: None,
            effort: None,
            duration_ms: None,
            images: Vec::new(),
        };
        let row: Value = serde_json::from_str(&visible_row(&workflow_tool).unwrap()).unwrap();
        assert_eq!(row["args"]["workflowName"], "audit-pipeline");
        assert_eq!(row["args"]["runId"], "wf_deadbeef");
        assert_eq!(row["args"]["scriptPath"], "/tmp/wf.js");
        assert!(row["args"]["script"].as_str().unwrap().contains("workflow script omitted"));
        assert!(!row.to_string().contains("console.log('step')"));

        let notif = Message {
            seq: 2,
            role: "user".into(),
            text: "<task-notification><status>completed</status><result>All checks green</result><recovery>Workflow({scriptPath: \"/tmp/wf.js\", resumeFromRunId: \"wf_deadbeef\"})</recovery></task-notification>".into(),
            ts: None,
            path: None,
            args: None,
            result: None,
            todos: None,
            usage: None,
            model: None,
            effort: None,
            duration_ms: None,
            images: Vec::new(),
        };
        let notif_row: Value = serde_json::from_str(&visible_row(&notif).unwrap()).unwrap();
        assert_eq!(notif_row["role"], "workflow_result");
        assert_eq!(notif_row["kind"], "task_notification");
        let notif_text = notif_row["text"].as_str().unwrap();
        assert!(notif_text.contains("All checks green"));
        assert!(!notif_text.contains("resumeFromRunId"));
        assert!(notif_text.contains(WORKFLOW_RECOVERY_OMITTED));

        let review = Message {
            seq: 3,
            role: "auto_review".into(),
            text: "medium risk: missing migration test".into(),
            ts: None,
            path: None,
            args: Some(json!({"risk": "medium", "action": "warn"})),
            result: None,
            todos: None,
            usage: None,
            model: None,
            effort: None,
            duration_ms: None,
            images: Vec::new(),
        };
        let review_row: Value = serde_json::from_str(&visible_row(&review).unwrap()).unwrap();
        assert_eq!(review_row["role"], "auto_review");
        assert_eq!(review_row["args"]["risk"], "medium");
    }
}
