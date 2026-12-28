use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;
use chat_session::{HistoryEntry, Provider, SessionEvent, one_line_title};

use crate::translate::Translator;

const MAX_ENTRIES: usize = 50;
const HEAD_BYTES: u64 = 64 * 1024;
const HISTORY_TAIL_BYTES: u64 = 128 * 1024;

const HARNESS_TAGS: [&str; 12] = [
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "system-reminder",
    "task-notification",
    "bash-input",
    "bash-stdout",
    "bash-stderr",
    "user-prompt-submit-hook",
];

fn transcript_rows(path: &Path) -> Option<impl Iterator<Item = Value>> {
    let mut reader = BufReader::new(File::open(path).ok()?);
    let mut line = Vec::new();
    Some(std::iter::from_fn(move || loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        if let Ok(row) = serde_json::from_str(String::from_utf8_lossy(&line).trim()) {
            return Some(row);
        }
    }))
}

fn claude_home() -> Option<PathBuf> {
    let home = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())?;
    Some(Path::new(&home).join(".claude"))
}

pub fn cwd_slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn find_transcript(session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    let projects = claude_home()?.join("projects");
    if let Some(cwd) = cwd {
        let direct = projects
            .join(cwd_slug(cwd))
            .join(format!("{session_id}.jsonl"));
        if direct.exists() {
            return Some(direct);
        }
    }
    for entry in std::fs::read_dir(&projects).ok()?.flatten() {
        let candidate = entry.path().join(format!("{session_id}.jsonl"));
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn drop_span(text: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after = &rest[start + open.len()..];
        match after.find(close) {
            Some(end) => rest = &after[end + close.len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines() {
        let blank = line.trim().is_empty();
        if blank
            && out
                .last()
                .map(|l: &&str| l.trim().is_empty())
                .unwrap_or(true)
        {
            continue;
        }
        out.push(line);
    }
    while out.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        out.pop();
    }
    out.join("\n")
}

fn strip_wrappers(text: &str) -> String {
    let mut out = text.to_string();
    for tag in HARNESS_TAGS {
        out = drop_span(&out, &format!("<{tag}>"), &format!("</{tag}>"));
    }
    out = drop_span(&out, "[Image #", "]");
    out = drop_span(&out, "[Image: source:", "]");
    collapse_blank_lines(out.trim())
}

fn flag(row: &Value, key: &str) -> bool {
    row.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn is_interrupt_notice(text: &str) -> bool {
    let t = text.trim();
    t.starts_with("[Request interrupted") && t.ends_with(']') && !t.contains('\n')
}

fn is_slash_command(text: &str) -> bool {
    let trimmed = text.trim();
    if !trimmed.starts_with('/') || trimmed.contains('\n') {
        return false;
    }
    trimmed.split_whitespace().count() <= 2
}

fn user_text(row: &Value) -> Option<String> {
    if flag(row, "isMeta")
        || flag(row, "isSidechain")
        || flag(row, "isCompactSummary")
        || flag(row, "isVisibleInTranscriptOnly")
    {
        return None;
    }
    let content = row.get("message")?.get("content")?;
    let raw = if let Some(s) = content.as_str() {
        s.to_string()
    } else {
        let parts = content.as_array()?;
        if parts
            .iter()
            .any(|p| p.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
        {
            return None;
        }
        parts
            .iter()
            .filter(|p| p.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let stripped = strip_wrappers(&raw);
    if stripped.is_empty() || is_slash_command(&stripped) || is_interrupt_notice(&stripped) {
        None
    } else {
        Some(stripped)
    }
}

fn assistant_text(row: &Value) -> Option<String> {
    let parts = row.get("message")?.get("content")?.as_array()?;
    let text: String = parts
        .iter()
        .filter(|p| p.get("type").and_then(|t| t.as_str()) == Some("text"))
        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_head(path: &Path, bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn read_tail_bytes(path: &Path, bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(bytes))).ok()?;
    let mut buf = Vec::new();
    file.take(bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn modified_ms(path: &Path) -> i64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn list_jsonl(dir: &Path) -> Vec<(PathBuf, i64)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, i64)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "jsonl"))
        .map(|p| {
            let at = modified_ms(&p);
            (p, at)
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.1));
    files
}

fn recent_jsonl(dir: &Path) -> Vec<(PathBuf, i64)> {
    let mut files = list_jsonl(dir);
    files.truncate(MAX_ENTRIES);
    files
}

fn json_rows(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
}

fn str_field(row: &Value, key: &str) -> Option<String> {
    row.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
}

fn claude_summary(path: &Path) -> Option<(String, usize)> {
    let mut custom = None;
    let mut ai = None;
    let mut first_prompt = None;
    let mut message_count = 0usize;
    let len = path.metadata().ok()?.len();
    let (head, tail) = if len <= HEAD_BYTES + HISTORY_TAIL_BYTES {
        (read_head(path, len).unwrap_or_default(), String::new())
    } else {
        (
            read_head(path, HEAD_BYTES).unwrap_or_default(),
            read_tail_bytes(path, HISTORY_TAIL_BYTES).unwrap_or_default(),
        )
    };
    for row in json_rows(&head).chain(json_rows(&tail)) {
        match row.get("type").and_then(|t| t.as_str()) {
            Some("custom-title") => custom = str_field(&row, "customTitle").or(custom),
            Some("ai-title") => ai = str_field(&row, "aiTitle").or(ai),
            Some("user") => {
                if let Some(text) = user_text(&row) {
                    message_count += 1;
                    if first_prompt.is_none() {
                        first_prompt = Some(text);
                    }
                }
            }
            Some("assistant") if assistant_text(&row).is_some() => message_count += 1,
            _ => {}
        }
    }
    Some((custom.or(ai).or(first_prompt)?, message_count))
}

fn claude_history(cwd: &str) -> Vec<HistoryEntry> {
    let Some(home) = claude_home() else {
        return Vec::new();
    };
    let dir = home.join("projects").join(cwd_slug(cwd));
    recent_jsonl(&dir)
        .into_iter()
        .filter_map(|(path, updated_at)| {
            let (title, message_count) = claude_summary(&path)?;
            let id = path.file_stem()?.to_str()?.to_string();
            Some(HistoryEntry {
                id,
                provider: Provider::Claude,
                title: one_line_title(&title),
                updated_at,
                message_count,
            })
        })
        .collect()
}

pub fn list_history(cwd: &Path) -> Vec<HistoryEntry> {
    claude_history(&cwd.to_string_lossy())
}

pub fn history_title(session_id: &str, cwd: &Path) -> Option<String> {
    let path = find_transcript(session_id, Some(&cwd.to_string_lossy()))?;
    claude_summary(&path).map(|(title, _)| one_line_title(&title))
}

pub fn parse_transcript(raw: &str) -> Vec<SessionEvent> {
    parse_rows(json_rows(raw))
}

fn parse_rows(rows: impl Iterator<Item = Value>) -> Vec<SessionEvent> {
    let mut translator = Translator::default();
    let mut events = Vec::new();
    for row in rows {
        if row.get("type").and_then(|t| t.as_str()) == Some("user") {
            if let Some(text) = user_text(&row) {
                events.push(SessionEvent::UserMessage {
                    text,
                    images: Vec::new(),
                });
                continue;
            }
            let translated = translator.translate_value(&row);
            if translated.is_empty()
                && row
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_str())
                    .is_some_and(is_interrupt_notice)
            {
                events.push(SessionEvent::TurnInterrupted);
            } else {
                events.extend(translated);
            }
            continue;
        }
        events.extend(translator.translate_value(&row));
    }
    events
}

pub fn load_history_events(session_id: &str, cwd: Option<&Path>) -> Vec<SessionEvent> {
    let cwd_owned = cwd.map(|p| p.to_string_lossy().into_owned());
    let Some(path) = find_transcript(session_id, cwd_owned.as_deref()) else {
        return Vec::new();
    };
    transcript_rows(&path).map(parse_rows).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use chat_session::ToolKind;

    use super::*;

    #[test]
    fn computes_cwd_slug_for_windows_path() {
        assert_eq!(
            cwd_slug(r"D:\work\app"),
            "D--work-app"
        );
        assert_eq!(
            cwd_slug(r"C:\Users\dev\my_app.v2"),
            "C--Users-dev-my-app-v2"
        );
    }

    #[test]
    fn replays_claude_transcript_fixture() {
        let raw = include_str!("../tests/fixtures/transcript.jsonl");
        let events = parse_transcript(raw);
        assert_eq!(events.len(), 6);
        assert!(matches!(
            &events[0],
            SessionEvent::UserMessage { text, .. } if text == "List the files in src"
        ));
        assert!(matches!(
            &events[1],
            SessionEvent::AssistantMessage { message_id, text }
                if message_id == "msg-1" && text == "Checking src now."
        ));
        assert!(matches!(
            &events[2],
            SessionEvent::ToolCall { call_id, kind: ToolKind::Search, title, .. }
                if call_id == "toolu-1" && title == "Glob"
        ));
        assert!(matches!(
            &events[3],
            SessionEvent::ToolResult { call_id, output, is_error: false }
                if call_id == "toolu-1" && output == "src/main.rs\nsrc/lib.rs"
        ));
        assert!(matches!(
            &events[4],
            SessionEvent::AssistantMessage { message_id, text }
                if message_id == "msg-2" && text == "Found main.rs and lib.rs."
        ));
        assert!(matches!(&events[5], SessionEvent::TurnInterrupted));
    }

    #[test]
    fn reads_messages_from_before_a_compaction_in_a_large_transcript() {
        let path = std::env::temp_dir().join(format!("panorama-claude-large-{}.jsonl", std::process::id()));
        let rows = [
            r#"{"type":"user","message":{"content":"first"}}"#.to_string(),
            format!(r#"{{"type":"attachment","data":"{}"}}"#, "x".repeat(1024 * 1024)),
            r#"{"type":"system","subtype":"compact_boundary"}"#.to_string(),
            r#"{"type":"user","message":{"content":"last"}}"#.to_string(),
        ];
        std::fs::write(&path, rows.join("\n")).unwrap();
        let events = transcript_rows(&path).map(parse_rows).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            events.as_slice(),
            [SessionEvent::UserMessage { text: first, .. }, SessionEvent::Compacted { .. }, SessionEvent::UserMessage { text: last, .. }]
                if first == "first" && last == "last"
        ));
    }

    #[test]
    fn summary_does_not_double_count_midsize_transcript() {
        let dir =
            std::env::temp_dir().join(format!("panorama-claude-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("midsize.jsonl");
        let padding = "x".repeat(4000);
        let mut content = String::new();
        for i in 0..20 {
            content.push_str(&format!(
                "{{\"type\":\"user\",\"message\":{{\"content\":\"prompt {i} {padding}\"}}}}\n"
            ));
        }
        assert!(content.len() as u64 > HEAD_BYTES);
        assert!((content.len() as u64) < HEAD_BYTES + HISTORY_TAIL_BYTES);
        std::fs::write(&path, &content).unwrap();

        let summary = claude_summary(&path);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();

        let (_, count) = summary.unwrap();
        assert_eq!(count, 20);
    }
}
