//! Applies a multi-root [`PathRewriter`] to imported session copies: the
//! Vibex timeline, Claude transcripts and Codex rollouts.
//!
//! Only the imported copy is rewritten; exports are never mutated. Prose
//! (user/agent messages, reasoning) is left alone unless `rewrite_prose` is
//! set, and file *content* carried by edits (`old_text`/`new_text`, diff
//! bodies) is never rewritten — only the paths around it.

use serde_json::{Map, Value};
use vibex_core::{AgentEventRawExtension, ClonedTimelineEntry, PathRewriter, TimelinePayload};

fn rewrite_string(rewriter: &PathRewriter, value: &mut String) {
    if let Some(changed) = rewriter.rewrite_string_leaf(value) {
        *value = changed;
    }
}

fn rewrite_optional(rewriter: &PathRewriter, value: &mut Option<String>) {
    if let Some(value) = value.as_mut() {
        rewrite_string(rewriter, value);
    }
}

fn rewrite_raw_extension(rewriter: &PathRewriter, extension: &mut Option<AgentEventRawExtension>) {
    let Some(current) = extension.as_ref() else {
        return;
    };
    let Ok(mut value) = serde_json::to_value(current) else {
        return;
    };
    if rewriter.rewrite_json(&mut value)
        && let Ok(rewritten) = serde_json::from_value::<AgentEventRawExtension>(value)
    {
        *extension = Some(rewritten);
    }
}

/// Rewrites the path-bearing fields of cloned timeline entries in place.
pub(crate) fn rewrite_cloned_timeline(
    entries: &mut [ClonedTimelineEntry],
    rewriter: &PathRewriter,
    rewrite_prose: bool,
) {
    if rewriter.is_empty() {
        return;
    }
    for entry in entries {
        match &mut entry.payload {
            TimelinePayload::Command(command) => {
                rewrite_string(rewriter, &mut command.command);
                rewrite_optional(rewriter, &mut command.cwd);
                rewrite_optional(rewriter, &mut command.output_summary);
                rewrite_raw_extension(rewriter, &mut command.raw_extension);
            }
            TimelinePayload::FileOperation(operation) => {
                rewrite_string(rewriter, &mut operation.path);
                rewrite_string(rewriter, &mut operation.summary);
                if let Some(patch) = operation.patch.as_mut()
                    && let std::borrow::Cow::Owned(changed) =
                        rewriter.rewrite_patch_headers(&patch.text)
                {
                    patch.text = changed;
                }
                rewrite_raw_extension(rewriter, &mut operation.raw_extension);
            }
            TimelinePayload::ToolCall(call) => {
                rewrite_string(rewriter, &mut call.summary);
                rewrite_optional(rewriter, &mut call.input_summary);
                rewrite_optional(rewriter, &mut call.output_summary);
                rewrite_raw_extension(rewriter, &mut call.raw_extension);
            }
            TimelinePayload::PermissionRequest(request) => {
                rewrite_string(rewriter, &mut request.title);
                for detail in &mut request.details {
                    rewrite_string(rewriter, &mut detail.value);
                }
            }
            TimelinePayload::UserMessage(message) if rewrite_prose => {
                rewrite_string(rewriter, &mut message.text);
            }
            TimelinePayload::AgentMessage(message) if rewrite_prose => {
                rewrite_string(rewriter, &mut message.text);
            }
            TimelinePayload::Reasoning(reasoning) if rewrite_prose => {
                rewrite_string(rewriter, &mut reasoning.text);
            }
            _ => {}
        }
    }
}

