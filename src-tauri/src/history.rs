use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;

use crate::claude::truncate;

const MAX_ENTRIES: usize = 50;
const MAX_HITS: usize = 100;
const MAX_TITLE_CHARS: usize = 120;
const HEAD_BYTES: u64 = 64 * 1024;
const TAIL_BYTES: u64 = 128 * 1024;
const SNIPPET_PRE: usize = 40;
const SNIPPET_POST: usize = 80;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub snippet: Option<String>,
}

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

fn one_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&flat, MAX_TITLE_CHARS)
}

fn read_span(path: &Path, tail: bool, bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = if tail { len.saturating_sub(bytes) } else { 0 };
    file.seek(SeekFrom::Start(start)).ok()?;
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
    files.sort_by(|a, b| b.1.cmp(&a.1));
    files
}

fn recent_jsonl(dir: &Path) -> Vec<(PathBuf, i64)> {
    let mut files = list_jsonl(dir);
    files.truncate(MAX_ENTRIES);
    files
}

fn json_rows(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
}

fn str_field(row: &Value, key: &str) -> Option<String> {
    row.get(key).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(String::from)
}

fn claude_title(path: &Path) -> Option<String> {
    let mut custom = None;
    let mut ai = None;
    let mut first_prompt = None;
    let head = read_span(path, false, HEAD_BYTES).unwrap_or_default();
    let tail = read_span(path, true, TAIL_BYTES).unwrap_or_default();
    for row in json_rows(&head).chain(json_rows(&tail)) {
        match row.get("type").and_then(|t| t.as_str()) {
            Some("custom-title") => custom = str_field(&row, "customTitle").or(custom),
            Some("ai-title") => ai = str_field(&row, "aiTitle").or(ai),
            Some("user") if first_prompt.is_none() => first_prompt = crate::claude::user_text(&row),
            _ => {}
        }
    }
    custom.or(ai).or(first_prompt)
}

fn claude_history(cwd: &str) -> Vec<HistoryEntry> {
    let Some(home) = crate::claude::claude_home() else {
        return Vec::new();
    };
    let dir = home.join("projects").join(crate::claude::cwd_slug(cwd));
    recent_jsonl(&dir)
        .into_iter()
        .filter_map(|(path, updated_at)| {
            let title = claude_title(&path)?;
            let id = path.file_stem()?.to_str()?.to_string();
            Some(HistoryEntry { id, title: one_line(&title), updated_at })
        })
        .collect()
}

fn pi_dir_for(cwd: &str) -> Option<PathBuf> {
    let root = crate::pi::sessions_root()?;
    std::fs::read_dir(&root).ok()?.flatten().map(|e| e.path()).find(|dir| {
        let Some((first, _)) = recent_jsonl(dir).into_iter().next() else {
            return false;
        };
        let head = read_span(&first, false, 4096).unwrap_or_default();
        let header = json_rows(&head).next();
        header.and_then(|row| str_field(&row, "cwd")).is_some_and(|c| same_dir(&c, cwd))
    })
}

fn pi_entry(path: &Path, updated_at: i64) -> Option<HistoryEntry> {
    let head = read_span(path, false, HEAD_BYTES).unwrap_or_default();
    let tail = read_span(path, true, TAIL_BYTES).unwrap_or_default();
    let mut id = None;
    let mut name = None;
    let mut first_prompt = None;
    for row in json_rows(&head).chain(json_rows(&tail)) {
        match row.get("type").and_then(|t| t.as_str()) {
            Some("session") if id.is_none() => id = str_field(&row, "id"),
            Some("session_info") => name = str_field(&row, "name").or(name),
            Some("message") if first_prompt.is_none() => {
                let message = row.get("message");
                if message.and_then(|m| m.get("role")).and_then(|r| r.as_str()) == Some("user") {
                    first_prompt = message.and_then(|m| m.get("content")).and_then(crate::pi::user_text);
                }
            }
            _ => {}
        }
    }
    let title = name.or(first_prompt)?;
    Some(HistoryEntry { id: id?, title: one_line(&title), updated_at })
}

fn pi_history(cwd: &str) -> Vec<HistoryEntry> {
    let Some(dir) = pi_dir_for(cwd) else {
        return Vec::new();
    };
    recent_jsonl(&dir)
        .into_iter()
        .filter_map(|(path, updated_at)| pi_entry(&path, updated_at))
        .collect()
}

fn open_readonly(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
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
            let version: u32 = name.strip_prefix("state_")?.strip_suffix(".sqlite")?.parse().ok()?;
            Some((version, e.path()))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, path)| path)
}

