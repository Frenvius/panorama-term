use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tauri::Emitter;

#[derive(Serialize)]
pub struct LocalBranch {
    name: String,
    is_current: bool,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
    is_favorite: bool,
}

#[derive(Serialize)]
pub struct RemoteBranch {
    remote: String,
    branch: String,
    is_favorite: bool,
}

#[derive(Serialize)]
pub struct BranchSnapshot {
    current: Option<String>,
    local: Vec<LocalBranch>,
    remotes: Vec<RemoteBranch>,
    recent: Vec<String>,
}

#[derive(Serialize)]
pub struct CommitInfo {
    hash: String,
    short: String,
    subject: String,
    author: String,
    date: String,
}

#[derive(Serialize)]
pub struct LogRow {
    short: String,
    parents: Vec<String>,
    author: String,
    committer: String,
    date: String,
    refs: String,
    message: String,
}

#[derive(Serialize)]
pub struct RepoEntry {
    root: String,
    name: String,
    branch: Option<String>,
}

#[derive(Serialize)]
pub struct FileChange {
    repo: String,
    path: String,
    name: String,
    dir: String,
    status_index: String,
    status_worktree: String,
    is_untracked: bool,
    rename_from: Option<String>,
}

#[derive(Serialize)]
pub struct StatusSnapshot {
    changes: Vec<FileChange>,
    unversioned: Vec<FileChange>,
    changes_total: usize,
    unversioned_total: usize,
}

#[derive(Serialize)]
pub struct CommitMessageEntry {
    short: String,
    subject: String,
    body: String,
    date: String,
}

const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(90);
// A process git leaves behind can inherit the output pipes and keep them open after git
// exits; reading to EOF would then block forever, so the read stops shortly after exit.
const PIPE_GRACE: Duration = Duration::from_secs(2);

enum RunError {
    Failed(String),
    TimedOut,
}

struct PipeDrain {
    buf: Arc<Mutex<Vec<u8>>>,
    reader: std::thread::JoinHandle<()>,
}

fn drain_pipe<R: Read + Send + 'static>(pipe: Option<R>) -> PipeDrain {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&buf);
    let reader = std::thread::spawn(move || {
        let Some(mut pipe) = pipe else { return };
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            sink.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&chunk[..n]);
        }
    });
    PipeDrain { buf, reader }
}

fn collect_pipe(drain: PipeDrain, until: Instant) -> String {
    while !drain.reader.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let bytes = std::mem::take(&mut *drain.buf.lock().unwrap_or_else(|e| e.into_inner()));
    String::from_utf8_lossy(&bytes).into_owned()
}

fn run_command(command: &mut std::process::Command, timeout: Duration) -> Result<String, RunError> {
    let mut child = command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| RunError::Failed(format!("git: {}", e)))?;
    let stdout = drain_pipe(child.stdout.take());
    let stderr = drain_pipe(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(2);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| RunError::Failed(format!("git: {}", e)))? {
            break status;
        }
        if Instant::now() >= deadline {
            crate::kill_process_tree(child.id());
            let _ = child.wait();
            return Err(RunError::TimedOut);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    let until = Instant::now() + PIPE_GRACE;
    let stdout = collect_pipe(stdout, until);
    let stderr = collect_pipe(stderr, until).trim().to_string();
    if status.success() {
        return Ok(stdout);
    }
    Err(RunError::Failed(if stderr.is_empty() { stdout.trim().to_string() } else { stderr }))
}

fn git_output(command: &mut std::process::Command) -> Result<String, String> {
    run_command(command, LOCAL_TIMEOUT).map_err(|e| match e {
        RunError::Failed(message) => message,
        RunError::TimedOut => format!("git timed out after {}s", LOCAL_TIMEOUT.as_secs()),
    })
}

fn git_at(repo: &str) -> Result<std::process::Command, String> {
    if repo.trim().is_empty() {
        return Err("git: no repository path given".to_string());
    }
    let mut command = crate::hidden_command("git");
    command.arg("-C").arg(repo);
    Ok(command)
}

fn run_git(repo: &str, args: &[&str]) -> Result<String, String> {
    git_output(git_at(repo)?.args(args))
}

fn run_git_network(repo: &str, args: &[&str]) -> Result<String, String> {
    let mut command = git_at(repo)?;
    command.args(args);
    run_command(&mut command, NETWORK_TIMEOUT).map_err(|e| match e {
        RunError::Failed(message) => message,
        RunError::TimedOut => format!(
            "git {} timed out after {}s. Check the remote and your SSH agent.",
            args.first().copied().unwrap_or_default(),
            NETWORK_TIMEOUT.as_secs()
        ),
    })
}

fn run_git_without_editor(repo: &str, args: &[&str]) -> Result<String, String> {
    git_output(git_at(repo)?.args(args).env("GIT_EDITOR", "true"))
}

const FAVORITES_KEY: &str = "branch-favorites.json";

