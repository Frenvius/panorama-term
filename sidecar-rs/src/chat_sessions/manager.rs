use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chat_session::{
    AgentSelection, ContextUsageInfo, ConversationState, Driver, DriverError, DriverSession,
    EventStore, HANDOFF_TOKEN_BUDGET, ParkedThread, PermissionDecision, PermissionMode, Provider,
    RequestedTurn, Session, SessionEvent, SessionId, SessionStatus, StartRequest, StoredEvent,
    StoreError, Transition, TurnRequest, TurnSelection, UserInput, build_handoff,
    decide_transition, strip_handoff, with_handoff,
};
use driver_acp::AcpDriver;
use driver_claude::ClaudeDriver;
use driver_codex::CodexDriver;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::chat_sessions::checkpoint::{self, CheckpointPhase};

const CHANNEL_CAPACITY: usize = 256;
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_TITLE_CHARS: usize = 48;
const COALESCE_WINDOW: Duration = Duration::from_millis(50);
const MAX_REPLAY_GAP: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct WireEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub at: i64,
    pub event: SessionEvent,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueuedPrompt {
    pub id: String,
    pub text: String,
    pub images: Vec<String>,
}

struct QueuedTurn {
    id: String,
    request: TurnRequest,
}

impl QueuedTurn {
    fn prompt(&self) -> QueuedPrompt {
        QueuedPrompt {
            id: self.id.clone(),
            text: self.request.text.clone(),
            images: self
                .request
                .images
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Frame {
    Events {
        events: Vec<WireEvent>,
    },
    Session {
        session: Session,
        queued: usize,
        queue: Vec<QueuedPrompt>,
    },
    Error {
        message: String,
    },
    Reverted {
        turn: usize,
        prompt: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevertTarget {
    Files,
    Conversation,
    Both,
}

#[derive(Debug, Clone)]
pub struct PermissionResolution {
    pub request_id: String,
    pub decision: PermissionDecision,
    pub mode: Option<PermissionMode>,
    pub message: Option<String>,
}

pub type DriverStarter =
    Arc<dyn Fn(Provider, Option<&str>, StartRequest) -> Result<DriverSession, DriverError> + Send + Sync>;

pub struct OpenRequest {
    pub session_id: Option<SessionId>,
    pub cwd: PathBuf,
    pub selection: Option<AgentSelection>,
    pub resume: Option<(Provider, String)>,
    pub after_seq: Option<u64>,
}

pub struct OpenOutcome {
    pub session: Session,
    pub events: Vec<StoredEvent>,
    pub queued: usize,
    pub queue: Vec<QueuedPrompt>,
    pub full: bool,
    pub rx: broadcast::Receiver<Frame>,
}

enum StoreCommand {
    CreateSession(Session),
    UpdateSession(Session),
    AppendEvents {
        session_id: SessionId,
        events: Vec<SessionEvent>,
        reply: Option<Sender<Result<Vec<Option<StoredEvent>>, StoreError>>>,
    },
    LoadStored {
        session_id: SessionId,
        reply: Sender<Result<Vec<StoredEvent>, StoreError>>,
    },
    TruncateEvents {
        session_id: SessionId,
        from_seq: u64,
        reply: Option<Sender<Result<u64, StoreError>>>,
    },
}

struct RunningDriver {
    generation: u64,
    driver: DriverSession,
    last_error: Option<String>,
    drain_rx: Receiver<()>,
}

struct PumpArgs {
    session_id: SessionId,
    events_rx: Receiver<SessionEvent>,
    store_tx: Sender<StoreCommand>,
    batch_tx: tokio::sync::mpsc::Sender<(Vec<SessionEvent>, Option<Vec<Option<StoredEvent>>>)>,
    drain_tx: Sender<()>,
}

#[derive(Default)]
#[allow(dead_code)]
struct EventTransition {
    metadata_changed: bool,
    status_changed: bool,
    title_changed: bool,
    native_session_bound: Option<String>,
    cost_usd: Option<f64>,
    error_message: Option<String>,
}

struct State {
    sessions: HashMap<SessionId, Session>,
    drivers: HashMap<SessionId, RunningDriver>,
    channels: HashMap<SessionId, broadcast::Sender<Frame>>,
    in_flight: HashMap<SessionId, u64>,
    turn_queue: HashMap<SessionId, Vec<QueuedTurn>>,
    pending_inputs: HashMap<SessionId, Vec<UserInput>>,
    seed_contexts: HashMap<SessionId, String>,
    next_transition: u64,
    next_generation: u64,
    next_queue_id: u64,
    open_checkpoints: HashMap<SessionId, usize>,
}

pub struct ChatSessions {
    inner: Mutex<State>,
    store_tx: Sender<StoreCommand>,
    starter: DriverStarter,
}

impl ChatSessions {
    pub fn open_at(data_dir: PathBuf) -> Result<Arc<Self>, String> {
        Self::open_with_starter(data_dir, Arc::new(real_driver_start))
    }

    pub fn open_with_starter(data_dir: PathBuf, starter: DriverStarter) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(&data_dir).map_err(|error| format!("create data dir: {error}"))?;
        let store = EventStore::open(&data_dir.join("sessions.db")).map_err(|e| e.to_string())?;
        let sessions = store.list_sessions().map_err(|e| e.to_string())?;
        let store_tx = spawn_store_worker(store);
        let state = State {
            sessions: sessions.into_iter().map(|session| (session.id, session)).collect(),
            drivers: HashMap::new(),
            channels: HashMap::new(),
            in_flight: HashMap::new(),
            turn_queue: HashMap::new(),
            pending_inputs: HashMap::new(),
            seed_contexts: HashMap::new(),
            next_transition: 1,
            next_generation: 1,
            next_queue_id: 1,
            open_checkpoints: HashMap::new(),
        };
        Ok(Arc::new(Self {
            inner: Mutex::new(state),
            store_tx,
            starter,
        }))
    }

    pub fn open(self: &Arc<Self>, request: OpenRequest) -> Result<OpenOutcome, String> {
        let after_seq = request.after_seq;
        let (session_id, sender) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let session_id = match request.session_id {
                Some(id) => {
                    let session = inner
                        .sessions
                        .get(&id)
                        .cloned()
                        .ok_or_else(|| format!("session not found: {id}"))?;
                    if matches!(
                        session.status,
                        SessionStatus::Running | SessionStatus::AwaitingPermission
                    ) && !inner.drivers.contains_key(&id)
                        && !inner.in_flight.contains_key(&id)
                    {
                        let mut session = session;
                        session.status = SessionStatus::Idle;
                        self.send_store(StoreCommand::UpdateSession(session.clone()));
                        inner.sessions.insert(id, session.clone());
                        self.broadcast_session_locked(&inner, id);
                    }
                    id
                }
                None => {
                    let selection = request.selection;
                    let session = Session {
                        id: SessionId::new(),
                        provider: selection
                            .as_ref()
                            .map(|selection| selection.provider)
                            .or(request.resume.as_ref().map(|(provider, _)| *provider))
                            .unwrap_or(Provider::Claude),
                        cwd: request.cwd,
                        title: String::new(),
                        provider_session_id: request.resume.map(|(_, id)| id),
                        model: selection.as_ref().and_then(|selection| selection.model.clone()),
                        account: selection.as_ref().and_then(|selection| selection.account.clone()),
                        effort: selection.as_ref().and_then(|selection| selection.effort),
                        permission_mode: selection
                            .as_ref()
                            .map(|selection| selection.permission_mode),
                        parked_threads: Vec::new(),
                        fast: selection.as_ref().is_some_and(|selection| selection.fast),
                        commands: Vec::new(),
                        context: None,
                        subagents: Vec::new(),
                        shells: Vec::new(),
                        created_at: unix_timestamp(),
                        status: SessionStatus::Idle,
                    };
                    let id = session.id;
                    inner.sessions.insert(id, session.clone());
                    self.send_store(StoreCommand::CreateSession(session));
                    id
                }
            };
            let sender = inner
                .channels
                .entry(session_id)
                .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0)
                .clone();
            (session_id, sender)
        };

        let events = self.load_snapshot_events(session_id)?;
        let (events, full) = select_replay_events(events, after_seq);
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let session = inner
            .sessions
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let queue = queued_prompts(&inner, session_id);
        Ok(OpenOutcome {
            session,
            events,
            queued: queue.len(),
            queue,
            full,
            rx: sender.subscribe(),
        })
    }

    pub fn send(self: &Arc<Self>, session_id: SessionId, request: TurnRequest) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.send_turn_locked(&mut inner, session_id, request)
    }

    pub fn interrupt(self: &Arc<Self>, session_id: SessionId) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = inner.drivers.get(&session_id) else {
            return Ok(());
        };
        if let Err(DriverError::Disconnected) = running.driver.interrupt() {
            inner.drivers.remove(&session_id);
        }
        Ok(())
    }

