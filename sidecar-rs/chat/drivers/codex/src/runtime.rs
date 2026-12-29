use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, BufWriter, Write};
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use chat_session::relay::{
    self, CursorTracker, Reattached, RelayClient, RelayExit, RelayLaunch, RelayTarget, RelayedProcess, read_bounded_line,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use chat_session::{
    CompactionTrigger, Driver, DriverCommand, DriverError, DriverSession, ForkSpec,
    PermissionDecision, SessionEvent, StartRequest, UserInput,
};

use crate::protocol::{
    IncomingMessage, RequestId, approval_response, initialize_request, initialized_notification,
    parse_message, thread_compact_start_request, thread_fork_request, thread_resume_request,
    thread_revert_request, thread_start_request, thread_turns_list_request, turn_interrupt_request,
    turn_start_request, turn_steer_request, user_input_response,
};
use crate::translate::{PendingQuestion, TranslatorState, translate_message};

const STDOUT_LINE_LIMIT: usize = 8 * 1024 * 1024;
const STDERR_LINE_LIMIT: usize = 64 * 1024;
const STDERR_TAIL_LIMIT: usize = 20;

#[derive(Debug, Clone)]
pub struct CodexDriver {
    program: String,
}

impl CodexDriver {
    pub fn new() -> Self {
        Self {
            program: "codex".to_string(),
        }
    }

    pub fn with_program(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
        }
    }

    // The app-server runs under a relay process, so it outlives this process and `reattach` can pick it up again.
    pub fn start_relayed(&self, request: StartRequest, target: RelayTarget) -> Result<DriverSession, DriverError> {
        let client = relay::launch(RelayLaunch {
            target,
            program: chat_process::resolve_program(&self.program).unwrap_or_else(|| self.program.clone().into()),
            args: vec!["app-server".to_string()],
            cwd: request.cwd.clone(),
            env: request.env.clone(),
            strip_env: Vec::new(),
        })
        .map_err(|err| DriverError::Unavailable(format!("failed to spawn {}: {err}", self.program)))?;
        run_relayed(client, DriverState::new(request), false)
    }

    pub fn reattach(record: &std::path::Path) -> Result<Reattached, DriverError> {
        reattach(record)
    }
}

impl Default for CodexDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
struct ExitResult {
    success: bool,
    code: Option<i32>,
    description: String,
}

impl From<ExitStatus> for ExitResult {
    fn from(status: ExitStatus) -> Self {
        Self {
            success: status.success(),
            code: status.code(),
            description: status.to_string(),
        }
    }
}

impl From<RelayExit> for ExitResult {
    fn from(exit: RelayExit) -> Self {
        Self { success: exit.success, code: exit.code, description: exit.description }
    }
}

enum ChildProcess {
    Real(Child),
    Relayed(RelayedProcess),
    #[cfg(test)]
    Fake(tests::FakeProcess),
}

impl ChildProcess {
    fn try_wait(&mut self) -> std::io::Result<Option<ExitResult>> {
        match self {
            Self::Real(child) => child.try_wait().map(|status| status.map(ExitResult::from)),
            Self::Relayed(relayed) => Ok(relayed.exit().map(ExitResult::from)),
            #[cfg(test)]
            Self::Fake(fake) => fake.try_wait(),
        }
    }

    fn kill(&mut self) -> std::io::Result<()> {
        match self {
            Self::Real(child) => child.kill(),
            Self::Relayed(relayed) => relayed.handle.kill(),
            #[cfg(test)]
            Self::Fake(fake) => fake.kill(),
        }
    }

    fn wait(&mut self) -> std::io::Result<ExitResult> {
        match self {
            Self::Real(child) => child.wait().map(ExitResult::from),
            Self::Relayed(relayed) => relayed.wait().map(ExitResult::from),
            #[cfg(test)]
            Self::Fake(fake) => fake.wait(),
        }
    }
}

impl ChildProcess {
    fn relayed_stderr(&self) -> Option<String> {
        match self {
            Self::Relayed(relayed) => relayed.stderr(),
            _ => None,
        }
    }

    // The relay keeps an exited program's last output until someone has taken it.
    fn release(&self) {
        if let Self::Relayed(relayed) = self {
            let _ = relayed.handle.release();
        }
    }
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Driver for CodexDriver {
    fn start(&self, request: StartRequest) -> Result<DriverSession, DriverError> {
        let mut command = chat_process::hidden_command(&self.program);
        command
            .envs(request.env.iter().map(|(key, value)| (key, value)))
            .arg("app-server")
            .current_dir(&request.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|err| {
            DriverError::Unavailable(format!("failed to spawn {}: {err}", self.program))
        })?;

        let Some(stdin) = child.stdin.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable(
                "codex stdin pipe unavailable".to_string(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable(
                "codex stdout pipe unavailable".to_string(),
            ));
        };
        let Some(stderr) = child.stderr.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable(
                "codex stderr pipe unavailable".to_string(),
            ));
        };

        let (event_tx, event_rx) = mpsc::channel();
        let (command_tx, command_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();

        if let Err(err) = spawn_stdout_reader(stdout, internal_tx.clone()) {
            kill_and_reap(&mut child);
            return Err(err);
        }
        if let Err(err) = spawn_command_forwarder(command_rx, internal_tx.clone()) {
            kill_and_reap(&mut child);
            return Err(err);
        }
        let stderr_handle = match spawn_stderr_collector(stderr, internal_tx) {
            Ok(handle) => handle,
            Err(err) => {
                kill_and_reap(&mut child);
                return Err(err);
            }
        };

        let coordinator = CodexCoordinator::new(
            ChildProcess::Real(child),
            BufWriter::new(stdin),
            Some(stderr_handle),
            CoordinatorConfig { event_tx, request },
        );

        thread::Builder::new()
            .name("codex-coordinator".to_string())
            .spawn(move || coordinator.run(internal_rx))
            .map_err(|err| {
                DriverError::Unavailable(format!("failed to spawn codex coordinator thread: {err}"))
            })?;

        Ok(DriverSession::new(event_rx, command_tx))
    }
}

fn run_relayed(client: RelayClient, state: DriverState, restored: bool) -> Result<DriverSession, DriverError> {
    let (event_tx, event_rx) = mpsc::channel();
    let (command_tx, command_rx) = mpsc::channel();
    let (internal_tx, internal_rx) = mpsc::channel();
    let handle = client.handle.clone();
    if let Err(err) = spawn_command_forwarder(command_rx, internal_tx.clone()) {
        let _ = handle.kill();
        return Err(err);
    }
    let process =
        RelayedProcess::follow(client, internal_tx, InternalEvent::RelayLine, InternalEvent::StdoutClosed);
    let config = CoordinatorConfig { event_tx, request: state.request.clone() };
    let mut coordinator = CodexCoordinator::new(ChildProcess::Relayed(process), handle.input(), None, config);
    coordinator.state = state;
    coordinator.cursor = CursorTracker::enabled();
    let spawned = thread::Builder::new()
        .name("codex-coordinator".to_string())
        .spawn(move || if restored { coordinator.serve(internal_rx) } else { coordinator.run(internal_rx) });
    if let Err(err) = spawned {
        let _ = handle.kill();
        return Err(DriverError::Unavailable(format!("failed to spawn codex coordinator thread: {err}")));
    }
    Ok(DriverSession::new(event_rx, command_tx).committing_to(handle))
}