fn codex_history(cwd: &str) -> Result<Vec<HistoryEntry>, String> {
    let Some(path) = codex_state_db() else {
        return Ok(Vec::new());
    };
    let conn = open_readonly(&path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, cwd, COALESCE(NULLIF(name, ''), NULLIF(title, ''), first_user_message), \
             COALESCE(updated_at_ms, updated_at * 1000) FROM threads \
             WHERE archived = 0 AND COALESCE(thread_source, 'user') = 'user' AND source IN ('cli', 'vscode') \
             ORDER BY 4 DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows
        .flatten()
        .filter(|(_, dir, title, _)| same_dir(dir, cwd) && title.as_deref().is_some_and(|t| !t.trim().is_empty()))
        .take(MAX_ENTRIES)
        .map(|(id, _, title, updated_at)| HistoryEntry { id, title: one_line(&title.unwrap_or_default()), updated_at })
        .collect())
}

fn opencode_history(cwd: &str) -> Result<Vec<HistoryEntry>, String> {
    let Some(path) = home().map(|h| h.join(".local").join("share").join("opencode").join("opencode.db")) else {
        return Ok(Vec::new());
    };
    if !path.exists() {
        return Ok(Vec::new());
    }
    let conn = open_readonly(&path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, directory, title, time_updated FROM session \
             WHERE parent_id IS NULL AND time_archived IS NULL ORDER BY time_updated DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows
        .flatten()
        .filter(|(_, dir, _, _)| same_dir(dir, cwd))
        .take(MAX_ENTRIES)
        .map(|(id, _, title, updated_at)| HistoryEntry { id, title: one_line(&title), updated_at })
        .collect())
}

fn kimi_entry(state: &Path, cwd: &str) -> Option<HistoryEntry> {
    let row: Value = serde_json::from_str(&std::fs::read_to_string(state).ok()?).ok()?;
    if row.get("archived").and_then(|a| a.as_bool()) == Some(true) || !same_dir(&str_field(&row, "cwd")?, cwd) {
        return None;
    }
    let title = str_field(&row, "title").or_else(|| str_field(&row, "lastPrompt"))?;
    let updated_at = row.get("updatedAt").and_then(|u| u.as_i64()).unwrap_or_else(|| modified_ms(state));
    Some(HistoryEntry { id: str_field(&row, "id")?, title: one_line(&title), updated_at })
}

fn kimi_history(cwd: &str) -> Vec<HistoryEntry> {
    let Some(root) = home().map(|h| h.join(".kimi-code").join("sessions")) else {
        return Vec::new();
    };
    let Ok(workspaces) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut entries: Vec<HistoryEntry> = workspaces
        .flatten()
        .filter_map(|w| std::fs::read_dir(w.path()).ok())
        .flat_map(|sessions| sessions.flatten())
        .filter_map(|s| kimi_entry(&s.path().join("state.json"), cwd))
        .collect();
    entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    entries.truncate(MAX_ENTRIES);
    entries
}

fn antigravity_history(cwd: &str) -> Vec<HistoryEntry> {
    let Some(home) = home() else { return Vec::new() };
    let path = home.join(".gemini").join("antigravity-cli").join("history.jsonl");
    let Ok(raw) = std::fs::read_to_string(&path) else { return Vec::new() };
    let mut by_conv: std::collections::HashMap<String, (String, i64)> = std::collections::HashMap::new();
    for row in json_rows(&raw) {
        let Some(workspace) = str_field(&row, "workspace") else { continue };
        if !same_dir(&workspace, cwd) { continue }
        let Some(id) = str_field(&row, "conversationId") else { continue };
        let Some(display) = str_field(&row, "display") else { continue };
        let ts = row.get("timestamp").and_then(|t| t.as_i64()).unwrap_or(0);
        let entry = by_conv.entry(id).or_insert_with(|| (display.clone(), ts));
        if ts > entry.1 { entry.1 = ts; }
    }
    let mut entries: Vec<HistoryEntry> = by_conv
        .into_iter()
        .map(|(id, (title, updated_at))| HistoryEntry { id, title: one_line(&title), updated_at })
        .collect();
    entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    entries.truncate(MAX_ENTRIES);
    entries
}

fn build_snippet(flat: &str, query_lower: &str) -> String {
    let flat_lower = flat.to_lowercase();
    let Some(byte_pos) = flat_lower.find(query_lower) else {
        return String::new();
    };
    let char_pos = flat_lower[..byte_pos].chars().count();
    let query_chars = query_lower.chars().count();
    let all_chars: Vec<char> = flat.chars().collect();
    let total = all_chars.len();
    let start = char_pos.saturating_sub(SNIPPET_PRE).min(total);
    let end = (char_pos + query_chars + SNIPPET_POST).min(total);
    let prefix = if start > 0 { "..." } else { "" };
    let suffix = if end < total { "..." } else { "" };
    let body: String = all_chars[start..end].iter().collect();
    format!("{prefix}{body}{suffix}")
}

