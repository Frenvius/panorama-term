use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chat_session::{
    AgentSelection, CommitCursor, ContextUsageInfo, ConversationState, DriverError, DriverSession,
    EventStore, ForkSpec, HANDOFF_TOKEN_BUDGET, McpAction, ParkedThread, PermissionDecision, PermissionMode,
    Provider, RequestedTurn, SearchHit, Session, SessionEvent, SessionId, SessionStatus,
    StartRequest, StoredEvent, StoreError, Transition, TurnRequest, TurnSelection, UserInput,
    build_handoff, decide_transition, strip_handoff, with_handoff,
};
use chat_session::relay::Reattached;
use driver_codex::CodexDriver;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::chat_sessions::checkpoint::{self, CheckpointPhase, TurnStats};
use crate::chat_sessions::queue_file::QueueFile;
use crate::chat_sessions::{idle_compact, relays};
use crate::linked_notes_context;

const CHANNEL_CAPACITY: usize = 256;
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const UNWATCHED_GRACE: Duration = Duration::from_secs(30);
const FILE_JOB_POLL: Duration = Duration::from_millis(20);
const FILES_BUSY: &str = "Still saving this chat's file checkpoint. Try again in a moment.";
const MAX_TITLE_CHARS: usize = 48;
const COALESCE_WINDOW: Duration = Duration::from_millis(50);
const MAX_REPLAY_GAP: usize = 2000;

const NOTES_CONTEXT_MARKER: &str = "[Session notes]";
const NOTES_CONTEXT_SEPARATOR: &str = "\n\nUser message:\n";

fn wrap_notes_context(ctx: &str) -> String {
    format!("{NOTES_CONTEXT_MARKER}\n{ctx}")
}

fn strip_notes_context(text: &str) -> &str {
    if !text.starts_with(NOTES_CONTEXT_MARKER) {
        return text;
    }
    text.split_once(NOTES_CONTEXT_SEPARATOR).map_or(text, |(_, user_text)| user_text)
}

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

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum QueuedItem {
    Turn(TurnRequest),
    Compact,
}

#[derive(Serialize, Deserialize)]
pub(super) struct QueuedTurn {
    id: String,
    item: QueuedItem,
}

impl QueuedTurn {
    fn number(&self) -> Option<u64> {
        self.id.strip_prefix('q')?.parse().ok()
    }

    fn prompt(&self) -> QueuedPrompt {
        match &self.item {
            QueuedItem::Turn(request) => QueuedPrompt {
                id: self.id.clone(),
                text: request.text.clone(),
                images: request
                    .images
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
            },
            QueuedItem::Compact => QueuedPrompt {
                id: self.id.clone(),
                text: "/compact".to_string(),
                images: Vec::new(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Frame {
    Snapshot {
        session: Session,
        events: Vec<WireEvent>,
        queued: usize,
        queue: Vec<QueuedPrompt>,
        full: bool,
    },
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
        images: Vec<String>,
    },
    Forked {
        #[serde(rename = "sessionId")]
        session_id: String,
    },
    #[serde(rename = "new_chat")]
    NewChat {
        #[serde(rename = "sessionId")]
        session_id: String,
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
    pub tile_id: Option<String>,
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
    CountUserMessages {
        session_id: SessionId,
        reply: Sender<Result<usize, StoreError>>,
    },
    HasCheckpoint {
        session_id: SessionId,
        turn: usize,
        reply: Sender<Result<bool, StoreError>>,
    },
    TruncateEvents {
        session_id: SessionId,
        from_seq: u64,
        reply: Option<Sender<Result<u64, StoreError>>>,
    },
    DeleteSession {
        session_id: SessionId,
        reply: Option<Sender<Result<(), StoreError>>>,
    },
    Search {
        query: String,
        cwd: Option<String>,
        limit: usize,
        reply: Sender<Result<Vec<SearchHit>, StoreError>>,
    },
}

enum PendingItem {
    Send(UserInput),
    Compact,
}

struct RunningDriver {
    generation: u64,
    driver: DriverSession,
    last_error: Option<String>,
    drain_rx: Receiver<()>,
    // A prompt was handed to the driver and its turn has not started yet.
    awaiting_turn: bool,
}

struct PumpArgs {
    session_id: SessionId,
    events_rx: Receiver<SessionEvent>,
    store_tx: Sender<StoreCommand>,
    batch_tx: EventBatchSender,
    drain_tx: Sender<()>,
    commit_cursor: Option<CommitCursor>,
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

// Git work on a session's folder. It runs without the manager lock, which every chat shares; the
// session counts as busy until it ends, so its next prompt cannot change the files being recorded.
struct FileJob {
    id: u64,
    held_input: Option<UserInput>,
    interrupted: bool,
    // A queue flush was asked for meanwhile and is owed once the job ends.
    flush_owed: bool,
}

struct State {
    sessions: HashMap<SessionId, Session>,
    drivers: HashMap<SessionId, RunningDriver>,
    channels: HashMap<SessionId, broadcast::Sender<Frame>>,
    in_flight: HashMap<SessionId, u64>,
    turn_queue: HashMap<SessionId, Vec<QueuedTurn>>,
    pending_inputs: HashMap<SessionId, Vec<PendingItem>>,
    seed_contexts: HashMap<SessionId, String>,
    fork_targets: HashMap<SessionId, ForkSpec>,
    idle_generations: HashMap<SessionId, (u64, Instant)>,
    next_transition: u64,
    next_generation: u64,
    next_queue_id: u64,
    next_idle_generation: u64,
    open_checkpoints: HashMap<SessionId, usize>,
    file_jobs: HashMap<SessionId, FileJob>,
    // Keeps the git work of one session in order, including captures that do not hold the session.
    file_gates: HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>,
    next_file_job: u64,
    tile_ids: HashMap<SessionId, String>,
    last_notes_contexts: HashMap<SessionId, String>,
    // Drivers started before a change they can only pick up by restarting.
    stale_drivers: HashSet<SessionId>,
    // A provider picked for the next message; the session keeps its own until the handoff runs.
    next_selections: HashMap<SessionId, AgentSelection>,
}

pub struct ChatSessions {
    inner: Mutex<State>,
    store_tx: Sender<StoreCommand>,
    starter: DriverStarter,
    activity: Mutex<HashMap<SessionId, i64>>,
    asking: Mutex<HashSet<SessionId>>,
    answered: Mutex<HashSet<SessionId>>,
    queue_file: Mutex<QueueFile>,
}

impl ChatSessions {
    pub fn open_at(data_dir: PathBuf) -> Result<Arc<Self>, String> {
        Self::open_with_starter(data_dir, Arc::new(real_driver_start))
    }

    pub fn open_with_starter(data_dir: PathBuf, starter: DriverStarter) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(&data_dir).map_err(|error| format!("create data dir: {error}"))?;
        let store = EventStore::open(&data_dir.join("sessions.db")).map_err(|e| e.to_string())?;
        let sessions = store.list_sessions().map_err(|e| e.to_string())?;
        let activity = store.last_interaction_times().map_err(|e| e.to_string())?.into_iter().collect();
        let store_tx = spawn_store_worker(store);
        let sessions: HashMap<SessionId, Session> =
            sessions.into_iter().map(|session| (session.id, session)).collect();
        let (queue_file, mut turn_queue) = QueueFile::open(data_dir.join("chat-queue.json"));
        turn_queue.retain(|id, _| sessions.contains_key(id));
        let last_queue_id = turn_queue.values().flatten().filter_map(QueuedTurn::number).max().unwrap_or(0);
        let state = State {
            sessions,
            drivers: HashMap::new(),
            channels: HashMap::new(),
            in_flight: HashMap::new(),
            turn_queue,
            pending_inputs: HashMap::new(),
            seed_contexts: HashMap::new(),
            fork_targets: HashMap::new(),
            idle_generations: HashMap::new(),
            next_transition: 1,
            next_generation: 1,
            next_queue_id: last_queue_id + 1,
            next_idle_generation: 1,
            open_checkpoints: HashMap::new(),
            file_jobs: HashMap::new(),
            file_gates: HashMap::new(),
            next_file_job: 1,
            tile_ids: HashMap::new(),
            last_notes_contexts: HashMap::new(),
            stale_drivers: HashSet::new(),
            next_selections: HashMap::new(),
        };
        Ok(Arc::new(Self {
            inner: Mutex::new(state),
            store_tx,
            starter,
            activity: Mutex::new(activity),
            asking: Mutex::new(HashSet::new()),
            answered: Mutex::new(HashSet::new()),
            queue_file: Mutex::new(queue_file),
        }))
    }

    pub fn open(self: &Arc<Self>, request: OpenRequest) -> Result<OpenOutcome, String> {
        let after_seq = request.after_seq;
        let resumed_title = match (&request.session_id, &request.resume) {
            (None, Some((provider, id))) => provider_history_title(*provider, id, &request.cwd)
                .map(|title| truncate_title(&title))
                .unwrap_or_default(),
            _ => String::new(),
        };
        let (session_id, sender, reconcile_info) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let requested_id = request
                .session_id
                .or_else(|| request.resume.as_ref().and_then(|(provider, id)| live_session_for(&inner, *provider, id)));
            let (session_id, reconcile_info) = match requested_id {
                Some(id) => {
                    let session = inner
                        .sessions
                        .get(&id)
                        .cloned()
                        .ok_or_else(|| format!("session not found: {id}"))?;
                    let stale = matches!(
                        session.status,
                        SessionStatus::Running | SessionStatus::AwaitingPermission
                    ) && !inner.drivers.contains_key(&id)
                        && !inner.in_flight.contains_key(&id);
                    let reconcile_info: Option<(Provider, Option<String>, PathBuf)> = if stale {
                        let info = Some((session.provider, session.provider_session_id.clone(), session.cwd.clone()));
                        let mut session = session;
                        session.status = SessionStatus::Idle;
                        self.send_store(StoreCommand::UpdateSession(session.clone()));
                        inner.sessions.insert(id, session.clone());
                        self.broadcast_session_locked(&inner, id);
                        info
                    } else {
                        None
                    };
                    (id, reconcile_info)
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
                        title: resumed_title,
                        provider_session_id: request.resume.map(|(_, id)| id),
                        model: selection.as_ref().and_then(|selection| selection.model.clone()),
                        account: selection.as_ref().and_then(AgentSelection::account_for_provider),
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
                        mcp_servers: Vec::new(),
                        created_at: unix_timestamp(),
                        status: SessionStatus::Idle,
                    };
                    let id = session.id;
                    inner.sessions.insert(id, session.clone());
                    self.send_store(StoreCommand::CreateSession(session));
                    (id, None)
                }
            };
            if let Some(tid) = request.tile_id {
                inner.tile_ids.insert(session_id, tid);
            }
            if reconcile_info.is_none() && warm_startable(&inner, session_id) {
                self.start_pending_driver(&mut inner, session_id, None);
            }
            let sender = inner
                .channels
                .entry(session_id)
                .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0)
                .clone();
            (session_id, sender, reconcile_info)
        };

        if let Some((provider, provider_session_id, cwd)) = reconcile_info {
            self.reconcile_stale_session(session_id, provider, provider_session_id.as_deref(), &cwd);
        }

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
        self.cancel_idle_timer(&mut inner, session_id);
        self.interrupt_locked(&mut inner, session_id);
        Ok(())
    }

    fn interrupt_locked(&self, inner: &mut State, session_id: SessionId) {
        if let Some(job) = inner.file_jobs.get_mut(&session_id).filter(|job| job.held_input.is_some()) {
            job.interrupted = true;
            return;
        }
        let Some(running) = inner.drivers.get_mut(&session_id) else {
            return;
        };
        if let Err(DriverError::Disconnected) = running.driver.interrupt() {
            inner.drivers.remove(&session_id);
            return;
        }
        running.awaiting_turn = false;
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
        let Some(item) = queue_take_item(&mut inner, session_id, &id) else {
            return Err(format!("queued prompt not found: {id}"));
        };
        self.broadcast_session_locked(&inner, session_id);
        match item {
            QueuedItem::Turn(request) => self.steer_input(&mut inner, session_id, request),
            QueuedItem::Compact => return Err("A queued compaction cannot be steered.".to_string()),
        }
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
        let Some(queued) = inner.turn_queue.get_mut(&session_id) else {
            return Err(format!("queued prompt not found: {id}"));
        };
        let Some(item) = queued.iter_mut().find(|item| item.id == id) else {
            return Err(format!("queued prompt not found: {id}"));
        };
        match &mut item.item {
            QueuedItem::Turn(request) => {
                request.text = text;
                self.broadcast_session_locked(&inner, session_id);
                Ok(())
            }
            QueuedItem::Compact => Err("A queued compaction cannot be edited.".to_string()),
        }
    }

    pub fn stop(self: &Arc<Self>, session_id: SessionId) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.cancel_idle_timer(&mut inner, session_id);
        inner.in_flight.remove(&session_id);
        inner.turn_queue.remove(&session_id);
        inner.pending_inputs.remove(&session_id);
        if prompt_held(&inner, session_id) {
            inner.file_jobs.remove(&session_id);
        }
        self.save_queue(&inner);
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
        let restores_files = matches!(target, RevertTarget::Files | RevertTarget::Both);
        self.wait_for_file_job(session_id);
        let (cwd, job) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            self.cancel_idle_timer(&mut inner, session_id);
            let session = inner
                .sessions
                .get(&session_id)
                .ok_or_else(|| format!("session not found: {session_id}"))?;
            let cwd = session.cwd.clone();
            if turn_running(&inner, session_id) || prompt_held(&inner, session_id) {
                return Err("Cannot revert while a turn is running.".to_string());
            }
            if inner.file_jobs.contains_key(&session_id) {
                return Err(FILES_BUSY.to_string());
            }
            (cwd, Self::begin_file_job(&mut inner, session_id, None))
        };
        let restored = match restores_files {
            true => self
                .ensure_turn_exists(session_id, turn)
                .and_then(|_| checkpoint::restore_files(&cwd, &session_id, turn)),
            false => Ok(()),
        };
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = Self::end_file_job(&mut inner, session_id, job) else {
            return Err(format!("session not found: {session_id}"));
        };
        let reverted = restored.and_then(|()| self.revert_locked(&mut inner, session_id, turn, target));
        if job.flush_owed {
            self.flush_queued_turns(&mut inner, session_id);
        }
        reverted
    }

