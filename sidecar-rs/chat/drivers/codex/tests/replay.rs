use std::path::PathBuf;

use driver_codex::protocol::{
    ApprovalDecision, PermissionPolicy, RequestId, approval_response, thread_resume_request,
    thread_start_request,
};
use driver_codex::{PendingApproval, TranslatorState, translate_line};
use serde_json::json;
use chat_session::{PermissionDecision, PermissionMode, SessionEvent, StartRequest, ToolKind, Usage};

const TEXT_TURN_FIXTURE: &str = include_str!("fixtures/text_turn.jsonl");
const COMMAND_APPROVAL_FIXTURE: &str = include_str!("fixtures/command_approval_turn.jsonl");
const INTERRUPT_TURN_FIXTURE: &str = include_str!("fixtures/interrupt_turn.jsonl");

fn replay(fixture: &str, mode: PermissionMode) -> (Vec<SessionEvent>, Vec<PendingApproval>) {
    let mut state = TranslatorState::new(mode);
    let mut events = Vec::new();
    let mut approvals = Vec::new();
    for line in fixture.lines() {
        let output = translate_line(line, &mut state);
        events.extend(output.events);
        if let Some(approval) = output.pending_approval {
            approvals.push(approval);
        }
    }
    (events, approvals)
}

#[test]
fn replay_text_turn_fixture() {
    let (events, approvals) = replay(TEXT_TURN_FIXTURE, PermissionMode::Ask);
    assert!(approvals.is_empty());

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::SessionStarted {
            provider_session_id,
            ..
        } if provider_session_id == "01a24ab7-b3d1-70c0-98ff-04b8987ac267"
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnStarted))
    );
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
                input_tokens: 23129,
                output_tokens: 5,
                cache_read_tokens: 7296,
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
fn replay_command_approval_turn_fixture() {
    let (events, approvals) = replay(COMMAND_APPROVAL_FIXTURE, PermissionMode::Ask);

    assert_eq!(
        approvals,
        vec![PendingApproval {
            request_id: "0".to_string(),
            rpc_id: RequestId::Number(0),
        }]
    );

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall {
            call_id,
            kind: ToolKind::Command,
            title,
            ..
        } if call_id == "exec-e8d028d8-9350-47ff-993d-8160bb82b0c2" && title.contains("echo hi")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::PermissionRequested {
            request_id,
            call_id: Some(call_id),
            kind: ToolKind::Command,
            ..
        } if request_id == "0" && call_id == "exec-e8d028d8-9350-47ff-993d-8160bb82b0c2"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolOutputDelta { call_id, text }
            if call_id == "exec-e8d028d8-9350-47ff-993d-8160bb82b0c2" && text == "hi"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult {
            call_id,
            output,
            is_error: false,
        } if call_id == "exec-e8d028d8-9350-47ff-993d-8160bb82b0c2" && output == "hi\r\n"
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Reasoning { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnCompleted { usage: Some(_), .. }))
    );
}

#[test]
fn replay_interrupt_turn_fixture() {
    let (events, approvals) = replay(INTERRUPT_TURN_FIXTURE, PermissionMode::Ask);
    assert!(approvals.is_empty());
    assert_eq!(
        events,
        vec![SessionEvent::TurnStarted, SessionEvent::TurnInterrupted]
    );
}

#[test]
fn malformed_line_emits_error_without_panicking() {
    let mut state = TranslatorState::new(PermissionMode::Ask);
    let output = translate_line("{not valid json", &mut state);
    assert_eq!(output.events.len(), 1);
    assert!(matches!(output.events[0], SessionEvent::Error { .. }));
}

#[test]
fn accept_edits_auto_accepts_file_change_approval() {
    let line = json!({
        "id": "req-7",
        "method": "item/fileChange/requestApproval",
        "params": {
            "threadId": "t1",
            "turnId": "u1",
            "itemId": "fc-1",
            "startedAtMs": 1000,
            "reason": "write file"
        }
    })
    .to_string();

    let mut accept_state = TranslatorState::new(PermissionMode::AcceptEdits);
    let accept_out = translate_line(&line, &mut accept_state);
    assert!(accept_out.events.is_empty());
    assert!(accept_out.pending_approval.is_none());
    assert_eq!(
        accept_out.auto_responses,
        vec![json!({"id": "req-7", "result": {"decision": "accept"}})]
    );

    let mut ask_state = TranslatorState::new(PermissionMode::Ask);
    let ask_out = translate_line(&line, &mut ask_state);
    assert!(ask_out.auto_responses.is_empty());
    assert_eq!(
        ask_out.pending_approval,
        Some(PendingApproval {
            request_id: "req-7".to_string(),
            rpc_id: RequestId::String("req-7".to_string()),
        })
    );
    assert!(matches!(
        ask_out.events.as_slice(),
        [SessionEvent::PermissionRequested {
            kind: ToolKind::FileEdit,
            ..
        }]
    ));
}

#[test]
fn nonzero_exit_code_marks_command_result_as_error() {
    let line = json!({
        "method": "item/completed",
        "params": {
            "threadId": "t1",
            "turnId": "u1",
            "completedAtMs": 2000,
            "item": {
                "type": "commandExecution",
                "id": "exec-2",
                "command": "false",
                "cwd": "/tmp",
                "status": "failed",
                "aggregatedOutput": "boom",
                "exitCode": 1
            }
        }
    })
    .to_string();

    let mut state = TranslatorState::new(PermissionMode::Ask);
    let output = translate_line(&line, &mut state);
    assert_eq!(
        output.events,
        vec![SessionEvent::ToolResult {
            call_id: "exec-2".to_string(),
            output: "boom".to_string(),
            is_error: true,
        }]
    );
}

