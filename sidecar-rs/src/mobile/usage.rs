use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

const CACHE_TTL: Duration = Duration::from_secs(60);
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Instant, Value)>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<PathBuf, (Instant, Value)>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn home() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
        .map(PathBuf::from)
}

fn claude_dir(tile_id: &str) -> PathBuf {
    crate::accounts::claude_dir_for_tile(tile_id)
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok().map(PathBuf::from))
        .or_else(|| home().map(|h| h.join(".claude")))
        .unwrap_or_else(|| PathBuf::from(".claude"))
}

fn read_token(dir: &PathBuf) -> Result<String, String> {
    let path = dir.join(".credentials.json");
    let raw = std::fs::read_to_string(&path).map_err(|_| "signed-out".to_string())?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "signed-out".to_string())?;
    v["claudeAiOauth"]["accessToken"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "signed-out".to_string())
}

fn fetch_usage(dir: PathBuf) -> Result<Value, String> {
    let token = read_token(&dir)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build();
    let res = agent
        .get(USAGE_URL)
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .set("User-Agent", "claude-code/2.1.0")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(401, _) | ureq::Error::Status(403, _) => "signed-out".to_string(),
            ureq::Error::Status(code, _) => format!("HTTP {code}"),
            other => other.to_string(),
        })?;
    let body = res.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

pub fn get(tile_id: &str, fresh: bool) -> Result<Value, String> {
    let dir = claude_dir(tile_id);
    if !fresh {
        if let Ok(lock) = cache().lock() {
            if let Some((ts, val)) = lock.get(&dir) {
                if ts.elapsed() < CACHE_TTL {
                    return Ok(val.clone());
                }
            }
        }
    }
    let result = fetch_usage(dir.clone())?;
    if let Ok(mut lock) = cache().lock() {
        lock.insert(dir, (Instant::now(), result.clone()));
    }
    Ok(result)
}