fn reattach(record: &std::path::Path) -> Result<Reattached, DriverError> {
    let (client, state) = relay::attach_with_state::<DriverState>(record)?;
    let Some(mut state) = state else {
        let _ = client.handle.kill();
        return Err(DriverError::Unavailable("the previous process left before the handshake".to_string()));
    };
    // requests written after the last cursor already used the next few ids
    state.next_request_id += REATTACH_REQUEST_GAP;
    let busy = state.busy();
    let awaiting_answer = state.awaiting_answer();
    let awaiting_permission = awaiting_answer || state.awaiting_permission();
    let session = run_relayed(client, state, true)?;
    Ok(Reattached { session, busy, awaiting_permission, awaiting_answer })
}

enum InternalEvent {
    StdoutLine(String),
    RelayLine(u64, String),
    StdoutReadError(String),
    StderrReadError(String),
    StdoutClosed,
    Command(DriverCommand),
    CommandsClosed,
}

fn spawn_stdout_reader(stdout: ChildStdout, tx: Sender<InternalEvent>) -> Result<(), DriverError> {
    thread::Builder::new()
        .name("codex-stdout".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_bounded_line(&mut reader, STDOUT_LINE_LIMIT) {
                    Ok(Some(line)) => {
                        if tx.send(InternalEvent::StdoutLine(line)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        drop(tx.send(InternalEvent::StdoutReadError(err.to_string())));
                        return;
                    }
                }
            }
            drop(tx.send(InternalEvent::StdoutClosed));
        })
        .map(|_| ())
        .map_err(|err| {
            DriverError::Unavailable(format!("failed to spawn codex stdout thread: {err}"))
        })
}

fn spawn_command_forwarder(
    rx: Receiver<DriverCommand>,
    tx: Sender<InternalEvent>,
) -> Result<(), DriverError> {
    thread::Builder::new()
        .name("codex-commands".to_string())
        .spawn(move || {
            while let Ok(command) = rx.recv() {
                if tx.send(InternalEvent::Command(command)).is_err() {
                    return;
                }
            }
            drop(tx.send(InternalEvent::CommandsClosed));
        })
        .map(|_| ())
        .map_err(|err| {
            DriverError::Unavailable(format!("failed to spawn codex command thread: {err}"))
        })
}

fn spawn_stderr_collector(
    stderr: ChildStderr,
    tx: Sender<InternalEvent>,
) -> Result<JoinHandle<VecDeque<String>>, DriverError> {
    thread::Builder::new()
        .name("codex-stderr".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut tail = VecDeque::with_capacity(STDERR_TAIL_LIMIT);
            loop {
                match read_bounded_line(&mut reader, STDERR_LINE_LIMIT) {
                    Ok(Some(line)) => {
                        if tail.len() == STDERR_TAIL_LIMIT {
                            tail.pop_front();
                        }
                        tail.push_back(line);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        drop(tx.send(InternalEvent::StderrReadError(err.to_string())));
                        break;
                    }
                }
            }
            tail
        })
        .map_err(|err| {
            DriverError::Unavailable(format!("failed to spawn codex stderr thread: {err}"))
        })
}

#[derive(Deserialize)]
struct ThreadResponseResult {
    thread: ThreadResponseId,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
struct ThreadResponseId {
    id: String,
}

struct CoordinatorConfig {
    event_tx: Sender<SessionEvent>,
    request: StartRequest,
}

enum CorrelationOutcome {
    Continue,
    RetryNextTurn,
    Stop,
}

const REATTACH_REQUEST_GAP: i64 = 1000;

// What a new process needs to continue a running conversation from the relay's cursor.
#[derive(Serialize, Deserialize)]
struct DriverState {
    request: StartRequest,
    translator: TranslatorState,
    next_request_id: i64,
    init_request_id: Option<i64>,
    thread_request_id: Option<i64>,
    active_turn_request_id: Option<i64>,
    interrupt_request_id: Option<i64>,
    interrupt_pending: bool,
    interrupted_turn_id: Option<String>,
    pending_approvals: HashMap<String, RequestId>,
    pending_questions: HashMap<String, PendingQuestion>,
    steer_request_id: Option<i64>,
    queued_inputs: VecDeque<UserInput>,
    ready: bool,
    turn_in_flight: bool,
    rollback_request_id: Option<i64>,
    rollback_turn_index: usize,
    rollback_phase: u8,
    fork_spec: Option<ForkSpec>,
    fork_turns_request_id: Option<i64>,
    fork_request_id: Option<i64>,
    compact_request_id: Option<i64>,
}

impl DriverState {
    fn new(request: StartRequest) -> Self {
        Self {
            translator: TranslatorState::new(request.permission_mode),
            request,
            next_request_id: 1,
            init_request_id: None,
            thread_request_id: None,
            active_turn_request_id: None,
            interrupt_request_id: None,
            interrupt_pending: false,
            interrupted_turn_id: None,
            pending_approvals: HashMap::new(),
            pending_questions: HashMap::new(),
            steer_request_id: None,
            queued_inputs: VecDeque::new(),
            ready: false,
            turn_in_flight: false,
            rollback_request_id: None,
            rollback_turn_index: 0,
            rollback_phase: 0,
            fork_spec: None,
            fork_turns_request_id: None,
            fork_request_id: None,
            compact_request_id: None,
        }
    }

    fn busy(&self) -> bool {
        self.turn_in_flight || self.translator.active_turn_id().is_some() || !self.queued_inputs.is_empty()
    }

    fn awaiting_permission(&self) -> bool {
        !self.pending_approvals.is_empty()
    }

    fn awaiting_answer(&self) -> bool {
        !self.pending_questions.is_empty()
    }
}

struct CodexCoordinator<W: Write> {
    child: ChildProcess,
    stdin: Option<W>,
    stderr_handle: Option<JoinHandle<VecDeque<String>>>,
    event_tx: Sender<SessionEvent>,
    state: DriverState,
    cursor: CursorTracker,
    stdout_closed: bool,
    shutting_down: bool,
}

impl<W: Write> CodexCoordinator<W> {
    fn new(
        child: ChildProcess,
        stdin: W,
        stderr_handle: Option<JoinHandle<VecDeque<String>>>,
        config: CoordinatorConfig,
    ) -> Self {
        Self {
            child,
            stdin: Some(stdin),
            stderr_handle,
            event_tx: config.event_tx,
            state: DriverState::new(config.request),
            cursor: CursorTracker::default(),
            stdout_closed: false,
            shutting_down: false,
        }
    }

    fn run(mut self, rx: Receiver<InternalEvent>) {
        let init_id = self.alloc_id();
        self.state.init_request_id = Some(init_id);
        if let Err(err) = self.write_json(&initialize_request(init_id)) {
            self.fail(err);
            self.finish();
            return;
        }

        self.serve(rx);
    }

