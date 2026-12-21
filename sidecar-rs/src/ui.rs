use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use chat_session::{AgentSelection, PermissionMode, Provider};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::{seed_agent_binding, sessions, write_input};
use crate::chat_sessions::{OpenRequest, forget_tile_session, manager, note_tile_session};

const AGENT_COMMANDS: &[(&str, &str, &str)] =
    &[("claude", "claude", "claude --resume"), ("codex", "codex", "codex resume")];
const SPAWN_TIMEOUT: Duration = Duration::from_secs(20);
const SHELL_SETTLE: Duration = Duration::from_millis(800);
const EVENT_CAPACITY: usize = 256;
const ID_ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

fn channel() -> &'static broadcast::Sender<String> {
    static UI: OnceLock<broadcast::Sender<String>> = OnceLock::new();
    UI.get_or_init(|| broadcast::channel(EVENT_CAPACITY).0)
}

#[cfg(test)]
pub(crate) fn subscribe_events() -> broadcast::Receiver<String> {
    channel().subscribe()
}

pub(crate) struct TileGroup<'a> {
    pub id: &'a str,
    pub title: &'a str,
}

pub(crate) fn broadcast_grouped_tile_open(tile_id: &str, cwd: &str, group: Option<TileGroup>) {
    let mut event = json!({ "t": "tile.open", "tileId": tile_id, "cwd": cwd, "orchWorker": true });
    if let Some(g) = group {
        if let Some(obj) = event.as_object_mut() {
            obj.insert("group".into(), json!({ "id": g.id, "title": g.title }));
        }
    }
    send_event(event);
}

pub(crate) fn broadcast_orch_changed(run_id: &str) {
    send_event(json!({ "t": "orch.changed", "runId": run_id }));
}

pub(crate) fn has_subscribers() -> bool {
    channel().receiver_count() > 0
}

pub(crate) fn broadcast_agents_mail(parties: &[String]) {
    send_event(json!({ "t": "agents.mail", "parties": parties }));
}

pub(crate) fn broadcast_agents_waits(party: &str) {
    static PENDING: OnceLock<std::sync::Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
    let pending = PENDING.get_or_init(Default::default);
    let first = {
        let mut set = pending.lock().unwrap_or_else(|e| e.into_inner());
        let first = set.is_empty();
        set.insert(party.to_string());
        first
    };
    if !first {
        return;
    }
    crate::agents::spawn_background(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let parties: Vec<String> = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner())).into_iter().collect();
        send_event(json!({ "t": "agents.waits", "parties": parties }));
    });
}

pub(crate) fn broadcast_agents_routines() {
    static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if PENDING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let sent_later = crate::agents::spawn_background_checked(async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        PENDING.store(false, std::sync::atomic::Ordering::Release);
        send_event(json!({ "t": "agents.routines" }));
    });
    if !sent_later {
        PENDING.store(false, std::sync::atomic::Ordering::Release);
        send_event(json!({ "t": "agents.routines" }));
    }
}

pub(crate) fn broadcast_agents_rollover(agent_id: &str) {
    send_event(json!({ "t": "agents.rollover", "agentId": agent_id }));
}

pub(crate) fn broadcast_agents_memory(agent_id: &str) {
    send_event(json!({ "t": "agents.memory", "agentId": agent_id }));
}

pub(crate) fn broadcast_agents_changed(agent_id: &str) {
    send_event(json!({ "t": "agents.changed", "agentId": agent_id }));
}

pub(crate) fn broadcast_accounts_changed() {
    send_event(json!({ "t": "accounts.changed" }));
}

pub(crate) fn accounts_switch_broadcast(event: Value) -> bool {
    if channel().receiver_count() == 0 {
        return false;
    }
    send_event(event);
    true
}

pub(crate) fn broadcast_orch_notify(event: Value) {
    send_event(event);
}

pub(crate) fn broadcast_tile_wake(tile_id: &str) {
    send_event(json!({ "t": "tile.wake", "tileId": tile_id }));
}

pub(crate) fn broadcast_app_update() -> bool {
    if channel().receiver_count() == 0 {
        return false;
    }
    send_event(json!({ "t": "app.update" }));
    true
}

fn send_event(event: serde_json::Value) {
    if channel().receiver_count() > 0 {
        let _ = channel().send(event.to_string());
    }
}

pub(crate) fn capability_message(origin: Option<&str>) -> Option<String> {
    let trusted = origin.is_some_and(|o| crate::local_origins::LOCAL_ORIGINS.contains(&o));
    trusted.then(|| json!({ "t": "ui.capability", "token": crate::agents::ui_user_cap() }).to_string())
}

