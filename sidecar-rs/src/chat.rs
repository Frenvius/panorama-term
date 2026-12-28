use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::chat_refs::{text_file_refs, text_files, IMAGE_EXTS};

pub const SEND_FILE_TOOL: &str = "SendUserFile";
const FILE_MAX_BYTES: u64 = 20 * 1024 * 1024;

const INITIAL_ITEMS: usize = 300;
const TEXT_CAP: usize = 8000;
const SUMMARY_CAP: usize = 160;
const OUTPUT_CAP: usize = 1500;
const IMAGE_CHUNK: usize = 512 * 1024;
const SUMMARY_KEYS: &[&str] = &["command", "file_path", "path", "pattern", "url", "query", "description", "prompt"];

pub struct ChatChunk {
    pub items: Vec<Value>,
    pub offset: u64,
    pub older: Option<u64>,
}

pub struct ChatPage {
    pub items: Vec<Value>,
    pub older: Option<u64>,
}

pub fn clip(text: &str, cap: usize) -> String {
    if text.chars().count() <= cap {
        return text.to_string();
    }
    let cut: String = text.chars().take(cap - 3).collect();
    format!("{cut}...")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tag_value<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{tag}>"))? + start;
    Some(text[start..end].trim())
}

fn user_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Some(name) = tag_value(trimmed, "command-name") {
        let args = tag_value(trimmed, "command-args").unwrap_or_default();
        return Some(format!("{name} {args}").trim().to_string());
    }
    if trimmed.is_empty() || trimmed.starts_with('<') {
        return None;
    }
    Some(clip(trimmed, TEXT_CAP))
}

fn primary_input(input: &Value) -> Option<&str> {
    SUMMARY_KEYS.iter().find_map(|k| input.get(*k).and_then(|v| v.as_str()))
}

pub fn tool_summary(input: &Value) -> String {
    primary_input(input)
        .map(|s| clip(&one_line(s), SUMMARY_CAP))
        .unwrap_or_default()
}

fn tool_detail(input: &Value) -> String {
    primary_input(input)
        .map(|s| clip(s.trim(), OUTPUT_CAP))
        .unwrap_or_default()
}

fn result_text(content: &Value) -> String {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(list) => list
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    clip(text.trim(), OUTPUT_CAP)
}

fn is_base64_image(block: &Value) -> bool {
    block["type"] == "image" && block["source"]["type"] == "base64"
}

fn result_images(key: &str, content: &Value) -> Vec<String> {
    content
        .as_array()
        .map(|list| {
            list.iter()
                .enumerate()
                .filter(|(_, b)| is_base64_image(b))
                .map(|(j, _)| format!("{key}:{j}"))
                .collect()
        })
        .unwrap_or_default()
}