    pub fn rewind_to_message(
        self: &Arc<Self>,
        session_id: SessionId,
        seq: u64,
        target: RevertTarget,
    ) -> Result<(String, Vec<String>), String> {
        let rows = self.load_stored_rows_blocking(session_id)?;
        let (turn, text, images) =
            prompt_at(&rows, seq).ok_or_else(|| "this message is no longer in the conversation".to_string())?;
        self.revert(session_id, turn, target)?;
        Ok((text, images))
    }

    pub fn take_back(self: &Arc<Self>, session_id: SessionId) -> Result<Option<(String, Vec<String>)>, String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.cancel_idle_timer(&mut inner, session_id);
        if prompt_held(&inner, session_id) {
            self.interrupt_locked(&mut inner, session_id);
            return Ok(None);
        }
        let rows = self.load_stored_rows_blocking(session_id)?;
        let Some(last_prompt) = rows
            .iter()
            .rposition(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
        else {
            self.interrupt_locked(&mut inner, session_id);
            return Ok(None);
        };
        let answered = turn_has_output(rows[last_prompt + 1..].iter().map(|row| &row.event));
        if answered || !queued_prompts(&inner, session_id).is_empty() {
            self.interrupt_locked(&mut inner, session_id);
            return Ok(None);
        }
        let taken = match &rows[last_prompt].event {
            SessionEvent::UserMessage { text, images } => (text.clone(), images.clone()),
            _ => (String::new(), Vec::new()),
        };
        let turn = rows[..last_prompt]
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .count();
        Self::stop_driver(&mut inner, session_id);
        inner.in_flight.remove(&session_id);
        inner.file_jobs.remove(&session_id);
        inner.pending_inputs.remove(&session_id);
        if let Some(session) = inner.sessions.get_mut(&session_id) {
            if matches!(
                session.status,
                SessionStatus::Running | SessionStatus::AwaitingPermission
            ) {
                session.status = SessionStatus::Idle;
            }
        }
        self.revert_locked(&mut inner, session_id, turn, RevertTarget::Conversation)?;
        Ok(Some(taken))
    }

    fn revert_locked(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        turn: usize,
        target: RevertTarget,
    ) -> Result<(), String> {
        let session = inner
            .sessions
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let rows = self.load_stored_rows_blocking(session_id)?;
        let prompts: Vec<&StoredEvent> = rows
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .collect();
        let Some(user_event) = prompts.get(turn) else {
            return Err(format!("Turn {turn} has no user message to revert."));
        };
        let (prompt, images) = match &user_event.event {
            SessionEvent::UserMessage { text, images } => (text.clone(), images.clone()),
            _ => (String::new(), Vec::new()),
        };
        let cut_seq = user_event.seq;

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
                Self::stop_driver(inner, session_id);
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
            self.prune_checkpoints(inner, session_id, session.cwd.clone(), turn);
        }

        let snapshot = session.clone();
        self.send_store(StoreCommand::UpdateSession(snapshot));
        inner.sessions.insert(session_id, session.clone());
        self.broadcast_session_locked(&inner, session_id);
        self.broadcast_locked(
            &inner,
            session_id,
            Frame::Reverted { turn, prompt, images },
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
        let queue = queued_prompts(&inner, session_id);
        self.broadcast_locked(
            &inner,
            session_id,
            Frame::Snapshot {
                session,
                events,
                queued: queue.len(),
                queue,
                full: true,
            },
        );
        Ok(())
    }

    pub fn turn_diff(
        self: &Arc<Self>,
        session_id: SessionId,
        turn: usize,
    ) -> Result<String, String> {
        let cwd = self.session_cwd(session_id).ok_or_else(|| format!("session not found: {session_id}"))?;
        let diff = checkpoint::turn_diff(&cwd, &session_id, turn)?;
        serde_json::to_string(&diff).map_err(|error| error.to_string())
    }

    pub fn turn_files(&self, session_id: SessionId, turns: &[usize]) -> Result<String, String> {
        let cwd = self.session_cwd(session_id).ok_or_else(|| format!("session not found: {session_id}"))?;
        let files = checkpoint::turn_files(&cwd, &session_id, turns)?;
        serde_json::to_string(&files).map_err(|error| error.to_string())
    }

