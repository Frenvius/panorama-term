use std::collections::HashMap;

use crate::{SessionEvent, ToolKind, truncate_chars};

pub const HANDOFF_TOKEN_BUDGET: usize = 16_000;
const CHARS_PER_TOKEN: usize = 4;
const MESSAGE_MAX_CHARS: usize = 4_000;
const RESULT_MAX_CHARS: usize = 300;
const HANDOFF_MARKER: &str = "[Conversation handoff]";
const USER_MESSAGE_SEPARATOR: &str = "\n\nUser message:\n";

pub fn build_handoff(intro: &str, events: &[SessionEvent], token_budget: usize) -> Option<String> {
    let entries = render_entries(events);
    if entries.is_empty() {
        return None;
    }
    let header = format!("{HANDOFF_MARKER}\n{intro}");
    let mut remaining = (token_budget * CHARS_PER_TOKEN).saturating_sub(header.len());
    let mut kept = Vec::new();
    for entry in entries.iter().rev() {
        let cost = entry.len() + 1;
        if cost > remaining {
            break;
        }
        remaining -= cost;
        kept.push(entry.as_str());
    }
    if kept.is_empty() {
        return None;
    }
    kept.reverse();
    Some(format!("{header}\n{}", kept.join("\n")))
}

pub fn with_handoff(context: &str, text: &str) -> String {
    format!("{context}{USER_MESSAGE_SEPARATOR}{text}")
}

pub fn strip_handoff(text: &str) -> &str {
    if !text.starts_with(HANDOFF_MARKER) {
        return text;
    }
    text.split_once(USER_MESSAGE_SEPARATOR)
        .map_or(text, |(_, user_text)| user_text)
}

fn render_entries(events: &[SessionEvent]) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    let mut tool_entries: HashMap<&str, usize> = HashMap::new();
    for event in events {
        match event {
            SessionEvent::UserMessage { text, .. } => {
                entries.push(format!("User: {}", flatten(text, MESSAGE_MAX_CHARS)));
            }
            SessionEvent::AssistantMessage { text, .. } => {
                entries.push(format!("Assistant: {}", flatten(text, MESSAGE_MAX_CHARS)));
            }
            SessionEvent::ToolCall {
                call_id,
                kind,
                title,
                ..
            } => {
                let label = match kind {
                    ToolKind::FileEdit => "Edited file",
                    _ => "Tool",
                };
                tool_entries.insert(call_id, entries.len());
                entries.push(format!("{label}: {}", flatten(title, RESULT_MAX_CHARS)));
            }
            SessionEvent::ToolResult {
                call_id,
                output,
                is_error,
            } => {
                let result = flatten(output, RESULT_MAX_CHARS);
                let prefix = if *is_error { "error" } else { "result" };
                match tool_entries.get(call_id.as_str()) {
                    Some(&index) => entries[index].push_str(&format!(" -> {prefix}: {result}")),
                    None => entries.push(format!("Tool {prefix}: {result}")),
                }
            }
            _ => {}
        }
    }
    entries
}

fn flatten(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&flat, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> SessionEvent {
        SessionEvent::UserMessage {
            text: text.into(),
            images: Vec::new(),
        }
    }

    #[test]
    fn budget_drops_oldest_entries_first() {
        let events = [user("first"), user("second"), user("third")];
        let header_len = HANDOFF_MARKER.len() + "intro".len() + 1;
        let budget_tokens = (header_len + "User: second\n".len() + "User: third\n".len()) / 4 + 1;
        let handoff = build_handoff("intro", &events, budget_tokens).unwrap();
        assert!(!handoff.contains("first"));
        assert!(handoff.contains("User: second\nUser: third"));
    }

    #[test]
    fn empty_history_has_no_handoff() {
        assert_eq!(build_handoff("intro", &[], HANDOFF_TOKEN_BUDGET), None);
    }

    #[test]
    fn tool_results_attach_to_their_call() {
        let events = [
            SessionEvent::ToolCall {
                call_id: "c".into(),
                kind: ToolKind::FileEdit,
                title: "src/a.rs".into(),
                input: serde_json::Value::Null,
            },
            SessionEvent::ToolResult {
                call_id: "c".into(),
                output: "ok".into(),
                is_error: false,
            },
        ];
        let handoff = build_handoff("intro", &events, HANDOFF_TOKEN_BUDGET).unwrap();
        assert!(handoff.ends_with("Edited file: src/a.rs -> result: ok"));
    }

    #[test]
    fn strip_recovers_the_user_text() {
        let context = build_handoff("intro", &[user("hi")], HANDOFF_TOKEN_BUDGET).unwrap();
        let wrapped = with_handoff(&context, "next\n\nUser message:\nquestion");
        assert_eq!(strip_handoff(&wrapped), "next\n\nUser message:\nquestion");
        assert_eq!(strip_handoff("plain"), "plain");
    }
}
