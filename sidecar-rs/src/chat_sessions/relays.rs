use std::path::{Path, PathBuf};
use std::thread;

use chat_session::relay::{Reattached, RelayTarget};
use chat_session::{Driver, DriverError, DriverSession, Provider, Session, SessionId, StartRequest};
use driver_acp::AcpDriver;
use driver_claude::ClaudeDriver;
use driver_codex::CodexDriver;

pub fn dir() -> Option<PathBuf> {
    crate::panorama_dir().map(|dir| dir.join("chat-relays"))
}

// Without a panorama dir or a session id there is nothing to find the process by later, so it runs as a plain child.
fn target_for(request: &StartRequest) -> Option<RelayTarget> {
    let session_id = request.env.iter().find(|(key, _)| key == "PANORAMA_SESSION_ID")?.1.to_string_lossy();
    Some(RelayTarget {
        relay_exe: crate::panorama_cli_path().into(),
        record: dir()?.join(format!("{session_id}.{}.json", SessionId::new())),
        token: SessionId::new().to_string(),
    })
}

pub fn start_claude(request: StartRequest) -> Result<DriverSession, DriverError> {
    match target_for(&request) {
        Some(target) => ClaudeDriver.start_relayed(request, target),
        None => ClaudeDriver.start(request),
    }
}

pub fn start_codex(driver: CodexDriver, request: StartRequest) -> Result<DriverSession, DriverError> {
    match target_for(&request) {
        Some(target) => driver.start_relayed(request, target),
        None => driver.start(request),
    }
}

pub fn start_antigravity(request: StartRequest) -> Result<DriverSession, DriverError> {
    let driver = AcpDriver::antigravity();
    match target_for(&request) {
        Some(target) => driver.start_relayed(request, target),
        None => driver.start(request),
    }
}

fn reattach(provider: Provider, record: &Path) -> Result<Reattached, DriverError> {
    match provider {
        Provider::Claude => ClaudeDriver.reattach(record, false),
        Provider::Custom => ClaudeDriver.reattach(record, true),
        Provider::Codex => CodexDriver::reattach(record),
        Provider::Antigravity => AcpDriver::reattach(record),
    }
}

fn session_of(record: &Path) -> Option<SessionId> {
    let name = record.file_name()?.to_str()?.strip_suffix(".json")?;
    serde_json::from_value(name.split_once('.')?.0.into()).ok()
}

// Attaches in parallel: after a reboot every record is stale and each one costs a connect timeout.
pub fn reattach_all(
    dir: &Path,
    session: impl Fn(SessionId) -> Option<Session>,
) -> Vec<(SessionId, Reattached)> {
    let records = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    let attempts: Vec<_> = records
        .filter_map(|record| Some((session(session_of(&record)?)?, record)))
        .map(|(session, record)| {
            thread::spawn(move || {
                let attached = reattach(session.provider, &record);
                if let Err(error) = &attached {
                    eprintln!("[chat] could not reattach session {}: {error}", session.id);
                    let _ = std::fs::remove_file(&record);
                }
                attached.ok().map(|attached| (session.id, attached))
            })
        })
        .collect();
    attempts.into_iter().filter_map(|attempt| attempt.join().ok().flatten()).collect()
}
