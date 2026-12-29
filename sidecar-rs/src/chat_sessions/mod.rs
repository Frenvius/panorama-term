mod checkpoint;
pub mod drafts;
mod idle_compact;
mod manager;
mod permission_judge;
mod queue_file;
mod relays;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use std::collections::HashMap;

use chat_session::{AgentSelection, Effort, McpAction, PermissionDecision, PermissionMode, Provider, SessionId};
use futures_util::{Sink, SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::WebSocketStream;

pub use manager::{
    ChatSessions, DriverStarter, Frame, OpenOutcome, OpenRequest, PermissionResolution, QueuedPrompt,
    RevertTarget, WireEvent,
};

const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

const CLAUDE_PERMISSION_MODES: &[&str] = &["ask", "accept_edits", "auto", "bypass", "plan"];
const CODEX_PERMISSION_MODES: &[&str] = &["ask", "accept_edits", "auto", "bypass"];
const ACP_PERMISSION_MODES: &[&str] = &["ask", "accept_edits", "auto", "bypass", "plan"];

fn steer_kind(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude | Provider::Codex | Provider::Custom => "native",
        Provider::Antigravity => "interrupt",
    }
}

fn conversation_rollback_capability(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "native",
        Provider::Claude | Provider::Antigravity | Provider::Custom => "handoff",
    }
}

fn compact_capability(provider: Provider) -> bool {
    match provider {
        Provider::Claude | Provider::Codex | Provider::Custom => true,
        Provider::Antigravity => false,
    }
}

pub fn idle_compact_enabled(session_id: &SessionId) -> bool {
    prefs_path()
        .map(|path| load_prefs(&path).idle_compact.get(&session_id.to_string()).copied().unwrap_or(false))
        .unwrap_or(false)
}

pub fn remote_control_enabled() -> bool {
    prefs_path().is_some_and(|path| load_prefs(&path).remote_control())
}

static TILE_SESSIONS: OnceLock<Mutex<HashMap<String, SessionId>>> = OnceLock::new();

fn tile_session_map() -> std::sync::MutexGuard<'static, HashMap<String, SessionId>> {
    TILE_SESSIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn note_tile_session(tile_id: &str, session_id: SessionId) {
    tile_session_map().insert(tile_id.to_string(), session_id);
}

pub fn forget_tile_session(tile_id: &str) {
    tile_session_map().remove(tile_id);
}

pub fn tile_session(tile_id: &str) -> Option<SessionId> {
    tile_session_map().get(tile_id).copied()
}

pub fn tile_sessions() -> Vec<(String, SessionId)> {
    tile_session_map().iter().map(|(id, session)| (id.clone(), *session)).collect()
}

pub fn manager() -> Option<Arc<ChatSessions>> {
    static MANAGER: OnceLock<Option<Arc<ChatSessions>>> = OnceLock::new();
    MANAGER
        .get_or_init(|| match crate::panorama_dir() {
            Some(dir) => ChatSessions::open_at(dir).ok(),
            None => None,
        })
        .clone()
}