fn read_favorites() -> HashMap<String, Vec<String>> {
    crate::store::read_value(FAVORITES_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn write_favorites(map: &HashMap<String, Vec<String>>) -> Result<(), String> {
    let value = serde_json::to_value(map).map_err(|e| e.to_string())?;
    crate::store::write_value(FAVORITES_KEY, &value)
}

fn paths_equal(a: &str, b: &str) -> bool {
    if cfg!(target_os = "windows") {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

const DEFAULT_FAVORITES: [&str; 2] = ["main", "master"];

fn default_favorites() -> Vec<String> {
    DEFAULT_FAVORITES.iter().map(|name| name.to_string()).collect()
}

fn favorites_for(repo: &str) -> Vec<String> {
    read_favorites()
        .into_iter()
        .find(|(k, _)| paths_equal(k, repo))
        .map(|(_, v)| v)
        .unwrap_or_else(default_favorites)
}

fn remote_names(repo: &str) -> Vec<String> {
    run_git(repo, &["remote"])
        .map(|out| {
            out.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn push_remote(repo: &str) -> Option<String> {
    let configured = run_git(repo, &["config", "--get", "remote.pushDefault"])
        .ok()
        .map(|out| out.trim().to_string())
        .filter(|r| !r.is_empty());
    if configured.is_some() {
        return configured;
    }
    let remotes = remote_names(repo);
    remotes
        .iter()
        .find(|r| r.as_str() == "origin")
        .or_else(|| remotes.first())
        .cloned()
}

fn head_name(repo: &str) -> Option<String> {
    let out = git_at(repo)
        .ok()?
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn parse_track(s: &str) -> (u32, u32) {
    let mut ahead = 0;
    let mut behind = 0;
    for part in s.split(',') {
        let p = part.trim();
        if let Some(n) = p.strip_prefix("ahead ") {
            ahead = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = p.strip_prefix("behind ") {
            behind = n.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

fn recent_branches(repo: &str, locals: &[String]) -> Vec<String> {
    let Ok(out) = run_git(repo, &["reflog", "--format=%gs", "-n", "300"]) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut recent = Vec::new();
    for line in out.lines() {
        let Some(rest) = line.strip_prefix("checkout: moving from ") else {
            continue;
        };
        let Some((_, to)) = rest.split_once(" to ") else {
            continue;
        };
        let to = to.trim().to_string();
        if locals.contains(&to) && seen.insert(to.clone()) {
            recent.push(to);
            if recent.len() >= 5 {
                break;
            }
        }
    }
    recent
}

fn snapshot(repo: &str) -> Result<BranchSnapshot, String> {
    let favorites = favorites_for(repo);
    let is_fav = |full: &str| favorites.iter().any(|f| f == full);

    let local_out = run_git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(HEAD)",
            "refs/heads",
        ],
    )?;

    let mut local = Vec::new();
    let mut current: Option<String> = None;
    for line in local_out.lines() {
        let parts: Vec<&str> = line.splitn(4, '\u{0}').collect();
        if parts.len() < 4 {
            continue;
        }
        let name = parts[0].to_string();
        let (ahead, behind) = parse_track(parts[2].trim());
        let is_current = parts[3].trim() == "*";
        if is_current {
            current = Some(name.clone());
        }
        let upstream = Some(parts[1].trim().to_string()).filter(|u| !u.is_empty());
        let is_favorite = is_fav(&name);
        local.push(LocalBranch {
            name,
            is_current,
            upstream,
            ahead,
            behind,
            is_favorite,
        });
    }

    if current.is_none() {
        if let Some(head) = head_name(repo) {
            let is_favorite = is_fav(&head);
            local.insert(
                0,
                LocalBranch {
                    name: head.clone(),
                    is_current: true,
                    upstream: None,
                    ahead: 0,
                    behind: 0,
                    is_favorite,
                },
            );
            current = Some(head);
        }
    }

    let remote_out = run_git(
        repo,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes"],
    )?;
    let mut remotes = Vec::new();
    for line in remote_out.lines() {
        let line = line.trim();
        if line.is_empty() || line.ends_with("/HEAD") {
            continue;
        }
        if let Some((remote, branch)) = line.split_once('/') {
            remotes.push(RemoteBranch {
                remote: remote.to_string(),
                branch: branch.to_string(),
                is_favorite: is_fav(line),
            });
        }
    }

    let names: Vec<String> = local.iter().map(|b| b.name.clone()).collect();
    let recent = recent_branches(repo, &names);

    Ok(BranchSnapshot {
        current,
        local,
        remotes,
        recent,
    })
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let (mut ai, mut bi) = (0usize, 0usize);
    while ai < a_bytes.len() && bi < b_bytes.len() {
        let ac = a_bytes[ai];
        let bc = b_bytes[bi];
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let a_start = ai;
            while ai < a_bytes.len() && a_bytes[ai].is_ascii_digit() {
                ai += 1;
            }
            let b_start = bi;
            while bi < b_bytes.len() && b_bytes[bi].is_ascii_digit() {
                bi += 1;
            }
            let a_num = &a_bytes[a_start..ai];
            let b_num = &b_bytes[b_start..bi];
            let a_trim = a_num
                .iter()
                .position(|&c| c != b'0')
                .map_or(&a_num[a_num.len()..], |i| &a_num[i..]);
            let b_trim = b_num
                .iter()
                .position(|&c| c != b'0')
                .map_or(&b_num[b_num.len()..], |i| &b_num[i..]);
            match a_trim
                .len()
                .cmp(&b_trim.len())
                .then_with(|| a_trim.cmp(b_trim))
            {
                Ordering::Equal => {}
                other => return other,
            }
        } else {
            match ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase()) {
                Ordering::Equal => {
                    ai += 1;
                    bi += 1;
                }
                other => return other,
            }
        }
    }
    a_bytes.len().cmp(&b_bytes.len())
}

fn split_name_dir(p: &str) -> (String, String) {
    match p.rfind('/') {
        Some(idx) => (p[idx + 1..].to_string(), p[..idx].to_string()),
        None => (p.to_string(), String::new()),
    }
}

fn basename(p: &str) -> String {
    let trimmed = p.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return p.to_string();
    }
    trimmed
        .rsplit(|c: char| c == '\\' || c == '/')
        .next()
        .map(|s| s.to_string())
        .unwrap_or_else(|| p.to_string())
}

fn parse_porcelain_z(repo: &str, out: &[u8]) -> Vec<FileChange> {
    let mut entries = Vec::new();
    let mut i = 0;
    while i + 3 <= out.len() {
        let x = out[i] as char;
        let y = out[i + 1] as char;
        let start = i + 3;
        let mut j = start;
        while j < out.len() && out[j] != 0 {
            j += 1;
        }
        if j >= out.len() {
            break;
        }
        let path = String::from_utf8_lossy(&out[start..j]).into_owned();
        i = j + 1;

        let mut rename_from = None;
        if x == 'R' || x == 'C' {
            let r_start = i;
            let mut k = r_start;
            while k < out.len() && out[k] != 0 {
                k += 1;
            }
            rename_from = Some(String::from_utf8_lossy(&out[r_start..k]).into_owned());
            i = k + 1;
        }

        let (name, dir) = split_name_dir(&path);
        let is_untracked = x == '?' && y == '?';
        entries.push(FileChange {
            repo: repo.to_string(),
            path,
            name,
            dir,
            status_index: x.to_string(),
            status_worktree: y.to_string(),
            is_untracked,
            rename_from,
        });
    }
    entries
}

fn parse_commit_entries(raw: &str) -> Vec<CommitMessageEntry> {
    let mut entries = Vec::new();
    for chunk in raw.split('\x1e') {
        let chunk = chunk.trim_start_matches('\n');
        if chunk.is_empty() {
            continue;
        }
        let parts: Vec<&str> = chunk.splitn(3, '\x1f').collect();
        if parts.len() < 3 {
            continue;
        }
        let short = parts[0].trim().to_string();
        let date = parts[1].trim().to_string();
        let body = parts[2].trim_end().to_string();
        let subject = body.lines().next().unwrap_or("").to_string();
        entries.push(CommitMessageEntry {
            short,
            subject,
            body,
            date,
        });
    }
    entries
}

fn repo_root(path: &str) -> Result<String, String> {
    let root = run_git(path, &["rev-parse", "--show-toplevel"])?.trim().to_string();
    if root.is_empty() {
        return Err(format!("Not a git work tree: {}", path));
    }
    Ok(root)
}

#[tauri::command]
pub fn git_root(path: &str) -> Result<String, String> {
    repo_root(path)
}

const SCAN_SKIP: [&str; 19] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "out",
    "coverage",
    "__pycache__",
    "AppData",
    "Library",
    "Application Data",
    "venv",
    "site-packages",
    "bower_components",
    "Pods",
    "DerivedData",
    "bin",
    "obj",
    "tmp",
];

const MAX_NESTED_REPOS: usize = 64;

fn temp_dir_path() -> &'static str {
    static TEMP: OnceLock<String> = OnceLock::new();
    TEMP.get_or_init(|| {
        std::env::temp_dir()
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_string()
    })
}

fn skip_scan_dir(name: &str, dir: &str) -> bool {
    name.starts_with('.')
        || SCAN_SKIP.iter().any(|skip| paths_equal(skip, name))
        || paths_equal(dir, temp_dir_path())
}

fn looks_like_repo(dir: &Path) -> bool {
    let git = dir.join(".git");
    git.is_file() || git.join("HEAD").is_file()
}

fn scan_repos(base: &Path, depth: u32, out: &mut Vec<String>) {
    if depth == 0 || out.len() > MAX_NESTED_REPOS {
        return;
    }
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() > MAX_NESTED_REPOS {
            return;
        }
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let dir = entry.path().to_string_lossy().replace('\\', "/");
        if skip_scan_dir(&name, &dir) {
            continue;
        }
        if looks_like_repo(&entry.path()) {
            out.push(dir);
            continue;
        }
        scan_repos(&entry.path(), depth - 1, out);
    }
}

#[derive(Serialize)]
pub struct RepoList {
    repos: Vec<RepoEntry>,
    truncated: bool,
}

#[tauri::command]
pub async fn git_repos(path: String) -> Result<RepoList, String> {
    if path.trim().is_empty() {
        return Err("git: no repository path given".to_string());
    }
    crate::blocking(move || {
        let base = repo_root(&path).unwrap_or_else(|_| path.replace('\\', "/"));
        let mut roots = Vec::new();
        if Path::new(&base).join(".git").exists() {
            roots.push(base.clone());
        }
        let mut nested = Vec::new();
        scan_repos(Path::new(&base), 5, &mut nested);
        let truncated = nested.len() > MAX_NESTED_REPOS;
        nested.truncate(MAX_NESTED_REPOS);
        nested.sort_by(|a, b| natural_cmp(a, b));
        roots.extend(nested);
        if roots.is_empty() {
            return Err("not a git repository".to_string());
        }
        let repos = roots
            .into_iter()
            .map(|root| RepoEntry {
                name: basename(&root),
                branch: head_name(&root),
                root,
            })
            .collect();
        Ok(RepoList { repos, truncated })
    })
    .await
}

#[tauri::command]
pub async fn git_status(path: String, limit: Option<usize>) -> Result<StatusSnapshot, String> {
    crate::blocking(move || status_snapshot(&path, limit)).await
}

fn work_tree_root(path: &str) -> Result<String, String> {
    if !path.trim().is_empty() && Path::new(path).join(".git").exists() {
        return Ok(path.replace('\\', "/").trim_end_matches('/').to_string());
    }
    repo_root(path)
}

fn status_snapshot(path: &str, limit: Option<usize>) -> Result<StatusSnapshot, String> {
    let path = work_tree_root(path)?;
    let out = git_at(&path)?
        .args(["status", "--porcelain=v1", "-uall", "-z"])
        .output()
        .map_err(|e| format!("git: {}", e))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }

    let repo_name = basename(&path);
    let mut changes = Vec::new();
    let mut unversioned = Vec::new();
    for mut entry in parse_porcelain_z(&path, &out.stdout) {
        if entry.dir.is_empty() {
            entry.dir = repo_name.clone();
        }
        if entry.is_untracked {
            unversioned.push(entry);
        } else {
            changes.push(entry);
        }
    }

    let changes_total = changes.len();
    let unversioned_total = unversioned.len();
    Ok(StatusSnapshot {
        changes: within_limit(changes, limit),
        unversioned: within_limit(unversioned, limit),
        changes_total,
        unversioned_total,
    })
}

fn within_limit(mut files: Vec<FileChange>, limit: Option<usize>) -> Vec<FileChange> {
    if limit.is_some_and(|max| files.len() > max) {
        return Vec::new();
    }
    files.sort_by(|a, b| natural_cmp(&a.name, &b.name).then_with(|| natural_cmp(&a.path, &b.path)));
    files
}

#[tauri::command]
pub async fn git_commit(
    path: String,
    files: Vec<String>,
    message: String,
    amend: bool,
) -> Result<(), String> {
    if files.is_empty() && !amend {
        return Err("No files selected".into());
    }
    if message.trim().is_empty() && !amend {
        return Err("Commit message is empty".into());
    }
    crate::blocking(move || {
        let path = repo_root(&path)?;
        if !files.is_empty() {
            git_output(git_at(&path)?.arg("add").arg("--").args(&files))?;
        }
        let mut args = vec!["commit", "-m", &message];
        if amend {
            args.push("--amend");
        }
        run_git(&path, &args)?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn git_log_messages(
    path: String,
    limit: Option<u32>,
) -> Result<Vec<CommitMessageEntry>, String> {
    let n = limit.unwrap_or(20).to_string();
    crate::blocking(move || {
        let out = run_git(
            &path,
            &[
                "log",
                "--format=%x1e%h%x1f%ad%x1f%B",
                "--date=short",
                "-n",
                &n,
            ],
        )?;
        Ok(parse_commit_entries(&out))
    })
    .await
}

fn parse_log_rows(raw: &str) -> Vec<LogRow> {
    let mut rows = Vec::new();
    for chunk in raw.split('\x1e') {
        let chunk = chunk.trim_start_matches('\n');
        if chunk.is_empty() {
            continue;
        }
        let parts: Vec<&str> = chunk.splitn(7, '\x1f').collect();
        if parts.len() < 7 {
            continue;
        }
        rows.push(LogRow {
            short: parts[0].to_string(),
            parents: parts[1].split_whitespace().map(str::to_string).collect(),
            author: parts[2].to_string(),
            committer: parts[3].to_string(),
            date: parts[4].to_string(),
            refs: parts[5].trim().to_string(),
            message: parts[6].trim_end().to_string(),
        });
    }
    rows
}

#[tauri::command]
pub async fn git_log_graph(path: String, limit: Option<u32>) -> Result<Vec<LogRow>, String> {
    let n = limit.unwrap_or(200).to_string();
    crate::blocking(move || {
        let out = run_git(
            &path,
            &[
                "log",
                "--format=%x1e%h%x1f%p%x1f%an%x1f%cn%x1f%ad%x1f%D%x1f%B",
                "--date=format:%Y-%m-%d %H:%M",
                "-n",
                &n,
            ],
        )?;
        Ok(parse_log_rows(&out))
    })
    .await
}

#[tauri::command]
pub async fn git_remote_url(path: String) -> Result<String, String> {
    crate::blocking(move || {
        let names = remote_names(&path);
        let name = if names.iter().any(|n| n == "origin") {
            "origin".to_string()
        } else {
            names.into_iter().next().ok_or("no remote")?
        };
        Ok(run_git(&path, &["remote", "get-url", &name])?
            .trim()
            .to_string())
    })
    .await
}

#[tauri::command]
pub async fn git_unpushed_commits(path: String) -> Result<Vec<CommitMessageEntry>, String> {
    crate::blocking(move || {
        let fmt = "--format=%x1e%h%x1f%ad%x1f%B";
        let out = run_git(&path, &["log", "@{u}..HEAD", fmt, "--date=short"])
            .or_else(|_| run_git(&path, &["log", "-n", "10", fmt, "--date=short"]))?;
        Ok(parse_commit_entries(&out))
    })
    .await
}

fn track_counts(path: &str) -> (u32, u32) {
    run_git(
        path,
        &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
    )
    .ok()
    .and_then(|out| {
        let mut it = out.split_whitespace();
        let behind = it.next()?.parse().ok()?;
        let ahead = it.next()?.parse().ok()?;
        Some((ahead, behind))
    })
    .unwrap_or((0, 0))
}

#[tauri::command]
pub async fn git_branches(path: String) -> Result<BranchSnapshot, String> {
    crate::blocking(move || snapshot(&path)).await
}

#[tauri::command]
pub async fn git_checkout(
    path: String,
    branch: String,
    stash: bool,
) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        let target = match branch.split_once('/') {
            Some((remote, rest)) if remote_names(&path).iter().any(|r| r == remote) => {
                rest.to_string()
            }
            _ => branch.clone(),
        };

        let snap = snapshot(&path)?;
        if snap.current.as_deref() == Some(target.as_str()) {
            return Ok(snap);
        }

        if stash {
            stash_checkout(&path, &target)?;
        } else {
            run_git(&path, &["switch", &target])?;
        }
        snapshot(&path)
    })
    .await
}

fn stash_tip(repo: &str) -> Option<String> {
    run_git(repo, &["rev-parse", "--quiet", "--verify", "refs/stash"])
        .ok()
        .map(|out| out.trim().to_string())
}

fn stash_checkout(repo: &str, target: &str) -> Result<(), String> {
    let before = stash_tip(repo);
    run_git(
        repo,
        &["stash", "push", "--include-untracked", "-m", "panorama: smart checkout"],
    )?;
    let stashed = stash_tip(repo) != before;

    if let Err(e) = run_git(repo, &["switch", target]) {
        if stashed {
            let _ = run_git(repo, &["stash", "pop"]);
        }
        return Err(e);
    }
    if stashed {
        run_git(repo, &["stash", "pop"]).map_err(|e| {
            format!(
                "Checked out {}, but restoring local changes conflicted. They are kept in stash@{{0}}.\n\n{}",
                target, e
            )
        })?;
    }
    Ok(())
}

#[tauri::command]
pub async fn git_fetch(path: String) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        run_git_network(&path, &["fetch", "--prune", "--all"])?;
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_create_branch(
    path: String,
    name: String,
    checkout: bool,
    overwrite: bool,
    start_point: Option<String>,
) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        let name = name.trim();
        if name.is_empty() {
            return Err("Branch name is empty".into());
        }

        let start = start_point
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut args: Vec<&str> = match (checkout, overwrite) {
            (true, true) => vec!["checkout", "-B", name],
            (true, false) => vec!["switch", "-c", name],
            (false, true) => vec!["branch", "-f", name],
            (false, false) => vec!["branch", name],
        };
        if let Some(s) = start {
            args.push(s);
        }
        run_git(&path, &args)?;
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_rename_branch(
    path: String,
    old_name: String,
    new_name: String,
) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err("Branch name is empty".into());
        }
        run_git(&path, &["branch", "-m", old_name.trim(), new_name])?;

        let mut map = read_favorites();
        if let Some((_, list)) = map.iter_mut().find(|(k, _)| paths_equal(k, &path)) {
            if let Some(slot) = list.iter_mut().find(|b| b.as_str() == old_name.trim()) {
                *slot = new_name.to_string();
                let _ = write_favorites(&map);
            }
        }
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_delete_branch(
    path: String,
    full_name: String,
    is_remote: bool,
) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        if is_remote {
            let Some((remote, branch)) = full_name.split_once('/') else {
                return Err(format!("Invalid remote branch: {}", full_name));
            };
            run_git_network(&path, &["push", remote, "--delete", branch])?;
        } else {
            run_git(&path, &["branch", "-D", full_name.trim()])?;
        }

        let mut map = read_favorites();
        if let Some((_, list)) = map.iter_mut().find(|(k, _)| paths_equal(k, &path)) {
            list.retain(|b| b.as_str() != full_name.as_str());
            let _ = write_favorites(&map);
        }
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_resolve_ref(path: String, reference: String) -> Result<String, String> {
    crate::blocking(move || {
        run_git(&path, &["rev-parse", "--verify", "--quiet", reference.trim()])
            .map(|out| out.trim().to_string())
            .map_err(|_| format!("Cannot resolve '{}'", reference.trim()))
    })
    .await
}

#[tauri::command]
pub async fn git_merge_branch(path: String, branch: String) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        run_git(&path, &["merge", branch.trim()])?;
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_rebase_onto(path: String, branch: String) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        run_git(&path, &["rebase", branch.trim()])?;
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_update_branch(path: String, rebase: bool) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        if rebase {
            run_git_network(&path, &["pull", "--rebase"])?;
        } else {
            run_git_network(&path, &["pull", "--ff"])?;
        }
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_push_current(path: String) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        if let Err(e) = run_git_network(&path, &["push"]) {
            let needs_upstream = e.contains("no upstream") || e.contains("set-upstream");
            let Some(current) = head_name(&path).filter(|_| needs_upstream) else {
                return Err(e);
            };
            let Some(remote) = push_remote(&path) else {
                return Err(e);
            };
            run_git_network(&path, &["push", "--set-upstream", &remote, &current])?;
        }
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_set_upstream(
    path: String,
    branch: String,
    upstream: Option<String>,
) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        match upstream.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(up) => run_git(
                &path,
                &[
                    "branch",
                    &format!("--set-upstream-to={}", up),
                    branch.trim(),
                ],
            )?,
            None => run_git(&path, &["branch", "--unset-upstream", branch.trim()])?,
        };
        snapshot(&path)
    })
    .await
}