    pub fn resolve_permission(
        self: &Arc<Self>,
        session_id: SessionId,
        resolution: PermissionResolution,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = inner.drivers.get(&session_id) else {
            self.broadcast_error(
                &inner,
                session_id,
                "Driver is no longer running to resolve this permission request.".to_string(),
            );
            return Ok(());
        };
        if let Err(error) = running.driver.resolve_permission(
            resolution.request_id,
            resolution.decision,
            resolution.mode,
            resolution.message,
        ) {
            if matches!(error, DriverError::Disconnected) {
                inner.drivers.remove(&session_id);
            }
            self.record_error(&mut inner, session_id, error.to_string());
        }
        Ok(())
    }

    pub fn answer_question(
        self: &Arc<Self>,
        session_id: SessionId,
        request_id: String,
        answers: Vec<(String, Vec<String>)>,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = inner.drivers.get(&session_id) else {
            self.broadcast_error(
                &inner,
                session_id,
                "Driver is no longer running to answer this question.".to_string(),
            );
            return Ok(());
        };
        if let Err(error) = running.driver.answer_question(request_id, answers) {
            if matches!(error, DriverError::Disconnected) {
                inner.drivers.remove(&session_id);
            }
            self.record_error(&mut inner, session_id, error.to_string());
        }
        Ok(())
    }