fn outgoing(received: Result<String, broadcast::error::RecvError>) -> Option<String> {
    match received {
        Ok(text) => Some(text),
        Err(broadcast::error::RecvError::Lagged(_)) => Some(json!({ "t": "ui.resync" }).to_string()),
        Err(broadcast::error::RecvError::Closed) => None,
    }
}

pub async fn serve(ws: WebSocketStream<TcpStream>, origin: Option<String>) {
    let mut events = channel().subscribe();
    let (mut tx, mut rx) = ws.split();
    if let Some(cap) = capability_message(origin.as_deref()) {
        if tx.send(Message::Text(cap)).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            evt = events.recv() => {
                let Some(text) = outgoing(evt) else { break };
                if tx.send(Message::Text(text)).await.is_err() {
                    break;
                }
            },
            msg = rx.next() => match msg {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            }
        }
    }
    let _ = tx.close().await;
}

pub(crate) fn new_tile_id() -> String {
    let mut bytes = [0u8; 8];
    getrandom::getrandom(&mut bytes).expect("os rng");
    bytes.iter().map(|b| ID_ALPHABET[*b as usize % ID_ALPHABET.len()] as char).collect()
}

fn launch_agent(tile_id: String, command: String) {
    tokio::spawn(async move {
        let deadline = Instant::now() + SPAWN_TIMEOUT;
        while Instant::now() < deadline {
            let session = sessions().lock().unwrap().get(&tile_id).cloned();
            if let Some(session) = session {
                tokio::time::sleep(SHELL_SETTLE).await;
                write_input(&session, &format!("{command}\r"));
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
}

fn agent_command(name: &str, resume: Option<&str>) -> Result<String, String> {
    let (_, start, resume_prefix) = AGENT_COMMANDS
        .iter()
        .find(|(n, _, _)| *n == name)
        .ok_or_else(|| format!("unknown agent {name}"))?;
    match resume {
        None => Ok(start.to_string()),
        Some(id) if crate::orch::worker::valid_session_id(id) => Ok(format!("{resume_prefix} {id}")),
        Some(_) => Err("invalid session id".into()),
    }
}

fn with_space(mut event: Value, space_id: Option<&str>) -> Value {
    if let Some(id) = space_id.filter(|id| !id.is_empty()) {
        event["spaceId"] = json!(id);
    }
    event
}

pub fn open_tile(cwd: &str, agent: Option<&str>, resume: Option<&str>, space_id: Option<&str>) -> Result<Value, String> {
    if !Path::new(cwd).is_dir() {
        return Err("folder not found".into());
    }
    let command = match agent {
        None if resume.is_some() => return Err("resume needs an agent".into()),
        None => None,
        Some(name) => Some(agent_command(name, resume)?),
    };
    if channel().receiver_count() == 0 {
        return Err("Panorama window is not open".into());
    }
    let tile_id = new_tile_id();
    if let Some(name) = agent {
        seed_agent_binding(&tile_id, name, cwd);
    }
    let event = with_space(json!({ "t": "tile.open", "tileId": tile_id, "cwd": cwd }), space_id);
    channel().send(event.to_string()).map_err(|_| "Panorama window is not open".to_string())?;
    if let Some(command) = command {
        launch_agent(tile_id.clone(), command);
    }
    Ok(json!({ "tileId": tile_id }))
}

#[derive(Default)]
pub struct ChatTileRequest<'a> {
    pub cwd: &'a str,
    pub agent: Option<&'a str>,
    pub model: Option<&'a str>,
    pub resume: Option<&'a str>,
    pub space_id: Option<&'a str>,
}

pub fn open_chat_tile(request: ChatTileRequest) -> Result<Value, String> {
    let ChatTileRequest { cwd, agent, model, resume, space_id } = request;
    if !Path::new(cwd).is_dir() {
        return Err("folder not found".into());
    }
    let provider = match agent.unwrap_or("claude") {
        "claude" => Provider::Claude,
        "codex" => Provider::Codex,
        "custom" => Provider::Custom,
        _ => return Err("unknown agent".into()),
    };
    if provider == Provider::Custom && model.is_none_or(|id| crate::orch::profiles::custom_endpoint(id).is_none()) {
        return Err("unknown custom provider".into());
    }
    let resume_id = match resume {
        None => None,
        Some(id) if crate::orch::worker::valid_session_id(id) => Some(id.to_string()),
        Some(_) => return Err("invalid session id".into()),
    };
    if channel().receiver_count() == 0 {
        return Err("Panorama window is not open".into());
    }
    let mgr = manager().ok_or("chat sessions unavailable")?;
    let tile_id = new_tile_id();
    let outcome = mgr.open(OpenRequest {
        session_id: None,
        cwd: PathBuf::from(cwd),
        tile_id: Some(tile_id.clone()),
        selection: Some(AgentSelection {
            provider,
            account: None,
            model: model.filter(|_| provider == Provider::Custom).map(str::to_string),
            effort: None,
            permission_mode: PermissionMode::Auto,
            fast: false,
        }),
        resume: resume_id.map(|id| (provider, id)),
        after_seq: None,
    })?;
    let session_id = outcome.session.id;
    note_tile_session(&tile_id, session_id);
    let provider_name = match provider {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::Antigravity => "antigravity",
        Provider::Custom => "custom",
    };
    let event = with_space(json!({
        "t": "tile.open", "tileId": tile_id, "cwd": cwd,
        "type": "chat", "chatSessionId": session_id.to_string(), "chatProvider": provider_name,
    }), space_id);
    channel().send(event.to_string()).map_err(|_| "Panorama window is not open".to_string())?;
    Ok(json!({ "tileId": tile_id, "sessionId": session_id.to_string() }))
}

pub fn rename_tile(tile_id: &str, title: &str) -> Result<Value, String> {
    let title: String = title.trim().chars().take(120).collect();
    let event = json!({ "t": "tile.rename", "tileId": tile_id, "title": title });
    channel().send(event.to_string()).map_err(|_| "Panorama window is not open".to_string())?;
    Ok(json!({}))
}

pub fn set_tile_chat_session(tile_id: &str, session_id: &str) -> bool {
    let event = json!({ "t": "tile.chat", "tileId": tile_id, "chatSessionId": session_id });
    channel().send(event.to_string()).is_ok()
}

pub fn close_tile(tile_id: &str) -> Result<Value, String> {
    forget_tile_session(tile_id);
    let event = json!({ "t": "tile.close", "tileId": tile_id });
    channel().send(event.to_string()).map_err(|_| "Panorama window is not open".to_string())?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lagged_socket_is_told_to_resync() {
        let (tx, mut rx) = broadcast::channel(1);
        tx.send("a".to_string()).unwrap();
        tx.send("b".to_string()).unwrap();
        assert_eq!(outgoing(rx.recv().await), Some(json!({ "t": "ui.resync" }).to_string()));
        assert_eq!(outgoing(rx.recv().await), Some("b".into()));
        drop(tx);
        assert_eq!(outgoing(rx.recv().await), None);
    }

    #[test]
    fn tile_change_events() {
        let mut events = subscribe_events();
        let tile_id = new_tile_id();
        let title = format!("  {}  ", "é".repeat(121));
        assert_eq!(rename_tile(&tile_id, &title), Ok(json!({})));
        assert_eq!(close_tile(&tile_id), Ok(json!({})));
        let mut received = Vec::new();
        while let Ok(event) = events.try_recv() {
            let event: Value = serde_json::from_str(&event).unwrap();
            if event["tileId"] == tile_id {
                received.push(event);
            }
        }
        assert_eq!(received, vec![
            json!({ "t": "tile.rename", "tileId": tile_id, "title": "é".repeat(120) }),
            json!({ "t": "tile.close", "tileId": tile_id }),
        ]);
    }

    #[test]
    fn chat_open_validates_params() {
        assert!(super::open_chat_tile(super::ChatTileRequest { cwd: "not/a/real/dir", agent: Some("claude"), ..Default::default() }).is_err());
        assert!(super::open_chat_tile(super::ChatTileRequest { cwd: ".", agent: Some("bash"), ..Default::default() }).is_err());
        assert!(super::open_chat_tile(super::ChatTileRequest { cwd: ".", agent: Some("custom"), ..Default::default() }).is_err());
        assert!(super::open_chat_tile(super::ChatTileRequest { cwd: ".", agent: Some("claude"), resume: Some("bad id"), ..Default::default() }).is_err());
        assert!(super::open_chat_tile(super::ChatTileRequest { cwd: ".", agent: Some("codex"), resume: Some("a;rm -rf"), ..Default::default() }).is_err());
    }

    #[test]
    fn agent_command_builds_resume_and_rejects_bad_ids() {
        assert_eq!(super::agent_command("claude", None).unwrap(), "claude");
        assert_eq!(super::agent_command("claude", Some("ab-12_c")).unwrap(), "claude --resume ab-12_c");
        assert_eq!(super::agent_command("codex", Some("x1")).unwrap(), "codex resume x1");
        assert!(super::agent_command("claude", Some("a; rm -rf")).is_err());
        assert!(super::agent_command("claude", Some("-flag")).is_err());
        assert!(super::agent_command("bash", None).is_err());
    }
}