    pub fn mcp(&self, session_id: SessionId, action: McpAction) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = inner.drivers.get(&session_id) else {
            return match action {
                McpAction::Refresh => Ok(()),
                _ => Err("Send a message first: MCP servers connect when the chat starts.".to_string()),
            };
        };
        if let Err(DriverError::Disconnected) = running.driver.mcp(action) {
            inner.drivers.remove(&session_id);
            return Err("Driver is no longer running for this session.".to_string());
        }
        Ok(())
    }

    pub fn set_remote_control(&self, enabled: bool) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (session_id, running) in &inner.drivers {
            let is_claude = inner.sessions.get(session_id).is_some_and(|session| session.provider == Provider::Claude);
            if is_claude && running.driver.set_remote_control(enabled).is_err() {
                eprintln!("[chat] remote control not changed for stopped session {session_id}");
            }
        }
    }

    pub fn compact(self: &Arc<Self>, session_id: SessionId) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.compact_locked(&mut inner, session_id)
    }

    fn compact_locked(self: &Arc<Self>, inner: &mut State, session_id: SessionId) -> Result<(), String> {
        let session = inner
            .sessions
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        if session.provider == Provider::Antigravity {
            return Err("Compaction is not supported for this provider.".to_string());
        }
        self.cancel_idle_timer(inner, session_id);
        if turn_in_progress(inner, session_id) || has_queued(inner, session_id) {
            self.push_queued_item(inner, session_id, QueuedItem::Compact);
            self.flush_queued_turns(inner, session_id);
            return Ok(());
        }
        self.dispatch_compact(inner, session_id)
    }

    fn dispatch_compact(self: &Arc<Self>, inner: &mut State, session_id: SessionId) -> Result<(), String> {
        if let Some(running) = inner.drivers.get_mut(&session_id) {
            match running.driver.compact() {
                Ok(()) => running.awaiting_turn = true,
                Err(DriverError::Disconnected) => {
                    inner.drivers.remove(&session_id);
                    self.record_error(
                        inner,
                        session_id,
                        "Driver is no longer running to compact this session.".to_string(),
                    );
                }
                Err(_) => {}
            }
            return Ok(());
        }
        if inner.sessions.get(&session_id).is_none_or(|session| session.provider_session_id.is_none()) {
            return Err("Nothing to compact yet: this conversation has no native session.".to_string());
        }
        inner
            .pending_inputs
            .entry(session_id)
            .or_default()
            .push(PendingItem::Compact);
        self.start_pending_driver(inner, session_id, None);
        Ok(())
    }

    pub fn fork(self: &Arc<Self>, session_id: SessionId, turn: usize) -> Result<SessionId, String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.cancel_idle_timer(&mut inner, session_id);
        if inner.in_flight.contains_key(&session_id) || prompt_held(&inner, session_id) {
            return Err("Cannot fork while a turn is running.".to_string());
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
            return Err("Cannot fork while a turn is running.".to_string());
        }
        let rows = self.load_stored_rows_blocking(session_id)?;
        let prompts: Vec<&StoredEvent> = rows
            .iter()
            .filter(|row| matches!(row.event, SessionEvent::UserMessage { .. }))
            .collect();
        let Some(user_event) = prompts.get(turn) else {
            return Err(format!("Turn {turn} has no user message to fork."));
        };
        let cut_seq = prompts
            .get(turn + 1)
            .map_or_else(
                || rows.last().map_or(user_event.seq, |row| row.seq),
                |next| next.seq.saturating_sub(1),
            );
        let copied: Vec<SessionEvent> = rows
            .iter()
            .filter(|row| row.seq <= cut_seq)
            .map(|row| row.event.clone())
            .collect();

        let new_id = SessionId::new();
        let new_session = Session {
            id: new_id,
            provider: session.provider,
            cwd: session.cwd.clone(),
            title: session.title.clone(),
            provider_session_id: None,
            model: session.model.clone(),
            account: session.account.clone(),
            effort: session.effort,
            permission_mode: session.permission_mode,
            parked_threads: Vec::new(),
            fast: session.fast,
            commands: Vec::new(),
            context: None,
            subagents: Vec::new(),
            shells: Vec::new(),
            mcp_servers: Vec::new(),
            created_at: unix_timestamp(),
            status: SessionStatus::Idle,
        };
        inner.sessions.insert(new_id, new_session.clone());
        self.send_store(StoreCommand::CreateSession(new_session.clone()));

        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::AppendEvents {
            session_id: new_id,
            events: copied.clone(),
            reply: Some(reply_tx),
        });
        reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())?;

        match session.provider {
            Provider::Codex if session.provider_session_id.is_some() => {
                let turn_count = fork_turn_count(&rows, cut_seq);
                inner.fork_targets.insert(
                    new_id,
                    ForkSpec {
                        thread_id: session.provider_session_id.clone().unwrap_or_default(),
                        turn_count,
                    },
                );
            }
            _ => {
                let seed = build_handoff(
                    "This session was forked from an earlier point in the conversation. What happened before the fork, oldest first:",
                    &copied,
                    HANDOFF_TOKEN_BUDGET,
                );
                if let Some(seed) = seed {
                    inner.seed_contexts.insert(new_id, seed);
                }
            }
        }

        self.broadcast_locked(
            &inner,
            session_id,
            Frame::Forked {
                session_id: new_id.to_string(),
            },
        );
        Ok(new_id)
    }

    pub fn set_account(self: &Arc<Self>, session_id: SessionId, account: Option<String>) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let busy = inner.in_flight.contains_key(&session_id) || prompt_held(&inner, session_id);
        let Some(session) = inner.sessions.get_mut(&session_id) else {
            return Err(format!("session not found: {session_id}"));
        };
        if session.account == account {
            return Ok(());
        }
        if busy || matches!(session.status, SessionStatus::Running | SessionStatus::AwaitingPermission) {
            return Err("wait for the current reply to finish".to_string());
        }
        session.account = account;
        let snapshot = session.clone();
        self.send_store(StoreCommand::UpdateSession(snapshot));
        Self::stop_driver(&mut inner, session_id);
        self.broadcast_session_locked(&inner, session_id);
        Ok(())
    }

    // What the next message runs on: the pending provider pick, or the session's own settings.
    pub fn next_selection(&self, session_id: SessionId) -> Option<AgentSelection> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::next_selection_locked(&inner, session_id)
    }

    fn next_selection_locked(inner: &State, session_id: SessionId) -> Option<AgentSelection> {
        let session = inner.sessions.get(&session_id)?;
        let own = || session_selection(session);
        Some(inner.next_selections.get(&session_id).cloned().unwrap_or_else(own))
    }

    // Applies from the next message on, queued ones included; a running turn is left alone.
    pub fn select(self: &Arc<Self>, session_id: SessionId, selection: AgentSelection) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let inner = &mut *inner;
        let session = inner
            .sessions
            .get_mut(&session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let account = selection.account_for_provider();
        for queued in inner.turn_queue.get_mut(&session_id).into_iter().flatten() {
            let QueuedItem::Turn(request) = &mut queued.item else { continue };
            if request.provider != selection.provider {
                request.provider = selection.provider;
                request.selection.permission_mode = selection.permission_mode;
            }
            request.account.clone_from(&account);
            request.selection.model.clone_from(&selection.model);
            request.selection.effort = selection.effort;
            request.selection.fast = selection.fast;
        }
        if session.provider != selection.provider {
            inner.next_selections.insert(session_id, selection);
            self.broadcast_session_locked(inner, session_id);
            return Ok(());
        }
        inner.next_selections.remove(&session_id);
        let effort_needs_restart = matches!(session.provider, Provider::Claude | Provider::Custom);
        if session.account != account || (effort_needs_restart && session.effort != selection.effort) {
            inner.stale_drivers.insert(session_id);
        }
        session.account = account;
        session.model = selection.model;
        session.effort = selection.effort;
        session.fast = selection.fast;
        self.send_store(StoreCommand::UpdateSession(session.clone()));
        self.broadcast_session_locked(inner, session_id);
        Ok(())
    }

    pub fn start_fresh(self: &Arc<Self>, old: SessionId, tile_id: Option<String>) -> Result<SessionId, String> {
        let new_id = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let old_session = inner
                .sessions
                .get(&old)
                .cloned()
                .ok_or_else(|| format!("session not found: {old}"))?;
            let selection = inner.next_selections.remove(&old).unwrap_or_else(|| session_selection(&old_session));
            let new_id = SessionId::new();
            let session = Session {
                id: new_id,
                provider: selection.provider,
                cwd: old_session.cwd.clone(),
                title: String::new(),
                provider_session_id: None,
                model: selection.model.clone(),
                account: selection.account_for_provider(),
                effort: selection.effort,
                permission_mode: old_session.permission_mode.map(|_| selection.permission_mode),
                parked_threads: Vec::new(),
                fast: selection.fast,
                commands: Vec::new(),
                context: None,
                subagents: Vec::new(),
                shells: Vec::new(),
                mcp_servers: Vec::new(),
                created_at: unix_timestamp(),
                status: SessionStatus::Idle,
            };
            inner.sessions.insert(new_id, session.clone());
            self.send_store(StoreCommand::CreateSession(session));
            if let Some(tid) = tile_id {
                inner.tile_ids.insert(new_id, tid);
            }
            inner
                .channels
                .entry(new_id)
                .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0);
            self.broadcast_locked(&inner, old, Frame::NewChat { session_id: new_id.to_string() });
            new_id
        };
        let _ = self.stop(old);
        Ok(new_id)
    }

    pub fn delete_session(self: &Arc<Self>, session_id: SessionId) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.cancel_idle_timer(&mut inner, session_id);
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::DeleteSession {
            session_id,
            reply: Some(reply_tx),
        });
        reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())?;
        inner.sessions.remove(&session_id);
        inner.channels.remove(&session_id);
        inner.in_flight.remove(&session_id);
        inner.turn_queue.remove(&session_id);
        inner.pending_inputs.remove(&session_id);
        inner.seed_contexts.remove(&session_id);
        inner.fork_targets.remove(&session_id);
        inner.idle_generations.remove(&session_id);
        inner.open_checkpoints.remove(&session_id);
        inner.file_jobs.remove(&session_id);
        inner.file_gates.remove(&session_id);
        inner.next_selections.remove(&session_id);
        inner.stale_drivers.remove(&session_id);
        inner.tile_ids.remove(&session_id);
        inner.last_notes_contexts.remove(&session_id);
        self.save_queue(&inner);
        if let Some(running) = inner.drivers.remove(&session_id) {
            let _ = running.driver.shutdown();
        }
        Ok(())
    }

    pub fn search(
        &self,
        query: &str,
        cwd: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::Search {
            query: query.to_string(),
            cwd: cwd.map(str::to_string),
            limit,
            reply: reply_tx,
        });
        reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())
    }

    fn cancel_idle_timer(&self, inner: &mut State, session_id: SessionId) {
        inner.idle_generations.remove(&session_id);
    }

    // A driver nobody watches is shut down once idle; a running turn keeps going and is released
    // when it completes. The grace period covers reconnects and UI remounts.
    pub fn release_when_unwatched(self: &Arc<Self>, session_id: SessionId) {
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(UNWATCHED_GRACE).await;
            let mut inner = this.inner.lock().unwrap_or_else(|e| e.into_inner());
            if releasable(&inner, session_id) {
                this.cancel_idle_timer(&mut inner, session_id);
                let _ = Self::stop_driver(&mut inner, session_id);
            }
        });
    }

    fn maybe_arm_idle_compaction(self: &Arc<Self>, inner: &mut State, session_id: SessionId) {
        let Some(session) = inner.sessions.get(&session_id).cloned() else {
            return;
        };
        let enabled = crate::chat_sessions::idle_compact_enabled(&session.id);
        if !idle_compact::should_arm(enabled, session.provider, session.context.as_ref()) {
            return;
        }
        let generation = inner.next_idle_generation;
        inner.next_idle_generation += 1;
        inner.idle_generations.insert(session_id, (generation, Instant::now()));
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(idle_compact::IDLE_COMPACT_DELAY).await;
            this.apply_idle_compaction(session_id, generation);
        });
    }

    fn apply_idle_compaction(self: &Arc<Self>, session_id: SessionId, generation: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let armed = inner
            .idle_generations
            .get(&session_id)
            .is_some_and(|(armed_generation, armed_at)| {
                *armed_generation == generation
                    && idle_compact::timer_expired(armed_at.elapsed(), idle_compact::IDLE_COMPACT_DELAY)
            });
        if !armed {
            return;
        }
        let still_idle = inner.sessions.get(&session_id).is_some_and(|session| {
            matches!(session.status, SessionStatus::Idle) && idle_compact::context_above_threshold(session.context.as_ref())
        });
        if !still_idle || turn_in_progress(&inner, session_id) || has_queued(&inner, session_id) {
            return;
        }
        if !crate::chat_sessions::idle_compact_enabled(&session_id) {
            return;
        }
        if let Err(error) = self.compact_locked(&mut inner, session_id) {
            eprintln!("panorama: idle compaction skipped for {session_id}: {error}");
        }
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

    pub fn session(&self, session_id: SessionId) -> Option<Session> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).sessions.get(&session_id).cloned()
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
        if turn_in_progress(inner, session_id) || has_queued(inner, session_id) {
            self.cancel_idle_timer(inner, session_id);
            self.push_queued(inner, session_id, request);
            self.flush_queued_turns(inner, session_id);
            return Ok(());
        }
        self.dispatch_turn(inner, session_id, request)
    }

    fn dispatch_turn(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        request: TurnRequest,
    ) -> Result<(), String> {
        self.cancel_idle_timer(inner, session_id);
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
        let stale = state.live && inner.stale_drivers.contains(&session_id);
        if state.provider == requested.provider {
            inner.next_selections.remove(&session_id);
        }
        match decide_transition(&state, &requested) {
            Transition::Send if stale => self.restart_and_resume(inner, session_id, request),
            Transition::Send => self.send_with_settings(inner, session_id, request),
            Transition::RestartAndResume => self.restart_and_resume(inner, session_id, request),
            Transition::Handoff | Transition::ResumePreviousProvider => {
                self.switch_provider(inner, session_id, request)
            }
        }
        Ok(())
    }

    fn push_queued(self: &Arc<Self>, inner: &mut State, session_id: SessionId, request: TurnRequest) {
        self.push_queued_item(inner, session_id, QueuedItem::Turn(request));
    }

    fn push_queued_item(self: &Arc<Self>, inner: &mut State, session_id: SessionId, item: QueuedItem) {
        let id = format!("q{}", inner.next_queue_id);
        inner.next_queue_id += 1;
        inner
            .turn_queue
            .entry(session_id)
            .or_default()
            .push(QueuedTurn { id, item });
        self.broadcast_session_locked(inner, session_id);
    }

    fn send_ahead_of_queue(self: &Arc<Self>, inner: &mut State, session_id: SessionId, request: TurnRequest) {
        if !turn_in_progress(inner, session_id) {
            let _ = self.dispatch_turn(inner, session_id, request);
            return;
        }
        self.push_queued(inner, session_id, request);
        if let Some(queued) = inner.turn_queue.get_mut(&session_id) {
            queued.rotate_right(1);
        }
        self.broadcast_session_locked(inner, session_id);
    }

    fn steer_input(self: &Arc<Self>, inner: &mut State, session_id: SessionId, request: TurnRequest) {
        self.cancel_idle_timer(inner, session_id);
        let status = inner.sessions.get(&session_id).map(|session| session.status.clone());
        let running_turn = inner.drivers.contains_key(&session_id)
            && matches!(
                status,
                Some(SessionStatus::Running | SessionStatus::AwaitingPermission)
            );
        if !running_turn {
            self.send_ahead_of_queue(inner, session_id, request);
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
                inner
                    .pending_inputs
                    .entry(session_id)
                    .or_default()
                    .push(PendingItem::Send(input));
                self.start_pending_driver(inner, session_id, None);
            }
            Some(Err(error)) => self.record_error(inner, session_id, error.to_string()),
            None => self.send_ahead_of_queue(inner, session_id, request),
        }
    }

    // Releases one prompt per turn: the rest must stay here, where they are shown, editable and saved.
    fn flush_queued_turns(self: &Arc<Self>, inner: &mut State, session_id: SessionId) {
        if let Some(job) = inner.file_jobs.get_mut(&session_id) {
            job.flush_owed = true;
            return;
        }
        let mut released = false;
        while !turn_in_progress(inner, session_id) {
            let Some(item) = queue_take_first(inner, session_id) else {
                break;
            };
            released = true;
            let _ = match item {
                QueuedItem::Turn(request) => self.dispatch_turn(inner, session_id, request),
                QueuedItem::Compact => self.dispatch_compact(inner, session_id),
            };
        }
        if released {
            self.broadcast_session_locked(inner, session_id);
        }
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
        inner.last_notes_contexts.remove(&session_id);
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
        inner
            .pending_inputs
            .entry(session_id)
            .or_default()
            .push(PendingItem::Send(input));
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
        inner.next_selections.remove(&session_id);

        let mut input = request.into_input();
        if let Some(context) = handoff {
            input.text = with_handoff(&context, &input.text);
        }
        inner
            .pending_inputs
            .entry(session_id)
            .or_default()
            .insert(0, PendingItem::Send(input));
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

    fn fresh_notes_context(inner: &mut State, session_id: SessionId) -> Option<String> {
        let ctx = inner.tile_ids.get(&session_id).and_then(|tid| linked_notes_context(tid));
        let Some(ctx) = ctx else {
            inner.last_notes_contexts.remove(&session_id);
            return None;
        };
        if inner.last_notes_contexts.get(&session_id) == Some(&ctx) {
            return None;
        }
        let wrapped = wrap_notes_context(&ctx);
        inner.last_notes_contexts.insert(session_id, ctx);
        Some(wrapped)
    }

    // The files are recorded before the prompt leaves, or the turn's own edits would be in the snapshot.
    fn send_input(self: &Arc<Self>, inner: &mut State, session_id: SessionId, input: UserInput) {
        let Some(cwd) = inner.sessions.get(&session_id).map(|session| session.cwd.clone()) else {
            return;
        };
        let job = Self::begin_file_job(inner, session_id, Some(input));
        self.spawn_file_work(
            inner,
            session_id,
            move |mgr| {
                let turn = mgr.count_user_messages_blocking(session_id).ok()?;
                checkpoint::capture(&cwd, &session_id, turn, CheckpointPhase::Start).ok()?;
                Some(turn)
            },
            move |mgr, captured| mgr.finish_turn_start(session_id, job, captured.flatten()),
        );
    }

    fn finish_turn_start(self: &Arc<Self>, session_id: SessionId, job: u64, captured: Option<usize>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = Self::end_file_job(&mut inner, session_id, job) else {
            return;
        };
        if let Some(turn) = captured {
            inner.open_checkpoints.insert(session_id, turn);
        }
        if let Some(input) = job.held_input {
            self.deliver_input(&mut inner, session_id, input);
        }
        self.flush_queued_turns(&mut inner, session_id);
        if job.interrupted {
            self.interrupt_locked(&mut inner, session_id);
        }
    }

    fn deliver_input(self: &Arc<Self>, inner: &mut State, session_id: SessionId, input: UserInput) {
        let notes = Self::fresh_notes_context(inner, session_id);
        let prefix = match (inner.seed_contexts.remove(&session_id), notes) {
            (Some(seed), Some(notes)) => Some(format!("{seed}\n\n{notes}")),
            (seed, notes) => seed.or(notes),
        };
        let input = match prefix {
            Some(prefix) => UserInput {
                text: with_handoff(&prefix, &input.text),
                images: input.images,
                selection: input.selection,
            },
            None => input,
        };
        let input = if let Some(running) = inner.drivers.get_mut(&session_id) {
            match running.driver.send(input.clone()) {
                Ok(()) => {
                    running.awaiting_turn = true;
                    return;
                }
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

        inner
            .pending_inputs
            .entry(session_id)
            .or_default()
            .push(PendingItem::Send(input));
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
        let has_input = inner.pending_inputs.get(&session_id).is_some_and(|items| !items.is_empty());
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
        inner.stale_drivers.remove(&session_id);
        let fork = inner.fork_targets.remove(&session_id);
        let mut env = vec![(
            OsString::from("PANORAMA_SESSION_ID"),
            OsString::from(session_id.to_string()),
        )];
        if let Some(tid) = inner.tile_ids.get(&session_id) {
            env.push((OsString::from("PANORAMA_CHAT_TILE_ID"), OsString::from(tid.clone())));
            env.push((OsString::from("PANORAMA_CLI"), OsString::from(crate::panorama_cli_path())));
        }
        let request = StartRequest {
            cwd: session.cwd.clone(),
            model: session.model.clone(),
            resume: session.provider_session_id.clone(),
            effort: session.effort,
            permission_mode,
            fast: session.fast,
            env,
            append_system_prompt: Some(PANORAMA_SYSTEM_PROMPT.to_string()),
            fork,
            remote_control: provider == Provider::Claude && crate::chat_sessions::remote_control_enabled(),
        };
        let account = session.account.clone();
        if has_input {
            session.status = SessionStatus::Running;
            let snapshot = session.clone();
            self.send_store(StoreCommand::UpdateSession(snapshot));
            self.broadcast_session_locked(inner, session_id);
        }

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

        let driver = match result {
            Ok(driver) => driver,
            Err(error) => {
                self.mark_failed(&mut inner, session_id, error.to_string());
                self.flush_queued_turns(&mut inner, session_id);
                return;
            }
        };

        for item in pending {
            let outcome = match item {
                PendingItem::Send(input) => driver.send(input),
                PendingItem::Compact => driver.compact(),
            };
            if let Err(error) = outcome {
                let _ = driver.shutdown();
                self.mark_failed(&mut inner, session_id, error.to_string());
                self.flush_queued_turns(&mut inner, session_id);
                return;
            }
        }

        if let Err(message) = self.run_driver(&mut inner, session_id, driver) {
            self.mark_failed(&mut inner, session_id, message);
        }
        self.flush_queued_turns(&mut inner, session_id);
    }

    // Takes over drivers whose CLI kept running while no brain was connected.
    pub fn reattach_running(self: &Arc<Self>, found: Vec<(SessionId, Reattached)>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (session_id, attached) in found {
            let Some(session) = inner.sessions.get(&session_id).cloned() else {
                continue;
            };
            if inner.drivers.contains_key(&session_id) {
                let _ = attached.session.shutdown();
                continue;
            }
            let driver = if session.provider == Provider::Custom {
                let mode = session.permission_mode.unwrap_or(PermissionMode::Ask);
                for_custom_endpoint(attached.session, session.account.as_deref(), mode, session.cwd.clone())
            } else {
                Ok(attached.session)
            };
            let started = driver
                .map_err(|error| error.to_string())
                .and_then(|driver| self.run_driver(&mut inner, session_id, driver));
            if let Err(message) = started {
                self.mark_failed(&mut inner, session_id, message);
                continue;
            }
            if let Some(session) = inner.sessions.get_mut(&session_id) {
                session.status = match (attached.awaiting_permission, attached.busy) {
                    (true, _) => SessionStatus::AwaitingPermission,
                    (false, true) => SessionStatus::Running,
                    (false, false) => SessionStatus::Idle,
                };
                self.send_store(StoreCommand::UpdateSession(session.clone()));
            }
            if attached.awaiting_answer {
                self.asking.lock().unwrap_or_else(|e| e.into_inner()).insert(session_id);
            }
            eprintln!("[chat] reattached session {session_id}");
            if !attached.busy && !attached.awaiting_permission {
                self.flush_queued_turns(&mut inner, session_id);
            }
            self.release_when_unwatched(session_id);
        }
    }

    fn run_driver(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        mut driver: DriverSession,
    ) -> Result<(), String> {
        let (_, empty_rx) = mpsc::channel();
        let events_rx = std::mem::replace(&mut driver.events, empty_rx);
        let commit_cursor = driver.commit_cursor.take();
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
                    commit_cursor,
                });
            })
        {
            let _ = driver.shutdown();
            return Err(format!("Failed to spawn driver event pump: {error}"));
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
                awaiting_turn: false,
            },
        );
        Ok(())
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
                if session.provider == Provider::Claude {
                    crate::usage::observe_session(session.account.as_deref(), event);
                }
                let transition = apply_session_event(session, event);
                metadata_changed |= transition.metadata_changed;
                status_changed |= transition.status_changed;
                if let Some(message) = transition.error_message {
                    last_error = Some(message);
                }
            }
        }

        let mut settled_without_turn = false;
        if let Some(running) = inner.drivers.get_mut(&session_id) {
            if error_cleared || last_error.is_some() {
                running.last_error = last_error;
            }
            if running.awaiting_turn && batch.iter().any(settles_dispatch) {
                running.awaiting_turn = false;
                settled_without_turn = !status_changed;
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
        let compaction_satisfied = batch.iter().any(|event| matches!(event, SessionEvent::Compacted { .. }))
            && queue_drop_leading_compactions(&mut inner, session_id);
        if status_changed || compaction_satisfied {
            self.broadcast_session_locked(&inner, session_id);
        }

        let new_messages = batch
            .iter()
            .filter(|event| matches!(event, SessionEvent::UserMessage { .. }))
            .count();
        if new_messages > 0 {
            self.capture_steered_starts(&mut inner, session_id, new_messages);
        }

        if batch.iter().any(|event| {
            matches!(
                event,
                SessionEvent::TurnCompleted { .. } | SessionEvent::TurnInterrupted
            )
        }) {
            self.capture_turn_checkpoint(&mut inner, session_id);
        }

        if settled_without_turn || matches!(updated_status, Some(SessionStatus::Idle)) {
            self.flush_queued_turns(&mut inner, session_id);
        }

        let turn_completed = batch
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnCompleted { .. }));
        let still_idle = inner
            .sessions
            .get(&session_id)
            .is_some_and(|session| matches!(session.status, SessionStatus::Idle))
            && !turn_running(&inner, session_id)
            && !has_queued(&inner, session_id);
        if let Some(session) = inner.sessions.get(&session_id) {
            for event in self.phone_alerts(session_id, &batch, still_idle) {
                crate::mobile::chat_event(session.clone(), event);
            }
        }
        if turn_completed && still_idle {
            self.maybe_arm_idle_compaction(&mut inner, session_id);
            if unwatched(&inner, session_id) {
                self.release_when_unwatched(session_id);
            }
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

    pub fn last_activity(&self, session_id: SessionId) -> Option<i64> {
        let activity = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        activity.get(&session_id).copied()
    }

    pub fn session_cwd(&self, session_id: SessionId) -> Option<PathBuf> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.sessions.get(&session_id).map(|session| session.cwd.clone())
    }

    pub fn is_asking(&self, session_id: SessionId) -> bool {
        self.asking.lock().unwrap_or_else(|e| e.into_inner()).contains(&session_id)
    }

    // A compaction is also reported as a turn, so only a turn with an answer counts as finished.
    fn phone_alerts(&self, session_id: SessionId, batch: &[SessionEvent], idle: bool) -> Vec<SessionEvent> {
        let mut answered = self.answered.lock().unwrap_or_else(|e| e.into_inner());
        let mut alerts = Vec::new();
        for event in batch {
            match event {
                SessionEvent::AssistantMessage { .. } => {
                    answered.insert(session_id);
                }
                SessionEvent::TurnStarted | SessionEvent::TurnInterrupted | SessionEvent::Exited { .. } => {
                    answered.remove(&session_id);
                }
                SessionEvent::TurnCompleted { .. } => {
                    if answered.remove(&session_id) && idle {
                        alerts.push(event.clone());
                    }
                }
                SessionEvent::PermissionRequested { .. } | SessionEvent::QuestionRequested { .. } => alerts.push(event.clone()),
                _ => {}
            }
        }
        alerts
    }

    fn track_question(&self, session_id: SessionId, event: &SessionEvent) {
        let mut asking = self.asking.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            SessionEvent::QuestionRequested { .. } => {
                asking.insert(session_id);
            }
            SessionEvent::QuestionResolved { .. }
            | SessionEvent::TurnCompleted { .. }
            | SessionEvent::TurnInterrupted
            | SessionEvent::Exited { .. } => {
                asking.remove(&session_id);
            }
            _ => {}
        }
    }

    fn broadcast_locked(&self, inner: &State, session_id: SessionId, frame: Frame) {
        if let Frame::Events { events } = &frame {
            let interactions = events.iter().filter(|wire| wire.event.is_interaction());
            if let Some(at) = interactions.map(|wire| wire.at).max() {
                let mut activity = self.activity.lock().unwrap_or_else(|e| e.into_inner());
                activity.insert(session_id, at);
            }
            for event in events {
                self.track_question(session_id, &event.event);
            }
        }
        if let Some(sender) = inner.channels.get(&session_id) {
            let _ = sender.send(frame);
        }
    }

    fn save_queue(&self, inner: &State) {
        self.queue_file.lock().unwrap_or_else(|e| e.into_inner()).save(&inner.turn_queue);
    }

    fn broadcast_session_locked(&self, inner: &State, session_id: SessionId) {
        let Some(session) = inner.sessions.get(&session_id) else {
            return;
        };
        self.save_queue(inner);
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

    fn wait_for_file_job(&self, session_id: SessionId) {
        let deadline = Instant::now() + checkpoint::CAPTURE_TIMEOUT;
        let working = || {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.file_jobs.contains_key(&session_id) && !prompt_held(&inner, session_id)
        };
        while working() && Instant::now() < deadline {
            thread::sleep(FILE_JOB_POLL);
        }
    }

    fn begin_file_job(inner: &mut State, session_id: SessionId, held_input: Option<UserInput>) -> u64 {
        let id = inner.next_file_job;
        inner.next_file_job += 1;
        inner.file_jobs.insert(session_id, FileJob { id, held_input, interrupted: false, flush_owed: false });
        id
    }

    // None when the job was dropped meanwhile, so its result no longer applies.
    fn end_file_job(inner: &mut State, session_id: SessionId, id: u64) -> Option<FileJob> {
        inner.file_jobs.get(&session_id).filter(|job| job.id == id)?;
        inner.file_jobs.remove(&session_id)
    }

    fn spawn_file_work<T: Send + 'static>(
        self: &Arc<Self>,
        inner: &mut State,
        session_id: SessionId,
        work: impl FnOnce(&Self) -> T + Send + 'static,
        done: impl FnOnce(&Arc<Self>, Option<T>) + Send + 'static,
    ) {
        let gate = inner.file_gates.entry(session_id).or_default().clone();
        let this = self.clone();
        tokio::spawn(async move {
            let _turn = gate.lock_owned().await;
            let worker = this.clone();
            let result = tokio::task::spawn_blocking(move || work(&worker)).await;
            if let Err(error) = &result {
                eprintln!("panorama: checkpoint work failed for {session_id}: {error}");
            }
            done(&this, result.ok());
        });
    }

    fn capture_steered_starts(self: &Arc<Self>, inner: &mut State, session_id: SessionId, new_messages: usize) {
        let Some(cwd) = inner.sessions.get(&session_id).map(|session| session.cwd.clone()) else {
            return;
        };
        self.spawn_file_work(
            inner,
            session_id,
            move |mgr| {
                let Ok(total) = mgr.count_user_messages_blocking(session_id) else {
                    return;
                };
                for turn in total.saturating_sub(new_messages)..total {
                    if !checkpoint::has_ref(&cwd, &session_id, turn, CheckpointPhase::Start) {
                        let _ = checkpoint::capture(&cwd, &session_id, turn, CheckpointPhase::Start);
                    }
                }
            },
            |_, _| {},
        );
    }

    fn prune_checkpoints(self: &Arc<Self>, inner: &mut State, session_id: SessionId, cwd: PathBuf, turn: usize) {
        let job = Self::begin_file_job(inner, session_id, None);
        self.spawn_file_work(
            inner,
            session_id,
            move |_| checkpoint::prune_refs_from(&cwd, &session_id, turn),
            move |mgr, _| {
                let mut inner = mgr.inner.lock().unwrap_or_else(|e| e.into_inner());
                if Self::end_file_job(&mut inner, session_id, job).is_some_and(|job| job.flush_owed) {
                    mgr.flush_queued_turns(&mut inner, session_id);
                }
            },
        );
    }

    fn capture_turn_checkpoint(self: &Arc<Self>, inner: &mut State, session_id: SessionId) {
        let Some(cwd) = inner.sessions.get(&session_id).map(|session| session.cwd.clone()) else {
            return;
        };
        let opened = inner.open_checkpoints.remove(&session_id);
        // A prompt already waiting on its own capture keeps that job.
        if inner.file_jobs.contains_key(&session_id) {
            return;
        }
        let job = Self::begin_file_job(inner, session_id, None);
        self.spawn_file_work(
            inner,
            session_id,
            move |mgr| mgr.record_turn_end(session_id, &cwd, opened),
            move |mgr, recorded| mgr.finish_turn_checkpoint(session_id, job, recorded.flatten()),
        );
    }

    fn record_turn_end(&self, session_id: SessionId, cwd: &Path, opened: Option<usize>) -> Option<(usize, TurnStats)> {
        let last = self.count_user_messages_blocking(session_id).ok()?.checked_sub(1)?;
        if opened.is_none() && self.has_checkpoint_blocking(session_id, last) {
            return None;
        }
        let turn = opened.map_or(last, |first| first.min(last));
        let stats = checkpoint::capture_end_range(cwd, &session_id, turn, last).ok()?;
        Some((turn, stats))
    }

    fn finish_turn_checkpoint(self: &Arc<Self>, session_id: SessionId, job: u64, recorded: Option<(usize, TurnStats)>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = Self::end_file_job(&mut inner, session_id, job) else {
            return;
        };
        if let Some((turn, stats)) = recorded {
            self.record_checkpoint(&inner, session_id, turn, stats);
        }
        if job.flush_owed {
            self.flush_queued_turns(&mut inner, session_id);
        }
    }

    fn record_checkpoint(&self, inner: &State, session_id: SessionId, turn: usize, stats: TurnStats) {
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

    pub fn stored_events(&self, session_id: SessionId) -> Result<Vec<StoredEvent>, String> {
        self.load_stored_rows_blocking(session_id)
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

    fn count_user_messages_blocking(&self, session_id: SessionId) -> Result<usize, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::CountUserMessages { session_id, reply: reply_tx });
        reply_rx
            .recv()
            .map_err(|_| "store worker unavailable".to_string())?
            .map_err(|error| error.to_string())
    }

    fn has_checkpoint_blocking(&self, session_id: SessionId, turn: usize) -> bool {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::HasCheckpoint { session_id, turn, reply: reply_tx });
        matches!(reply_rx.recv(), Ok(Ok(true)))
    }

    fn ensure_turn_exists(&self, session_id: SessionId, turn: usize) -> Result<(), String> {
        match turn < self.count_user_messages_blocking(session_id)? {
            true => Ok(()),
            false => Err(format!("Turn {turn} has no user message to revert.")),
        }
    }

    fn load_stored_blocking(&self, session_id: SessionId) -> Result<Vec<SessionEvent>, String> {
        Ok(self
            .load_stored_rows_blocking(session_id)?
            .into_iter()
            .map(|row| row.event)
            .collect())
    }

    fn reconcile_stale_session(
        &self,
        session_id: SessionId,
        provider: Provider,
        provider_session_id: Option<&str>,
        cwd: &Path,
    ) {
        let stored = match self.load_stored_rows_blocking(session_id) {
            Ok(rows) => rows,
            Err(_) => return,
        };
        let transcript = provider_session_id
            .map(|id| load_provider_transcript(provider, id, cwd))
            .unwrap_or_default();
        let backfill = backfill_from_transcript(&stored, transcript);

        let all_events: Vec<SessionEvent> = stored
            .iter()
            .map(|r| r.event.clone())
            .chain(backfill.iter().cloned())
            .collect();

        let tool_errors = close_open_tools(&all_events);
        let added_errors = !tool_errors.is_empty();

        let mut to_append: Vec<SessionEvent> = backfill;
        to_append.extend(tool_errors);
        if let Some(closer) = close_turn_event(&all_events, added_errors) {
            to_append.push(closer);
        }

        if to_append.is_empty() {
            return;
        }

        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_store(StoreCommand::AppendEvents {
            session_id,
            events: to_append,
            reply: Some(reply_tx),
        });
        let stored_new = match reply_rx.recv() {
            Ok(Ok(rows)) => rows,
            _ => return,
        };
        let wire_events: Vec<WireEvent> = stored_new
            .into_iter()
            .flatten()
            .map(|row| WireEvent { seq: Some(row.seq), at: row.at, event: row.event })
            .collect();
        if !wire_events.is_empty() {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            self.broadcast_locked(&inner, session_id, Frame::Events { events: wire_events });
        }
    }

    pub fn busy(&self) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        !inner.in_flight.is_empty()
            || !inner.file_jobs.is_empty()
            || inner.drivers.keys().any(|id| turn_in_progress(&inner, *id))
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
        Provider::Custom => "custom",
    }
}