#[test]
fn file_change_item_maps_to_file_edit_tool_call_and_result() {
    let started = json!({
        "method": "item/started",
        "params": {
            "threadId": "t1",
            "turnId": "u1",
            "startedAtMs": 1000,
            "item": {
                "type": "fileChange",
                "id": "fc-9",
                "status": "inProgress",
                "changes": [
                    {"path": "src/main.rs", "diff": "+fn main() {}", "kind": {"type": "update"}}
                ]
            }
        }
    })
    .to_string();
    let completed = json!({
        "method": "item/completed",
        "params": {
            "threadId": "t1",
            "turnId": "u1",
            "completedAtMs": 1500,
            "item": {
                "type": "fileChange",
                "id": "fc-9",
                "status": "completed",
                "changes": [
                    {"path": "src/main.rs", "diff": "+fn main() {}", "kind": {"type": "update"}}
                ]
            }
        }
    })
    .to_string();

    let mut state = TranslatorState::new(PermissionMode::Ask);
    let start_out = translate_line(&started, &mut state);
    assert!(matches!(
        start_out.events.as_slice(),
        [SessionEvent::ToolCall {
            call_id,
            kind: ToolKind::FileEdit,
            title,
            ..
        }] if call_id == "fc-9" && title == "src/main.rs"
    ));

    let done_out = translate_line(&completed, &mut state);
    assert!(matches!(
        done_out.events.as_slice(),
        [SessionEvent::ToolResult {
            call_id,
            output,
            is_error: false,
        }] if call_id == "fc-9" && output.contains("src/main.rs")
    ));
}

#[test]
fn permission_policy_and_decision_mappings_match_schema() {
    assert_eq!(
        PermissionPolicy::from_mode(PermissionMode::Ask),
        PermissionPolicy {
            approval_policy: "untrusted",
            sandbox: "read-only",
        }
    );
    assert_eq!(
        PermissionPolicy::from_mode(PermissionMode::AcceptEdits),
        PermissionPolicy {
            approval_policy: "on-request",
            sandbox: "workspace-write",
        }
    );
    assert_eq!(
        PermissionPolicy::from_mode(PermissionMode::Auto),
        PermissionPolicy::from_mode(PermissionMode::AcceptEdits)
    );
    assert_eq!(
        PermissionPolicy::from_mode(PermissionMode::Bypass),
        PermissionPolicy {
            approval_policy: "never",
            sandbox: "danger-full-access",
        }
    );

    let req = StartRequest {
        cwd: PathBuf::from("C:/workspace/demo"),
        model: Some("gpt-5.3-codex".to_string()),
        resume: None,
        effort: None,
        permission_mode: PermissionMode::Bypass,
        fast: false,
        env: Vec::new(),
        append_system_prompt: None,
        fork: None,
        remote_control: false,
    };
    let start_json = thread_start_request(2, &req);
    assert_eq!(start_json["method"], "thread/start");
    assert_eq!(start_json["params"]["approvalPolicy"], "never");
    assert_eq!(start_json["params"]["sandbox"], "danger-full-access");
    assert_eq!(start_json["params"]["model"], "gpt-5.3-codex");

    let resume_json = thread_resume_request(3, "thread-1", &req);
    assert_eq!(resume_json["method"], "thread/resume");
    assert_eq!(resume_json["params"]["threadId"], "thread-1");

    assert_eq!(
        approval_response(
            &RequestId::Number(1),
            ApprovalDecision::from(PermissionDecision::Allow)
        ),
        json!({"id": 1, "result": {"decision": "accept"}})
    );
    assert_eq!(
        approval_response(
            &RequestId::Number(2),
            ApprovalDecision::from(PermissionDecision::AllowForSession)
        ),
        json!({"id": 2, "result": {"decision": "acceptForSession"}})
    );
    assert_eq!(
        approval_response(
            &RequestId::Number(3),
            ApprovalDecision::from(PermissionDecision::Deny)
        ),
        json!({"id": 3, "result": {"decision": "decline"}})
    );
}

#[test]
fn turn_start_carries_selection() {
    let input = chat_session::UserInput {
        text: "hello".into(),
        images: vec![PathBuf::from("image.png")],
        selection: chat_session::TurnSelection {
            model: Some("model-a".into()),
            effort: Some(chat_session::Effort::High),
            permission_mode: PermissionMode::Ask,
            fast: false,
        },
    };
    let request = driver_codex::protocol::turn_start_request(1, "thread", &input);
    assert_eq!(request["params"]["model"], "model-a");
    assert_eq!(request["params"]["effort"], "high");
    assert_eq!(request["params"]["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(request["params"]["input"][1]["type"], "localImage");
}

#[test]
fn token_usage_update_emits_context_usage() {
    let mut state = TranslatorState::new(PermissionMode::Ask);
    let output = translate_line(
        r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"thread-1","turnId":"turn-1","tokenUsage":{"last":{"inputTokens":23129,"outputTokens":5,"cachedInputTokens":7296,"cacheWriteInputTokens":0},"modelContextWindow":475000}}}"#,
        &mut state,
    );
    assert!(output.events.iter().any(|event| matches!(
        event,
        SessionEvent::ContextUsage { used_tokens: 23129, window_tokens: Some(475000) }
    )));
}