fn codex_text(content: &Value) -> String {
    content
        .as_array()
        .map(|list| list.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

fn codex_cmd(item: &Value) -> String {
    if let Some(cmd) = item["parsed_cmd"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|c| c["cmd"].as_str())
    {
        return cmd.to_string();
    }
    if let Some(arr) = item["command"].as_array() {
        let parts: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
        if parts.len() >= 3 && matches!(parts[1], "-Command" | "-c" | "/C") {
            return parts.last().copied().unwrap_or_default().to_string();
        }
        return parts.join(" ");
    }
    item["command"].as_str().unwrap_or_default().to_string()
}

struct ToolPair<'a> {
    id: &'a str,
    name: &'a str,
    summary: String,
    detail: String,
    is_error: bool,
    output: String,
}

fn tool_pair(p: ToolPair<'_>) -> Vec<Value> {
    let ToolPair { id, name, summary, detail, is_error, output } = p;
    vec![
        json!({ "id": format!("{id}:call"), "kind": "tool", "toolUseId": id, "name": name, "summary": summary, "detail": detail }),
        json!({ "id": format!("{id}:res"), "kind": "toolResult", "toolUseId": id, "isError": is_error, "output": output }),
    ]
}

fn codex_item_completed(item: &Value) -> Vec<Value> {
    let id = item["id"].as_str().unwrap_or_default();
    match item["type"].as_str() {
        Some("UserMessage") => user_text(&codex_text(&item["content"]))
            .map(|text| vec![json!({ "id": id, "kind": "user", "text": text })])
            .unwrap_or_default(),
        Some("AgentMessage") => {
            let text = codex_text(&item["content"]);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![json!({ "id": id, "kind": "assistant", "text": clip(trimmed, TEXT_CAP) })]
            }
        }
        Some("CommandExecution") => {
            let cmd = codex_cmd(item);
            let summary = clip(&one_line(&cmd), SUMMARY_CAP);
            let detail = clip(cmd.trim(), OUTPUT_CAP);
            let output = clip(item["aggregated_output"].as_str().unwrap_or_default().trim(), OUTPUT_CAP);
            let is_error = item["status"].as_str() == Some("failed")
                || item["exit_code"].as_i64().is_some_and(|c| c != 0);
            tool_pair(ToolPair { id, name: "Bash", summary, detail, is_error, output })
        }
        Some("FileChange") => {
            let (paths, diffs): (Vec<&str>, Vec<&str>) = item["changes"]
                .as_object()
                .map(|obj| {
                    let paths = obj.keys().map(String::as_str).collect();
                    let diffs = obj.values().filter_map(|v| v["unified_diff"].as_str()).collect();
                    (paths, diffs)
                })
                .unwrap_or_default();
            let summary = clip(&one_line(&paths.join(", ")), SUMMARY_CAP);
            let detail = clip(&paths.join("\n"), OUTPUT_CAP);
            let output = clip(diffs.join("\n").trim(), OUTPUT_CAP);
            let is_error = item["status"].as_str() == Some("failed");
            tool_pair(ToolPair { id, name: "Edit", summary, detail, is_error, output })
        }
        Some("McpToolCall") => {
            let name = item["tool"].as_str().unwrap_or("mcp");
            let summary = tool_summary(&item["arguments"]);
            let detail = tool_detail(&item["arguments"]);
            let output = result_text(&item["result"]["content"]);
            let is_error = item["status"].as_str() == Some("failed") || !item["error"].is_null();
            tool_pair(ToolPair { id, name, summary, detail, is_error, output })
        }
        Some("CollabAgentToolCall") => {
            let name = item["tool"].as_str().unwrap_or("agent");
            let prompt = item["prompt"].as_str().unwrap_or_default();
            let summary = clip(&one_line(prompt), SUMMARY_CAP);
            let detail = clip(prompt.trim(), OUTPUT_CAP);
            let is_error = item["status"].as_str() == Some("failed");
            tool_pair(ToolPair { id, name, summary, detail, is_error, output: String::new() })
        }
        Some("ImageView") => {
            let path = item["path"].as_str().unwrap_or_default();
            tool_pair(ToolPair {
                id,
                name: "Read",
                summary: clip(&one_line(path), SUMMARY_CAP),
                detail: clip(path, OUTPUT_CAP),
                is_error: false,
                output: String::new(),
            })
        }
        Some("Extension") => {
            let kind = item["kind"].as_str().unwrap_or("extension");
            let name = match kind {
                "web.search" => "WebSearch",
                "image_gen.generation" => "ImageGen",
                _ => kind,
            };
            let arg = item["query"]
                .as_str()
                .or_else(|| item["revisedPrompt"].as_str())
                .or_else(|| item["savedPath"].as_str())
                .unwrap_or_default();
            let output = item["savedPath"].as_str().unwrap_or_default();
            let is_error = item["status"].as_str() == Some("failed");
            tool_pair(ToolPair {
                id,
                name,
                summary: clip(&one_line(arg), SUMMARY_CAP),
                detail: clip(arg.trim(), OUTPUT_CAP),
                is_error,
                output: clip(output, OUTPUT_CAP),
            })
        }
        _ => Vec::new(),
    }
}