pub fn reattach_running() {
    if let (Some(manager), Some(dir)) = (manager(), relays::dir()) {
        manager.reattach_running(relays::reattach_all(&dir, |id| manager.session(id)));
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ClientFrame {
    Open {
        #[serde(default, rename = "sessionId")]
        session_id: Option<String>,
        cwd: String,
        #[serde(default, rename = "tileId")]
        tile_id: Option<String>,
        #[serde(default)]
        selection: Option<SelectionWire>,
        #[serde(default)]
        resume: Option<ResumeWire>,
        #[serde(default, rename = "afterSeq")]
        after_seq: Option<u64>,
    },
    Send {
        text: String,
        #[serde(default)]
        images: Vec<String>,
        selection: SelectionWire,
    },
    Interrupt,
    #[serde(rename = "take_back")]
    TakeBack,
    Permission {
        #[serde(rename = "requestId")]
        request_id: String,
        decision: String,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
    Answer {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(default)]
        answers: HashMap<String, Vec<String>>,
    },
    #[serde(rename = "queue_remove")]
    QueueRemove { id: String },
    #[serde(rename = "queue_edit")]
    QueueEdit { id: String, text: String },
    #[serde(rename = "queue_steer")]
    QueueSteer { id: String },
    Steer {
        text: String,
        #[serde(default)]
        images: Vec<String>,
    },
    Stop,
    Revert {
        turn: usize,
        restore: String,
    },
    Compact,
    Mcp {
        action: McpAction,
    },
    Fork {
        turn: usize,
    },
}

#[derive(Debug, Deserialize)]
struct ResumeWire {
    provider: Provider,
    #[serde(default, rename = "providerSessionId")]
    provider_session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SelectionWire {
    provider: Provider,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<Effort>,
    #[serde(default, rename = "permissionMode")]
    permission_mode: Option<String>,
    #[serde(default)]
    fast: Option<bool>,
}

impl SelectionWire {
    fn permission_mode(&self) -> Result<PermissionMode, String> {
        self.permission_mode
            .as_deref()
            .and_then(parse_permission_mode)
            .ok_or_else(|| {
                format!(
                    "invalid permissionMode: {:?}",
                    self.permission_mode.as_deref().unwrap_or("")
                )
            })
    }

    fn into_agent_selection(self) -> Result<AgentSelection, String> {
        let permission_mode = self.permission_mode()?;
        Ok(AgentSelection {
            provider: self.provider,
            account: self.account,
            model: self.model,
            effort: self.effort,
            permission_mode,
            fast: self.fast.unwrap_or(false),
        })
    }
}

pub(crate) fn default_account(provider: Provider, cwd: &Path) -> Option<String> {
    crate::accounts::account_for_cwd(manager::provider_agent(provider), &cwd.to_string_lossy())
}

fn turn_account(mgr: &ChatSessions, session_id: SessionId, provider: Provider) -> Option<String> {
    let session = mgr.session(session_id)?;
    match session.provider == provider {
        true => session.account,
        false => default_account(provider, &session.cwd),
    }
}

fn parse_permission_mode(value: &str) -> Option<PermissionMode> {
    match value {
        "ask" => Some(PermissionMode::Ask),
        "acceptEdits" | "accept_edits" => Some(PermissionMode::AcceptEdits),
        "auto" => Some(PermissionMode::Auto),
        "bypass" | "bypassPermissions" | "bypass_permissions" => Some(PermissionMode::Bypass),
        "plan" => Some(PermissionMode::Plan),
        _ => None,
    }
}

pub(crate) fn parse_revert_target(value: &str) -> Option<RevertTarget> {
    match value {
        "files" => Some(RevertTarget::Files),
        "conversation" => Some(RevertTarget::Conversation),
        "both" => Some(RevertTarget::Both),
        _ => None,
    }
}

fn parse_decision(value: &str) -> Option<PermissionDecision> {
    match value {
        "allow" => Some(PermissionDecision::Allow),
        "allowForSession" | "allow_for_session" => Some(PermissionDecision::AllowForSession),
        "deny" => Some(PermissionDecision::Deny),
        _ => None,
    }
}

async fn send_error<S>(tx: &mut S, message: String)
where
    S: Sink<Message, Error = WsError> + Unpin,
{
    let frame = json!({ "type": "error", "message": message });
    let _ = tx.send(Message::Text(frame.to_string())).await;
}

pub async fn serve(ws: WebSocketStream<tokio::net::TcpStream>) {
    let (mut tx, mut rx) = ws.split();
    let mut attached: Option<SessionId> = None;
    let mut events_rx: Option<tokio::sync::broadcast::Receiver<Frame>> = None;
    loop {
        let mut receiver = events_rx.take();
        let mut reattached: Option<tokio::sync::broadcast::Receiver<Frame>> = None;
        tokio::select! {
            msg = rx.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => continue,
                    Some(Err(_)) => break,
                };
                let frame: ClientFrame = match serde_json::from_str(&text) {
                    Ok(frame) => frame,
                    Err(error) => {
                        send_error(&mut tx, error.to_string()).await;
                        continue;
                    }
                };
                match frame {
                    ClientFrame::Open { session_id, cwd, tile_id, selection, resume, after_seq } => {
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        let parsed_id = match session_id {
                            Some(raw) => match raw.parse::<SessionId>() {
                                Ok(id) => Some(id),
                                Err(_) => {
                                    send_error(&mut tx, format!("invalid sessionId: {raw}")).await;
                                    continue;
                                }
                            },
                            None => None,
                        };
                        let mut parsed_selection = match selection {
                            Some(wire) => match wire.into_agent_selection() {
                                Ok(selection) => Some(selection),
                                Err(error) => {
                                    send_error(&mut tx, error).await;
                                    continue;
                                }
                            },
                            None => None,
                        };
                        let cwd_path = match cwd.is_empty() {
                            true => std::env::var_os("USERPROFILE")
                                .or_else(|| std::env::var_os("HOME"))
                                .map(PathBuf::from)
                                .unwrap_or_else(|| PathBuf::from(".")),
                            false => PathBuf::from(cwd),
                        };
                        if let Some(selection) = parsed_selection.as_mut().filter(|s| s.account.is_none()) {
                            selection.account = default_account(selection.provider, &cwd_path);
                        }
                        let request = OpenRequest {
                            session_id: parsed_id,
                            cwd: cwd_path,
                            tile_id: tile_id.filter(|s| !s.is_empty()),
                            selection: parsed_selection,
                            resume: resume.map(|resume| (resume.provider, resume.provider_session_id)),
                            after_seq,
                        };
                        match tokio::task::spawn_blocking(move || mgr.open(request)).await {
                            Ok(Ok(outcome)) => {
                                if let (Some(previous), Some(mgr)) = (attached.filter(|id| *id != outcome.session.id), manager()) {
                                    mgr.release_when_unwatched(previous);
                                }
                                attached = Some(outcome.session.id);
                                reattached = Some(outcome.rx);
                                let snapshot = json!({
                                    "type": "snapshot",
                                    "session": outcome.session,
                                    "events": outcome.events,
                                    "queued": outcome.queued,
                                    "queue": outcome.queue,
                                    "full": outcome.full,
                                });
                                if tx.send(Message::Text(snapshot.to_string())).await.is_err() {
                                    break;
                                }
                            }
                            Ok(Err(message)) => send_error(&mut tx, message).await,
                            Err(error) => send_error(&mut tx, format!("open failed: {error}")).await,
                        }
                    }
                    ClientFrame::Send { text, images, selection } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        let mut wire = match selection.into_agent_selection() {
                            Ok(selection) => selection,
                            Err(error) => {
                                send_error(&mut tx, error).await;
                                continue;
                            }
                        };
                        if wire.account.is_none() {
                            wire.account = turn_account(&mgr, session_id, wire.provider);
                        }
                        let request = wire.into_turn(
                            text,
                            images.into_iter().map(PathBuf::from).collect(),
                        );
                        if let Err(message) = mgr.send(session_id, request) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Interrupt => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.interrupt(session_id) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::TakeBack => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.take_back(session_id) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Permission { request_id, decision, mode, message } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        let Some(parsed) = parse_decision(&decision) else {
                            send_error(&mut tx, format!("invalid decision: {decision}")).await;
                            continue;
                        };
                        let parsed_mode = match mode.as_deref() {
                            Some(raw) => match parse_permission_mode(raw) {
                                Some(mode) => Some(mode),
                                None => {
                                    send_error(&mut tx, format!("invalid mode: {raw}")).await;
                                    continue;
                                }
                            },
                            None => None,
                        };
                        let resolution = PermissionResolution {
                            request_id,
                            decision: parsed,
                            mode: parsed_mode,
                            message,
                        };
                        if let Err(message) = mgr.resolve_permission(session_id, resolution) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Answer { request_id, answers } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        let pairs: Vec<(String, Vec<String>)> = answers
                            .into_iter()
                            .collect();
                        if let Err(message) = mgr.answer_question(session_id, request_id, pairs) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::QueueRemove { id } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.remove_queued(session_id, id) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::QueueEdit { id, text } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.edit_queued(session_id, id, text) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::QueueSteer { id } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.steer_queued(session_id, id) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Steer { text, images } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.steer(session_id, text, images) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Stop => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.stop(session_id) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Revert { turn, restore } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        let Some(target) = parse_revert_target(&restore) else {
                            send_error(&mut tx, format!("invalid restore: {restore}")).await;
                            continue;
                        };
                        let result =
                            tokio::task::spawn_blocking(move || mgr.revert(session_id, turn, target))
                                .await;
                        match result {
                            Ok(Ok(())) => {}
                            Ok(Err(message)) => send_error(&mut tx, message).await,
                            Err(error) => {
                                send_error(&mut tx, format!("revert failed: {error}")).await
                            }
                        }
                    }
                    ClientFrame::Compact => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.compact(session_id) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Mcp { action } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        if let Err(message) = mgr.mcp(session_id, action) {
                            send_error(&mut tx, message).await;
                        }
                    }
                    ClientFrame::Fork { turn } => {
                        let Some(session_id) = attached else {
                            send_error(&mut tx, "no session attached".to_string()).await;
                            continue;
                        };
                        let Some(mgr) = manager() else {
                            send_error(&mut tx, "chat sessions unavailable".to_string()).await;
                            continue;
                        };
                        let result =
                            tokio::task::spawn_blocking(move || mgr.fork(session_id, turn)).await;
                        match result {
                            Ok(Ok(_)) => {}
                            Ok(Err(message)) => send_error(&mut tx, message).await,
                            Err(error) => {
                                send_error(&mut tx, format!("fork failed: {error}")).await
                            }
                        }
                    }
                }
            }
            event = async {
                match receiver.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match event {
                    Ok(frame) => {
                        let Ok(text) = serde_json::to_string(&frame) else {
                            continue;
                        };
                        if tx.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        receiver = None;
                    }
                }
            }
        }
        if reattached.is_some() {
            events_rx = reattached;
        } else {
            events_rx = receiver;
        }
    }
    drop(events_rx);
    if let (Some(session_id), Some(mgr)) = (attached, manager()) {
        mgr.release_when_unwatched(session_id);
    }
}

