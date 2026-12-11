use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use chat_session::{HistoryEntry, Provider, SessionEvent, ToolKind, one_line_title};

const MAX_ENTRIES: usize = 50;
const MAX_LINE_BYTES: u64 = 16 * 1024 * 1024;

fn home() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
        .map(PathBuf::from)
}

fn same_dir(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        let p = p.strip_prefix(r"\\?\").unwrap_or(p).replace('\\', "/");
        let p = p.trim_end_matches('/').to_string();
        if cfg!(windows) { p.to_lowercase() } else { p }
    };
    norm(a) == norm(b)
}

fn open_readonly(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())
}

fn codex_state_db() -> Option<PathBuf> {
    let dir = std::env::var("CODEX_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| home().map(|h| h.join(".codex")))?;
    std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let version: u32 = name
                .strip_prefix("state_")?
                .strip_suffix(".sqlite")?
                .parse()
                .ok()?;
            Some((version, e.path()))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, path)| path)
}

fn rollout_lines(path: &Path) -> Option<impl Iterator<Item = String>> {
    let mut reader = BufReader::new(File::open(path).ok()?);
    Some(std::iter::from_fn(move || {
        loop {
            let mut line = Vec::new();
            let read = reader
                .by_ref()
                .take(MAX_LINE_BYTES + 1)
                .read_until(b'\n', &mut line)
                .ok()?;
            if read == 0 {
                return None;
            }
            if line.len() as u64 > MAX_LINE_BYTES {
                if line.last() != Some(&b'\n') {
                    loop {
                        let buf = reader.fill_buf().ok()?;
                        let end = buf.iter().position(|&byte| byte == b'\n');
                        let consumed = end.map_or(buf.len(), |index| index + 1);
                        reader.consume(consumed);
                        if end.is_some() || consumed == 0 {
                            break;
                        }
                    }
                }
                continue;
            }
            return Some(String::from_utf8_lossy(&line).into_owned());
        }
    }))
}

fn count_rollout_messages(path: &Path) -> usize {
    let Some(lines) = rollout_lines(path) else {
        return 0;
    };
    let mut count = 0usize;
    for line in lines {
        let Ok(row) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if row.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        let Some(payload) = row.get("payload") else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        match payload.get("role").and_then(Value::as_str) {
            Some("user") if user_message_text(payload).is_some() => count += 1,
            Some("assistant") if assistant_message_text(payload).is_some() => count += 1,
            _ => {}
        }
    }
    count
}

fn codex_history(cwd: &str) -> Result<Vec<HistoryEntry>, String> {
    let Some(path) = codex_state_db() else {
        return Ok(Vec::new());
    };
    let conn = open_readonly(&path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, cwd, COALESCE(NULLIF(name, ''), NULLIF(title, ''), first_user_message), \
             COALESCE(updated_at_ms, updated_at * 1000), rollout_path FROM threads \
             WHERE archived = 0 AND COALESCE(thread_source, 'user') = 'user' AND source IN ('cli', 'vscode') \
             ORDER BY 4 DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows
        .flatten()
        .filter(|(_, dir, title, _, _)| {
            same_dir(dir, cwd) && title.as_deref().is_some_and(|t| !t.trim().is_empty())
        })
        .take(MAX_ENTRIES)
        .map(|(id, _, title, updated_at, rollout_path)| {
            let message_count = rollout_path
                .as_deref()
                .map(Path::new)
                .map(count_rollout_messages)
                .unwrap_or(0);
            HistoryEntry {
                id,
                provider: Provider::Codex,
                title: one_line_title(&title.unwrap_or_default()),
                updated_at,
                message_count,
            }
        })
        .collect())
}

pub fn list_history(cwd: &Path) -> Vec<HistoryEntry> {
    codex_history(&cwd.to_string_lossy()).unwrap_or_default()
}

fn find_rollout(session_id: &str) -> Option<PathBuf> {
    let db = codex_state_db()?;
    let conn = open_readonly(&db).ok()?;
    let path: String = conn
        .query_row(
            "SELECT rollout_path FROM threads WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .ok()?;
    let candidate = PathBuf::from(path);
    candidate.exists().then_some(candidate)
}

fn collect_message_parts<'a>(payload: &'a Value, part_type: &str) -> Option<Vec<&'a str>> {
    let content = payload.get("content")?.as_array()?;
    Some(
        content
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some(part_type))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect(),
    )
}

fn join_non_empty<'a>(parts: impl Iterator<Item = &'a str>) -> Option<String> {
    let joined: Vec<&str> = parts
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    if joined.is_empty() {
        None
    } else {
        Some(joined.join("\n"))
    }
}

fn user_message_text(payload: &Value) -> Option<String> {
    let parts = collect_message_parts(payload, "input_text")?;
    join_non_empty(
        parts
            .into_iter()
            .filter(|text| !text.trim_start().starts_with('<')),
    )
}

fn assistant_message_text(payload: &Value) -> Option<String> {
    let parts = collect_message_parts(payload, "output_text")?;
    join_non_empty(parts.into_iter())
}

fn tool_kind(name: &str) -> ToolKind {
    match name {
        "shell" | "shell_command" | "exec" | "exec_command" | "local_shell" => ToolKind::Command,
        "apply_patch" | "edit_file" | "write_file" => ToolKind::FileEdit,
        "read_file" => ToolKind::FileRead,
        "grep" | "search" | "list_dir" => ToolKind::Search,
        "web_search" => ToolKind::Web,
        _ => ToolKind::Other(name.to_owned()),
    }
}