fn codex_entry_items(entry: &Value) -> Vec<Value> {
    if entry["type"].as_str() != Some("event_msg") {
        return Vec::new();
    }
    let payload = &entry["payload"];
    let fallback_id = entry["ordinal"]
        .as_u64()
        .map(|n| n.to_string())
        .or_else(|| entry["timestamp"].as_str().map(str::to_string))
        .unwrap_or_default();
    match payload["type"].as_str() {
        Some("user_message") => payload["message"]
            .as_str()
            .and_then(user_text)
            .map(|text| vec![json!({ "id": format!("u:{fallback_id}"), "kind": "user", "text": text })])
            .unwrap_or_default(),
        Some("agent_message") => payload["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|text| vec![json!({ "id": format!("a:{fallback_id}"), "kind": "assistant", "text": clip(text, TEXT_CAP) })])
            .unwrap_or_default(),
        Some("item_completed") => codex_item_completed(&payload["item"]),
        _ => Vec::new(),
    }
}

fn entry_items(entry: &Value) -> Vec<Value> {
    if entry.get("payload").is_some_and(|p| p.is_object()) {
        return codex_entry_items(entry);
    }
    if entry["isSidechain"].as_bool() == Some(true)
        || entry["isMeta"].as_bool() == Some(true)
        || entry["isCompactSummary"].as_bool() == Some(true)
    {
        return Vec::new();
    }
    let id = entry["uuid"].as_str().unwrap_or_default();
    if entry["type"] == "system" && entry["subtype"] == "compact_boundary" {
        return vec![json!({ "id": id, "kind": "notice", "text": "Conversation compacted" })];
    }
    let content = &entry["message"]["content"];
    let blocks: Vec<Value> = match content {
        Value::String(s) => vec![json!({ "type": "text", "text": s })],
        Value::Array(list) => list.clone(),
        _ => return Vec::new(),
    };
    let role = entry["type"].as_str().unwrap_or_default();
    blocks
        .iter()
        .enumerate()
        .filter_map(|(i, block)| {
            let key = format!("{id}:{i}");
            match (role, block["type"].as_str()?) {
                ("user", "text") => {
                    let text = user_text(block["text"].as_str()?)?;
                    Some(json!({ "id": key, "kind": "user", "text": text, "parent": entry["parentUuid"] }))
                }
                ("user", "image") => is_base64_image(block).then(|| json!({ "id": key, "kind": "image", "ref": key })),
                ("user", "tool_result") => Some(json!({
                    "id": key,
                    "kind": "toolResult",
                    "toolUseId": block["tool_use_id"],
                    "isError": block["is_error"].as_bool().unwrap_or(false),
                    "output": result_text(&block["content"]),
                    "images": result_images(&key, &block["content"]),
                })),
                ("assistant", "text") => {
                    let text = block["text"].as_str()?.trim();
                    if text.is_empty() {
                        return None;
                    }
                    let cwd = Path::new(entry["cwd"].as_str().unwrap_or("."));
                    let mut item = json!({ "id": key, "kind": "assistant", "text": clip(text, TEXT_CAP) });
                    let (files, _) = text_file_refs(text, cwd, &key);
                    if !files.is_empty() {
                        item["files"] = Value::Array(files);
                    }
                    Some(item)
                }
                ("assistant", "tool_use") if block["name"] == SEND_FILE_TOOL => {
                    let cwd = Path::new(entry["cwd"].as_str().unwrap_or("."));
                    let sent = sent_files(&block["input"], cwd, &key);
                    Some(json!({
                        "id": key,
                        "kind": "tool",
                        "toolUseId": block["id"],
                        "name": block["name"],
                        "summary": sent.summary,
                        "detail": tool_detail(&block["input"]),
                        "files": sent.files,
                    }))
                }
                ("assistant", "tool_use") => Some(json!({
                    "id": key,
                    "kind": "tool",
                    "toolUseId": block["id"],
                    "name": block["name"],
                    "summary": tool_summary(&block["input"]),
                    "detail": tool_detail(&block["input"]),
                })),
                _ => None,
            }
        })
        .collect()
}

pub fn parse_lines(raw: &str) -> Vec<Value> {
    raw.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .flat_map(|entry| entry_items(&entry))
        .collect()
}

const TAIL_WINDOW: u64 = 4 * 1024 * 1024;

fn read_from(file: &mut std::fs::File, start: u64) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

fn line_end(buf: &[u8]) -> usize {
    buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1)
}

