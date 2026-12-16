use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::{json, Value};

use super::git_glance::{git, is_inside};

const MAX_FILE_BYTES: usize = 200 * 1024;
const MAX_ENTRIES: usize = 500;
const BINARY_PROBE: usize = 8 * 1024;
const MAX_DIR_COMPLETIONS: usize = 30;

// Canonicalizing both sides also stops a symlink inside the folder from reaching outside it.
fn resolve(cwd: &str, path: &str) -> Result<PathBuf, String> {
    if !path.is_empty() && !is_inside(path) {
        return Err("invalid path".into());
    }
    let root = Path::new(cwd).canonicalize().map_err(|e| e.to_string())?;
    let full = root.join(path).canonicalize().map_err(|e| e.to_string())?;
    if !full.starts_with(&root) {
        return Err("invalid path".into());
    }
    Ok(full)
}

pub fn list_json(cwd: &str, path: &str) -> Result<Value, String> {
    let dir = resolve(cwd, path)?;
    let mut entries: Vec<(bool, String, u64)> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let meta = entry.metadata().ok()?;
            (name != ".git").then_some((meta.is_dir(), name, meta.len()))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    let total = entries.len();
    entries.truncate(MAX_ENTRIES);
    let items: Vec<Value> = entries
        .into_iter()
        .map(|(dir, name, size)| json!({ "name": name, "dir": dir, "size": (!dir).then_some(size) }))
        .collect();
    Ok(json!({ "path": path, "entries": items, "total": total }))
}

// Not scoped to a tile: a paired phone can already open a tile in any folder of the host.
pub fn complete_dirs_json(prefix: &str) -> Value {
    let prefix = prefix.trim();
    let split = prefix.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (parent, partial) = prefix.split_at(split);
    if parent.is_empty() {
        return json!({ "dirs": [] });
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return json!({ "dirs": [] });
    };
    let needle = partial.to_lowercase();
    let show_hidden = partial.starts_with('.');
    let mut dirs: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| (show_hidden || !name.starts_with('.')) && name.to_lowercase().starts_with(&needle))
        .map(|name| format!("{parent}{name}"))
        .collect();
    dirs.sort_by_key(|dir| dir.to_lowercase());
    dirs.truncate(MAX_DIR_COMPLETIONS);
    json!({ "dirs": dirs })
}

pub fn read_json(cwd: &str, path: &str) -> Result<Value, String> {
    if path.is_empty() {
        return Err("missing path".into());
    }
    let file = resolve(cwd, path)?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if file.is_dir() {
        return Err("not a file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&file)
        .and_then(|f| f.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes[..bytes.len().min(BINARY_PROBE)].contains(&0) {
        return Ok(json!({ "path": path, "size": size, "binary": true }));
    }
    let truncated = bytes.len() > MAX_FILE_BYTES;
    bytes.truncate(MAX_FILE_BYTES);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(json!({ "path": path, "size": size, "binary": false, "text": text, "truncated": truncated }))
}

pub fn search_json(cwd: &str, query: &str, limit: usize) -> Result<Value, String> {
    if query.is_empty() {
        return Err("query is empty".into());
    }
    let root = resolve(cwd, "")?;
    let mut entries = HashSet::new();
    let mut truncated = false;
    if git(cwd, &["rev-parse", "--is-inside-work-tree"]).is_ok() {
        let raw = git(cwd, &["ls-files", "-co", "--exclude-standard", "-z"])?;
        for item in raw.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let path = String::from_utf8_lossy(item).into_owned();
            entries.insert((path.clone(), false));
            let mut parent = path.as_str();
            while let Some((dir, _)) = parent.rsplit_once('/') {
                entries.insert((dir.to_string(), true));
                parent = dir;
            }
        }
    } else {
        let mut pending = vec![root.clone()];
        let mut count = 0;
        'walk: while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                if count == 20_000 {
                    truncated = true;
                    break 'walk;
                }
                count += 1;
                let name = entry.file_name();
                if [".git", "node_modules", "target", "dist", "build", ".expo"].iter().any(|skip| name == *skip) {
                    continue;
                }
                let kind = entry.file_type().map_err(|e| e.to_string())?;
                let path = entry.path();
                let relative = path.strip_prefix(&root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
                entries.insert((relative, kind.is_dir()));
                if kind.is_dir() {
                    pending.push(path);
                }
            }
        }
    }
    let query = query.to_lowercase();
    let mut matches: Vec<_> = entries.into_iter().filter(|(path, _)| path.to_lowercase().contains(&query)).collect();
    matches.sort_by(|a, b| {
        let rank = |path: &str| (!path.rsplit('/').next().unwrap_or(path).to_lowercase().contains(&query), path.len());
        rank(&a.0).cmp(&rank(&b.0)).then_with(|| a.0.cmp(&b.0))
    });
    matches.truncate(limit.min(200));
    let results: Vec<_> = matches.into_iter().map(|(path, dir)| json!({ "path": path, "dir": dir })).collect();
    Ok(json!({ "results": results, "truncated": truncated }))
}

