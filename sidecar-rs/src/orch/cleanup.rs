use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

const REMOVE_ATTEMPTS: u32 = 5;
const LOCK_WAIT_ATTEMPTS: u32 = 15;
const REMOVE_RETRY_MS: u64 = 1000;

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct KeptItem {
    pub item: String,
    pub reason: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSummary {
    pub removed: Vec<String>,
    pub branches_deleted: Vec<String>,
    pub processes_stopped: Vec<String>,
    pub kept: Vec<KeptItem>,
    pub patches: Vec<String>,
}

pub struct WorktreeDispatch {
    pub dispatch_id: String,
    pub tile_id: Option<String>,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub task_id: String,
}

#[derive(Clone)]
pub struct Attempt {
    pub branch: String,
    pub head_sha: Option<String>,
}

#[derive(Clone)]
pub struct TaskAttempts {
    pub run_id: String,
    pub title: String,
    pub integrated_sha: Option<String>,
    pub abandoned: bool,
    pub attempts: Vec<Attempt>,
}

pub struct RunCleanupInput {
    pub run_id: String,
    pub repo: String,
    pub base_ref: Option<String>,
    pub is_cancelled: bool,
    pub keep_worktrees: bool,
    pub dispatches: Vec<WorktreeDispatch>,
    pub tasks: Vec<TaskAttempts>,
    pub integration_path: Option<String>,
    pub integration_branch: String,
    pub coordinator_tile: Option<String>,
    pub run_dir: PathBuf,
}

pub struct GcInput {
    pub repo: String,
    pub base: String,
    pub force: bool,
    pub dry_run: bool,
    pub gc_dir: PathBuf,
}

pub struct DirtyWorktree {
    pub path: String,
    pub status: String,
    pub diff_stat: String,
    pub diff_preview: String,
}

pub struct GcResult {
    pub summary: CleanupSummary,
    pub dirty_worktrees: Vec<DirtyWorktree>,
}

pub fn remove_tree_no_follow(path: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    if crate::orch::repo_config::is_link(path) {
        return retry(REMOVE_ATTEMPTS, || remove_link(path));
    }
    retry(LOCK_WAIT_ATTEMPTS, || probe_unlocked(path))?;
    retry(REMOVE_ATTEMPTS, || try_remove_tree(path))
}

// A process whose cwd is the folder keeps a handle that only blocks the final rmdir. Probing with
// an exclusive open first leaves a locked worktree untouched instead of half deleted.
#[cfg(windows)]
fn probe_unlocked(path: &Path) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(not(windows))]
fn probe_unlocked(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn retry(attempts: u32, mut op: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(REMOVE_RETRY_MS));
        }
        match op() {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn try_remove_tree(path: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("stat {}: {e}", path.display())),
    };
    if crate::orch::repo_config::is_link(path) {
        return remove_link(path);
    } else if meta.is_dir() {
        let entries = std::fs::read_dir(path)
            .map_err(|e| format!("read dir {}: {e}", path.display()))?;
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort_by_key(|p| p.file_name().map(|n| n == ".git").unwrap_or(false));
        for entry in entries {
            try_remove_tree(&entry)?;
        }
        std::fs::remove_dir(path).map_err(|e| format!("rmdir {}: {e}", path.display()))
    } else {
        std::fs::remove_file(path).map_err(|e| format!("remove file {}: {e}", path.display()))
    }
}

fn remove_link(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    { std::fs::remove_dir(path).map_err(|e| format!("remove link {}: {e}", path.display())) }
    #[cfg(not(windows))]
    { std::fs::remove_file(path).map_err(|e| format!("remove link {}: {e}", path.display())) }
}

fn save_patch(dir: &Path, name: &str, worktree: &str) -> Result<Option<String>, String> {
    if !crate::orch::git::has_git_link(worktree) {
        return Ok(None);
    }
    crate::orch::git::mark_untracked_for_diff(worktree)?;
    let patch = crate::orch::git::diff_binary_head(worktree)?;
    if patch.is_empty() {
        return Ok(None);
    }
    let patch_path = dir.join(format!("{name}.patch"));
    std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::write(&patch_path, &patch))
        .map_err(|e| format!("write {}: {e}", patch_path.display()))?;
    Ok(Some(patch_path.to_string_lossy().into_owned()))
}

// The merge recorded by `integrate` counts only when it merged this task's own work: integrating
// an attempt without commits records whatever the integration branch already pointed at.
fn landed_commit(repo: &str, task: &TaskAttempts, targets: &[&str]) -> Option<String> {
    let merge = task.integrated_sha.as_deref()?;
    let merged = crate::orch::git::rev_parse(repo, &format!("{merge}^2")).ok()?;
    let own = task.attempts.iter().any(|a| {
        a.head_sha.as_deref() == Some(merged.as_str())
            || crate::orch::git::rev_parse(repo, &a.branch).is_ok_and(|tip| tip == merged)
    });
    (own && targets.iter().any(|t| crate::orch::git::landed_in(repo, &merged, t))).then_some(merged)
}

fn superseded_branches(repo: &str, tasks: &[TaskAttempts], targets: &[&str]) -> std::collections::HashSet<String> {
    let mut superseded = std::collections::HashSet::new();
    for (idx, landed) in tasks.iter().enumerate() {
        let Some(commit) = landed_commit(repo, landed, targets) else { continue };
        let replaced = tasks.iter().enumerate().filter(|(other, t)| {
            *other == idx || (t.abandoned && t.run_id == landed.run_id && !t.title.is_empty() && t.title == landed.title)
        });
        for attempt in replaced.flat_map(|(_, t)| &t.attempts) {
            if !crate::orch::git::is_merged_into(repo, &commit, &attempt.branch) {
                superseded.insert(attempt.branch.clone());
            }
        }
    }
    superseded
}