fn content_match(text: &str, query_lower: &str) -> Option<String> {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !flat.to_lowercase().contains(query_lower) {
        return None;
    }
    Some(build_snippet(&flat, query_lower))
}

fn claude_search(cwd: &str, query_lower: &str) -> Vec<SearchHit> {
    let Some(home) = crate::claude::claude_home() else { return Vec::new() };
    let dir = home.join("projects").join(crate::claude::cwd_slug(cwd));
    list_jsonl(&dir)
        .into_iter()
        .filter_map(|(path, updated_at)| {
            let title = one_line(&claude_title(&path)?);
            let id = path.file_stem()?.to_str()?.to_string();
            if title.to_lowercase().contains(query_lower) {
                return Some(SearchHit { id, title, updated_at, snippet: None });
            }
            let raw = std::fs::read_to_string(&path).unwrap_or_default();
            let snippet: Option<String> = (|| {
                for row in json_rows(&raw) {
                    let text: Option<String> = match row.get("type").and_then(|t| t.as_str()) {
                        Some("user") => crate::claude::user_text(&row),
                        Some("assistant") => crate::claude::assistant_text(&row),
                        _ => None,
                    };
                    if let Some(t) = text {
                        if let Some(s) = content_match(&t, query_lower) {
                            return Some(s);
                        }
                    }
                }
                None
            })();
            snippet.map(|s| SearchHit { id, title, updated_at, snippet: Some(s) })
        })
        .take(MAX_HITS)
        .collect()
}

fn pi_search(cwd: &str, query_lower: &str) -> Vec<SearchHit> {
    let Some(dir) = pi_dir_for(cwd) else { return Vec::new() };
    list_jsonl(&dir)
        .into_iter()
        .filter_map(|(path, updated_at)| {
            let raw = std::fs::read_to_string(&path).unwrap_or_default();
            let mut id: Option<String> = None;
            let mut name: Option<String> = None;
            let mut first_prompt: Option<String> = None;
            for row in json_rows(&raw) {
                match row.get("type").and_then(|t| t.as_str()) {
                    Some("session") if id.is_none() => id = str_field(&row, "id"),
                    Some("session_info") => name = str_field(&row, "name").or(name),
                    Some("message") if first_prompt.is_none() => {
                        let msg = row.get("message");
                        if msg.and_then(|m| m.get("role")).and_then(|r| r.as_str()) == Some("user") {
                            first_prompt = msg.and_then(|m| m.get("content")).and_then(crate::pi::user_text);
                        }
                    }
                    _ => {}
                }
            }
            let title = one_line(&name.or(first_prompt)?);
            let entry_id = id?;
            if title.to_lowercase().contains(query_lower) {
                return Some(SearchHit { id: entry_id, title, updated_at, snippet: None });
            }
            let snippet: Option<String> = (|| {
                for row in json_rows(&raw) {
                    if row.get("type").and_then(|t| t.as_str()) != Some("message") { continue; }
                    let Some(msg) = row.get("message") else { continue };
                    let role = msg.get("role").and_then(|r| r.as_str());
                    let Some(content) = msg.get("content") else { continue };
                    let text: Option<String> = match role {
                        Some("user") => crate::pi::user_text(content),
                        Some("assistant") => {
                            let t = crate::pi::blocks_text(content, "text");
                            if t.trim().is_empty() { None } else { Some(t) }
                        }
                        _ => None,
                    };
                    if let Some(t) = text {
                        if let Some(s) = content_match(&t, query_lower) {
                            return Some(s);
                        }
                    }
                }
                None
            })();
            snippet.map(|s| SearchHit { id: entry_id, title, updated_at, snippet: Some(s) })
        })
        .take(MAX_HITS)
        .collect()
}