#[tauri::command]
pub async fn git_compare_with_current(
    path: String,
    branch: String,
) -> Result<Vec<CommitInfo>, String> {
    crate::blocking(move || {
        let current = head_name(&path).unwrap_or_else(|| "HEAD".into());
        let range = format!("{}..{}", current, branch.trim());
        let out = run_git(
            &path,
            &[
                "log",
                "--format=%H%x00%h%x00%s%x00%an%x00%ad",
                "--date=short",
                &range,
            ],
        )?;

        let mut commits = Vec::new();
        for line in out.lines() {
            let parts: Vec<&str> = line.splitn(5, '\u{0}').collect();
            if parts.len() < 5 {
                continue;
            }
            commits.push(CommitInfo {
                hash: parts[0].to_string(),
                short: parts[1].to_string(),
                subject: parts[2].to_string(),
                author: parts[3].to_string(),
                date: parts[4].to_string(),
            });
        }
        Ok(commits)
    })
    .await
}

#[tauri::command]
pub async fn git_toggle_branch_favorite(
    path: String,
    full_name: String,
) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        let mut map = read_favorites();
        let key = map
            .keys()
            .find(|k| paths_equal(k, &path))
            .cloned()
            .unwrap_or_else(|| path.clone());
        let entry = map.entry(key).or_insert_with(default_favorites);
        match entry.iter().position(|b| b == &full_name) {
            Some(pos) => {
                entry.remove(pos);
            }
            None => entry.push(full_name),
        }
        write_favorites(&map)?;
        snapshot(&path)
    })
    .await
}