fn parse_tool_input(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(text)) => {
            serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.clone()))
        }
        Some(value) => value.clone(),
        None => Value::Null,
    }
}

fn value_to_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn reasoning_summary(payload: &Value) -> Option<String> {
    let summary = payload.get("summary")?.as_array()?;
    let parts: Vec<&str> = summary
        .iter()
        .filter_map(|item| {
            item.as_str()
                .or_else(|| item.get("text").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

pub fn parse_rollout(raw: &str) -> Vec<SessionEvent> {
    parse_rollout_lines(raw.lines().map(str::to_owned))
}

fn parse_rollout_lines(lines: impl Iterator<Item = String>) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    let mut next_message_index = 1usize;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(payload) = row.get("payload") else {
            continue;
        };

        match row.get("type").and_then(Value::as_str) {
            Some("session_meta") => {
                if let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("session_id"))
                    .and_then(Value::as_str)
                {
                    events.push(SessionEvent::SessionStarted {
                        provider_session_id: id.to_owned(),
                        model: None,
                    });
                }
            }
            Some("response_item") => match payload.get("type").and_then(Value::as_str) {
                Some("message") => match payload.get("role").and_then(Value::as_str) {
                    Some("user") => {
                        if let Some(text) = user_message_text(payload) {
                            events.push(SessionEvent::UserMessage {
                                text,
                                images: Vec::new(),
                            });
                        }
                    }
                    Some("assistant") => {
                        if let Some(text) = assistant_message_text(payload) {
                            let message_id = payload
                                .get("id")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or_else(|| {
                                    let id = format!("msg-{next_message_index}");
                                    next_message_index += 1;
                                    id
                                });
                            events.push(SessionEvent::AssistantMessage { message_id, text });
                        }
                    }
                    _ => {}
                },
                Some("reasoning") => {
                    if let Some(text) = reasoning_summary(payload) {
                        let message_id = payload
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                let id = format!("rs-{next_message_index}");
                                next_message_index += 1;
                                id
                            });
                        events.push(SessionEvent::Reasoning {
                            message_id,
                            text: Some(text),
                            tokens: None,
                        });
                    }
                }
                Some("function_call") => {
                    let name = payload.get("name").and_then(Value::as_str).unwrap_or("");
                    let call_id = value_to_string(payload.get("call_id"));
                    let input = parse_tool_input(payload.get("arguments"));
                    events.push(SessionEvent::ToolCall {
                        call_id,
                        kind: tool_kind(name),
                        title: name.to_owned(),
                        input,
                    });
                }
                Some("custom_tool_call") => {
                    let name = payload.get("name").and_then(Value::as_str).unwrap_or("");
                    let call_id = value_to_string(payload.get("call_id"));
                    let input = parse_tool_input(payload.get("input"));
                    events.push(SessionEvent::ToolCall {
                        call_id,
                        kind: tool_kind(name),
                        title: name.to_owned(),
                        input,
                    });
                }
                Some("function_call_output" | "custom_tool_call_output") => {
                    let call_id = value_to_string(payload.get("call_id"));
                    let output = value_to_string(payload.get("output"));
                    events.push(SessionEvent::ToolResult {
                        call_id,
                        output,
                        is_error: false,
                    });
                }
                _ => {}
            },
            Some("event_msg")
                if payload.get("type").and_then(Value::as_str) == Some("turn_aborted") =>
            {
                events.push(SessionEvent::TurnInterrupted);
            }
            _ => {}
        }
    }

    events
}

pub fn load_history_events(session_id: &str) -> Vec<SessionEvent> {
    let Some(path) = find_rollout(session_id) else {
        return Vec::new();
    };
    let Some(lines) = rollout_lines(&path) else {
        return Vec::new();
    };
    parse_rollout_lines(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_messages_before_the_old_tail_limit() {
        let path =
            std::env::temp_dir().join(format!("panorama-rollout-{}.jsonl", std::process::id()));
        let message = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"first"}]}}"#;
        std::fs::write(
            &path,
            format!(
                "{message}\n{}\n{message}\n",
                "x".repeat(MAX_LINE_BYTES as usize + 1)
            ),
        )
        .unwrap();
        let events = parse_rollout_lines(rollout_lines(&path).unwrap());
        assert_eq!(events.len(), 2);
        assert_eq!(count_rollout_messages(&path), 2);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn replays_codex_rollout_fixture() {
        let raw = include_str!("../tests/fixtures/rollout.jsonl");
        let events = parse_rollout(raw);
        assert_eq!(events.len(), 7);
        assert!(matches!(
            &events[0],
            SessionEvent::SessionStarted { provider_session_id, model: None }
                if provider_session_id == "codex-thread-1"
        ));
        assert!(matches!(
            &events[1],
            SessionEvent::UserMessage { text, .. } if text == "Check cargo status"
        ));
        assert!(matches!(
            &events[2],
            SessionEvent::Reasoning { message_id, text: Some(text), tokens: None }
                if message_id == "rs-1" && text == "Running cargo check"
        ));
        assert!(matches!(
            &events[3],
            SessionEvent::ToolCall { call_id, kind: ToolKind::Command, title, .. }
                if call_id == "call-1" && title == "exec"
        ));
        assert!(matches!(
            &events[4],
            SessionEvent::ToolResult { call_id, output, is_error: false }
                if call_id == "call-1" && output == "Finished dev profile"
        ));
        assert!(matches!(
            &events[5],
            SessionEvent::AssistantMessage { message_id, text }
                if message_id == "msg-1" && text == "Cargo check passed."
        ));
        assert!(matches!(&events[6], SessionEvent::TurnInterrupted));
    }
}
