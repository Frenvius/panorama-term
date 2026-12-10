use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::orch::cli_env::{cli_command, kill_tree};
use crate::orch::model::{clamp_effort, Effort};
use crate::orch::settings::{AiActions, AiTarget, OrchSettings};

pub struct OneShotOpts {
    pub action: &'static str,
    pub provider: String,
    pub model: String,
    pub prompt: String,
}

struct ProcOutput {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    timed_out: bool,
}

struct ProgressEntry {
    started: Instant,
    step: String,
}

fn progress_map() -> &'static Mutex<HashMap<&'static str, ProgressEntry>> {
    static MAP: OnceLock<Mutex<HashMap<&'static str, ProgressEntry>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_step(action: &'static str, step: &str) {
    let mut map = progress_map().lock().unwrap_or_else(|e| e.into_inner());
    map.entry(action)
        .and_modify(|e| e.step = step.to_string())
        .or_insert_with(|| ProgressEntry { started: Instant::now(), step: step.to_string() });
}

fn clear_progress(action: &str) {
    progress_map().lock().unwrap_or_else(|e| e.into_inner()).remove(action);
}

pub fn progress(action: &str) -> Option<(String, u64)> {
    let map = progress_map().lock().unwrap_or_else(|e| e.into_inner());
    map.get(action).map(|e| (e.step.clone(), e.started.elapsed().as_millis() as u64))
}

fn truncate_step(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = line.trim_matches('*').trim();
    if line.chars().count() <= 60 {
        return line.to_string();
    }
    format!("{}...", line.chars().take(57).collect::<String>())
}

fn codex_step(line: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind = v["type"].as_str()?;
    let item = &v["item"];
    let item_type = item["type"].as_str().unwrap_or("");
    match (kind, item_type) {
        ("thread.started", _) => Some("Session started".into()),
        ("turn.started", _) => Some("Thinking".into()),
        ("item.started", "command_execution") => {
            Some(format!("Running {}", truncate_step(item["command"].as_str().unwrap_or("command"))))
        }
        ("item.started", "mcp_tool_call") => Some("Calling a tool".into()),
        ("item.started", "web_search") => Some("Searching the web".into()),
        ("item.completed", "reasoning") => {
            let text = truncate_step(item["text"].as_str().unwrap_or(""));
            Some(if text.is_empty() { "Thinking".into() } else { text })
        }
        ("item.started" | "item.updated", "agent_message") => Some("Writing the answer".into()),
        _ => None,
    }
}

type LineHook = Box<dyn FnMut(&str) + Send>;

fn run_proc(mut cmd: std::process::Command, stdin_input: &str, on_line: Option<LineHook>) -> Result<ProcOutput, String> {
    use std::io::{BufRead, Read};
    use std::process::Stdio;

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("cli_missing:{e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_input.as_bytes());
    }

    let stdout_pipe = child.stdout.take().expect("stdout pipe");
    let mut stderr_pipe = child.stderr.take().expect("stderr pipe");

    let stdout_thread = std::thread::spawn(move || {
        let mut on_line = on_line;
        let mut buf = String::new();
        let mut reader = std::io::BufReader::new(stdout_pipe);
        let mut raw = Vec::new();
        while reader.read_until(b'\n', &mut raw).unwrap_or(0) > 0 {
            let line = String::from_utf8_lossy(&raw);
            if let Some(hook) = on_line.as_mut() {
                hook(line.trim_end());
            }
            buf.push_str(&line);
            raw.clear();
        }
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut raw = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut raw);
        String::from_utf8_lossy(&raw).into_owned()
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    let (exit_code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(s)) => break (s.code(), false),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    kill_tree(&mut child);
                    break (None, true);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => {
                kill_tree(&mut child);
                return Err(format!("io:{e}"));
            }
        }
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();

    Ok(ProcOutput { stdout, stderr, exit_code, timed_out })
}

fn tmp_path(prefix: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!("panorama-{prefix}-{nanos}.txt"))
}