pub async fn handle(method: &str, cmd: &str, query: &str, body: &[u8]) -> (u16, String) {
    match cmd {
        "catalog" => (200, catalog(query).await),
        "prefs" => (200, prefs(method, body)),
        "draft" => draft(method, query, body),
        "history" => (200, history(query).await),
        "search" => (200, search(query).await),
        "busy" => {
            let busy = manager().map_or(false, |m| m.busy());
            (200, json!({ "busy": busy }).to_string())
        }
        "list" => (200, list()),
        "turn-diff" => match turn_diff(query).await {
            Ok(body) => (200, body),
            Err((status, message)) => (status, json!({ "error": message }).to_string()),
        },
        "turn-files" => match turn_files(query).await {
            Ok(body) => (200, body),
            Err((status, message)) => (status, json!({ "error": message }).to_string()),
        },
        _ => (404, json!({ "error": format!("unknown command: {cmd}") }).to_string()),
    }
}

async fn catalog(query: &str) -> String {
    let refresh = query.split('&').any(|pair| pair == "refresh=1");
    let Some(base) = crate::panorama_dir() else {
        return json!({ "error": "panorama data directory unavailable" }).to_string();
    };
    let result = tokio::task::spawn_blocking(move || {
        let claude_refresh = refresh.then(|| {
            std::thread::spawn(|| match crate::orch::model_catalog::user_home() {
                Some(home) => crate::orch::model_catalog::refresh_claude_catalog(&home),
                None => Err("no home dir".to_string()),
            })
        });
        let ids: Vec<String> = ["claude", "codex", "antigravity"]
            .iter()
            .map(|id| id.to_string())
            .collect();
        crate::orch::model_catalog::prepare(ids, base.clone(), refresh);
        let refresh_error = claude_refresh.and_then(|handle| {
            handle.join().unwrap_or_else(|_| Err("model refresh panicked".into())).err()
        });
        let mut entries: Vec<Value> = [
            (Provider::Claude, "claude"),
            (Provider::Codex, "codex"),
            (Provider::Antigravity, "antigravity"),
        ]
        .iter()
        .map(|(provider, profile)| provider_entry(*provider, profile, &base))
        .collect();
        entries.extend(custom_entry(&base));
        let mut body = json!({ "providers": entries });
        if let Some(error) = refresh_error {
            eprintln!("[chat] claude model refresh failed: {error}");
            body["refreshError"] = json!(error);
        }
        body
    })
    .await;
    result.unwrap_or_else(|_| json!({ "providers": [] })).to_string()
}