pub fn read_chunk(path: &Path, offset: Option<u64>) -> std::io::Result<ChatChunk> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if let Some(start) = offset.filter(|o| *o <= len) {
        let buf = read_from(&mut file, start)?;
        let complete = line_end(&buf);
        return Ok(ChatChunk {
            items: parse_lines(&String::from_utf8_lossy(&buf[..complete])),
            offset: start + complete as u64,
            older: None,
        });
    }

    let end = complete_end(&mut file, len)?;
    let page = page_before(&mut file, end)?;
    Ok(ChatChunk { items: page.items, offset: end, older: page.older })
}

pub fn read_older(path: &Path, before: u64) -> std::io::Result<ChatPage> {
    let mut file = std::fs::File::open(path)?;
    let end = before.min(file.metadata()?.len());
    page_before(&mut file, end)
}

fn read_range(file: &mut std::fs::File, start: u64, end: u64) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(end - start).read_to_end(&mut buf)?;
    Ok(buf)
}

fn complete_end(file: &mut std::fs::File, len: u64) -> std::io::Result<u64> {
    let mut window = TAIL_WINDOW;
    loop {
        let from = len.saturating_sub(window);
        let complete = line_end(&read_range(file, from, len)?);
        if complete > 0 || from == 0 {
            return Ok(from + complete as u64);
        }
        window = window.saturating_mul(4);
    }
}

// `end` and the returned `older` are always line starts, so pages never split or repeat a line.
fn page_before(file: &mut std::fs::File, end: u64) -> std::io::Result<ChatPage> {
    let mut window = TAIL_WINDOW;
    loop {
        let from = end.saturating_sub(window);
        let buf = read_range(file, from, end)?;
        let skip = if from == 0 { 0 } else { buf.iter().position(|b| *b == b'\n').map_or(buf.len(), |i| i + 1) };
        let mut start = buf.len();
        let mut count = 0;
        let mut lines = Vec::new();
        for line in buf[skip..].split_inclusive(|b| *b == b'\n').rev() {
            let items = parse_lines(&String::from_utf8_lossy(line));
            start -= line.len();
            count += items.len();
            lines.push(items);
            if count >= INITIAL_ITEMS {
                break;
            }
        }
        if count >= INITIAL_ITEMS || from == 0 {
            let at = from + start as u64;
            return Ok(ChatPage {
                items: lines.into_iter().rev().flatten().collect(),
                older: (at > 0).then_some(at),
            });
        }
        window = window.saturating_mul(4);
    }
}

struct CachedImage {
    key: String,
    mime: String,
    data: Arc<String>,
}

static IMAGE_CACHE: Mutex<Option<CachedImage>> = Mutex::new(None);

fn find_image(path: &Path, image_ref: &str) -> Result<(String, String), String> {
    let mut parts = image_ref.split(':');
    let uuid = parts.next().filter(|u| !u.is_empty()).ok_or("bad image ref")?;
    let indexes: Vec<usize> = parts.map(|p| p.parse().map_err(|_| "bad image ref")).collect::<Result<_, _>>()?;
    let (&block_index, nested) = indexes.split_first().ok_or("bad image ref")?;
    let entry = find_entry(path, uuid)?;
    let mut block = &entry["message"]["content"][block_index];
    if let Some(&j) = nested.first() {
        block = &block["content"][j];
    }
    if !is_base64_image(block) {
        return Err("image not found in transcript".into());
    }
    let source = &block["source"];
    let mime = source["media_type"].as_str().unwrap_or("image/png").to_string();
    let data = source["data"].as_str().unwrap_or_default().to_string();
    Ok((mime, data))
}

pub fn image_chunk(path: &Path, image_ref: &str, offset: usize) -> Result<Value, String> {
    if let Some((uuid, block, file)) = parse_sent_ref(image_ref) {
        let file_path = find_sent_file(path, uuid, block, file)?;
        return image_file_chunk(&file_path, offset);
    }
    let key = format!("{}|{image_ref}", path.display());
    cached_chunk(key, offset, || find_image(path, image_ref))
}