    pub fn steer(self: &Arc<Self>, session_id: SessionId, text: String, images: Vec<String>) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let session = inner.sessions.get(&session_id);
        let request = TurnRequest {
            text,
            images: images.into_iter().map(PathBuf::from).collect(),
            provider: session.map(|session| session.provider).unwrap_or(Provider::Claude),
            account: session.and_then(|session| session.account.clone()),
            selection: Self::turn_selection(&inner, session_id),
        };
        self.steer_input(&mut inner, session_id, request);
        Ok(())
    }

    pub fn steer_queued(self: &Arc<Self>, session_id: SessionId, id: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(request) = queue_take_item(&mut inner, session_id, &id) else {
            return Err(format!("queued prompt not found: {id}"));
        };
        self.broadcast_session_locked(&inner, session_id);
        self.steer_input(&mut inner, session_id, request);
        Ok(())
    }

    pub fn remove_queued(self: &Arc<Self>, session_id: SessionId, id: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !queue_remove_item(&mut inner, session_id, &id) {
            return Err(format!("queued prompt not found: {id}"));
        }
        self.broadcast_session_locked(&inner, session_id);
        Ok(())
    }

    pub fn edit_queued(self: &Arc<Self>, session_id: SessionId, id: String, text: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !queue_edit_item(&mut inner, session_id, &id, &text) {
            return Err(format!("queued prompt not found: {id}"));
        }
        self.broadcast_session_locked(&inner, session_id);
        Ok(())
    }

    pub fn stop(self: &Arc<Self>, session_id: SessionId) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.in_flight.remove(&session_id);
        inner.turn_queue.remove(&session_id);
        inner.pending_inputs.remove(&session_id);
        if let Some(running) = inner.drivers.remove(&session_id) {
            let _ = running.driver.shutdown();
        }
        if let Some(session) = inner.sessions.get_mut(&session_id) {
            if matches!(
                session.status,
                SessionStatus::Running | SessionStatus::AwaitingPermission
            ) {
                session.status = SessionStatus::Exited;
                let snapshot = session.clone();
                self.send_store(StoreCommand::UpdateSession(snapshot));
                self.broadcast_session_locked(&inner, session_id);
            }
        }
        Ok(())
    }

    pub fn revert(
        self: &Arc<Self>,
        session_id: SessionId,
        turn: usize,
        target: RevertTarget,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.in_flight.contains_key(&session_id) {
            return Err("Cannot revert while a turn is running.".to_string());
        }
        let session = inner
            .sessions
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        if matches!(
            session.status,
            SessionStatus::Running | SessionStatus::AwaitingPermission
        ) {
            return Err("Cannot revert while a turn is running.".to_string());
        }
        let rows = self.load_stored_rows_blocking(session_id)?;
        let prompts: Vec<&StoredEvent> = rows
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .collect();
        let Some(user_event) = prompts.get(turn) else {
            return Err(format!("Turn {turn} has no user message to revert."));
        };
        let prompt = match &user_event.event {
            SessionEvent::UserMessage { text, .. } => text.clone(),
            _ => String::new(),
        };
        let cut_seq = user_event.seq;

        if matches!(target, RevertTarget::Files | RevertTarget::Both) {
            checkpoint::restore_files(&session.cwd, &session_id, turn)?;
        }

        let mut session = session;
        if matches!(target, RevertTarget::Conversation | RevertTarget::Both) {
            self.truncate_events(session_id, cut_seq)?;
            let remaining: Vec<SessionEvent> = rows
                .iter()
                .filter(|row| row.seq < cut_seq)
                .map(|row| row.event.clone())
                .collect();
            let native_turn = (session.provider == Provider::Codex)
                .then(|| native_turn_index(&rows, cut_seq, session.provider_session_id.as_deref()))
                .flatten();
            let rolled_back = native_turn.is_some_and(|native_turn| {
                inner
                    .drivers
                    .get(&session_id)
                    .is_some_and(|running| running.driver.rollback_conversation(native_turn).is_ok())
            });
            if !rolled_back {
                Self::stop_driver(&mut inner, session_id);
                session.provider_session_id = None;
                session
                    .parked_threads
                    .retain(|thread| thread.provider != session.provider);
                let seed = build_handoff(
                    "This conversation was rewound to an earlier point. What remains, oldest first:",
                    &remaining,
                    HANDOFF_TOKEN_BUDGET,
                );
                if let Some(seed) = seed {
                    inner.seed_contexts.insert(session_id, seed);
                }
            }
            let first_prompt = remaining.iter().find_map(|event| match event {
                SessionEvent::UserMessage { text, .. } => Some(text.clone()),
                _ => None,
            });
            session.title = truncate_title(&first_prompt.unwrap_or_default());
            checkpoint::prune_refs_from(&session.cwd, &session_id, turn);
        }

        let snapshot = session.clone();
        self.send_store(StoreCommand::UpdateSession(snapshot));
        inner.sessions.insert(session_id, session.clone());
        self.broadcast_session_locked(&inner, session_id);
        self.broadcast_locked(
            &inner,
            session_id,
            Frame::Reverted { turn, prompt },
        );
        let rows = self.load_stored_rows_blocking(session_id)?;
        let events = rows
            .iter()
            .map(|row| WireEvent {
                seq: Some(row.seq),
                at: row.at,
                event: row.event.clone(),
            })
            .collect();
        self.broadcast_locked(&inner, session_id, Frame::Events { events });
        Ok(())
    }

    pub fn turn_diff(
        self: &Arc<Self>,
        session_id: SessionId,
        turn: usize,
    ) -> Result<String, String> {
        let cwd = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .sessions
                .get(&session_id)
                .map(|session| session.cwd.clone())
                .ok_or_else(|| format!("session not found: {session_id}"))?
        };
        let diff = checkpoint::turn_diff(&cwd, &session_id, turn)?;
        serde_json::to_string(&diff).map_err(|error| error.to_string())
    }

    fn truncate_events(&self, session_id: SessionId, from_seq: u64) -> Result<(), String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::TruncateEvents {
            session_id,
            from_seq,
            reply: Some(reply_tx),
        });
        reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn list(&self) -> Vec<Session> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut sessions: Vec<Session> = inner.sessions.values().cloned().collect();
        sessions.sort_by_key(|session| (session.created_at, session.id.to_string()));
        sessions
    }

    fn send_turn_locked(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        request: TurnRequest,
    ) -> Result<(), String> {
        let has_queued = inner
            .turn_queue
            .get(&session_id)
            .is_some_and(|queued| !queued.is_empty());
        if inner.in_flight.contains_key(&session_id) || has_queued {
            self.push_queued(inner, session_id, request);
            return Ok(());
        }
        let Some(session) = inner.sessions.get(&session_id) else {
            return Err("Session record was not found in the event store.".to_string());
        };
        let state = ConversationState {
            provider: session.provider,
            account: session.account.clone(),
            effort: session.effort,
            live: inner.drivers.contains_key(&session_id),
        };
        let requested = RequestedTurn {
            provider: request.provider,
            account: request.account.clone(),
            effort: request.selection.effort,
            has_previous_thread: session
                .parked_threads
                .iter()
                .any(|thread| thread.provider == request.provider),
        };
        let busy = matches!(
            session.status,
            SessionStatus::Running | SessionStatus::AwaitingPermission
        );
        match decide_transition(&state, &requested) {
            Transition::Send => self.send_with_settings(inner, session_id, request),
            Transition::RestartAndResume => {
                if busy {
                    self.push_queued(inner, session_id, request);
                } else {
                    self.restart_and_resume(inner, session_id, request);
                }
            }
            Transition::Handoff | Transition::ResumePreviousProvider => {
                if busy {
                    self.push_queued(inner, session_id, request);
                } else {
                    self.switch_provider(inner, session_id, request);
                }
            }
        }
        Ok(())
    }

    fn push_queued(self: &Arc<Self>, inner: &mut State, session_id: SessionId, request: TurnRequest) {
        let id = format!("q{}", inner.next_queue_id);
        inner.next_queue_id += 1;
        inner
            .turn_queue
            .entry(session_id)
            .or_default()
            .push(QueuedTurn { id, request });
        self.broadcast_session_locked(inner, session_id);
    }

    fn steer_input(self: &Arc<Self>, inner: &mut State, session_id: SessionId, request: TurnRequest) {
        let status = inner.sessions.get(&session_id).map(|session| session.status.clone());
        let running_turn = inner.drivers.contains_key(&session_id)
            && matches!(
                status,
                Some(SessionStatus::Running | SessionStatus::AwaitingPermission)
            );
        if !running_turn {
            let _ = self.send_turn_locked(inner, session_id, request);
            return;
        }
        let input = request.clone().into_input();
        let outcome = inner
            .drivers
            .get(&session_id)
            .map(|running| running.driver.steer(input.clone()));
        match outcome {
            Some(Ok(())) => {}
            Some(Err(DriverError::Disconnected)) => {
                inner.drivers.remove(&session_id);
                inner.pending_inputs.entry(session_id).or_default().push(input);
                self.start_pending_driver(inner, session_id, None);
            }
            Some(Err(error)) => self.record_error(inner, session_id, error.to_string()),
            None => {
                let _ = self.send_turn_locked(inner, session_id, request);
            }
        }
    }

    fn flush_queued_turns(self: &Arc<Self>, inner: &mut State, session_id: SessionId) {
        let queued = inner.turn_queue.remove(&session_id).unwrap_or_default();
        if queued.is_empty() {
            return;
        }
        for item in queued {
            let _ = self.send_turn_locked(inner, session_id, item.request);
        }
        self.broadcast_session_locked(inner, session_id);
    }

    fn alloc_transition_gen(inner: &mut State, session_id: SessionId) -> u64 {
        let epoch = inner.next_transition;
        inner.next_transition += 1;
        inner.in_flight.insert(session_id, epoch);
        epoch
    }

    fn turn_selection(inner: &State, session_id: SessionId) -> TurnSelection {
        let session = inner.sessions.get(&session_id);
        TurnSelection {
            model: session.and_then(|session| session.model.clone()),
            effort: session.and_then(|session| session.effort),
            permission_mode: session
                .and_then(|session| session.permission_mode)
                .unwrap_or(PermissionMode::AcceptEdits),
            fast: session.is_some_and(|session| session.fast),
        }
    }

    fn send_with_settings(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        request: TurnRequest,
    ) {
        self.apply_turn_settings(inner, session_id, &request);
        let input = request.into_input();
        self.send_input(inner, session_id, input);
    }

    fn apply_turn_settings(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        request: &TurnRequest,
    ) {
        let Some(session) = inner.sessions.get_mut(&session_id) else {
            return;
        };
        let before = session.clone();
        session.account.clone_from(&request.account);
        session.model.clone_from(&request.selection.model);
        session.effort = request.selection.effort;
        session.permission_mode = Some(request.selection.permission_mode);
        session.fast = request.selection.fast;
        if *session != before {
            let snapshot = session.clone();
            self.send_store(StoreCommand::UpdateSession(snapshot));
            self.broadcast_session_locked(inner, session_id);
        }
    }

    fn stop_driver(inner: &mut State, session_id: SessionId) -> Option<Receiver<()>> {
        inner.drivers.remove(&session_id).map(|running| {
            let _ = running.driver.shutdown();
            running.drain_rx
        })
    }

    fn switch_provider(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        request: TurnRequest,
    ) {
        let drain_rx = Self::stop_driver(inner, session_id);
        let epoch = Self::alloc_transition_gen(inner, session_id);
        let this = self.clone();
        tokio::spawn(async move {
            if let Some(drain_rx) = drain_rx {
                tokio::task::spawn_blocking(move || {
                    let _ = drain_rx.recv_timeout(DRAIN_TIMEOUT);
                })
                .await
                .ok();
            }
            let loader = this.clone();
            let loaded =
                tokio::task::spawn_blocking(move || loader.load_stored_blocking(session_id)).await;
            this.finish_provider_switch(session_id, epoch, request, loaded);
        });
    }

    fn restart_and_resume(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        request: TurnRequest,
    ) {
        let drain_rx = Self::stop_driver(inner, session_id);
        self.apply_turn_settings(inner, session_id, &request);
        let input = request.into_input();
        inner.pending_inputs.entry(session_id).or_default().push(input);
        let epoch = Self::alloc_transition_gen(inner, session_id);
        if drain_rx.is_some() {
            let this = self.clone();
            tokio::spawn(async move {
                if let Some(drain_rx) = drain_rx {
                    tokio::task::spawn_blocking(move || {
                        let _ = drain_rx.recv_timeout(DRAIN_TIMEOUT);
                    })
                    .await
                    .ok();
                }
                this.start_pending_driver_locked(session_id, Some(epoch));
            });
        } else {
            self.start_pending_driver(inner, session_id, Some(epoch));
        }
    }

    fn start_pending_driver_locked(
        self: &Arc<Self>,
        session_id: SessionId,
        expected_gen: Option<u64>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.start_pending_driver(&mut inner, session_id, expected_gen);
    }

    fn finish_provider_switch(
        self: &Arc<Self>,
        session_id: SessionId,
        epoch: u64,
        request: TurnRequest,
        loaded: Result<Result<Vec<SessionEvent>, String>, tokio::task::JoinError>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.in_flight.get(&session_id) != Some(&epoch) {
            return;
        }
        let events = match loaded {
            Ok(Ok(events)) => events,
            Ok(Err(error)) => {
                inner.in_flight.remove(&session_id);
                self.fail_provider_switch(&mut inner, session_id, error);
                return;
            }
            Err(error) => {
                inner.in_flight.remove(&session_id);
                self.fail_provider_switch(&mut inner, session_id, error.to_string());
                return;
            }
        };
        let Some(session) = inner.sessions.get_mut(&session_id) else {
            inner.in_flight.remove(&session_id);
            inner.turn_queue.remove(&session_id);
            inner.pending_inputs.remove(&session_id);
            return;
        };

        let previous_provider = session.provider;
        if let Some(provider_session_id) = session.provider_session_id.take() {
            session
                .parked_threads
                .retain(|thread| thread.provider != previous_provider);
            session.parked_threads.push(ParkedThread {
                provider: previous_provider,
                provider_session_id,
                synced_events: events.len(),
            });
        }
        let resumed = session
            .parked_threads
            .iter()
            .position(|thread| thread.provider == request.provider)
            .map(|index| session.parked_threads.remove(index));

        let (intro, unseen) = match &resumed {
            Some(thread) => (
                "Other providers continued this conversation after your last turn. What happened since, oldest first:".to_string(),
                &events[thread.synced_events.min(events.len())..],
            ),
            None => (
                format!(
                    "This conversation continued from {}. Earlier turns, oldest first:",
                    previous_provider.label()
                ),
                &events[..],
            ),
        };
        let handoff = build_handoff(&intro, unseen, HANDOFF_TOKEN_BUDGET);

        session.provider = request.provider;
        session.provider_session_id = resumed.map(|thread| thread.provider_session_id);
        session.account.clone_from(&request.account);
        session.model.clone_from(&request.selection.model);
        session.effort = request.selection.effort;
        session.permission_mode = Some(request.selection.permission_mode);
        session.fast = request.selection.fast;
        let snapshot = session.clone();
        self.send_store(StoreCommand::UpdateSession(snapshot));

        let mut input = request.into_input();
        if let Some(context) = handoff {
            input.text = with_handoff(&context, &input.text);
        }
        inner
            .pending_inputs
            .entry(session_id)
            .or_default()
            .insert(0, input);
        self.start_pending_driver(&mut inner, session_id, Some(epoch));
    }

    fn fail_provider_switch(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        error: String,
    ) {
        inner.turn_queue.remove(&session_id);
        inner.pending_inputs.remove(&session_id);
        self.mark_failed(
            inner,
            session_id,
            format!(
                "Could not load the conversation to hand it off: {error}. Send the message again."
            ),
        );
    }

    fn send_input(self: &Arc<Self>, inner: &mut State, session_id: SessionId, input: UserInput) {
        self.capture_turn_start(inner, session_id);
        let input = match inner.seed_contexts.remove(&session_id) {
            Some(seed) => UserInput {
                text: with_handoff(&seed, &input.text),
                images: input.images,
                selection: input.selection,
            },
            None => input,
        };
        let input = if let Some(running) = inner.drivers.get(&session_id) {
            match running.driver.send(input.clone()) {
                Ok(()) => return,
                Err(DriverError::Disconnected) => {
                    inner.drivers.remove(&session_id);
                    input
                }
                Err(error) => {
                    self.record_error(inner, session_id, error.to_string());
                    return;
                }
            }
        } else {
            input
        };

        inner.pending_inputs.entry(session_id).or_default().push(input);
        self.start_pending_driver(inner, session_id, None);
    }

    fn start_pending_driver(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        expected_gen: Option<u64>,
    ) {
        if inner.drivers.contains_key(&session_id) {
            return;
        }
        let epoch = match (inner.in_flight.get(&session_id).copied(), expected_gen) {
            (Some(current), Some(expected)) if current == expected => current,
            (Some(_), _) => return,
            (None, _) => Self::alloc_transition_gen(inner, session_id),
        };

        let permission_mode = Self::turn_selection(inner, session_id).permission_mode;
        let Some(session) = inner.sessions.get_mut(&session_id) else {
            inner.in_flight.remove(&session_id);
            inner.pending_inputs.remove(&session_id);
            self.broadcast_error(
                inner,
                session_id,
                "Session record was not found in the event store.".to_string(),
            );
            return;
        };

        let provider = session.provider;
        let request = StartRequest {
            cwd: session.cwd.clone(),
            model: session.model.clone(),
            resume: session.provider_session_id.clone(),
            effort: session.effort,
            permission_mode,
            fast: session.fast,
            env: vec![(
                OsString::from("PANORAMA_SESSION_ID"),
                OsString::from(session_id.to_string()),
            )],
            append_system_prompt: None,
        };
        let account = session.account.clone();
        session.status = SessionStatus::Running;
        let snapshot = session.clone();
        self.send_store(StoreCommand::UpdateSession(snapshot));
        self.broadcast_session_locked(inner, session_id);

        let starter = self.starter.clone();
        let this = self.clone();
        tokio::spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || starter(provider, account.as_deref(), request))
                    .await;
            let result = match result {
                Ok(result) => result,
                Err(error) => Err(DriverError::Unavailable(format!(
                    "driver start task failed: {error}"
                ))),
            };
            this.finish_driver_start(session_id, epoch, result);
        });
    }

    fn finish_driver_start(
        self: &Arc<Self>,
        session_id: SessionId,
        epoch: u64,
        result: Result<DriverSession, DriverError>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.in_flight.get(&session_id) != Some(&epoch) {
            return;
        }
        inner.in_flight.remove(&session_id);
        let pending = inner.pending_inputs.remove(&session_id).unwrap_or_default();

        let mut driver = match result {
            Ok(driver) => driver,
            Err(error) => {
                self.mark_failed(&mut inner, session_id, error.to_string());
                self.flush_queued_turns(&mut inner, session_id);
                return;
            }
        };

        let (_, empty_rx) = mpsc::channel();
        let events_rx = std::mem::replace(&mut driver.events, empty_rx);

        for input in pending {
            if let Err(error) = driver.send(input) {
                let _ = driver.shutdown();
                self.mark_failed(&mut inner, session_id, error.to_string());
                self.flush_queued_turns(&mut inner, session_id);
                return;
            }
        }

        let generation = inner.next_generation;
        inner.next_generation += 1;

        let (drain_tx, drain_rx) = mpsc::channel::<()>();
        let (batch_tx, batch_rx) = tokio::sync::mpsc::channel::<
            (Vec<SessionEvent>, Option<Vec<Option<StoredEvent>>>),
        >(16);
        let store_tx = self.store_tx.clone();
        if let Err(error) = thread::Builder::new()
            .name("panorama-driver-pump".to_string())
            .spawn(move || {
                pump_driver_events(PumpArgs {
                    session_id,
                    events_rx,
                    store_tx,
                    batch_tx,
                    drain_tx,
                });
            })
        {
            let _ = driver.shutdown();
            self.mark_failed(
                &mut inner,
                session_id,
                format!("Failed to spawn driver event pump: {error}"),
            );
            self.flush_queued_turns(&mut inner, session_id);
            return;
        }

        let this = self.clone();
        tokio::spawn(async move {
            let mut batch_rx = batch_rx;
            while let Some((batch, rows)) = batch_rx.recv().await {
                let alive = this.handle_event_batch(session_id, generation, batch, rows);
                if !alive {
                    break;
                }
            }
            this.handle_driver_closed(session_id, generation);
        });

        inner.drivers.insert(
            session_id,
            RunningDriver {
                generation,
                driver,
                last_error: None,
                drain_rx,
            },
        );
        self.flush_queued_turns(&mut inner, session_id);
    }

    fn handle_event_batch(
        self: &Arc<Self>,
        session_id: SessionId,
        generation: u64,
        batch: Vec<SessionEvent>,
        rows: Option<Vec<Option<StoredEvent>>>,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let is_current = inner
            .drivers
            .get(&session_id)
            .is_some_and(|running| running.generation == generation);
        if !is_current {
            return false;
        }

        let mut metadata_changed = false;
        let mut status_changed = false;
        let mut last_error: Option<String> = None;
        let mut error_cleared = false;

        if let Some(session) = inner.sessions.get_mut(&session_id) {
            for event in &batch {
                if matches!(event, SessionEvent::TurnStarted) {
                    last_error = None;
                    error_cleared = true;
                }
                let transition = apply_session_event(session, event);
                metadata_changed |= transition.metadata_changed;
                status_changed |= transition.status_changed;
                if let Some(message) = transition.error_message {
                    last_error = Some(message);
                }
            }
        }

        if let Some(running) = inner.drivers.get_mut(&session_id) {
            if error_cleared || last_error.is_some() {
                running.last_error = last_error;
            }
        }

        let updated_status = status_changed
            .then(|| inner.sessions.get(&session_id).map(|session| session.status.clone()))
            .flatten();

        if metadata_changed {
            if let Some(session) = inner.sessions.get(&session_id).cloned() {
                self.send_store(StoreCommand::UpdateSession(session));
            }
        }

        let wires = batch
            .iter()
            .enumerate()
            .map(|(index, event)| {
                let stored = rows
                    .as_ref()
                    .and_then(|rows| rows.get(index))
                    .cloned()
                    .flatten();
                match stored {
                    Some(stored) => WireEvent {
                        seq: Some(stored.seq),
                        at: stored.at,
                        event: stored.event,
                    },
                    None => WireEvent {
                        seq: None,
                        at: now_ms(),
                        event: event.clone(),
                    },
                }
            })
            .collect::<Vec<WireEvent>>();
        self.broadcast_locked(&inner, session_id, Frame::Events { events: wires });
        if status_changed {
            self.broadcast_session_locked(&inner, session_id);
        }

        let new_messages = batch
            .iter()
            .filter(|event| matches!(event, SessionEvent::UserMessage { .. }))
            .count();
        if new_messages > 0 {
            self.capture_steered_starts(&inner, session_id, new_messages);
        }

        if batch.iter().any(|event| {
            matches!(
                event,
                SessionEvent::TurnCompleted { .. } | SessionEvent::TurnInterrupted
            )
        }) {
            self.capture_turn_checkpoint(&mut inner, session_id);
        }

        if matches!(updated_status, Some(SessionStatus::Idle)) {
            self.flush_queued_turns(&mut inner, session_id);
        }

        true
    }

    fn handle_driver_closed(self: &Arc<Self>, session_id: SessionId, generation: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let is_current = inner
            .drivers
            .get(&session_id)
            .is_some_and(|running| running.generation == generation);
        if !is_current {
            return;
        }

        let last_error = inner
            .drivers
            .remove(&session_id)
            .and_then(|running| running.last_error);

        let Some(session) = inner.sessions.get_mut(&session_id) else {
            return;
        };
        if matches!(
            session.status,
            SessionStatus::Running | SessionStatus::AwaitingPermission
        ) {
            session.status = match last_error {
                Some(message) => SessionStatus::Failed(message),
                None => SessionStatus::Exited,
            };
            let snapshot = session.clone();
            self.send_store(StoreCommand::UpdateSession(snapshot));
            self.broadcast_session_locked(&inner, session_id);
        }
        self.flush_queued_turns(&mut inner, session_id);
    }

    fn mark_failed(self: &Arc<Self>, inner: &mut State, session_id: SessionId, message: String) {
        if let Some(session) = inner.sessions.get_mut(&session_id) {
            session.status = SessionStatus::Failed(message.clone());
            let snapshot = session.clone();
            self.send_store(StoreCommand::UpdateSession(snapshot));
        }
        self.broadcast_session_locked(inner, session_id);
        self.record_error(inner, session_id, message);
    }

    fn record_error(self: &Arc<Self>, inner: &mut State, session_id: SessionId, message: String) {
        let event = SessionEvent::Error {
            message,
            class: None,
            resets_at: None,
        };
        if inner.sessions.contains_key(&session_id) {
            self.send_store(StoreCommand::AppendEvents {
                session_id,
                events: vec![event.clone()],
                reply: None,
            });
        }
        self.broadcast_locked(
            inner,
            session_id,
            Frame::Events {
                events: vec![WireEvent {
                    seq: None,
                    at: now_ms(),
                    event,
                }],
            },
        );
    }

    fn broadcast_error(&self, inner: &State, session_id: SessionId, message: String) {
        self.broadcast_locked(inner, session_id, Frame::Error { message });
    }

    fn broadcast_locked(&self, inner: &State, session_id: SessionId, frame: Frame) {
        if let Some(sender) = inner.channels.get(&session_id) {
            let _ = sender.send(frame);
        }
    }

    fn broadcast_session_locked(&self, inner: &State, session_id: SessionId) {
        let Some(session) = inner.sessions.get(&session_id) else {
            return;
        };
        let queue = queued_prompts(inner, session_id);
        self.broadcast_locked(
            inner,
            session_id,
            Frame::Session {
                session: session.clone(),
                queued: queue.len(),
                queue,
            },
        );
    }

    fn send_store(&self, command: StoreCommand) {
        if self.store_tx.send(command).is_err() {
            eprintln!("panorama: session store worker is unavailable");
        }
    }

    fn capture_turn_start(self: &Arc<Self>, inner: &mut State, session_id: SessionId) {
        let Some(cwd) = inner.sessions.get(&session_id).map(|session| session.cwd.clone()) else {
            return;
        };
        let Ok(rows) = self.load_stored_rows_blocking(session_id) else {
            return;
        };
        let turn = rows
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .count();
        if checkpoint::capture(&cwd, &session_id, turn, CheckpointPhase::Start).is_ok() {
            inner.open_checkpoints.insert(session_id, turn);
        }
    }

    fn capture_steered_starts(self: &Arc<Self>, inner: &State, session_id: SessionId, new_messages: usize) {
        let Some(cwd) = inner.sessions.get(&session_id).map(|session| session.cwd.clone()) else {
            return;
        };
        let Ok(rows) = self.load_stored_rows_blocking(session_id) else {
            return;
        };
        let total = rows
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .count();
        for turn in total.saturating_sub(new_messages)..total {
            if !checkpoint::has_ref(&cwd, &session_id, turn, CheckpointPhase::Start) {
                let _ = checkpoint::capture(&cwd, &session_id, turn, CheckpointPhase::Start);
            }
        }
    }

    fn capture_turn_checkpoint(self: &Arc<Self>, inner: &mut State, session_id: SessionId) {
        let Some(cwd) = inner.sessions.get(&session_id).map(|session| session.cwd.clone()) else {
            return;
        };
        let opened = inner.open_checkpoints.remove(&session_id);
        let Ok(rows) = self.load_stored_rows_blocking(session_id) else {
            return;
        };
        let last = match rows
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .count()
            .checked_sub(1)
        {
            Some(turn) => turn,
            None => return,
        };
        let turn = opened.map_or(last, |first| first.min(last));
        let stats = match checkpoint::capture_end_range(&cwd, &session_id, turn, last) {
            Ok(stats) => stats,
            Err(_) => return,
        };
        let event = SessionEvent::Checkpoint {
            turn,
            files: stats.files,
            added: stats.added,
            removed: stats.removed,
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::AppendEvents {
            session_id,
            events: vec![event.clone()],
            reply: Some(reply_tx),
        });
        let stored = reply_rx
            .recv()
            .ok()
            .and_then(|result| result.ok())
            .and_then(|rows| rows.into_iter().next())
            .flatten();
        let wire = match stored {
            Some(stored) => WireEvent {
                seq: Some(stored.seq),
                at: stored.at,
                event: stored.event,
            },
            None => WireEvent {
                seq: None,
                at: now_ms(),
                event,
            },
        };
        self.broadcast_locked(
            inner,
            session_id,
            Frame::Events {
                events: vec![wire],
            },
        );
    }

    fn load_snapshot_events(&self, session_id: SessionId) -> Result<Vec<StoredEvent>, String> {
        let mut events = self.load_stored_rows_blocking(session_id)?;
        if !events.is_empty() {
            return Ok(events);
        }
        let fallback = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.sessions.get(&session_id).and_then(|session| {
                session
                    .provider_session_id
                    .as_ref()
                    .map(|id| (session.provider, id.clone(), session.cwd.clone()))
            })
        };
        let Some((provider, transcript_id, cwd)) = fallback else {
            return Ok(events);
        };
        let transcript = load_provider_transcript(provider, &transcript_id, &cwd);
        if transcript.is_empty() {
            return Ok(events);
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::AppendEvents {
            session_id,
            events: transcript,
            reply: Some(reply_tx),
        });
        events = reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())?
            .into_iter()
            .flatten()
            .collect();
        Ok(events)
    }

    fn load_stored_rows_blocking(&self, session_id: SessionId) -> Result<Vec<StoredEvent>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::LoadStored {
            session_id,
            reply: reply_tx,
        });
        reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())
    }

    fn load_stored_blocking(&self, session_id: SessionId) -> Result<Vec<SessionEvent>, String> {
        Ok(self
            .load_stored_rows_blocking(session_id)?
            .into_iter()
            .map(|row| row.event)
            .collect())
    }
}