pub(crate) async fn providers() -> Vec<Value> {
    let mut body: Value = serde_json::from_str(&catalog("").await).unwrap_or_default();
    match body["providers"].take() {
        Value::Array(entries) => entries,
        _ => Vec::new(),
    }
}

fn claude_entry(catalog: crate::orch::model_catalog::ClaudeCatalog, accounts: Vec<Value>) -> Value {
    let models: Vec<Value> = catalog
        .models
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id,
                "label": m.name,
                "section": if m.main { "main" } else { "more" },
                "efforts": m.efforts,
                "defaultEffort": m.default_effort,
                "contextWindow": m.context_window,
                "fast": m.fast,
            })
        })
        .collect();
    json!({
        "provider": Provider::Claude,
        "label": Provider::Claude.label(),
        "models": models,
        "defaultModel": catalog.default_model,
        "accounts": accounts,
        "conversationRollback": conversation_rollback_capability(Provider::Claude),
        "permissionModes": CLAUDE_PERMISSION_MODES,
        "steer": steer_kind(Provider::Claude),
        "compact": compact_capability(Provider::Claude),
    })
}

fn custom_entry(base: &std::path::Path) -> Option<Value> {
    let settings = crate::orch::settings::load(base);
    let models: Vec<Value> = settings
        .providers
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "label": p.label,
                "efforts": p.efforts.as_ref().map_or_else(|| json!(EFFORTS), |efforts| json!(efforts)),
                "contextWindow": p.context_window,
            })
        })
        .collect();
    let default_model = models.first().and_then(|m| m["id"].as_str().map(str::to_string))?;
    Some(json!({
        "provider": Provider::Custom,
        "label": Provider::Custom.label(),
        "models": models,
        "defaultModel": default_model,
        "accounts": [],
        "conversationRollback": conversation_rollback_capability(Provider::Custom),
        "permissionModes": CLAUDE_PERMISSION_MODES,
        "steer": steer_kind(Provider::Custom),
        "compact": compact_capability(Provider::Custom),
    }))
}