const PANORAMA_SYSTEM_PROMPT: &str = "The user may be reading this chat in Panorama, including on their phone. To show them an image or a file, write a markdown image or link with its absolute local path, for example ![screenshot](C:\\path\\shot.png) or [report.pdf](C:\\path\\report.pdf). Panorama renders and delivers it.";

fn real_driver_start(
    provider: Provider,
    account: Option<&str>,
    mut request: StartRequest,
) -> Result<DriverSession, DriverError> {
    let base_env = match provider {
        Provider::Custom => {
            let endpoint = custom_endpoint(account)?;
            request.model = Some(endpoint.model);
            endpoint.env
        }
        _ => crate::accounts::provider_env(provider_agent(provider), account),
    };
    let mut merged: Vec<(OsString, OsString)> = base_env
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
        Provider::Claude => relays::start_claude(request),
        Provider::Custom => {
            let (mode, cwd) = (request.permission_mode, request.cwd.clone());
            request.permission_mode = chat_session::cli_mode(mode);
            relays::start_claude(request).and_then(|session| for_custom_endpoint(session, account, mode, cwd))
        }
        Provider::Codex => relays::start_codex(codex_driver(login_path.as_deref()), request),
        Provider::Antigravity => relays::start_antigravity(request),
    }
}

fn custom_endpoint(account: Option<&str>) -> Result<crate::orch::profiles::CustomEndpoint, DriverError> {
    crate::orch::profiles::custom_endpoint(account.unwrap_or_default())
        .ok_or_else(|| DriverError::Unavailable("custom provider not found: Settings > Agents > Providers".into()))
}