fn remove_worktree(repo: &str, path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if p.exists() {
        remove_tree_no_follow(p)?;
    }
    crate::orch::git::worktree_prune(repo).ok();
    Ok(())
}

pub fn run_end_cleanup_sync(input: &RunCleanupInput, processes_stopped: Vec<String>) -> CleanupSummary {
    let mut summary = CleanupSummary { processes_stopped, ..Default::default() };

    if input.is_cancelled && input.keep_worktrees {
        let all_worktrees: Vec<String> = input.dispatches.iter()
            .filter_map(|d| d.worktree.clone())
            .chain(input.integration_path.clone())
            .collect();
        for w in &all_worktrees {
            summary.kept.push(KeptItem { item: w.clone(), reason: "kept: failed run (keepFailedRuns)".into() });
        }
        write_cleanup_json(&input.run_dir, &summary);
        return summary;
    }

    let patches_dir = input.run_dir.join("cleanup");

    let mut all_worktrees: Vec<(String, Option<String>)> = input.dispatches.iter()
        .filter_map(|d| d.worktree.as_ref().map(|w| (w.clone(), d.branch.clone())))
        .collect();
    if let Some(ref int_path) = input.integration_path {
        all_worktrees.push((int_path.clone(), Some(input.integration_branch.clone())));
    }
    all_worktrees.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    all_worktrees.dedup_by(|a, b| a.0 == b.0);

    for (worktree, _branch) in &all_worktrees {
        if !Path::new(worktree).exists() {
            continue;
        }
        let name = Path::new(worktree).file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| worktree.clone());
        match save_patch(&patches_dir, &name, worktree) {
            Ok(patch) => summary.patches.extend(patch),
            Err(e) => {
                summary.kept.push(KeptItem { item: worktree.clone(), reason: format!("uncommitted changes could not be saved: {e}") });
                continue;
            }
        }
        match remove_worktree(&input.repo, worktree) {
            Ok(()) => summary.removed.push(worktree.clone()),
            Err(e) => summary.kept.push(KeptItem { item: worktree.clone(), reason: format!("locked: {e}") }),
        }
    }

    let head_branch = crate::orch::git::symbolic_ref_short(&input.repo, "HEAD").unwrap_or_else(|_| "HEAD".into());
    let base = input.base_ref.as_deref().unwrap_or(&head_branch);
    let int_branch = &input.integration_branch;

    let mut task_branches: Vec<String> = input.dispatches.iter().filter_map(|d| d.branch.clone()).collect();
    task_branches.sort_unstable();
    task_branches.dedup();
    task_branches.retain(|b| crate::orch::git::rev_parse(&input.repo, &format!("refs/heads/{b}")).is_ok());

    let targets = [int_branch.as_str(), base];
    let superseded = superseded_branches(&input.repo, &input.tasks, &targets);

    for branch in &task_branches {
        if !superseded.contains(branch) && !targets.iter().any(|t| crate::orch::git::landed_in(&input.repo, branch, t)) {
            summary.kept.push(KeptItem { item: branch.clone(), reason: "has commits that were never integrated".into() });
            continue;
        }
        match crate::orch::git::delete_branch(&input.repo, branch) {
            Ok(()) => summary.branches_deleted.push(branch.clone()),
            Err(e) => summary.kept.push(KeptItem { item: branch.clone(), reason: format!("branch delete failed: {e}") }),
        }
    }

    let int_in_base = crate::orch::git::landed_in(&input.repo, int_branch, base);

    if int_in_base {
        match crate::orch::git::delete_branch(&input.repo, int_branch) {
            Ok(()) => summary.branches_deleted.push(int_branch.clone()),
            Err(e) => summary.kept.push(KeptItem { item: int_branch.clone(), reason: format!("branch delete failed: {e}") }),
        }
    } else if crate::orch::git::list_branches(&input.repo, int_branch).map(|v| !v.is_empty()).unwrap_or(false) {
        summary.kept.push(KeptItem {
            item: int_branch.clone(),
            reason: format!("integration not merged into {base}"),
        });
    }

    write_cleanup_json(&input.run_dir, &summary);
    summary
}

pub fn write_cleanup_json(run_dir: &Path, summary: &CleanupSummary) {
    if let Ok(json) = serde_json::to_vec_pretty(summary) {
        let path = run_dir.join("cleanup.json");
        let _ = std::fs::write(&path, &json);
    }
}

