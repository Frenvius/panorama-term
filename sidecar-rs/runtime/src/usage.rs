use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const MINUTE: u64 = 60_000;
// Callers tick every 5 minutes; the slack keeps a slightly early tick from skipping a whole round.
const READ_EVERY: u64 = 15 * MINUTE - 30_000;
// Live readings only carry the 5h and weekly windows, so the full answer is still read now and then.
const FULL_READ_EVERY: u64 = 60 * MINUTE - 30_000;
const STALE_AFTER: u64 = 25 * MINUTE;
const RETRY_GAP: u64 = MINUTE;
const FORCED_GAP: u64 = 10_000;
const LIVE_WRITE_GAP: u64 = 30_000;
const SAME_RESET: i64 = 60_000;
// The endpoint rounds 29.2% up to 30 while a session reports 29 for the same window.
const ROUNDING: f64 = 1.0;
const MAX_HOLD: u64 = 24 * 60 * MINUTE;
const HOLD_FLOORS: [u64; 4] = [5 * MINUTE, 15 * MINUTE, 30 * MINUTE, 60 * MINUTE];

pub const SIGNED_OUT: &str = "signed-out";
pub const RATE_LIMITED: &str = "rate-limited";

static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub data: Value,
    pub seen_at: u64,
    pub stale: bool,
}

#[derive(Debug)]
pub enum Step {
    Fetch,
    Use(Result<Reading, String>),
}

pub enum Outcome {
    Read(Value),
    RateLimited { retry_after: Option<String> },
    SignedOut,
    Failed(String),
}

pub struct LiveWindow {
    pub key: &'static str,
    pub used: f64,
    pub resets_at: i64,
}

#[derive(Default)]
struct Record {
    data: Value,
    fetched_at: u64,
    live_at: u64,
    attempt_at: u64,
    retry_at: u64,
    strikes: u64,
    error: Option<String>,
}

impl Record {
    fn load(path: &Path) -> Record {
        let raw: Value = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let num = |key: &str| raw[key].as_u64().unwrap_or(0);
        Record {
            data: raw["data"].clone(),
            fetched_at: num("fetchedAt"),
            live_at: num("liveAt"),
            attempt_at: num("attemptAt"),
            retry_at: num("retryAt"),
            strikes: num("strikes"),
            error: raw["error"].as_str().map(str::to_string),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = json!({
            "data": self.data,
            "fetchedAt": self.fetched_at,
            "liveAt": self.live_at,
            "attemptAt": self.attempt_at,
            "retryAt": self.retry_at,
            "strikes": self.strikes,
            "error": self.error,
        });
        let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&tmp, body.to_string())?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    fn seen_at(&self) -> u64 {
        self.fetched_at.max(self.live_at)
    }

    fn is_due(&self, force: bool, now: u64) -> bool {
        let gap = if force { FORCED_GAP } else { RETRY_GAP };
        if self.retry_at > now || within(self.attempt_at, gap, now) {
            return false;
        }
        force || !within(self.seen_at(), READ_EVERY, now) || !within(self.fetched_at, FULL_READ_EVERY, now)
    }

    fn reading(&self, now: u64) -> Result<Reading, String> {
        if self.error.as_deref() == Some(SIGNED_OUT) {
            return Err(SIGNED_OUT.into());
        }
        if self.data.is_null() {
            return Err(self.error.clone().unwrap_or_else(|| "no-data".into()));
        }
        Ok(Reading {
            data: expire(self.data.clone(), now),
            seen_at: self.seen_at(),
            stale: !within(self.seen_at(), STALE_AFTER, now),
        })
    }
}

fn within(at: u64, span: u64, now: u64) -> bool {
    now >= at && now - at < span
}

fn expire(mut data: Value, now: u64) -> Value {
    let passed = |reset: &Value| to_ms(reset).is_some_and(|at| at <= now as i64);
    for key in ["five_hour", "seven_day"] {
        if passed(&data[key]["resets_at"]) {
            data[key]["utilization"] = 0.into();
            data[key]["resets_at"] = Value::Null;
        }
    }
    if let Some(limits) = data.get_mut("limits").and_then(Value::as_array_mut) {
        for limit in limits.iter_mut().filter(|limit| passed(&limit["resets_at"])) {
            limit["percent"] = 0.into();
            limit["resets_at"] = Value::Null;
        }
    }
    data
}

/// The last usage answer of one account, kept on disk so every process and page reload shares it.
pub struct UsageCache {
    path: PathBuf,
}

impl UsageCache {
    pub fn new(panorama_dir: &Path, provider: &str, account: &str) -> UsageCache {
        UsageCache { path: panorama_dir.join("usage").join(format!("{provider}-{account}.json")) }
    }

