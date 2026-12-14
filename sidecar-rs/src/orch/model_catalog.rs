use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

const TTL: Duration = Duration::from_secs(600);
const PROCESS_TIMEOUT: Duration = Duration::from_secs(15);

struct Entry {
    fetched_at: Instant,
    models: Vec<String>,
}

fn mem_cache() -> &'static Mutex<HashMap<String, Entry>> {
    static C: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn catalog_path(base: &Path) -> PathBuf {
    base.join("orch").join("model-catalog.json")
}

fn load_disk_cache(base: &Path) -> HashMap<String, Vec<String>> {
    std::fs::read_to_string(catalog_path(base))
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, Vec<String>>>(&s).ok())
        .unwrap_or_default()
}

fn save_disk_cache(base: &Path, map: &HashMap<String, Vec<String>>) {
    let Ok(json) = serde_json::to_string(map) else { return };
    if let Some(dir) = catalog_path(base).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(catalog_path(base), json);
}

fn cli_command(exe: &str, args: &[&str]) -> std::process::Command {
    let mut c = crate::orch::cli_env::cli_command(exe);
    c.args(args);
    c
}

fn run_cmd(mut cmd: std::process::Command) -> Result<String, String> {
    use std::io::Read;
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + PROCESS_TIMEOUT;
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if Instant::now() >= deadline {
            crate::orch::cli_env::kill_tree(&mut child);
            return Err("timeout".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let buf = reader.join().map_err(|_| "stdout reader panicked".to_string())?;
    String::from_utf8(buf).map_err(|e| e.to_string())
}

fn codex_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var("CODEX_HOME").ok().filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())?;
    Some(Path::new(&home).join(".codex"))
}

pub fn user_home() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
        .map(PathBuf::from)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeCatalogModel {
    pub id: String,
    pub name: String,
    pub main: bool,
    pub context_window: Option<u64>,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub fast: bool,
}

pub struct ClaudeCatalog {
    pub models: Vec<ClaudeCatalogModel>,
    pub default_model: Option<String>,
}

pub fn claude_config_dir(home: &Path) -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"))
}

fn newest_cc_catalog(config_dir: &Path) -> Option<Value> {
    let dir = config_dir.join("cache").join("model-catalog");
    let newest = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with("-cc.json"))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
    let raw = std::fs::read_to_string(newest.path()).ok()?;
    serde_json::from_str(&raw).ok()
}

fn str_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub fn parse_claude_catalog(doc: &Value, settings_model: Option<&str>) -> ClaudeCatalog {
    let config = &doc["catalog"]["config"];
    let models: Vec<ClaudeCatalogModel> = config["models"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            Some(ClaudeCatalogModel {
                id: m["id"].as_str()?.to_string(),
                name: m["name"].as_str().unwrap_or_default().to_string(),
                main: m["section"].as_str() == Some("main"),
                context_window: m["runtime"]["max_input_tokens"].as_u64(),
                efforts: str_list(&m["runtime"]["effort_levels"]),
                default_effort: m["runtime"]["default_effort"].as_str().map(str::to_string),
                fast: m.get("fast_mode").is_some_and(|f| !f.is_null()),
            })
        })
        .collect();
    let resolved = settings_model.map(|raw| {
        let alias = raw.split('[').next().unwrap_or(raw);
        config["provider_alias_targets"][alias]["default"]
            .as_str()
            .unwrap_or(alias)
            .to_string()
    });
    let default_model = resolved
        .filter(|id| models.iter().any(|m| &m.id == id))
        .or_else(|| models.iter().find(|m| m.main).map(|m| m.id.clone()));
    ClaudeCatalog { models, default_model }
}

pub fn claude_catalog(home: &Path) -> Option<ClaudeCatalog> {
    let config_dir = claude_config_dir(home);
    let doc = newest_cc_catalog(&config_dir)?;
    let settings_model = std::fs::read_to_string(config_dir.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["model"].as_str().map(str::to_string));
    let catalog = parse_claude_catalog(&doc, settings_model.as_deref());
    match catalog.models.is_empty() {
        true => None,
        false => Some(catalog),
    }
}

pub fn claude_model_fast_map(home: &Path) -> HashMap<String, bool> {
    let dir = home.join(".claude").join("cache").join("model-catalog");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with("-cc.json") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(models) = value["catalog"]["config"]["models"].as_array() else {
            continue;
        };
        for model in models {
            let Some(id) = model["id"].as_str() else {
                continue;
            };
            map.insert(id.to_string(), model.get("fast_mode").is_some());
        }
    }
    map
}