#[derive(Serialize)]
pub struct FileDiff {
    old: String,
    new: String,
    binary: bool,
    too_large: bool,
    crlf: bool,
    old_crlf: bool,
}

const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;

impl FileDiff {
    fn withheld(binary: bool, too_large: bool) -> Self {
        FileDiff {
            old: String::new(),
            new: String::new(),
            binary,
            too_large,
            crlf: false,
            old_crlf: false,
        }
    }

    fn text(old: String, new: String) -> Self {
        FileDiff {
            crlf: new.contains("\r\n"),
            old_crlf: old.contains("\r\n"),
            old: old.replace("\r\n", "\n"),
            new: new.replace("\r\n", "\n"),
            binary: false,
            too_large: false,
        }
    }
}

fn is_binary(text: &[u8]) -> bool {
    text.iter().take(8000).any(|b| *b == 0)
}

fn show_bytes(repo: &str, spec: &str) -> Vec<u8> {
    let Ok(out) = git_at(repo).and_then(|mut cmd| cmd.args(["show", spec]).output().map_err(|e| e.to_string()))
    else {
        return Vec::new();
    };
    if out.status.success() {
        out.stdout
    } else {
        Vec::new()
    }
}

#[tauri::command]
pub async fn git_blob(
    path: String,
    file: String,
    old: bool,
    commit: Option<String>,
    base: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let bytes = crate::blocking(move || match (commit, old) {
        (Some(commit), true) => {
            let source = commit_changes(&path, &commit)
                .unwrap_or_default()
                .into_iter()
                .find(|(_, _, to)| *to == file)
                .map(|(_, from, _)| from)
                .unwrap_or_else(|| file.clone());
            show_bytes(&path, &format!("{}^:{}", commit, source))
        }
        (Some(commit), false) => show_bytes(&path, &format!("{}:{}", commit, file)),
        (None, true) => {
            let base = base.as_deref().unwrap_or("HEAD");
            let head = show_bytes(&path, &format!("{}:{}", base, file));
            if !head.is_empty() {
                return head;
            }
            match rename_source(&path, base, &file) {
                Some(from) => show_bytes(&path, &format!("{}:{}", base, from)),
                None => Vec::new(),
            }
        }
        (None, false) => fs::read(PathBuf::from(&path).join(&file)).unwrap_or_default(),
    })
    .await;
    Ok(tauri::ipc::Response::new(bytes))
}

