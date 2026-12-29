use base64::Engine as _;
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use chat_session::relay::{
    self, CursorTracker, Reattached, RelayClient, RelayExit, RelayLaunch, RelayTarget, RelayedProcess, read_bounded_line,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use chat_session::{
    Driver, DriverCommand, DriverError, DriverSession, PermissionDecision, PermissionMode,
    SessionEvent, StartRequest, ToolKind, UserInput,
};

use crate::protocol::{
    IncomingMessage, RequestId, initialize_request, parse_message, permission_cancelled_response,
    permission_selected_response, resolve_permission_option, select_mode_id,
    session_cancel_notification, session_load_request, session_new_request, session_prompt_request,
    session_set_mode_request, session_set_model_request,
};
use crate::translate::{
    PendingPermission, TranslatorState, parse_prompt_stop_reason, parse_prompt_usage,
    translate_message,
};

const STDOUT_LINE_LIMIT: usize = 8 * 1024 * 1024;
const STDERR_LINE_LIMIT: usize = 64 * 1024;
const STDERR_TAIL_LIMIT: usize = 20;
const AGY_MIN_VERSION: [u32; 3] = [1, 5, 1];
const AGY_STRIPPED_ENV: [&str; 3] = ["GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_CLOUD_PROJECT"];

#[derive(Debug, Clone)]
pub struct AcpConfig {
    pub program: String,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub strip_env: Vec<String>,
    pub min_version: Option<[u32; 3]>,
    pub verify_acp_help: bool,
}

#[derive(Debug, Clone)]
pub struct AcpDriver {
    config: AcpConfig,
}

impl AcpDriver {
    pub fn new(config: AcpConfig) -> Self {
        Self { config }
    }

    pub fn antigravity() -> Self {
        let program = chat_process::resolve_agy_program();
        let gemini_dir = resolve_gemini_dir();
        let args = vec![
            OsString::from("acp"),
            OsString::from("--gemini-dir"),
            gemini_dir.clone().into_os_string(),
            OsString::from("--app-data-dir"),
            OsString::from("antigravity-acp"),
        ];
        let env = vec![
            (OsString::from("GEMINI_HOME"), gemini_dir.into_os_string()),
            (
                OsString::from("AGY_ACP_FORCE_FILE_STORAGE"),
                OsString::from("1"),
            ),
            (
                OsString::from("AGY_CLI_DISABLE_AUTO_UPDATE"),
                OsString::from("true"),
            ),
            (OsString::from("PYTHONUNBUFFERED"), OsString::from("1")),
        ];
        let strip_env = AGY_STRIPPED_ENV.iter().map(|s| (*s).to_string()).collect();
        Self {
            config: AcpConfig {
                program,
                args,
                env,
                strip_env,
                min_version: Some(AGY_MIN_VERSION),
                verify_acp_help: true,
            },
        }
    }

    // The agent runs under a relay process, so it outlives this process and `reattach` can pick it up again.
    pub fn start_relayed(&self, request: StartRequest, target: RelayTarget) -> Result<DriverSession, DriverError> {
        self.verify_binary()?;
        let program = &self.config.program;
        let env = self.config.env.iter().chain(&request.env).cloned().collect();
        let client = relay::launch(RelayLaunch {
            target,
            program: chat_process::resolve_program(program).unwrap_or_else(|| program.into()),
            args: self.config.args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect(),
            cwd: request.cwd.clone(),
            env,
            strip_env: self.config.strip_env.clone(),
        })
        .map_err(|err| DriverError::Unavailable(format!("failed to spawn {program}: {err}")))?;
        run_relayed(client, DriverState::new(request), false)
    }

    pub fn reattach(record: &std::path::Path) -> Result<Reattached, DriverError> {
        reattach(record)
    }

    fn verify_binary(&self) -> Result<(), DriverError> {
        let Some(min_version) = self.config.min_version else {
            return Ok(());
        };
        let mut version_cmd = chat_process::hidden_command(&self.config.program);
        for key in &self.config.strip_env {
            version_cmd.env_remove(key);
        }
        version_cmd
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .arg("--version");
        let output = version_cmd.output().map_err(|err| {
            DriverError::Unavailable(format!(
                "Antigravity CLI ({}) could not be started: {err}. Install agy >= {}.{}.{} and ensure it is on PATH.",
                self.config.program, min_version[0], min_version[1], min_version[2]
            ))
        })?;
        let raw_version = String::from_utf8_lossy(&output.stdout);
        let fallback_version = String::from_utf8_lossy(&output.stderr);
        let parsed = chat_process::parse_semver(&raw_version)
            .or_else(|| chat_process::parse_semver(&fallback_version));
        let Some(version) = parsed else {
            return Err(DriverError::Unavailable(format!(
                "Could not determine {} version from `{} --version`. Install agy >= {}.{}.{}.",
                self.config.program,
                self.config.program,
                min_version[0],
                min_version[1],
                min_version[2]
            )));
        };
        if version < min_version {
            return Err(DriverError::Unavailable(format!(
                "Antigravity CLI version {}.{}.{} is too old; Panorama requires agy >= {}.{}.{}. Update agy and try again.",
                version[0], version[1], version[2], min_version[0], min_version[1], min_version[2]
            )));
        }
        if self.config.verify_acp_help {
            let mut help_cmd = chat_process::hidden_command(&self.config.program);
            for key in &self.config.strip_env {
                help_cmd.env_remove(key);
            }
            help_cmd
                .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
                .args(["acp", "--help"]);
            let help_status = help_cmd
                .output()
                .map_err(|err| {
                    DriverError::Unavailable(format!(
                        "Failed to run `{} acp --help`: {err}.",
                        self.config.program
                    ))
                })?
                .status;
            if !help_status.success() {
                return Err(DriverError::Unavailable(format!(
                    "`{} acp --help` exited with {help_status}. Update agy to a build that supports ACP.",
                    self.config.program
                )));
            }
        }
        Ok(())
    }
}

fn resolve_gemini_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GEMINI_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    dirs::home_dir()
        .map(|home| home.join(".gemini"))
        .unwrap_or_else(|| PathBuf::from(".gemini"))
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

impl Driver for AcpDriver {
    fn start(&self, request: StartRequest) -> Result<DriverSession, DriverError> {
        self.verify_binary()?;

        let mut command = chat_process::hidden_command(&self.config.program);
        for key in &self.config.strip_env {
            command.env_remove(key);
        }
        command
            .args(&self.config.args)
            .envs(self.config.env.iter().map(|(key, value)| (key, value)))
            .envs(request.env.iter().map(|(key, value)| (key, value)))
            .current_dir(&request.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|err| {
            DriverError::Unavailable(format!("failed to spawn {}: {err}", self.config.program))
        })?;

        let Some(stdin) = child.stdin.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable(
                "acp stdin pipe unavailable".to_string(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable(
                "acp stdout pipe unavailable".to_string(),
            ));
        };
        let Some(stderr) = child.stderr.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable(
                "acp stderr pipe unavailable".to_string(),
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

        let coordinator = AcpCoordinator::new(
            ChildProcess::Real(child),
            BufWriter::new(stdin),
            Some(stderr_handle),
            CoordinatorConfig { event_tx, request },
        );

        thread::Builder::new()
            .name("acp-coordinator".to_string())
            .spawn(move || coordinator.run(internal_rx))
            .map_err(|err| {
                DriverError::Unavailable(format!("failed to spawn acp coordinator thread: {err}"))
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
    let mut coordinator = AcpCoordinator::new(ChildProcess::Relayed(process), handle.input(), None, config);
    coordinator.state = state;
    coordinator.cursor = CursorTracker::enabled();
    let spawned = thread::Builder::new()
        .name("acp-coordinator".to_string())
        .spawn(move || if restored { coordinator.serve(internal_rx) } else { coordinator.run(internal_rx) });
    if let Err(err) = spawned {
        let _ = handle.kill();
        return Err(DriverError::Unavailable(format!("failed to spawn acp coordinator thread: {err}")));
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
        .name("acp-stdout".to_string())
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
            DriverError::Unavailable(format!("failed to spawn acp stdout thread: {err}"))
        })
}

fn spawn_command_forwarder(
    rx: Receiver<DriverCommand>,
    tx: Sender<InternalEvent>,
) -> Result<(), DriverError> {
    thread::Builder::new()
        .name("acp-commands".to_string())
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
            DriverError::Unavailable(format!("failed to spawn acp command thread: {err}"))
        })
}

fn spawn_stderr_collector(
    stderr: ChildStderr,
    tx: Sender<InternalEvent>,
) -> Result<JoinHandle<VecDeque<String>>, DriverError> {
    thread::Builder::new()
        .name("acp-stderr".to_string())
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
            DriverError::Unavailable(format!("failed to spawn acp stderr thread: {err}"))
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeResult {
    #[serde(default)]
    agent_capabilities: AgentCapabilities,
}

#[derive(Default, Deserialize)]
struct AgentCapabilities {
    #[serde(default, alias = "loadSession", alias = "load_session")]
    load_session: bool,
    #[serde(default, alias = "sessionCapabilities", alias = "session_capabilities")]
    session_capabilities: Option<Value>,
}

impl AgentCapabilities {
    fn supports_load_session(&self) -> bool {
        self.load_session
            || self
                .session_capabilities
                .as_ref()
                .and_then(|caps| caps.get("load"))
                .is_some_and(|load| !load.is_null())
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionOpenResult {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    models: Option<SessionModels>,
    #[serde(default)]
    modes: Option<SessionModes>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionModels {
    #[serde(default)]
    current_model_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionModes {
    #[serde(default)]
    current_mode_id: Option<String>,
    #[serde(default)]
    available_modes: Vec<SessionModeEntry>,
}

#[derive(Deserialize)]
struct SessionModeEntry {
    id: String,
}

struct CoordinatorConfig {
    event_tx: Sender<SessionEvent>,
    request: StartRequest,
}

enum CorrelationOutcome {
    Continue,
    Handled,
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
    session_request_id: Option<i64>,
    mode_request_id: Option<i64>,
    model_request_id: Option<i64>,
    current_model: Option<String>,
    pending_model: Option<String>,
    model_switchable: bool,
    current_mode: Option<String>,
    pending_mode: Option<String>,
    available_modes: Vec<String>,
    image_capable: bool,
    permission_mode: PermissionMode,
    active_prompt_request_id: Option<i64>,
    pending_permissions: HashMap<String, PendingPermission>,
    queued_inputs: VecDeque<UserInput>,
    ready: bool,
    turn_in_flight: bool,
}

impl DriverState {
    fn new(request: StartRequest) -> Self {
        Self {
            translator: TranslatorState::new(request.cwd.clone()),
            permission_mode: request.permission_mode,
            request,
            next_request_id: 1,
            init_request_id: None,
            session_request_id: None,
            mode_request_id: None,
            model_request_id: None,
            current_model: None,
            pending_model: None,
            model_switchable: false,
            current_mode: None,
            pending_mode: None,
            available_modes: Vec::new(),
            image_capable: false,
            active_prompt_request_id: None,
            pending_permissions: HashMap::new(),
            queued_inputs: VecDeque::new(),
            ready: false,
            turn_in_flight: false,
        }
    }

    fn busy(&self) -> bool {
        self.turn_in_flight || !self.queued_inputs.is_empty()
    }

    fn awaiting_permission(&self) -> bool {
        !self.pending_permissions.is_empty()
    }

    fn awaiting_answer(&self) -> bool {
        false
    }
}

struct AcpCoordinator<W: Write> {
    child: ChildProcess,
    stdin: Option<W>,
    stderr_handle: Option<JoinHandle<VecDeque<String>>>,
    event_tx: Sender<SessionEvent>,
    state: DriverState,
    cursor: CursorTracker,
    stdout_closed: bool,
    shutting_down: bool,
}

impl<W: Write> AcpCoordinator<W> {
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
                    self.fail(format!("failed to read acp stdout: {err}"));
                    break;
                }
                InternalEvent::StderrReadError(err) => {
                    self.fail(format!("failed to read acp stderr: {err}"));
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
            return Err("acp stdin closed".to_string());
        };
        let encoded = serde_json::to_string(value)
            .map_err(|err| format!("failed to serialize acp message: {err}"))?;
        self.cursor.mark();
        writeln!(stdin, "{encoded}")
            .and_then(|()| stdin.flush())
            .map_err(|err| format!("failed to write to acp stdin: {err}"))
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

    fn handle_stdout_line(&mut self, line: &str) -> bool {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return true;
        }
        let message = match parse_message(trimmed) {
            Ok(message) => message,
            Err(err) => {
                return self.emit(SessionEvent::Error {
                    message: format!("malformed acp message: {err}"),
                    class: None,
                    resets_at: None,
                });
            }
        };
        match self.handle_rpc_correlation(&message) {
            CorrelationOutcome::Continue => {}
            CorrelationOutcome::Handled => return true,
            CorrelationOutcome::Stop => return false,
        }

        let output = translate_message(&message, &mut self.state.translator);
        for response in &output.auto_responses {
            if let Err(err) = self.write_json(response) {
                return self.fail(err);
            }
        }
        let mut events = output.events;
        if let Some(pending) = output.pending_permission {
            if self.auto_allows(&events)
                && let Some(option_id) =
                    resolve_permission_option(&pending.options, PermissionDecision::Allow)
            {
                if let Err(err) =
                    self.write_json(&permission_selected_response(&pending.rpc_id, option_id))
                {
                    return self.fail(err);
                }
                events.clear();
            } else {
                self.state.pending_permissions
                    .insert(pending.request_id.clone(), pending);
            }
        }
        for event in events {
            if !self.emit(event) {
                return false;
            }
        }
        true
    }

    fn auto_allows(&self, events: &[SessionEvent]) -> bool {
        let is_request = |allowed: fn(&ToolKind) -> bool| {
            events.iter().any(|event| {
                matches!(event, SessionEvent::PermissionRequested { kind, .. } if allowed(kind))
            })
        };
        match self.state.permission_mode {
            PermissionMode::Ask | PermissionMode::Plan => false,
            PermissionMode::AcceptEdits => is_request(|kind| matches!(kind, ToolKind::FileEdit)),
            PermissionMode::Auto => is_request(|kind| {
                matches!(kind, ToolKind::FileEdit | ToolKind::FileRead | ToolKind::Search)
            }),
            PermissionMode::Bypass => true,
        }
    }

    fn handle_rpc_correlation(&mut self, message: &IncomingMessage) -> CorrelationOutcome {
        match message {
            IncomingMessage::Response {
                id: RequestId::Number(id),
                result,
            } => {
                if self.state.init_request_id == Some(*id) {
                    self.state.init_request_id = None;
                    return if self.handle_initialize_response(result) {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.session_request_id == Some(*id) {
                    self.state.session_request_id = None;
                    return if self.handle_session_open_response(result) {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.model_request_id == Some(*id) {
                    self.state.model_request_id = None;
                    self.state.current_model = self.state.pending_model.take();
                    self.state.ready = true;
                    return if self.maybe_start_next_turn() {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.mode_request_id == Some(*id) {
                    self.state.mode_request_id = None;
                    self.state.current_mode = self.state.pending_mode.take();
                    self.state.ready = true;
                    return if self.maybe_start_next_turn() {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.active_prompt_request_id == Some(*id) {
                    self.state.active_prompt_request_id = None;
                    self.state.turn_in_flight = false;
                    self.state.pending_permissions.clear();
                    let stop_reason = parse_prompt_stop_reason(result);
                    let usage = parse_prompt_usage(result);
                    for event in self.state.translator.finish_turn(stop_reason, usage) {
                        if !self.emit(event) {
                            return CorrelationOutcome::Stop;
                        }
                    }
                    return if self.maybe_start_next_turn() {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                CorrelationOutcome::Continue
            }
            IncomingMessage::Error {
                id: Some(RequestId::Number(id)),
                error,
            } => {
                if self.state.init_request_id == Some(*id) {
                    self.state.init_request_id = None;
                    self.fail(format!(
                        "acp initialize failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Stop;
                }
                if self.state.session_request_id == Some(*id) {
                    self.state.session_request_id = None;
                    self.fail(format!(
                        "acp session start failed ({}): {}",
                        error.code, error.message
                    ));
                    return CorrelationOutcome::Stop;
                }
                if self.state.model_request_id == Some(*id) {
                    self.state.model_request_id = None;
                    self.state.pending_model = None;
                    self.state.ready = true;
                    self.state.queued_inputs.pop_front();
                    if !self.emit(SessionEvent::Error {
                        message: format!(
                            "acp model change failed ({}): {}. Pick another model and resend.",
                            error.code, error.message
                        ),
                        class: None,
                        resets_at: None,
                    }) {
                        return CorrelationOutcome::Stop;
                    }
                    return if self.maybe_start_next_turn() {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.mode_request_id == Some(*id) {
                    self.state.mode_request_id = None;
                    self.state.pending_mode = None;
                    self.state.ready = true;
                    self.state.queued_inputs.pop_front();
                    if !self.emit(SessionEvent::Error {
                        message: format!(
                            "acp mode change failed ({}): {}. Pick another mode and resend.",
                            error.code, error.message
                        ),
                        class: None,
                        resets_at: None,
                    }) {
                        return CorrelationOutcome::Stop;
                    }
                    return if self.maybe_start_next_turn() {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                if self.state.active_prompt_request_id == Some(*id) {
                    self.state.active_prompt_request_id = None;
                    self.state.turn_in_flight = false;
                    self.state.pending_permissions.clear();
                    if let Some(final_message) = self.state.translator.flush_assistant_message()
                        && !self.emit(final_message)
                    {
                        return CorrelationOutcome::Stop;
                    }
                    if !self.emit(SessionEvent::Error {
                        message: format!("acp prompt failed ({}): {}", error.code, error.message),
                        class: None,
                        resets_at: None,
                    }) {
                        return CorrelationOutcome::Stop;
                    }
                    if !self.emit(SessionEvent::TurnCompleted {
                        usage: None,
                        cost_usd: None,
                    }) {
                        return CorrelationOutcome::Stop;
                    }
                    return if self.maybe_start_next_turn() {
                        CorrelationOutcome::Handled
                    } else {
                        CorrelationOutcome::Stop
                    };
                }
                CorrelationOutcome::Continue
            }
            _ => CorrelationOutcome::Continue,
        }
    }

    fn handle_initialize_response(&mut self, result: &Value) -> bool {
        self.state.image_capable = result["agentCapabilities"]["promptCapabilities"]["image"]
            .as_bool()
            .unwrap_or(false);
        let load_session = serde_json::from_value::<InitializeResult>(result.clone())
            .map(|parsed| parsed.agent_capabilities.supports_load_session())
            .unwrap_or(false);
        let session_req_id = self.alloc_id();
        self.state.session_request_id = Some(session_req_id);
        let payload = match (self.state.request.resume.as_deref(), load_session) {
            (Some(session_id), true) => {
                session_load_request(session_req_id, session_id, &self.state.request.cwd)
            }
            _ => session_new_request(session_req_id, &self.state.request.cwd),
        };
        if let Err(err) = self.write_json(&payload) {
            return self.fail(err);
        }
        true
    }

    fn handle_session_open_response(&mut self, result: &Value) -> bool {
        let parsed =
            serde_json::from_value::<SessionOpenResult>(result.clone()).unwrap_or_default();
        let session_id = parsed
            .session_id
            .filter(|id| !id.trim().is_empty())
            .or_else(|| self.state.request.resume.clone());
        let Some(session_id) = session_id else {
            return self.fail("invalid acp session response: missing sessionId".to_string());
        };
        let current_model = parsed.models.and_then(|models| models.current_model_id);
        self.state.model_switchable = current_model.is_some();
        let model = current_model.clone().or_else(|| self.state.request.model.clone());
        let (current_mode, available_modes) = match parsed.modes {
            Some(modes) => (
                modes.current_mode_id,
                modes
                    .available_modes
                    .into_iter()
                    .map(|entry| entry.id)
                    .collect::<Vec<_>>(),
            ),
            None => (None, Vec::new()),
        };

        self.state.current_model = current_model;
        self.state.current_mode = current_mode.clone();
        self.state.available_modes = available_modes.clone();
        if let Some(event) =
            self.state.translator
                .record_session_started(session_id.clone(), model, current_mode.clone())
            && !self.emit(event)
        {
            return false;
        }

        if let Some(target_mode) = select_mode_id(self.state.request.permission_mode, &available_modes)
            && current_mode.as_deref() != Some(target_mode.as_str())
        {
            let mode_req_id = self.alloc_id();
            self.state.mode_request_id = Some(mode_req_id);
            self.state.pending_mode = Some(target_mode.clone());
            if let Err(err) = self.write_json(&session_set_mode_request(
                mode_req_id,
                &session_id,
                &target_mode,
            )) {
                return self.fail(err);
            }
            return true;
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
                if self.state.turn_in_flight {
                    if !self.cancel_pending_permissions() {
                        return false;
                    }
                    if let Some(session_id) = self.state.translator.session_id().map(str::to_string) {
                        if let Err(err) = self.write_json(&session_cancel_notification(&session_id))
                        {
                            return self.fail(err);
                        }
                    }
                    self.state.queued_inputs.push_front(input);
                    return true;
                }
                self.state.queued_inputs.push_back(input);
                self.maybe_start_next_turn()
            }
            DriverCommand::Interrupt => {
                self.state.queued_inputs.clear();
                if !self.cancel_pending_permissions() {
                    return false;
                }
                if !self.state.turn_in_flight {
                    return true;
                }
                let Some(session_id) = self.state.translator.session_id().map(str::to_string) else {
                    return true;
                };
                if let Err(err) = self.write_json(&session_cancel_notification(&session_id)) {
                    return self.fail(err);
                }
                true
            }
            DriverCommand::ResolvePermission {
                request_id,
                decision,
                mode,
                message: _,
            } => {
                let Some(pending) = self.state.pending_permissions.get(&request_id).cloned() else {
                    return self.emit(SessionEvent::Error {
                        message: format!("Unknown permission request: {request_id}"),
                        class: None,
                        resets_at: None,
                    });
                };
                let response = match resolve_permission_option(&pending.options, decision) {
                    Some(option_id) => permission_selected_response(&pending.rpc_id, option_id),
                    None => permission_cancelled_response(&pending.rpc_id),
                };
                if let Err(err) = self.write_json(&response) {
                    self.fail(err);
                    self.emit(SessionEvent::PermissionResolved {
                        request_id,
                        decision: PermissionDecision::Deny,
                    });
                    return false;
                }
                self.state.pending_permissions.remove(&request_id);
                if decision != PermissionDecision::Deny
                    && let Some(mode) = mode
                    && !self.switch_mode_live(mode)
                {
                    return false;
                }
                self.emit(SessionEvent::PermissionResolved {
                    request_id,
                    decision,
                })
            }
            DriverCommand::AnswerQuestion { request_id, .. } => {
                self.emit(SessionEvent::Error {
                    message: format!("Unknown question request: {request_id}"),
                    class: None,
                    resets_at: None,
                })
            }
            DriverCommand::Shutdown => {
                self.shutting_down = true;
                false
            }
            DriverCommand::RollbackConversation { .. } => self.emit(SessionEvent::Error {
                message: "The ACP driver does not support conversation rollback.".to_string(),
                class: None,
                resets_at: None,
            }),
            DriverCommand::Compact => self.emit(SessionEvent::Error {
                message: "The ACP driver does not support compaction.".to_string(),
                class: None,
                resets_at: None,
            }),
            DriverCommand::Mcp(_) | DriverCommand::RemoteControl(_) => true,
        }
    }

    fn cancel_pending_permissions(&mut self) -> bool {
        let pending: Vec<PendingPermission> =
            self.state.pending_permissions.drain().map(|(_, p)| p).collect();
        for permission in pending {
            if let Err(err) = self.write_json(&permission_cancelled_response(&permission.rpc_id)) {
                return self.fail(err);
            }
            if !self.emit(SessionEvent::PermissionResolved {
                request_id: permission.request_id,
                decision: PermissionDecision::Deny,
            }) {
                return false;
            }
        }
        true
    }

    fn switch_mode_live(&mut self, mode: PermissionMode) -> bool {
        self.state.permission_mode = mode;
        let Some(target) = select_mode_id(mode, &self.state.available_modes) else {
            return true;
        };
        if self.state.current_mode.as_deref() == Some(target.as_str()) {
            return true;
        }
        let Some(session_id) = self.state.translator.session_id().map(str::to_string) else {
            return true;
        };
        let id = self.alloc_id();
        self.state.mode_request_id = Some(id);
        self.state.pending_mode = Some(target.clone());
        if let Err(err) = self.write_json(&session_set_mode_request(id, &session_id, &target)) {
            return self.fail(err);
        }
        true
    }

    fn maybe_start_next_turn(&mut self) -> bool {
        if !self.state.ready || self.state.turn_in_flight {
            return true;
        }
        let Some(session_id) = self.state.translator.session_id().map(str::to_string) else {
            return true;
        };
        let Some(next_input) = self.state.queued_inputs.front() else {
            return true;
        };
        let target_model = next_input.selection.model.clone();
        let requested_mode = next_input.selection.permission_mode;
        let target_mode = select_mode_id(requested_mode, &self.state.available_modes);
        if requested_mode == PermissionMode::Plan && target_mode.is_none() {
            self.state.queued_inputs.pop_front();
            return self.emit(SessionEvent::Error {
                message: "This agent does not advertise a plan mode; pick another permission mode and resend.".to_string(),
                class: None,
                resets_at: None,
            });
        }
        if let Some(model) = target_model
            && Some(&model) != self.state.current_model.as_ref()
        {
            if !self.state.model_switchable {
                self.state.queued_inputs.pop_front();
                return self.emit(SessionEvent::Error {
                    message: format!(
                        "This agent does not support switching models in a session; start a new session to use {model}."
                    ),
                    class: None,
                    resets_at: None,
                });
            }
            let id = self.alloc_id();
            self.state.model_request_id = Some(id);
            self.state.pending_model = Some(model.clone());
            self.state.ready = false;
            if let Err(err) = self.write_json(&session_set_model_request(id, &session_id, &model)) {
                return self.fail(err);
            }
            return true;
        }
        if let Some(mode) = target_mode
            && self.state.current_mode.as_ref() != Some(&mode)
        {
            let id = self.alloc_id();
            self.state.mode_request_id = Some(id);
            self.state.pending_mode = Some(mode.clone());
            self.state.ready = false;
            if let Err(err) = self.write_json(&session_set_mode_request(id, &session_id, &mode)) {
                return self.fail(err);
            }
            return true;
        }
        let Some(next_input) = self.state.queued_inputs.pop_front() else {
            return true;
        };
        self.state.permission_mode = next_input.selection.permission_mode;
        let mut text = next_input.text;
        let mut images = Vec::new();
        for path in &next_input.images {
            if !self.state.image_capable {
                text.push_str(&format!("\n{}", path.display()));
                continue;
            }
            let Some(mime) = chat_session::image_mime_type(path) else {
                return self.fail(format!("Unsupported image format: {}", path.display()));
            };
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    return self.fail(format!("Cannot read image {}: {error}", path.display()));
                }
            };
            images.push(json!({"type":"image", "mimeType":mime, "data":base64::engine::general_purpose::STANDARD.encode(bytes)}));
        }
        let mut prompt = vec![json!({"type":"text", "text":text})];
        prompt.extend(images);
        let id = self.alloc_id();
        self.state.active_prompt_request_id = Some(id);
        self.state.turn_in_flight = true;
        let turn_started = self.state.translator.begin_turn();
        if !self.emit(turn_started) {
            return false;
        }
        if let Err(err) = self.write_json(&session_prompt_request(id, &session_id, prompt)) {
            self.state.active_prompt_request_id = None;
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
                    let status_text = format!("acp server exited ({})", exit.description);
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
                let status_text = format!("acp server exited (wait failed: {err})");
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
    use std::io;
    use std::sync::{Arc, Mutex};

    use serde_json::json;
    use chat_session::PermissionMode;

    use super::*;

    pub(super) struct FakeProcess {
        exit: ExitResult,
        killed: bool,
    }

    impl FakeProcess {
        fn new(code: i32) -> Self {
            Self {
                exit: ExitResult {
                    success: code == 0,
                    code: Some(code),
                    description: format!("exit code: {code}"),
                },
                killed: false,
            }
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitResult>> {
            Ok(self.killed.then(|| self.exit.clone()))
        }

        pub(super) fn kill(&mut self) -> io::Result<()> {
            self.killed = true;
            Ok(())
        }

        pub(super) fn wait(&mut self) -> io::Result<ExitResult> {
            Ok(self.exit.clone())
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
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn base_request(permission_mode: PermissionMode, resume: Option<String>) -> StartRequest {
        StartRequest {
            cwd: std::env::temp_dir(),
            model: None,
            resume,
            effort: None,
            permission_mode,
            fast: false,
            env: Vec::new(),
            append_system_prompt: None,
            fork: None,
            remote_control: false,
        }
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
        let mut coordinator = AcpCoordinator::new(process, writer.clone(), None, config);
        coordinator.state = state;
        coordinator.cursor = CursorTracker::enabled();
        coordinator.serve(rx);
        (event_rx.into_iter().collect(), writer.lines())
    }

    #[test]
    fn streamed_text_is_whole_after_continuing_from_the_last_cursor() {
        let mut state = DriverState::new(base_request(PermissionMode::Ask, None));
        state.translator.record_session_started("s".into(), None, None);
        state.ready = true;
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
        let chunk = |seq, text: &str| {
            InternalEvent::RelayLine(
                seq,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}}).to_string(),
            )
        };
        let (events, written) = serve_restored(
            state,
            vec![InternalEvent::Command(DriverCommand::Send(input)), chunk(1, "one "), chunk(2, "two ")],
        );
        let (seq, saved) = events
            .iter()
            .rev()
            .find_map(|event| match event {
                SessionEvent::RelayCursor { seq, state } => Some((*seq, state.clone())),
                _ => None,
            })
            .expect("a cursor");
        assert_eq!(seq, 0, "streamed text must stay replayable");
        let restored: DriverState = serde_json::from_value(saved).unwrap();
        assert!(restored.busy());

        let done = json!({"jsonrpc":"2.0","id":written[0]["id"],"result":{"stopReason":"end_turn"}}).to_string();
        let (events, written) = serve_restored(
            restored,
            vec![chunk(1, "one "), chunk(2, "two "), chunk(3, "three"), InternalEvent::RelayLine(4, done)],
        );
        assert!(written.is_empty(), "no second handshake or prompt: {written:?}");
        assert!(events.iter().any(|event| matches!(event, SessionEvent::AssistantMessage { text, .. } if text == "one two three")));
        assert!(events.iter().any(|event| matches!(event, SessionEvent::TurnCompleted { .. })));
    }

    #[test]
    fn sends_model_change_only_once() {
        let writer = SharedWriter::default();
        let (event_tx, _events) = mpsc::channel();
        let mut coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );
        assert!(coordinator.handle_session_open_response(
            &json!({"sessionId":"s", "models":{"currentModelId":"old"}})
        ));
        let input = || UserInput {
            text: "hello".into(),
            images: Vec::new(),
            selection: chat_session::TurnSelection {
                model: Some("new".into()),
                effort: None,
                permission_mode: PermissionMode::Ask,
                fast: false,
            },
        };
        assert!(coordinator.handle_command(DriverCommand::Send(input())));
        assert!(
            coordinator
                .handle_stdout_line(&json!({"jsonrpc":"2.0", "id":1, "result":{}}).to_string())
        );
        assert!(coordinator.handle_command(DriverCommand::Send(input())));
        assert!(coordinator.handle_stdout_line(
            &json!({"jsonrpc":"2.0", "id":2, "result":{"stopReason":"end_turn"}}).to_string()
        ));
        let sent = writer.lines();
        assert_eq!(
            sent.iter()
                .filter(|entry| entry["method"] == "session/set_model")
                .count(),
            1
        );
        assert_eq!(sent[0]["params"]["modelId"], "new");
        assert_eq!(
            sent.iter()
                .filter(|entry| entry["method"] == "session/prompt")
                .count(),
            2
        );
    }

    #[test]
    fn handshake_sets_mode_and_dispatches_queued_prompt() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::AcceptEdits, None),
            },
        );

        internal_tx
            .send(InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "reply ok".to_string(),
                images: Vec::new(),
                selection: chat_session::TurnSelection {
                    model: None,
                    effort: None,
                    permission_mode: PermissionMode::AcceptEdits,
                    fast: false,
                },
            })))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "protocolVersion": 1,
                        "agentCapabilities": { "loadSession": true }
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "result": {
                        "sessionId": "sess-1",
                        "models": { "currentModelId": "gemini-4-neon-high" },
                        "modes": {
                            "currentModeId": "default",
                            "availableModes": [
                                { "id": "default" },
                                { "id": "accept-edits" }
                            ]
                        }
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "result": null
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-1",
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": { "type": "text", "text": "ok" }
                        }
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "result": {
                        "stopReason": "end_turn",
                        "usage": {
                            "inputTokens": 10,
                            "outputTokens": 2,
                            "cachedReadTokens": 0,
                            "cachedWriteTokens": 0
                        }
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();

        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert_eq!(sent[0]["method"], "initialize");
        assert_eq!(sent[0]["params"]["clientInfo"]["name"], "panorama");
        assert_eq!(sent[1]["method"], "session/new");
        assert_eq!(sent[2]["method"], "session/set_mode");
        assert_eq!(sent[2]["params"]["modeId"], "accept-edits");
        assert_eq!(sent[3]["method"], "session/prompt");
        assert_eq!(sent[3]["params"]["sessionId"], "sess-1");

        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::SessionStarted {
                provider_session_id,
                model: Some(model)
            } if provider_session_id == "sess-1" && model == "gemini-4-neon-high"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::AssistantMessage { text, .. } if text == "ok"
        )));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::TurnCompleted { usage: Some(_), .. }))
        );
    }

    #[test]
    fn resume_uses_session_load_only_when_advertised() {
        let writer = SharedWriter::default();
        let (event_tx, _event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, Some("prev-session".to_string())),
            },
        );

        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "protocolVersion": 1,
                        "agentCapabilities": { "loadSession": true }
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert_eq!(sent[1]["method"], "session/load");
        assert_eq!(sent[1]["params"]["sessionId"], "prev-session");
    }

    fn replay_permission(mode: PermissionMode, kind: &str) -> (Vec<Value>, Vec<SessionEvent>) {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(mode, None),
            },
        );
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": "perm-1",
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": "sess-1",
                        "toolCall": {"toolCallId": "call-1", "kind": kind, "title": "t"},
                        "options": [
                            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
                        ]
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);
        (writer.lines(), event_rx.try_iter().collect())
    }

    fn answered(sent: &[Value]) -> bool {
        sent.iter().any(|entry| entry["id"] == "perm-1")
    }

    fn surfaced(events: &[SessionEvent]) -> bool {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::PermissionRequested { .. }))
    }

    #[test]
    fn ask_mode_surfaces_every_permission_request() {
        for kind in ["edit", "execute"] {
            let (sent, events) = replay_permission(PermissionMode::Ask, kind);
            assert!(!answered(&sent), "{kind}");
            assert!(surfaced(&events), "{kind}");
        }
    }

    #[test]
    fn accept_edits_auto_allows_only_edits() {
        let (sent, events) = replay_permission(PermissionMode::AcceptEdits, "edit");
        assert!(answered(&sent));
        assert!(!surfaced(&events));
        let (sent, events) = replay_permission(PermissionMode::AcceptEdits, "execute");
        assert!(!answered(&sent));
        assert!(surfaced(&events));
    }

    #[test]
    fn auto_mode_allows_edits_and_reads_but_surfaces_the_rest() {
        for kind in ["edit", "read", "search"] {
            let (sent, events) = replay_permission(PermissionMode::Auto, kind);
            assert!(answered(&sent), "{kind}");
            assert!(!surfaced(&events), "{kind}");
        }
        for kind in ["execute", "fetch", "delete", "other"] {
            let (sent, events) = replay_permission(PermissionMode::Auto, kind);
            assert!(!answered(&sent), "{kind}");
            assert!(surfaced(&events), "{kind}");
        }
    }

    #[test]
    fn bypass_auto_allows_everything() {
        let (sent, events) = replay_permission(PermissionMode::Bypass, "execute");
        assert!(answered(&sent));
        assert!(!surfaced(&events));
    }

    #[test]
    fn permission_resolution_uses_option_id_for_decision() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );

        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": "perm-1",
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": "sess-1",
                        "toolCall": {
                            "toolCallId": "call-1",
                            "kind": "execute",
                            "title": "echo hi"
                        },
                        "options": [
                            { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
                            { "optionId": "deny", "name": "Deny", "kind": "reject_once" }
                        ]
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::Command(DriverCommand::ResolvePermission {
                request_id: "perm-1".to_string(),
                decision: PermissionDecision::Allow,
                mode: None,
                message: None,
            }))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert_eq!(
            sent[1],
            json!({
                "jsonrpc": "2.0",
                "id": "perm-1",
                "result": {
                    "outcome": {
                        "outcome": "selected",
                        "optionId": "allow"
                    }
                }
            })
        );
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::PermissionResolved {
                request_id,
                decision: PermissionDecision::Allow
            } if request_id == "perm-1"
        )));
    }

    #[test]
    fn interrupt_cancels_pending_permission_requests() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );

        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({
                    "jsonrpc": "2.0",
                    "id": "perm-2",
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": "sess-1",
                        "toolCall": {
                            "toolCallId": "call-2",
                            "kind": "execute",
                            "title": "echo hi"
                        },
                        "options": [
                            { "optionId": "allow", "name": "Allow", "kind": "allow_once" }
                        ]
                    }
                })
                .to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Interrupt))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert_eq!(
            sent[1],
            json!({
                "jsonrpc": "2.0",
                "id": "perm-2",
                "result": {
                    "outcome": {
                        "outcome": "cancelled"
                    }
                }
            })
        );
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::PermissionResolved {
                request_id,
                decision: PermissionDecision::Deny
            } if request_id == "perm-2"
        )));
    }

    fn send_lines(tx: &mpsc::Sender<InternalEvent>, lines: &[Value]) {
        for v in lines {
            tx.send(InternalEvent::StdoutLine(v.to_string())).unwrap();
        }
    }

    #[test]
    fn no_models_agent_rejects_model_switch_without_sending_prompt() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"sess-1"}}),
            ],
        );
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "hello".to_string(),
                images: Vec::new(),
                selection: chat_session::TurnSelection {
                    model: Some("gpt-4".to_string()),
                    effort: None,
                    permission_mode: PermissionMode::Ask,
                    fast: false,
                },
            })))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(
            events.iter().any(|e| matches!(e, SessionEvent::Error { message, .. } if message.contains("does not support switching models"))),
            "expected capability error, got: {events:?}"
        );
        let sent = writer.lines();
        assert!(
            !sent.iter().any(|v| v["method"] == "session/prompt"),
            "prompt must not be sent when model switch not supported"
        );
        assert!(
            !sent.iter().any(|v| v["method"] == "session/set_model"),
            "set_model must not be sent when not supported"
        );
    }

    #[test]
    fn mode_error_fails_turn_and_keeps_session_alive() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::AcceptEdits, None),
            },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "result": {
                        "sessionId": "sess-1",
                        "models": {"currentModelId": "gemini"},
                        "modes": {
                            "currentModeId": "default",
                            "availableModes": [{"id": "default"}, {"id": "accept-edits"}]
                        }
                    }
                }),
            ],
        );
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "hello".to_string(),
                images: Vec::new(),
                selection: chat_session::TurnSelection {
                    model: None,
                    effort: None,
                    permission_mode: PermissionMode::AcceptEdits,
                    fast: false,
                },
            })))
            .unwrap();
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":3,"error":{"code":-32600,"message":"mode not supported"}}),
            ],
        );
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::Error { .. })),
            "expected error event"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::Exited { .. })),
            "session must still exit cleanly"
        );
    }

    fn acp_selection(permission_mode: PermissionMode) -> chat_session::TurnSelection {
        chat_session::TurnSelection {
            model: None,
            effort: None,
            permission_mode,
            fast: false,
        }
    }

    #[test]
    fn steer_mid_turn_cancels_and_sends_next() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"sess-1"}}),
            ],
        );
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "first".to_string(),
                images: Vec::new(),
                selection: acp_selection(PermissionMode::Ask),
            })))
            .unwrap();
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Steer(UserInput {
                text: "steered".to_string(),
                images: Vec::new(),
                selection: acp_selection(PermissionMode::Ask),
            })))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}).to_string(),
            ))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}).to_string(),
            ))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert!(
            sent.iter().any(|v| v["method"] == "session/cancel"),
            "steer mid turn must cancel the running prompt"
        );
        let prompts: Vec<&Value> = sent
            .iter()
            .filter(|v| v["method"] == "session/prompt")
            .collect();
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[0]["params"]["prompt"][0]["text"], "first");
        assert_eq!(prompts[1]["params"]["prompt"][0]["text"], "steered");
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::UserMessage { text, .. } if text == "steered"
        )));
    }

    fn permission_request_line(id: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "sess-1",
                "toolCall": { "toolCallId": "call-9", "kind": "edit", "title": "exit plan" },
                "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }]
            }
        })
    }

    #[test]
    fn steer_mid_turn_cancels_pending_permission_requests() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig { event_tx, request: base_request(PermissionMode::Ask, None) },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"sess-1"}}),
            ],
        );
        let input = |text: &str| UserInput {
            text: text.to_string(),
            images: Vec::new(),
            selection: acp_selection(PermissionMode::Ask),
        };
        internal_tx.send(InternalEvent::Command(DriverCommand::Send(input("first")))).unwrap();
        send_lines(&internal_tx, &[permission_request_line("perm-9")]);
        internal_tx.send(InternalEvent::Command(DriverCommand::Steer(input("steered")))).unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert!(sent.iter().any(|v| v["id"] == "perm-9" && v["result"]["outcome"]["outcome"] == "cancelled"));
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::PermissionResolved { request_id, decision: PermissionDecision::Deny } if request_id == "perm-9"
        )));
    }

    #[test]
    fn allow_with_mode_switches_the_session_mode_live() {
        let writer = SharedWriter::default();
        let (event_tx, _event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig { event_tx, request: base_request(PermissionMode::Ask, None) },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"sess-1","modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Default"},{"id":"accept-edits","name":"Edits"}]}}}),
                permission_request_line("perm-3"),
            ],
        );
        internal_tx
            .send(InternalEvent::Command(DriverCommand::ResolvePermission {
                request_id: "perm-3".to_string(),
                decision: PermissionDecision::Allow,
                mode: Some(PermissionMode::AcceptEdits),
                message: None,
            }))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        let set_mode = sent
            .iter()
            .find(|v| v["method"] == "session/set_mode")
            .expect("set_mode not sent");
        assert_eq!(set_mode["params"]["modeId"], "accept-edits");
    }

    #[test]
    fn steer_when_idle_starts_a_prompt_directly() {
        let writer = SharedWriter::default();
        let (event_tx, _event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"sess-1"}}),
            ],
        );
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Steer(UserInput {
                text: "only".to_string(),
                images: Vec::new(),
                selection: acp_selection(PermissionMode::Ask),
            })))
            .unwrap();
        internal_tx
            .send(InternalEvent::StdoutLine(
                json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}).to_string(),
            ))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert!(
            sent.iter().all(|v| v["method"] != "session/cancel"),
            "idle steer must not cancel"
        );
        let prompts: Vec<&Value> = sent
            .iter()
            .filter(|v| v["method"] == "session/prompt")
            .collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0]["params"]["prompt"][0]["text"], "only");
    }

    #[test]
    fn plan_mode_selects_advertised_plan_mode_at_start() {
        let writer = SharedWriter::default();
        let (event_tx, _event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Plan, None),
            },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({
                    "jsonrpc":"2.0",
                    "id":2,
                    "result": {
                        "sessionId":"sess-1",
                        "modes": {
                            "currentModeId":"default",
                            "availableModes":[{"id":"default"},{"id":"plan"}]
                        }
                    }
                }),
            ],
        );
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        let mode_request = sent
            .iter()
            .find(|v| v["method"] == "session/set_mode")
            .expect("set_mode not sent");
        assert_eq!(mode_request["params"]["modeId"], "plan");
    }

    #[test]
    fn plan_mode_without_advertised_plan_mode_fails_the_turn() {
        let writer = SharedWriter::default();
        let (event_tx, event_rx) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel();
        let coordinator = AcpCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            CoordinatorConfig {
                event_tx,
                request: base_request(PermissionMode::Ask, None),
            },
        );
        send_lines(
            &internal_tx,
            &[
                json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
                json!({
                    "jsonrpc":"2.0",
                    "id":2,
                    "result": {
                        "sessionId":"sess-1",
                        "modes": {
                            "currentModeId":"default",
                            "availableModes":[{"id":"default"}]
                        }
                    }
                }),
            ],
        );
        internal_tx
            .send(InternalEvent::Command(DriverCommand::Send(UserInput {
                text: "plan it".to_string(),
                images: Vec::new(),
                selection: acp_selection(PermissionMode::Plan),
            })))
            .unwrap();
        internal_tx.send(InternalEvent::StdoutClosed).unwrap();
        coordinator.run(internal_rx);

        let sent = writer.lines();
        assert!(
            sent.iter().all(|v| v["method"] != "session/prompt"),
            "prompt must not be sent when plan mode is unsupported"
        );
        let events: Vec<SessionEvent> = event_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Error { message, .. } if message.contains("plan mode")
        )));
    }
}