pub fn model_supports_fast(fast_map: &HashMap<String, bool>, model_id: &str) -> bool {
    if let Some(fast) = fast_map.get(model_id) {
        return *fast;
    }
    let prefix = format!("claude-{model_id}-");
    let latest = fast_map
        .keys()
        .filter(|id| id.starts_with(&prefix))
        .max_by(|left, right| {
            compare_versions(
                left.trim_start_matches(&prefix),
                right.trim_start_matches(&prefix),
            )
        });
    latest.is_some_and(|id| fast_map[id])
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let left_parts: Vec<u32> = left
        .split('-')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect();
    let right_parts: Vec<u32> = right
        .split('-')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect();
    left_parts.cmp(&right_parts)
}

pub fn parse_codex_models(json: &str) -> Vec<String> {
    let v: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    let Some(arr) = v["models"].as_array() else { return vec![] };
    arr.iter()
        .filter(|m| m["visibility"].as_str() == Some("list"))
        .filter_map(|m| m["slug"].as_str().map(str::to_string))
        .collect()
}

pub fn parse_pi_models(output: &str) -> Vec<String> {
    output.lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let provider = parts.next()?;
            let model = parts.next()?;
            Some(format!("{provider}/{model}"))
        })
        .collect()
}

pub fn parse_opencode_models(output: &str) -> Vec<String> {
    output.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.contains('/') && !l.contains(char::is_whitespace))
        .map(str::to_string)
        .collect()
}

pub fn parse_agy_models(output: &str) -> Vec<String> {
    output.lines()
        .filter(|l| l.contains('\t'))
        .filter_map(|l| l.split('\t').next().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        .collect()
}

pub fn parse_kimi_config(toml: &str) -> Vec<String> {
    let mut result = Vec::new();
    for line in toml.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("[models.\"") {
            if let Some(id) = rest.strip_suffix("\"]") {
                result.push(id.to_string());
            }
        }
    }
    result
}

fn seed(profile_id: &str) -> Vec<String> {
    if profile_id == "claude" {
        vec!["haiku".into(), "sonnet".into(), "opus".into()]
    } else {
        vec![]
    }
}

fn discover(profile_id: &str) -> Result<Vec<String>, String> {
    match profile_id {
        "claude" => Ok(seed("claude")),
        "codex" => {
            let path = codex_home().ok_or("no codex home")?.join("models_cache.json");
            let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let models = parse_codex_models(&content);
            if models.is_empty() {
                return Err("no models with visibility=list in models_cache.json".into());
            }
            Ok(models)
        }
        "pi" => {
            let output = run_cmd(cli_command("pi", &["--list-models"]))?;
            let models = parse_pi_models(&output);
            if models.is_empty() {
                return Err("empty output from pi --list-models".into());
            }
            Ok(models)
        }
        "opencode" => {
            let output = run_cmd(cli_command("opencode", &["models"]))?;
            let models = parse_opencode_models(&output);
            if models.is_empty() {
                return Err("empty output from opencode models".into());
            }
            Ok(models)
        }
        "kimi" => {
            let home = user_home().ok_or("no home dir")?;
            let content = std::fs::read_to_string(home.join(".kimi-code").join("config.toml"))
                .or_else(|_| std::fs::read_to_string(home.join(".kimi").join("config.toml")))
                .map_err(|e| e.to_string())?;
            let models = parse_kimi_config(&content);
            if models.is_empty() {
                return Err("no [models.\"...\"] sections in kimi config".into());
            }
            Ok(models)
        }
        "antigravity" => {
            let mut cmd = cli_command("agy", &["models"]);
            cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
            let output = run_cmd(cmd)?;
            let models = parse_agy_models(&output);
            if models.is_empty() {
                return Err("empty output from agy models".into());
            }
            Ok(models)
        }
        _ => Ok(vec![]),
    }
}

fn get_cached(profile_id: &str, base: &Path) -> Option<(Vec<String>, bool)> {
    {
        let guard = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(profile_id) {
            let fresh = entry.fetched_at.elapsed() < TTL;
            return Some((entry.models.clone(), fresh));
        }
    }
    let disk = load_disk_cache(base);
    disk.get(profile_id).filter(|m| !m.is_empty()).map(|m| (m.clone(), false))
}

