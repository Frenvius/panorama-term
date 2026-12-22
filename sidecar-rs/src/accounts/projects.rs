use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{agy, fail, ApiError, Service, Store};
use crate::mobile::groups::{path_starts_with, project_root_path};
use crate::orch::cli::{http_post, parse_response_body};

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectSel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antigravity: Option<String>,
}

impl ProjectSel {
    fn get(&self, agent: &str) -> Option<&String> {
        match agent {
            "claude" => self.claude.as_ref(),
            "codex" => self.codex.as_ref(),
            "antigravity" => self.antigravity.as_ref(),
            _ => None,
        }
    }

    fn slot(&mut self, agent: &str) -> Option<&mut Option<String>> {
        match agent {
            "claude" => Some(&mut self.claude),
            "codex" => Some(&mut self.codex),
            "antigravity" => Some(&mut self.antigravity),
            _ => None,
        }
    }
}

fn project_key(path: &str) -> String {
    project_root_path(path).to_lowercase()
}

fn resolve(store: &Store, key: &str, skip: Option<&str>) -> ProjectSel {
    let mut matches: Vec<(&String, &ProjectSel)> = store
        .projects
        .iter()
        .filter(|(path, _)| Some(path.as_str()) != skip && path_starts_with(key, path))
        .collect();
    matches.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    let nearest = |agent: &str| {
        matches
            .iter()
            .filter_map(|(_, sel)| sel.get(agent))
            .find(|id| Service::selectable(store, agent, id))
            .cloned()
    };
    ProjectSel { claude: nearest("claude"), codex: nearest("codex"), antigravity: nearest("antigravity") }
}

pub(super) fn forget_account(store: &mut Store, agent: &str, id: &str) {
    for sel in store.projects.values_mut() {
        if let Some(slot) = sel.slot(agent).filter(|slot| slot.as_deref() == Some(id)) {
            *slot = None;
        }
    }
    store.projects.retain(|_, sel| *sel != ProjectSel::default());
}

impl Service {
    fn project_accounts(&self, cwd: &str) -> ProjectSel {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        resolve(&store, &project_key(cwd), None)
    }

    pub fn project_get(&self, path: &str) -> Value {
        let key = project_key(path);
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "path": project_root_path(path),
            "own": store.projects.get(&key).cloned().unwrap_or_default(),
            "inherited": resolve(&store, &key, Some(&key)),
        })
    }

    pub fn project_set(&self, path: &str, agent: &str, id: Option<&str>) -> Result<(), ApiError> {
        let key = project_key(path);
        if key.is_empty() || key == "~" {
            return Err(fail("invalid", "a project folder is required"));
        }
        self.mutate(|store| {
            if id.is_some_and(|id| !Self::selectable(store, agent, id)) {
                return Err(fail("not_found", "account not found"));
            }
            let sel = store.projects.entry(key.clone()).or_default();
            *sel.slot(agent).ok_or_else(|| fail("invalid", "unknown agent"))? = id.map(str::to_string);
            if *sel == ProjectSel::default() {
                store.projects.remove(&key);
            }
            Ok(())
        })
    }

    pub fn account_for_cwd(&self, agent: &str, cwd: &str) -> Option<String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let default = match agent {
            "claude" => &store.defaults.claude,
            "codex" => &store.defaults.codex,
            _ => return None,
        };
        let project = resolve(&store, &project_key(cwd), None);
        Some(project.get(agent).unwrap_or(default).clone())
    }

    pub fn pin_tile_to_project(&self, tile_id: &str, cwd: &str) -> Result<(), ApiError> {
        let project = self.project_accounts(cwd);
        let current = {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            store.tiles.get(tile_id).cloned().unwrap_or_default()
        };
        let mut next = current.clone();
        next.claude = next.claude.or(project.claude);
        next.codex = next.codex.or(project.codex);
        if tile_id.is_empty() || (next.claude == current.claude && next.codex == current.codex) {
            return Ok(());
        }
        self.mutate(|store| {
            store.tiles.insert(tile_id.to_string(), next);
            Ok(())
        })
    }

    pub fn agy_launch(&self, tile_id: &str, cwd: &str, confirmed: bool) -> Result<Value, ApiError> {
        let keep = json!({ "action": "keep" });
        if self.agy_restarting.lock().unwrap_or_else(|e| e.into_inner()).remove(tile_id) {
            return Ok(keep);
        }
        if self.agy_login_waiting() {
            return Ok(keep);
        }
        let Some(target) = self.project_accounts(cwd).antigravity else { return Ok(keep) };
        let live = self.live_agy();
        if live.as_ref() == Some(&target) {
            return Ok(keep);
        }
        let label = {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            Self::find_idx(&store, "antigravity", &target).map(|i| store.accounts[i].label.clone()).unwrap_or_default()
        };
        let is_other = |tile: &Value| tile["tileId"].as_str() != Some(tile_id);
        let others = agy::agy_tiles().into_iter().filter(is_other).count();
        let unsaved = live.is_none() && self.io.live_get().map_err(|e| fail("keyring", e))?.is_some();
        if !confirmed && (others > 0 || unsaved) {
            return Ok(json!({ "action": "ask", "label": label, "others": others, "unsaved": unsaved }));
        }
        let activated = self.agy_activate(&target)?;
        self.agy_restarting.lock().unwrap_or_else(|e| e.into_inner()).remove(tile_id);
        let tiles: Vec<Value> = activated["tiles"].as_array().into_iter().flatten().filter(|t| is_other(t)).cloned().collect();
        crate::ui::accounts_switch_broadcast(json!({
            "t": "accounts.switch", "agent": "antigravity", "id": target, "label": label, "tiles": tiles, "source": "project",
        }));
        Ok(json!({ "action": "switched", "label": label }))
    }
}

