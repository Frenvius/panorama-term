use std::path::PathBuf;

use driver_acp::fs_read::{FsReadError, MAX_READ_BYTES, read_text_file};
use driver_acp::protocol::{
    AcpProtocolError, IncomingMessage, PermissionOption, RequestId, parse_message,
    resolve_permission_option, select_mode_id,
};
use driver_acp::translate::{
    PendingPermission, parse_prompt_stop_reason, parse_prompt_usage, translate_message,
};
use driver_acp::{TranslatorState, translate_line};
use serde_json::json;
use chat_session::{PermissionDecision, PermissionMode, SessionEvent, TodoStatus, ToolKind, Usage};

const AGY_TEXT_TURN_FIXTURE: &str = include_str!("fixtures/agy_text_turn.jsonl");
const AGY_PERMISSION_TURN_FIXTURE: &str = include_str!("fixtures/agy_permission_turn.jsonl");

fn replay(fixture: &str) -> (Vec<SessionEvent>, Vec<PendingPermission>, TranslatorState) {
    let mut state = TranslatorState::new(std::env::temp_dir());
    let mut events = vec![state.begin_turn()];
    let mut permissions = Vec::new();
    for line in fixture.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let message = parse_message(trimmed).unwrap();
        if let IncomingMessage::Response { result, .. } = &message {
            if let Some(session_id) = result.get("sessionId").and_then(|v| v.as_str()) {
                let model = result
                    .pointer("/models/currentModelId")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let mode = result
                    .pointer("/modes/currentModeId")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                if let Some(started) =
                    state.record_session_started(session_id.to_string(), model, mode)
                {
                    events.push(started);
                }
            } else if result.get("stopReason").is_some() {
                events.extend(
                    state.finish_turn(parse_prompt_stop_reason(result), parse_prompt_usage(result)),
                );
            }
            continue;
        }
        let output = translate_message(&message, &mut state);
        events.extend(output.events);
        if let Some(pending) = output.pending_permission {
            permissions.push(pending);
        }
    }
    (events, permissions, state)
}

#[test]
fn replay_agy_text_turn_fixture() {
    let (events, permissions, state) = replay(AGY_TEXT_TURN_FIXTURE);
    assert!(permissions.is_empty());
    assert_eq!(state.current_mode(), Some("default"));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::SessionStarted {
            provider_session_id,
            model: Some(model),
        } if provider_session_id == "cceda284-403f-472c-8dcc-f63905c9ff81"
            && model == "gemini-4-neon-high"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::AssistantTextDelta { text, .. } if text == "ok"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::AssistantMessage { text, .. } if text == "ok"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::TurnCompleted {
            usage: Some(Usage {
                input_tokens: 15229,
                output_tokens: 23,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            }),
            cost_usd: None,
        }
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::Error { .. }))
    );
}

#[test]
fn replay_agy_permission_turn_fixture() {
    let (events, permissions, _) = replay(AGY_PERMISSION_TURN_FIXTURE);
    assert_eq!(permissions.len(), 1);
    assert_eq!(permissions[0].request_id, "1");
    assert_eq!(permissions[0].rpc_id, RequestId::String("1".to_string()));
    assert_eq!(
        resolve_permission_option(&permissions[0].options, PermissionDecision::Allow),
        Some("allow")
    );
    assert_eq!(
        resolve_permission_option(&permissions[0].options, PermissionDecision::Deny),
        Some("deny")
    );

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall {
            call_id,
            kind: ToolKind::Command,
            title,
            ..
        } if call_id == "call_15576332252847948481" && title == "echo hello"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::PermissionRequested {
            request_id,
            call_id: Some(call_id),
            kind: ToolKind::Command,
            title,
            detail,
        } if request_id == "1"
            && call_id == "call_15576332252847948481"
            && title == "echo hello"
            && detail == "echo hello"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult {
            call_id,
            output,
            is_error: false,
        } if call_id == "call_15576332252847948481" && output.contains("hello")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::AssistantMessage { text, .. } if text.contains("hello")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::TurnCompleted {
            usage: Some(Usage {
                input_tokens: 4338,
                output_tokens: 138,
                cache_read_tokens: 26460,
                cache_write_tokens: 0,
            }),
            cost_usd: None,
        }
    )));
}

