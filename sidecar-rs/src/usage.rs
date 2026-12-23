use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use chat_session::SessionEvent;
use panorama_runtime::usage::{claude_token, now_ms, to_ms, LiveWindow, Outcome, Step, UsageCache, RATE_LIMITED};
use serde_json::Value;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

static FETCHING: Mutex<()> = Mutex::new(());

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

fn claude_cache(account: &str) -> Option<UsageCache> {
    Some(UsageCache::new(&crate::panorama_dir()?, "claude", account))
}

fn fetch(dir: PathBuf) -> Outcome {
    let credentials: Value = std::fs::read(dir.join(".credentials.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or(Value::Null);
    let Some(token) = claude_token(&credentials, now_ms()) else {
        return Outcome::SignedOut;
    };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
    let sent = agent
        .get(USAGE_URL)
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .set("User-Agent", "claude-code/2.1.0")
        .call();
    match sent {
        Ok(res) => match res.into_string().map_err(|e| e.to_string()).and_then(|body| serde_json::from_str(&body).map_err(|e| e.to_string())) {
            Ok(data) => Outcome::Read(data),
            Err(e) => Outcome::Failed(e),
        },
        Err(ureq::Error::Status(401 | 403, _)) => Outcome::SignedOut,
        Err(ureq::Error::Status(429, res)) => Outcome::RateLimited { retry_after: res.header("retry-after").map(str::to_string) },
        Err(ureq::Error::Status(code, _)) => Outcome::Failed(format!("HTTP {code}")),
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

pub(crate) fn get(tile_id: &str, fresh: bool) -> Result<Value, String> {
    let cache = claude_cache(&crate::accounts::claude_account_for_tile(tile_id)).ok_or("no Panorama folder")?;
    let _one_at_a_time = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
    let result = match cache.begin(fresh, now_ms()) {
        Step::Use(result) => result,
        Step::Fetch => cache.finish(fetch(claude_dir(tile_id)), now_ms()),
    };
    result.map(|reading| reading.data).map_err(|e| {
        if e == RATE_LIMITED { "Rate limited, retrying in a few minutes".into() } else { e }
    })
}

fn tile_windows(status: &Value) -> Vec<LiveWindow> {
    let rows = status["rateLimits"].as_array().map(Vec::as_slice).unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            let key = ["five_hour", "seven_day"].into_iter().find(|key| row["kind"] == *key)?;
            Some(LiveWindow { key, used: row["percentUsed"].as_f64()?, resets_at: to_ms(&row["resetsAt"])? })
        })
        .collect()
}

fn session_windows(event: &SessionEvent) -> Vec<LiveWindow> {
    let SessionEvent::RateLimit { utilization, resets_at, seven_day } = event else {
        return Vec::new();
    };
    let window = |key, used: f32, resets_at: Option<i64>| {
        let used = (f64::from(used) * 1000.0).round() / 10.0;
        Some(LiveWindow { key, used, resets_at: resets_at? * 1000 })
    };
    [
        window("five_hour", *utilization, *resets_at),
        seven_day.as_ref().and_then(|w| window("seven_day", w.utilization, w.resets_at)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(crate) fn observe_tile(tile_id: &str, status: &Value) {
    let windows = tile_windows(status);
    if windows.is_empty() {
        return;
    }
    if let Some(cache) = claude_cache(&crate::accounts::claude_account_for_tile(tile_id)) {
        cache.observe(&windows, now_ms());
    }
}

pub(crate) fn observe_session(account: Option<&str>, event: &SessionEvent) {
    let windows = session_windows(event);
    if windows.is_empty() {
        return;
    }
    if let Some(cache) = claude_cache(crate::accounts::session_account(account)) {
        std::thread::spawn(move || cache.observe(&windows, now_ms()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chat_session::RateLimitWindow;
    use serde_json::json;

    fn plain(windows: Vec<LiveWindow>) -> Vec<(&'static str, f64, i64)> {
        windows.into_iter().map(|w| (w.key, w.used, w.resets_at)).collect()
    }

    #[test]
    fn reads_the_plan_windows_a_tile_reports() {
        let status = json!({ "rateLimits": [
            { "kind": "five_hour", "percentUsed": 23.5, "resetsAt": "2026-11-22T06:35:13Z" },
            { "kind": "seven_day", "percentUsed": 7 },
            { "kind": "spend_limit", "percentUsed": 50, "resetsAt": "2026-11-22T06:35:13Z" }
        ] });
        assert_eq!(plain(tile_windows(&status)), [("five_hour", 23.5, 1_795_329_313_000)]);
        assert!(tile_windows(&json!({ "status": "idle" })).is_empty());
    }

    #[test]
    fn reads_the_plan_windows_a_chat_reports() {
        let event = SessionEvent::RateLimit {
            utilization: 0.29,
            resets_at: Some(100),
            seven_day: Some(RateLimitWindow { utilization: 0.5, resets_at: Some(200) }),
        };
        assert_eq!(plain(session_windows(&event)), [("five_hour", 29.0, 100_000), ("seven_day", 50.0, 200_000)]);
        assert!(session_windows(&SessionEvent::TurnStarted).is_empty());
    }
}
