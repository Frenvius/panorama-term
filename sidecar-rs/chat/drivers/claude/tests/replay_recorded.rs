// The Claude translator's per-line entry point (`translate`) is private and
// cfg(test)-gated, so integration tests replay through `parse_transcript`, the
// public wrapper that runs the same Translator over each JSON row.
use chat_session::{CompactionTrigger, SessionEvent, TodoItem, TodoStatus, ToolKind};
use driver_claude::parse_transcript;

const PLAIN_FIXTURE: &str = include_str!("../fixtures/plain.jsonl");
const BASH_FIXTURE: &str = include_str!("../fixtures/bash.jsonl");
const EDIT_FIXTURE: &str = include_str!("../fixtures/edit.jsonl");
const FAILING_FIXTURE: &str = include_str!("../fixtures/failing.jsonl");
const IMAGE_FIXTURE: &str = include_str!("../fixtures/image.jsonl");
const INTERRUPT_FIXTURE: &str = include_str!("../fixtures/interrupt.jsonl");
const SYNTHETIC_TODO_FIXTURE: &str = include_str!("../fixtures/synthetic-todo.jsonl");
const SYNTHETIC_EVENTS_FIXTURE: &str = include_str!("../fixtures/synthetic-events.jsonl");

fn replay(fixture: &str) -> Vec<SessionEvent> {
    parse_transcript(fixture)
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
fn replay_plain_fixture_maps_answer_and_turn() {
    let events = replay(PLAIN_FIXTURE);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::SessionStarted { provider_session_id, .. }
            if !provider_session_id.is_empty()
    )));
    assert!(!joined_deltas(&events).is_empty());
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::AssistantMessage { text, .. } if !text.trim().is_empty()
    )));
    assert!(events.iter().any(|event| matches!(event, SessionEvent::TurnCompleted { .. })));
    assert!(
        !events.iter().any(|event| matches!(event, SessionEvent::Error { .. })),
        "a successful turn should not produce an error"
    );
}

#[test]
fn replay_bash_fixture_pairs_call_with_result() {
    let events = replay(BASH_FIXTURE);

    let calls = tool_call_ids(&events);
    let results = tool_result_ids(&events);
    assert_eq!(calls, results);
    assert_eq!(calls.len(), 1);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { call_id, kind: ToolKind::Command, title, .. }
            if call_id.as_str() == calls[0].as_str() && title == "Bash"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { call_id, output, is_error: false, .. }
            if call_id.as_str() == calls[0].as_str() && output.contains("hello")
    )));
}

#[test]
fn replay_edit_fixture_maps_file_edit() {
    let events = replay(EDIT_FIXTURE);

    let calls = tool_call_ids(&events);
    let results = tool_result_ids(&events);
    assert_eq!(calls, results);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { kind: ToolKind::FileEdit, title, .. } if title == "Edit"
    )));
}

#[test]
fn replay_failing_fixture_marks_tool_error() {
    let events = replay(FAILING_FIXTURE);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { kind: ToolKind::FileRead, .. }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { is_error: true, .. }
    )));
}

#[test]
fn replay_image_fixture_renders_array_tool_result() {
    let events = replay(IMAGE_FIXTURE);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { output, .. } if output.contains("[image]")
    )));
}

#[test]
fn replay_interrupt_fixture_emits_turn_interrupted() {
    let events = replay(INTERRUPT_FIXTURE);
    assert!(events.iter().any(|event| matches!(event, SessionEvent::TurnInterrupted)));
}

#[test]
fn synthetic_todo_fixture_emits_todo_list() {
    let events = replay(SYNTHETIC_TODO_FIXTURE);

    let expected = vec![
        TodoItem { text: "Read notes.txt".to_string(), status: TodoStatus::Completed },
        TodoItem { text: "Summarize notes.txt".to_string(), status: TodoStatus::InProgress },
        TodoItem { text: "Reply with DONE".to_string(), status: TodoStatus::Pending },
    ];
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::TodoList { items } if items.as_slice() == expected.as_slice()
    )));
}

#[test]
fn synthetic_events_fixture_maps_plan_compaction_mcp_and_web() {
    let events = replay(SYNTHETIC_EVENTS_FIXTURE);

    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::Compacted { trigger: Some(CompactionTrigger::Auto), pre_tokens: Some(180000) }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ProposedPlan { text } if text.contains("Read notes.txt")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { kind: ToolKind::Mcp { server, tool }, .. }
            if server == "demo" && tool == "echo"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::ToolCall { kind: ToolKind::Web, .. }
    )));
}