#[test]
fn translates_thought_plan_mode_and_ignores_unknown_updates() {
    let mut state = TranslatorState::new(std::env::temp_dir());
    let thought = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": "thinking..." }
            }
        }
    })
    .to_string();
    let out = translate_line(&thought, &mut state);
    assert!(matches!(
        out.events.as_slice(),
        [SessionEvent::Reasoning { text: Some(text), .. }] if text == "thinking..."
    ));

    let plan = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "plan",
                "entries": [
                    { "content": "Inspect files", "status": "completed" },
                    { "content": "Write tests", "status": "in_progress" }
                ]
            }
        }
    })
    .to_string();
    let out = translate_line(&plan, &mut state);
    assert!(matches!(
        out.events.as_slice(),
        [SessionEvent::TodoList { items }]
            if items.len() == 2
                && items[0].text == "Inspect files"
                && items[0].status == TodoStatus::Completed
                && items[1].text == "Write tests"
                && items[1].status == TodoStatus::InProgress
    ));

    let mode = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "current_mode_update",
                "currentModeId": "accept-edits"
            }
        }
    })
    .to_string();
    let out = translate_line(&mode, &mut state);
    assert!(out.events.is_empty());
    assert_eq!(state.current_mode(), Some("accept-edits"));

    let unknown = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "future_custom_event",
                "data": 42
            }
        }
    })
    .to_string();
    let out = translate_line(&unknown, &mut state);
    assert!(out.events.is_empty());
}

#[test]
fn unknown_agent_request_returns_method_not_found() {
    let mut state = TranslatorState::new(std::env::temp_dir());
    let req = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "terminal/create",
        "params": {}
    })
    .to_string();
    let out = translate_line(&req, &mut state);
    assert!(out.events.is_empty());
    assert_eq!(
        out.auto_responses,
        vec![json!({
            "jsonrpc": "2.0",
            "id": 99,
            "error": {
                "code": -32601,
                "message": "method not found: terminal/create"
            }
        })]
    );
}

#[test]
fn permission_options_and_mode_selection_map_expected_kinds() {
    let options = vec![
        PermissionOption {
            option_id: "opt-once".into(),
            name: "Allow once".into(),
            kind: "allow_once".into(),
        },
        PermissionOption {
            option_id: "opt-always".into(),
            name: "Allow always".into(),
            kind: "allow_always".into(),
        },
        PermissionOption {
            option_id: "opt-reject".into(),
            name: "Reject".into(),
            kind: "reject_once".into(),
        },
    ];
    assert_eq!(
        resolve_permission_option(&options, PermissionDecision::Allow),
        Some("opt-once")
    );
    assert_eq!(
        resolve_permission_option(&options, PermissionDecision::AllowForSession),
        Some("opt-always")
    );
    assert_eq!(
        resolve_permission_option(&options, PermissionDecision::Deny),
        Some("opt-reject")
    );

    let modes = vec![
        "default".to_string(),
        "accept-edits".to_string(),
        "auto".to_string(),
    ];
    assert_eq!(
        select_mode_id(PermissionMode::Ask, &modes),
        Some("default".to_string())
    );
    assert_eq!(
        select_mode_id(PermissionMode::AcceptEdits, &modes),
        Some("accept-edits".to_string())
    );
    assert_eq!(
        select_mode_id(PermissionMode::Auto, &["bypass".into(), "auto".into()]),
        Some("auto".to_string())
    );
    assert_eq!(
        select_mode_id(PermissionMode::Auto, &["bypass".into()]),
        Some("bypass".to_string())
    );
    assert_eq!(
        select_mode_id(PermissionMode::Bypass, &modes),
        Some("auto".to_string())
    );
}