impl Drop for ChatSessions {
    fn drop(&mut self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (_, running) in inner.drivers.drain() {
            let _ = running.driver.shutdown();
        }
    }
}

pub(crate) fn provider_agent(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::Antigravity => "antigravity",
    }
}

fn real_driver_start(
    provider: Provider,
    account: Option<&str>,
    mut request: StartRequest,
) -> Result<DriverSession, DriverError> {
    let mut merged: Vec<(OsString, OsString)> = crate::accounts::provider_env(provider_agent(provider), account)
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect();
    for (key, value) in request.env {
        if let Some(existing) = merged.iter_mut().find(|(name, _)| *name == key) {
            existing.1 = value;
        } else {
            merged.push((key, value));
        }
    }
    let login_path = crate::orch::cli_env::cli_path().map(OsString::from);
    if let Some(path) = &login_path {
        if !merged.iter().any(|(key, _)| key.eq_ignore_ascii_case("PATH")) {
            merged.push((OsString::from("PATH"), path.clone()));
        }
    }
    request.env = merged;
    match provider {
        Provider::Claude => ClaudeDriver.start(request),
        Provider::Codex => codex_driver(login_path.as_deref()).start(request),
        Provider::Antigravity => AcpDriver::antigravity().start(request),
    }
}

fn codex_driver(login_path: Option<&std::ffi::OsStr>) -> CodexDriver {
    let resolved = login_path.and_then(|path| chat_process::resolve_program_in("codex", path));
    match resolved {
        Some(program) => CodexDriver::with_program(program.to_string_lossy()),
        None => CodexDriver::new(),
    }
}