fn account_entries(provider: Provider) -> Vec<Value> {
    crate::accounts::account_options(manager::provider_agent(provider))
        .into_iter()
        .map(|(id, label, is_default)| {
            json!({ "id": id, "label": label, "isDefault": is_default })
        })
        .collect()
}

fn provider_entry(provider: Provider, profile: &str, base: &std::path::Path) -> Value {
    if provider == Provider::Claude {
        let catalog = crate::orch::model_catalog::user_home()
            .and_then(|home| crate::orch::model_catalog::claude_catalog(&home));
        if let Some(catalog) = catalog {
            return claude_entry(catalog, account_entries(provider));
        }
    }
    let fast_map = if provider == Provider::Claude {
        crate::orch::model_catalog::user_home()
            .map(|home| crate::orch::model_catalog::claude_model_fast_map(&home))
            .unwrap_or_default()
    } else {
        std::collections::HashMap::new()
    };
    let models: Vec<Value> = crate::orch::model_catalog::models_for(profile, base)
        .into_iter()
        .map(|id| {
            let mut entry = json!({ "id": id, "label": id });
            if provider != Provider::Antigravity {
                entry["efforts"] = json!(EFFORTS);
            }
            if provider == Provider::Claude {
                entry["fast"] = json!(crate::orch::model_catalog::model_supports_fast(
                    &fast_map,
                    &id
                ));
            }
            entry
        })
        .collect();
    let accounts = account_entries(provider);
    let configured = match provider {
        Provider::Codex => crate::orch::model_catalog::user_home()
            .and_then(|home| codex_configured_model(&home.join(".codex").join("config.toml"))),
        _ => None,
    };
    let default_model = configured
        .filter(|id| models.iter().any(|m| m["id"] == id.as_str()))
        .or_else(|| models.first().and_then(|m| m["id"].as_str().map(str::to_string)));
    let permission_modes = match provider {
        Provider::Claude | Provider::Custom => CLAUDE_PERMISSION_MODES,
        Provider::Codex => CODEX_PERMISSION_MODES,
        Provider::Antigravity => ACP_PERMISSION_MODES,
    };
    json!({
        "provider": provider,
        "label": provider.label(),
        "models": models,
        "defaultModel": default_model,
        "accounts": accounts,
        "conversationRollback": conversation_rollback_capability(provider),
        "permissionModes": permission_modes,
        "steer": steer_kind(provider),
        "compact": compact_capability(provider),
    })
}

