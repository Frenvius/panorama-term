use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chat_process::{hidden_command, output_within};
use chat_session::SessionId;
use serde::Serialize;

pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);
const RESTORE_TIMEOUT: Duration = Duration::from_secs(60);
const GIT_TIMEOUT: Duration = RESTORE_TIMEOUT;
pub const DIFF_CAP_BYTES: usize = 1024 * 1024;
const CHECKPOINT_MESSAGE: &str = "panorama chat checkpoint";
const CHECKPOINT_AUTHOR: &str = "Panorama";
const CHECKPOINT_EMAIL: &str = "chat-checkpoints@panorama.local";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointPhase {
    Start,
    End,
}

impl CheckpointPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TurnStats {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileStat {
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnFiles {
    pub turn: usize,
    pub files: Vec<FileStat>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnDiff {
    pub files: Vec<TurnDiffFile>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnDiffFile {
    pub path: String,
    pub status: String,
    pub patch: String,
}

fn ref_name(session_id: &SessionId, turn: usize, phase: CheckpointPhase) -> String {
    format!("refs/panorama/chat/{session_id}/{turn}/{}", phase.as_str())
}

fn git_run(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    git_run_within(GIT_TIMEOUT, dir, args, env)
}

fn git_run_within(timeout: Duration, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut command = hidden_command("git");
    command.arg("-C").arg(dir).args(["-c", "core.quotepath=off"]);
    for (key, value) in env {
        command.env(key, value);
    }
    command.args(args);
    let output = output_within(&mut command, timeout).map_err(|error| format!("git: {error}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if message.is_empty() { "git failed".to_string() } else { message })
}

fn repo_root(cwd: &Path) -> Result<PathBuf, String> {
    if !cwd.is_dir() {
        return Err("cwd does not exist".to_string());
    }
    let raw = git_run(cwd, &["rev-parse", "--show-toplevel"], &[])?;
    Ok(PathBuf::from(String::from_utf8_lossy(&raw).trim()))
}

fn temp_index_path(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let serial = COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "panorama-chat-index-{tag}-{}-{nanos}-{serial}",
        std::process::id()
    ))
}

fn with_timeout<T, F>(timeout: Duration, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.recv_timeout(timeout)
        .map_err(|_| format!("git checkpoint timed out after {}s", timeout.as_secs()))?
}

fn ref_sha(top: &Path, session_id: &SessionId, turn: usize, phase: CheckpointPhase) -> Result<String, String> {
    let name = ref_name(session_id, turn, phase);
    let raw = git_run(top, &["rev-parse", "--verify", &name], &[])?;
    Ok(String::from_utf8_lossy(&raw).trim().to_string())
}

pub fn capture(
    cwd: &Path,
    session_id: &SessionId,
    turn: usize,
    phase: CheckpointPhase,
) -> Result<(), String> {
    let started = Instant::now();
    let owned_cwd = cwd.to_path_buf();
    let owned_session = *session_id;
    let result = with_timeout(CAPTURE_TIMEOUT, move || capture_inner(owned_cwd, owned_session, turn, phase));
    match &result {
        Ok(()) => log::info!(
            "chat checkpoint {} for turn {turn} took {:?}",
            phase.as_str(),
            started.elapsed()
        ),
        Err(error) => log::warn!(
            "chat checkpoint {} for turn {turn} failed: {error}",
            phase.as_str()
        ),
    }
    result
}

fn capture_inner(cwd: PathBuf, session_id: SessionId, turn: usize, phase: CheckpointPhase) -> Result<(), String> {
    let top = repo_root(&cwd)?;
    let index = temp_index_path(phase.as_str());
    seed_index_from_repo(&top, &index);
    let result = capture_with_index(&top, &session_id, turn, phase, &index);
    let _ = std::fs::remove_file(&index);
    result
}

fn seed_index_from_repo(top: &Path, index: &Path) {
    let Ok(raw) = git_run(top, &["rev-parse", "--path-format=absolute", "--git-path", "index"], &[]) else {
        return;
    };
    let repo_index = PathBuf::from(String::from_utf8_lossy(&raw).trim());
    if repo_index.is_file() {
        let _ = std::fs::copy(repo_index, index);
    }
}

fn capture_with_index(
    top: &Path,
    session_id: &SessionId,
    turn: usize,
    phase: CheckpointPhase,
    index: &Path,
) -> Result<(), String> {
    let index_path = index.to_string_lossy().into_owned();
    let index_env = [("GIT_INDEX_FILE", index_path.as_str())];
    git_run_within(CAPTURE_TIMEOUT, top, &["add", "-A"], &index_env)?;
    let tree = String::from_utf8_lossy(&git_run(top, &["write-tree"], &index_env)?).trim().to_string();
    let mut args = vec!["commit-tree".to_string(), tree];
    if let Ok(parent) = git_run(top, &["rev-parse", "--verify", "HEAD"], &[]) {
        let parent = String::from_utf8_lossy(&parent).trim().to_string();
        if !parent.is_empty() {
            args.push("-p".to_string());
            args.push(parent);
        }
    }
    args.push("-m".to_string());
    args.push(CHECKPOINT_MESSAGE.to_string());
    let identity_env = [
        ("GIT_AUTHOR_NAME", CHECKPOINT_AUTHOR),
        ("GIT_AUTHOR_EMAIL", CHECKPOINT_EMAIL),
        ("GIT_COMMITTER_NAME", CHECKPOINT_AUTHOR),
        ("GIT_COMMITTER_EMAIL", CHECKPOINT_EMAIL),
    ];
    let owned: Vec<&str> = args.iter().map(String::as_str).collect();
    let sha = String::from_utf8_lossy(&git_run(top, &owned, &identity_env)?).trim().to_string();
    let name = ref_name(session_id, turn, phase);
    git_run(top, &["update-ref", &name, &sha], &[])?;
    Ok(())
}

pub fn capture_end(cwd: &Path, session_id: &SessionId, turn: usize) -> Result<TurnStats, String> {
    capture(cwd, session_id, turn, CheckpointPhase::End)?;
    turn_stats(cwd, session_id, turn)
}

pub fn has_ref(cwd: &Path, session_id: &SessionId, turn: usize, phase: CheckpointPhase) -> bool {
    repo_root(cwd).is_ok_and(|top| ref_sha(&top, session_id, turn, phase).is_ok())
}

pub fn capture_end_range(
    cwd: &Path,
    session_id: &SessionId,
    first: usize,
    last: usize,
) -> Result<TurnStats, String> {
    capture(cwd, session_id, last, CheckpointPhase::End)?;
    if first < last {
        let top = repo_root(cwd)?;
        let sha = ref_sha(&top, session_id, last, CheckpointPhase::End)?;
        for turn in first..last {
            let name = ref_name(session_id, turn, CheckpointPhase::End);
            git_run(&top, &["update-ref", &name, &sha], &[])?;
        }
    }
    turn_stats(cwd, session_id, first)
}

pub fn turn_stats(cwd: &Path, session_id: &SessionId, turn: usize) -> Result<TurnStats, String> {
    let top = repo_root(cwd)?;
    let start = ref_sha(&top, session_id, turn, CheckpointPhase::Start)?;
    let end = ref_sha(&top, session_id, turn, CheckpointPhase::End)?;
    let raw = git_run(&top, &["diff", "--numstat", &start, &end], &[])?;
    let files = parse_numstat(&raw);
    Ok(TurnStats {
        files: files.len(),
        added: files.iter().map(|file| file.added).sum(),
        removed: files.iter().map(|file| file.removed).sum(),
    })
}

// Binary files report "-" for both counts and are kept with zero lines.
fn parse_numstat(raw: &[u8]) -> Vec<FileStat> {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let added = parts.next()?.parse().unwrap_or(0);
            let removed = parts.next()?.parse().unwrap_or(0);
            let path = parts.next()?.to_string();
            Some(FileStat { path, added, removed })
        })
        .collect()
}

pub fn turn_files(cwd: &Path, session_id: &SessionId, turns: &[usize]) -> Result<Vec<TurnFiles>, String> {
    let top = repo_root(cwd)?;
    let mut out = Vec::new();
    for &turn in turns {
        let start = ref_name(session_id, turn, CheckpointPhase::Start);
        let end = ref_name(session_id, turn, CheckpointPhase::End);
        match git_run(&top, &["diff", "--numstat", "--no-renames", &start, &end], &[]) {
            Ok(raw) => {
                let mut files = parse_numstat(&raw);
                for file in &mut files {
                    file.path = format!("{}/{}", top.display(), file.path);
                }
                out.push(TurnFiles { turn, files });
            }
            Err(error) => log::warn!("chat files of turn {turn} unavailable: {error}"),
        }
    }
    Ok(out)
}

pub fn turn_diff(cwd: &Path, session_id: &SessionId, turn: usize) -> Result<TurnDiff, String> {
    let top = repo_root(cwd)?;
    let start = ref_sha(&top, session_id, turn, CheckpointPhase::Start)?;
    let end = ref_sha(&top, session_id, turn, CheckpointPhase::End)?;
    let name_status = git_run(&top, &["diff", "--name-status", &start, &end], &[])?;
    let entries = parse_name_status(&name_status);
    let mut files = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    for (status, path) in entries {
        let patch = String::from_utf8_lossy(&git_run(&top, &["diff", &start, &end, "--", &path], &[])?).into_owned();
        if total + patch.len() > DIFF_CAP_BYTES {
            truncated = true;
            break;
        }
        total += patch.len();
        files.push(TurnDiffFile { path, status, patch });
    }
    Ok(TurnDiff { files, truncated })
}

fn parse_name_status(raw: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let status = parts.next()?.split_whitespace().next()?;
            let status: String = status.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            let path = parts.last()?.to_string();
            (!status.is_empty() && !path.is_empty()).then_some((status, path))
        })
        .collect()
}