pub fn image_file_chunk(path: &Path, offset: usize) -> Result<Value, String> {
    let key = format!("file|{}", path.display());
    cached_chunk(key, offset, || load_file(path))
}

fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

fn file_mime(path: &Path) -> &'static str {
    match extension(path).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("txt" | "md" | "log") => "text/plain",
        Some("json") => "application/json",
        Some("html") => "text/html",
        Some("csv") => "text/csv",
        Some("zip") => "application/zip",
        Some("mp4") => "video/mp4",
        Some("mp3") => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

pub struct SentFiles {
    pub files: Value,
    pub entries: Vec<(String, PathBuf)>,
    pub summary: String,
}

fn resolve_sent_path(raw: &str, cwd: &Path) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) }
}

fn sent_file_path(input: &Value, index: usize, cwd: &Path) -> Option<PathBuf> {
    input["files"].get(index)?.as_str().map(|raw| resolve_sent_path(raw, cwd))
}

pub fn sent_files(input: &Value, cwd: &Path, ref_prefix: &str) -> SentFiles {
    let entries: Vec<(String, PathBuf)> = input["files"]
        .as_array()
        .map(|list| {
            (0..list.len())
                .filter_map(|n| sent_file_path(input, n, cwd).map(|p| (format!("{ref_prefix}:f{n}"), p)))
                .collect()
        })
        .unwrap_or_default();
    let files: Vec<Value> = entries
        .iter()
        .map(|(file_ref, path)| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let image = extension(path).is_some_and(|e| IMAGE_EXTS.contains(&e.as_str()));
            json!({ "ref": file_ref, "name": name, "image": image })
        })
        .collect();
    let caption = input["caption"].as_str().map(one_line).filter(|c| !c.is_empty());
    let summary = match (caption, files.as_slice()) {
        (Some(caption), _) => clip(&caption, SUMMARY_CAP),
        (None, [only]) => only["name"].as_str().unwrap_or_default().to_string(),
        (None, []) => String::new(),
        (None, many) => format!("{} files", many.len()),
    };
    SentFiles { files: Value::Array(files), entries, summary }
}

fn parse_sent_ref(image_ref: &str) -> Option<(&str, usize, usize)> {
    let mut parts = image_ref.split(':');
    let uuid = parts.next().filter(|u| !u.is_empty())?;
    let block = parts.next()?.parse().ok()?;
    let file = parts.next()?.strip_prefix('f')?.parse().ok()?;
    parts.next().is_none().then_some((uuid, block, file))
}

fn find_entry(path: &Path, uuid: &str) -> Result<Value, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let needle = format!("\"uuid\":\"{uuid}\"");
    raw.lines()
        .filter(|line| line.contains(&needle))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|entry| entry["uuid"] == uuid)
        .ok_or_else(|| "image not found in transcript".to_string())
}

fn find_sent_file(path: &Path, uuid: &str, block_index: usize, file_index: usize) -> Result<PathBuf, String> {
    let entry = find_entry(path, uuid)?;
    let block = &entry["message"]["content"][block_index];
    let cwd = Path::new(entry["cwd"].as_str().unwrap_or("."));
    let found = if block["type"] == "tool_use" && block["name"] == SEND_FILE_TOOL {
        sent_file_path(&block["input"], file_index, cwd)
    } else if entry["type"] == "assistant" && block["type"] == "text" {
        let text = block["text"].as_str().unwrap_or_default().trim();
        text_files(text, cwd).into_iter().nth(file_index).map(|f| f.path)
    } else {
        None
    };
    found.ok_or_else(|| "file not found in transcript".to_string())
}