fn store_cache(profile_id: &str, models: Vec<String>, base: &Path) {
    {
        let mut guard = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(profile_id.to_string(), Entry { fetched_at: Instant::now(), models: models.clone() });
    }
    static DISK_LOCK: Mutex<()> = Mutex::new(());
    let _disk = DISK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut disk = load_disk_cache(base);
    disk.insert(profile_id.to_string(), models);
    save_disk_cache(base, &disk);
}

fn mark_attempted(profile_id: &str, base: &Path) {
    let models = get_cached(profile_id, base).map(|(m, _)| m).unwrap_or_else(|| seed(profile_id));
    let mut guard = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(profile_id.to_string(), Entry { fetched_at: Instant::now(), models });
}

fn refresh_one(profile_id: &str, base: &Path) {
    match discover(profile_id) {
        Ok(models) if !models.is_empty() => store_cache(profile_id, models, base),
        Ok(_) => mark_attempted(profile_id, base),
        Err(e) => {
            eprintln!("[orch] model discovery failed for {profile_id}: {e}");
            mark_attempted(profile_id, base);
        }
    }
}

fn refresh_parallel(ids: &[String], base: &Path) {
    std::thread::scope(|s| {
        for id in ids {
            s.spawn(move || refresh_one(id, base));
        }
    });
}

pub fn prepare(ids: Vec<String>, base: PathBuf, force: bool) {
    let mut now = Vec::new();
    let mut later = Vec::new();
    for id in ids {
        match get_cached(&id, &base) {
            Some((_, true)) if !force => {}
            Some((_, false)) if !force => later.push(id),
            _ => now.push(id),
        }
    }
    if !later.is_empty() {
        for id in &later {
            mark_attempted(id, &base);
        }
        let base_bg = base.clone();
        std::thread::spawn(move || refresh_parallel(&later, &base_bg));
    }
    refresh_parallel(&now, &base);
}