fn codex_configured_model(config: &std::path::Path) -> Option<String> {
    let raw = std::fs::read_to_string(config).ok()?;
    raw.lines()
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "model").then(|| value.trim().trim_matches('"').to_string())
        })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Prefs {
    #[serde(default)]
    favorites: Vec<String>,
    #[serde(default, rename = "lastSelection")]
    last_selection: Option<SelectionWire>,
    #[serde(default, rename = "idleCompact")]
    idle_compact: HashMap<String, bool>,
    #[serde(default, rename = "remoteControl")]
    remote_control: Option<bool>,
}

impl Prefs {
    fn remote_control(&self) -> bool {
        self.remote_control.unwrap_or(true)
    }
}

fn prefs(method: &str, body: &[u8]) -> String {
    let Some(path) = prefs_path() else {
        return json!({ "error": "panorama data directory unavailable" }).to_string();
    };
    let mut current = load_prefs(&path);
    let remote_control_before = current.remote_control();
    if method == "POST" && !body.is_empty() {
        let value: Value = match serde_json::from_slice(body) {
            Ok(value) => value,
            Err(error) => return json!({ "error": error.to_string() }).to_string(),
        };
        if let Some(favorites) = value.get("favorites") {
            let Some(list) = favorites.as_array() else {
                return json!({ "error": "favorites must be an array" }).to_string();
            };
            current.favorites = list
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect();
        }
        if let Some(selection) = value.get("lastSelection") {
            let wire: SelectionWire = match serde_json::from_value(selection.clone()) {
                Ok(wire) => wire,
                Err(error) => return json!({ "error": error.to_string() }).to_string(),
            };
            if let Err(error) = wire.permission_mode() {
                return json!({ "error": error }).to_string();
            }
            current.last_selection = Some(wire);
        }
        if let Some(idle) = value.get("idleCompact") {
            let Some(map) = idle.as_object() else {
                return json!({ "error": "idleCompact must be an object keyed by session id" }).to_string();
            };
            for (session_id, enabled) in map {
                match enabled.as_bool() {
                    Some(value) => {
                        current.idle_compact.insert(session_id.clone(), value);
                    }
                    None => {
                        return json!({
                            "error": format!("idleCompact[{session_id}] must be a boolean")
                        })
                        .to_string();
                    }
                }
            }
        }
        if let Some(enabled) = value.get("remoteControl") {
            let Some(enabled) = enabled.as_bool() else {
                return json!({ "error": "remoteControl must be a boolean" }).to_string();
            };
            current.remote_control = Some(enabled);
        }
        if let Err(error) = save_prefs(&path, &current) {
            return json!({ "error": error }).to_string();
        }
        if current.remote_control() != remote_control_before {
            if let Some(mgr) = manager() {
                mgr.set_remote_control(current.remote_control());
            }
        }
    }
    json!({
        "favorites": current.favorites,
        "lastSelection": current.last_selection,
        "idleCompact": current.idle_compact,
        "remoteControl": current.remote_control(),
    })
    .to_string()
}

fn prefs_path() -> Option<PathBuf> {
    crate::panorama_dir().map(|dir| dir.join("chat-sessions-prefs.json"))
}