fn rename_source(repo: &str, base: &str, file: &str) -> Option<String> {
    let out = run_git(repo, &["diff", "-M", "--name-status", base, "--"]).ok()?;
    name_status_rows(&out)
        .into_iter()
        .find(|(status, _, to)| status.starts_with('R') && to == file)
        .map(|(_, from, _)| from)
}

fn commit_changes(repo: &str, commit: &str) -> Result<Vec<(String, String, String)>, String> {
    let out = run_git(
        repo,
        &[
            "diff-tree",
            "-r",
            "-M",
            "-m",
            "--first-parent",
            "--root",
            "--no-commit-id",
            "--name-status",
            commit,
        ],
    )?;
    Ok(name_status_rows(&out))
}

fn name_status_rows(out: &str) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    for line in out.lines().filter(|l| !l.is_empty()) {
        let mut cols = line.split('\t');
        let Some(status) = cols.next() else { continue };
        let Some(first) = cols.next() else { continue };
        let renamed = status.starts_with('R') || status.starts_with('C');
        let to = if renamed {
            cols.next().unwrap_or(first)
        } else {
            first
        };
        rows.push((status.to_string(), first.to_string(), to.to_string()));
    }
    rows
}

fn change_entries(repo: &str, rows: Vec<(String, String, String)>) -> Vec<FileChange> {
    let mut entries = Vec::new();
    for (status, from, to) in rows {
        let (name, dir) = split_name_dir(&to);
        let renamed = status.starts_with('R') || status.starts_with('C');
        entries.push(FileChange {
            repo: repo.to_string(),
            path: to,
            name,
            dir,
            status_index: status.chars().next().unwrap_or('M').to_string(),
            status_worktree: " ".to_string(),
            is_untracked: false,
            rename_from: renamed.then_some(from),
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    entries
}

#[tauri::command]
pub async fn git_commit_files(path: String, commit: String) -> Result<Vec<FileChange>, String> {
    crate::blocking(move || Ok(change_entries(&path, commit_changes(&path, &commit)?))).await
}

#[tauri::command]
pub async fn git_diff_with_ref(path: String, reference: String) -> Result<Vec<FileChange>, String> {
    crate::blocking(move || {
        let out = run_git(&path, &["diff", "-M", "--name-status", reference.trim(), "--"])?;
        Ok(change_entries(&path, name_status_rows(&out)))
    })
    .await
}

#[tauri::command]
pub async fn git_commit_diff_file(
    path: String,
    commit: String,
    file: String,
) -> Result<FileDiff, String> {
    crate::blocking(move || Ok(commit_file_diff(&path, &commit, &file))).await
}

fn commit_file_diff(path: &str, commit: &str, file: &str) -> FileDiff {
    let source = commit_changes(path, commit)
        .unwrap_or_default()
        .into_iter()
        .find(|(_, _, to)| to == file)
        .map(|(_, from, _)| from)
        .unwrap_or_else(|| file.to_string());

    let old = run_git(path, &["show", &format!("{}^:{}", commit, source)]).unwrap_or_default();
    let new = run_git(path, &["show", &format!("{}:{}", commit, file)]).unwrap_or_default();

    if is_binary(old.as_bytes()) || is_binary(new.as_bytes()) {
        return FileDiff::withheld(true, false);
    }
    if old.len() > MAX_DIFF_BYTES || new.len() > MAX_DIFF_BYTES {
        return FileDiff::withheld(false, true);
    }
    FileDiff::text(old, new)
}

#[tauri::command]
pub async fn git_diff_file(
    path: String,
    file: String,
    base: Option<String>,
) -> Result<FileDiff, String> {
    crate::blocking(move || Ok(working_file_diff(&path, &file, base))).await
}

fn working_file_diff(path: &str, file: &str, base: Option<String>) -> FileDiff {
    let base = base.unwrap_or_else(|| "HEAD".into());
    let mut old = run_git(path, &["show", &format!("{}:{}", base, file)]).unwrap_or_default();

    if old.is_empty() {
        if let Some(from) = rename_source(path, &base, file) {
            old = run_git(path, &["show", &format!("{}:{}", base, from)]).unwrap_or_default();
        }
    }

    let full = PathBuf::from(path).join(file);
    let size = fs::metadata(&full).map(|m| m.len() as usize).unwrap_or(0);
    if old.len() > MAX_DIFF_BYTES || size > MAX_DIFF_BYTES {
        let head = fs::File::open(&full)
            .and_then(|f| {
                let mut buf = Vec::new();
                f.take(8000).read_to_end(&mut buf).map(|_| buf)
            })
            .unwrap_or_default();
        return FileDiff::withheld(is_binary(&head) || is_binary(old.as_bytes()), true);
    }

    let bytes = fs::read(&full).unwrap_or_default();
    if is_binary(&bytes) || is_binary(old.as_bytes()) {
        return FileDiff::withheld(true, false);
    }
    FileDiff::text(old, String::from_utf8_lossy(&bytes).into_owned())
}

static NEXT_WATCH: AtomicU32 = AtomicU32::new(1);

fn watchers() -> &'static Mutex<HashMap<u32, RecommendedWatcher>> {
    static WATCHERS: OnceLock<Mutex<HashMap<u32, RecommendedWatcher>>> = OnceLock::new();
    WATCHERS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[tauri::command]
pub async fn git_watch_file(
    app: tauri::AppHandle,
    path: String,
    file: String,
) -> Result<u32, String> {
    let full = PathBuf::from(&path).join(&file);
    let dir = full.parent().ok_or("no parent dir")?.to_path_buf();
    let name = full.file_name().ok_or("no file name")?.to_os_string();
    let git_dir = PathBuf::from(&path).join(".git");

    let mut watcher =
        notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
            let Ok(event) = res else { return };
            if event.kind.is_access() {
                return;
            }
            let relevant = event.paths.iter().any(|p| {
                p.file_name()
                    .is_some_and(|n| n == name || n == "HEAD" || n == "index")
            });
            if relevant {
                let _ = app.emit(
                    "diff:changed",
                    serde_json::json!({ "root": path, "file": file }),
                );
            }
        })
        .map_err(|e| e.to_string())?;

    watcher
        .watch(&dir, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    if git_dir.is_dir() {
        let _ = watcher.watch(&git_dir, RecursiveMode::NonRecursive);
    }

    let id = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
    watchers().lock().unwrap().insert(id, watcher);
    Ok(id)
}

#[tauri::command]
pub async fn git_unwatch_file(id: u32) {
    watchers().lock().unwrap().remove(&id);
}

#[derive(Serialize, Clone)]
pub struct RepoState {
    root: String,
    branch: Option<String>,
    head: Option<String>,
    state: Option<&'static str>,
    step: Option<u32>,
    total: Option<u32>,
    ahead: u32,
    behind: u32,
}

struct GitDirs {
    root: String,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

struct RepoWatch {
    refs: usize,
    _watcher: RecommendedWatcher,
}

const REPO_DEBOUNCE: Duration = Duration::from_millis(300);
const REPO_MAX_WAIT: Duration = Duration::from_millis(1500);
const REPO_ENTRIES: [&str; 11] = [
    "HEAD",
    "ORIG_HEAD",
    "FETCH_HEAD",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "packed-refs",
    "config",
    "refs",
    "rebase-merge",
    "rebase-apply",
];

fn repo_watches() -> &'static Mutex<HashMap<String, RepoWatch>> {
    static REPO_WATCHES: OnceLock<Mutex<HashMap<String, RepoWatch>>> = OnceLock::new();
    REPO_WATCHES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn git_dirs(path: &str) -> Result<GitDirs, String> {
    let out = run_git(
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
    )?;
    let mut lines = out.lines().map(str::trim);
    let (Some(root), Some(git_dir), Some(common_dir)) = (lines.next(), lines.next(), lines.next())
    else {
        return Err(format!("Not a git work tree: {}", path));
    };
    Ok(GitDirs {
        root: root.to_string(),
        git_dir: PathBuf::from(git_dir),
        common_dir: PathBuf::from(common_dir),
    })
}

fn operation_state(git_dir: &Path) -> Option<&'static str> {
    if git_dir.join("MERGE_HEAD").exists() {
        return Some("merging");
    }
    if git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir() {
        return Some("rebasing");
    }
    if git_dir.join("CHERRY_PICK_HEAD").exists() {
        return Some("cherry-picking");
    }
    if git_dir.join("REVERT_HEAD").exists() {
        return Some("reverting");
    }
    None
}

fn rebase_branch(git_dir: &Path) -> Option<String> {
    ["rebase-merge", "rebase-apply"]
        .iter()
        .find_map(|dir| fs::read_to_string(git_dir.join(dir).join("head-name")).ok())
        .map(|raw| raw.trim().trim_start_matches("refs/heads/").to_string())
        .filter(|name| !name.is_empty() && name != "detached HEAD")
}

fn rebase_progress(git_dir: &Path) -> Option<(u32, u32)> {
    let read = |dir: &str, file: &str| -> Option<u32> {
        fs::read_to_string(git_dir.join(dir).join(file))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    read("rebase-merge", "msgnum")
        .zip(read("rebase-merge", "end"))
        .or_else(|| read("rebase-apply", "next").zip(read("rebase-apply", "last")))
}

fn read_repo_state(dirs: &GitDirs) -> RepoState {
    let root = dirs.root.as_str();
    let (ahead, behind) = track_counts(root);
    let progress = rebase_progress(&dirs.git_dir);
    RepoState {
        root: dirs.root.clone(),
        branch: head_name(root).or_else(|| rebase_branch(&dirs.git_dir)),
        head: run_git(root, &["rev-parse", "--short=7", "HEAD"])
            .ok()
            .map(|out| out.trim().to_string())
            .filter(|h| !h.is_empty()),
        state: operation_state(&dirs.git_dir),
        step: progress.map(|(step, _)| step),
        total: progress.map(|(_, total)| total),
        ahead,
        behind,
    }
}

#[tauri::command]
pub async fn git_operation(path: String, action: String) -> Result<BranchSnapshot, String> {
    crate::blocking(move || {
        let dirs = git_dirs(&path)?;
        let command = match operation_state(&dirs.git_dir) {
            Some("merging") => "merge",
            Some("rebasing") => "rebase",
            Some("cherry-picking") => "cherry-pick",
            Some("reverting") => "revert",
            _ => return Err("No merge, rebase, cherry-pick or revert in progress".into()),
        };
        let flag = match action.as_str() {
            "continue" => "--continue",
            "abort" => "--abort",
            "skip" if command != "merge" => "--skip",
            _ => return Err(format!("Cannot {} a {}", action, command)),
        };
        run_git_without_editor(&path, &[command, flag])?;
        snapshot(&path)
    })
    .await
}

fn is_repo_event(path: &Path, dirs: &[PathBuf; 2]) -> bool {
    if path.extension().is_some_and(|ext| ext == "lock") {
        return false;
    }
    dirs.iter().any(|dir| {
        path.strip_prefix(dir)
            .ok()
            .and_then(|rel| rel.components().next())
            .is_some_and(|first| REPO_ENTRIES.iter().any(|name| first.as_os_str() == *name))
    })
}

fn spawn_repo_watcher(app: tauri::AppHandle, dirs: GitDirs) -> Result<RecommendedWatcher, String> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let roots = [dirs.git_dir.clone(), dirs.common_dir.clone()];
    let mut watcher =
        notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
            let Ok(event) = res else { return };
            if event.kind.is_access() {
                return;
            }
            if event.paths.iter().any(|p| is_repo_event(p, &roots)) {
                let _ = tx.send(());
            }
        })
        .map_err(|e| e.to_string())?;

    watcher
        .watch(&dirs.git_dir, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    if dirs.common_dir != dirs.git_dir {
        watcher
            .watch(&dirs.common_dir, RecursiveMode::NonRecursive)
            .map_err(|e| e.to_string())?;
    }
    let refs = dirs.common_dir.join("refs");
    if refs.is_dir() {
        watcher
            .watch(&refs, RecursiveMode::Recursive)
            .map_err(|e| e.to_string())?;
    }

    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            let first = Instant::now();
            while first.elapsed() < REPO_MAX_WAIT && rx.recv_timeout(REPO_DEBOUNCE).is_ok() {}
            let _ = app.emit("git:repo", read_repo_state(&dirs));
        }
    });
    Ok(watcher)
}