// The picker's model id is the endpoint id; the CLI already runs the endpoint's model, and a set_model for the id stalls the first turn.
fn for_custom_endpoint(
    session: DriverSession,
    account: Option<&str>,
    mode: PermissionMode,
    cwd: PathBuf,
) -> Result<DriverSession, DriverError> {
    let endpoint = custom_endpoint(account)?;
    let judge = super::permission_judge::for_endpoint(&endpoint.env, endpoint.model.clone(), cwd);
    Ok(without_cost(session).pin_model(endpoint.model).with_permission_judge(judge, mode))
}

// The CLI prices every turn at Anthropic rates, which is meaningless for a custom endpoint.
fn without_cost(mut session: DriverSession) -> DriverSession {
    let (tx, rx) = mpsc::channel();
    let source = std::mem::replace(&mut session.events, rx);
    thread::spawn(move || {
        for mut event in source {
            if let SessionEvent::TurnCompleted { cost_usd, .. } = &mut event {
                *cost_usd = None;
            }
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    session
}

fn codex_driver(login_path: Option<&std::ffi::OsStr>) -> CodexDriver {
    let resolved = login_path.and_then(|path| chat_process::resolve_program_in("codex", path));
    match resolved {
        Some(program) => CodexDriver::with_program(program.to_string_lossy()),
        None => CodexDriver::new(),
    }
}

fn provider_history_title(provider: Provider, transcript_id: &str, cwd: &Path) -> Option<String> {
    match provider {
        Provider::Claude | Provider::Custom => driver_claude::history_title(transcript_id, cwd),
        Provider::Codex => driver_codex::list_history(cwd)
            .into_iter()
            .find(|entry| entry.id == transcript_id)
            .map(|entry| entry.title),
        Provider::Antigravity => None,
    }
}

fn load_provider_transcript(provider: Provider, transcript_id: &str, cwd: &Path) -> Vec<SessionEvent> {
    match provider {
        Provider::Claude | Provider::Custom => driver_claude::load_history_events(transcript_id, Some(cwd)),
        Provider::Codex => driver_codex::load_history_events(transcript_id),
        Provider::Antigravity => Vec::new(),
    }
}

// A resumed conversation that still has a driver running must attach to it: a second driver would run the same provider session twice.
// Claude reports MCP servers, commands and context only from a running process, so an idle
// chat starts one on open instead of on its first message.
fn warm_startable(inner: &State, session_id: SessionId) -> bool {
    inner.sessions.get(&session_id).is_some_and(|session| {
        matches!(session.provider, Provider::Claude | Provider::Custom) && matches!(session.status, SessionStatus::Idle)
    }) && !inner.drivers.contains_key(&session_id)
        && !inner.in_flight.contains_key(&session_id)
}

fn unwatched(inner: &State, session_id: SessionId) -> bool {
    inner.channels.get(&session_id).is_none_or(|sender| sender.receiver_count() == 0)
}

fn releasable(inner: &State, session_id: SessionId) -> bool {
    unwatched(inner, session_id)
        && inner.drivers.contains_key(&session_id)
        && !turn_in_progress(inner, session_id)
        && !has_queued(inner, session_id)
        && inner.sessions.get(&session_id).is_some_and(|session| matches!(session.status, SessionStatus::Idle))
}

fn live_session_for(inner: &State, provider: Provider, provider_session_id: &str) -> Option<SessionId> {
    inner
        .sessions
        .values()
        .filter(|session| {
            session.provider == provider
                && session.provider_session_id.as_deref() == Some(provider_session_id)
                && (inner.drivers.contains_key(&session.id) || inner.in_flight.contains_key(&session.id))
        })
        .max_by_key(|session| session.created_at)
        .map(|session| session.id)
}

fn is_persisted_event(event: &SessionEvent) -> bool {
    !matches!(
        event,
        SessionEvent::AssistantTextDelta { .. }
            | SessionEvent::ToolOutputDelta { .. }
            | SessionEvent::McpServersChanged { .. }
            | SessionEvent::McpAuthRequired { .. }
            | SessionEvent::RelayCursor { .. }
    )
}

fn backfill_from_transcript(stored: &[StoredEvent], transcript: Vec<SessionEvent>) -> Vec<SessionEvent> {
    let anchor = stored.iter().enumerate().rev().find_map(|(index, row)| match &row.event {
        SessionEvent::ToolCall { call_id, .. } | SessionEvent::ToolResult { call_id, .. } => {
            Some((index, call_id.clone()))
        }
        _ => None,
    });
    let Some((anchor_index, anchor_id)) = anchor else {
        return Vec::new();
    };
    let known: Vec<&SessionEvent> = stored[anchor_index + 1..].iter().map(|row| &row.event).collect();
    let anchor_is_result = matches!(stored[anchor_index].event, SessionEvent::ToolResult { .. });
    let anchor_pos = transcript.iter().position(|event| match event {
        SessionEvent::ToolCall { call_id, .. } => !anchor_is_result && *call_id == anchor_id,
        SessionEvent::ToolResult { call_id, .. } => anchor_is_result && *call_id == anchor_id,
        _ => false,
    });
    let start = match anchor_pos {
        Some(pos) => pos + 1,
        None => return Vec::new(),
    };
    transcript[start..]
        .iter()
        .filter(|event| is_persisted_event(event))
        .take_while(|event| !matches!(event, SessionEvent::UserMessage { .. }))
        .filter(|event| !known.contains(event))
        .cloned()
        .collect()
}

fn close_open_tools(events: &[SessionEvent]) -> Vec<SessionEvent> {
    let mut open: Vec<String> = Vec::new();
    for event in events {
        match event {
            SessionEvent::ToolCall { call_id, .. } => {
                if !open.contains(call_id) {
                    open.push(call_id.clone());
                }
            }
            SessionEvent::ToolResult { call_id, .. } => {
                open.retain(|id| id != call_id);
            }
            _ => {}
        }
    }
    open.into_iter()
        .map(|call_id| SessionEvent::ToolResult {
            call_id,
            output: "Interrupted".to_string(),
            is_error: true,
        })
        .collect()
}

fn close_turn_event(events: &[SessionEvent], added_errors: bool) -> Option<SessionEvent> {
    let turn_start_pos = events.iter().rposition(|e| matches!(e, SessionEvent::TurnStarted))?;
    let tail = &events[turn_start_pos..];
    let already_closed = tail.iter().any(|e| {
        matches!(e, SessionEvent::TurnCompleted { .. } | SessionEvent::TurnInterrupted)
    });
    if already_closed {
        return None;
    }
    let ends_with_assistant = tail
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e,
                SessionEvent::AssistantMessage { .. } | SessionEvent::ToolCall { .. } | SessionEvent::ToolResult { .. }
            )
        })
        .is_some_and(|e| matches!(e, SessionEvent::AssistantMessage { .. }));
    if !added_errors && ends_with_assistant {
        Some(SessionEvent::TurnCompleted { usage: None, cost_usd: None })
    } else {
        Some(SessionEvent::TurnInterrupted)
    }
}