pub fn load_cleanup_json(run_dir: &Path) -> Option<CleanupSummary> {
    let path = run_dir.join("cleanup.json");
    let text = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn check_deferred_integration_branches(base: &Path) {
    let runs_dir = base.join("orch").join("runs");
    let Ok(entries) = std::fs::read_dir(&runs_dir) else { return };
    for entry in entries.flatten() {
        let run_dir = entry.path();
        let Some(mut summary) = load_cleanup_json(&run_dir) else { continue };
        let pending: Vec<KeptItem> = summary.kept.iter()
            .filter(|k| k.reason.starts_with("integration not merged into "))
            .cloned()
            .collect();
        if pending.is_empty() { continue }
        let Some(repo) = infer_repo_from_run_dir(&run_dir) else { continue };
        for item in &pending {
            let base_ref = item.reason.strip_prefix("integration not merged into ").unwrap_or("HEAD");
            let now_in_base = crate::orch::git::is_merged_into(&repo, &item.item, base_ref)
                || crate::orch::git::cherry_equivalent(&repo, base_ref, &item.item);
            if now_in_base {
                if crate::orch::git::delete_branch(&repo, &item.item).is_ok() {
                    summary.branches_deleted.push(item.item.clone());
                    summary.kept.retain(|k| k.item != item.item);
                }
            }
        }
        write_cleanup_json(&run_dir, &summary);
    }
}

fn infer_repo_from_run_dir(run_dir: &Path) -> Option<String> {
    let events_path = run_dir.join("events.jsonl");
    let text = std::fs::read_to_string(&events_path).ok()?;
    for line in text.lines() {
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(repo) = v["data"]["repo"].as_str().or_else(|| v["data"]["run"]["repo"].as_str()) {
            if !repo.is_empty() {
                return Some(repo.to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
pub fn os_processes_in_dirs(dirs: &[String], exclude_pids: &[u32]) -> Vec<(u32, String)> {
    use std::process::Stdio;
    let output = crate::hidden_command("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,CommandLine,ExecutablePath | ConvertTo-Json -Compress",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = output else { return vec![] };
    let text = String::from_utf8_lossy(&out.stdout);
    let procs: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap_or_default();
    let own_pid = std::process::id();
    let norm_dirs: Vec<String> = dirs.iter().map(|d| norm_path(d)).collect();
    let mut result = Vec::new();
    for proc in &procs {
        let pid = proc["ProcessId"].as_u64().unwrap_or(0) as u32;
        if pid == 0 || pid == own_pid || exclude_pids.contains(&pid) { continue }
        let cl = proc["CommandLine"].as_str().unwrap_or("");
        let ep = proc["ExecutablePath"].as_str().unwrap_or("");
        let matches = norm_dirs.iter().any(|dir| {
            let sep = format!("{}/", dir);
            norm_path(cl).contains(&sep) || norm_path(ep).starts_with(&sep) || norm_path(ep) == *dir
        });
        if matches {
            result.push((pid, cl.to_string()));
        }
    }
    result
}

#[cfg(not(windows))]
pub fn os_processes_in_dirs(_dirs: &[String], _exclude_pids: &[u32]) -> Vec<(u32, String)> {
    vec![]
}

#[cfg(windows)]
pub fn kill_os_process(pid: u32) {
    let _ = crate::hidden_command("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(not(windows))]
pub fn kill_os_process(_pid: u32) {}

fn norm_path(p: &str) -> String {
    let s = p.replace('\\', "/").to_lowercase();
    s.trim_end_matches('/').to_string()
}

pub fn cwd_in_worktree_dirs(cwds: &[String], dirs: &[String]) -> bool {
    cwds.iter().any(|cwd| {
        let nc = norm_path(cwd);
        dirs.iter().any(|d| {
            let nd = norm_path(d);
            nc.starts_with(&format!("{nd}/")) || nc == nd
        })
    })
}

pub struct GcCandidates {
    pub worktrees: Vec<GcWorktree>,
    pub orphan_dirs: Vec<String>,
    pub branches: Vec<String>,
    pub tasks: Vec<TaskAttempts>,
}

pub struct GcWorktree {
    pub path: String,
    pub branch: Option<String>,
    pub run_id: Option<String>,
    pub is_active_run: bool,
}

pub fn gc_dirty_scan(candidates: &GcCandidates) -> Vec<DirtyWorktree> {
    let mut dirty = Vec::new();
    for wt in &candidates.worktrees {
        if wt.is_active_run { continue }
        if !Path::new(&wt.path).exists() { continue }
        if !crate::orch::git::has_git_link(&wt.path) {
            dirty.push(DirtyWorktree {
                path: wt.path.clone(),
                status: "no longer a git worktree".into(),
                diff_stat: "no longer a git worktree, its files cannot be saved as a patch".into(),
                diff_preview: String::new(),
            });
            continue;
        }
        let status = crate::orch::git::status_porcelain(&wt.path).unwrap_or_default();
        if status.trim().is_empty() { continue }
        let stat = crate::orch::git::diff_stat_head(&wt.path).unwrap_or_default();
        let diff_raw = crate::orch::git::diff_binary_head(&wt.path).unwrap_or_default();
        let diff_text = String::from_utf8_lossy(&diff_raw);
        let preview: String = diff_text.lines().take(200).collect::<Vec<_>>().join("\n");
        dirty.push(DirtyWorktree { path: wt.path.clone(), status, diff_stat: stat, diff_preview: preview });
    }
    dirty
}

pub fn gc_cleanup_sync(input: &GcInput, candidates: GcCandidates, processes_stopped: Vec<String>) -> GcResult {
    let mut summary = CleanupSummary { processes_stopped, ..Default::default() };

    let repo = &input.repo;

    for wt in &candidates.worktrees {
        if wt.is_active_run {
            summary.kept.push(KeptItem { item: wt.path.clone(), reason: "run active".into() });
            continue;
        }
        if !Path::new(&wt.path).exists() { continue }

        if !input.dry_run {
            let name = Path::new(&wt.path).file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| wt.path.clone());
            match save_patch(&input.gc_dir.join("patches"), &name, &wt.path) {
                Ok(patch) => summary.patches.extend(patch),
                Err(e) => {
                    summary.kept.push(KeptItem { item: wt.path.clone(), reason: format!("uncommitted changes could not be saved: {e}") });
                    continue;
                }
            }
            match remove_tree_no_follow(Path::new(&wt.path)) {
                Ok(()) => summary.removed.push(wt.path.clone()),
                Err(e) => { summary.kept.push(KeptItem { item: wt.path.clone(), reason: format!("locked: {e}") }); continue; }
            }
        } else {
            summary.removed.push(wt.path.clone());
        }
    }

    for orphan in &candidates.orphan_dirs {
        if !Path::new(orphan).exists() { continue }
        if !input.dry_run {
            match remove_tree_no_follow(Path::new(orphan)) {
                Ok(()) => summary.removed.push(orphan.clone()),
                Err(e) => summary.kept.push(KeptItem { item: orphan.clone(), reason: format!("locked: {e}") }),
            }
        } else {
            summary.removed.push(orphan.clone());
        }
    }

    if !input.dry_run {
        crate::orch::git::worktree_prune(repo).ok();
    }

    let kept_worktrees: std::collections::HashSet<String> = summary.kept.iter()
        .map(|k| k.item.clone())
        .collect();
    let branches_in_kept: std::collections::HashSet<String> = candidates.worktrees.iter()
        .filter(|wt| kept_worktrees.contains(&wt.path))
        .filter_map(|wt| wt.branch.clone())
        .collect();

    let base = &input.base;
    let merged: std::collections::HashSet<&str> = candidates.branches.iter()
        .map(String::as_str)
        .filter(|b| crate::orch::git::landed_in(repo, b, base))
        .collect();
    let unmerged_runs: std::collections::HashSet<&str> = candidates.branches.iter()
        .filter(|b| !merged.contains(b.as_str()))
        .filter_map(|b| b.split('/').nth(1))
        .collect();
    let tasks: Vec<TaskAttempts> = candidates.tasks.iter()
        .filter(|t| unmerged_runs.contains(t.run_id.as_str()))
        .cloned()
        .collect();
    let superseded = superseded_branches(repo, &tasks, &[base.as_str()]);

    for branch in &candidates.branches {
        if branches_in_kept.contains(branch) {
            summary.kept.push(KeptItem { item: branch.clone(), reason: "checked out in kept worktree".into() });
            continue;
        }
        if merged.contains(branch.as_str()) || superseded.contains(branch) {
            if !input.dry_run {
                match crate::orch::git::delete_branch(repo, branch) {
                    Ok(()) => summary.branches_deleted.push(branch.clone()),
                    Err(e) => summary.kept.push(KeptItem { item: branch.clone(), reason: format!("delete failed: {e}") }),
                }
            } else {
                summary.branches_deleted.push(branch.clone());
            }
        } else {
            summary.kept.push(KeptItem { item: branch.clone(), reason: "not merged into base".into() });
        }
    }

    GcResult { summary, dirty_worktrees: vec![] }
}

pub fn render_cleanup_text(summary: &CleanupSummary) -> String {
    let mut out = String::from("\n## Cleanup\n\n");
    if !summary.removed.is_empty() {
        out.push_str(&format!("Worktrees removed: {}\n", summary.removed.len()));
    }
    if !summary.branches_deleted.is_empty() {
        out.push_str(&format!("Branches deleted: {}\n", summary.branches_deleted.len()));
        for b in &summary.branches_deleted { out.push_str(&format!("  - {b}\n")); }
    }
    if !summary.processes_stopped.is_empty() {
        out.push_str(&format!("Processes stopped: {}\n", summary.processes_stopped.len()));
    }
    if !summary.patches.is_empty() {
        out.push_str(&format!("Patches saved: {}\n", summary.patches.len()));
        for p in &summary.patches { out.push_str(&format!("  - {p}\n")); }
    }
    if !summary.kept.is_empty() {
        out.push_str(&format!("Kept: {}\n", summary.kept.len()));
        for k in &summary.kept { out.push_str(&format!("  - {}: {}\n", k.item, k.reason)); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn tmp_dir(label: &str) -> PathBuf {
        let repo = crate::test_scratch::scratch_dir(&format!("orch-cleanup-{label}")).join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        repo
    }

    fn sibling(repo: &Path, name: &str) -> PathBuf {
        let repo_name = repo.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        repo.parent().unwrap().join(format!("{repo_name}-{name}"))
    }

    fn git_cmd(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .env("GIT_EDITOR", "true")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .args(["-C", dir.to_str().unwrap()])
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed in {}", args, dir.display());
    }

    fn init_repo(dir: &Path) {
        git_cmd(dir, &["init"]);
        git_cmd(dir, &["config", "user.email", "test@test.local"]);
        git_cmd(dir, &["config", "user.name", "Test"]);
    }

    fn write_commit(dir: &Path, file: &str, content: &str) {
        std::fs::write(dir.join(file), content).unwrap();
        git_cmd(dir, &["add", file]);
        git_cmd(dir, &["commit", "-m", &format!("add {file}")]);
    }

    fn head_of(repo: &Path, rev: &str) -> String {
        crate::orch::git::rev_parse(repo.to_str().unwrap(), rev).unwrap()
    }

    fn task(title: &str, integrated_sha: Option<&str>, attempts: &[(&str, Option<&str>)]) -> TaskAttempts {
        TaskAttempts {
            run_id: "r1".into(),
            title: title.into(),
            integrated_sha: integrated_sha.map(str::to_string),
            abandoned: false,
            attempts: attempts.iter()
                .map(|(branch, head)| Attempt { branch: branch.to_string(), head_sha: head.map(str::to_string) })
                .collect(),
        }
    }

    fn end_run(repo: &Path, label: &str, worktrees: &[(&Path, &str)], tasks: Vec<TaskAttempts>) -> CleanupSummary {
        run_end_cleanup_sync(&RunCleanupInput {
            run_id: "r1".into(),
            repo: repo.to_str().unwrap().into(),
            base_ref: Some("master".into()),
            is_cancelled: false,
            keep_worktrees: false,
            dispatches: worktrees.iter().map(|(path, branch)| WorktreeDispatch {
                dispatch_id: branch.to_string(),
                tile_id: None,
                worktree: Some(path.to_str().unwrap().into()),
                branch: Some(branch.to_string()),
                task_id: "t".into(),
            }).collect(),
            tasks,
            integration_path: None,
            integration_branch: "orch/r1/integration".into(),
            coordinator_tile: None,
            run_dir: tmp_dir(&format!("{label}-rundir")),
        }, vec![])
    }

    fn repo_with_worktrees(label: &str, branches: &[&str]) -> (PathBuf, Vec<PathBuf>) {
        let repo = tmp_dir(label);
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let paths = branches.iter().map(|branch| {
            let path = sibling(&repo, &branch.replace('/', "-"));
            crate::orch::git::worktree_add(repo.to_str().unwrap(), path.to_str().unwrap(), branch, "HEAD").unwrap();
            path
        }).collect();
        (repo, paths)
    }

    #[test]
    fn run_end_keeps_only_branches_with_commits_that_never_landed() {
        let branches = ["orch/r1/t1-1", "orch/r1/t2-1", "orch/r1/t2-2", "orch/r1/t3-1"];
        let (repo, wts) = repo_with_worktrees("rend-unlanded", &branches);
        write_commit(&wts[0], "one.txt", "completed, never integrated");
        write_commit(&wts[1], "two.txt", "losing attempt");
        write_commit(&wts[2], "two.txt", "integrated attempt");
        git_cmd(&repo, &["checkout", "-b", "orch/r1/integration"]);
        git_cmd(&repo, &["merge", "--no-ff", "--no-edit", "orch/r1/t2-2"]);
        let merge = head_of(&repo, "HEAD");
        git_cmd(&repo, &["checkout", "master"]);

        let tasks = vec![
            task("one", None, &[(branches[0], None)]),
            task("two", Some(&merge), &[(branches[1], None), (branches[2], None)]),
            task("three", None, &[(branches[3], None)]),
        ];
        let input: Vec<(&Path, &str)> = wts.iter().map(PathBuf::as_path).zip(branches).collect();
        let summary = end_run(&repo, "rend-unlanded", &input, tasks);

        assert_eq!(summary.branches_deleted, branches[1..], "kept={:?}", summary.kept);
        assert!(summary.kept.iter().any(|k| k.item == branches[0] && k.reason.contains("never integrated")));
        assert!(wts.iter().all(|w| !w.exists()), "worktrees are removed either way");
        assert!(crate::orch::git::rev_parse(repo.to_str().unwrap(), branches[0]).is_ok());
    }

    #[test]
    fn run_end_patch_restores_uncommitted_and_untracked_content() {
        let (repo, wts) = repo_with_worktrees("rend-patch", &["orch/r1/t1-1"]);
        std::fs::write(wts[0].join("a.txt"), "edited\n").unwrap();
        std::fs::write(wts[0].join("new.txt"), "brand new\n").unwrap();

        let summary = end_run(&repo, "rend-patch", &[(&wts[0], "orch/r1/t1-1")], vec![]);

        assert_eq!(summary.patches.len(), 1, "{summary:?}");
        git_cmd(&repo, &["-c", "core.autocrlf=false", "apply", &summary.patches[0]]);
        assert_eq!(std::fs::read_to_string(repo.join("new.txt")).unwrap(), "brand new\n");
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "edited\n");
    }

    #[test]
    fn worktree_stays_when_its_patch_cannot_be_saved() {
        let (repo, wts) = repo_with_worktrees("rend-nopatch", &["orch/r1/t1-1"]);
        std::fs::write(wts[0].join("new.txt"), "brand new").unwrap();
        let index_lock = repo.join(".git/worktrees").join(wts[0].file_name().unwrap()).join("index.lock");
        std::fs::write(&index_lock, "").unwrap();

        let summary = end_run(&repo, "rend-nopatch", &[(&wts[0], "orch/r1/t1-1")], vec![]);

        assert!(wts[0].join("new.txt").exists());
        assert!(summary.kept.iter().any(|k| k.reason.contains("could not be saved")), "{summary:?}");
    }

    fn gc_branches(repo: &Path, branches: &[&str], tasks: Vec<TaskAttempts>) -> CleanupSummary {
        let input = GcInput {
            repo: repo.to_str().unwrap().into(), base: "master".into(), force: false, dry_run: false,
            gc_dir: tmp_dir("gc-branches-out"),
        };
        let candidates = GcCandidates {
            worktrees: vec![], orphan_dirs: vec![], branches: branches.iter().map(|b| b.to_string()).collect(), tasks,
        };
        gc_cleanup_sync(&input, candidates, vec![]).summary
    }

    #[test]
    fn gc_keeps_work_whose_sibling_attempt_is_empty() {
        let repo = tmp_dir("gc-empty-sibling");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "real.txt", "real work");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["checkout", "-b", "orch/r1/t9-1"]);
        write_commit(&repo, "other.txt", "another task");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "--no-edit", "orch/r1/t9-1"]);
        git_cmd(&repo, &["branch", "orch/r1/t1-2"]);
        let head = head_of(&repo, "master");

        let attempts = [("orch/r1/t1-1", None), ("orch/r1/t1-2", Some(head.as_str()))];
        for integrated in [None, Some(head.as_str())] {
            git_cmd(&repo, &["branch", "-f", "orch/r1/t1-2", "master"]);
            let summary = gc_branches(&repo, &["orch/r1/t1-1", "orch/r1/t1-2"], vec![task("t", integrated, &attempts)]);
            assert_eq!(summary.branches_deleted, ["orch/r1/t1-2"], "integrated={integrated:?}");
        }
    }

    #[test]
    fn gc_keeps_later_work_built_on_the_landed_attempt_and_other_completed_tasks() {
        let repo = tmp_dir("gc-later");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        git_cmd(&repo, &["checkout", "-b", "orch/r1/t2-1"]);
        write_commit(&repo, "same-title.txt", "own work");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "one.txt", "landed");
        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-2"]);
        write_commit(&repo, "two.txt", "follow-up");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "--no-edit", "orch/r1/t1-1"]);
        let merge = head_of(&repo, "master");

        let tasks = vec![
            task("fix", Some(&merge), &[("orch/r1/t1-1", None), ("orch/r1/t1-2", None)]),
            task("fix", None, &[("orch/r1/t2-1", None)]),
        ];
        let summary = gc_branches(&repo, &["orch/r1/t1-1", "orch/r1/t1-2", "orch/r1/t2-1"], tasks);
        assert_eq!(summary.branches_deleted, ["orch/r1/t1-1"]);
    }

    #[test]
    fn remove_tree_no_follow_skips_junction() {
        let outside = tmp_dir("outside");
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();

        let tree = tmp_dir("tree-with-junction");
        let junction = tree.join("link");

        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J",
                    junction.to_str().unwrap(),
                    outside.to_str().unwrap()])
                .status()
                .expect("mklink");
            if !status.success() {
                eprintln!("mklink /J not available; skipping");
                std::fs::remove_dir_all(&tree).ok();
                std::fs::remove_dir_all(&outside).ok();
                return;
            }
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(&outside, &junction).expect("symlink");
        }

        std::fs::write(tree.join("normal.txt"), "content").unwrap();

        remove_tree_no_follow(&tree).expect("remove_tree_no_follow");

        assert!(!tree.exists(), "tree dir must be removed");
        assert!(outside.join("secret.txt").exists(), "outside contents must survive");

        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn remove_tree_no_follow_nonexistent_is_ok() {
        let p = std::env::temp_dir().join("orch-cleanup-nonexistent-99999");
        assert!(remove_tree_no_follow(&p).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn remove_tree_no_follow_leaves_locked_folder_intact() {
        let dir = tmp_dir("locked");
        std::fs::write(dir.join(".git"), "gitdir: x").unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .current_dir(&dir)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let result = remove_tree_no_follow(&dir);
        let _ = child.kill();
        let _ = child.wait();
        assert!(result.is_err(), "removal of a folder held as cwd must fail");
        assert!(dir.join(".git").exists() && dir.join("a.txt").exists(), "locked folder must stay intact");
        remove_tree_no_follow(&dir).expect("removable once released");
        assert!(!dir.exists());
    }

    #[test]
    fn branch_rules_ancestor_deleted() {
        let repo = tmp_dir("gc-ancestor");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "work.txt", "task1");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "orch/r1/t1-1"]);

        let candidates = GcCandidates {
            worktrees: vec![],
            orphan_dirs: vec![],
            branches: vec!["orch/r1/t1-1".to_string()],
            tasks: vec![],
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "master".to_string(),
            force: false,
            dry_run: false,
            gc_dir: tmp_dir("gc-ancestor-out"),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(result.summary.branches_deleted.contains(&"orch/r1/t1-1".to_string()),
            "ancestor branch must be deleted; kept={:?}", result.summary.kept);
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn branch_rules_cherry_picked_deleted() {
        let repo = tmp_dir("gc-cherry");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "work.txt", "task1");

        let sha_out = std::process::Command::new("git")
            .args(["-C", repo_s, "rev-parse", "HEAD"])
            .output().unwrap();
        let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_string();

        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["cherry-pick", &sha]);

        let candidates = GcCandidates {
            worktrees: vec![],
            orphan_dirs: vec![],
            branches: vec!["orch/r1/t1-1".to_string()],
            tasks: vec![],
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "master".to_string(),
            force: false,
            dry_run: false,
            gc_dir: tmp_dir("gc-cherry-out"),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(result.summary.branches_deleted.contains(&"orch/r1/t1-1".to_string()),
            "cherry-picked branch must be deleted; kept={:?}", result.summary.kept);
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn branch_rules_losing_attempt_deleted_by_title() {
        let repo = tmp_dir("gc-title");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "work1.txt", "attempt1");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "orch/r1/t1-1"]);

        git_cmd(&repo, &["checkout", "HEAD~1", "-b", "orch/r1/t2-1"]);
        write_commit(&repo, "work9.txt", "attempt9 same title");
        git_cmd(&repo, &["checkout", "master"]);

        let landed = head_of(&repo, "orch/r1/t1-1");
        let merge = head_of(&repo, "master");
        let mut replaced = task("implement auth", None, &[("orch/r1/t2-1", None)]);
        replaced.abandoned = true;
        let tasks = vec![task("implement auth", Some(&merge), &[("orch/r1/t1-1", Some(&landed))]), replaced];

        let candidates = GcCandidates {
            worktrees: vec![],
            orphan_dirs: vec![],
            branches: vec!["orch/r1/t1-1".to_string(), "orch/r1/t2-1".to_string()],
            tasks,
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "master".to_string(),
            force: false,
            dry_run: false,
            gc_dir: tmp_dir("gc-title-out"),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(result.summary.branches_deleted.contains(&"orch/r1/t2-1".to_string()),
            "losing attempt with same title must be deleted; kept={:?}", result.summary.kept);
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn branch_rules_losing_attempt_deleted_with_sibling() {
        let repo = tmp_dir("gc-losing");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "work1.txt", "attempt1");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "orch/r1/t1-1"]);

        git_cmd(&repo, &["checkout", "HEAD~1", "-b", "orch/r1/t1-2"]);
        write_commit(&repo, "work2.txt", "attempt2 different");
        git_cmd(&repo, &["checkout", "master"]);

        let merge = head_of(&repo, "master");
        let tasks = vec![task("t", Some(&merge), &[("orch/r1/t1-1", None), ("orch/r1/t1-2", None)])];

        let candidates = GcCandidates {
            worktrees: vec![],
            orphan_dirs: vec![],
            branches: vec!["orch/r1/t1-1".to_string(), "orch/r1/t1-2".to_string()],
            tasks,
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "master".to_string(),
            force: false,
            dry_run: false,
            gc_dir: tmp_dir("gc-losing-out"),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(result.summary.branches_deleted.contains(&"orch/r1/t1-1".to_string()), "landed branch deleted");
        assert!(result.summary.branches_deleted.contains(&"orch/r1/t1-2".to_string()),
            "losing attempt must be deleted; kept={:?}", result.summary.kept);
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn branch_rules_unmerged_sibling_kept() {
        let repo = tmp_dir("gc-unmerged");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        git_cmd(&repo, &["checkout", "-b", "orch/r2/t3-1"]);
        write_commit(&repo, "task3.txt", "unrelated task");
        git_cmd(&repo, &["checkout", "master"]);

        let candidates = GcCandidates {
            worktrees: vec![],
            orphan_dirs: vec![],
            branches: vec!["orch/r2/t3-1".to_string()],
            tasks: vec![],
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "master".to_string(),
            force: false,
            dry_run: false,
            gc_dir: tmp_dir("gc-unmerged-out"),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(!result.summary.branches_deleted.contains(&"orch/r2/t3-1".to_string()),
            "unmerged unrelated branch must be kept");
        assert!(result.summary.kept.iter().any(|k| k.item == "orch/r2/t3-1"), "kept reason present");
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn gc_dirty_without_force_aborts() {
        let repo = tmp_dir("gc-dirty");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        let wt = repo.with_file_name(format!("{}-wt", repo.file_name().unwrap().to_str().unwrap()));
        crate::orch::git::worktree_add(repo_s, wt.to_str().unwrap(), "orch/r1/t1-1", "HEAD").unwrap();
        std::fs::write(wt.join("dirty.txt"), "uncommitted").unwrap();

        let candidates = GcCandidates {
            worktrees: vec![GcWorktree {
                path: wt.to_str().unwrap().to_string(),
                branch: Some("orch/r1/t1-1".to_string()),
                run_id: None,
                is_active_run: false,
            }],
            orphan_dirs: vec![],
            branches: vec![],
            tasks: vec![],
        };
        let dirty = gc_dirty_scan(&candidates);
        assert!(!dirty.is_empty(), "dirty list must be populated");
        assert!(dirty[0].path == wt.to_str().unwrap(), "dirty path matches worktree");
        assert!(wt.exists(), "dirty worktree must still exist (scan does not remove)");
        crate::orch::git::worktree_remove(repo_s, wt.to_str().unwrap()).ok();
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn gc_dirty_no_force_leaves_both_worktrees() {
        let repo = tmp_dir("gc-dirty2");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        let wt_dirty = repo.with_file_name(format!("{}-dirty", repo.file_name().unwrap().to_str().unwrap()));
        crate::orch::git::worktree_add(repo_s, wt_dirty.to_str().unwrap(), "orch/r1/t1-1", "HEAD").unwrap();
        std::fs::write(wt_dirty.join("dirty.txt"), "uncommitted").unwrap();

        let wt_clean = repo.with_file_name(format!("{}-clean", repo.file_name().unwrap().to_str().unwrap()));
        crate::orch::git::worktree_add(repo_s, wt_clean.to_str().unwrap(), "orch/r1/t2-1", "HEAD").unwrap();

        let candidates = GcCandidates {
            worktrees: vec![
                GcWorktree { path: wt_dirty.to_str().unwrap().to_string(), branch: Some("orch/r1/t1-1".to_string()), run_id: None, is_active_run: false },
                GcWorktree { path: wt_clean.to_str().unwrap().to_string(), branch: Some("orch/r1/t2-1".to_string()), run_id: None, is_active_run: false },
            ],
            orphan_dirs: vec![],
            branches: vec!["orch/r1/t1-1".to_string(), "orch/r1/t2-1".to_string()],
            tasks: vec![],
        };
        let dirty = gc_dirty_scan(&candidates);
        assert!(!dirty.is_empty(), "dirty scan must find dirty worktree");
        assert!(wt_dirty.exists(), "dirty worktree must exist after scan");
        assert!(wt_clean.exists(), "clean worktree must exist after scan");
        crate::orch::git::worktree_remove(repo_s, wt_dirty.to_str().unwrap()).ok();
        crate::orch::git::worktree_remove(repo_s, wt_clean.to_str().unwrap()).ok();
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn gc_dirty_with_force_saves_patch_and_removes() {
        let repo = tmp_dir("gc-force");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        let wt = sibling(&repo, "gc-force-wt");
        crate::orch::git::worktree_add(repo_s, wt.to_str().unwrap(), "orch/r1/t1-1", "HEAD").unwrap();
        std::fs::write(wt.join("dirty.txt"), "uncommitted").unwrap();

        let gc_dir = tmp_dir("gc-force-out");
        let candidates = GcCandidates {
            worktrees: vec![GcWorktree {
                path: wt.to_str().unwrap().to_string(),
                branch: Some("orch/r1/t1-1".to_string()),
                run_id: None,
                is_active_run: false,
            }],
            orphan_dirs: vec![],
            branches: vec![],
            tasks: vec![],
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "HEAD".to_string(),
            force: true,
            dry_run: false,
            gc_dir: gc_dir.clone(),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(!wt.exists(), "dirty worktree must be removed with --force");
        assert!(result.summary.removed.iter().any(|r| r.contains("gc-force-wt")),
            "removed must include the worktree");
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn gc_dry_run_changes_nothing() {
        let repo = tmp_dir("gc-dryrun");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        git_cmd(&repo, &["checkout", "-b", "orch/r1/t1-1"]);
        write_commit(&repo, "work.txt", "task");
        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "orch/r1/t1-1"]);

        let wt = sibling(&repo, "gc-dryrun-wt");
        crate::orch::git::worktree_add(repo_s, wt.to_str().unwrap(), "orch/r1/t2-1", "HEAD").unwrap();

        let candidates = GcCandidates {
            worktrees: vec![GcWorktree {
                path: wt.to_str().unwrap().to_string(),
                branch: Some("orch/r1/t2-1".to_string()),
                run_id: None,
                is_active_run: false,
            }],
            orphan_dirs: vec![],
            branches: vec!["orch/r1/t1-1".to_string()],
            tasks: vec![],
        };
        let input = GcInput {
            repo: repo_s.to_string(),
            base: "master".to_string(),
            force: false,
            dry_run: true,
            gc_dir: tmp_dir("gc-dryrun-out"),
        };
        let result = gc_cleanup_sync(&input, candidates, vec![]);
        assert!(wt.exists(), "dry-run must not remove worktrees");
        assert!(crate::orch::git::list_branches(repo_s, "orch/r1/t1-1").unwrap_or_default().len() == 1,
            "dry-run must not delete branches");
        assert!(!result.summary.branches_deleted.is_empty(), "dry-run reports branches_deleted in summary");
        crate::orch::git::worktree_remove(repo_s, wt.to_str().unwrap()).ok();
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn run_end_cleanup_completed_integration_in_base_deletes_all() {
        let repo = tmp_dir("rend-merged");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        let run_dir = tmp_dir("rend-merged-rundir");
        let int_path = sibling(&repo, "rend-merged-int");
        crate::orch::git::worktree_add(repo_s, int_path.to_str().unwrap(), "orch/r1/integration", "HEAD").unwrap();
        write_commit(&int_path, "work.txt", "work");

        git_cmd(&repo, &["checkout", "master"]);
        git_cmd(&repo, &["merge", "--no-ff", "orch/r1/integration"]);

        let input = RunCleanupInput {
            run_id: "r1".to_string(),
            repo: repo_s.to_string(),
            base_ref: Some("master".to_string()),
            is_cancelled: false,
            keep_worktrees: false,
            dispatches: vec![],
            tasks: vec![],
            integration_path: Some(int_path.to_str().unwrap().to_string()),
            integration_branch: "orch/r1/integration".to_string(),
            coordinator_tile: None,
            run_dir: run_dir.clone(),
        };
        let summary = run_end_cleanup_sync(&input, vec![]);
        assert!(!int_path.exists(), "integration worktree must be removed");
        assert!(summary.branches_deleted.contains(&"orch/r1/integration".to_string()),
            "integration branch must be deleted when in base; kept={:?}", summary.kept);
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn run_end_cleanup_integration_not_in_base_kept() {
        let repo = tmp_dir("rend-notmerged");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        let run_dir = tmp_dir("rend-notmerged-rundir");
        let int_path = sibling(&repo, "rend-notmerged-int");
        crate::orch::git::worktree_add(repo_s, int_path.to_str().unwrap(), "orch/r1/integration", "HEAD").unwrap();
        write_commit(&int_path, "work.txt", "uncommitted work");

        let input = RunCleanupInput {
            run_id: "r1".to_string(),
            repo: repo_s.to_string(),
            base_ref: Some("master".to_string()),
            is_cancelled: false,
            keep_worktrees: false,
            dispatches: vec![],
            tasks: vec![],
            integration_path: Some(int_path.to_str().unwrap().to_string()),
            integration_branch: "orch/r1/integration".to_string(),
            coordinator_tile: None,
            run_dir: run_dir.clone(),
        };
        let summary = run_end_cleanup_sync(&input, vec![]);
        assert!(summary.kept.iter().any(|k| k.item == "orch/r1/integration"
            && k.reason.contains("integration not merged")),
            "integration branch must be kept with reason; kept={:?}", summary.kept);
        crate::orch::git::worktree_remove(repo_s, int_path.to_str().unwrap()).ok();
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn run_end_cleanup_cancelled_keep_failed_runs() {
        let repo = tmp_dir("rend-cancel-keep");
        init_repo(&repo);
        write_commit(&repo, "a.txt", "base");
        let repo_s = repo.to_str().unwrap();

        let run_dir = tmp_dir("rend-cancel-keep-rundir");
        let wt = sibling(&repo, "rend-cancel-keep-wt");
        crate::orch::git::worktree_add(repo_s, wt.to_str().unwrap(), "orch/r1/t1-1", "HEAD").unwrap();

        let input = RunCleanupInput {
            run_id: "r1".to_string(),
            repo: repo_s.to_string(),
            base_ref: Some("master".to_string()),
            is_cancelled: true,
            keep_worktrees: true,
            dispatches: vec![WorktreeDispatch {
                dispatch_id: "d1".to_string(),
                tile_id: None,
                worktree: Some(wt.to_str().unwrap().to_string()),
                branch: Some("orch/r1/t1-1".to_string()),
                task_id: "t1".to_string(),
            }],
            tasks: vec![],
            integration_path: None,
            integration_branch: "orch/r1/integration".to_string(),
            coordinator_tile: None,
            run_dir: run_dir.clone(),
        };
        let summary = run_end_cleanup_sync(&input, vec![]);
        assert!(wt.exists(), "worktree must be kept when keepFailedRuns");
        assert!(summary.kept.iter().any(|k| k.item.contains("rend-cancel-keep-wt")),
            "kept reason must be present; kept={:?}", summary.kept);
        crate::orch::git::worktree_remove(repo_s, wt.to_str().unwrap()).ok();
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn exec_tile_key_matcher() {
        let dispatch_ids = vec!["abc123".to_string(), "d456".to_string()];
        let matches = |tile_id: &str| {
            dispatch_ids.iter().any(|d| {
                tile_id.starts_with("build:orch-") && tile_id.ends_with(&format!("-{d}"))
            })
        };
        assert!(matches("build:orch-setup-abc123"), "exact match");
        assert!(matches("build:orch-implement-d456"), "second dispatch id");
        assert!(!matches("build:orch-setup-other"), "wrong dispatch id");
        assert!(!matches("other:orch-setup-abc123"), "wrong kind");
        assert!(!matches("build:other-setup-abc123"), "wrong prefix");
    }
}