fn load_provider_transcript(provider: Provider, transcript_id: &str, cwd: &Path) -> Vec<SessionEvent> {
    match provider {
        Provider::Claude => driver_claude::load_history_events(transcript_id, Some(cwd)),
        Provider::Codex => driver_codex::load_history_events(transcript_id),
        Provider::Antigravity => Vec::new(),
    }
}

fn is_persisted_event(event: &SessionEvent) -> bool {
    !matches!(
        event,
        SessionEvent::AssistantTextDelta { .. } | SessionEvent::ToolOutputDelta { .. }
    )
}

fn strip_user_handoff(event: &mut SessionEvent) {
    if let SessionEvent::UserMessage { text, .. } = event {
        let stripped = strip_handoff(text);
        if stripped.len() != text.len() {
            *text = stripped.to_string();
        }
    }
}

struct DeltaCoalescer {
    pending: Vec<SessionEvent>,
}

impl DeltaCoalescer {
    fn new() -> Self {
        Self { pending: Vec::new() }
    }

    fn push(&mut self, event: SessionEvent) -> Vec<SessionEvent> {
        if matches!(
            event,
            SessionEvent::AssistantTextDelta { .. } | SessionEvent::ToolOutputDelta { .. }
        ) {
            if !Self::merge_last_delta(&mut self.pending, &event) {
                self.pending.push(event);
            }
            return Vec::new();
        }
        let mut flushed = std::mem::take(&mut self.pending);
        flushed.push(event);
        flushed
    }