    pub fn begin(&self, force: bool, now: u64) -> Step {
        let _guard = lock();
        let mut record = Record::load(&self.path);
        if !record.is_due(force, now) {
            return Step::Use(record.reading(now));
        }
        record.attempt_at = now;
        self.save(&record);
        Step::Fetch
    }

    pub fn finish(&self, outcome: Outcome, now: u64) -> Result<Reading, String> {
        let _guard = lock();
        let mut record = Record::load(&self.path);
        match outcome {
            Outcome::Read(data) => {
                record = Record { data, fetched_at: now, attempt_at: record.attempt_at, ..Record::default() };
            }
            Outcome::RateLimited { retry_after } => {
                let floor = HOLD_FLOORS[(record.strikes as usize).min(HOLD_FLOORS.len() - 1)];
                let asked = retry_after.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).saturating_mul(1000);
                record.retry_at = now + asked.max(floor).min(MAX_HOLD);
                record.strikes += 1;
                record.error = Some(RATE_LIMITED.into());
            }
            Outcome::SignedOut => record.error = Some(SIGNED_OUT.into()),
            Outcome::Failed(message) => record.error = Some(message),
        }
        self.save(&record);
        record.reading(now)
    }

    /// Takes the windows a running session reported. An idle session keeps reporting old figures, so
    /// usage may only grow inside a window; the next full read corrects anything else.
    pub fn observe(&self, windows: &[LiveWindow], now: u64) {
        let _guard = lock();
        let mut record = Record::load(&self.path);
        let mut changed = false;
        let mut confirmed = false;
        for window in windows.iter().filter(|w| w.resets_at > now as i64) {
            let known = &record.data[window.key];
            let used = known["utilization"].as_f64().unwrap_or(-1.0);
            let shift = window.resets_at - to_ms(&known["resets_at"]).unwrap_or(0);
            let newer_window = shift > SAME_RESET;
            if shift < -SAME_RESET || (!newer_window && window.used < used - ROUNDING) {
                return;
            }
            confirmed = true;
            if newer_window || window.used > used {
                if !record.data.is_object() {
                    record.data = json!({});
                }
                record.data[window.key] = json!({ "utilization": window.used, "resets_at": window.resets_at });
                changed = true;
            }
        }
        if !confirmed || (!changed && within(record.live_at, LIVE_WRITE_GAP, now)) {
            return;
        }
        record.live_at = now;
        record.error = None;
        self.save(&record);
    }

    pub fn forget(&self) {
        let _guard = lock();
        let _ = std::fs::remove_file(&self.path);
    }

    fn save(&self, record: &Record) {
        if let Err(e) = record.save(&self.path) {
            eprintln!("[usage] save {}: {e}", self.path.display());
        }
    }
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// An OAuth token that is already past its expiry can only be answered with 401.
pub fn claude_token(credentials: &Value, now: u64) -> Option<&str> {
    let oauth = &credentials["claudeAiOauth"];
    if oauth["expiresAt"].as_u64().is_some_and(|at| at <= now) {
        return None;
    }
    oauth["accessToken"].as_str()
}

/// Epoch milliseconds from epoch seconds, epoch milliseconds or an ISO 8601 timestamp.
pub fn to_ms(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => {
            let n = n.as_f64()?;
            Some(if n > 1e10 { n } else { n * 1000.0 } as i64)
        }
        Value::String(s) => iso_ms(s),
        _ => None,
    }
}

