use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

use super::{host_handle, send_to_tile, sessions};

const MAX_IMAGE_BYTES: usize = 700 * 1024;
const MAX_FILE_BYTES: usize = 200 * 1024 * 1024;
const IMAGE_WAIT: Duration = Duration::from_millis(2500);
const IMAGE_POLL: Duration = Duration::from_millis(100);
const IMAGE_TAG: &str = "[Image #";

// Same folder the desktop prompt box pastes from, so both sides clean up the same way.
fn paste_dir() -> PathBuf {
    std::env::temp_dir().join("panorama-paste")
}

fn extension(mime: &str) -> Option<&'static str> {
    match mime {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

fn in_progress() -> MutexGuard<'static, HashSet<PathBuf>> {
    static SET: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    SET.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn sanitize_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let trimmed = replaced.trim_start_matches('.');
    let truncated: String = trimmed.chars().take(80).collect();
    if truncated.is_empty() { "_".to_string() } else { truncated }
}

pub fn save(p: &Value) -> Result<Value, String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let data = p["data"].as_str().ok_or("missing data")?;
    let name = p["name"].as_str();
    let path_param = p["path"].as_str();
    let more = p["more"].as_bool().unwrap_or(false);

    if let Some(path_str) = path_param {
        let path = PathBuf::from(path_str);
        if !is_attachment(path_str) {
            return Err("unknown attachment".into());
        }
        if !in_progress().contains(&path) {
            return Err("unknown or finished upload".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "data is not base64")?;
        if bytes.len() > MAX_IMAGE_BYTES {
            let _ = std::fs::remove_file(&path);
            in_progress().remove(&path);
            return Err("chunk too large".into());
        }
        let existing = std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0);
        if existing + bytes.len() > MAX_FILE_BYTES {
            let _ = std::fs::remove_file(&path);
            in_progress().remove(&path);
            return Err("file exceeds 200 MB limit".into());
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        if !more {
            in_progress().remove(&path);
        }
        return Ok(json!({ "path": path.to_string_lossy() }));
    }

    if let Some(name) = name {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "data is not base64")?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err("chunk too large".into());
        }
        let dir = paste_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let sanitized = sanitize_name(name);
        let file_name = format!("phone_{stamp}_{seq}_{sanitized}");
        let path = dir.join(file_name);
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        if more {
            in_progress().insert(path.clone());
        }
        remove_stale(&dir, &path);
        return Ok(json!({ "path": path.to_string_lossy() }));
    }

    let mime = p["mime"].as_str().ok_or("missing mime")?;
    let ext = extension(mime).ok_or("unsupported image type")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| "image is not base64")?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("image is too large".into());
    }
    let dir = paste_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let file_name = format!("phone_{stamp}_{}.{ext}", SEQ.fetch_add(1, Ordering::Relaxed));
    let path = dir.join(file_name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    remove_stale(&dir, &path);
    Ok(json!({ "path": path.to_string_lossy() }))
}