pub fn restore_files(cwd: &Path, session_id: &SessionId, turn: usize) -> Result<(), String> {
    let started = Instant::now();
    let owned_cwd = cwd.to_path_buf();
    let owned_session = *session_id;
    let result = with_timeout(RESTORE_TIMEOUT, move || restore_inner(owned_cwd, owned_session, turn));
    match &result {
        Ok(()) => log::info!("chat restore for turn {turn} took {:?}", started.elapsed()),
        Err(error) => log::warn!("chat restore for turn {turn} failed: {error}"),
    }
    result
}

fn restore_inner(cwd: PathBuf, session_id: SessionId, turn: usize) -> Result<(), String> {
    let top = repo_root(&cwd)?;
    let start = ref_sha(&top, &session_id, turn, CheckpointPhase::Start)?;
    let restore_index = temp_index_path("restore");
    let current_index = temp_index_path("current");
    let result = restore_with_indexes(&top, &start, &restore_index, &current_index);
    let _ = std::fs::remove_file(&restore_index);
    let _ = std::fs::remove_file(&current_index);
    result
}

fn restore_with_indexes(top: &Path, start: &str, restore_index: &Path, current_index: &Path) -> Result<(), String> {
    let restore_path = restore_index.to_string_lossy().into_owned();
    let restore_env = [("GIT_INDEX_FILE", restore_path.as_str())];
    git_run(top, &["read-tree", start], &restore_env)?;
    git_run(top, &["checkout-index", "-a", "-f"], &restore_env)?;
    let current_path = current_index.to_string_lossy().into_owned();
    let current_env = [("GIT_INDEX_FILE", current_path.as_str())];
    git_run(top, &["add", "-A"], &current_env)?;
    let current_tree = String::from_utf8_lossy(&git_run(top, &["write-tree"], &current_env)?).trim().to_string();
    let added = git_run(top, &["diff", "--name-status", "--diff-filter=A", start, &current_tree], &[])?;
    for line in String::from_utf8_lossy(&added).lines() {
        let Some(path) = line.split('\t').last().map(str::trim).filter(|path| !path.is_empty()) else {
            continue;
        };
        if let Err(error) = std::fs::remove_file(top.join(path)) {
            log::warn!("chat restore could not delete {}: {error}", path);
        }
    }
    Ok(())
}