fn is_interactive_launch(args: &[String]) -> bool {
    const ONE_SHOT: &[&str] = &["-h", "--help", "--version", "-p", "--print", "--prompt"];
    args.first().is_none_or(|arg| arg.starts_with('-')) && !args.iter().any(|arg| ONE_SHOT.contains(&arg.as_str()))
}

fn request_launch(tile_id: &str, cwd: &Path, confirmed: bool) -> Result<Value, String> {
    let body = json!({ "tileId": tile_id, "cwd": cwd.to_string_lossy(), "confirmed": confirmed }).to_string();
    let raw = http_post(crate::port(), "/accounts/agy-launch", &body, LAUNCH_TIMEOUT.as_millis() as u64)?;
    let reply: Value = serde_json::from_str(parse_response_body(&raw)).map_err(|e| e.to_string())?;
    if reply["ok"] == true {
        return Ok(reply);
    }
    Err(reply["error"]["message"].as_str().unwrap_or("account check failed").to_string())
}

fn confirm_switch(reply: &Value) -> bool {
    let label = reply["label"].as_str().unwrap_or_default();
    println!("This project uses the Antigravity account {label}.");
    if reply["unsaved"] == true {
        println!("The account signed in now is not saved in Panorama. Switching signs it out.");
    }
    let others = reply["others"].as_u64().unwrap_or(0);
    if others > 0 {
        println!("Switching restarts {others} other Antigravity terminal{}.", if others == 1 { "" } else { "s" });
    }
    if std::env::var_os("PANORAMA_RUN_ID").is_some() {
        println!("Continuing with the current account.");
        return false;
    }
    print!("Switch account? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer).is_ok() && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

fn apply_project_account(tile_id: &str, cwd: &Path) -> Result<(), String> {
    let mut reply = request_launch(tile_id, cwd, false)?;
    if reply["action"] == "ask" && confirm_switch(&reply) {
        reply = request_launch(tile_id, cwd, true)?;
    }
    if reply["action"] == "switched" {
        println!("Using the Antigravity account {} for this project.", reply["label"].as_str().unwrap_or_default());
    }
    Ok(())
}

pub(crate) fn agy_launch_cmd() {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let tile_id = std::env::var("PANORAMA_TILE_ID").unwrap_or_default();
    if !tile_id.is_empty() && is_interactive_launch(&args) && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        if let Err(error) = apply_project_account(&tile_id, &cwd) {
            eprintln!("Could not apply the project's Antigravity account: {error}");
        }
    }
    let original = crate::agy_shim_dir().and_then(|dir| crate::original_command("agy", &dir));
    let Some(original) = original else {
        eprintln!("agy: command not found");
        std::process::exit(127);
    };
    let status = std::process::Command::new(original).args(args).status();
    std::process::exit(status.ok().and_then(|s| s.code()).unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let account = |agent: &str, id: &str| super::super::AccountRec {
            agent: agent.into(), id: id.into(), label: id.into(), email: None, created_at: 1, identity: None,
        };
        Store {
            accounts: vec![account("claude", "work"), account("claude", "home"), account("codex", "cx")],
            ..Store::default()
        }
    }

    #[test]
    fn nearest_project_wins_per_agent() {
        let mut store = store();
        store.projects.insert("d:/code".into(), ProjectSel { claude: Some("work".into()), codex: Some("cx".into()), ..Default::default() });
        store.projects.insert("d:/code/app".into(), ProjectSel { claude: Some("home".into()), ..Default::default() });
        let app = resolve(&store, &project_key(r"D:\Code\App\src"), None);
        assert_eq!((app.claude.as_deref(), app.codex.as_deref()), (Some("home"), Some("cx")));
        let worktree = resolve(&store, &project_key("D:/code/app/.claude/worktrees/x"), None);
        assert_eq!(worktree.claude.as_deref(), Some("home"));
        assert_eq!(resolve(&store, &project_key("d:/code/app-two"), None).claude.as_deref(), Some("work"));
        assert_eq!(resolve(&store, &project_key("d:/other"), None), ProjectSel::default());
        assert_eq!(resolve(&store, "d:/code/app", Some("d:/code/app")).claude.as_deref(), Some("work"));
    }

    #[test]
    fn removed_accounts_leave_no_project_entry() {
        let mut store = store();
        store.projects.insert("d:/a".into(), ProjectSel { claude: Some("work".into()), ..Default::default() });
        store.projects.insert("d:/b".into(), ProjectSel { claude: Some("work".into()), codex: Some("cx".into()), ..Default::default() });
        forget_account(&mut store, "claude", "work");
        assert!(!store.projects.contains_key("d:/a"));
        assert_eq!(store.projects["d:/b"], ProjectSel { codex: Some("cx".into()), ..Default::default() });
    }

    #[test]
    fn one_shot_and_subcommands_skip_the_account_check() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_interactive_launch(&args(&[])));
        assert!(is_interactive_launch(&args(&["--conversation", "abc"])));
        assert!(!is_interactive_launch(&args(&["usage"])));
        assert!(!is_interactive_launch(&args(&["--model", "x", "-p", "hi"])));
        assert!(!is_interactive_launch(&args(&["--version"])));
    }
}