    fn serve(mut self, rx: Receiver<InternalEvent>) {
        loop {
            if let Some(cursor) = self.cursor.take(&self.state) {
                let _ = self.event_tx.send(cursor);
            }
            let Ok(event) = rx.recv() else { break };
            match event {
                InternalEvent::RelayLine(seq, line) => {
                    self.cursor.received(seq);
                    if !self.handle_stdout_line(&line) {
                        break;
                    }
                }
                InternalEvent::StdoutLine(line) => {
                    if !self.handle_stdout_line(&line) {
                        break;
                    }
                }
                InternalEvent::StdoutReadError(err) => {
                    self.fail(format!("failed to read codex stdout: {err}"));
                    break;
                }
                InternalEvent::StderrReadError(err) => {
                    self.fail(format!("failed to read codex stderr: {err}"));
                    break;
                }
                InternalEvent::StdoutClosed => {
                    self.stdout_closed = true;
                    break;
                }
                InternalEvent::Command(command) => {
                    self.cursor.mark();
                    if !self.handle_command(command) {
                        break;
                    }
                }
                InternalEvent::CommandsClosed => {
                    self.shutting_down = true;
                    break;
                }
            }
        }

        self.finish();
    }

    fn alloc_id(&mut self) -> i64 {
        let id = self.state.next_request_id;
        self.state.next_request_id += 1;
        id
    }