fn codex_search(cwd: &str, query_lower: &str) -> Result<Vec<SearchHit>, String> {
    let Some(path) = codex_state_db() else { return Ok(Vec::new()) };
    let conn = open_readonly(&path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, cwd, COALESCE(NULLIF(name, ''), NULLIF(title, ''), first_user_message), \
             COALESCE(updated_at_ms, updated_at * 1000), rollout_path FROM threads \
             WHERE archived = 0 AND COALESCE(thread_source, 'user') = 'user' AND source IN ('cli', 'vscode') \
             ORDER BY 4 DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<_> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    let mut hits = Vec::new();
    for (id, dir, title_opt, updated_at, rollout_path) in rows {
        if hits.len() >= MAX_HITS { break; }
        if !same_dir(&dir, cwd) { continue; }
        let Some(raw_title) = title_opt.filter(|t| !t.trim().is_empty()) else { continue };
        let title = one_line(&raw_title);
        if title.to_lowercase().contains(query_lower) {
            hits.push(SearchHit { id, title, updated_at, snippet: None });
            continue;
        }
        let Some(rp) = rollout_path else { continue };
        let raw = std::fs::read_to_string(&rp).unwrap_or_default();
        let snippet: Option<String> = (|| {
            for row in json_rows(&raw) {
                if row.get("type").and_then(|t| t.as_str()) != Some("response_item") { continue; }
                let Some(payload) = row.get("payload") else { continue };
                if payload.get("type").and_then(|t| t.as_str()) != Some("message") { continue; }
                let role = payload.get("role").and_then(|r| r.as_str());
                let Some(content) = payload.get("content").and_then(|c| c.as_array()) else { continue };
                for part in content {
                    let (part_type, text_key): (&str, &str) = match role {
                        Some("user") => ("input_text", "text"),
                        Some("assistant") => ("output_text", "text"),
                        _ => continue,
                    };
                    if part.get("type").and_then(|t| t.as_str()) != Some(part_type) { continue; }
                    let Some(text) = part.get(text_key).and_then(|t| t.as_str()) else { continue };
                    if role == Some("user") && text.starts_with('<') { continue; }
                    if let Some(s) = content_match(text, query_lower) {
                        return Some(s);
                    }
                }
            }
            None
        })();
        if let Some(s) = snippet {
            hits.push(SearchHit { id, title, updated_at, snippet: Some(s) });
        }
    }
    Ok(hits)
}

fn opencode_search(cwd: &str, query_lower: &str) -> Result<Vec<SearchHit>, String> {
    let Some(path) = home().map(|h| h.join(".local").join("share").join("opencode").join("opencode.db")) else {
        return Ok(Vec::new());
    };
    if !path.exists() { return Ok(Vec::new()); }
    let conn = open_readonly(&path)?;
    let mut sess_stmt = conn
        .prepare(
            "SELECT id, directory, title, time_updated FROM session \
             WHERE parent_id IS NULL AND time_archived IS NULL ORDER BY time_updated DESC",
        )
        .map_err(|e| e.to_string())?;
    let sessions: Vec<(String, String, String, i64)> = sess_stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|(_, dir, _, _)| same_dir(dir, cwd))
        .collect();
    let mut part_stmt = conn
        .prepare("SELECT p.data FROM part p WHERE p.session_id = ? AND p.data LIKE ?")
        .map_err(|e| e.to_string())?;
    let like_q = format!("%{query_lower}%");
    let mut hits = Vec::new();
    for (id, _, title, updated_at) in sessions {
        if hits.len() >= MAX_HITS { break; }
        let title = one_line(&title);
        if title.to_lowercase().contains(query_lower) {
            hits.push(SearchHit { id, title, updated_at, snippet: None });
            continue;
        }
        let snippet = part_stmt
            .query_map(rusqlite::params![id, like_q], |r| r.get::<_, String>(0))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|data_str| {
                let v: Value = serde_json::from_str(&data_str).ok()?;
                if v.get("type").and_then(|t| t.as_str()) != Some("text") { return None; }
                let text = v.get("text").and_then(|t| t.as_str())?;
                content_match(text, query_lower)
            });
        if let Some(s) = snippet {
            hits.push(SearchHit { id, title, updated_at, snippet: Some(s) });
        }
    }
    Ok(hits)
}

fn kimi_search(cwd: &str, query_lower: &str) -> Vec<SearchHit> {
    let Some(root) = home().map(|h| h.join(".kimi-code").join("sessions")) else {
        return Vec::new();
    };
    let Ok(workspaces) = std::fs::read_dir(&root) else { return Vec::new() };
    let mut hits: Vec<SearchHit> = workspaces
        .flatten()
        .filter_map(|w| std::fs::read_dir(w.path()).ok())
        .flat_map(|sessions| sessions.flatten())
        .filter_map(|s| {
            let entry = kimi_entry(&s.path().join("state.json"), cwd)?;
            if entry.title.to_lowercase().contains(query_lower) {
                Some(SearchHit { id: entry.id, title: entry.title, updated_at: entry.updated_at, snippet: None })
            } else {
                None
            }
        })
        .collect();
    hits.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    hits.truncate(MAX_HITS);
    hits
}