fn load_prefs(path: &PathBuf) -> Prefs {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_prefs(path: &PathBuf, prefs: &Prefs) -> Result<(), String> {
    let json = serde_json::to_string_pretty(prefs).map_err(|error| error.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    crate::write_atomic(path, json.as_bytes()).map_err(|error| error.to_string())
}

#[derive(Deserialize)]
struct DraftWire {
    text: String,
    #[serde(default)]
    origin: String,
}

fn draft(method: &str, query: &str, body: &[u8]) -> (u16, String) {
    let Some(tile_id) = crate::parse_query(query).remove("tileId").filter(|id| !id.is_empty()) else {
        return (400, json!({ "error": "missing tileId" }).to_string());
    };
    if method != "POST" {
        return (200, json!(drafts::get(&tile_id)).to_string());
    }
    match serde_json::from_slice::<DraftWire>(body) {
        Ok(wire) => (200, json!(drafts::set(&tile_id, &wire.text, &wire.origin)).to_string()),
        Err(error) => (400, json!({ "error": error.to_string() }).to_string()),
    }
}

async fn history(query: &str) -> String {
    let params = crate::parse_query(query);
    let cwd = params.get("cwd").cloned().unwrap_or_default();
    if cwd.is_empty() {
        return json!({ "error": "missing cwd" }).to_string();
    }
    tokio::task::spawn_blocking(move || {
        let path = PathBuf::from(cwd);
        let mut entries: Vec<Value> = Vec::new();
        for (provider, list) in [
            (Provider::Claude, driver_claude::list_history(&path)),
            (Provider::Codex, driver_codex::list_history(&path)),
        ] {
            for entry in list {
                entries.push(json!({
                    "provider": provider,
                    "providerSessionId": entry.id,
                    "title": entry.title,
                    "updatedAt": entry.updated_at,
                }));
            }
        }
        entries.sort_by(|a, b| {
            b["updatedAt"]
                .as_i64()
                .unwrap_or_default()
                .cmp(&a["updatedAt"].as_i64().unwrap_or_default())
        });
        json!(entries).to_string()
    })
    .await
    .unwrap_or_else(|error| json!({ "error": error.to_string() }).to_string())
}

async fn search(query: &str) -> String {
    let params = crate::parse_query(query);
    let q = params.get("q").cloned().unwrap_or_default();
    if q.trim().is_empty() {
        return json!({ "error": "missing q" }).to_string();
    }
    let cwd = params.get("cwd").cloned().filter(|cwd| !cwd.is_empty());
    let limit = params
        .get("limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let Some(mgr) = manager() else {
        return json!({ "error": "chat sessions unavailable" }).to_string();
    };
    match tokio::task::spawn_blocking(move || mgr.search(&q, cwd.as_deref(), limit)).await {
        Ok(Ok(hits)) => json!(hits).to_string(),
        Ok(Err(error)) => json!({ "error": error }).to_string(),
        Err(error) => json!({ "error": error.to_string() }).to_string(),
    }
}

fn parse_session_id(raw: &str) -> Result<SessionId, (u16, String)> {
    if raw.is_empty() {
        return Err((400, "missing sessionId".to_string()));
    }
    raw.parse::<SessionId>().map_err(|_| (400, format!("invalid sessionId: {raw}")))
}

async fn turn_files(query: &str) -> Result<String, (u16, String)> {
    let params = crate::parse_query(query);
    let session_id = parse_session_id(&params.get("sessionId").cloned().unwrap_or_default())?;
    let turns = params
        .get("turns")
        .cloned()
        .unwrap_or_default()
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<usize>, _>>()
        .map_err(|_| (400, "invalid turns".to_string()))?;
    let mgr = manager().ok_or((503, "chat sessions unavailable".to_string()))?;
    tokio::task::spawn_blocking(move || mgr.turn_files(session_id, &turns))
        .await
        .map_err(|error| (500, error.to_string()))?
        .map_err(|error| (500, error))
}

async fn turn_diff(query: &str) -> Result<String, (u16, String)> {
    let params = crate::parse_query(query);
    let session_id = parse_session_id(&params.get("sessionId").cloned().unwrap_or_default())?;
    let turn_raw = params.get("turn").cloned().unwrap_or_default();
    let turn: usize = turn_raw.parse().map_err(|_| (400, "invalid turn".to_string()))?;
    let mgr = manager().ok_or((503, "chat sessions unavailable".to_string()))?;
    tokio::task::spawn_blocking(move || mgr.turn_diff(session_id, turn))
        .await
        .map_err(|error| (500, error.to_string()))?
        .map_err(|error| (500, error))
}

fn list() -> String {
    let Some(mgr) = manager() else {
        return json!({ "error": "chat sessions unavailable" }).to_string();
    };
    let sessions: Vec<Value> = mgr
        .list()
        .into_iter()
        .map(|session| json!({ "session": session }))
        .collect();
    json!(sessions).to_string()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: Value) -> ClientFrame {
        serde_json::from_value(value).expect("client frame")
    }

    #[test]
    fn wave_two_client_frames_match_the_ts_wire_shape() {
        assert!(matches!(
            parse(json!({"type": "permission", "requestId": "p", "decision": "allow", "mode": "accept_edits", "message": "go"})),
            ClientFrame::Permission { request_id, mode: Some(mode), message: Some(message), .. }
                if request_id == "p" && mode == "accept_edits" && message == "go"
        ));
        assert!(matches!(
            parse(json!({"type": "answer", "requestId": "q", "answers": {"Which?": ["A", "B"]}})),
            ClientFrame::Answer { request_id, answers } if request_id == "q" && answers["Which?"] == ["A", "B"]
        ));
        assert!(matches!(parse(json!({"type": "take_back"})), ClientFrame::TakeBack));
        assert!(matches!(parse(json!({"type": "queue_remove", "id": "q1"})), ClientFrame::QueueRemove { id } if id == "q1"));
        assert!(matches!(
            parse(json!({"type": "queue_edit", "id": "q1", "text": "t"})),
            ClientFrame::QueueEdit { id, text } if id == "q1" && text == "t"
        ));
        assert!(matches!(parse(json!({"type": "queue_steer", "id": "q2"})), ClientFrame::QueueSteer { id } if id == "q2"));
        assert!(matches!(
            parse(json!({"type": "steer", "text": "now"})),
            ClientFrame::Steer { text, images } if text == "now" && images.is_empty()
        ));
        assert!(matches!(
            parse(json!({"type": "revert", "turn": 2, "restore": "both"})),
            ClientFrame::Revert { turn: 2, restore } if restore == "both"
        ));
    }

    #[test]
    fn queue_and_revert_server_frames_match_the_ts_wire_shape() {
        let prompt = QueuedPrompt { id: "q1".into(), text: "t".into(), images: vec!["a.png".into()] };
        assert_eq!(serde_json::to_value(&prompt).unwrap(), json!({"id": "q1", "text": "t", "images": ["a.png"]}));
        assert_eq!(
            serde_json::to_value(Frame::Reverted { turn: 1, prompt: "p".into(), images: vec!["a.png".into()] }).unwrap(),
            json!({"type": "reverted", "turn": 1, "prompt": "p", "images": ["a.png"]})
        );
    }

    #[test]
    fn compact_and_fork_client_frames_parse() {
        assert!(matches!(parse(json!({"type": "compact"})), ClientFrame::Compact));
        assert!(matches!(
            parse(json!({"type": "fork", "turn": 2})),
            ClientFrame::Fork { turn: 2 }
        ));
    }

    #[test]
    fn forked_server_frame_matches_the_ts_wire_shape() {
        assert_eq!(
            serde_json::to_value(Frame::Forked { session_id: "abc".into() }).unwrap(),
            json!({"type": "forked", "sessionId": "abc"})
        );
    }

    #[test]
    fn new_chat_server_frame_matches_the_ts_wire_shape() {
        assert_eq!(
            serde_json::to_value(Frame::NewChat { session_id: "abc".into() }).unwrap(),
            json!({"type": "new_chat", "sessionId": "abc"})
        );
    }
}