    fn flush(&mut self) -> Vec<SessionEvent> {
        std::mem::take(&mut self.pending)
    }

    fn merge_last_delta(pending: &mut Vec<SessionEvent>, event: &SessionEvent) -> bool {
        let Some(last) = pending.last_mut() else {
            return false;
        };
        match (last, event) {
            (
                SessionEvent::AssistantTextDelta { message_id: last_id, text: last_text },
                SessionEvent::AssistantTextDelta { message_id, text },
            ) if last_id == message_id => {
                last_text.push_str(text);
                true
            }
            (
                SessionEvent::ToolOutputDelta { call_id: last_id, text: last_text },
                SessionEvent::ToolOutputDelta { call_id, text },
            ) if last_id == call_id => {
                last_text.push_str(text);
                true
            }
            _ => false,
        }
    }
}

fn select_replay_events(events: Vec<StoredEvent>, after_seq: Option<u64>) -> (Vec<StoredEvent>, bool) {
    let Some(after) = after_seq else {
        return (events, true);
    };
    let latest = events.iter().map(|event| event.seq).max().unwrap_or(0);
    let gap = events.iter().filter(|event| event.seq > after).count();
    if after > latest || gap > MAX_REPLAY_GAP {
        return (events, true);
    }
    (
        events.into_iter().filter(|event| event.seq > after).collect(),
        false,
    )
}

fn send_flush(
    session_id: SessionId,
    store_tx: &Sender<StoreCommand>,
    batch_tx: &tokio::sync::mpsc::Sender<(Vec<SessionEvent>, Option<Vec<Option<StoredEvent>>>)>,
    batch: Vec<SessionEvent>,
) -> bool {
    let deltas = batch
        .iter()
        .filter(|event| !is_persisted_event(event))
        .cloned()
        .collect::<Vec<SessionEvent>>();
    let persisted = batch
        .iter()
        .filter(|event| is_persisted_event(event))
        .cloned()
        .collect::<Vec<SessionEvent>>();
    if !deltas.is_empty() && batch_tx.blocking_send((deltas, None)).is_err() {
        return false;
    }
    if persisted.is_empty() {
        return true;
    }
    let (reply_tx, reply_rx) = mpsc::channel();
    let rows = match store_tx.send(StoreCommand::AppendEvents {
        session_id,
        events: persisted.clone(),
        reply: Some(reply_tx),
    }) {
        Ok(()) => reply_rx.recv().ok().and_then(|result| result.ok()),
        Err(error) => {
            eprintln!("panorama: failed to queue session events for {session_id}: {error}");
            None
        }
    };
    batch_tx.blocking_send((persisted, rows)).is_ok()
}

