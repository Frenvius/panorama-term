use std::path::{Component, Path};

use serde_json::{json, Value};

use super::hidden_command;

const MAX_FILES: usize = 300;
const MAX_DIFF_BYTES: usize = 200 * 1024;

pub(crate) fn git(dir: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = hidden_command("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "git failed".into() } else { err });
    }
    Ok(out.stdout)
}

fn repo_root(cwd: &str) -> Result<String, String> {
    let raw = git(cwd, &["rev-parse", "--show-toplevel"]).map_err(|_| "not a git repository".to_string())?;
    Ok(String::from_utf8_lossy(&raw).trim().to_string())
}

struct Header {
    branch: String,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
}

fn track_count(track: &str, label: &str) -> u64 {
    track
        .split(',')
        .filter_map(|part| part.trim().strip_prefix(label))
        .find_map(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

fn parse_header(line: &str) -> Header {
    let rest = line.trim_start_matches("## ");
    let rest = rest.strip_prefix("No commits yet on ").unwrap_or(rest);
    let (refs, track) = match rest.split_once(" [") {
        Some((refs, track)) => (refs, track.trim_end_matches(']')),
        None => (rest, ""),
    };
    let (branch, upstream) = match refs.split_once("...") {
        Some((b, u)) => (b, Some(u.to_string())),
        None => (refs, None),
    };
    Header {
        branch: branch.to_string(),
        upstream,
        ahead: track_count(track, "ahead "),
        behind: track_count(track, "behind "),
    }
}

fn parse_status(raw: &[u8]) -> (Option<Header>, Vec<(String, String)>) {
    let text = String::from_utf8_lossy(raw);
    let mut entries = text.split('\0').filter(|e| !e.is_empty());
    let mut header = None;
    let mut files = Vec::new();
    while let Some(entry) = entries.next() {
        if entry.starts_with("## ") {
            header = Some(parse_header(entry));
            continue;
        }
        let mut chars = entry.chars();
        let (Some(x), Some(y)) = (chars.next(), chars.next()) else { continue };
        let Some(path) = entry.get(3..) else { continue };
        if x == 'R' || x == 'C' {
            entries.next();
        }
        files.push((format!("{x}{y}"), path.to_string()));
    }
    (header, files)
}

pub fn status_json(cwd: &str) -> Result<Value, String> {
    let root = repo_root(cwd)?;
    let raw = git(&root, &["status", "--porcelain=v1", "-b", "-z", "--untracked-files=all"])?;
    let (header, files) = parse_status(&raw);
    let header = header.unwrap_or(Header { branch: String::new(), upstream: None, ahead: 0, behind: 0 });
    let total = files.len();
    let list: Vec<Value> = files
        .into_iter()
        .take(MAX_FILES)
        .map(|(status, path)| json!({ "status": status.to_string(), "path": path }))
        .collect();
    Ok(json!({
        "root": root,
        "branch": header.branch,
        "upstream": header.upstream,
        "ahead": header.ahead,
        "behind": header.behind,
        "total": total,
        "files": list,
    }))
}

pub fn is_inside(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn cap(mut text: String) -> (String, bool) {
    if text.len() <= MAX_DIFF_BYTES {
        return (text, false);
    }
    let mut end = MAX_DIFF_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

fn untracked_diff(root: &str, path: &str) -> Result<String, String> {
    let bytes = std::fs::read(Path::new(root).join(path)).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Ok(format!("Binary file {path}"));
    }
    let body: String = String::from_utf8_lossy(&bytes).lines().map(|l| format!("+{l}\n")).collect();
    Ok(format!("--- /dev/null\n+++ b/{path}\n{body}"))
}

pub fn diff_json(cwd: &str, path: &str) -> Result<Value, String> {
    if !is_inside(path) {
        return Err("invalid path".into());
    }
    let root = repo_root(cwd)?;
    let tracked = git(&root, &["ls-files", "--error-unmatch", "--", path]).is_ok();
    let text = if tracked {
        let args = ["diff", "--no-color", "--no-ext-diff", "HEAD", "--", path];
        let raw = git(&root, &args).or_else(|_| git(&root, &["diff", "--no-color", "--no-ext-diff", "--", path]))?;
        String::from_utf8_lossy(&raw).into_owned()
    } else {
        untracked_diff(&root, path)?
    };
    let (diff, truncated) = cap(text);
    Ok(json!({ "path": path, "diff": diff, "truncated": truncated }))
}

pub fn stage_json(cwd: &str, paths: Option<Vec<String>>, all: bool, unstage: bool) -> Result<Value, String> {
    if all == paths.is_some() || paths.as_ref().is_some_and(|paths| paths.is_empty()) {
        return Err("provide paths or all".into());
    }
    let root = repo_root(cwd)?;
    let paths = paths.unwrap_or_default();
    if paths.iter().any(|path| !is_inside(path)) { return Err("invalid path".into()); }
    let unborn = unstage && git(&root, &["rev-parse", "--verify", "HEAD"]).is_err();
    let mut args = if unborn { vec!["rm", "--cached", "-r", "-q", "--"] }
        else if unstage { vec!["restore", "--staged", "--"] }
        else if all { vec!["add", "-A"] }
        else { vec!["add", "--"] };
    if all && unstage { args.push(if unborn { "." } else { ":/" }); }
    args.extend(paths.iter().map(String::as_str));
    if !all { args.insert(0, "--literal-pathspecs"); }
    git(&root, &args)?;
    status_json(&root)
}

pub fn commit_json(cwd: &str, message: &str) -> Result<Value, String> {
    let message = message.trim();
    if message.is_empty() { return Err("commit message is empty".into()); }
    let root = repo_root(cwd)?;
    if git(&root, &["diff", "--cached", "--name-only"])?.is_empty() { return Err("nothing staged".into()); }
    git(&root, &["commit", "-m", message])?;
    let sha = git(&root, &["rev-parse", "--short", "HEAD"])?;
    let summary = git(&root, &["log", "-1", "--format=%s"])?;
    Ok(json!({ "sha": String::from_utf8_lossy(&sha).trim(), "summary": String::from_utf8_lossy(&summary).trim() }))
}

pub fn push_json(cwd: &str) -> Result<Value, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let root = repo_root(cwd)?;
    let args = if git(&root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).is_ok() {
        vec!["push"]
    } else {
        let remotes = git(&root, &["remote"])?;
        if !String::from_utf8_lossy(&remotes).lines().any(|r| r == "origin") {
            return Err("no upstream and no origin remote".into());
        }
        vec!["push", "-u", "origin", "HEAD"]
    };
    let branch = String::from_utf8_lossy(&git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])?).trim().to_string();
    let mut command = hidden_command("git");
    command.arg("-C").arg(&root).args(&args).env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() { command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes"); }
    let mut child = command.spawn().map_err(|e| format!("git: {e}"))?;
    let read = |mut pipe: Box<dyn Read + Send>| std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        while let Ok(n) = pipe.read(&mut buffer) {
            if n == 0 { break; }
            let remaining = 4096usize.saturating_sub(bytes.len());
            bytes.extend_from_slice(&buffer[..n.min(remaining)]);
        }
        bytes
    });
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let start = Instant::now();
    let mut status = None;
    loop {
        if status.is_none() { status = child.try_wait().map_err(|e| e.to_string())?; }
        if status.is_some() && stdout.is_finished() && stderr.is_finished() { break; }
        if start.elapsed() >= Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("push timed out".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut bytes = stderr.join().map_err(|_| "git output failed".to_string())?;
    bytes.extend(stdout.join().map_err(|_| "git output failed".to_string())?);
    let mut output = String::from_utf8_lossy(&bytes).trim().to_string();
    if output.len() > 4096 {
        let mut end = 4096;
        while !output.is_char_boundary(end) { end -= 1; }
        output.truncate(end);
    }
    if !status.unwrap().success() { return Err(if output.is_empty() { "git failed".into() } else { output }); }
    let upstream = git(&root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"])?;
    Ok(json!({ "branch": branch, "upstream": String::from_utf8_lossy(&upstream).trim(), "output": output }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_writes() {
        let dir = std::env::temp_dir().join(format!("panorama-git-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let root = dir.to_str().unwrap();
        git(root, &["init"]).unwrap();
        git(root, &["config", "user.name", "Test"]).unwrap();
        git(root, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        std::fs::write(dir.join("b"), "b").unwrap();
        assert_eq!(commit_json(root, "  ").unwrap_err(), "commit message is empty");
        assert_eq!(commit_json(root, "test").unwrap_err(), "nothing staged");
        assert_eq!(stage_json(root, Some(vec!["../outside".into()]), false, false).unwrap_err(), "invalid path");
        assert!(stage_json(root, Some(vec!["a".into()]), true, false).is_err());
        assert!(stage_json(root, Some(vec![":(glob)*".into()]), false, false).is_err());
        assert!(git(root, &["diff", "--cached", "--name-only"]).unwrap().is_empty());
        stage_json(root, Some(vec!["a".into()]), false, false).unwrap();
        assert_eq!(status_json(root).unwrap()["files"][0]["status"], "A ");
        stage_json(root, Some(vec!["a".into()]), false, true).unwrap();
        stage_json(root, None, true, false).unwrap();
        stage_json(root, None, true, true).unwrap();
        stage_json(root, None, true, false).unwrap();
        let commit = commit_json(root, "  first commit  ").unwrap();
        assert_eq!(commit["summary"], "first commit");
        assert!(!commit["sha"].as_str().unwrap().is_empty());
        assert_eq!(push_json(root).unwrap_err(), "no upstream and no origin remote");
        std::fs::write(dir.join("a"), "changed").unwrap();
        std::fs::write(dir.join("b"), "changed").unwrap();
        stage_json(root, None, true, false).unwrap();
        stage_json(root, Some(vec!["a".into()]), false, true).unwrap();
        assert_eq!(git(root, &["diff", "--cached", "--name-only"]).unwrap(), b"b\n");
        stage_json(root, None, true, true).unwrap();
        assert_eq!(commit_json(root, "test").unwrap_err(), "nothing staged");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_branch_tracking_and_renames() {
        let raw = b"## main...origin/main [ahead 2, behind 1]\0 M src/a.rs\0R  new.rs\0old.rs\0?? notes.md\0UU c.rs\0";
        let (header, files) = parse_status(raw);
        let header = header.unwrap();
        assert_eq!(header.branch, "main");
        assert_eq!(header.upstream.as_deref(), Some("origin/main"));
        assert_eq!((header.ahead, header.behind), (2, 1));
        let files: Vec<(&str, &str)> = files.iter().map(|(s, p)| (s.as_str(), p.as_str())).collect();
        assert_eq!(files, vec![(" M", "src/a.rs"), ("R ", "new.rs"), ("??", "notes.md"), ("UU", "c.rs")]);
    }

    #[test]
    fn parses_unborn_and_untracked_branch_headers() {
        assert_eq!(parse_header("## No commits yet on main").branch, "main");
        let h = parse_header("## feat/x");
        assert_eq!((h.branch.as_str(), h.upstream, h.ahead), ("feat/x", None, 0));
    }

    #[test]
    fn rejects_paths_leaving_the_repo() {
        assert!(is_inside("src/a.rs"));
        assert!(!is_inside("../secret"));
        assert!(!is_inside("/etc/passwd"));
        assert!(!is_inside(""));
    }
}