fn strip_user_handoff(event: &mut SessionEvent) {
    if let SessionEvent::UserMessage { text, .. } = event {
        let after_handoff = strip_handoff(text);
        let stripped = strip_notes_context(after_handoff);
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
            SessionEvent::AssistantTextDelta { .. }
                | SessionEvent::ToolOutputDelta { .. }
                | SessionEvent::Reasoning { .. }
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
        if last.absorb_reasoning(event) {
            return true;
        }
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

type EventBatchSender = tokio::sync::mpsc::Sender<(Vec<SessionEvent>, Option<Vec<Option<StoredEvent>>>)>;

struct EventSink {
    session_id: SessionId,
    store_tx: Sender<StoreCommand>,
    batch_tx: EventBatchSender,
    held_reasoning: Option<SessionEvent>,
    commit_cursor: Option<CommitCursor>,
}

impl EventSink {
    fn flush(&mut self, batch: Vec<SessionEvent>) -> bool {
        let mut live = Vec::new();
        let mut persisted = Vec::new();
        for event in batch {
            if let SessionEvent::RelayCursor { seq, state } = event {
                if !live.is_empty() && !self.send_live(std::mem::take(&mut live)) {
                    return false;
                }
                if !persisted.is_empty() && !self.send_persisted(std::mem::take(&mut persisted)) {
                    return false;
                }
                self.commit(seq, state);
                continue;
            }
            let is_reasoning = matches!(event, SessionEvent::Reasoning { .. });
            if is_reasoning || !is_persisted_event(&event) {
                if !persisted.is_empty() && !self.send_persisted(std::mem::take(&mut persisted)) {
                    return false;
                }
                if is_reasoning {
                    self.hold_reasoning(&event);
                }
                live.push(event);
                continue;
            }
            if !live.is_empty() && !self.send_live(std::mem::take(&mut live)) {
                return false;
            }
            self.store_held_reasoning();
            persisted.push(event);
        }
        (live.is_empty() || self.send_live(live)) && (persisted.is_empty() || self.send_persisted(persisted))
    }

    // The relay drops what the cursor covers, so the rows must be in the database before it moves.
    fn commit(&mut self, seq: u64, state: serde_json::Value) {
        self.store_held_reasoning();
        let (reply_tx, reply_rx) = mpsc::channel();
        let barrier = StoreCommand::AppendEvents {
            session_id: self.session_id,
            events: Vec::new(),
            reply: Some(reply_tx),
        };
        let stored = self.store_tx.send(barrier).is_ok() && matches!(reply_rx.recv(), Ok(Ok(_)));
        if let Some(commit_cursor) = self.commit_cursor.as_ref().filter(|_| stored) {
            commit_cursor(seq, state);
        }
    }

    fn finish(&mut self) {
        self.store_held_reasoning();
    }

    fn hold_reasoning(&mut self, event: &SessionEvent) {
        if self.held_reasoning.as_mut().is_some_and(|held| held.absorb_reasoning(event)) {
            return;
        }
        self.store_held_reasoning();
        self.held_reasoning = Some(event.clone());
    }

    fn store_held_reasoning(&mut self) {
        let Some(event) = self.held_reasoning.take() else {
            return;
        };
        let command = StoreCommand::AppendEvents {
            session_id: self.session_id,
            events: vec![event],
            reply: None,
        };
        if let Err(error) = self.store_tx.send(command) {
            eprintln!("panorama: failed to queue reasoning for {}: {error}", self.session_id);
        }
    }

    fn send_live(&self, events: Vec<SessionEvent>) -> bool {
        self.batch_tx.blocking_send((events, None)).is_ok()
    }

    fn send_persisted(&self, events: Vec<SessionEvent>) -> bool {
        let (reply_tx, reply_rx) = mpsc::channel();
        let rows = match self.store_tx.send(StoreCommand::AppendEvents {
            session_id: self.session_id,
            events: events.clone(),
            reply: Some(reply_tx),
        }) {
            Ok(()) => reply_rx.recv().ok().and_then(|result| result.ok()),
            Err(error) => {
                eprintln!("panorama: failed to queue session events for {}: {error}", self.session_id);
                None
            }
        };
        self.batch_tx.blocking_send((events, rows)).is_ok()
    }
}

fn pump_driver_events(args: PumpArgs) {
    let PumpArgs {
        session_id,
        events_rx,
        store_tx,
        batch_tx,
        drain_tx,
        commit_cursor,
    } = args;
    let mut sink = EventSink { session_id, store_tx, batch_tx, held_reasoning: None, commit_cursor };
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
        if !sink.flush(ready) {
            break;
        }
    }
    sink.finish();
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
                    StoreCommand::CountUserMessages { session_id, reply } => {
                        let _ = reply.send(store.count_user_messages(session_id));
                    }
                    StoreCommand::HasCheckpoint { session_id, turn, reply } => {
                        let _ = reply.send(store.has_checkpoint(session_id, turn));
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
                    StoreCommand::DeleteSession { session_id, reply } => {
                        let result = store.delete_session(session_id);
                        if let Some(reply) = reply {
                            let _ = reply.send(result);
                        } else if let Err(error) = &result {
                            eprintln!(
                                "panorama: failed to delete session {session_id}: {error}"
                            );
                        }
                    }
                    StoreCommand::Search {
                        query,
                        cwd,
                        limit,
                        reply,
                    } => {
                        let result = store.search_messages(&query, cwd.as_deref(), limit);
                        let _ = reply.send(result);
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
                if let Some(previous) = &session.provider_session_id {
                    eprintln!(
                        "panorama: session {} native id changed {previous} -> {provider_session_id}",
                        session.id
                    );
                }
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
        SessionEvent::TitleGenerated { title } => {
            let title = truncate_title(title);
            if !title.is_empty() && session.title != title {
                session.title = title;
                transition.title_changed = true;
                transition.metadata_changed = true;
            }
        }
        SessionEvent::CommandsAvailable { commands } => {
            session.commands.clone_from(commands);
            transition.metadata_changed = true;
        }
        SessionEvent::McpServersChanged { servers } => {
            session.mcp_servers.clone_from(servers);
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
        | SessionEvent::McpAuthRequired { .. }
        | SessionEvent::TodoList { .. }
        | SessionEvent::ProposedPlan { .. }
        | SessionEvent::Compacted { .. }
        | SessionEvent::CompactionStarted { .. }
        | SessionEvent::HookPhase { .. }
        | SessionEvent::Notice { .. }
        | SessionEvent::PromptSuggestion { .. }
        | SessionEvent::Checkpoint { .. }
        | SessionEvent::QuestionRequested { .. }
        | SessionEvent::QuestionResolved { .. }
        | SessionEvent::RelayCursor { .. } => {}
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

fn session_selection(session: &Session) -> AgentSelection {
    AgentSelection {
        provider: session.provider,
        account: session.account.clone(),
        model: session.model.clone(),
        effort: session.effort,
        permission_mode: session.permission_mode.unwrap_or(PermissionMode::Ask),
        fast: session.fast,
    }
}

fn truncate_title(text: &str) -> String {
    let text = chat_session::strip_image_markers(text);
    let first_line = text
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let count = first_line.chars().count();
    if count <= MAX_TITLE_CHARS {
        return first_line;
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

fn fork_turn_count(rows: &[StoredEvent], cut_seq: u64) -> usize {
    let mut turn_count = 0;
    let mut pending_opener = false;
    for row in rows.iter().filter(|row| row.seq <= cut_seq) {
        match &row.event {
            SessionEvent::UserMessage { .. } => pending_opener = true,
            SessionEvent::TurnStarted => {
                if pending_opener {
                    turn_count += 1;
                    pending_opener = false;
                }
            }
            SessionEvent::TurnCompleted { .. }
            | SessionEvent::TurnInterrupted
            | SessionEvent::Exited { .. }
            | SessionEvent::SessionStarted { .. } => pending_opener = false,
            _ => {}
        }
    }
    turn_count
}

fn prompt_at(rows: &[StoredEvent], seq: u64) -> Option<(usize, String, Vec<String>)> {
    rows.iter()
        .filter_map(|row| match &row.event {
            SessionEvent::UserMessage { text, images } => Some((row.seq, text, images)),
            _ => None,
        })
        .enumerate()
        .find(|(_, (row_seq, ..))| *row_seq == seq)
        .map(|(turn, (_, text, images))| (turn, text.clone(), images.clone()))
}

fn turn_has_output<'a>(mut events: impl Iterator<Item = &'a SessionEvent>) -> bool {
    events.any(|event| match event {
        SessionEvent::AssistantMessage { text, .. } => !text.trim().is_empty(),
        SessionEvent::UserMessage { .. }
        | SessionEvent::ToolCall { .. }
        | SessionEvent::PermissionRequested { .. }
        | SessionEvent::SubagentEvent { .. } => true,
        _ => false,
    })
}

fn turn_in_progress(inner: &State, session_id: SessionId) -> bool {
    inner.file_jobs.contains_key(&session_id) || turn_running(inner, session_id)
}

fn prompt_held(inner: &State, session_id: SessionId) -> bool {
    inner.file_jobs.get(&session_id).is_some_and(|job| job.held_input.is_some())
}

fn turn_running(inner: &State, session_id: SessionId) -> bool {
    inner.in_flight.contains_key(&session_id)
        || inner.drivers.get(&session_id).is_some_and(|running| running.awaiting_turn)
        || inner.sessions.get(&session_id).is_some_and(|session| {
            matches!(session.status, SessionStatus::Running | SessionStatus::AwaitingPermission)
        })
}

// A prompt the driver rejects, or a compaction, can end without ever reporting a turn start.
fn settles_dispatch(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::TurnStarted
            | SessionEvent::TurnCompleted { .. }
            | SessionEvent::TurnInterrupted
            | SessionEvent::Compacted { .. }
            | SessionEvent::Error { .. }
    )
}

fn has_queued(inner: &State, session_id: SessionId) -> bool {
    inner.turn_queue.get(&session_id).is_some_and(|queued| !queued.is_empty())
}

fn queue_take_first(inner: &mut State, session_id: SessionId) -> Option<QueuedItem> {
    let queued = inner.turn_queue.get_mut(&session_id)?;
    (!queued.is_empty()).then(|| queued.remove(0).item)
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

// A compaction queued behind other prompts stays: those prompts grow the context again.
fn queue_drop_leading_compactions(inner: &mut State, session_id: SessionId) -> bool {
    let Some(queued) = inner.turn_queue.get_mut(&session_id) else {
        return false;
    };
    let leading = queued.iter().take_while(|item| matches!(item.item, QueuedItem::Compact)).count();
    queued.drain(..leading);
    leading > 0
}

fn queue_take_item(inner: &mut State, session_id: SessionId, id: &str) -> Option<QueuedItem> {
    let queued = inner.turn_queue.get_mut(&session_id)?;
    let position = queued.iter().position(|item| item.id == id)?;
    Some(queued.remove(position).item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chat_session::Effort;

    #[test]
    fn take_back_only_while_the_turn_has_no_answer() {
        let silent = [
            SessionEvent::TurnStarted,
            SessionEvent::Reasoning { message_id: "m".into(), text: Some("hmm".into()), tokens: None },
            SessionEvent::AssistantMessage { message_id: "m".into(), text: "  ".into() },
            SessionEvent::TurnInterrupted,
        ];
        assert!(!turn_has_output(silent.iter()));
        let spoke = [SessionEvent::AssistantMessage { message_id: "m".into(), text: "Hi".into() }];
        assert!(turn_has_output(spoke.iter()));
        let tool = [SessionEvent::ToolCall {
            call_id: "c".into(),
            kind: chat_session::ToolKind::Command,
            title: "ls".into(),
            input: serde_json::Value::Null,
        }];
        assert!(turn_has_output(tool.iter()));
        let steered = [SessionEvent::UserMessage { text: "more".into(), images: Vec::new() }];
        assert!(turn_has_output(steered.iter()));
    }

    #[test]
    fn notes_prefix_is_stripped_alone_and_after_a_handoff() {
        let notes = wrap_notes_context("- \"Todo\": /n/a.md");
        let alone = with_handoff(&notes, "append this");
        assert_eq!(strip_notes_context(strip_handoff(&alone)), "append this");
        let seed = "[Conversation handoff]\nUser: hi";
        let both = with_handoff(&format!("{seed}\n\n{notes}"), "append this");
        assert_eq!(strip_notes_context(strip_handoff(&both)), "append this");
        assert_eq!(strip_notes_context("plain"), "plain");
    }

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
    fn coalescer_merges_reasoning_deltas_of_same_message() {
        let mut coalescer = DeltaCoalescer::new();
        let reasoning = |id: &str, text: &str| SessionEvent::Reasoning {
            message_id: id.into(),
            text: Some(text.into()),
            tokens: None,
        };
        assert!(coalescer.push(reasoning("m1", "th")).is_empty());
        assert!(coalescer.push(reasoning("m1", "ink")).is_empty());
        assert!(coalescer.push(reasoning("m2", "x")).is_empty());
        assert_eq!(coalescer.flush(), vec![reasoning("m1", "think"), reasoning("m2", "x")]);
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
            mcp_servers: Vec::new(),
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
            fork_targets: HashMap::new(),
            idle_generations: HashMap::new(),
            next_transition: 1,
            next_generation: 1,
            next_queue_id: 1,
            next_idle_generation: 1,
            open_checkpoints: HashMap::new(),
            file_jobs: HashMap::new(),
            file_gates: HashMap::new(),
            next_file_job: 1,
            tile_ids: HashMap::new(),
            last_notes_contexts: HashMap::new(),
            stale_drivers: HashSet::new(),
            next_selections: HashMap::new(),
        }
    }

    fn temp_data_dir(tag: &str) -> PathBuf {
        crate::test_scratch::scratch_path(&format!("panorama-chat-{tag}"))
    }

    #[test]
    fn queue_remove_and_take_work_on_queued_items() {
        let id = SessionId::new();
        let mut inner = empty_state(id);
        inner.turn_queue.entry(id).or_default().push(QueuedTurn {
            id: "q1".to_string(),
            item: QueuedItem::Turn(turn_request("one")),
        });
        inner.turn_queue.entry(id).or_default().push(QueuedTurn {
            id: "q2".to_string(),
            item: QueuedItem::Turn(turn_request("two")),
        });
        assert!(queue_remove_item(&mut inner, id, "q1"));
        assert!(!queue_remove_item(&mut inner, id, "q1"));
        assert_eq!(queued_prompts(&inner, id)[0].text, "two");
        let taken = queue_take_item(&mut inner, id, "q2");
        assert!(matches!(taken, Some(QueuedItem::Turn(request)) if request.text == "two"));
        assert!(queue_take_item(&mut inner, id, "q2").is_none());
    }

    #[tokio::test]
    async fn queued_prompts_survive_a_restart() {
        let dir = temp_data_dir("queue-restart");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let id = {
            let mgr = ChatSessions::open_with_starter(dir.clone(), echo_starter(recorded.clone())).unwrap();
            let opened = mgr
                .open(OpenRequest {
                    session_id: None,
                    cwd: dir.clone(),
                    tile_id: None,
                    selection: None,
                    resume: None,
                    after_seq: None,
                })
                .unwrap();
            let id = opened.session.id;
            let mut inner = mgr.inner.lock().unwrap();
            mgr.push_queued(&mut inner, id, turn_request("first"));
            mgr.push_queued(&mut inner, id, turn_request("second"));
            id
        };
        let mgr = ChatSessions::open_with_starter(dir.clone(), echo_starter(recorded.clone())).unwrap();
        {
            let mut inner = mgr.inner.lock().unwrap();
            let texts: Vec<String> = queued_prompts(&inner, id).into_iter().map(|prompt| prompt.text).collect();
            assert_eq!(texts, ["first", "second"]);
            mgr.push_queued(&mut inner, id, turn_request("third"));
            let ids: HashSet<String> = queued_prompts(&inner, id).into_iter().map(|prompt| prompt.id).collect();
            assert_eq!(ids.len(), 3, "restored ids must not be reused");
        }
        mgr.stop(id).unwrap();
        let mgr = ChatSessions::open_with_starter(dir.clone(), echo_starter(recorded)).unwrap();
        assert!(queued_prompts(&mgr.inner.lock().unwrap(), id).is_empty(), "stop clears the saved queue");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_compaction_shows_as_a_compact_prompt_entry() {
        let id = SessionId::new();
        let mut inner = empty_state(id);
        inner.turn_queue.entry(id).or_default().push(QueuedTurn {
            id: "q1".to_string(),
            item: QueuedItem::Compact,
        });
        assert_eq!(queued_prompts(&inner, id)[0].text, "/compact");
    }

    #[test]
    fn fork_turn_count_counts_turn_openers_only() {
        let user = |text: &str| SessionEvent::UserMessage { text: text.into(), images: vec![] };
        let started = || SessionEvent::TurnStarted;
        let done = || SessionEvent::TurnCompleted { usage: None, cost_usd: None };
        let rows: Vec<StoredEvent> = [
            user("first"),
            started(),
            done(),
            user("steered into first"),
            user("second"),
            started(),
            done(),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, event)| stored(index as u64 + 1, event))
        .collect();
        assert_eq!(fork_turn_count(&rows, 7), 2);
        assert_eq!(fork_turn_count(&rows, 3), 1);
        assert_eq!(fork_turn_count(&rows, 4), 1);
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
                    awaiting_turn: false,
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
    fn selecting_an_effort_updates_the_queue_and_marks_the_driver_for_restart() {
        let (mgr, id, _command_rx) = running_manager("select", SessionStatus::Running);
        mgr.send(id, turn_request("queued")).unwrap();
        let picked = |effort| AgentSelection { model: Some("m2".into()), effort, ..mgr.next_selection(id).unwrap() };

        mgr.select(id, picked(None)).unwrap();
        assert!(!mgr.inner.lock().unwrap().stale_drivers.contains(&id));

        mgr.select(id, picked(Some(Effort::Low))).unwrap();
        let inner = mgr.inner.lock().unwrap();
        let session = &inner.sessions[&id];
        assert_eq!((session.model.as_deref(), session.effort), (Some("m2"), Some(Effort::Low)));
        assert!(inner.stale_drivers.contains(&id));
        assert!(inner.drivers.contains_key(&id));
        let QueuedItem::Turn(request) = &inner.turn_queue[&id][0].item else { panic!("queued turn") };
        assert_eq!((request.selection.model.as_deref(), request.selection.effort), (Some("m2"), Some(Effort::Low)));
    }

    #[test]
    fn selecting_a_provider_waits_for_the_next_message_and_can_be_undone() {
        let (mgr, id, _command_rx) = running_manager("select-provider", SessionStatus::Running);
        mgr.send(id, turn_request("queued")).unwrap();
        let own = mgr.next_selection(id).unwrap();
        let codex = AgentSelection { provider: Provider::Codex, model: Some("gpt".into()), ..own.clone() };

        mgr.select(id, codex.clone()).unwrap();
        assert_eq!(mgr.next_selection(id), Some(codex));
        {
            let inner = mgr.inner.lock().unwrap();
            assert_eq!(inner.sessions[&id].provider, Provider::Claude);
            let QueuedItem::Turn(request) = &inner.turn_queue[&id][0].item else { panic!("queued turn") };
            assert_eq!(request.provider, Provider::Codex);
        }

        mgr.select(id, own.clone()).unwrap();
        assert_eq!(mgr.next_selection(id), Some(own));
        assert!(mgr.inner.lock().unwrap().next_selections.is_empty());
    }

    #[tokio::test]
    async fn the_message_after_a_provider_pick_hands_the_conversation_over() {
        let dir = temp_data_dir("select-handoff");
        let started = Arc::new(Mutex::new(Vec::new()));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (providers, echo) = (started.clone(), echo_starter(sent.clone()));
        let starter: DriverStarter = Arc::new(move |provider, account, request| {
            providers.lock().unwrap().push(provider);
            echo(provider, account, request)
        });
        let mgr = ChatSessions::open_with_starter(dir.clone(), starter).unwrap();
        let outcome = mgr
            .open(OpenRequest {
                session_id: None,
                cwd: dir.join("cwd"),
                tile_id: None,
                selection: None,
                resume: None,
                after_seq: None,
            })
            .unwrap();
        let id = outcome.session.id;
        let first = mgr.next_selection(id).unwrap();
        mgr.send(id, first.clone().into_turn("first question".into(), Vec::new())).unwrap();
        wait_for(|| {
            let done = !mgr.busy() && sent.lock().unwrap().len() == 1;
            (done && mgr.load_stored_blocking(id).unwrap().len() >= 3).then_some(())
        })
        .await
        .expect("first turn finished");

        let codex = AgentSelection { provider: Provider::Codex, model: Some("gpt".into()), ..first };
        mgr.select(id, codex.clone()).unwrap();
        mgr.send(id, codex.into_turn("second question".into(), Vec::new())).unwrap();
        wait_for(|| (sent.lock().unwrap().len() == 2).then_some(())).await.expect("second turn sent");

        assert_eq!(started.lock().unwrap().last(), Some(&Provider::Codex));
        let last = sent.lock().unwrap()[1].clone();
        assert!(last.contains("first question") && last.contains("second question"), "{last}");
        let inner = mgr.inner.lock().unwrap();
        assert_eq!(inner.sessions[&id].provider, Provider::Codex);
        assert!(inner.next_selections.is_empty());
    }

    #[test]
    fn steer_queued_promotes_a_queued_prompt_to_the_running_turn() {
        let (mgr, id, command_rx) = running_manager("steer-queued", SessionStatus::Running);
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.turn_queue.entry(id).or_default().push(QueuedTurn {
                id: "q7".to_string(),
                item: QueuedItem::Turn(turn_request("queued text")),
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
                item: QueuedItem::Turn(turn_request("pending text")),
            });
            inner.turn_queue.entry(id).or_default().push(QueuedTurn {
                id: "q4".to_string(),
                item: QueuedItem::Turn(turn_request("other text")),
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
                tile_id: None,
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
    fn compact_routes_to_the_running_driver_when_idle() {
        let (mgr, id, command_rx) = running_manager("compact-idle", SessionStatus::Idle);
        mgr.compact(id).unwrap();
        let command = command_rx.recv().unwrap();
        assert!(matches!(command, DriverCommand::Compact));
    }

    #[test]
    fn compact_queues_when_a_turn_is_running() {
        let (mgr, id, _command_rx) = running_manager("compact-busy", SessionStatus::Running);
        mgr.compact(id).unwrap();
        let inner = mgr.inner.lock().unwrap();
        let queue = queued_prompts(&inner, id);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "/compact");
    }

    #[test]
    fn auto_compaction_satisfies_a_queued_compact() {
        let (mgr, id, command_rx) = running_manager("compact-satisfied", SessionStatus::Running);
        mgr.compact(id).unwrap();
        mgr.send(id, turn_request("next prompt")).unwrap();
        mgr.compact(id).unwrap();
        let compacted = SessionEvent::Compacted { trigger: None, pre_tokens: None };
        assert!(mgr.handle_event_batch(id, 1, vec![compacted], None));
        let inner = mgr.inner.lock().unwrap();
        let texts: Vec<String> = queued_prompts(&inner, id).into_iter().map(|prompt| prompt.text).collect();
        assert_eq!(texts, ["next prompt", "/compact"]);
        assert!(command_rx.try_recv().is_err());
    }

    #[test]
    fn send_queues_on_the_server_while_a_turn_is_running() {
        let (mgr, id, command_rx) = running_manager("send-busy", SessionStatus::Running);
        mgr.send(id, turn_request("next prompt")).unwrap();
        assert!(command_rx.try_recv().is_err());
        let inner = mgr.inner.lock().unwrap();
        let queue = queued_prompts(&inner, id);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "next prompt");
    }

    fn queued_texts(mgr: &Arc<ChatSessions>, id: SessionId) -> Vec<String> {
        queued_prompts(&mgr.inner.lock().unwrap(), id).into_iter().map(|prompt| prompt.text).collect()
    }

    fn sent_texts(command_rx: &Receiver<DriverCommand>) -> Vec<String> {
        command_rx
            .try_iter()
            .map(|command| match command {
                DriverCommand::Send(input) => input.text,
                DriverCommand::Compact => "/compact".to_string(),
                _ => "other".to_string(),
            })
            .collect()
    }

    async fn next_sent(command_rx: &Receiver<DriverCommand>) -> Vec<String> {
        wait_for(|| Some(sent_texts(command_rx)).filter(|sent| !sent.is_empty())).await.unwrap_or_default()
    }

    async fn files_settled(mgr: &Arc<ChatSessions>, id: SessionId) {
        wait_for(|| (!mgr.inner.lock().unwrap().file_jobs.contains_key(&id)).then_some(())).await.expect("file job ended");
    }

    fn turn_completed() -> SessionEvent {
        SessionEvent::TurnCompleted { usage: None, cost_usd: None }
    }

    #[test]
    fn phone_alerts_cover_answers_and_prompts_but_not_compactions() {
        let (mgr, id, _command_rx) = running_manager("phone-alerts", SessionStatus::Running);
        let compacted = SessionEvent::Compacted { trigger: None, pre_tokens: None };
        let question = SessionEvent::QuestionRequested { request_id: "q1".into(), questions: Vec::new() };

        assert!(mgr.phone_alerts(id, &[SessionEvent::TurnStarted, assistant_msg("m1")], false).is_empty());
        assert_eq!(mgr.phone_alerts(id, &[turn_completed()], true), [turn_completed()]);
        assert!(mgr.phone_alerts(id, &[SessionEvent::TurnStarted, compacted, turn_completed()], true).is_empty());
        assert!(mgr.phone_alerts(id, &[assistant_msg("m2"), turn_completed()], false).is_empty(), "a queued prompt follows");
        assert!(mgr.phone_alerts(id, &[assistant_msg("m3"), SessionEvent::TurnInterrupted], true).is_empty());
        assert_eq!(mgr.phone_alerts(id, &[question.clone()], false), [question]);
    }

    #[tokio::test]
    async fn queued_prompts_leave_one_per_turn() {
        let (mgr, id, command_rx) = running_manager("queue-one-per-turn", SessionStatus::Running);
        mgr.send(id, turn_request("one")).unwrap();
        mgr.send(id, turn_request("two")).unwrap();
        mgr.compact(id).unwrap();
        mgr.send(id, turn_request("three")).unwrap();

        assert!(mgr.handle_event_batch(id, 1, vec![turn_completed()], None));
        assert_eq!(next_sent(&command_rx).await, ["one"]);
        assert_eq!(queued_texts(&mgr, id), ["two", "/compact", "three"]);
        assert!(mgr.busy(), "a dispatched prompt must hold back a brain swap");

        mgr.send(id, turn_request("four")).unwrap();
        assert!(sent_texts(&command_rx).is_empty(), "nothing leaves before the first turn starts");

        assert!(mgr.handle_event_batch(id, 1, vec![SessionEvent::TurnStarted], None));
        assert!(sent_texts(&command_rx).is_empty());
        assert!(mgr.handle_event_batch(id, 1, vec![turn_completed()], None));
        assert_eq!(next_sent(&command_rx).await, ["two"]);
        assert!(mgr.handle_event_batch(id, 1, vec![SessionEvent::TurnStarted, turn_completed()], None));
        assert_eq!(next_sent(&command_rx).await, ["/compact"]);
        assert_eq!(queued_texts(&mgr, id), ["three", "four"]);

        let compacted = SessionEvent::Compacted { trigger: None, pre_tokens: None };
        assert!(mgr.handle_event_batch(id, 1, vec![compacted], None));
        assert_eq!(next_sent(&command_rx).await, ["three"], "a compaction without a turn still releases the queue");
        assert_eq!(queued_texts(&mgr, id), ["four"]);
    }

    #[tokio::test]
    async fn a_rejected_prompt_does_not_strand_the_queue() {
        let (mgr, id, command_rx) = running_manager("queue-rejected", SessionStatus::Running);
        mgr.send(id, turn_request("bad image")).unwrap();
        mgr.send(id, turn_request("next")).unwrap();
        assert!(mgr.handle_event_batch(id, 1, vec![turn_completed()], None));
        assert_eq!(next_sent(&command_rx).await, ["bad image"]);
        let error = SessionEvent::Error { message: "Cannot read image".into(), class: None, resets_at: None };
        assert!(mgr.handle_event_batch(id, 1, vec![error], None));
        assert_eq!(next_sent(&command_rx).await, ["next"]);
        assert!(queued_texts(&mgr, id).is_empty());
    }

    #[tokio::test]
    async fn sending_while_idle_with_leftovers_keeps_the_order() {
        let (mgr, id, command_rx) = running_manager("queue-leftovers", SessionStatus::Idle);
        mgr.push_queued(&mut mgr.inner.lock().unwrap(), id, turn_request("old"));
        mgr.send(id, turn_request("new")).unwrap();
        assert_eq!(next_sent(&command_rx).await, ["old"]);
        assert_eq!(queued_texts(&mgr, id), ["new"]);
    }

    #[tokio::test]
    async fn sending_a_queued_prompt_now_puts_it_ahead_of_the_others() {
        let (mgr, id, command_rx) = running_manager("queue-send-now", SessionStatus::Idle);
        let last = {
            let mut inner = mgr.inner.lock().unwrap();
            for text in ["one", "two", "three"] {
                mgr.push_queued(&mut inner, id, turn_request(text));
            }
            let queue = queued_prompts(&inner, id);
            (queue[1].id.clone(), queue[2].id.clone())
        };
        mgr.steer_queued(id, last.1).unwrap();
        assert_eq!(next_sent(&command_rx).await, ["three"]);
        mgr.steer_queued(id, last.0).unwrap();
        assert_eq!(queued_texts(&mgr, id), ["two", "one"]);
    }

    #[test]
    fn compact_is_rejected_for_antigravity() {
        let (mgr, id, _command_rx) = running_manager("compact-acp", SessionStatus::Idle);
        {
            let mut inner = mgr.inner.lock().unwrap();
            if let Some(session) = inner.sessions.get_mut(&id) {
                session.provider = Provider::Antigravity;
            }
        }
        assert!(mgr.compact(id).is_err());
    }

    #[tokio::test]
    async fn a_slow_file_job_holds_only_its_own_chat() {
        let (mgr, id, command_rx) = running_manager("file-job", SessionStatus::Idle);
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        let slow_git = gate.clone().lock_owned().await;
        mgr.inner.lock().unwrap().file_gates.insert(id, gate);

        mgr.send(id, turn_request("held")).unwrap();
        mgr.send(id, turn_request("next")).unwrap();
        assert!(mgr.inner.try_lock().is_ok(), "the shared lock must be free while git runs");
        assert!(mgr.busy(), "a held prompt must hold back a brain swap");
        assert!(sent_texts(&command_rx).is_empty(), "the prompt waits for its snapshot");
        assert_eq!(queued_texts(&mgr, id), ["next"]);

        drop(slow_git);
        assert_eq!(next_sent(&command_rx).await, ["held"]);
        assert_eq!(queued_texts(&mgr, id), ["next"]);
    }

    #[tokio::test]
    async fn interrupting_a_held_prompt_reaches_the_driver_after_it() {
        let (mgr, id, command_rx) = running_manager("file-job-interrupt", SessionStatus::Idle);
        mgr.send(id, turn_request("held")).unwrap();
        mgr.interrupt(id).unwrap();
        files_settled(&mgr, id).await;
        assert_eq!(sent_texts(&command_rx), ["held", "other"]);
    }

    #[tokio::test]
    async fn a_turn_is_checkpointed_and_reverted_in_a_repo() {
        let dir = temp_data_dir("file-job-repo");
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(chat_process::hidden_command("git").arg("-C").arg(&repo).arg("init").output().unwrap().status.success());
        let file = repo.join("a.txt");
        std::fs::write(&file, "before\n").unwrap();
        let edited = file.clone();
        let starter: DriverStarter = Arc::new(move |_, _, _| {
            let (events_tx, events_rx) = mpsc::channel();
            let (command_tx, command_rx) = mpsc::channel();
            let edited = edited.clone();
            thread::spawn(move || {
                while let Ok(command) = command_rx.recv() {
                    let DriverCommand::Send(input) = command else { continue };
                    std::fs::write(&edited, "after\n").unwrap();
                    let _ = events_tx.send(SessionEvent::UserMessage { text: input.text, images: Vec::new() });
                    let _ = events_tx.send(SessionEvent::TurnStarted);
                    let _ = events_tx.send(turn_completed());
                }
            });
            Ok(DriverSession::new(events_rx, command_tx))
        });
        let mgr = ChatSessions::open_with_starter(dir.join("data"), starter).unwrap();
        let request = OpenRequest { session_id: None, cwd: repo, tile_id: None, selection: None, resume: None, after_seq: None };
        let id = mgr.open(request).unwrap().session.id;
        mgr.send(id, turn_request("edit")).unwrap();

        let stats = wait_for(|| {
            mgr.load_stored_blocking(id).unwrap().into_iter().find_map(|event| match event {
                SessionEvent::Checkpoint { turn, files, .. } => Some((turn, files)),
                _ => None,
            })
        });
        assert_eq!(stats.await, Some((0, 1)));

        let reverter = mgr.clone();
        tokio::task::spawn_blocking(move || reverter.revert(id, 0, RevertTarget::Both)).await.unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), "before");
        assert!(mgr.load_stored_blocking(id).unwrap().is_empty());
        files_settled(&mgr, id).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stopping_drops_a_held_prompt() {
        let (mgr, id, command_rx) = running_manager("file-job-stop", SessionStatus::Idle);
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        let slow_git = gate.clone().lock_owned().await;
        mgr.inner.lock().unwrap().file_gates.insert(id, gate.clone());
        mgr.send(id, turn_request("held")).unwrap();
        mgr.stop(id).unwrap();
        assert!(!mgr.busy());
        drop(slow_git);
        let _finished = gate.lock().await;
        assert!(!sent_texts(&command_rx).contains(&"held".to_string()));
    }

    fn echo_starter(recorded: Arc<Mutex<Vec<String>>>) -> DriverStarter {
        let recorder = recorded.clone();
        Arc::new(move |_: Provider, _: Option<&str>, _: StartRequest| {
            let (events_tx, events_rx) = mpsc::channel();
            let (command_tx, command_rx) = mpsc::channel();
            let recorder = recorder.clone();
            thread::spawn(move || {
                while let Ok(command) = command_rx.recv() {
                    match command {
                        DriverCommand::Send(input) => {
                            recorder.lock().unwrap().push(format!("send:{}", input.text));
                            let _ = events_tx.send(SessionEvent::UserMessage {
                                text: input.text.clone(),
                                images: Vec::new(),
                            });
                            let _ = events_tx.send(SessionEvent::TurnStarted);
                            let _ = events_tx.send(SessionEvent::TurnCompleted {
                                usage: None,
                                cost_usd: None,
                            });
                        }
                        DriverCommand::Compact => {
                            recorder.lock().unwrap().push("compact".to_string());
                        }
                        DriverCommand::Shutdown => break,
                        _ => {}
                    }
                }
            });
            Ok(DriverSession::new(events_rx, command_tx))
        })
    }

    async fn wait_for<T>(mut probe: impl FnMut() -> Option<T>) -> Option<T> {
        for _ in 0..400 {
            if let Some(value) = probe() {
                return Some(value);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        None
    }

    #[tokio::test]
    async fn an_idle_driver_is_releasable_only_once_nobody_watches() {
        let dir = temp_data_dir("release-unwatched");
        let mgr = ChatSessions::open_with_starter(dir.clone(), echo_starter(Arc::new(Mutex::new(Vec::new())))).unwrap();
        let outcome = mgr
            .open(OpenRequest {
                session_id: None,
                cwd: dir.join("cwd"),
                tile_id: None,
                selection: None,
                resume: None,
                after_seq: None,
            })
            .unwrap();
        let id = outcome.session.id;
        let warmed = wait_for(|| mgr.inner.lock().unwrap().drivers.contains_key(&id).then_some(())).await;
        assert!(warmed.is_some(), "opening an idle chat never started its driver");
        assert!(!releasable(&mgr.inner.lock().unwrap(), id), "a watched driver must stay");
        drop(outcome.rx);
        assert!(releasable(&mgr.inner.lock().unwrap(), id));
    }

    #[tokio::test]
    async fn the_turn_after_a_selected_effort_runs_on_a_restarted_driver() {
        let dir = temp_data_dir("select-restart");
        let started = Arc::new(Mutex::new(Vec::new()));
        let (efforts, echo) = (started.clone(), echo_starter(Arc::new(Mutex::new(Vec::new()))));
        let starter: DriverStarter = Arc::new(move |provider, account, request| {
            efforts.lock().unwrap().push(request.effort);
            echo(provider, account, request)
        });
        let mgr = ChatSessions::open_with_starter(dir.clone(), starter).unwrap();
        let outcome = mgr
            .open(OpenRequest {
                session_id: None,
                cwd: dir.join("cwd"),
                tile_id: None,
                selection: None,
                resume: None,
                after_seq: None,
            })
            .unwrap();
        let id = outcome.session.id;
        wait_for(|| mgr.inner.lock().unwrap().drivers.contains_key(&id).then_some(())).await.expect("driver started");

        let selection = AgentSelection { effort: Some(Effort::High), ..mgr.next_selection(id).unwrap() };
        mgr.select(id, selection.clone()).unwrap();
        mgr.send(id, selection.into_turn("hi".into(), Vec::new())).unwrap();

        wait_for(|| (started.lock().unwrap().len() == 2).then_some(())).await.expect("driver restarted");
        assert_eq!(*started.lock().unwrap(), [None, Some(Effort::High)]);
        assert!(!mgr.inner.lock().unwrap().stale_drivers.contains(&id));
    }

    #[tokio::test]
    async fn resuming_a_conversation_with_a_live_driver_attaches_to_it() {
        let dir = temp_data_dir("resume-live");
        let mgr = ChatSessions::open_with_starter(dir.clone(), echo_starter(Arc::new(Mutex::new(Vec::new())))).unwrap();
        let resume_request = |provider_session_id: &str| OpenRequest {
            session_id: None,
            cwd: dir.join("cwd"),
            tile_id: None,
            selection: None,
            resume: Some((Provider::Claude, provider_session_id.to_string())),
            after_seq: None,
        };
        let first = mgr.open(resume_request("conv-1")).unwrap().session.id;
        let running = wait_for(|| mgr.inner.lock().unwrap().drivers.contains_key(&first).then_some(())).await;
        assert!(running.is_some(), "the driver never started");

        assert_eq!(mgr.open(resume_request("conv-1")).unwrap().session.id, first);
        assert_ne!(mgr.open(resume_request("conv-2")).unwrap().session.id, first);
    }

    #[tokio::test]
    async fn fork_copies_events_up_to_the_turn_and_seeds_a_handoff() {
        let dir = temp_data_dir("fork");
        let recorded: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let mgr = ChatSessions::open_with_starter(dir.clone(), echo_starter(recorded)).unwrap();
        let outcome = mgr
            .open(OpenRequest {
                session_id: None,
                cwd: dir.join("cwd"),
                tile_id: None,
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
        let warmed = wait_for(|| mgr.inner.lock().unwrap().drivers.contains_key(&id).then_some(())).await;
        assert!(warmed.is_some(), "opening an idle chat never started its driver");
        mgr.send(id, turn_request("hello world")).unwrap();
        let settled = wait_for(|| {
            let completed = mgr
                .load_stored_rows_blocking(id)
                .ok()?
                .iter()
                .any(|row| matches!(row.event, SessionEvent::TurnCompleted { .. }));
            let inner = mgr.inner.lock().unwrap();
            inner
                .sessions
                .get(&id)
                .is_some_and(|session| completed && matches!(session.status, SessionStatus::Idle))
                .then_some(())
        })
        .await;
        assert!(settled.is_some(), "the echo turn never settled");

        let mut receiver = mgr
            .inner
            .lock()
            .unwrap()
            .channels
            .get(&id)
            .map(|sender| sender.subscribe())
            .expect("session channel");
        let new_id = mgr.fork(id, 0).unwrap();

        {
            let inner = mgr.inner.lock().unwrap();
            assert!(inner.sessions.contains_key(&new_id));
        }

        let frame = loop {
            match receiver.recv().await.unwrap() {
                Frame::Session { .. } => continue,
                frame => break frame,
            }
        };
        assert!(matches!(frame, Frame::Forked { session_id, .. } if session_id == new_id.to_string()));

        {
            let inner = mgr.inner.lock().unwrap();
            let session = inner.sessions.get(&new_id).cloned().expect("forked session");
            assert_eq!(session.provider, Provider::Claude);
            assert_eq!(session.cwd, dir.join("cwd"));
            assert!(session.provider_session_id.is_none());
            let seed = inner.seed_contexts.get(&new_id).cloned().expect("fork seed");
            assert!(seed.contains("hello world"));
        }

        let rows = wait_for(|| mgr.load_stored_rows_blocking(new_id).ok().filter(|rows| !rows.is_empty()))
            .await
            .expect("forked session events");
        assert!(rows
            .iter()
            .any(|row| matches!(&row.event, SessionEvent::UserMessage { text, .. } if text == "hello world")));
    }

    #[tokio::test]
    async fn fork_of_a_codex_session_targets_the_native_thread() {
        let dir = temp_data_dir("fork-codex");
        let mgr = ChatSessions::open_with_starter(
            dir.clone(),
            Arc::new(|_, _, _| Err(DriverError::Unavailable("unused".into()))),
        )
        .unwrap();
        let id = SessionId::new();
        let mut session = session_stub(id, SessionStatus::Idle);
        session.provider = Provider::Codex;
        session.provider_session_id = Some("thr-1".to_string());
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.sessions.insert(id, session.clone());
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        mgr.send_store(StoreCommand::CreateSession(session));
        let events = vec![
            SessionEvent::UserMessage { text: "first".into(), images: vec![] },
            SessionEvent::TurnStarted,
            SessionEvent::TurnCompleted { usage: None, cost_usd: None },
            SessionEvent::UserMessage { text: "second".into(), images: vec![] },
            SessionEvent::TurnStarted,
            SessionEvent::TurnCompleted { usage: None, cost_usd: None },
        ];
        mgr.send_store(StoreCommand::AppendEvents {
            session_id: id,
            events,
            reply: Some(reply_tx),
        });
        reply_rx.recv().unwrap().unwrap();

        let new_id = mgr.fork(id, 0).unwrap();
        {
            let inner = mgr.inner.lock().unwrap();
            let target = inner.fork_targets.get(&new_id).cloned().expect("fork target");
            assert_eq!(target.thread_id, "thr-1");
            assert_eq!(target.turn_count, 1);
            assert!(!inner.seed_contexts.contains_key(&new_id));
        }
        let rows = mgr.load_stored_rows_blocking(new_id).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(matches!(&rows[0].event, SessionEvent::UserMessage { text, .. } if text == "first"));
        assert!(matches!(&rows[2].event, SessionEvent::TurnCompleted { .. }));
    }

    #[test]
    fn prompt_at_counts_only_user_messages() {
        let user = |text: &str| SessionEvent::UserMessage { text: text.into(), images: vec![] };
        let rows = [
            stored(2, user("first")),
            stored(3, SessionEvent::TurnStarted),
            stored(7, user("second")),
        ];
        assert_eq!(prompt_at(&rows, 2), Some((0, "first".to_string(), vec![])));
        assert_eq!(prompt_at(&rows, 7), Some((1, "second".to_string(), vec![])));
        assert_eq!(prompt_at(&rows, 3), None);
        assert_eq!(prompt_at(&rows, 9), None);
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

    fn tool_call(call_id: &str) -> SessionEvent {
        SessionEvent::ToolCall {
            call_id: call_id.to_string(),
            kind: chat_session::ToolKind::FileRead,
            title: "t".to_string(),
            input: serde_json::json!({}),
        }
    }

    fn tool_result(call_id: &str, is_error: bool) -> SessionEvent {
        SessionEvent::ToolResult {
            call_id: call_id.to_string(),
            output: "out".to_string(),
            is_error,
        }
    }

    fn assistant_msg(message_id: &str) -> SessionEvent {
        SessionEvent::AssistantMessage {
            message_id: message_id.to_string(),
            text: "hello".to_string(),
        }
    }

    #[test]
    fn backfill_skips_events_already_stored_after_the_anchor() {
        let stored_rows = vec![
            stored(1, tool_call("c1")),
            stored(2, tool_result("c1", false)),
            stored(3, assistant_msg("m1")),
        ];
        let transcript = vec![tool_call("c1"), tool_result("c1", false), assistant_msg("m1"), assistant_msg("m2")];
        assert_eq!(backfill_from_transcript(&stored_rows, transcript), vec![assistant_msg("m2")]);
    }

    #[test]
    fn turn_closes_as_interrupted_when_a_tool_follows_the_last_answer() {
        let events = vec![SessionEvent::TurnStarted, assistant_msg("m1"), tool_call("c1"), tool_result("c1", false)];
        assert_eq!(close_turn_event(&events, false), Some(SessionEvent::TurnInterrupted));
        let finished = vec![SessionEvent::TurnStarted, tool_call("c1"), tool_result("c1", false), assistant_msg("m1")];
        assert!(matches!(close_turn_event(&finished, false), Some(SessionEvent::TurnCompleted { .. })));
    }

    #[test]
    fn backfill_returns_empty_when_no_anchor_in_stored() {
        let stored_rows = vec![stored(1, SessionEvent::TurnStarted)];
        let transcript = vec![tool_call("c1"), tool_result("c1", false)];
        let result = backfill_from_transcript(&stored_rows, transcript);
        assert!(result.is_empty());
    }

    #[test]
    fn backfill_returns_tail_after_anchor_excluding_user_messages() {
        let stored_rows = vec![
            stored(1, SessionEvent::TurnStarted),
            stored(2, tool_call("c1")),
        ];
        let transcript = vec![
            tool_call("c1"),
            tool_result("c1", false),
            assistant_msg("m1"),
            SessionEvent::UserMessage { text: "new".into(), images: vec![] },
            tool_call("c2"),
        ];
        let result = backfill_from_transcript(&stored_rows, transcript);
        assert_eq!(result.len(), 2);
        assert!(matches!(&result[0], SessionEvent::ToolResult { call_id, .. } if call_id == "c1"));
        assert!(matches!(&result[1], SessionEvent::AssistantMessage { .. }));
    }

    #[test]
    fn backfill_returns_empty_when_anchor_not_found_in_transcript() {
        let stored_rows = vec![
            stored(1, SessionEvent::TurnStarted),
            stored(2, tool_call("c99")),
        ];
        let transcript = vec![tool_call("c1"), tool_result("c1", false)];
        let result = backfill_from_transcript(&stored_rows, transcript);
        assert!(result.is_empty());
    }

    #[test]
    fn stale_session_with_open_tool_call_and_no_transcript_gets_error_and_interrupted() {
        let dir = temp_data_dir("stale-reconcile");
        let mgr = ChatSessions::open_with_starter(
            dir.clone(),
            Arc::new(|_, _, _| Err(DriverError::Unavailable("unused".into()))),
        )
        .unwrap();
        let id = SessionId::new();
        let mut session = session_stub(id, SessionStatus::Running);
        session.provider_session_id = Some("psid-1".to_string());
        session.cwd = dir.clone();
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.sessions.insert(id, session.clone());
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        mgr.send_store(StoreCommand::CreateSession(session));
        let events_in = vec![
            SessionEvent::TurnStarted,
            tool_call("c1"),
        ];
        mgr.send_store(StoreCommand::AppendEvents {
            session_id: id,
            events: events_in,
            reply: Some(reply_tx),
        });
        reply_rx.recv().unwrap().unwrap();

        mgr.open(OpenRequest {
            session_id: Some(id),
            cwd: dir.clone(),
            tile_id: None,
            selection: None,
            resume: None,
            after_seq: None,
        })
        .unwrap();

        let rows = mgr.load_stored_rows_blocking(id).unwrap();
        let events: Vec<&SessionEvent> = rows.iter().map(|r| &r.event).collect();
        let has_error_result = events.iter().any(|e| {
            matches!(e, SessionEvent::ToolResult { call_id, is_error, .. } if call_id == "c1" && *is_error)
        });
        let has_interrupted = events.iter().any(|e| matches!(e, SessionEvent::TurnInterrupted));
        assert!(has_error_result, "expected interrupted ToolResult for c1");
        assert!(has_interrupted, "expected TurnInterrupted");
    }

    #[test]
    fn busy_returns_false_with_no_drivers_or_in_flight() {
        let dir = temp_data_dir("busy-false");
        let mgr = ChatSessions::open_with_starter(
            dir,
            Arc::new(|_, _, _| Err(DriverError::Unavailable("unused".into()))),
        )
        .unwrap();
        assert!(!mgr.busy());
    }

    #[tokio::test]
    async fn start_fresh_copies_selection_and_returns_new_id() {
        let dir = temp_data_dir("start-fresh");
        let mgr = ChatSessions::open_with_starter(
            dir.clone(),
            Arc::new(|_, _, _| Err(DriverError::Unavailable("unused".into()))),
        )
        .unwrap();
        let outcome = mgr
            .open(OpenRequest {
                session_id: None,
                cwd: dir.join("cwd"),
                tile_id: None,
                selection: Some(AgentSelection {
                    provider: Provider::Claude,
                    account: None,
                    model: Some("claude-test".to_string()),
                    effort: None,
                    permission_mode: PermissionMode::Ask,
                    fast: false,
                }),
                resume: None,
                after_seq: None,
            })
            .unwrap();
        let old_id = outcome.session.id;
        let new_id = mgr.start_fresh(old_id, None).unwrap();
        assert_ne!(old_id, new_id);
        let sessions = mgr.list();
        assert!(sessions.iter().any(|s| s.id == new_id));
        let new_session = sessions.iter().find(|s| s.id == new_id).unwrap();
        assert_eq!(new_session.provider, Provider::Claude);
        assert_eq!(new_session.model, Some("claude-test".to_string()));
        assert_eq!(new_session.cwd, dir.join("cwd"));
    }
}