fn antigravity_search(cwd: &str, query_lower: &str) -> Vec<SearchHit> {
    let Some(home) = home() else { return Vec::new() };
    let path = home.join(".gemini").join("antigravity-cli").join("history.jsonl");
    let Ok(raw) = std::fs::read_to_string(&path) else { return Vec::new() };
    let mut by_conv: std::collections::HashMap<String, (String, i64)> = std::collections::HashMap::new();
    for row in json_rows(&raw) {
        let Some(workspace) = str_field(&row, "workspace") else { continue };
        if !same_dir(&workspace, cwd) { continue }
        let Some(id) = str_field(&row, "conversationId") else { continue };
        let Some(display) = str_field(&row, "display") else { continue };
        let ts = row.get("timestamp").and_then(|t| t.as_i64()).unwrap_or(0);
        let entry = by_conv.entry(id).or_insert_with(|| (display.clone(), ts));
        if ts > entry.1 { entry.1 = ts; }
    }
    let mut hits: Vec<SearchHit> = by_conv
        .into_iter()
        .filter_map(|(id, (title, updated_at))| {
            let title = one_line(&title);
            if title.to_lowercase().contains(query_lower) {
                Some(SearchHit { id, title, updated_at, snippet: None })
            } else {
                None
            }
        })
        .collect();
    hits.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    hits.truncate(MAX_HITS);
    hits
}

#[tauri::command]
pub async fn agent_history(agent: String, cwd: String, tile_id: Option<String>) -> Result<Vec<HistoryEntry>, String> {
    crate::blocking(move || {
        let current = tile_id.as_deref().and_then(crate::notes::bound_session);
        let mut entries = match agent.as_str() {
            "claude" => claude_history(&cwd),
            "pi" => pi_history(&cwd),
            "codex" => codex_history(&cwd)?,
            "opencode" => opencode_history(&cwd)?,
            "kimi" => kimi_history(&cwd),
            "antigravity" => antigravity_history(&cwd),
            other => return Err(format!("no history source for {other}")),
        };
        entries.retain(|e| Some(&e.id) != current.as_ref());
        entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(entries)
    })
    .await
}

#[tauri::command]
pub async fn agent_history_search(
    agent: String,
    cwd: String,
    query: String,
    tile_id: Option<String>,
) -> Result<Vec<SearchHit>, String> {
    crate::blocking(move || {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let current = tile_id.as_deref().and_then(crate::notes::bound_session);
        let mut hits = match agent.as_str() {
            "claude" => claude_search(&cwd, &q),
            "pi" => pi_search(&cwd, &q),
            "codex" => codex_search(&cwd, &q)?,
            "opencode" => opencode_search(&cwd, &q)?,
            "kimi" => kimi_search(&cwd, &q),
            "antigravity" => antigravity_search(&cwd, &q),
            other => return Err(format!("no history source for {other}")),
        };
        hits.retain(|h| Some(&h.id) != current.as_ref());
        hits.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        hits.truncate(MAX_HITS);
        Ok(hits)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn same_dir_ignores_verbatim_prefix_separators_and_case() {
        assert!(same_dir(r"\\?\C:\code\x", "c:/code/x/"));
        assert!(!same_dir(r"C:\code\x", r"C:\code\xy"));
    }

    #[test]
    fn one_line_flattens_whitespace() {
        assert_eq!(one_line("fix\n  the   bug\n"), "fix the bug");
    }

    #[test]
    fn snippet_at_start() {
        let s = build_snippet("hello world foo bar", "hello");
        assert!(!s.starts_with("..."), "should not have leading ellipsis");
        assert!(s.contains("hello"));
    }

    #[test]
    fn snippet_at_end() {
        let pre: String = "x ".repeat(50);
        let text = format!("{pre}needle");
        let s = build_snippet(&text, "needle");
        assert!(s.starts_with("..."), "should have leading ellipsis");
        assert!(s.ends_with("needle"), "should end at match");
    }

    #[test]
    fn snippet_in_middle() {
        let pre: String = "ab ".repeat(20);
        let post: String = " cd".repeat(30);
        let text = format!("{pre}needle{post}");
        let s = build_snippet(&text, "needle");
        assert!(s.starts_with("..."), "should have leading ellipsis");
        assert!(s.ends_with("..."), "should have trailing ellipsis");
        assert!(s.contains("needle"));
    }

    #[test]
    fn content_match_case_insensitive() {
        assert!(content_match("TEST with NEEDLE here", "needle").is_some());
    }

    #[test]
    fn content_match_multibyte() {
        let result = content_match("operacao ção test", "ção");
        assert!(result.is_some());
        assert!(result.unwrap().contains("ção"));
    }
}
