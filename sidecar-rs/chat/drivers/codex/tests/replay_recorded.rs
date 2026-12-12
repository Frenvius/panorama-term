use chat_session::{PermissionMode, SessionEvent, TodoItem, TodoStatus, ToolKind, Usage};
use driver_codex::{TranslatorState, translate_line};

const TEXT_FIXTURE: &str = include_str!("../fixtures/text.jsonl");
const COMMAND_FIXTURE: &str = include_str!("../fixtures/command.jsonl");
const FILE_CHANGE_FIXTURE: &str = include_str!("../fixtures/file-change.jsonl");
const WEB_SEARCH_FIXTURE: &str = include_str!("../fixtures/web-search.jsonl");
const SYNTHETIC_PLAN_FIXTURE: &str = include_str!("../fixtures/synthetic-plan-turn.jsonl");

fn replay(fixture: &str) -> Vec<SessionEvent> {
    let mut state = TranslatorState::new(PermissionMode::Ask);
    fixture
        .lines()
        .flat_map(|line| translate_line(line, &mut state).events)
        .collect()
}

fn joined_deltas(events: &[SessionEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::AssistantTextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

fn tool_call_ids(events: &[SessionEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCall { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect()
}

fn tool_result_ids(events: &[SessionEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolResult { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn replay_text_fixture_maps_session_turn_and_message() {
    let events = replay(TEXT_FIXTURE);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::SessionStarted { provider_session_id, model }
            if provider_session_id == "01a26bc2-1e2b-7da1-8de7-b9bd3c9db2fd"
                && model.as_deref() == Some("gpt-6-luna")
    )));
    assert!(events.iter().any(|event| matches!(event, SessionEvent::TurnStarted)));
    assert_eq!(joined_deltas(&events), "PONG");
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::AssistantMessage { text, .. } if text == "PONG"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ContextUsage { used_tokens: 12634, window_tokens: Some(258400) }
    )));
    assert!(events.iter().any(|event| matches!(event, SessionEvent::RateLimit { .. })));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::TurnCompleted {
            usage: Some(Usage {
                input_tokens: 12634,
                output_tokens: 6,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            }),
            ..
        }
    )));
    assert!(
        !events.iter().any(|event| matches!(event, SessionEvent::Error { .. })),
        "no line in the text fixture should produce an error"
    );
}

#[test]
fn replay_command_fixture_pairs_call_with_result() {
    let events = replay(COMMAND_FIXTURE);

    let calls = tool_call_ids(&events);
    let results = tool_result_ids(&events);
    assert_eq!(calls, results);
    assert_eq!(calls.len(), 1);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { call_id, kind: ToolKind::Command, title, .. }
            if call_id == "exec-24ac8251-6884-4d8e-b831-ddcea8b67729"
                && title.contains("echo hello")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolOutputDelta { call_id, text }
            if call_id == "exec-24ac8251-6884-4d8e-b831-ddcea8b67729" && text.contains("hello")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { call_id, output, is_error: false }
            if call_id == "exec-24ac8251-6884-4d8e-b831-ddcea8b67729"
                && output.contains("hello")
    )));
}

#[test]
fn replay_file_change_fixture_keeps_diff_hunks() {
    let events = replay(FILE_CHANGE_FIXTURE);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { call_id, kind: ToolKind::FileEdit, title, .. }
            if call_id == "exec-a1bbe665-aab5-420f-a7b7-65d19dee8e1d"
                && title.ends_with("notes.txt")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { call_id, output, is_error: false }
            if call_id == "exec-a1bbe665-aab5-420f-a7b7-65d19dee8e1d"
                && output.contains("-line two")
                && output.contains("+line three")
    )));
}

#[test]
fn replay_web_search_fixture_pairs_call_with_result() {
    let events = replay(WEB_SEARCH_FIXTURE);

    let calls = tool_call_ids(&events);
    let results = tool_result_ids(&events);
    assert_eq!(calls, results);
    assert_eq!(calls.len(), 1);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { kind: ToolKind::Web, .. }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { call_id, is_error: false, .. }
            if call_id.as_str() == calls[0].as_str()
    )));
}

// The real webSearch item carries `results` as an array of objects and no `status`;
// translate.rs:905-915 reads `result`/`results` as strings, so the output is empty.
#[test]
#[ignore = "translator mismatch: webSearch results are an array, translator expects a string"]
fn web_search_result_should_render_search_results() {
    let events = replay(WEB_SEARCH_FIXTURE);
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { output, .. } if !output.is_empty()
    )));
}

// translate.rs:1132-1139 reads `params.plan.steps`; the protocol sends `plan` as an
// array of {step, status}, so no TodoList is emitted.
#[test]
#[ignore = "translator mismatch: turn/plan/updated sends plan as an array, translator expects an object"]
fn plan_update_should_emit_todo_list() {
    let events = replay(SYNTHETIC_PLAN_FIXTURE);
    let expected = vec![
        TodoItem { text: "Read notes.txt".to_string(), status: TodoStatus::InProgress },
        TodoItem { text: "Summarize notes.txt".to_string(), status: TodoStatus::Pending },
    ];
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::TodoList { items } if items.as_slice() == expected.as_slice()
    )));
}