    fn write_json(&mut self, value: &Value) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("codex stdin closed".to_string());
        };
        let encoded = serde_json::to_string(value)
            .map_err(|err| format!("failed to serialize codex message: {err}"))?;
        self.cursor.mark();
        writeln!(stdin, "{encoded}")
            .and_then(|()| stdin.flush())
            .map_err(|err| format!("failed to write to codex stdin: {err}"))
    }

    fn emit(&mut self, event: SessionEvent) -> bool {
        self.cursor.mark_for(&event);
        if self.event_tx.send(event).is_err() {
            self.shutting_down = true;
            return false;
        }
        true
    }

    fn fail(&mut self, message: String) -> bool {
        if self
            .event_tx
            .send(SessionEvent::Error {
                message,
                class: None,
                resets_at: None,
            })
            .is_err()
        {
            self.shutting_down = true;
        }
        false
    }

    fn continue_rollback(&mut self, result: &Value) -> CorrelationOutcome {
        let Some(thread_id) = self.state.translator.thread_id().map(str::to_string) else {
            return CorrelationOutcome::Continue;
        };
        let turn_ids: Vec<String> = result
            .get("data")
            .and_then(Value::as_array)
            .map(|turns| {
                turns
                    .iter()
                    .filter_map(|turn| turn.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let Some(before_turn_id) = turn_ids.get(self.state.rollback_turn_index).cloned() else {
            let _ = self.emit(SessionEvent::Error {
                message: format!(
                    "codex rollback failed: no turn at index {}",
                    self.state.rollback_turn_index
                ),
                class: None,
                resets_at: None,
            });
            return CorrelationOutcome::Continue;
        };
        let id = self.alloc_id();
        self.state.rollback_request_id = Some(id);
        self.state.rollback_phase = 1;
        if let Err(err) = self.write_json(&thread_revert_request(id, &thread_id, &before_turn_id)) {
            self.state.rollback_request_id = None;
            self.state.rollback_phase = 0;
            let _ = self.fail(format!("failed to write codex revert request: {err}"));
        }
        CorrelationOutcome::Continue
    }

    fn send_interrupt(&mut self, turn_id: &str) -> bool {
        let Some(thread_id) = self.state.translator.thread_id().map(str::to_string) else {
            return true;
        };
        let id = self.alloc_id();
        if let Err(err) = self.write_json(&turn_interrupt_request(id, &thread_id, turn_id)) {
            return self.fail(err);
        }
        self.state.interrupt_request_id = Some(id);
        true
    }

    fn handle_stdout_line(&mut self, line: &str) -> bool {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return true;
        }
        let message = match parse_message(trimmed) {
            Ok(message) => message,
            Err(err) => {
                return self.emit(SessionEvent::Error {
                    message: format!("malformed codex message: {err}"),
                    class: None,
                    resets_at: None,
                });
            }
        };
        let mut retry_next_turn = false;
        match self.handle_rpc_correlation(&message) {
            CorrelationOutcome::Continue => {}
            CorrelationOutcome::RetryNextTurn => retry_next_turn = true,
            CorrelationOutcome::Stop => return false,
        }

        let completed_turn_id = match &message {
            IncomingMessage::Notification { method, params } if method == "turn/completed" => {
                params
                    .as_ref()
                    .and_then(|p| p.get("turn"))
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            }
            _ => None,
        };
        let duplicate_interrupted_completion = completed_turn_id.is_some()
            && self.state.interrupted_turn_id.as_deref() == completed_turn_id.as_deref();
        if duplicate_interrupted_completion {
            self.state.interrupted_turn_id = None;
        }

        let output = translate_message(&message, &mut self.state.translator);
        for response in &output.auto_responses {
            if let Err(err) = self.write_json(response) {
                return self.fail(err);
            }
        }
        if let Some(pending) = output.pending_approval {
            self.state.pending_approvals
                .insert(pending.request_id, pending.rpc_id);
        }
        if let Some(pending) = output.pending_question {
            self.state.pending_questions.insert(pending.request_id.clone(), pending);
        }
        for event in output.events {
            if duplicate_interrupted_completion
                && matches!(
                    event,
                    SessionEvent::TurnInterrupted | SessionEvent::TurnCompleted { .. }
                )
            {
                continue;
            }
            if !self.emit(event) {
                return false;
            }
        }
        if self.state.interrupt_pending
            && let Some(turn_id) = self.state.translator.active_turn_id().map(str::to_string)
        {
            self.state.interrupt_pending = false;
            if !self.send_interrupt(&turn_id) {
                return false;
            }
        }
        if output.turn_finished && !duplicate_interrupted_completion {
            self.state.turn_in_flight = false;
            self.state.active_turn_request_id = None;
            self.state.interrupt_pending = false;
            self.state.pending_approvals.clear();
            if !self.cancel_pending_questions() {
                return false;
            }
            return self.maybe_start_next_turn();
        }
        if retry_next_turn {
            return self.maybe_start_next_turn();
        }
        true
    }

    fn handle_rpc_correlation(&mut self, message: &IncomingMessage) -> CorrelationOutcome {
        match message {
            IncomingMessage::Response {
                id: RequestId::Number(id),
                result,
            } => {
                if self.state.init_request_id == Some(*id) {
                    self.state.init_request_id = None;
                    return if self.send_initialized_and_thread() {
                        CorrelationOutcome::Continue
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.thread_request_id == Some(*id) {
                    self.state.thread_request_id = None;
                    return if self.handle_thread_response(result) {
                        CorrelationOutcome::Continue
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.fork_turns_request_id == Some(*id) {
                    self.state.fork_turns_request_id = None;
                    return self.start_fork_from_turns(result);
                }
                if self.state.fork_request_id == Some(*id) {
                    self.state.fork_request_id = None;
                    return if self.handle_thread_response(result) {
                        CorrelationOutcome::Continue
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.compact_request_id == Some(*id) {
                    self.state.compact_request_id = None;
                    return CorrelationOutcome::Continue;
                }
                if self.state.interrupt_request_id == Some(*id) {
                    self.state.interrupt_request_id = None;
                    self.state.interrupt_pending = false;
                    if self.state.turn_in_flight {
                        self.state.interrupted_turn_id =
                            self.state.translator.active_turn_id().map(str::to_string);
                        self.state.turn_in_flight = false;
                        self.state.active_turn_request_id = None;
                        self.state.pending_approvals.clear();
                        self.state.pending_questions.clear();
                        if !self.emit(SessionEvent::TurnInterrupted) {
                            return CorrelationOutcome::Stop;
                        }
                        return CorrelationOutcome::RetryNextTurn;
                    }
                }
                if self.state.rollback_request_id == Some(*id) {
                    self.state.rollback_request_id = None;
                    if self.state.rollback_phase == 0 {
                        return self.continue_rollback(result);
                    }
                    self.state.rollback_phase = 0;
                    return CorrelationOutcome::Continue;
                }
                if self.state.steer_request_id == Some(*id) {
                    self.state.steer_request_id = None;
                }
                CorrelationOutcome::Continue
            }
            IncomingMessage::Error {
                id: RequestId::Number(id),
                error,
            } => {
                if self.state.init_request_id == Some(*id) {
                    self.state.init_request_id = None;
                    self.fail(format!(
                        "codex initialize failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Stop;
                }
                if self.state.thread_request_id == Some(*id) {
                    self.state.thread_request_id = None;
                    self.fail(format!(
                        "codex thread start failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Stop;
                }
                if self.state.fork_turns_request_id == Some(*id) || self.state.fork_request_id == Some(*id) {
                    self.state.fork_turns_request_id = None;
                    self.state.fork_request_id = None;
                    self.state.fork_spec = None;
                    self.fail(format!(
                        "codex fork failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Stop;
                }
                if self.state.compact_request_id == Some(*id) {
                    self.state.compact_request_id = None;
                    self.fail(format!(
                        "codex compaction failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Continue;
                }
                if self.state.active_turn_request_id == Some(*id) {
                    self.state.active_turn_request_id = None;
                    self.state.turn_in_flight = false;
                    self.state.interrupt_pending = false;
                    self.state.pending_approvals.clear();
                    self.state.pending_questions.clear();
                    return CorrelationOutcome::RetryNextTurn;
                }
                if self.state.interrupt_request_id == Some(*id) {
                    self.state.interrupt_request_id = None;
                    self.state.interrupt_pending = false;
                    self.state.turn_in_flight = false;
                    self.state.active_turn_request_id = None;
                    self.state.pending_approvals.clear();
                    self.state.pending_questions.clear();
                    return CorrelationOutcome::RetryNextTurn;
                }
                if self.state.rollback_request_id == Some(*id) {
                    self.state.rollback_request_id = None;
                    self.state.rollback_phase = 0;
                    let _ = self.emit(SessionEvent::Error {
                        message: format!(
                            "codex rollback failed ({}): {}",
                            error.code, error.message
                        ),
                        class: None,
                        resets_at: None,
                    });
                    return CorrelationOutcome::Continue;
                }
                if self.state.steer_request_id == Some(*id) {
                    self.state.steer_request_id = None;
                    self.fail(format!(
                        "codex steer failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Continue;
                }
                CorrelationOutcome::Continue
            }
            _ => CorrelationOutcome::Continue,
        }
    }

    fn send_initialized_and_thread(&mut self) -> bool {
        if let Err(err) = self.write_json(&initialized_notification()) {
            return self.fail(err);
        }
        if let Some(fork) = self.state.request.fork.take() {
            let turns_id = self.alloc_id();
            self.state.fork_spec = Some(fork);
            self.state.fork_turns_request_id = Some(turns_id);
            let thread_id = self
                .state.fork_spec
                .as_ref()
                .map(|fork| fork.thread_id.clone())
                .unwrap_or_default();
            if let Err(err) = self.write_json(&thread_turns_list_request(turns_id, &thread_id)) {
                self.state.fork_spec = None;
                self.state.fork_turns_request_id = None;
                return self.fail(err);
            }
            return true;
        }
        let thread_req_id = self.alloc_id();
        self.state.thread_request_id = Some(thread_req_id);
        let payload = match self.state.request.resume.as_deref() {
            Some(thread_id) => thread_resume_request(thread_req_id, thread_id, &self.state.request),
            None => thread_start_request(thread_req_id, &self.state.request),
        };
        if let Err(err) = self.write_json(&payload) {
            return self.fail(err);
        }
        true
    }

    fn start_fork_from_turns(&mut self, result: &Value) -> CorrelationOutcome {
        let Some(fork) = self.state.fork_spec.take() else {
            return CorrelationOutcome::Continue;
        };
        let turn_ids: Vec<String> = result
            .get("data")
            .and_then(Value::as_array)
            .map(|turns| {
                turns
                    .iter()
                    .filter_map(|turn| turn.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let last_turn_id = if fork.turn_count == 0 {
            None
        } else {
            turn_ids
                .get(fork.turn_count.saturating_sub(1))
                .cloned()
                .or_else(|| turn_ids.last().cloned())
        };
        let id = self.alloc_id();
        self.state.fork_request_id = Some(id);
        if let Err(err) = self.write_json(&thread_fork_request(id, &fork.thread_id, last_turn_id.as_deref())) {
            self.state.fork_request_id = None;
            self.fail(err);
            return CorrelationOutcome::Stop;
        }
        CorrelationOutcome::Continue
    }

    fn handle_thread_response(&mut self, result: &Value) -> bool {
        let parsed = match serde_json::from_value::<ThreadResponseResult>(result.clone()) {
            Ok(parsed) => parsed,
            Err(err) => {
                return self.fail(format!("invalid codex thread response: {err}"));
            }
        };
        if parsed.thread.id.trim().is_empty() {
            return self.fail("invalid codex thread response: empty thread id".to_string());
        }
        if let Some(event) = self
            .state.translator
            .record_thread_started(parsed.thread.id, parsed.model)
            && !self.emit(event)
        {
            return false;
        }
        self.state.ready = true;
        self.maybe_start_next_turn()
    }

    fn handle_command(&mut self, command: DriverCommand) -> bool {
        match command {
            DriverCommand::Send(input) => {
                if !self.emit(SessionEvent::UserMessage {
                    text: input.text.clone(),
                    images: input
                        .images
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                }) {
                    return false;
                }
                self.state.queued_inputs.push_back(input);
                self.maybe_start_next_turn()
            }
            DriverCommand::Steer(input) => {
                if !self.emit(SessionEvent::UserMessage {
                    text: input.text.clone(),
                    images: input
                        .images
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                }) {
                    return false;
                }
                let active = if self.state.turn_in_flight {
                    match (
                        self.state.translator.thread_id().map(str::to_string),
                        self.state.translator.active_turn_id().map(str::to_string),
                    ) {
                        (Some(thread_id), Some(turn_id)) => Some((thread_id, turn_id)),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some((thread_id, turn_id)) = active {
                    let id = self.alloc_id();
                    self.state.steer_request_id = Some(id);
                    if let Err(err) =
                        self.write_json(&turn_steer_request(id, &thread_id, &input, &turn_id))
                    {
                        return self.fail(err);
                    }
                    return true;
                }
                self.state.queued_inputs.push_back(input);
                self.maybe_start_next_turn()
            }
            DriverCommand::Interrupt => {
                self.state.queued_inputs.clear();
                self.state.pending_approvals.clear();
                if !self.cancel_pending_questions() {
                    return false;
                }
                if !self.state.turn_in_flight {
                    return true;
                }
                if let Some(turn_id) = self.state.translator.active_turn_id().map(str::to_string) {
                    return self.send_interrupt(&turn_id);
                }
                self.state.interrupt_pending = true;
                true
            }
            DriverCommand::ResolvePermission {
                request_id,
                decision,
                mode,
                message: _,
            } => {
                let Some(rpc_id) = self.state.pending_approvals.get(&request_id).cloned() else {
                    return self.emit(SessionEvent::Error {
                        message: format!("Unknown permission request: {request_id}"),
                        class: None,
                        resets_at: None,
                    });
                };
                if let Err(err) = self.write_json(&approval_response(&rpc_id, decision.into())) {
                    self.fail(err);
                    self.emit(SessionEvent::PermissionResolved {
                        request_id,
                        decision: PermissionDecision::Deny,
                    });
                    return false;
                }
                self.state.pending_approvals.remove(&request_id);
                if decision != PermissionDecision::Deny
                    && let Some(mode) = mode
                {
                    self.state.translator.set_permission_mode(mode);
                }
                self.emit(SessionEvent::PermissionResolved {
                    request_id,
                    decision,
                })
            }
            DriverCommand::AnswerQuestion { request_id, answers } => {
                let Some(pending) = self.state.pending_questions.get(&request_id).cloned() else {
                    return self.emit(SessionEvent::Error {
                        message: format!("Unknown question request: {request_id}"),
                        class: None,
                        resets_at: None,
                    });
                };
                let mut answer_map = serde_json::Map::new();
                for (question_text, labels) in &answers {
                    let Some(question_id) = pending
                        .questions
                        .iter()
                        .find(|question| question.question == *question_text)
                        .and_then(|question| question.id.clone())
                    else {
                        continue;
                    };
                    answer_map.insert(question_id, json!({"answers": labels}));
                }
                if let Err(err) = self.write_json(&user_input_response(&pending.rpc_id, &answer_map))
                {
                    self.fail(err);
                    self.emit(SessionEvent::QuestionResolved { request_id });
                    return false;
                }
                self.state.pending_questions.remove(&request_id);
                self.emit(SessionEvent::QuestionResolved { request_id })
            }
            DriverCommand::Shutdown => {
                self.shutting_down = true;
                false
            }
            DriverCommand::RollbackConversation { turn_index } => {
                let Some(thread_id) = self.state.translator.thread_id().map(str::to_string) else {
                    let _ = self.emit(SessionEvent::Error {
                        message: "codex thread is not ready for rollback".to_string(),
                        class: None,
                        resets_at: None,
                    });
                    return true;
                };
                let id = self.alloc_id();
                self.state.rollback_request_id = Some(id);
                self.state.rollback_turn_index = turn_index;
                self.state.rollback_phase = 0;
                if let Err(err) = self.write_json(&thread_turns_list_request(id, &thread_id)) {
                    self.state.rollback_request_id = None;
                    return self.fail(err);
                }
                true
            }
            DriverCommand::Mcp(_) | DriverCommand::RemoteControl(_) => true,
            DriverCommand::Compact => {
                let Some(thread_id) = self.state.translator.thread_id().map(str::to_string) else {
                    let _ = self.emit(SessionEvent::Error {
                        message: "codex thread is not ready for compaction".to_string(),
                        class: None,
                        resets_at: None,
                    });
                    return true;
                };
                let id = self.alloc_id();
                self.state.compact_request_id = Some(id);
                if let Err(err) = self.write_json(&thread_compact_start_request(id, &thread_id)) {
                    self.state.compact_request_id = None;
                    return self.fail(err);
                }
                self.emit(SessionEvent::CompactionStarted { trigger: CompactionTrigger::Manual });
                true
            }
        }
    }

    fn cancel_pending_questions(&mut self) -> bool {
        let request_ids: Vec<String> = self
            .state.pending_questions
            .drain()
            .map(|(request_id, _)| request_id)
            .collect();
        for request_id in request_ids {
            if !self.emit(SessionEvent::QuestionResolved { request_id }) {
                return false;
            }
        }
        true
    }

    fn maybe_start_next_turn(&mut self) -> bool {
        if !self.state.ready || self.state.turn_in_flight {
            return true;
        }
        let Some(thread_id) = self.state.translator.thread_id().map(str::to_string) else {
            return true;
        };
        let Some(next_input) = self.state.queued_inputs.pop_front() else {
            return true;
        };
        self.state.translator
            .set_permission_mode(next_input.selection.permission_mode);
        let id = self.alloc_id();
        self.state.active_turn_request_id = Some(id);
        self.state.turn_in_flight = true;
        self.state.interrupt_pending = false;
        if let Err(err) = self.write_json(&turn_start_request(id, &thread_id, &next_input)) {
            self.state.active_turn_request_id = None;
            self.state.turn_in_flight = false;
            self.state.queued_inputs.clear();
            return self.fail(err);
        }
        true
    }

    fn finish(mut self) {
        self.stdin.take();
        if self.shutting_down {
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(handle) = self.stderr_handle.take() {
                let _ = handle.join();
            }
            return;
        }

        let status = if self.stdout_closed {
            self.child.wait()
        } else {
            match self.child.try_wait() {
                Ok(Some(status)) => Ok(status),
                Ok(None) => {
                    let _ = self.child.kill();
                    self.child.wait()
                }
                Err(err) => {
                    let _ = self.child.kill();
                    Err(err)
                }
            }
        };

        let stderr_lines = self
            .stderr_handle
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let tail = self
            .child
            .relayed_stderr()
            .unwrap_or_else(|| stderr_lines.into_iter().collect::<Vec<_>>().join("\n"));

        match status {
            Ok(exit) => {
                if !exit.success {
                    let status_text = format!("codex app-server exited ({})", exit.description);
                    let message = if tail.is_empty() {
                        status_text
                    } else {
                        format!("{status_text}\n{tail}")
                    };
                    let _ = self.event_tx.send(SessionEvent::Error {
                        message,
                        class: None,
                        resets_at: None,
                    });
                }
                let _ = self.event_tx.send(SessionEvent::Exited { code: exit.code });
            }
            Err(err) => {
                let status_text = format!("codex app-server exited (wait failed: {err})");
                let message = if tail.is_empty() {
                    status_text
                } else {
                    format!("{status_text}\n{tail}")
                };
                let _ = self.event_tx.send(SessionEvent::Error {
                    message,
                    class: None,
                    resets_at: None,
                });
                let _ = self.event_tx.send(SessionEvent::Exited { code: None });
            }
        }
        self.child.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use chat_session::{PermissionDecision, PermissionMode};
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    pub(super) struct FakeProcess {
        exit_status: ExitResult,
        exited: bool,
    }

    impl FakeProcess {
        fn new(code: i32) -> Self {
            Self {
                exit_status: ExitResult {
                    success: code == 0,
                    code: Some(code),
                    description: format!("exit code: {code}"),
                },
                exited: false,
            }
        }

        pub(super) fn try_wait(&mut self) -> std::io::Result<Option<ExitResult>> {
            if self.exited {
                Ok(Some(self.exit_status.clone()))
            } else {
                Ok(None)
            }
        }

        pub(super) fn kill(&mut self) -> std::io::Result<()> {
            self.exited = true;
            Ok(())
        }

        pub(super) fn wait(&mut self) -> std::io::Result<ExitResult> {
            self.exited = true;
            Ok(self.exit_status.clone())
        }
    }

    #[derive(Clone, Default)]
    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl SharedWriter {
        fn lines(&self) -> Vec<Value> {
            let bytes = self.0.lock().unwrap().clone();
            String::from_utf8_lossy(&bytes)
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn test_request() -> StartRequest {
        StartRequest {
            cwd: PathBuf::from("C:/workspace/demo"),
            model: None,
            resume: None,
            effort: None,
            permission_mode: PermissionMode::Ask,
            fast: false,
            env: Vec::new(),
            append_system_prompt: None,
            fork: None,
            remote_control: false,
        }
    }

    fn handshake_lines() -> Vec<InternalEvent> {
        vec![
            InternalEvent::StdoutLine(json!({"id": 1, "result": {}}).to_string()),
            InternalEvent::StdoutLine(
                json!({"id": 2, "result": {"thread": {"id": "thr-1"}, "model": "gpt-5"}})
                    .to_string(),
            ),
        ]
    }

    fn run_coordinator(
        exit_code: i32,
        stderr_lines: Vec<&str>,
        events_in: Vec<InternalEvent>,
    ) -> (Vec<SessionEvent>, Vec<Value>) {
        run_coordinator_with(test_request(), exit_code, stderr_lines, events_in)
    }

    fn run_coordinator_with(
        request: StartRequest,
        exit_code: i32,
        stderr_lines: Vec<&str>,
        events_in: Vec<InternalEvent>,
    ) -> (Vec<SessionEvent>, Vec<Value>) {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for event in events_in {
            tx.send(event).unwrap();
        }
        drop(tx);
        let owned_stderr: VecDeque<String> = stderr_lines.into_iter().map(str::to_owned).collect();
        let stderr_handle = thread::spawn(move || owned_stderr);
        let coordinator = CodexCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(exit_code)),
            writer.clone(),
            Some(stderr_handle),
            CoordinatorConfig {
                event_tx,
                request,
            },
        );
        coordinator.run(rx);
        let events = event_rx.into_iter().collect();
        (events, writer.lines())
    }

    fn serve_restored(state: DriverState, messages: Vec<InternalEvent>) -> (Vec<SessionEvent>, Vec<Value>) {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for message in messages {
            tx.send(message).unwrap();
        }
        drop(tx);
        let config = CoordinatorConfig { event_tx, request: state.request.clone() };
        let process = ChildProcess::Fake(FakeProcess::new(0));
        let mut coordinator = CodexCoordinator::new(process, writer.clone(), None, config);
        coordinator.state = state;
        coordinator.cursor = CursorTracker::enabled();
        coordinator.serve(rx);
        (event_rx.into_iter().collect(), writer.lines())
    }

    #[test]
    fn a_turn_continues_from_the_state_of_the_last_cursor() {
        let request: StartRequest = serde_json::from_value(json!({
            "cwd": ".", "model": null, "resume": null, "effort": null,
            "permission_mode": "ask", "fast": false, "append_system_prompt": null, "fork": null,
        }))
        .unwrap();
        let input = UserInput {
            text: "hi".into(),
            images: Vec::new(),
            selection: chat_session::TurnSelection {
                model: None,
                effort: None,
                permission_mode: PermissionMode::Ask,
                fast: false,
            },
        };
        let mut state = DriverState::new(request);
        state.translator.record_thread_started("th".into(), None);
        state.ready = true;
        let line = |seq, value: Value| InternalEvent::RelayLine(seq, value.to_string());
        let (events, written) = serve_restored(
            state,
            vec![
                InternalEvent::Command(DriverCommand::Send(input)),
                line(1, json!({"method": "turn/started", "params": {"threadId": "th", "turn": {"id": "t1", "status": "inProgress"}}})),
                line(2, json!({"id": 77, "method": "item/commandExecution/requestApproval", "params": {"threadId": "th", "turnId": "t1", "itemId": "c1", "command": "ls", "cwd": "."}})),
            ],
        );
        assert_eq!(written[0]["method"], "turn/start");
        let (seq, saved) = events
            .iter()
            .rev()
            .find_map(|event| match event {
                SessionEvent::RelayCursor { seq, state } => Some((*seq, state.clone())),
                _ => None,
            })
            .expect("a cursor");
        assert_eq!(seq, 2);
        let restored: DriverState = serde_json::from_value(saved).unwrap();
        assert!(restored.busy() && restored.awaiting_permission());

        let request_id = restored.pending_approvals.keys().next().unwrap().clone();
        let (events, written) = serve_restored(
            restored,
            vec![
                InternalEvent::Command(DriverCommand::ResolvePermission {
                    request_id,
                    decision: PermissionDecision::Allow,
                    mode: None,
                    message: None,
                }),
                line(3, json!({"method": "turn/completed", "params": {"threadId": "th", "turn": {"id": "t1", "status": "completed"}}})),
            ],
        );
        assert_eq!(written.len(), 1, "no second handshake or turn: {written:?}");
        assert_eq!(written[0]["id"], 77);
        assert!(events.iter().any(|event| matches!(event, SessionEvent::TurnCompleted { .. })));
        assert!(!events.iter().any(|event| matches!(event, SessionEvent::TurnStarted | SessionEvent::UserMessage { .. })));
    }

    #[test]
    fn startup_rpc_error_exits() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![InternalEvent::StdoutLine(
                json!({"id": 1, "error": {"code": -1, "message": "failed"}}).to_string(),
            )],
        );
        assert!(matches!(
            events.as_slice(),
            [SessionEvent::Error { .. }, SessionEvent::Exited { .. }]
        ));
    }

    #[test]
    fn empty_thread_id_fails_startup() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                InternalEvent::StdoutLine(json!({"id": 1, "result": {}}).to_string()),
                InternalEvent::StdoutLine(
                    json!({"id": 2, "result": {"thread": {"id": ""}}}).to_string(),
                ),
            ],
        );
        assert!(matches!(
            events.as_slice(),
            [SessionEvent::Error { .. }, SessionEvent::Exited { .. }]
        ));
    }

    #[test]
    fn queues_input_until_active_turn_completes() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "first".into(),
                images: Vec::new(),
                selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
            })),
            InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "second".into(),
                images: Vec::new(),
                selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
            })),
            InternalEvent::StdoutLine(
                json!({"method": "turn/started", "params": {"turn": {"id": "t1", "status": "inProgress"}}})
                    .to_string(),
            ),
            InternalEvent::StdoutLine(
                json!({"method": "turn/completed", "params": {"turn": {"id": "t1", "status": "completed"}}})
                    .to_string(),
            ),
            InternalEvent::StdoutLine(
                json!({"method": "turn/started", "params": {"turn": {"id": "t2", "status": "inProgress"}}})
                    .to_string(),
            ),
            InternalEvent::StdoutLine(
                json!({"method": "turn/completed", "params": {"turn": {"id": "t2", "status": "completed"}}})
                    .to_string(),
            ),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        let turn_starts: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .collect();
        assert_eq!(turn_starts.len(), 2);
        assert_eq!(turn_starts[0]["params"]["input"][0]["text"], "first");
        assert_eq!(turn_starts[1]["params"]["input"][0]["text"], "second");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::SessionStarted { .. },
                SessionEvent::UserMessage { text: first, .. },
                SessionEvent::UserMessage { text: second, .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnCompleted { .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ] if first == "first" && second == "second"
        ));
    }

    #[test]
    fn interrupt_before_turn_started_clears_queue_and_completes_without_turn_completed() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "first".into(),
                images: Vec::new(),
                selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
            })),
            InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "queued".into(),
                images: Vec::new(),
                selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
            })),
            InternalEvent::Command(DriverCommand::Interrupt),
            InternalEvent::StdoutLine(
                json!({"method": "turn/started", "params": {"turn": {"id": "t1", "status": "inProgress"}}})
                    .to_string(),
            ),
            InternalEvent::StdoutLine(json!({"id": 4, "result": {}}).to_string()),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        let turn_starts: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .collect();
        assert_eq!(turn_starts.len(), 1);
        let interrupts: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "turn/interrupt")
            .collect();
        assert_eq!(interrupts.len(), 1);
        assert_eq!(interrupts[0]["params"]["turnId"], "t1");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::SessionStarted { .. },
                SessionEvent::UserMessage { text: first, .. },
                SessionEvent::UserMessage { text: queued, .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnInterrupted,
                SessionEvent::Exited { code: Some(0) },
            ] if first == "first" && queued == "queued"
        ));
    }

    #[test]
    fn malformed_json_and_non_utf8_lines_do_not_stall() {
        let raw = b"not json\n\xff\xfe\xfd\n";
        let mut cursor = Cursor::new(raw.as_slice());
        let mut input = handshake_lines();
        while let Some(line) = read_bounded_line(&mut cursor, 64).unwrap() {
            input.push(InternalEvent::StdoutLine(line));
        }
        input.push(InternalEvent::StdoutClosed);

        let (events, _) = run_coordinator(0, Vec::new(), input);
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::SessionStarted { .. },
                SessionEvent::Error { .. },
                SessionEvent::Error { .. },
                SessionEvent::Exited { code: Some(0) },
            ]
        ));
    }

    #[test]
    fn allow_with_accept_edits_mode_auto_approves_later_file_changes() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::StdoutLine(
                json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {"itemId": "exec-1", "command": "echo hi", "cwd": "C:/w"}})
                    .to_string(),
            ),
            InternalEvent::Command(DriverCommand::ResolvePermission {
                request_id: "9".into(),
                decision: PermissionDecision::Allow,
                mode: Some(PermissionMode::AcceptEdits),
                message: None,
            }),
            InternalEvent::StdoutLine(
                json!({"id": 10, "method": "item/fileChange/requestApproval", "params": {"itemId": "edit-1"}}).to_string(),
            ),
            InternalEvent::StdoutClosed,
        ]);
        let (_, written) = run_coordinator(0, Vec::new(), input);
        assert!(written.iter().any(|v| v["id"] == 10 && v["result"]["decision"] == "accept"));
    }

    #[test]
    fn permission_approval_round_trip() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::StdoutLine(
                json!({
                    "id": 9,
                    "method": "item/commandExecution/requestApproval",
                    "params": {
                        "itemId": "exec-1",
                        "command": "echo hi",
                        "cwd": "C:/workspace/demo"
                    }
                })
                .to_string(),
            ),
            InternalEvent::Command(DriverCommand::ResolvePermission {
                request_id: "9".into(),
                decision: PermissionDecision::Allow,
                mode: None,
                message: None,
            }),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        assert!(
            written
                .iter()
                .any(|v| { v["id"] == 9 && v["result"]["decision"] == "accept" })
        );
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::SessionStarted { .. },
                SessionEvent::PermissionRequested { request_id, .. },
                SessionEvent::PermissionResolved {
                    request_id: resolved_id,
                    decision: PermissionDecision::Allow,
                },
                SessionEvent::Exited { code: Some(0) },
            ] if request_id == "9" && resolved_id == "9"
        ));
    }

    #[test]
    fn conversation_rollback_lists_turns_and_reverts_before_target() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::RollbackConversation { turn_index: 1 }),
            InternalEvent::StdoutLine(
                json!({"id": 3, "result": {"data": [{"id": "t1"}, {"id": "t2"}], "nextCursor": null, "backwardsCursor": null}})
                    .to_string(),
            ),
            InternalEvent::StdoutLine(
                json!({"id": 4, "result": {"thread": {"id": "thr-1"}}}).to_string(),
            ),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        let turns_list: Vec<&Value> = written
            .iter()
            .filter(|value| value["method"] == "thread/turns/list")
            .collect();
        assert_eq!(turns_list.len(), 1);
        let reverts: Vec<&Value> = written
            .iter()
            .filter(|value| value["method"] == "thread/revert")
            .collect();
        assert_eq!(reverts.len(), 1);
        assert_eq!(reverts[0]["params"]["beforeTurnId"], "t2");
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, SessionEvent::Error { .. })),
            "rollback must not emit errors: {events:?}"
        );
    }

    #[test]
    fn conversation_rollback_out_of_range_emits_error() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::RollbackConversation { turn_index: 5 }),
            InternalEvent::StdoutLine(
                json!({"id": 3, "result": {"data": [{"id": "t1"}], "nextCursor": null, "backwardsCursor": null}})
                    .to_string(),
            ),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        assert!(
            written
                .iter()
                .all(|value| value["method"] != "thread/revert"),
            "no revert request for an out-of-range turn"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::Error { message, .. } if message.contains("no turn at index 5")
        )));
    }

    #[test]
    fn process_exit_emits_exited_clean_and_error_on_nonzero() {
        let (clean_events, _) = run_coordinator(0, Vec::new(), vec![InternalEvent::StdoutClosed]);
        assert_eq!(clean_events, vec![SessionEvent::Exited { code: Some(0) }]);

        let (err_events, _) =
            run_coordinator(1, vec!["boom stderr"], vec![InternalEvent::StdoutClosed]);
        assert!(matches!(
            err_events.as_slice(),
            [
                SessionEvent::Error { message, .. },
                SessionEvent::Exited { code: Some(1) },
            ] if message.contains("boom stderr")
        ));
    }

    fn plain_input(text: &str) -> UserInput {
        UserInput {
            text: text.into(),
            images: Vec::new(),
            selection: chat_session::TurnSelection {
                model: None,
                effort: None,
                permission_mode: PermissionMode::Ask,
                fast: false,
            },
        }
    }

    #[test]
    fn user_input_request_becomes_question_and_answer_round_trips() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::StdoutLine(
                json!({
                    "id": 9,
                    "method": "item/tool/requestUserInput",
                    "params": {
                        "threadId": "thr-1",
                        "turnId": "t1",
                        "itemId": "item-1",
                        "questions": [{
                            "id": "q1",
                            "header": "Pick",
                            "question": "Which one?",
                            "isOther": false,
                            "isSecret": false,
                            "options": [{"label": "Red", "description": "warm"}]
                        }],
                        "isBlocking": true,
                        "autoResolutionMs": null
                    }
                })
                .to_string(),
            ),
            InternalEvent::Command(DriverCommand::AnswerQuestion {
                request_id: "9".into(),
                answers: vec![("Which one?".to_string(), vec!["Red".to_string()])],
            }),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        assert!(
            written
                .iter()
                .any(|v| v["id"] == 9 && v["result"]["answers"]["q1"]["answers"] == json!(["Red"]))
        );
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::SessionStarted { .. },
                SessionEvent::QuestionRequested { request_id, questions },
                SessionEvent::QuestionResolved { request_id: resolved_id },
                SessionEvent::Exited { code: Some(0) },
            ] if request_id == "9"
                && resolved_id == "9"
                && questions.len() == 1
                && questions[0].id.as_deref() == Some("q1")
                && questions[0].question == "Which one?"
                && questions[0].options[0].label == "Red"
        ));
    }

    #[test]
    fn steer_uses_turn_steer_with_expected_turn_id() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::Send(plain_input("first"))),
            InternalEvent::StdoutLine(
                json!({"method": "turn/started", "params": {"turn": {"id": "t1", "status": "inProgress"}}})
                    .to_string(),
            ),
            InternalEvent::Command(DriverCommand::Steer(plain_input("steered"))),
            InternalEvent::StdoutClosed,
        ]);

        let (events, written) = run_coordinator(0, Vec::new(), input);
        let steer = written
            .iter()
            .find(|v| v["method"] == "turn/steer")
            .expect("turn/steer not sent");
        assert_eq!(steer["params"]["expectedTurnId"], "t1");
        assert_eq!(steer["params"]["input"][0]["text"], "steered");
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::UserMessage { text, .. } if text == "steered"
        )));
    }

    #[test]
    fn steer_without_active_turn_starts_a_normal_turn() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::Steer(plain_input("only"))),
            InternalEvent::StdoutClosed,
        ]);

        let (_, written) = run_coordinator(0, Vec::new(), input);
        let turn_starts: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .collect();
        assert_eq!(turn_starts.len(), 1);
        assert_eq!(turn_starts[0]["params"]["input"][0]["text"], "only");
        assert!(written.iter().all(|v| v["method"] != "turn/steer"));
    }

    #[test]
    fn compact_command_sends_thread_compact_start() {
        let mut input = handshake_lines();
        input.extend([
            InternalEvent::Command(DriverCommand::Compact),
            InternalEvent::StdoutLine(json!({"id": 3, "result": {}}).to_string()),
            InternalEvent::StdoutClosed,
        ]);
        let (_, written) = run_coordinator(0, Vec::new(), input);
        let compacts: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "thread/compact/start")
            .collect();
        assert_eq!(compacts.len(), 1);
        assert_eq!(compacts[0]["params"]["threadId"], "thr-1");
    }

    #[test]
    fn compact_before_thread_ready_emits_error_without_request() {
        let mut input = handshake_lines();
        input.truncate(1);
        input.push(InternalEvent::Command(DriverCommand::Compact));
        input.push(InternalEvent::StdoutClosed);
        let (events, written) = run_coordinator(0, Vec::new(), input);
        assert!(written.iter().all(|v| v["method"] != "thread/compact/start"));
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::Error { message, .. } if message.contains("not ready for compaction")
        )));
    }

    #[test]
    fn fork_spec_lists_turns_then_forks_through_the_last_kept_turn() {
        let request = StartRequest {
            remote_control: false,
            fork: Some(chat_session::ForkSpec {
                thread_id: "thr-old".to_string(),
                turn_count: 1,
            }),
            ..test_request()
        };
        let input = vec![
            InternalEvent::StdoutLine(json!({"id": 1, "result": {}}).to_string()),
            InternalEvent::StdoutLine(
                json!({"id": 2, "result": {"data": [{"id": "t1"}, {"id": "t2"}]}}).to_string(),
            ),
            InternalEvent::StdoutLine(
                json!({"id": 3, "result": {"thread": {"id": "thr-new"}, "model": "gpt-5"}})
                    .to_string(),
            ),
            InternalEvent::StdoutClosed,
        ];
        let (events, written) = run_coordinator_with(request, 0, Vec::new(), input);
        let turns_list: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "thread/turns/list")
            .collect();
        assert_eq!(turns_list.len(), 1);
        assert_eq!(turns_list[0]["params"]["threadId"], "thr-old");
        let forks: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "thread/fork")
            .collect();
        assert_eq!(forks.len(), 1);
        assert_eq!(forks[0]["params"]["threadId"], "thr-old");
        assert_eq!(forks[0]["params"]["lastTurnId"], "t1");
        assert!(written.iter().all(|v| v["method"] != "thread/start"));
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::SessionStarted { provider_session_id, .. } if provider_session_id == "thr-new"
        )));
    }

    #[test]
    fn fork_with_zero_turn_count_omits_last_turn_id() {
        let request = StartRequest {
            remote_control: false,
            fork: Some(chat_session::ForkSpec {
                thread_id: "thr-old".to_string(),
                turn_count: 0,
            }),
            ..test_request()
        };
        let input = vec![
            InternalEvent::StdoutLine(json!({"id": 1, "result": {}}).to_string()),
            InternalEvent::StdoutLine(json!({"id": 2, "result": {"data": []}}).to_string()),
            InternalEvent::StdoutLine(
                json!({"id": 3, "result": {"thread": {"id": "thr-new"}}}).to_string(),
            ),
            InternalEvent::StdoutClosed,
        ];
        let (_, written) = run_coordinator_with(request, 0, Vec::new(), input);
        let forks: Vec<&Value> = written
            .iter()
            .filter(|v| v["method"] == "thread/fork")
            .collect();
        assert_eq!(forks.len(), 1);
        assert!(forks[0]["params"].get("lastTurnId").is_none());
    }

    #[test]
    fn plan_mode_falls_back_to_read_only_policy() {
        use crate::protocol::PermissionPolicy;
        let policy = PermissionPolicy::from_mode(PermissionMode::Plan);
        assert_eq!(policy.approval_policy, "untrusted");
        assert_eq!(policy.sandbox, "read-only");

        let input = UserInput {
            text: "plan it".into(),
            images: Vec::new(),
            selection: chat_session::TurnSelection {
                model: None,
                effort: None,
                permission_mode: PermissionMode::Plan,
                fast: false,
            },
        };
        let value = turn_start_request(1, "thr-1", &input);
        assert_eq!(value["params"]["approvalPolicy"], "untrusted");
        assert_eq!(value["params"]["sandboxPolicy"]["type"], "readOnly");
    }
}