fn iso_ms(text: &str) -> Option<i64> {
    let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let zone = text.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes().first() {
        None | Some(b'Z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let minutes = zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?;
            if *sign == b'+' { minutes } else { -minutes }
        }
        _ => return None,
    };
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468;
    Some((((days * 24 + hour) * 60 + minute - offset) * 60 + second) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_798_000_000_000;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("panorama-usage-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Scratch(dir)
        }

        fn cache(&self) -> UsageCache {
            UsageCache::new(&self.0, "claude", "system")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn answer(used: u64) -> Value {
        json!({ "five_hour": { "utilization": used, "resets_at": NOW + 60 * MINUTE }, "seven_day": null })
    }

    fn fetches(step: Step) -> bool {
        matches!(step, Step::Fetch)
    }

    fn cached(step: Step) -> Result<Reading, String> {
        match step {
            Step::Use(result) => result,
            Step::Fetch => panic!("expected a cached answer"),
        }
    }

    fn live(used: f64, resets_at: u64) -> [LiveWindow; 1] {
        [LiveWindow { key: "five_hour", used, resets_at: resets_at as i64 }]
    }

    #[test]
    fn a_reload_reuses_the_answer_on_disk() {
        let dir = Scratch::new("reload");
        assert!(fetches(dir.cache().begin(false, NOW)));
        dir.cache().finish(Outcome::Read(answer(40)), NOW).unwrap();
        let reading = cached(dir.cache().begin(false, NOW + 5 * MINUTE)).unwrap();
        assert_eq!(reading.data["five_hour"]["utilization"], 40);
        assert!(!reading.stale);
        assert!(fetches(dir.cache().begin(false, NOW + 15 * MINUTE)));
    }

    #[test]
    fn rate_limit_keeps_the_last_answer_and_blocks_even_a_forced_read() {
        let dir = Scratch::new("hold");
        let cache = dir.cache();
        cache.finish(Outcome::Read(answer(40)), NOW).unwrap();
        let held = cache.finish(Outcome::RateLimited { retry_after: Some("1200".into()) }, NOW + 26 * MINUTE).unwrap();
        assert!(held.stale);
        assert_eq!(held.seen_at, NOW);
        assert!(!fetches(dir.cache().begin(true, NOW + 45 * MINUTE)));
        assert!(fetches(dir.cache().begin(false, NOW + 46 * MINUTE)));
    }

    #[test]
    fn repeated_rate_limits_wait_longer_until_a_read_works() {
        let dir = Scratch::new("strikes");
        let cache = dir.cache();
        let deny = |now| cache.finish(Outcome::RateLimited { retry_after: Some("0".into()) }, now).unwrap_err();
        assert_eq!(deny(NOW), RATE_LIMITED);
        assert!(!fetches(cache.begin(true, NOW + 4 * MINUTE)));
        assert!(fetches(cache.begin(false, NOW + 5 * MINUTE)));
        deny(NOW + 5 * MINUTE);
        assert!(!fetches(cache.begin(true, NOW + 19 * MINUTE)));
        assert!(fetches(cache.begin(false, NOW + 20 * MINUTE)));
        cache.finish(Outcome::Read(answer(1)), NOW + 20 * MINUTE).unwrap();
        cache.finish(Outcome::RateLimited { retry_after: None }, NOW + 40 * MINUTE).unwrap();
        assert!(fetches(cache.begin(false, NOW + 45 * MINUTE)));
    }

    #[test]
    fn a_failed_read_is_not_repeated_at_once() {
        let dir = Scratch::new("failed");
        let cache = dir.cache();
        assert!(fetches(cache.begin(false, NOW)));
        assert_eq!(cache.finish(Outcome::Failed("offline".into()), NOW).unwrap_err(), "offline");
        assert_eq!(cached(cache.begin(false, NOW + 30_000)).unwrap_err(), "offline");
        assert!(fetches(cache.begin(false, NOW + MINUTE)));
    }

    #[test]
    fn signing_out_hides_the_old_answer() {
        let dir = Scratch::new("signed-out");
        let cache = dir.cache();
        cache.finish(Outcome::Read(answer(40)), NOW).unwrap();
        assert_eq!(cache.finish(Outcome::SignedOut, NOW).unwrap_err(), SIGNED_OUT);
    }

    #[test]
    fn live_readings_put_off_the_next_read_for_up_to_an_hour() {
        let dir = Scratch::new("live");
        let cache = dir.cache();
        cache.finish(Outcome::Read(answer(40)), NOW).unwrap();
        cache.observe(&live(55.0, NOW + 60 * MINUTE), NOW + 14 * MINUTE);
        let reading = cached(cache.begin(false, NOW + 20 * MINUTE)).unwrap();
        assert_eq!(reading.data["five_hour"]["utilization"], 55.0);
        cache.observe(&live(56.0, NOW + 60 * MINUTE), NOW + 58 * MINUTE);
        assert!(fetches(cache.begin(false, NOW + 60 * MINUTE)));
    }

    #[test]
    fn old_figures_of_an_idle_session_are_ignored() {
        let dir = Scratch::new("idle");
        let cache = dir.cache();
        cache.finish(Outcome::Read(answer(40)), NOW).unwrap();
        cache.observe(&live(10.0, NOW + 60 * MINUTE), NOW + MINUTE);
        cache.observe(&live(90.0, NOW + 30 * MINUTE), NOW + MINUTE);
        cache.observe(&live(90.0, NOW), NOW + MINUTE);
        let reading = cached(cache.begin(false, NOW + 2 * MINUTE)).unwrap();
        assert_eq!(reading.data["five_hour"]["utilization"], 40);
        assert_eq!(reading.seen_at, NOW);
        cache.observe(&live(3.0, NOW + 300 * MINUTE), NOW + 3 * MINUTE);
        let next = cached(cache.begin(false, NOW + 4 * MINUTE)).unwrap();
        assert_eq!(next.data["five_hour"]["utilization"], 3.0);
    }

    #[test]
    fn a_rounding_difference_still_counts_as_a_live_reading() {
        let dir = Scratch::new("rounding");
        let cache = dir.cache();
        cache.finish(Outcome::Read(answer(30)), NOW).unwrap();
        cache.observe(&live(29.0, NOW + 60 * MINUTE), NOW + 10 * MINUTE);
        let reading = cached(cache.begin(false, NOW + 20 * MINUTE)).unwrap();
        assert_eq!(reading.data["five_hour"]["utilization"], 30);
        assert_eq!(reading.seen_at, NOW + 10 * MINUTE);
    }

    #[test]
    fn a_window_past_its_reset_reads_as_empty() {
        let data = json!({
            "five_hour": { "utilization": 80, "resets_at": NOW },
            "seven_day": { "utilization": 30, "resets_at": NOW + 1 },
            "limits": [{ "percent": 70, "resets_at": NOW }]
        });
        let data = expire(data, NOW);
        assert_eq!(data["five_hour"], json!({ "utilization": 0, "resets_at": null }));
        assert_eq!(data["seven_day"]["utilization"], 30);
        assert_eq!(data["limits"][0]["percent"], 0);
        assert_eq!(expire(json!({ "rate_limit": {} }), NOW), json!({ "rate_limit": {} }));
    }

    #[test]
    fn reads_every_reset_format() {
        assert_eq!(to_ms(&json!("2026-11-22T06:35:13Z")), Some(1_795_329_313_000));
        assert_eq!(to_ms(&json!("2026-11-22T06:35:13.123456+00:00")), Some(1_795_329_313_000));
        assert_eq!(to_ms(&json!("2026-11-22T03:35:13-03:00")), Some(1_795_329_313_000));
        assert_eq!(to_ms(&json!("2028-02-29T00:00:00Z")), Some(1_835_395_200_000));
        assert_eq!(to_ms(&json!(1_795_329_313)), Some(1_795_329_313_000));
        assert_eq!(to_ms(&json!("soon")), None);
    }

    #[test]
    fn an_expired_token_is_not_sent() {
        let creds = json!({ "claudeAiOauth": { "accessToken": "t", "expiresAt": NOW } });
        assert_eq!(claude_token(&creds, NOW - 1), Some("t"));
        assert_eq!(claude_token(&creds, NOW), None);
        assert_eq!(claude_token(&json!({ "claudeAiOauth": { "accessToken": "t" } }), NOW), Some("t"));
    }
}