fn load_file(path: &Path) -> Result<(String, String), String> {
    use base64::Engine as _;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        return Err("not a file".into());
    }
    if meta.len() > FILE_MAX_BYTES {
        return Err("file too large".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok((file_mime(path).to_string(), base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn cached_chunk(
    key: String,
    offset: usize,
    load: impl FnOnce() -> Result<(String, String), String>,
) -> Result<Value, String> {
    let mut cache = IMAGE_CACHE.lock().map_err(|e| e.to_string())?;
    if cache.as_ref().is_none_or(|c| c.key != key) {
        let (mime, data) = load()?;
        *cache = Some(CachedImage { key, mime, data: Arc::new(data) });
    }
    let cached = cache.as_ref().ok_or("image not found")?;
    let total = cached.data.len();
    let start = offset.min(total);
    let end = (start + IMAGE_CHUNK).min(total);
    Ok(json!({ "mime": cached.mime, "data": &cached.data[start..end], "offset": start, "total": total }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_user_assistant_and_tools() {
        let raw = [
            r#"{"type":"user","uuid":"u1","message":{"content":"fix the bug"}}"#,
            r#"{"type":"assistant","uuid":"a1","message":{"content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"On it"}]}}"#,
            r#"{"type":"assistant","uuid":"a2","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"git  status"}}]}}"#,
            r#"{"type":"user","uuid":"u2","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"fatal: not a repo\n"}]}]}}"#,
        ]
        .join("\n");
        let items = parse_lines(&raw);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0]["text"], "fix the bug");
        assert_eq!(items[1]["kind"], "assistant");
        assert_eq!(items[2]["summary"], "git status");
        assert_eq!(items[2]["detail"], "git  status");
        assert_eq!(items[3]["isError"], true);
        assert_eq!(items[3]["output"], "fatal: not a repo");
    }

    #[test]
    fn maps_and_serves_pasted_and_tool_images() {
        let raw = [
            r#"{"type":"user","uuid":"u1","message":{"content":[{"type":"text","text":"look [Image #1]"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}}]}}"#,
            r#"{"type":"user","uuid":"u2","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"Read image file"},{"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":"WFla"}}]}]}}"#,
        ]
        .join("
");
        let items = parse_lines(&raw);
        assert_eq!(items[1]["kind"], "image");
        assert_eq!(items[1]["ref"], "u1:1");
        assert_eq!(items[2]["images"], json!(["u2:0:1"]));
        let path = std::env::temp_dir().join(format!("chat-image-test-{}.jsonl", std::process::id()));
        std::fs::write(&path, &raw).unwrap();
        let pasted = image_chunk(&path, "u1:1", 0).unwrap();
        assert_eq!(pasted, json!({ "mime": "image/png", "data": "QUJD", "offset": 0, "total": 4 }));
        let read = image_chunk(&path, "u2:0:1", 2).unwrap();
        assert_eq!(read["data"], "la");
        assert!(image_chunk(&path, "u2:0:0", 0).is_err());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn maps_and_serves_sent_files() {
        let dir = std::env::temp_dir().join(format!("chat-sent-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), "ABC").unwrap();
        std::fs::write(dir.join("notes.txt"), "hi").unwrap();
        let abs = dir.join("a.png").to_string_lossy().replace('\\', "\\\\");
        let cwd = dir.to_string_lossy().replace('\\', "\\\\");
        let raw = [
            format!(r#"{{"type":"assistant","uuid":"a1","cwd":"{cwd}","message":{{"content":[{{"type":"text","text":"x"}},{{"type":"tool_use","id":"t1","name":"SendUserFile","input":{{"files":["{abs}","notes.txt"],"caption":"here  you go"}}}},{{"type":"tool_use","id":"t2","name":"Bash","input":{{"command":"ls"}}}}]}}}}"#),
            format!(r#"{{"type":"assistant","uuid":"a2","cwd":"{cwd}","message":{{"content":[{{"type":"tool_use","id":"t3","name":"SendUserFile","input":{{"files":["{abs}","notes.txt"]}}}}]}}}}"#),
        ]
        .join("\n");
        let items = parse_lines(&raw);
        assert_eq!(items[1]["summary"], "here you go");
        assert_eq!(
            items[1]["files"],
            json!([
                { "ref": "a1:1:f0", "name": "a.png", "image": true },
                { "ref": "a1:1:f1", "name": "notes.txt", "image": false },
            ])
        );
        assert!(items[2].get("files").is_none());
        assert_eq!(items[3]["summary"], "2 files");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, &raw).unwrap();
        let png = image_chunk(&path, "a1:1:f0", 0).unwrap();
        assert_eq!(png, json!({ "mime": "image/png", "data": "QUJD", "offset": 0, "total": 4 }));
        let txt = image_chunk(&path, "a1:1:f1", 0).unwrap();
        assert_eq!(txt["mime"], "text/plain");
        assert!(image_chunk(&path, "a1:2:f0", 0).is_err());
        assert!(image_chunk(&path, "a1:0:f0", 0).is_err());
        assert!(image_chunk(&path, "a1:1:f2", 0).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn assistant_text_files_are_listed_and_served() {
        let dir = std::env::temp_dir().join(format!("chat-text-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.png"), "ABC").unwrap();
        let abs = dir.join("a.png").to_string_lossy().into_owned();
        let sub = dir.join("sub").to_string_lossy().into_owned();
        let cwd = dir.to_string_lossy().replace('\\', "\\\\");
        let text = format!("look ![s]({abs}) and [d]({sub})");
        let raw = format!(
            r#"{{"type":"assistant","uuid":"b1","cwd":"{cwd}","message":{{"content":[{{"type":"text","text":"plain"}},{{"type":"text","text":"{}"}}]}}}}"#,
            text.replace('\\', "\\\\")
        );
        let items = parse_lines(&raw);
        assert!(items[0].get("files").is_none());
        assert_eq!(items[1]["files"][0]["ref"], "b1:1:f0");
        assert_eq!(items[1]["files"][0]["image"], true);
        assert_eq!(items[1]["files"][1]["ref"], "b1:1:f1");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, &raw).unwrap();
        let png = image_chunk(&path, "b1:1:f0", 0).unwrap();
        assert_eq!(png["mime"], "image/png");
        assert!(image_chunk(&path, "b1:1:f1", 0).is_err());
        assert!(image_chunk(&path, "b1:1:f2", 0).is_err());
        assert!(image_chunk(&path, "b1:0:f0", 0).is_err());
        assert!(image_chunk(&path, "b1:5:f0", 0).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mime_falls_back_to_octet_stream_and_big_files_are_refused() {
        assert_eq!(file_mime(Path::new("x.bin")), "application/octet-stream");
        assert_eq!(file_mime(Path::new("x.JPG")), "image/jpeg");
        let path = std::env::temp_dir().join(format!("chat-big-test-{}.bin", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(FILE_MAX_BYTES + 1).unwrap();
        assert_eq!(image_file_chunk(&path, 0).unwrap_err(), "file too large");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn user_items_carry_parent_for_rewound_prompts() {
        let raw = [
            r#"{"type":"user","uuid":"u1","parentUuid":"p0","message":{"content":"commit"}}"#,
            r#"{"type":"user","uuid":"u2","parentUuid":"p0","message":{"content":"commit all"}}"#,
        ]
        .join("
");
        let items = parse_lines(&raw);
        assert_eq!(items[0]["parent"], "p0");
        assert_eq!(items[1]["parent"], "p0");
    }

    #[test]
    fn skips_meta_sidechain_and_tag_noise() {
        let raw = [
            r#"{"type":"user","uuid":"u1","isMeta":true,"message":{"content":"Caveat"}}"#,
            r#"{"type":"user","uuid":"u2","isSidechain":true,"message":{"content":"sub"}}"#,
            r#"{"type":"user","uuid":"u3","message":{"content":"<local-command-stdout>x</local-command-stdout>"}}"#,
            r#"{"type":"user","uuid":"u4","message":{"content":"<command-name>/compact</command-name><command-args></command-args>"}}"#,
        ]
        .join("\n");
        let items = parse_lines(&raw);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["text"], "/compact");
    }

    #[test]
    fn compaction_shows_a_notice_instead_of_the_summary() {
        let raw = [
            r#"{"type":"system","subtype":"compact_boundary","uuid":"b1","content":"Conversation compacted"}"#,
            r#"{"type":"user","uuid":"s1","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"content":"This session is being continued from a previous conversation"}}"#,
        ]
        .join("
");
        let items = parse_lines(&raw);
        assert_eq!(items, vec![json!({ "id": "b1", "kind": "notice", "text": "Conversation compacted" })]);
    }

    #[test]
    fn chunk_stops_at_last_complete_line() {
        let dir = std::env::temp_dir().join("panorama-chat-test.jsonl");
        let line = "{\"type\":\"user\",\"uuid\":\"u\",\"message\":{\"content\":\"hi\"}}\n";
        std::fs::write(&dir, format!("{line}{{\"type\":\"us")).unwrap();
        let chunk = read_chunk(&dir, Some(0)).unwrap();
        assert_eq!(chunk.items.len(), 1);
        assert_eq!(chunk.offset, line.len() as u64);
        let _ = std::fs::remove_file(dir);
    }

    #[test]
    fn initial_chunk_reads_only_the_tail() {
        let dir = std::env::temp_dir().join("panorama-chat-tail-test.jsonl");
        let filler = format!("{{\"type\":\"user\",\"uuid\":\"f\",\"isMeta\":true,\"message\":{{\"content\":\"{}\"}}}}\n", "x".repeat(1024));
        let line = |i: usize| format!("{{\"type\":\"user\",\"uuid\":\"u{i}\",\"message\":{{\"content\":\"m{i}\"}}}}\n");
        let mut raw = filler.repeat(6 * 1024);
        let tail: String = (0..INITIAL_ITEMS + 5).map(line).collect();
        raw.push_str(&tail);
        std::fs::write(&dir, &raw).unwrap();

        let chunk = read_chunk(&dir, None).unwrap();
        assert_eq!(chunk.items.len(), INITIAL_ITEMS);
        assert_eq!(chunk.items[0]["text"], "m5");
        assert_eq!(chunk.offset, raw.len() as u64);
        let older = read_older(&dir, chunk.older.unwrap()).unwrap();
        let texts: Vec<&str> = older.items.iter().filter_map(|item| item["text"].as_str()).collect();
        assert_eq!(texts, ["m0", "m1", "m2", "m3", "m4"]);
        assert_eq!(older.older, None);
        let _ = std::fs::remove_file(dir);
    }

    #[test]
    fn maps_codex_rollout_lines_and_ignores_duplicates() {
        let raw = [
            r#"{"type":"session_meta","payload":{"id":"s1"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"duplicate"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"id":"u1","type":"UserMessage","content":[{"type":"Text","text":"run tests"}]}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"id":"c1","type":"CommandExecution","command":["pwsh","-Command","cargo  test"],"aggregated_output":"ok\n","exit_code":0,"status":"completed"}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"id":"f1","type":"FileChange","changes":{"src/lib.rs":{"unified_diff":"@@ -1 +1 @@\n-old\n+new\n"}},"status":"completed"}}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"id":"a1","type":"AgentMessage","content":[{"type":"Text","text":"All passing."}]}}}"#,
        ]
        .join("\n");
        let items = parse_lines(&raw);
        assert_eq!(items.len(), 6);
        assert_eq!(items[0], json!({ "id": "u1", "kind": "user", "text": "run tests" }));
        assert_eq!(items[1], json!({ "id": "c1:call", "kind": "tool", "toolUseId": "c1", "name": "Bash", "summary": "cargo test", "detail": "cargo  test" }));
        assert_eq!(items[2], json!({ "id": "c1:res", "kind": "toolResult", "toolUseId": "c1", "isError": false, "output": "ok" }));
        assert_eq!(items[3], json!({ "id": "f1:call", "kind": "tool", "toolUseId": "f1", "name": "Edit", "summary": "src/lib.rs", "detail": "src/lib.rs" }));
        assert_eq!(items[4], json!({ "id": "f1:res", "kind": "toolResult", "toolUseId": "f1", "isError": false, "output": "@@ -1 +1 @@\n-old\n+new" }));
        assert_eq!(items[5], json!({ "id": "a1", "kind": "assistant", "text": "All passing." }));
    }
}