fn remove_stale(dir: &Path, keep: &Path) {
    let Some(cutoff) = std::time::SystemTime::now().checked_sub(Duration::from_secs(24 * 60 * 60)) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() && meta.modified().is_ok_and(|m| m < cutoff) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub(crate) fn is_attachment(path: &str) -> bool {
    let path = Path::new(path);
    path.parent() == Some(paste_dir().as_path()) && path.is_file()
}

fn image_count(tile_id: &str) -> usize {
    let Some(session) = sessions().lock().unwrap().get(tile_id).cloned() else {
        return 0;
    };
    let parser = session.parser.lock().unwrap_or_else(|e| e.into_inner());
    parser.screen().contents().matches(IMAGE_TAG).count()
}

pub(crate) fn build_send_text(text: &str, files: &[String]) -> String {
    if files.is_empty() {
        return text.to_string();
    }
    let file_block = files.join("\n");
    if text.is_empty() {
        format!("Attached files:\n{file_block}")
    } else {
        format!("{text}\n\nAttached files:\n{file_block}")
    }
}

/// Pastes each image path into the agent's prompt, waits for it to turn into an image tag,
/// then submits `text` with any file paths appended as a plain-text block.
pub async fn send(tile_id: &str, text: &str, images: &[String], files: &[String]) -> Result<(), String> {
    if images.iter().any(|p| !is_attachment(p)) {
        return Err("unknown attachment".into());
    }
    if files.iter().any(|p| !is_attachment(p)) {
        return Err("unknown attachment".into());
    }
    let mut expected = image_count(tile_id);
    for path in images {
        host_handle().write(tile_id, format!("\x1b[200~{path}\x1b[201~").as_bytes());
        expected += 1;
        let deadline = Instant::now() + IMAGE_WAIT;
        while image_count(tile_id) < expected && Instant::now() < deadline {
            tokio::time::sleep(IMAGE_POLL).await;
        }
    }
    let full_text = build_send_text(text, files);
    send_to_tile(tile_id, &full_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_known_types_inside_the_paste_folder() {
        let data = base64::engine::general_purpose::STANDARD.encode([0xff, 0xd8, 0xff]);
        let saved = save(&json!({ "data": data, "mime": "image/jpeg" })).unwrap();
        let path = saved["path"].as_str().unwrap().to_string();
        assert!(path.ends_with(".jpg"));
        assert!(is_attachment(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(save(&json!({ "data": data, "mime": "text/html" })).is_err());
        assert!(save(&json!({ "data": "not base64!", "mime": "image/png" })).is_err());
        assert!(!is_attachment(&paste_dir().join("..").join("x.jpg").to_string_lossy()));
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_name("hello.txt"), "hello.txt");
        assert_eq!(sanitize_name("my file (1).pdf"), "my_file__1_.pdf");
        assert_eq!(sanitize_name("...secret.txt"), "secret.txt");
        assert_eq!(sanitize_name(".hidden"), "hidden");
        assert_eq!(sanitize_name(""), "_");
        assert_eq!(sanitize_name("..."), "_");
        let long = "a".repeat(100);
        assert_eq!(sanitize_name(&long).len(), 80);
    }

    #[test]
    fn file_mode_save_and_append() {
        let data1 = base64::engine::general_purpose::STANDARD.encode(b"hello ");
        let result = save(&json!({ "data": data1, "name": "test.txt", "more": true })).unwrap();
        let path = result["path"].as_str().unwrap().to_string();
        assert!(path.contains("test.txt"));
        assert!(is_attachment(&path));

        let data2 = base64::engine::general_purpose::STANDARD.encode(b"world");
        let result2 = save(&json!({ "data": data2, "path": path, "more": false })).unwrap();
        assert_eq!(result2["path"].as_str().unwrap(), path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello world");

        let data3 = base64::engine::general_purpose::STANDARD.encode(b"extra");
        let err = save(&json!({ "data": data3, "path": path }));
        assert!(err.is_err());

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn append_unknown_path_rejected() {
        let dir = paste_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("phone_fake_000_notregistered.txt");
        std::fs::write(&path, b"x").unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(b"y");
        let err = save(&json!({ "data": data, "path": path.to_string_lossy() }));
        assert!(err.is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn chunk_too_large_rejected() {
        let data1 = base64::engine::general_purpose::STANDARD.encode(b"seed");
        let result = save(&json!({ "data": data1, "name": "big.bin", "more": true })).unwrap();
        let path = result["path"].as_str().unwrap().to_string();

        let big = vec![0u8; MAX_IMAGE_BYTES + 1];
        let big_data = base64::engine::general_purpose::STANDARD.encode(&big);
        let err = save(&json!({ "data": big_data, "path": path }));
        assert!(err.is_err());
        assert!(!std::path::Path::new(&path).exists());
    }

    #[test]
    fn total_cap_enforced() {
        let dir = paste_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let path = dir.join(format!("phone_{stamp}_captest.bin"));
        std::fs::File::create(&path).unwrap().set_len(MAX_FILE_BYTES as u64 - 1).unwrap();
        in_progress().insert(path.clone());

        let two = base64::engine::general_purpose::STANDARD.encode([0u8, 0u8]);
        let err = save(&json!({ "data": two, "path": path.to_string_lossy() }));
        assert!(err.is_err());
        assert!(!path.exists());
    }

    #[test]
    fn files_block_formatting() {
        assert_eq!(
            build_send_text("fix this", &["a/b.rs".to_string(), "c/d.rs".to_string()]),
            "fix this\n\nAttached files:\na/b.rs\nc/d.rs"
        );
        assert_eq!(
            build_send_text("", &["a/b.rs".to_string()]),
            "Attached files:\na/b.rs"
        );
        assert_eq!(build_send_text("only text", &[]), "only text");
    }
}