#[tauri::command]
pub async fn git_watch_repo(app: tauri::AppHandle, path: String) -> Result<RepoState, String> {
    crate::blocking(move || {
        let dirs = git_dirs(&path)?;
        let state = read_repo_state(&dirs);
        let mut map = repo_watches().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(watch) = map.get_mut(&dirs.root) {
            watch.refs += 1;
            return Ok(state);
        }
        let root = dirs.root.clone();
        let watcher = spawn_repo_watcher(app, dirs)?;
        map.insert(root, RepoWatch { refs: 1, _watcher: watcher });
        Ok(state)
    })
    .await
}

#[tauri::command]
pub async fn git_unwatch_repo(root: String) {
    let mut map = repo_watches().lock().unwrap_or_else(|e| e.into_inner());
    let Some(watch) = map.get_mut(&root) else { return };
    watch.refs = watch.refs.saturating_sub(1);
    if watch.refs == 0 {
        map.remove(&root);
    }
}

#[tauri::command]
pub async fn git_rollback_file(path: String, file: String) -> Result<(), String> {
    crate::blocking(move || rollback_file(&path, &file)).await
}

fn rollback_file(path: &str, file: &str) -> Result<(), String> {
    if run_git(path, &["cat-file", "-e", &format!("HEAD:{}", file)]).is_ok() {
        run_git(path, &["checkout", "HEAD", "--", file])?;
        return Ok(());
    }
    let _ = run_git(path, &["rm", "--cached", "--force", "--", file]);
    let full = PathBuf::from(path).join(file);
    if full.is_dir() {
        fs::remove_dir_all(&full).map_err(|e| e.to_string())
    } else {
        fs::remove_file(&full).map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn git_add_ignore(path: String, pattern: String, local: bool) -> Result<(), String> {
    crate::blocking(move || add_ignore(&path, &pattern, local)).await
}

fn add_ignore(path: &str, pattern: &str, local: bool) -> Result<(), String> {
    let file = if local {
        let dir = run_git(path, &["rev-parse", "--git-common-dir"])?;
        let mut base = PathBuf::from(dir.trim());
        if base.is_relative() {
            base = PathBuf::from(path).join(base);
        }
        let info = base.join("info");
        fs::create_dir_all(&info).map_err(|e| e.to_string())?;
        info.join("exclude")
    } else {
        PathBuf::from(path).join(".gitignore")
    };
    let existing = fs::read_to_string(&file).unwrap_or_default();
    let line = format!("/{}", pattern.trim_start_matches('/'));
    if existing.lines().any(|l| l.trim() == line) {
        return Ok(());
    }
    let mut out = existing;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&line);
    out.push('\n');
    crate::store::write_atomic(&file, out.as_bytes())
}

#[tauri::command]
pub async fn git_revert_hunk(
    path: String,
    file: String,
    content: String,
    crlf: bool,
) -> Result<(), String> {
    let full = PathBuf::from(&path).join(&file);
    let text = if crlf {
        content.replace('\n', "\r\n")
    } else {
        content
    };
    crate::store::write_atomic(&full, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_MAGIC: &[u8] = &[0x89, b'P', b'N', b'G'];

    #[cfg(windows)]
    #[test]
    fn run_command_returns_when_a_leftover_child_holds_the_pipe() {
        let mut command = crate::hidden_command("cmd");
        command.args(["/C", "echo ready & start /B ping -n 15 127.0.0.1"]);
        let started = Instant::now();
        let out = run_command(&mut command, LOCAL_TIMEOUT).ok().unwrap_or_default();
        assert!(started.elapsed() < Duration::from_secs(8));
        assert!(out.contains("ready"));
    }

    #[test]
    fn show_bytes_keeps_binary_content_intact() {
        let repo = env!("CARGO_MANIFEST_DIR");
        let png = show_bytes(repo, "HEAD:app-icon.png");
        assert_eq!(&png[..4], PNG_MAGIC);
    }

    #[test]
    fn scan_repos_finds_nested_repos_and_skips_noise() {
        let base = std::env::temp_dir().join("panorama-scan-test");
        let _ = fs::remove_dir_all(&base);
        for dir in [
            "api/.git",
            "front/.git",
            "broken/.git/objects",
            "infra/spoke/.git",
            "node_modules/dep/.git",
            "AppData/Local/Temp/orch-x/repo/.git",
            "api/sub/.git",
            "plain/src",
        ] {
            fs::create_dir_all(base.join(dir)).unwrap();
            if dir.ends_with(".git") {
                fs::write(base.join(dir).join("HEAD"), "ref: refs/heads/main\n").unwrap();
            }
        }

        let mut found = Vec::new();
        scan_repos(&base, 5, &mut found);
        found.sort();

        let names: Vec<String> = found.iter().map(|p| basename(p)).collect();
        assert_eq!(names, vec!["api", "front", "spoke"]);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_repos_stops_past_the_cap() {
        let base = std::env::temp_dir().join("panorama-scan-cap-test");
        let _ = fs::remove_dir_all(&base);
        for i in 0..MAX_NESTED_REPOS + 10 {
            fs::create_dir_all(base.join(format!("r{i}/.git"))).unwrap();
            fs::write(base.join(format!("r{i}/.git/HEAD")), "ref: refs/heads/main\n").unwrap();
        }

        let mut found = Vec::new();
        scan_repos(&base, 5, &mut found);
        assert_eq!(found.len(), MAX_NESTED_REPOS + 1);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn empty_repo_path_never_reaches_git() {
        assert!(run_git("", &["status"]).is_err());
        assert!(repo_root("  ").is_err());
        assert!(status_snapshot("", None).is_err());
    }
}
