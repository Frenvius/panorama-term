use std::time::Duration;

pub(crate) struct RunToExitInput {
    pub cwd: String,
    pub cmd: String,
    pub timeout: Duration,
    pub dispatch_id: String,
    pub purpose: String,
}

pub(crate) struct RunOutcome {
    pub exit_code: Option<i64>,
    pub timed_out: bool,
    pub tail: Vec<String>,
}

pub(crate) trait ExecBackend: Send + Sync {
    fn start(&self, tile: &str, cwd: &str, cmd: &str) -> Result<(), String>;
    fn is_exited(&self, tile: &str) -> Option<i64>;
    fn stop_tile(&self, tile: &str);
    fn tail_lines(&self, tile: &str, n: usize) -> Vec<String>;
    fn host_alive(&self, tile: &str) -> Option<bool>;
    fn release(&self, _tile: &str) {}
    fn reclaim_events(&self) {}
}

impl RunOutcome {
    pub(crate) fn exit_lost(&self) -> bool {
        self.exit_code.is_none()
            && !self.timed_out
            && self.tail.last().map(String::as_str) == Some(LOST_EXIT_NOTE)
    }
}

const HOST_CHECK_EVERY: u32 = 8;

fn headless_git_env() -> Vec<(String, String)> {
    [("GIT_EDITOR", "true"), ("GIT_MERGE_AUTOEDIT", "no"), ("GIT_TERMINAL_PROMPT", "0")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

pub(crate) const LOST_EXIT_NOTE: &str = "[panorama] the process ended but its exit code never reached the brain";

pub(crate) async fn run_to_exit(input: RunToExitInput) -> Result<RunOutcome, String> {
    run_to_exit_with(input, &LiveRunner).await
}

pub(crate) async fn run_to_exit_with(input: RunToExitInput, backend: &dyn ExecBackend) -> Result<RunOutcome, String> {
    let tile = format!("orch-{}-{}", input.purpose, input.dispatch_id);
    backend.start(&tile, &input.cwd, &input.cmd)?;

    let deadline = tokio::time::Instant::now() + input.timeout;
    let mut polls: u32 = 0;
    let mut host_dead_seen = false;
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(code) = backend.is_exited(&tile) {
            let tail = backend.tail_lines(&tile, 50);
            backend.release(&tile);
            return Ok(RunOutcome { exit_code: Some(code), timed_out: false, tail });
        }
        polls += 1;
        if polls % HOST_CHECK_EVERY == 0 {
            let dead = backend.host_alive(&tile) == Some(false);
            if dead && host_dead_seen {
                let mut tail = backend.tail_lines(&tile, 50);
                tail.push(LOST_EXIT_NOTE.to_string());
                backend.release(&tile);
                backend.reclaim_events();
                return Ok(RunOutcome { exit_code: None, timed_out: false, tail });
            }
            host_dead_seen = dead;
        }
        if tokio::time::Instant::now() >= deadline {
            backend.stop_tile(&tile);
            tokio::time::sleep(Duration::from_secs(3)).await;
            if backend.is_exited(&tile).is_none() {
                backend.stop_tile(&tile);
            }
            let tail = backend.tail_lines(&tile, 50);
            backend.release(&tile);
            return Ok(RunOutcome { exit_code: None, timed_out: true, tail });
        }
    }
}

struct LiveRunner;

impl ExecBackend for LiveRunner {
    fn start(&self, tile: &str, cwd: &str, cmd: &str) -> Result<(), String> {
        let tile = tile.to_string();
        let cwd = cwd.to_string();
        let cmd = cmd.to_string();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                // a command started by the previous brain outlives it, and its result belongs to nobody
                if let Some(leftover) = crate::run_lookup_tile("build", &tile) {
                    crate::kill_run_and_wait(&leftover).await;
                }
                let res = crate::run_start_spec_json(crate::RunSpec {
                    kind: "build",
                    tile: &tile,
                    cwd: &cwd,
                    cmd: &cmd,
                    extra_env: headless_git_env(),
                }).await;
                let v: serde_json::Value = serde_json::from_str(&res).unwrap_or_default();
                if let Some(e) = v.get("error").and_then(|v| v.as_str()) {
                    return Err(e.to_string());
                }
                Ok(())
            })
        })
    }

    fn is_exited(&self, tile: &str) -> Option<i64> {
        let status = crate::run_status_json(crate::run_lookup_tile("build", tile));
        let v: serde_json::Value = serde_json::from_str(&status).ok()?;
        if v["state"].as_str() == Some("exited") {
            Some(v["exitCode"].as_i64().unwrap_or(1))
        } else {
            None
        }
    }

    fn stop_tile(&self, tile: &str) {
        if let Some(s) = crate::run_lookup_tile("build", tile) {
            crate::run_stop(&s);
        }
    }

    fn tail_lines(&self, tile: &str, n: usize) -> Vec<String> {
        crate::run_tail_lines("build", tile, n)
    }

    fn host_alive(&self, tile: &str) -> Option<bool> {
        let s = crate::run_lookup_tile("build", tile)?;
        tokio::task::block_in_place(|| crate::host_session_alive(&s.tile_id))
    }

    fn release(&self, tile: &str) {
        crate::run_release_tile("build", tile);
    }

    fn reclaim_events(&self) {
        tokio::task::block_in_place(crate::reclaim_host_events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeRunner {
        exit_code: Option<i64>,
        exit_after_polls: usize,
        poll_count: AtomicUsize,
        host_alive: Option<bool>,
        released: std::sync::atomic::AtomicBool,
        reclaims: AtomicUsize,
    }

    impl FakeRunner {
        fn exits_after(code: i64, polls: usize) -> Self {
            Self { exit_code: Some(code), exit_after_polls: polls, poll_count: AtomicUsize::new(0), host_alive: Some(true), released: std::sync::atomic::AtomicBool::new(false), reclaims: AtomicUsize::new(0) }
        }

        fn never_exits() -> Self {
            Self { exit_code: None, exit_after_polls: usize::MAX, poll_count: AtomicUsize::new(0), host_alive: Some(true), released: std::sync::atomic::AtomicBool::new(false), reclaims: AtomicUsize::new(0) }
        }

        fn exit_event_lost() -> Self {
            Self { host_alive: Some(false), ..Self::never_exits() }
        }
    }

    impl ExecBackend for FakeRunner {
        fn start(&self, _tile: &str, _cwd: &str, _cmd: &str) -> Result<(), String> {
            Ok(())
        }
        fn is_exited(&self, _tile: &str) -> Option<i64> {
            let n = self.poll_count.fetch_add(1, Ordering::Relaxed);
            if n >= self.exit_after_polls { self.exit_code } else { None }
        }
        fn stop_tile(&self, _tile: &str) {}
        fn tail_lines(&self, _tile: &str, _n: usize) -> Vec<String> { vec![] }
        fn host_alive(&self, _tile: &str) -> Option<bool> { self.host_alive }
        fn release(&self, _tile: &str) { self.released.store(true, Ordering::Relaxed); }
        fn reclaim_events(&self) { self.reclaims.fetch_add(1, Ordering::Relaxed); }
    }

    fn input(purpose: &str, timeout: Duration) -> RunToExitInput {
        RunToExitInput {
            cwd: "/tmp".into(),
            cmd: "true".into(),
            timeout,
            dispatch_id: "d1".into(),
            purpose: purpose.into(),
        }
    }

    #[tokio::test]
    async fn run_to_exit_reports_code_0() {
        tokio::time::pause();
        let runner = FakeRunner::exits_after(0, 1);
        let out = run_to_exit_with(input("setup", Duration::from_secs(10)), &runner).await.unwrap();
        assert_eq!(out.exit_code, Some(0));
        assert!(!out.timed_out);
    }

    #[tokio::test]
    async fn run_to_exit_reports_code_3() {
        tokio::time::pause();
        let runner = FakeRunner::exits_after(3, 1);
        let out = run_to_exit_with(input("setup", Duration::from_secs(10)), &runner).await.unwrap();
        assert_eq!(out.exit_code, Some(3));
        assert!(!out.timed_out);
    }

    #[tokio::test]
    async fn run_to_exit_timeout_sets_timed_out() {
        tokio::time::pause();
        let runner = FakeRunner::never_exits();
        let out = run_to_exit_with(input("setup", Duration::from_millis(300)), &runner).await.unwrap();
        assert!(out.timed_out);
        assert_eq!(out.exit_code, None);
    }

    #[tokio::test]
    async fn lost_exit_event_fails_fast_instead_of_timing_out() {
        tokio::time::pause();
        let runner = FakeRunner::exit_event_lost();
        let started = tokio::time::Instant::now();
        let out = run_to_exit_with(input("verify", Duration::from_secs(900)), &runner).await.unwrap();
        assert!(!out.timed_out);
        assert_eq!(out.exit_code, None);
        assert_eq!(out.tail.last().map(String::as_str), Some(LOST_EXIT_NOTE));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn lost_exit_reclaims_host_events_and_reports_exit_lost() {
        tokio::time::pause();
        let runner = FakeRunner::exit_event_lost();
        let out = run_to_exit_with(input("verify", Duration::from_secs(900)), &runner).await.unwrap();
        assert_eq!(runner.reclaims.load(Ordering::Relaxed), 1);
        assert!(out.exit_lost());
    }

    #[tokio::test]
    async fn clean_exit_and_timeout_do_not_reclaim_or_report_exit_lost() {
        tokio::time::pause();
        let exited = FakeRunner::exits_after(1, 1);
        let out = run_to_exit_with(input("verify", Duration::from_secs(10)), &exited).await.unwrap();
        assert!(!out.exit_lost());
        assert_eq!(exited.reclaims.load(Ordering::Relaxed), 0);
        let hung = FakeRunner::never_exits();
        let out = run_to_exit_with(input("verify", Duration::from_millis(300)), &hung).await.unwrap();
        assert!(!out.exit_lost());
        assert_eq!(hung.reclaims.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn host_alive_unknown_keeps_waiting_for_timeout() {
        tokio::time::pause();
        let runner = FakeRunner { host_alive: None, ..FakeRunner::never_exits() };
        let out = run_to_exit_with(input("verify", Duration::from_secs(5)), &runner).await.unwrap();
        assert!(out.timed_out);
    }

    #[tokio::test]
    async fn release_called_on_success() {
        tokio::time::pause();
        let runner = FakeRunner::exits_after(0, 1);
        run_to_exit_with(input("setup", Duration::from_secs(10)), &runner).await.unwrap();
        assert!(runner.released.load(Ordering::Relaxed), "release must be called after exit");
    }

    #[tokio::test]
    async fn release_called_on_timeout() {
        tokio::time::pause();
        let runner = FakeRunner::never_exits();
        run_to_exit_with(input("setup", Duration::from_millis(300)), &runner).await.unwrap();
        assert!(runner.released.load(Ordering::Relaxed), "release must be called on timeout");
    }

    #[tokio::test]
    async fn release_called_on_lost_exit() {
        tokio::time::pause();
        let runner = FakeRunner::exit_event_lost();
        run_to_exit_with(input("verify", Duration::from_secs(900)), &runner).await.unwrap();
        assert!(runner.released.load(Ordering::Relaxed), "release must be called on lost exit");
    }
}