pub fn models_for(profile_id: &str, base: &Path) -> Vec<String> {
    get_cached(profile_id, base).map(|(m, _)| m).unwrap_or_else(|| seed(profile_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_visibility_filter() {
        let json = r#"{"models":[
            {"slug":"gpt-6.1-sol","visibility":"list"},
            {"slug":"gpt-5.1-hidden","visibility":"hidden"},
            {"slug":"gpt-6.2-astra","visibility":"list"}
        ]}"#;
        let models = parse_codex_models(json);
        assert_eq!(models, vec!["gpt-6.1-sol", "gpt-6.2-astra"]);
    }

    #[test]
    fn claude_catalog_resolves_settings_alias() {
        let doc: Value = serde_json::from_str(
            r#"{"catalog":{"config":{
                "provider_alias_targets":{"opus":{"default":"claude-opus-9"}},
                "models":[
                    {"id":"claude-sonnet-9","name":"Sonnet 9","section":"main",
                     "runtime":{"max_input_tokens":200000,"effort_levels":["low","high"],"default_effort":"high"}},
                    {"id":"claude-opus-9","name":"Opus 9","section":"main","fast_mode":{"type":"toggle"},
                     "runtime":{"max_input_tokens":1000000}},
                    {"id":"claude-old","name":"Old","section":"overflow"}
                ]}}}"#,
        )
        .unwrap();
        let catalog = parse_claude_catalog(&doc, Some("opus[1m]"));
        assert_eq!(catalog.default_model.as_deref(), Some("claude-opus-9"));
        assert_eq!(catalog.models.len(), 3);
        assert_eq!(catalog.models[0].efforts, vec!["low", "high"]);
        assert_eq!(catalog.models[0].default_effort.as_deref(), Some("high"));
        assert!(catalog.models[1].fast);
        assert_eq!(catalog.models[1].context_window, Some(1_000_000));
        assert!(!catalog.models[2].main);

        let fallback = parse_claude_catalog(&doc, None);
        assert_eq!(fallback.default_model.as_deref(), Some("claude-sonnet-9"));
    }

    #[test]
    fn codex_empty_on_bad_json() {
        assert!(parse_codex_models("not json").is_empty());
        assert!(parse_codex_models("{}").is_empty());
        assert!(parse_codex_models(r#"{"models":[]}"#).is_empty());
    }

    #[test]
    fn codex_no_list_models_gives_empty() {
        let json = r#"{"models":[{"slug":"x","visibility":"hidden"}]}"#;
        assert!(parse_codex_models(json).is_empty());
    }

    #[test]
    fn pi_table_parse() {
        let output = "provider  model  context  max-out  thinking  images\n\
                      openai    gpt-5    128k     16k      no        yes\n\
                      openrouter  google/gemini-3.8-flash  200k  8k  yes  no\n";
        let models = parse_pi_models(output);
        assert_eq!(models, vec!["openai/gpt-5", "openrouter/google/gemini-3.8-flash"]);
    }

    #[test]
    fn pi_skips_header_and_empty_lines() {
        let output = "provider  model  context\n\n  anthropic  claude-sonnet  200k\n";
        let models = parse_pi_models(output);
        assert_eq!(models, vec!["anthropic/claude-sonnet"]);
    }

    #[test]
    fn pi_empty_output_gives_empty() {
        assert!(parse_pi_models("").is_empty());
        assert!(parse_pi_models("provider  model  context\n").is_empty());
    }

    #[test]
    fn opencode_keeps_slash_lines() {
        let output = "openai/gpt-5\nanthropic/claude-opus\n\n# comment\nno-slash\n";
        let models = parse_opencode_models(output);
        assert_eq!(models, vec!["openai/gpt-5", "anthropic/claude-opus"]);
    }

    #[test]
    fn opencode_rejects_lines_with_whitespace() {
        let output = "openai/gpt-5\nsome model/with space\n";
        let models = parse_opencode_models(output);
        assert_eq!(models, vec!["openai/gpt-5"]);
    }

    #[test]
    fn kimi_config_section_headers() {
        let toml = r#"
[settings]
key = "value"

[models."openai-codex/gpt-5.6-sol"]
price = 0.01

[models."anthropic/claude-haiku-5"]
price = 0.001
"#;
        let models = parse_kimi_config(toml);
        assert_eq!(models, vec!["openai-codex/gpt-5.6-sol", "anthropic/claude-haiku-5"]);
    }

    #[test]
    fn kimi_config_no_sections_gives_empty() {
        assert!(parse_kimi_config("[settings]\nfoo = bar\n").is_empty());
        assert!(parse_kimi_config("").is_empty());
    }

    #[test]
    fn agy_tab_parse() {
        let output = "Fetching available models...\ngemini-3.8-flash-high\tGemini 3.8 Flash (High)\ngemini-2.5-pro\tGemini 2.5 Pro\n";
        let models = parse_agy_models(output);
        assert_eq!(models, vec!["gemini-3.8-flash-high", "gemini-2.5-pro"]);
    }

    #[test]
    fn agy_skips_lines_without_tab() {
        let output = "no-tab-line\nslug\tlabel\n";
        let models = parse_agy_models(output);
        assert_eq!(models, vec!["slug"]);
    }

    #[test]
    fn agy_empty_output_gives_empty() {
        assert!(parse_agy_models("").is_empty());
        assert!(parse_agy_models("Fetching available models...\n").is_empty());
    }

    #[test]
    fn claude_seed() {
        let models = discover("claude").unwrap();
        assert_eq!(models, vec!["haiku", "sonnet", "opus"]);
    }

    #[test]
    fn fast_map_reads_cc_catalog_and_resolves_aliases() {
        let dir = std::env::temp_dir().join(format!(
            "panorama-fast-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(dir.join(".claude").join("cache").join("model-catalog")).unwrap();
        std::fs::write(
            dir.join(".claude").join("cache").join("model-catalog").join("org-cc.json"),
            r#"{"catalog":{"config":{"models":[
                {"id":"claude-opus-5-5","fast_mode":{"type":"toggle"}},
                {"id":"claude-opus-5"},
                {"id":"claude-sonnet-5-5"}
            ]}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join(".claude").join("cache").join("model-catalog").join("org-ccd.json"),
            r#"{"catalog":{"config":{"models":[]}}}"#,
        )
        .unwrap();
        let map = claude_model_fast_map(&dir);
        assert_eq!(map.get("claude-opus-5-5"), Some(&true));
        assert_eq!(map.get("claude-opus-5"), Some(&false));
        assert_eq!(map.get("claude-sonnet-5-5"), Some(&false));
        assert!(model_supports_fast(&map, "claude-opus-5-5"));
        assert!(model_supports_fast(&map, "opus"));
        assert!(!model_supports_fast(&map, "sonnet"));
        assert!(!model_supports_fast(&map, "haiku"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_profile_gives_empty() {
        let models = discover("unknown-agent-xyz").unwrap();
        assert!(models.is_empty());
    }
}