fn pump_driver_events(args: PumpArgs) {
    let PumpArgs {
        session_id,
        events_rx,
        store_tx,
        batch_tx,
        drain_tx,
    } = args;
    let mut coalescer = DeltaCoalescer::new();
    let mut disconnected = false;
    while !disconnected {
        let mut first = match events_rx.recv() {
            Ok(event) => event,
            Err(_) => break,
        };
        strip_user_handoff(&mut first);
        let mut ready = coalescer.push(first);
        if ready.is_empty() {
            let deadline = Instant::now() + COALESCE_WINDOW;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match events_rx.recv_timeout(deadline - now) {
                    Ok(mut event) => {
                        strip_user_handoff(&mut event);
                        ready.extend(coalescer.push(event));
                        if !ready.is_empty() {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        ready.extend(coalescer.flush());
        if ready.is_empty() {
            continue;
        }
        if !send_flush(session_id, &store_tx, &batch_tx, ready) {
            break;
        }
    }
    let _ = drain_tx.send(());
}

fn spawn_store_worker(mut store: EventStore) -> Sender<StoreCommand> {
    let (tx, rx) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("panorama-session-store".to_string())
        .spawn(move || {
            while let Ok(command) = rx.recv() {
                match command {
                    StoreCommand::CreateSession(session) => {
                        if let Err(error) = store.create_session(&session) {
                            eprintln!(
                                "panorama: failed to create session {}: {error}",
                                session.id
                            );
                        }
                    }
                    StoreCommand::UpdateSession(session) => {
                        if let Err(error) = store.update_session(&session) {
                            eprintln!(
                                "panorama: failed to update session {}: {error}",
                                session.id
                            );
                        }
                    }
                    StoreCommand::AppendEvents {
                        session_id,
                        events,
                        reply,
                    } => {
                        let result = store.append_events(session_id, &events);
                        if let Some(reply) = reply {
                            let _ = reply.send(result);
                        } else if let Err(error) = &result {
                            eprintln!(
                                "panorama: failed to append events for session {session_id}: {error}"
                            );
                        }
                    }
                    StoreCommand::LoadStored { session_id, reply } => {
                        let result = store.load_stored_events(session_id);
                        let _ = reply.send(result);
                    }
                    StoreCommand::TruncateEvents {
                        session_id,
                        from_seq,
                        reply,
                    } => {
                        let result = store.truncate_events(session_id, from_seq);
                        if let Some(reply) = reply {
                            let _ = reply.send(result);
                        } else if let Err(error) = &result {
                            eprintln!(
                                "panorama: failed to truncate events for session {session_id}: {error}"
                            );
                        }
                    }
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("panorama: failed to spawn session store worker: {error}");
    }
    tx
}

fn apply_session_event(session: &mut Session, event: &SessionEvent) -> EventTransition {
    let mut transition = EventTransition::default();
    match event {
        SessionEvent::SessionStarted {
            provider_session_id,
            model,
        } => {
            if session.provider_session_id.as_deref() != Some(provider_session_id.as_str()) {
                session.provider_session_id = Some(provider_session_id.clone());
                transition.metadata_changed = true;
                transition.native_session_bound = Some(provider_session_id.clone());
            }
            if let Some(model) = model {
                if session.model.as_deref() != Some(model.as_str()) {
                    session.model = Some(model.clone());
                    transition.metadata_changed = true;
                }
            }
        }
        SessionEvent::UserMessage { text, .. } => {
            if session.title.is_empty() {
                let title = truncate_title(text);
                if !title.is_empty() {
                    session.title = title;
                    transition.title_changed = true;
                    transition.metadata_changed = true;
                }
            }
        }
        SessionEvent::TurnStarted => {
            set_status(session, SessionStatus::Running, &mut transition);
        }
        SessionEvent::TurnCompleted { cost_usd, .. } => {
            transition.cost_usd = *cost_usd;
            set_status(session, SessionStatus::Idle, &mut transition);
        }
        SessionEvent::TurnInterrupted => {
            set_status(session, SessionStatus::Idle, &mut transition);
        }
        SessionEvent::PermissionRequested { .. } => {
            set_status(session, SessionStatus::AwaitingPermission, &mut transition);
        }
        SessionEvent::PermissionResolved { .. } => {
            set_status(session, SessionStatus::Running, &mut transition);
        }
        SessionEvent::Exited { .. } => {
            set_status(session, SessionStatus::Exited, &mut transition);
        }
        SessionEvent::Error { message, .. } => {
            transition.error_message = Some(message.clone());
        }
        SessionEvent::CommandsAvailable { commands } => {
            session.commands.clone_from(commands);
            transition.metadata_changed = true;
        }
        SessionEvent::ContextUsage {
            used_tokens,
            window_tokens,
        } => {
            session.context = Some(ContextUsageInfo {
                used_tokens: *used_tokens,
                window_tokens: *window_tokens,
            });
            transition.metadata_changed = true;
        }
        SessionEvent::SubagentsChanged { subagents } => {
            session.subagents.clone_from(subagents);
            transition.metadata_changed = true;
        }
        SessionEvent::ShellsChanged { shells } => {
            session.shells.clone_from(shells);
            transition.metadata_changed = true;
        }
        SessionEvent::AssistantTextDelta { .. }
        | SessionEvent::AssistantMessage { .. }
        | SessionEvent::Reasoning { .. }
        | SessionEvent::ToolCall { .. }
        | SessionEvent::ToolOutputDelta { .. }
        | SessionEvent::ToolResult { .. }
        | SessionEvent::RateLimit { .. }
        | SessionEvent::SubagentEvent { .. }
        | SessionEvent::TodoList { .. }
        | SessionEvent::ProposedPlan { .. }
        | SessionEvent::Compacted { .. }
        | SessionEvent::Notice { .. }
        | SessionEvent::Checkpoint { .. }
        | SessionEvent::QuestionRequested { .. }
        | SessionEvent::QuestionResolved { .. } => {}
    }
    transition
}

fn set_status(session: &mut Session, next: SessionStatus, transition: &mut EventTransition) {
    if session.status == next {
        return;
    }
    session.status = next;
    transition.status_changed = true;
    transition.metadata_changed = true;
}

fn truncate_title(text: &str) -> String {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let count = first_line.chars().count();
    if count <= MAX_TITLE_CHARS {
        return first_line.to_string();
    }
    let truncated: String = first_line.chars().take(MAX_TITLE_CHARS - 3).collect();
    format!("{}...", truncated.trim_end())
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

// Maps a user-message cut to the provider thread's own turn index. Messages
// sent while a turn is open were steered into it and own no provider turn, and
// earlier threads (handoffs) do not count; None means no exact native target.
fn native_turn_index(rows: &[StoredEvent], cut_seq: u64, thread_id: Option<&str>) -> Option<usize> {
    let thread_id = thread_id?;
    let started = rows.iter().position(|row| {
        matches!(&row.event, SessionEvent::SessionStarted { provider_session_id, .. } if provider_session_id == thread_id)
    })?;
    let start = rows[..started]
        .iter()
        .rposition(|row| {
            matches!(
                row.event,
                SessionEvent::TurnCompleted { .. }
                    | SessionEvent::TurnInterrupted
                    | SessionEvent::Exited { .. }
                    | SessionEvent::SessionStarted { .. }
            )
        })
        .map_or(0, |index| index + 1);
    let mut turn_open = false;
    let mut openers = 0;
    for row in &rows[start..] {
        match &row.event {
            SessionEvent::UserMessage { .. } if row.seq == cut_seq => {
                return (!turn_open).then_some(openers);
            }
            SessionEvent::UserMessage { .. } if !turn_open => openers += 1,
            SessionEvent::TurnStarted => turn_open = true,
            SessionEvent::TurnCompleted { .. }
            | SessionEvent::TurnInterrupted
            | SessionEvent::Exited { .. }
            | SessionEvent::SessionStarted { .. } => turn_open = false,
            _ => {}
        }
    }
    None
}

fn queued_prompts(inner: &State, session_id: SessionId) -> Vec<QueuedPrompt> {
    inner
        .turn_queue
        .get(&session_id)
        .map(|queued| queued.iter().map(QueuedTurn::prompt).collect())
        .unwrap_or_default()
}

fn queue_remove_item(inner: &mut State, session_id: SessionId, id: &str) -> bool {
    let Some(queued) = inner.turn_queue.get_mut(&session_id) else {
        return false;
    };
    let before = queued.len();
    queued.retain(|item| item.id != id);
    queued.len() != before
}

fn queue_edit_item(inner: &mut State, session_id: SessionId, id: &str, text: &str) -> bool {
    let Some(queued) = inner.turn_queue.get_mut(&session_id) else {
        return false;
    };
    let Some(item) = queued.iter_mut().find(|item| item.id == id) else {
        return false;
    };
    item.request.text = text.to_string();
    true
}

fn queue_take_item(inner: &mut State, session_id: SessionId, id: &str) -> Option<TurnRequest> {
    let queued = inner.turn_queue.get_mut(&session_id)?;
    let position = queued.iter().position(|item| item.id == id)?;
    Some(queued.remove(position).request)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_delta(message_id: &str, text: &str) -> SessionEvent {
        SessionEvent::AssistantTextDelta {
            message_id: message_id.to_string(),
            text: text.to_string(),
        }
    }

    fn tool_delta(call_id: &str, text: &str) -> SessionEvent {
        SessionEvent::ToolOutputDelta {
            call_id: call_id.to_string(),
            text: text.to_string(),
        }
    }

    fn stored(seq: u64, event: SessionEvent) -> StoredEvent {
        StoredEvent { seq, at: 0, event }
    }

    #[test]
    fn coalescer_merges_consecutive_text_deltas_of_same_message() {
        let mut coalescer = DeltaCoalescer::new();
        assert!(coalescer.push(text_delta("m1", "he")).is_empty());
        assert!(coalescer.push(text_delta("m1", "llo")).is_empty());
        assert_eq!(coalescer.flush(), vec![text_delta("m1", "hello")]);
        assert!(coalescer.flush().is_empty());
    }

    #[test]
    fn coalescer_keeps_text_deltas_of_different_messages_separate() {
        let mut coalescer = DeltaCoalescer::new();
        coalescer.push(text_delta("m1", "a"));
        coalescer.push(text_delta("m2", "b"));
        assert_eq!(
            coalescer.flush(),
            vec![text_delta("m1", "a"), text_delta("m2", "b")]
        );
    }

    #[test]
    fn coalescer_merges_tool_output_deltas_per_call_id() {
        let mut coalescer = DeltaCoalescer::new();
        coalescer.push(tool_delta("c1", "ab"));
        coalescer.push(tool_delta("c1", "cd"));
        coalescer.push(tool_delta("c2", "ef"));
        assert_eq!(
            coalescer.flush(),
            vec![tool_delta("c1", "abcd"), tool_delta("c2", "ef")]
        );
    }

    #[test]
    fn coalescer_flushes_pending_deltas_before_a_non_delta_event() {
        let mut coalescer = DeltaCoalescer::new();
        coalescer.push(text_delta("m1", "he"));
        coalescer.push(text_delta("m1", "llo"));
        let flushed = coalescer.push(SessionEvent::AssistantMessage {
            message_id: "m1".to_string(),
            text: "hello".to_string(),
        });
        assert_eq!(
            flushed,
            vec![
                text_delta("m1", "hello"),
                SessionEvent::AssistantMessage {
                    message_id: "m1".to_string(),
                    text: "hello".to_string(),
                }
            ]
        );
        assert!(coalescer.flush().is_empty());
    }

    #[test]
    fn coalescer_passes_non_delta_events_through_without_pending_deltas() {
        let mut coalescer = DeltaCoalescer::new();
        let flushed = coalescer.push(SessionEvent::TurnStarted);
        assert_eq!(flushed, vec![SessionEvent::TurnStarted]);
        assert!(coalescer.flush().is_empty());
    }

    #[test]
    fn replay_without_cursor_returns_full_snapshot() {
        let events = vec![stored(1, SessionEvent::TurnStarted)];
        let (selected, full) = select_replay_events(events.clone(), None);
        assert!(full);
        assert_eq!(selected.len(), 1);
    }

    #[test]
    fn replay_with_cursor_returns_only_the_gap() {
        let events = (1..=5)
            .map(|seq| stored(seq, SessionEvent::TurnStarted))
            .collect::<Vec<StoredEvent>>();
        let (selected, full) = select_replay_events(events, Some(3));
        assert!(!full);
        assert_eq!(
            selected.iter().map(|event| event.seq).collect::<Vec<u64>>(),
            vec![4, 5]
        );
    }

    #[test]
    fn replay_gap_at_the_limit_is_replayed() {
        let events = (1..=(MAX_REPLAY_GAP as u64 + 1))
            .map(|seq| stored(seq, SessionEvent::TurnStarted))
            .collect::<Vec<StoredEvent>>();
        let (selected, full) = select_replay_events(events, Some(1));
        assert!(!full);
        assert_eq!(selected.len(), MAX_REPLAY_GAP);
    }

    #[test]
    fn replay_cursor_ahead_of_the_log_returns_full_snapshot() {
        let events = (1..=3)
            .map(|seq| stored(seq, SessionEvent::TurnStarted))
            .collect::<Vec<StoredEvent>>();
        let (selected, full) = select_replay_events(events, Some(10));
        assert!(full);
        assert_eq!(selected.len(), 3);
    }

    #[test]
    fn replay_cursor_on_an_empty_fresh_session_is_an_empty_gap() {
        let (selected, full) = select_replay_events(Vec::new(), Some(0));
        assert!(!full);
        assert!(selected.is_empty());
    }

    #[test]
    fn replay_falls_back_to_full_snapshot_when_gap_exceeds_the_limit() {
        let events = (1..=(MAX_REPLAY_GAP as u64 + 2))
            .map(|seq| stored(seq, SessionEvent::TurnStarted))
            .collect::<Vec<StoredEvent>>();
        let (selected, full) = select_replay_events(events, Some(0));
        assert!(full);
        assert_eq!(selected.len(), MAX_REPLAY_GAP + 2);
    }

    use chat_session::DriverCommand;

    fn session_stub(id: SessionId, status: SessionStatus) -> Session {
        Session {
            id,
            provider: Provider::Claude,
            cwd: std::env::temp_dir(),
            title: String::new(),
            provider_session_id: None,
            model: None,
            account: None,
            effort: None,
            permission_mode: None,
            parked_threads: Vec::new(),
            fast: false,
            commands: Vec::new(),
            context: None,
            subagents: Vec::new(),
            shells: Vec::new(),
            created_at: 0,
            status,
        }
    }

    fn turn_request(text: &str) -> TurnRequest {
        TurnRequest {
            text: text.to_string(),
            images: Vec::new(),
            provider: Provider::Claude,
            account: None,
            selection: TurnSelection {
                model: None,
                effort: None,
                permission_mode: PermissionMode::Ask,
                fast: false,
            },
        }
    }

    fn empty_state(session_id: SessionId) -> State {
        let mut sessions = HashMap::new();
        sessions.insert(session_id, session_stub(session_id, SessionStatus::Idle));
        State {
            sessions,
            drivers: HashMap::new(),
            channels: HashMap::new(),
            in_flight: HashMap::new(),
            turn_queue: HashMap::new(),
            pending_inputs: HashMap::new(),
            seed_contexts: HashMap::new(),
            next_transition: 1,
            next_generation: 1,
            next_queue_id: 1,
            open_checkpoints: HashMap::new(),
        }
    }

    fn temp_data_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("panorama-chat-{tag}-{stamp}"))
    }

    #[test]
    fn queue_edit_remove_and_take_work_on_queued_items() {
        let id = SessionId::new();
        let mut inner = empty_state(id);
        inner.turn_queue.entry(id).or_default().push(QueuedTurn {
            id: "q1".to_string(),
            request: turn_request("one"),
        });
        inner.turn_queue.entry(id).or_default().push(QueuedTurn {
            id: "q2".to_string(),
            request: turn_request("two"),
        });
        assert!(queue_edit_item(&mut inner, id, "q1", "edited one"));
        assert_eq!(queued_prompts(&inner, id)[0].text, "edited one");
        assert!(!queue_edit_item(&mut inner, id, "q9", "nope"));
        assert!(queue_remove_item(&mut inner, id, "q1"));
        assert!(!queue_remove_item(&mut inner, id, "q1"));
        assert_eq!(queued_prompts(&inner, id)[0].text, "two");
        let taken = queue_take_item(&mut inner, id, "q2");
        assert_eq!(taken.map(|request| request.text).as_deref(), Some("two"));
        assert!(queue_take_item(&mut inner, id, "q2").is_none());
    }

    fn running_manager(tag: &str, status: SessionStatus) -> (Arc<ChatSessions>, SessionId, Receiver<DriverCommand>) {
        let dir = temp_data_dir(tag);
        let mgr = ChatSessions::open_with_starter(
            dir.clone(),
            Arc::new(|_, _, _| Err(DriverError::Unavailable("unused".into()))),
        )
        .unwrap();
        let id = SessionId::new();
        let (command_tx, command_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        let (drain_tx, drain_rx) = mpsc::channel();
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.sessions.insert(id, session_stub(id, status));
            inner.drivers.insert(
                id,
                RunningDriver {
                    generation: 1,
                    driver: DriverSession::new(events_rx, command_tx),
                    last_error: None,
                    drain_rx,
                },
            );
            drop(events_tx);
            drop(drain_tx);
        }
        (mgr, id, command_rx)
    }

    #[test]
    fn steer_routes_to_the_running_driver() {
        let (mgr, id, command_rx) = running_manager("steer", SessionStatus::Running);
        mgr.steer(id, "steered mid turn".to_string(), Vec::new())
            .unwrap();
        let command = command_rx.recv().unwrap();
        assert!(matches!(command, DriverCommand::Steer(input) if input.text == "steered mid turn"));
    }

    #[test]
    fn steer_queued_promotes_a_queued_prompt_to_the_running_turn() {
        let (mgr, id, command_rx) = running_manager("steer-queued", SessionStatus::Running);
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.turn_queue.entry(id).or_default().push(QueuedTurn {
                id: "q7".to_string(),
                request: turn_request("queued text"),
            });
        }
        mgr.steer_queued(id, "q7".to_string()).unwrap();
        let command = command_rx.recv().unwrap();
        assert!(matches!(command, DriverCommand::Steer(input) if input.text == "queued text"));
        let inner = mgr.inner.lock().unwrap();
        assert!(inner.turn_queue.get(&id).map_or(true, Vec::is_empty));
    }

    #[test]
    fn queue_frames_carry_ids_and_text() {
        let id = SessionId::new();
        let inner = empty_state(id);
        let queue = {
            let mut inner = inner;
            inner.turn_queue.entry(id).or_default().push(QueuedTurn {
                id: "q3".to_string(),
                request: turn_request("pending text"),
            });
            inner.turn_queue.entry(id).or_default().push(QueuedTurn {
                id: "q4".to_string(),
                request: turn_request("other text"),
            });
            queued_prompts(&inner, id)
        };
        assert_eq!(
            queue.iter().map(|item| (item.id.as_str(), item.text.as_str())).collect::<Vec<_>>(),
            vec![("q3", "pending text"), ("q4", "other text")]
        );
    }

    #[tokio::test]
    async fn steer_without_a_running_turn_starts_a_normal_send() {
        let dir = temp_data_dir("steer-idle");
        let recorded: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = recorded.clone();
        let starter: DriverStarter = Arc::new(move |_: Provider, _: Option<&str>, _: StartRequest| {
            let (events_tx, events_rx) = mpsc::channel();
            let (command_tx, command_rx) = mpsc::channel();
            let recorder = recorder.clone();
            thread::spawn(move || {
                while let Ok(command) = command_rx.recv() {
                    match command {
                        DriverCommand::Send(input) => {
                            recorder.lock().unwrap().push(format!("send:{}", input.text));
                            let _ = events_tx.send(SessionEvent::TurnStarted);
                            let _ = events_tx.send(SessionEvent::TurnCompleted {
                                usage: None,
                                cost_usd: None,
                            });
                        }
                        DriverCommand::Steer(input) => {
                            recorder.lock().unwrap().push(format!("steer:{}", input.text));
                        }
                        DriverCommand::Shutdown => break,
                        _ => {}
                    }
                }
            });
            Ok(DriverSession::new(events_rx, command_tx))
        });
        let mgr = ChatSessions::open_with_starter(dir.clone(), starter).unwrap();
        let outcome = mgr
            .open(OpenRequest {
                session_id: None,
                cwd: dir.join("cwd"),
                selection: Some(AgentSelection {
                    provider: Provider::Claude,
                    account: None,
                    model: None,
                    effort: None,
                    permission_mode: PermissionMode::Ask,
                    fast: false,
                }),
                resume: None,
                after_seq: None,
            })
            .unwrap();
        let id = outcome.session.id;
        mgr.steer(id, "steered".to_string(), Vec::new()).unwrap();
        for _ in 0..400 {
            if recorded.lock().unwrap().iter().any(|entry| entry == "send:steered") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(recorded.lock().unwrap().iter().any(|entry| entry == "send:steered"));
    }

    #[test]
    fn native_turn_index_skips_steers_and_earlier_threads() {
        let user = |text: &str| SessionEvent::UserMessage { text: text.into(), images: vec![] };
        let started = |id: &str| SessionEvent::SessionStarted { provider_session_id: id.into(), model: None };
        let done = || SessionEvent::TurnCompleted { usage: None, cost_usd: None };
        let rows: Vec<StoredEvent> = [
            started("claude-1"),
            user("claude turn"),
            SessionEvent::TurnStarted,
            done(),
            user("first codex"),
            started("thread-1"),
            SessionEvent::TurnStarted,
            user("steered"),
            done(),
            user("second codex"),
            SessionEvent::TurnStarted,
            done(),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, event)| stored(index as u64 + 1, event))
        .collect();
        assert_eq!(native_turn_index(&rows, 5, Some("thread-1")), Some(0));
        assert_eq!(native_turn_index(&rows, 8, Some("thread-1")), None);
        assert_eq!(native_turn_index(&rows, 10, Some("thread-1")), Some(1));
        assert_eq!(native_turn_index(&rows, 2, Some("thread-1")), None);
        assert_eq!(native_turn_index(&rows, 10, None), None);
    }
}