#[test]
fn fs_read_text_file_confines_to_cwd_and_enforces_limits() {
    let root = std::env::temp_dir().join(format!("panorama-acp-fs-test-{}", std::process::id()));
    let outside =
        std::env::temp_dir().join(format!("panorama-acp-fs-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let inside_file = root.join("hello.txt");
    std::fs::write(&inside_file, "line1\nline2\nline3\n").unwrap();
    let outside_file = outside.join("secret.txt");
    std::fs::write(&outside_file, "nope").unwrap();
    let invalid_utf8 = root.join("binary.bin");
    std::fs::write(&invalid_utf8, [0xff, 0xfe, 0x00]).unwrap();
    let too_large = root.join("huge.txt");
    std::fs::write(&too_large, vec![b'a'; MAX_READ_BYTES + 1]).unwrap();

    assert_eq!(
        read_text_file(&root, "hello.txt", Some(2), Some(1)).unwrap(),
        "line2"
    );
    assert!(matches!(
        read_text_file(&root, outside_file.to_str().unwrap(), None, None),
        Err(FsReadError::OutsideWorkspace)
    ));
    let traversal = format!(
        "../{}/secret.txt",
        outside.file_name().unwrap().to_str().unwrap()
    );
    assert!(matches!(
        read_text_file(&root, &traversal, None, None),
        Err(FsReadError::OutsideWorkspace)
    ));
    assert!(matches!(
        read_text_file(&root, "binary.bin", None, None),
        Err(FsReadError::InvalidUtf8)
    ));
    assert!(matches!(
        read_text_file(&root, "huge.txt", None, None),
        Err(FsReadError::TooLarge)
    ));

    #[cfg(unix)]
    let symlink_result = std::os::unix::fs::symlink(&outside_file, root.join("escape.txt"));
    #[cfg(windows)]
    let symlink_result = std::os::windows::fs::symlink_file(&outside_file, root.join("escape.txt"));
    if symlink_result.is_ok() {
        assert!(matches!(
            read_text_file(&root, "escape.txt", None, None),
            Err(FsReadError::OutsideWorkspace)
        ));
    }

    let mut state = TranslatorState::new(PathBuf::from(&root));
    let rpc_req = json!({
        "jsonrpc": "2.0",
        "id": "fs-1",
        "method": "fs/read_text_file",
        "params": {
            "path": "hello.txt",
            "line": 1,
            "limit": 2
        }
    })
    .to_string();
    let out = translate_line(&rpc_req, &mut state);
    assert_eq!(
        out.auto_responses,
        vec![json!({
            "jsonrpc": "2.0",
            "id": "fs-1",
            "result": { "content": "line1\nline2" }
        })]
    );

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn rejects_malformed_json() {
    let mut state = TranslatorState::new(std::env::temp_dir());
    let out = translate_line("{not valid json", &mut state);
    assert!(matches!(
        out.events.as_slice(),
        [SessionEvent::Error { .. }]
    ));
}

#[test]
fn parses_null_result_and_null_id_error_envelopes() {
    let void_response = parse_message(r#"{"jsonrpc":"2.0","id":3,"result":null}"#).unwrap();
    assert_eq!(
        void_response,
        IncomingMessage::Response {
            id: RequestId::Number(3),
            result: serde_json::Value::Null,
        }
    );

    let parse_error = parse_message(
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#,
    )
    .unwrap();
    assert!(matches!(
        parse_error,
        IncomingMessage::Error { id: None, error } if error.code == -32700 && error.message == "Parse error"
    ));
}

#[test]
fn rejects_missing_or_wrong_jsonrpc_version() {
    assert!(matches!(
        parse_message(r#"{"jsonrpc":"1.0","id":1,"result":null}"#),
        Err(AcpProtocolError::UnsupportedJsonRpcVersion)
    ));
    assert!(matches!(
        parse_message(r#"{"id":1,"result":null}"#),
        Err(AcpProtocolError::UnsupportedJsonRpcVersion)
    ));
}

#[test]
fn available_commands_update_becomes_commands_available() {
    let mut state = TranslatorState::new(std::env::temp_dir());
    let message = parse_message(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"help","description":"Show help","input":{"hint":"topic"}}]}}}"#,
    )
    .unwrap();
    let output = translate_message(&message, &mut state);
    assert!(output.events.iter().any(|event| matches!(
        event,
        SessionEvent::CommandsAvailable { commands }
            if commands.len() == 1
                && commands[0].name == "help"
                && commands[0].description.as_deref() == Some("Show help")
                && commands[0].argument_hint.as_deref() == Some("topic")
    )));
}

#[test]
fn usage_update_becomes_context_usage() {
    let mut state = TranslatorState::new(std::env::temp_dir());
    let message = parse_message(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"usage_update","inputTokens":100,"cachedReadTokens":20,"cachedWriteTokens":5,"outputTokens":3}}}"#,
    )
    .unwrap();
    let output = translate_message(&message, &mut state);
    assert!(output.events.iter().any(|event| matches!(
        event,
        SessionEvent::ContextUsage { used_tokens: 125, window_tokens: None }
    )));
}