fn output_tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().rev().take(5).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn failure_tail(out: &ProcOutput) -> String {
    let tail = output_tail(&out.stderr);
    if !tail.trim().is_empty() {
        return tail;
    }
    let tail = output_tail(&out.stdout);
    if !tail.trim().is_empty() {
        return tail;
    }
    format!("exit code {:?} with no output", out.exit_code)
}

fn wait_for_slot(action: &'static str, provider_id: &str, limit: u32) -> crate::orch::slots::SlotGuard {
    loop {
        let orch_used = {
            let guard = crate::orch::state().lock().unwrap_or_else(|e| e.into_inner());
            crate::orch::running_by_profile(&guard).get(provider_id).copied().unwrap_or(0)
        };
        if let Some(slot) = crate::orch::slots::try_acquire(provider_id, limit.saturating_sub(orch_used)) {
            return slot;
        }
        set_step(action, "Waiting for a free slot");
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

pub fn run_oneshot(opts: OneShotOpts) -> Result<String, String> {
    let Some(base) = crate::panorama_dir() else {
        return Err("io:no panorama dir".to_string());
    };
    let action = opts.action;
    clear_progress(action);
    set_step(action, &format!("Starting {}", opts.provider));

    let _slot: Option<crate::orch::slots::SlotGuard> = match opts.provider.as_str() {
        "claude" | "codex" | "antigravity" => None,
        id => {
            let settings = crate::orch::settings::load(&base);
            settings.providers.iter()
                .find(|p| p.id == id)
                .and_then(|p| p.max_concurrent)
                .filter(|&limit| limit > 0)
                .map(|limit| wait_for_slot(action, id, limit))
        }
    };

    let result = match opts.provider.as_str() {
        "claude" => run_oneshot_claude(action, &opts.model, &opts.prompt),
        "codex" => run_oneshot_codex(action, &opts.model, &opts.prompt),
        "antigravity" => run_oneshot_antigravity(action, &opts.model, &opts.prompt),
        id => run_oneshot_custom(action, id, &opts.model, &opts.prompt, &base),
    };
    clear_progress(action);
    result
}

fn waiting_hook(action: &'static str) -> LineHook {
    set_step(action, "Waiting for the model");
    Box::new(move |_| set_step(action, "Writing the answer"))
}

fn run_oneshot_claude(action: &'static str, model: &str, prompt: &str) -> Result<String, String> {
    let mut cmd = cli_command("claude");
    cmd.args([
        "-p", "--output-format", "text",
        "--tools", "", "--no-session-persistence", "--strict-mcp-config",
    ]);
    if !model.is_empty() {
        cmd.args(["--model", model]);
    }
    cmd.env("CLAUDE_CODE_PLUGIN_DIRS", "");
    let out = run_proc(cmd, prompt, Some(waiting_hook(action)))?;
    if out.timed_out {
        return Err("timeout:claude oneshot timed out after 120s".to_string());
    }
    if out.exit_code == Some(0) {
        Ok(out.stdout)
    } else {
        Err(format!("nonzero_exit:{}", failure_tail(&out)))
    }
}

fn run_oneshot_codex(action: &'static str, model: &str, prompt: &str) -> Result<String, String> {
    let out_file = tmp_path("codex-out");
    let out_path = out_file.to_string_lossy().into_owned();

    let mut cmd = cli_command("codex");
    cmd.args([
        "exec",
        "--skip-git-repo-check",
        "-s", "read-only",
        "--ephemeral",
        "--json",
        "-c", "project_doc_max_bytes=0",
        "-c", "features.shell_tool=false",
        "-c", "web_search=\"disabled\"",
        "-o", &out_path,
    ]);
    if !model.is_empty() {
        cmd.args(["-m", model]);
    }

    let hook: LineHook = Box::new(move |line| {
        if let Some(step) = codex_step(line) {
            set_step(action, &step);
        }
    });
    let proc = run_proc(cmd, prompt, Some(hook))?;

    if proc.timed_out {
        let _ = std::fs::remove_file(&out_file);
        return Err("timeout:codex oneshot timed out after 120s".to_string());
    }
    if proc.exit_code != Some(0) {
        let _ = std::fs::remove_file(&out_file);
        return Err(format!("nonzero_exit:{}", failure_tail(&proc)));
    }

    let content = std::fs::read_to_string(&out_file)
        .map_err(|e| format!("io:read output file: {e}"))?;
    let _ = std::fs::remove_file(&out_file);
    Ok(content)
}

// agy has no stdin prompt in text mode; stream-json input avoids the Windows command-line length limit.
fn run_oneshot_antigravity(action: &'static str, model: &str, prompt: &str) -> Result<String, String> {
    let mut cmd = cli_command("agy");
    cmd.args(["--input-format", "stream-json", "--output-format", "stream-json", "--disable-slash-commands"]);
    if !model.is_empty() {
        cmd.args(["--model", model]);
    }
    cmd.args(["-p", ""]);
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    let input = format!("{}\n", serde_json::json!({ "event": "user", "message": { "content": prompt } }));
    let hook: LineHook = Box::new(move |line| {
        if line.contains("\"text_delta\"") {
            set_step(action, "Writing the answer");
        }
    });
    set_step(action, "Waiting for the model");
    let out = run_proc(cmd, &input, Some(hook))?;
    if out.timed_out {
        return Err("timeout:agy oneshot timed out after 120s".to_string());
    }
    agy_result(&out.stdout).ok_or_else(|| format!("nonzero_exit:{}", failure_tail(&out)))?
}

fn agy_result(stdout: &str) -> Option<Result<String, String>> {
    let result = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["event"] == "result")?;
    let r = &result["result"];
    if r["status"] == "SUCCESS" {
        return Some(Ok(r["response"].as_str().unwrap_or("").to_string()));
    }
    Some(Err(format!("nonzero_exit:{}", r["error"].as_str().unwrap_or("agy failed"))))
}

fn oneshot_effort(allowed: Option<&[Effort]>) -> Effort {
    clamp_effort(allowed, Effort::Low)
}

fn run_oneshot_custom(action: &'static str, provider_id: &str, model: &str, prompt: &str, base: &Path) -> Result<String, String> {
    const NON_CLAUDE_BUILT_INS: &[&str] = &["codex", "pi", "kimi", "opencode"];
    if NON_CLAUDE_BUILT_INS.contains(&provider_id) {
        return Err(format!("not_supported:oneshot is not supported for built-in CLI agent {provider_id}"));
    }
    let profiles = crate::orch::profiles::load_profiles(base);
    let profile = crate::orch::profiles::find_profile(&profiles, provider_id)
        .ok_or_else(|| format!("not_found:provider not found: {provider_id}"))?;

    let resolved_env = crate::orch::profiles::resolve_env(&profile.env, Some(base));

    let settings = crate::orch::settings::load(base);
    let effort = oneshot_effort(settings.allowed_efforts(provider_id));

    let mut cmd = cli_command("claude");
    cmd.args([
        "-p", "--output-format", "text",
        "--tools", "", "--no-session-persistence", "--strict-mcp-config",
    ]);
    if !model.is_empty() {
        cmd.args(["--model", model]);
    }
    cmd.args(["--effort", effort.as_str()]);
    cmd.env("CLAUDE_CODE_PLUGIN_DIRS", "");
    for (k, v) in resolved_env {
        cmd.env(k, v);
    }

    let out = run_proc(cmd, prompt, Some(waiting_hook(action)))?;
    if out.timed_out {
        return Err("timeout:oneshot timed out after 120s".to_string());
    }
    if out.exit_code == Some(0) {
        Ok(out.stdout)
    } else {
        Err(format!("nonzero_exit:{}", failure_tail(&out)))
    }
}

pub(crate) fn resolve_ai_target(settings: &OrchSettings, action: Option<&str>) -> (String, String) {
    let AiActions { default: def, overrides: ov } = &settings.ai_actions;
    let target: Option<&AiTarget> = match action {
        Some("commitMessage") => ov.commit_message.as_ref(),
        Some("tidy") => ov.tidy.as_ref(),
        _ => None,
    };
    match target {
        Some(t) => (t.provider.clone(), t.model.clone()),
        None => (def.provider.clone(), def.model.clone()),
    }
}

pub fn clean_commit_message(raw: &str) -> String {
    raw.lines()
        .map(|l| l.trim().trim_matches('"').trim_matches('`').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

pub fn extract_json_object(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let start = bytes.iter().position(|&b| b == b'{')
        .ok_or_else(|| "no JSON object in response".to_string())?;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape_next = false;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if escape_next {
            escape_next = false;
        } else if in_string {
            match b {
                b'"' => in_string = false,
                b'\\' => escape_next = true,
                _ => {}
            }
        } else {
            match b {
                b'"' => in_string = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(raw[start..=i].to_string());
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    Err("unbalanced JSON object in response".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orch::settings::{AiActionOverrides, AiActions, AiTarget, OrchSettings};

    #[test]
    fn clean_commit_strips_backticks() {
        assert_eq!(clean_commit_message("`feat: add login`"), "feat: add login");
    }

    #[test]
    fn clean_commit_strips_quotes() {
        assert_eq!(clean_commit_message("\"fix: broken auth\""), "fix: broken auth");
    }

    #[test]
    fn clean_commit_takes_first_nonempty_line() {
        let raw = "\n\nfeat: add search\n\nSome explanation";
        assert_eq!(clean_commit_message(raw), "feat: add search");
    }

    #[test]
    fn clean_commit_strips_whitespace() {
        assert_eq!(clean_commit_message("  fix: typo  "), "fix: typo");
    }

    #[test]
    fn extract_json_simple() {
        let raw = r#"Here is the plan: {"projectOrder":["a"],"frames":[]}"#;
        let json = extract_json_object(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["projectOrder"][0], "a");
    }

    #[test]
    fn extract_json_fenced_block() {
        let raw = "Some prose\n```json\n{\"projectOrder\":[],\"frames\":[]}\n```\nMore text";
        let json = extract_json_object(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["frames"].as_array().unwrap().is_empty());
    }

    #[test]
    fn extract_json_nested() {
        let raw = r#"{"a":{"b":1},"c":[]}"#;
        let json = extract_json_object(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["a"]["b"], 1);
    }

    #[test]
    fn extract_json_string_with_braces() {
        let raw = r#"{"key":"value with {braces} inside"}"#;
        let json = extract_json_object(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["key"].as_str().unwrap(), "value with {braces} inside");
    }

    #[test]
    fn codex_step_maps_events() {
        assert_eq!(codex_step(r#"{"type":"turn.started"}"#).as_deref(), Some("Thinking"));
        let cmd = r#"{"type":"item.started","item":{"type":"command_execution","command":"ls src"}}"#;
        assert_eq!(codex_step(cmd).as_deref(), Some("Running ls src"));
        let reasoning = r#"{"type":"item.completed","item":{"type":"reasoning","text":"**Grouping tiles**\nmore"}}"#;
        assert_eq!(codex_step(reasoning).as_deref(), Some("Grouping tiles"));
        assert_eq!(codex_step(r#"{"type":"item.completed","item":{"type":"error"}}"#), None);
        assert_eq!(codex_step("not json"), None);
    }

    #[test]
    fn extract_json_no_object_errors() {
        assert!(extract_json_object("no json here").is_err());
    }

    #[test]
    fn resolve_target_uses_default_when_no_override() {
        let s = OrchSettings {
            ai_actions: AiActions {
                default: AiTarget { provider: "claude".into(), model: "sonnet".into() },
                overrides: AiActionOverrides::default(),
            },
            ..OrchSettings::default()
        };
        let (p, m) = resolve_ai_target(&s, Some("commitMessage"));
        assert_eq!(p, "claude");
        assert_eq!(m, "sonnet");
    }

    #[test]
    fn resolve_target_uses_override_when_present() {
        let s = OrchSettings {
            ai_actions: AiActions {
                default: AiTarget { provider: "claude".into(), model: "haiku".into() },
                overrides: AiActionOverrides {
                    commit_message: Some(AiTarget { provider: "codex".into(), model: "o3".into() }),
                    tidy: None,
                },
            },
            ..OrchSettings::default()
        };
        let (p, m) = resolve_ai_target(&s, Some("commitMessage"));
        assert_eq!(p, "codex");
        assert_eq!(m, "o3");
    }

    #[test]
    fn resolve_target_tidy_override_independent() {
        let s = OrchSettings {
            ai_actions: AiActions {
                default: AiTarget { provider: "claude".into(), model: "haiku".into() },
                overrides: AiActionOverrides {
                    commit_message: None,
                    tidy: Some(AiTarget { provider: "claude".into(), model: "opus".into() }),
                },
            },
            ..OrchSettings::default()
        };
        let (p, m) = resolve_ai_target(&s, Some("tidy"));
        assert_eq!(p, "claude");
        assert_eq!(m, "opus");
        let (p2, m2) = resolve_ai_target(&s, Some("commitMessage"));
        assert_eq!(p2, "claude");
        assert_eq!(m2, "haiku");
    }

    #[test]
    #[ignore]
    fn ai_oneshot_real_claude_haiku() {
        let out = run_oneshot(OneShotOpts {
            action: "test",
            provider: "claude".into(),
            model: "haiku".into(),
            prompt: "Reply with exactly the words: hello world".into(),
        })
        .expect("oneshot should succeed");
        eprintln!("real claude haiku output:\n{out}");
        assert!(!out.trim().is_empty());
        assert!(out.to_lowercase().contains("hello"));
    }

    #[test]
    #[ignore]
    fn ai_oneshot_real_antigravity() {
        let out = run_oneshot(OneShotOpts {
            action: "test",
            provider: "antigravity".into(),
            model: "gemini-3.8-flash-low".into(),
            prompt: "Reply with exactly the words: hello world".into(),
        })
        .expect("oneshot should succeed");
        eprintln!("real agy output:\n{out}");
        assert!(out.to_lowercase().contains("hello"));
    }

    #[test]
    #[ignore]
    fn ai_oneshot_real_codex() {
        let out = run_oneshot(OneShotOpts {
            action: "test",
            provider: "codex".into(),
            model: String::new(),
            prompt: "Reply with exactly the words: hello world".into(),
        })
        .expect("oneshot should succeed");
        eprintln!("real codex output:\n{out}");
        assert!(out.to_lowercase().contains("hello"));
    }

    #[test]
    fn oneshot_effort_defaults_to_low_when_unrestricted() {
        assert_eq!(oneshot_effort(None), Effort::Low);
    }

    #[test]
    fn oneshot_effort_clamps_low_to_nearest_allowed() {
        let allowed = [Effort::Medium, Effort::High];
        assert_eq!(oneshot_effort(Some(&allowed)), Effort::Medium);
    }

    #[test]
    fn oneshot_effort_keeps_low_when_allowed() {
        let allowed = [Effort::Low, Effort::High, Effort::Xhigh];
        assert_eq!(oneshot_effort(Some(&allowed)), Effort::Low);
    }

    #[test]
    fn agy_result_reads_success_and_error() {
        let ok = "{\"event\":\"init\"}\n{\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"feat: x\\n\"}}\n";
        assert_eq!(agy_result(ok), Some(Ok("feat: x\n".to_string())));
        let err = "{\"event\":\"result\",\"result\":{\"status\":\"ERROR\",\"error\":\"boom\"}}";
        assert_eq!(agy_result(err), Some(Err("nonzero_exit:boom".to_string())));
        assert_eq!(agy_result("garbage"), None);
    }
}