pub fn image_json(cwd: &str, path: &str) -> Result<Value, String> {
    if path.is_empty() {
        return Err("missing path".into());
    }
    let file = resolve(cwd, path)?;
    let mime = match file.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return Err("not an image".into()),
    };
    if file.is_dir() {
        return Err("not a file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file).and_then(|f| f.take(5 * 1024 * 1024 + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    if bytes.len() > 5 * 1024 * 1024 {
        return Err("image too large".into());
    }
    Ok(json!({ "path": path, "mime": mime, "size": bytes.len(), "data": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        let root = std::env::temp_dir().join(format!("panorama-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/.git")).unwrap();
        std::fs::create_dir_all(root.join("Docs")).unwrap();
        std::fs::write(root.join("b.txt"), "hello\n").unwrap();
        std::fs::write(root.join("a.bin"), [1u8, 0, 2]).unwrap();
        std::fs::write(root.join("big.txt"), "x".repeat(MAX_FILE_BYTES + 10)).unwrap();
        root
    }

    #[test]
    fn completes_directories_by_prefix() {
        let root = fixture();
        let base = root.to_str().unwrap();
        let dirs = |prefix: String| complete_dirs_json(&prefix)["dirs"].as_array().unwrap().clone();
        assert_eq!(dirs(format!("{base}/d")), vec![json!(format!("{base}/Docs"))]);
        assert_eq!(dirs(format!("{base}/")).len(), 2);
        assert!(dirs(format!("{base}/src/")).is_empty());
        assert_eq!(dirs(format!("{base}/src/.")), vec![json!(format!("{base}/src/.git"))]);
        assert!(dirs(format!("{base}/missing/x")).is_empty());
        assert!(dirs("Docs".into()).is_empty());
    }

    #[test]
    fn lists_reads_and_rejects_escapes() {
        let root = fixture();
        let cwd = root.to_str().unwrap();
        let list = list_json(cwd, "").unwrap();
        let names: Vec<&str> = list["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Docs", "src", "a.bin", "b.txt", "big.txt"]);
        assert!(list_json(cwd, "src").unwrap()["entries"].as_array().unwrap().is_empty());
        assert_eq!(read_json(cwd, "b.txt").unwrap()["text"], "hello\n");
        assert_eq!(read_json(cwd, "a.bin").unwrap()["binary"], true);
        let big = read_json(cwd, "big.txt").unwrap();
        assert_eq!((big["truncated"].as_bool(), big["text"].as_str().unwrap().len()), (Some(true), MAX_FILE_BYTES));
        assert!(read_json(cwd, "../b.txt").is_err());
        assert!(list_json(cwd, "src/..").is_err());
        assert!(read_json(cwd, "Docs").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn search_and_image() {
        let root = std::env::temp_dir().join(format!("panorama-files-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::create_dir_all(root.join("match-dir")).unwrap();
        std::fs::write(root.join("node_modules/hidden-match"), "").unwrap();
        std::fs::write(root.join("match-dir/other"), "").unwrap();
        std::fs::write(root.join("match-dir/match-file"), "").unwrap();
        std::fs::write(root.join("tiny.png"), [137, 80, 78, 71]).unwrap();
        let cwd = root.to_str().unwrap();
        let results = search_json(cwd, "MATCH", 100).unwrap();
        let results = results["results"].as_array().unwrap();
        assert_eq!(results[0]["path"], "match-dir");
        assert_eq!(results[1]["path"], "match-dir/match-file");
        assert!(!results.iter().any(|v| v["path"].as_str().unwrap().contains("node_modules")));
        assert_eq!(search_json(cwd, "", 100).unwrap_err(), "query is empty");
        for i in 0..205 { std::fs::write(root.join(format!("cap-{i}")), "").unwrap(); }
        assert_eq!(search_json(cwd, "cap-", 999).unwrap()["results"].as_array().unwrap().len(), 200);
        let image = image_json(cwd, "tiny.png").unwrap();
        assert_eq!(image["mime"], "image/png");
        assert_eq!(image["data"], "iVBORw==");
        assert_eq!(image["size"], 4);
        assert_eq!(image_json(cwd, "match-dir/other").unwrap_err(), "not an image");
        assert!(image_json(cwd, "../tiny.png").is_err());
        git(cwd, &["init"]).unwrap();
        std::fs::write(root.join(".gitignore"), "ignored-match\n").unwrap();
        std::fs::write(root.join("ignored-match"), "").unwrap();
        assert!(search_json(cwd, "ignored-match", 100).unwrap()["results"].as_array().unwrap().is_empty());
        assert!(search_json(cwd, "match-file", 100).unwrap()["results"].as_array().unwrap().len() == 1);
        let _ = std::fs::remove_dir_all(&root);
    }

}