pub fn prune_refs_from(cwd: &Path, session_id: &SessionId, from_turn: usize) {
    let prefix = format!("refs/panorama/chat/{session_id}/");
    let Ok(raw) = git_run(cwd, &["for-each-ref", "--format=%(refname)", &prefix], &[]) else {
        return;
    };
    for name in String::from_utf8_lossy(&raw).lines() {
        let turn = name.rsplit('/').nth(1).and_then(|part| part.parse::<usize>().ok());
        if turn.is_some_and(|value| value >= from_turn) {
            if let Err(error) = git_run(cwd, &["update-ref", "-d", name], &[]) {
                log::warn!("failed to prune checkpoint ref {name}: {error}");
            }
        }
    }
}

// No session delete path exists yet; kept for when one is added.
#[allow(dead_code)]
pub fn delete_session_refs(cwd: &Path, session_id: &SessionId) -> Result<(), String> {
    let prefix = format!("refs/panorama/chat/{session_id}/");
    let raw = git_run(cwd, &["for-each-ref", "--format=%(refname)", &prefix], &[])?;
    for name in String::from_utf8_lossy(&raw).lines() {
        git_run(cwd, &["update-ref", "-d", name], &[])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let serial = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("panorama-checkpoint-{label}-{nanos}-{serial}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = hidden_command("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@panorama.local"])
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed in {}", dir.display());
    }

    fn git_text(dir: &Path, args: &[&str]) -> String {
        let raw = git_run(dir, args, &[]).unwrap();
        String::from_utf8_lossy(&raw).to_string()
    }

    fn setup_repo() -> (PathBuf, SessionId) {
        let dir = temp_dir("repo");
        git(&dir, &["init"]);
        git(&dir, &["config", "core.autocrlf", "false"]);
        std::fs::write(dir.join("tracked.txt"), "one\n").unwrap();
        std::fs::write(dir.join("removed.txt"), "bye\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-m", "init"]);
        (dir, SessionId::new())
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn capture_start_refs_the_worktree_without_touching_head_or_index() {
        let (dir, sid) = setup_repo();
        let head = git_text(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        let head_tree = git_text(&dir, &["rev-parse", "HEAD^{tree}"]).trim().to_string();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        let start = ref_sha(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        let start_tree = format!("{start}^{{tree}}");
        let start_parent = format!("{start}^");
        assert_eq!(git_text(&dir, &["rev-parse", &start_tree]).trim(), head_tree);
        assert_eq!(git_text(&dir, &["rev-parse", &start_parent]).trim(), head);
        assert_eq!(git_text(&dir, &["rev-parse", "HEAD"]).trim(), head);
        assert!(git_text(&dir, &["status", "--porcelain"]).trim().is_empty());
        cleanup(&dir);
    }

    #[test]
    fn capture_end_counts_changes_from_numstat() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        std::fs::write(dir.join("tracked.txt"), "two\nthree\n").unwrap();
        std::fs::remove_file(dir.join("removed.txt")).unwrap();
        std::fs::write(dir.join("created.txt"), "new\n").unwrap();
        let stats = capture_end(&dir, &sid, 0).unwrap();
        assert_eq!(stats.files, 3);
        assert_eq!(stats.added, 3);
        assert_eq!(stats.removed, 2);
        cleanup(&dir);
    }

    #[test]
    fn turn_diff_reports_statuses_and_patches() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        std::fs::write(dir.join("tracked.txt"), "two\n").unwrap();
        std::fs::remove_file(dir.join("removed.txt")).unwrap();
        std::fs::write(dir.join("created.txt"), "new\n").unwrap();
        capture_end(&dir, &sid, 0).unwrap();
        let diff = turn_diff(&dir, &sid, 0).unwrap();
        assert!(!diff.truncated);
        assert_eq!(diff.files.len(), 3);
        let by_path: std::collections::HashMap<&str, &str> = diff
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.status.as_str()))
            .collect();
        assert_eq!(by_path.get("tracked.txt"), Some(&"M"));
        assert_eq!(by_path.get("removed.txt"), Some(&"D"));
        assert_eq!(by_path.get("created.txt"), Some(&"A"));
        assert!(diff.files.iter().all(|file| !file.patch.is_empty()));
        cleanup(&dir);
    }

    #[test]
    fn turn_files_lists_each_turn_and_skips_missing_ones() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        std::fs::write(dir.join("tracked.txt"), "two\nthree\n").unwrap();
        capture_end(&dir, &sid, 0).unwrap();
        capture(&dir, &sid, 1, CheckpointPhase::Start).unwrap();
        std::fs::rename(dir.join("removed.txt"), dir.join("moved.txt")).unwrap();
        capture_end(&dir, &sid, 1).unwrap();
        let top = repo_root(&dir).unwrap().display().to_string();
        let nested = dir.join("nested");
        std::fs::create_dir(&nested).unwrap();
        let turns = turn_files(&nested, &sid, &[0, 1, 7]).unwrap();
        assert_eq!(turns.iter().map(|entry| entry.turn).collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(turns[0].files, vec![FileStat { path: format!("{top}/tracked.txt"), added: 2, removed: 1 }]);
        let paths: Vec<&str> = turns[1].files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, vec![format!("{top}/moved.txt"), format!("{top}/removed.txt")]);
        cleanup(&dir);
    }

    #[test]
    fn turn_diff_caps_at_one_megabyte_and_flags_truncation() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        let big = "x".repeat(DIFF_CAP_BYTES + 64 * 1024);
        std::fs::write(dir.join("tracked.txt"), big).unwrap();
        capture_end(&dir, &sid, 0).unwrap();
        let diff = turn_diff(&dir, &sid, 0).unwrap();
        assert!(diff.truncated);
        let patch_size: usize = diff.files.iter().map(|file| file.patch.len()).sum();
        assert!(patch_size <= DIFF_CAP_BYTES);
        cleanup(&dir);
    }

    #[test]
    fn restore_files_reverts_modifications_deletions_and_additions() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        std::fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(dir.join("ignored.txt"), "leave me\n").unwrap();
        std::fs::write(dir.join("tracked.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("added.txt"), "new\n").unwrap();
        std::fs::remove_file(dir.join("removed.txt")).unwrap();
        restore_files(&dir, &sid, 0).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("tracked.txt")).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(dir.join("removed.txt")).unwrap(), "bye\n");
        assert!(!dir.join("added.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("ignored.txt")).unwrap(), "leave me\n");
        assert!(!dir.join(".gitignore").exists());
        let status = git_text(&dir, &["status", "--porcelain"]);
        assert_eq!(status.trim(), "?? ignored.txt");
        cleanup(&dir);
    }

    #[test]
    fn capture_end_range_closes_steered_turns_and_reports_the_opener() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        std::fs::write(dir.join("tracked.txt"), "two\n").unwrap();
        capture(&dir, &sid, 1, CheckpointPhase::Start).unwrap();
        std::fs::write(dir.join("created.txt"), "new\n").unwrap();
        let stats = capture_end_range(&dir, &sid, 0, 1).unwrap();
        assert_eq!(stats.files, 2);
        assert_eq!(turn_diff(&dir, &sid, 1).unwrap().files.len(), 1);
        restore_files(&dir, &sid, 0).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("tracked.txt")).unwrap(), "one\n");
        assert!(!dir.join("created.txt").exists());
        cleanup(&dir);
    }

    #[test]
    fn capture_and_diff_fail_on_a_non_git_cwd() {
        let dir = temp_dir("nongit");
        let sid = SessionId::new();
        assert!(capture(&dir, &sid, 0, CheckpointPhase::Start).is_err());
        assert!(capture_end(&dir, &sid, 0).is_err());
        assert!(turn_diff(&dir, &sid, 0).is_err());
        assert!(restore_files(&dir, &sid, 0).is_err());
        cleanup(&dir);
    }

    #[test]
    fn delete_session_refs_removes_every_phase_ref() {
        let (dir, sid) = setup_repo();
        capture(&dir, &sid, 0, CheckpointPhase::Start).unwrap();
        capture_end(&dir, &sid, 0).unwrap();
        delete_session_refs(&dir, &sid).unwrap();
        let prefix = format!("refs/panorama/chat/{sid}/");
        assert!(git_text(&dir, &["for-each-ref", "--format=%(refname)", &prefix]).trim().is_empty());
        cleanup(&dir);
    }

    #[test]
    fn prune_refs_from_removes_only_reverted_and_later_turns() {
        let (dir, sid) = setup_repo();
        for turn in 0..3 {
            capture(&dir, &sid, turn, CheckpointPhase::Start).unwrap();
            capture_end(&dir, &sid, turn).unwrap();
        }
        prune_refs_from(&dir, &sid, 1);
        let raw = git_text(&dir, &["for-each-ref", "--format=%(refname)", &format!("refs/panorama/chat/{sid}/")]);
        assert!(raw.contains("/0/start") && raw.contains("/0/end"));
        assert!(!raw.contains("/1/"));
        assert!(!raw.contains("/2/"));
        cleanup(&dir);
    }
}