/// Rewrites one Claude Code JSONL record (already parsed). `cwd` is rewritten
/// as a whole path; `tool_use.input`, `tool_result.content` and the
/// structured `toolUseResult` have every string leaf rewritten; text and
/// thinking blocks only with `rewrite_prose`.
pub(crate) fn rewrite_claude_record(
    record: &mut Map<String, Value>,
    rewriter: &PathRewriter,
    rewrite_prose: bool,
) {
    if rewriter.is_empty() {
        return;
    }
    if let Some(Value::String(cwd)) = record.get_mut("cwd")
        && let Some(mapped) = rewriter.rewrite_path(cwd)
    {
        *cwd = mapped;
    }
    if let Some(result) = record.get_mut("toolUseResult") {
        rewriter.rewrite_json(result);
    }
    let Some(content) = record
        .get_mut("message")
        .and_then(Value::as_object_mut)
        .and_then(|message| message.get_mut("content"))
    else {
        return;
    };
    match content {
        Value::String(_) if rewrite_prose => {
            rewriter.rewrite_json(content);
        }
        Value::Array(blocks) => {
            for block in blocks {
                let Some(block) = block.as_object_mut() else {
                    continue;
                };
                let block_type = block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                match block_type.as_str() {
                    "tool_use" | "server_tool_use" => {
                        if let Some(input) = block.get_mut("input") {
                            rewriter.rewrite_json(input);
                        }
                    }
                    "tool_result" => {
                        if let Some(result) = block.get_mut("content") {
                            rewriter.rewrite_json(result);
                        }
                    }
                    "text" if rewrite_prose => {
                        if let Some(text) = block.get_mut("text") {
                            rewriter.rewrite_json(text);
                        }
                    }
                    "thinking" if rewrite_prose => {
                        if let Some(text) = block.get_mut("thinking") {
                            rewriter.rewrite_json(text);
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

const CODEX_PROSE_RESPONSE_ITEMS: [&str; 2] = ["message", "reasoning"];
const CODEX_PROSE_EVENTS: [&str; 5] = [
    "user_message",
    "agent_message",
    "agent_reasoning",
    "agent_reasoning_raw_content",
    "agent_reasoning_section_break",
];

/// Rewrites one Codex rollout record's `payload` (already parsed): every
/// string leaf of `session_meta`, `turn_context` (`cwd`, writable roots),
/// `response_item` tool calls (`function_call.arguments` as JSON-in-JSON,
/// `function_call_output.output`, `local_shell_call`, `custom_tool_call`
/// `apply_patch` input) and `event_msg` tool events (`exec_command_*`,
/// `patch_apply_*`, keyed by path). Messages, reasoning and compaction
/// summaries only with `rewrite_prose`.
pub(crate) fn rewrite_codex_payload(
    record_type: &str,
    payload: &mut Map<String, Value>,
    rewriter: &PathRewriter,
    rewrite_prose: bool,
) {
    if rewriter.is_empty() {
        return;
    }
    let payload_type = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let prose = match record_type {
        "response_item" => CODEX_PROSE_RESPONSE_ITEMS.contains(&payload_type),
        "event_msg" => CODEX_PROSE_EVENTS.contains(&payload_type),
        "compacted" => true,
        _ => false,
    };
    if prose && !rewrite_prose {
        return;
    }
    for value in payload.values_mut() {
        rewriter.rewrite_json(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vibex_core::{
        CommandPayload, CommandStatus, FileOperationKind, FileOperationPatch,
        FileOperationPatchFormat, FileOperationPayload, PathRewriteMap, TimelineRedactionState,
        TimelineSource, ToolCallPayload, ToolCallStatus, UserMessagePayload,
    };

    fn multi_root() -> PathRewriter {
        PathRewriteMap::default()
            .with_pair("/src/app", "/dst/app")
            .with_pair(
                "/home/u/.vibex/worktrees/p1/app-feat-1a2b",
                "/home/t/.vibex/worktrees/p2/app-feat-1a2b",
            )
            .with_pair("/src/app-hotfix", "/dst/app-hotfix")
            .compile()
    }

    fn entry(payload: TimelinePayload) -> ClonedTimelineEntry {
        ClonedTimelineEntry {
            source: TimelineSource::Agent,
            payload,
            created_at_ms: 1,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
        }
    }

    #[test]
    fn vibex_timeline_paths_are_rewritten_but_content_and_prose_are_not() {
        let mut entries = vec![
            entry(TimelinePayload::Command(CommandPayload {
                command: "cd /src/app-hotfix && cargo test".to_string(),
                cwd: Some("/home/u/.vibex/worktrees/p1/app-feat-1a2b".to_string()),
                status: CommandStatus::Completed,
                exit_code: Some(0),
                output_summary: Some("Compiling app (/src/app/Cargo.toml)".to_string()),
                raw_extension: None,
            })),
            entry(TimelinePayload::FileOperation(FileOperationPayload {
                operation: FileOperationKind::Edit,
                path: "/src/app/src/lib.rs".to_string(),
                summary: "Edited /src/app/src/lib.rs".to_string(),
                old_text: Some("const ROOT: &str = \"/src/app\";".to_string()),
                new_text: Some("const ROOT: &str = \"/src/app/x\";".to_string()),
                patch: Some(FileOperationPatch {
                    format: FileOperationPatchFormat::UnifiedDiffV1,
                    text: "--- /src/app/src/lib.rs\n+++ /src/app/src/lib.rs\n-\"/src/app\"\n+\"/src/app/x\"\n".to_string(),
                }),
                raw_extension: None,
            })),
            entry(TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "t1".to_string(),
                tool_name: "Read".to_string(),
                status: ToolCallStatus::Completed,
                summary: "Read /src/app-hotfix/a.rs".to_string(),
                input_summary: Some("{\"file_path\":\"/src/app/README.md\"}".to_string()),
                output_summary: None,
                raw_extension: None,
            })),
            entry(TimelinePayload::UserMessage(UserMessagePayload {
                text: "please look at /src/app/src".to_string(),
                ..Default::default()
            })),
        ];
        rewrite_cloned_timeline(&mut entries, &multi_root(), false);

        let TimelinePayload::Command(command) = &entries[0].payload else {
            unreachable!()
        };
        assert_eq!(command.command, "cd /dst/app-hotfix && cargo test");
        assert_eq!(
            command.cwd.as_deref(),
            Some("/home/t/.vibex/worktrees/p2/app-feat-1a2b")
        );
        assert_eq!(
            command.output_summary.as_deref(),
            Some("Compiling app (/dst/app/Cargo.toml)")
        );
        let TimelinePayload::FileOperation(operation) = &entries[1].payload else {
            unreachable!()
        };
        assert_eq!(operation.path, "/dst/app/src/lib.rs");
        assert_eq!(operation.summary, "Edited /dst/app/src/lib.rs");
        assert_eq!(
            operation.old_text.as_deref(),
            Some("const ROOT: &str = \"/src/app\";")
        );
        assert_eq!(
            operation.patch.as_ref().unwrap().text,
            "--- /dst/app/src/lib.rs\n+++ /dst/app/src/lib.rs\n-\"/src/app\"\n+\"/src/app/x\"\n"
        );
        let TimelinePayload::ToolCall(call) = &entries[2].payload else {
            unreachable!()
        };
        assert_eq!(call.summary, "Read /dst/app-hotfix/a.rs");
        assert_eq!(
            call.input_summary.as_deref(),
            Some("{\"file_path\":\"/dst/app/README.md\"}")
        );
        let TimelinePayload::UserMessage(message) = &entries[3].payload else {
            unreachable!()
        };
        assert_eq!(message.text, "please look at /src/app/src");

        rewrite_cloned_timeline(&mut entries[3..], &multi_root(), true);
        let TimelinePayload::UserMessage(message) = &entries[3].payload else {
            unreachable!()
        };
        assert_eq!(message.text, "please look at /dst/app/src");
    }

    #[test]
    fn claude_records_rewrite_tool_io_and_cwd_but_not_prose() {
        let mut record = json!({
            "type": "assistant",
            "cwd": "/home/u/.vibex/worktrees/p1/app-feat-1a2b",
            "message": {"content": [
                {"type": "text", "text": "Editing /src/app/a.rs"},
                {"type": "tool_use", "name": "Edit", "input": {
                    "file_path": "/src/app/a.rs", "old_string": "x", "new_string": "y"}},
                {"type": "tool_result", "content": [{"type": "text", "text": "ok: /src/app-hotfix/b.rs"}]}
            ]},
            "toolUseResult": {"filePath": "/src/app/a.rs"}
        });
        rewrite_claude_record(record.as_object_mut().unwrap(), &multi_root(), false);
        assert_eq!(record["cwd"], "/home/t/.vibex/worktrees/p2/app-feat-1a2b");
        let content = &record["message"]["content"];
        assert_eq!(content[0]["text"], "Editing /src/app/a.rs");
        assert_eq!(content[1]["input"]["file_path"], "/dst/app/a.rs");
        assert_eq!(content[2]["content"][0]["text"], "ok: /dst/app-hotfix/b.rs");
        assert_eq!(record["toolUseResult"]["filePath"], "/dst/app/a.rs");
    }

    #[test]
    fn codex_payloads_rewrite_tool_calls_json_in_json_and_skip_prose() {
        let rewriter = multi_root();
        let mut call = json!({
            "type": "function_call",
            "name": "shell",
            "arguments": "{\"command\":[\"bash\",\"-lc\",\"cat /src/app-hotfix/x\"],\"workdir\":\"/src/app\"}"
        });
        rewrite_codex_payload(
            "response_item",
            call.as_object_mut().unwrap(),
            &rewriter,
            false,
        );
        let arguments: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments["command"][2], "cat /dst/app-hotfix/x");
        assert_eq!(arguments["workdir"], "/dst/app");

        let mut patch = json!({
            "type": "custom_tool_call",
            "name": "apply_patch",
            "input": "*** Begin Patch\n*** Update File: /src/app/a.rs\n@@\n-old\n+new\n*** End Patch"
        });
        rewrite_codex_payload(
            "response_item",
            patch.as_object_mut().unwrap(),
            &rewriter,
            false,
        );
        assert!(
            patch["input"]
                .as_str()
                .unwrap()
                .contains("*** Update File: /dst/app/a.rs")
        );

        let mut event = json!({
            "type": "patch_apply_begin",
            "changes": {"/src/app/a.rs": {"update": {"unified_diff": ""}}}
        });
        rewrite_codex_payload(
            "event_msg",
            event.as_object_mut().unwrap(),
            &rewriter,
            false,
        );
        assert!(event["changes"].get("/dst/app/a.rs").is_some());

        let mut turn = json!({
            "cwd": "/src/app",
            "sandbox_policy": {"mode": "workspace-write", "writable_roots": ["/src/app-hotfix"]}
        });
        rewrite_codex_payload(
            "turn_context",
            turn.as_object_mut().unwrap(),
            &rewriter,
            false,
        );
        assert_eq!(turn["cwd"], "/dst/app");
        assert_eq!(
            turn["sandbox_policy"]["writable_roots"][0],
            "/dst/app-hotfix"
        );

        let mut message = json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "fix /src/app/a.rs"}]
        });
        rewrite_codex_payload(
            "response_item",
            message.as_object_mut().unwrap(),
            &rewriter,
            false,
        );
        assert_eq!(message["content"][0]["text"], "fix /src/app/a.rs");
    }
}
