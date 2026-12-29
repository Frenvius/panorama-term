use base64::Engine as _;
mod history;
mod translate;

pub use history::{cwd_slug, history_title, list_history, load_history_events, parse_transcript};

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use chat_session::relay::{
    self, CursorTracker, Reattached, RelayClient, RelayExit, RelayLaunch, RelayTarget, RelayedProcess, read_bounded_line,
};
use chat_session::serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use chat_session::{
    CompactionTrigger, Driver, DriverCommand, DriverError, DriverSession, McpAction,
    McpServerInfo, PermissionDecision, PermissionMode, SessionEvent, StartRequest,
};
use translate::Translator;

const STDOUT_LINE_LIMIT: usize = 8 * 1024 * 1024;
const STDERR_LINE_LIMIT: usize = 64 * 1024;
const STDERR_LINE_TAIL_BYTES: usize = 4096;
const STDERR_TAIL_LIMIT: usize = 20;
const TITLE_PROMPT_MAX_CHARS: usize = 2000;

pub struct ClaudeDriver;

enum Message {
    Command(DriverCommand),
    Line(String),
    RelayLine(u64, String),
    ReadError(String),
    StdoutClosed,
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

    fn wait(&mut self) -> std::io::Result<ExitResult> {
        match self {
            Self::Real(child) => child.wait().map(ExitResult::from),
            Self::Relayed(relayed) => relayed.wait().map(ExitResult::from),
            #[cfg(test)]
            Self::Fake(fake) => fake.wait(),
        }
    }
}

fn kill_and_reap(child: &mut Child) {
    if let Err(error) = child.kill() {
        log::debug!("Could not stop Claude: {error}");
    }
    if let Err(error) = child.wait() {
        log::debug!("Could not reap Claude: {error}");
    }
}

fn write_json(stdin: &mut impl Write, value: &Value) -> std::io::Result<()> {
    writeln!(stdin, "{value}")?;
    stdin.flush()
}

// Asked here and not with a CLI flag: an older CLI ignores the field but exits on an unknown flag.
fn request_prompt_suggestions(stdin: &mut impl Write) {
    let request = json!({"type":"control_request","request_id":"initialize","request":{"subtype":"initialize","promptSuggestions":true}});
    if let Err(error) = write_json(stdin, &request) {
        log::warn!("Cannot ask Claude for prompt suggestions: {error}");
    }
}

fn remote_control_request(enabled: bool) -> Value {
    json!({"type":"control_request","request_id":REMOTE_CONTROL_REQUEST_ID,"request":{"subtype":"remote_control","enabled":enabled}})
}

fn request_remote_control(stdin: &mut impl Write) {
    if let Err(error) = write_json(stdin, &remote_control_request(true)) {
        log::warn!("Cannot ask Claude for remote control: {error}");
    }
}

// The CLI replays every user message it accepts, so one this driver did not send was typed on another device.
fn replayed_text(value: &Value) -> Option<String> {
    if value["isSynthetic"] == true || !value["parent_tool_use_id"].is_null() {
        return None;
    }
    let content = &value["message"]["content"];
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let text = match content.as_str() {
        Some(text) => text.to_owned(),
        None => blocks.iter().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n"),
    };
    let text = text.trim();
    if text.is_empty() {
        return blocks.iter().any(|block| block["type"] == "image").then(|| "[Image]".to_owned());
    }
    if text.starts_with("<command-name>") {
        let command = tag_text(text, "command-name")?;
        let args = tag_text(text, "command-args").unwrap_or_default();
        return Some(format!("{command} {args}").trim().to_owned());
    }
    let internal = ["<local-command-", "<task-notification", "<system-reminder", "[Request interrupted"];
    (!internal.iter().any(|prefix| text.starts_with(prefix))).then(|| text.to_owned())
}

fn tag_text<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    rest.split_once(&format!("</{tag}>")).map(|(inner, _)| inner.trim())
}

fn permission_mode_from(name: &str) -> Option<PermissionMode> {
    [PermissionMode::Ask, PermissionMode::AcceptEdits, PermissionMode::Auto, PermissionMode::Bypass, PermissionMode::Plan]
        .into_iter()
        .find(|mode| permission_mode_name(*mode) == name)
}

fn tail_slice(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut start = text.len() - max_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

fn spawn_command_forwarder(
    commands_rx: mpsc::Receiver<DriverCommand>,
    tx: mpsc::Sender<Message>,
) -> Result<(), DriverError> {
    thread::Builder::new()
        .name("claude-commands".to_string())
        .spawn(move || {
            while let Ok(command) = commands_rx.recv() {
                if tx.send(Message::Command(command)).is_err() {
                    return;
                }
            }
            if tx.send(Message::Command(DriverCommand::Shutdown)).is_err() {
                log::debug!("Claude session already stopped");
            }
        })
        .map(|_| ())
        .map_err(|e| DriverError::Unavailable(format!("Cannot spawn Claude command thread: {e}")))
}

fn spawn_stdout_reader(stdout: ChildStdout, tx: mpsc::Sender<Message>) -> Result<(), DriverError> {
    thread::Builder::new()
        .name("claude-stdout".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_bounded_line(&mut reader, STDOUT_LINE_LIMIT) {
                    Ok(Some(line)) => {
                        if tx.send(Message::Line(line)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        let _ = tx.send(Message::ReadError(error.to_string()));
                        return;
                    }
                }
            }
            if tx.send(Message::StdoutClosed).is_err() {
                log::debug!("Claude session already stopped");
            }
        })
        .map(|_| ())
        .map_err(|e| DriverError::Unavailable(format!("Cannot spawn Claude stdout thread: {e}")))
}

fn spawn_stderr_collector(
    stderr: ChildStderr,
) -> Result<JoinHandle<VecDeque<String>>, DriverError> {
    thread::Builder::new()
        .name("claude-stderr".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut tail = VecDeque::with_capacity(STDERR_TAIL_LIMIT);
            while let Ok(Some(line)) = read_bounded_line(&mut reader, STDERR_LINE_LIMIT) {
                tail.push_back(tail_slice(&line, STDERR_LINE_TAIL_BYTES));
                if tail.len() > STDERR_TAIL_LIMIT {
                    tail.pop_front();
                }
            }
            tail
        })
        .map_err(|e| DriverError::Unavailable(format!("Cannot spawn Claude stderr thread: {e}")))
}

fn permission_mode_name(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "default",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Auto => "auto",
        PermissionMode::Bypass => "bypassPermissions",
        PermissionMode::Plan => "plan",
    }
}

fn claude_args(request: &StartRequest) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".to_string(),
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--include-partial-messages".to_string(),
        "--include-hook-events".to_string(),
        "--permission-prompt-tool".to_string(),
        "stdio".to_string(),
        "--replay-user-messages".to_string(),
        "--permission-mode".to_string(),
        permission_mode_name(request.permission_mode).to_string(),
    ];
    if request.fast {
        args.push("--fast-mode".to_string());
        args.push("on".to_string());
    }
    if let Some(effort) = request.effort {
        args.push("--effort".to_string());
        args.push(effort.as_str().to_string());
    }
    if let Some(model) = &request.model {
        args.push("--model".to_string());
        args.push(model.clone());
    }
    if let Some(resume) = &request.resume {
        args.push("--resume".to_string());
        args.push(resume.clone());
    }
    if let Some(prompt) = &request.append_system_prompt {
        args.push("--append-system-prompt".to_string());
        args.push(prompt.clone());
    }
    args
}

fn child_env(request: &StartRequest) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    // The CLI drops the Artifact tool in -p mode unless this is set.
    let mut env = vec![("CLAUDE_CODE_ARTIFACT".into(), "1".into())];
    env.extend(request.env.iter().cloned());
    env
}

impl ClaudeDriver {
    // The CLI runs under a relay process, so it outlives this process and `reattach` can pick it up again.
    pub fn start_relayed(&self, request: StartRequest, target: RelayTarget) -> Result<DriverSession, DriverError> {
        let client = relay::launch(RelayLaunch {
            target,
            program: chat_process::resolve_program("claude").unwrap_or_else(|| "claude".into()),
            args: claude_args(&request),
            cwd: request.cwd.clone(),
            env: child_env(&request),
            strip_env: Vec::new(),
        })
        .map_err(|e| DriverError::Unavailable(format!("Cannot start Claude CLI: {e}")))?;
        request_prompt_suggestions(&mut client.handle.input());
        if request.remote_control {
            request_remote_control(&mut client.handle.input());
        }
        let state = DriverState {
            permission_mode: request.permission_mode,
            title_requested: request.resume.is_some(),
            model: request.model,
            ..DriverState::default()
        };
        run_relayed(client, state, Vec::new())
    }

    // `ask_again` repeats unanswered permission requests, for a caller whose judge died with the previous process.
    pub fn reattach(&self, record: &Path, ask_again: bool) -> Result<Reattached, DriverError> {
        let (client, state) = relay::attach_with_state::<DriverState>(record)?;
        let mut state = state.unwrap_or_default();
        // requests written after the last cursor already used the next few ids
        state.request_number += REATTACH_REQUEST_GAP;
        let (busy, awaiting_answer) = (state.busy, !state.questions.is_empty());
        let awaiting_permission = awaiting_answer || !state.permissions.is_empty();
        let repeated = if ask_again {
            state.permissions.iter().flat_map(|(id, request)| {
                Translator::default().translate_value(
                    &json!({"type":"control_request","request_id":id,"request":request}),
                )
            }).collect()
        } else {
            Vec::new()
        };
        let session = run_relayed(client, state, repeated)?;
        Ok(Reattached { session, busy, awaiting_permission, awaiting_answer })
    }
}

fn run_relayed(
    client: RelayClient,
    state: DriverState,
    first_events: Vec<SessionEvent>,
) -> Result<DriverSession, DriverError> {
    let (events_tx, events_rx) = mpsc::channel();
    let (commands_tx, commands_rx) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let handle = client.handle.clone();
    if let Err(error) = spawn_command_forwarder(commands_rx, tx.clone()) {
        let _ = handle.kill();
        return Err(error);
    }
    let process = RelayedProcess::follow(client, tx, Message::RelayLine, Message::StdoutClosed);
    for event in first_events {
        let _ = events_tx.send(event);
    }
    let mut coordinator = ClaudeCoordinator::new(ChildProcess::Relayed(process), handle.input(), None, events_tx);
    coordinator.state = state;
    coordinator.cursor = CursorTracker::enabled();
    coordinator.request_mcp_status();
    let spawned = thread::Builder::new()
        .name("claude-coordinator".to_string())
        .spawn(move || coordinator.run(rx));
    if let Err(error) = spawned {
        let _ = handle.kill();
        return Err(DriverError::Unavailable(format!("Cannot spawn Claude coordinator thread: {error}")));
    }
    Ok(DriverSession::new(events_rx, commands_tx).committing_to(handle))
}

impl Driver for ClaudeDriver {
    fn start(&self, request: StartRequest) -> Result<DriverSession, DriverError> {
        let mut command = chat_process::hidden_command("claude");
        command.envs(child_env(&request));
        command.args(claude_args(&request));
        let mut child = command
            .current_dir(request.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| DriverError::Unavailable(format!("Cannot start Claude CLI: {e}")))?;

        let Some(mut stdin) = child.stdin.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable("Claude stdin unavailable".into()));
        };
        let Some(stdout) = child.stdout.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable("Claude stdout unavailable".into()));
        };
        let Some(stderr) = child.stderr.take() else {
            kill_and_reap(&mut child);
            return Err(DriverError::Unavailable("Claude stderr unavailable".into()));
        };

        let (events_tx, events_rx) = mpsc::channel();
        let (commands_tx, commands_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();

        if let Err(error) = spawn_command_forwarder(commands_rx, tx.clone()) {
            kill_and_reap(&mut child);
            return Err(error);
        }
        if let Err(error) = spawn_stdout_reader(stdout, tx) {
            kill_and_reap(&mut child);
            return Err(error);
        }
        let stderr_handle = match spawn_stderr_collector(stderr) {
            Ok(handle) => handle,
            Err(error) => {
                kill_and_reap(&mut child);
                return Err(error);
            }
        };

        request_prompt_suggestions(&mut stdin);
        if request.remote_control {
            request_remote_control(&mut stdin);
        }
        let mut coordinator = ClaudeCoordinator::new(
            ChildProcess::Real(child),
            stdin,
            Some(stderr_handle),
            events_tx,
        );
        coordinator.state.permission_mode = request.permission_mode;
        coordinator.state.title_requested = request.resume.is_some();
        coordinator.state.model = request.model;
        coordinator.request_mcp_status();
        thread::Builder::new()
            .name("claude-coordinator".to_string())
            .spawn(move || coordinator.run(rx))
            .map_err(|e| {
                DriverError::Unavailable(format!("Cannot spawn Claude coordinator thread: {e}"))
            })?;

        Ok(DriverSession::new(events_rx, commands_tx))
    }
}

fn control_error(response: &Value) -> Option<String> {
    let subtype = response["subtype"].as_str().unwrap_or("");
    if response["error"].is_null() && subtype != "error" && subtype != "failed" {
        return None;
    }
    let reason = response["error"]
        .as_str()
        .or_else(|| response["message"].as_str())
        .unwrap_or("unknown reason");
    Some(reason.to_owned())
}

fn mcp_server_info(entry: &Value) -> Option<McpServerInfo> {
    let text = |key: &str| entry[key].as_str().filter(|value| !value.is_empty()).map(str::to_owned);
    Some(McpServerInfo {
        name: text("name")?,
        status: text("status").unwrap_or_else(|| "pending".to_owned()),
        scope: text("scope"),
        error: text("error"),
        tools: entry["tools"]
            .as_array()
            .map(|tools| tools.iter().filter_map(|tool| tool["name"].as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
    })
}

enum QueuedSend {
    Turn(chat_session::UserInput),
    Compact,
}

enum PendingControlKind {
    Model(Option<String>),
    Permission(PermissionMode),
}

struct PendingControl {
    request_id: String,
    kind: PendingControlKind,
    input: Option<chat_session::UserInput>,
    started_at: std::time::Instant,
}

const REATTACH_REQUEST_GAP: u64 = 1000;
const REMOTE_CONTROL_REQUEST_ID: &str = "remote_control";

// What a new process needs to continue a running conversation from the relay's cursor.
#[derive(Serialize, Deserialize)]
#[serde(crate = "chat_session::serde", default)]
struct DriverState {
    translator: Translator,
    model: Option<String>,
    permissions: HashMap<String, Value>,
    questions: HashMap<String, Value>,
    permission_mode: PermissionMode,
    busy: bool,
    request_number: u64,
    interrupt_request_id: Option<String>,
    title_request_id: Option<String>,
    title_prompt: Option<String>,
    title_requested: bool,
    compact_window: Option<u64>,
    last_context_tokens: Option<u64>,
    compacted_since_usage: bool,
    interrupted_turn: bool,
    sent_messages: HashSet<String>,
    // tool_use_id -> request_id of permissions answered on another device
    answered_elsewhere: HashMap<String, String>,
}

impl Default for DriverState {
    fn default() -> Self {
        Self {
            translator: Translator::default(),
            model: None,
            permissions: HashMap::new(),
            questions: HashMap::new(),
            permission_mode: PermissionMode::Ask,
            busy: false,
            request_number: 0,
            interrupt_request_id: None,
            title_request_id: None,
            title_prompt: None,
            title_requested: false,
            compact_window: None,
            last_context_tokens: None,
            compacted_since_usage: false,
            interrupted_turn: false,
            sent_messages: HashSet::new(),
            answered_elsewhere: HashMap::new(),
        }
    }
}

struct ClaudeCoordinator<W: Write> {
    child: ChildProcess,
    stdin: Option<W>,
    stderr_handle: Option<JoinHandle<VecDeque<String>>>,
    events: mpsc::Sender<SessionEvent>,
    state: DriverState,
    cursor: CursorTracker,
    queue: VecDeque<QueuedSend>,
    pending_control: Option<PendingControl>,
    context_request_id: Option<String>,
    mcp_status_request_id: Option<String>,
    mcp_requests: HashMap<String, McpAction>,
    mcp_servers: Option<Vec<McpServerInfo>>,
    stdout_closed: bool,
    shutting_down: bool,
}

impl<W: Write> ClaudeCoordinator<W> {
    fn new(
        child: ChildProcess,
        stdin: W,
        stderr_handle: Option<JoinHandle<VecDeque<String>>>,
        events: mpsc::Sender<SessionEvent>,
    ) -> Self {
        Self {
            child,
            stdin: Some(stdin),
            stderr_handle,
            events,
            state: DriverState::default(),
            cursor: CursorTracker::default(),
            queue: VecDeque::new(),
            pending_control: None,
            context_request_id: None,
            mcp_status_request_id: None,
            mcp_requests: HashMap::new(),
            mcp_servers: None,
            stdout_closed: false,
            shutting_down: false,
        }
    }

    fn run(mut self, rx: mpsc::Receiver<Message>) {
        let mut exited_status = None;
        loop {
            if !self.maybe_send_next_turn() {
                break;
            }
            self.emit_cursor();
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Message::Command(command)) => {
                    if !self.handle_command(command) {
                        break;
                    }
                }
                Ok(Message::Line(line)) => {
                    if !self.handle_line(&line) {
                        break;
                    }
                }
                Ok(Message::RelayLine(seq, line)) => {
                    if !self.handle_relay_line(seq, &line) {
                        break;
                    }
                }
                Ok(Message::ReadError(error)) => {
                    self.emit_error(format!("Cannot read Claude output: {error}"));
                    break;
                }
                Ok(Message::StdoutClosed) => {
                    self.stdout_closed = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.drain_buffered(&rx);
                    exited_status = Some(status);
                    break;
                }
                Ok(None) => {}
                Err(error) => {
                    self.emit_error(format!("Cannot check Claude process: {error}"));
                    break;
                }
            }
        }
        self.finish(exited_status);
    }

    fn drain_buffered(&mut self, rx: &mpsc::Receiver<Message>) {
        while let Ok(message) = rx.try_recv() {
            match message {
                Message::Line(line) => {
                    if !self.handle_line(&line) {
                        break;
                    }
                }
                Message::RelayLine(seq, line) => {
                    if !self.handle_relay_line(seq, &line) {
                        break;
                    }
                }
                Message::StdoutClosed => {
                    self.stdout_closed = true;
                    break;
                }
                Message::ReadError(error) => {
                    self.emit_error(format!("Cannot read Claude output: {error}"));
                    break;
                }
                Message::Command(DriverCommand::Shutdown) => {
                    self.shutting_down = true;
                    break;
                }
                Message::Command(_) => {}
            }
        }
    }

    fn handle_relay_line(&mut self, seq: u64, line: &str) -> bool {
        self.cursor.received(seq);
        if !line.starts_with(r#"{"type":"stream_event""#) {
            self.cursor.mark();
        }
        self.handle_line(line)
    }

    fn emit_cursor(&mut self) {
        if let Some(cursor) = self.cursor.take(&self.state) {
            let _ = self.events.send(cursor);
        }
    }

    fn emit(&mut self, event: SessionEvent) -> bool {
        self.cursor.mark_for(&event);
        if self.events.send(event).is_err() {
            self.shutting_down = true;
            return false;
        }
        true
    }

    fn emit_error(&mut self, message: String) {
        if self
            .events
            .send(SessionEvent::Error {
                message,
                class: None,
                resets_at: None,
            })
            .is_err()
        {
            self.shutting_down = true;
        }
    }

    fn write_stdin(&mut self, value: &Value) -> std::io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "Claude stdin closed",
            ));
        };
        self.cursor.mark();
        write_json(stdin, value)
    }

    fn write_user_message(&mut self, mut value: Value) -> std::io::Result<()> {
        let id = chat_session::SessionId::new().to_string();
        value["uuid"] = json!(id);
        self.state.sent_messages.insert(id);
        self.write_stdin(&value)
    }

    fn keep_title_prompt(&mut self, text: &str) {
        if self.state.title_requested || self.state.title_prompt.is_some() {
            return;
        }
        let prompt = chat_session::strip_image_markers(text);
        if !prompt.trim().is_empty() {
            self.state.title_prompt = Some(prompt);
        }
    }

    fn apply_remote_message(&mut self, text: String) -> bool {
        self.keep_title_prompt(&text);
        if !self.emit(SessionEvent::UserMessage { text, images: Vec::new() }) {
            return false;
        }
        if self.state.busy {
            return true;
        }
        self.state.busy = true;
        self.state.interrupted_turn = false;
        self.state.interrupt_request_id = None;
        self.emit(SessionEvent::TurnStarted)
    }

    // The cancellation does not say how the request was answered; a denial only shows up in the turn's result.
    fn apply_cancelled_request(&mut self, request_id: &str) -> bool {
        let request_id = request_id.to_owned();
        if self.state.questions.remove(&request_id).is_some() {
            return self.emit(SessionEvent::QuestionResolved { request_id });
        }
        let Some(request) = self.state.permissions.remove(&request_id) else {
            return true;
        };
        if let Some(call_id) = request["tool_use_id"].as_str() {
            self.state.answered_elsewhere.insert(call_id.to_owned(), request_id.clone());
        }
        self.emit(SessionEvent::PermissionResolved { request_id, decision: PermissionDecision::Allow })
    }

    fn settle_denied_elsewhere(&mut self, result: &Value) -> bool {
        let mut answered = std::mem::take(&mut self.state.answered_elsewhere);
        let denials = result["permission_denials"].as_array().map(Vec::as_slice).unwrap_or_default();
        for denial in denials {
            let Some(request_id) = denial["tool_use_id"].as_str().and_then(|id| answered.remove(id)) else {
                continue;
            };
            if !self.emit(SessionEvent::PermissionResolved { request_id, decision: PermissionDecision::Deny }) {
                return false;
            }
        }
        true
    }

    // Lets the next turn from the tile put its own mode back. Plan is left alone: the agent enters and leaves it by itself.
    fn track_permission_mode(&mut self, name: &str) {
        let Some(mode) = permission_mode_from(name) else {
            return;
        };
        if mode != PermissionMode::Plan && self.state.permission_mode != PermissionMode::Plan {
            self.state.permission_mode = mode;
        }
    }

    fn maybe_send_next_turn(&mut self) -> bool {
        if self.state.busy {
            return true;
        }
        if let Some(ref pending) = self.pending_control {
            if pending.started_at.elapsed() > Duration::from_secs(10) {
                let pending = self.pending_control.take().unwrap();
                let desc = match &pending.kind {
                    PendingControlKind::Model(m) => {
                        format!("model {}", m.as_deref().unwrap_or("default"))
                    }
                    PendingControlKind::Permission(_) => "permission mode".to_string(),
                };
                return self.emit(SessionEvent::Error {
                    message: format!(
                        "Claude did not acknowledge the {desc} change within 10 seconds. Pick another setting and resend."
                    ),
                    class: None,
                    resets_at: None,
                });
            }
            return true;
        }
        let Some(next) = self.queue.pop_front() else {
            return true;
        };
        match next {
            QueuedSend::Compact => self.send_compact(),
            QueuedSend::Turn(input) => self.send_turn(input),
        }
    }

    fn send_compact(&mut self) -> bool {
        let value =
            json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":"/compact"}]}});
        if let Err(error) = self.write_user_message(value) {
            self.emit_error(format!("Cannot send compaction to Claude: {error}"));
            return false;
        }
        self.state.busy = true;
        self.state.interrupted_turn = false;
        self.state.interrupt_request_id = None;
        if !self.emit(SessionEvent::TurnStarted) { return false; }
        self.emit(SessionEvent::CompactionStarted { trigger: CompactionTrigger::Manual })
    }

    fn send_turn(&mut self, input: chat_session::UserInput) -> bool {
        if input.selection.model != self.state.model {
            self.state.request_number += 1;
            let req_id = format!("req_{}", self.state.request_number);
            let new_model = input.selection.model.clone();
            let request = json!({"type":"control_request","request_id":req_id,"request":{"subtype":"set_model","model":new_model}});
            if let Err(error) = self.write_stdin(&request) {
                self.emit_error(format!("Cannot change Claude model: {error}"));
                return false;
            }
            self.pending_control = Some(PendingControl {
                request_id: req_id,
                kind: PendingControlKind::Model(input.selection.model.clone()),
                input: Some(input),
                started_at: std::time::Instant::now(),
            });
            return true;
        }
        if input.selection.permission_mode != self.state.permission_mode {
            self.state.request_number += 1;
            let req_id = format!("req_{}", self.state.request_number);
            let new_mode = input.selection.permission_mode;
            let request = json!({"type":"control_request","request_id":req_id,"request":{"subtype":"set_permission_mode","mode":permission_mode_name(new_mode)}});
            if let Err(error) = self.write_stdin(&request) {
                self.emit_error(format!("Cannot change Claude permission mode: {error}"));
                return false;
            }
            self.pending_control = Some(PendingControl {
                request_id: req_id,
                kind: PendingControlKind::Permission(new_mode),
                input: Some(input),
                started_at: std::time::Instant::now(),
            });
            return true;
        }
        let value = match self.user_message_value(&input) {
            Ok(value) => value,
            Err(message) => {
                return self.emit(SessionEvent::Error {
                    message,
                    class: None,
                    resets_at: None,
                });
            }
        };
        if let Err(error) = self.write_user_message(value) {
            self.emit_error(format!("Cannot send to Claude: {error}"));
            return false;
        }
        self.state.busy = true;
        self.state.interrupted_turn = false;
        self.state.interrupt_request_id = None;
        self.keep_title_prompt(&input.text);
        let images = input
            .images
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        self.emit(SessionEvent::UserMessage {
            text: input.text,
            images,
        }) && self.emit(SessionEvent::TurnStarted)
    }

    fn user_message_value(&self, input: &chat_session::UserInput) -> Result<Value, String> {
        let mut content = Vec::new();
        if !input.text.is_empty() {
            content.push(json!({"type":"text", "text":input.text}));
        }
        for path in &input.images {
            let Some(mime) = chat_session::image_mime_type(path) else {
                return Err(format!("Unsupported image format: {}", path.display()));
            };
            let bytes = std::fs::read(path)
                .map_err(|error| format!("Cannot read image {}: {error}", path.display()))?;
            content.push(json!({"type":"image", "source":{"type":"base64", "media_type":mime, "data":base64::engine::general_purpose::STANDARD.encode(bytes)}}));
        }
        Ok(json!({"type":"user","message":{"role":"user","content":content}}))
    }

    // Only get_context_usage knows the resolved compaction window and the size left by a /compact, whose result reports zero usage.
    fn request_context_usage(&mut self) {
        if self.context_request_id.is_some() {
            return;
        }
        self.state.request_number += 1;
        let request_id = format!("req_{}", self.state.request_number);
        let request = json!({"type":"control_request","request_id":request_id,"request":{"subtype":"get_context_usage","detail":"summary"}});
        if self.write_stdin(&request).is_ok() {
            self.context_request_id = Some(request_id);
        }
    }

    fn request_session_title(&mut self) {
        if self.state.title_requested {
            return;
        }
        let Some(prompt) = self.state.title_prompt.take() else {
            return;
        };
        self.state.title_requested = true;
        self.state.request_number += 1;
        let request_id = format!("req_{}", self.state.request_number);
        let description: String = prompt.chars().take(TITLE_PROMPT_MAX_CHARS).collect();
        let request = json!({"type":"control_request","request_id":request_id,"request":{"subtype":"generate_session_title","description":description,"persist":true}});
        if self.write_stdin(&request).is_ok() {
            self.state.title_request_id = Some(request_id);
        }
    }

    fn next_request_id(&mut self) -> String {
        self.state.request_number += 1;
        format!("req_{}", self.state.request_number)
    }

    fn request_mcp_status(&mut self) {
        if self.mcp_status_request_id.is_some() {
            return;
        }
        let request_id = self.next_request_id();
        let request = json!({"type":"control_request","request_id":request_id,"request":{"subtype":"mcp_status"}});
        if self.write_stdin(&request).is_ok() {
            self.mcp_status_request_id = Some(request_id);
        }
    }

    fn request_mcp_action(&mut self, action: McpAction) {
        let (subtype, server) = match &action {
            McpAction::Refresh => return self.request_mcp_status(),
            McpAction::Reconnect { server } => ("mcp_reconnect", server.clone()),
            McpAction::Authenticate { server } => ("mcp_authenticate", server.clone()),
        };
        let request_id = self.next_request_id();
        let request = json!({"type":"control_request","request_id":request_id,"request":{"subtype":subtype,"serverName":server}});
        match self.write_stdin(&request) {
            Ok(()) => {
                self.mcp_requests.insert(request_id, action);
            }
            Err(error) => self.emit_error(format!("Cannot reach Claude for MCP server {server}: {error}")),
        }
    }

    // The status reply also carries each server's config, headers and tokens included: only the fields below leave the driver.
    fn apply_mcp_status(&mut self, response: &Value) -> bool {
        let Some(entries) = response["response"]["mcpServers"].as_array() else {
            return true;
        };
        let servers: Vec<McpServerInfo> = entries.iter().filter_map(mcp_server_info).collect();
        if self.mcp_servers.as_ref() == Some(&servers) {
            return true;
        }
        self.mcp_servers = Some(servers.clone());
        self.emit(SessionEvent::McpServersChanged { servers })
    }

    fn apply_mcp_action(&mut self, action: McpAction, response: &Value) -> bool {
        let server = match &action {
            McpAction::Refresh => return true,
            McpAction::Reconnect { server } | McpAction::Authenticate { server } => server.clone(),
        };
        let delivered = match control_error(response) {
            Some(reason) => self.emit(SessionEvent::Error {
                message: format!("MCP server {server}: {reason}"),
                class: None,
                resets_at: None,
            }),
            None => match response["response"]["authUrl"].as_str() {
                Some(url) if matches!(action, McpAction::Authenticate { .. }) => {
                    self.emit(SessionEvent::McpAuthRequired { server, url: url.to_owned() })
                }
                _ => true,
            },
        };
        self.mcp_servers = None;
        self.request_mcp_status();
        delivered
    }

    fn apply_session_title(&mut self, response: &Value) -> bool {
        let Some(title) = response["response"]["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) else {
            return true;
        };
        self.emit(SessionEvent::TitleGenerated { title: title.to_owned() })
    }

    fn apply_context_usage(&mut self, response: &Value) -> bool {
        let usage = &response["response"];
        let auto_compact_off = usage["isAutoCompactEnabled"].as_bool() == Some(false);
        let raw_window = usage["rawMaxTokens"].as_u64();
        let mut changed = false;
        if raw_window.is_some() || auto_compact_off {
            let window = raw_window.filter(|w| *w > 0 && !auto_compact_off);
            changed = window.is_some() && window != self.state.compact_window;
            self.state.compact_window = window;
        }
        if self.state.compacted_since_usage
            && let Some(total) = usage["totalTokens"].as_u64().filter(|t| *t > 0)
        {
            self.state.compacted_since_usage = false;
            self.state.last_context_tokens = Some(total);
            changed = true;
        }
        let Some(used_tokens) = self.state.last_context_tokens.filter(|_| changed) else {
            return true;
        };
        self.emit(SessionEvent::ContextUsage {
            used_tokens,
            window_tokens: self.state.compact_window.or(raw_window),
        })
    }

    fn handle_control_ack(&mut self, value: &Value) -> bool {
        let Some(pending) = self.pending_control.take() else {
            return true;
        };
        let subtype = value["response"]["subtype"].as_str().unwrap_or("");
        let has_error =
            !value["response"]["error"].is_null() || subtype == "error" || subtype == "failed";
        if has_error {
            let reason = value["response"]["error"]
                .as_str()
                .or_else(|| value["response"]["message"].as_str())
                .unwrap_or("unknown reason");
            return self.emit(SessionEvent::Error {
                message: format!(
                    "Claude rejected the control change: {reason}. Pick another setting and resend."
                ),
                class: None,
                resets_at: None,
            });
        }
        match pending.kind {
            PendingControlKind::Model(new_model) => {
                self.state.model = new_model;
            }
            PendingControlKind::Permission(new_mode) => {
                self.state.permission_mode = new_mode;
            }
        }
        if let Some(input) = pending.input {
            self.queue.push_front(QueuedSend::Turn(input));
        }
        true
    }

    fn handle_command(&mut self, command: DriverCommand) -> bool {
        match command {
            DriverCommand::Send(input) => {
                self.queue.push_back(QueuedSend::Turn(input));
                true
            }
            DriverCommand::Compact => {
                self.queue.push_back(QueuedSend::Compact);
                true
            }
            DriverCommand::Mcp(action) => {
                self.request_mcp_action(action);
                true
            }
            DriverCommand::RemoteControl(enabled) => {
                if let Err(error) = self.write_stdin(&remote_control_request(enabled)) {
                    self.emit_error(format!("Cannot change Claude remote control: {error}"));
                    return false;
                }
                true
            }
            DriverCommand::Steer(input) => {
                if !self.state.busy {
                    self.queue.push_back(QueuedSend::Turn(input));
                    return true;
                }
                let value = match self.user_message_value(&input) {
                    Ok(value) => value,
                    Err(message) => {
                        return self.emit(SessionEvent::Error {
                            message,
                            class: None,
                            resets_at: None,
                        });
                    }
                };
                if let Err(error) = self.write_user_message(value) {
                    self.emit_error(format!("Cannot steer Claude: {error}"));
                    return false;
                }
                let images = input
                    .images
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                self.emit(SessionEvent::UserMessage {
                    text: input.text,
                    images,
                })
            }
            DriverCommand::Interrupt => {
                self.queue.clear();
                self.state.permissions.clear();
                if !self.cancel_pending_questions() {
                    return false;
                }
                if !self.state.busy {
                    return true;
                }
                self.state.request_number += 1;
                let request_id = format!("req_{}", self.state.request_number);
                if let Err(error) = self.write_stdin(
                    &json!({"type":"control_request","request_id":request_id,"request":{"subtype":"interrupt"}}),
                ) {
                    self.emit_error(format!("Cannot interrupt Claude: {error}"));
                    return false;
                }
                self.state.interrupt_request_id = Some(request_id);
                true
            }
            DriverCommand::ResolvePermission {
                request_id,
                decision,
                mode,
                message,
            } => {
                let Some(request) = self.state.permissions.get(&request_id) else {
                    return self.emit(SessionEvent::Error {
                        message: format!("Unknown permission request: {request_id}"),
                        class: None,
                        resets_at: None,
                    });
                };
                let response = match decision {
                    PermissionDecision::AllowForSession
                        if request["permission_suggestions"]
                            .as_array()
                            .is_some_and(|suggestions| !suggestions.is_empty()) =>
                    {
                        json!({"behavior":"allow","updatedInput":request["input"],"updatedPermissions":request["permission_suggestions"]})
                    }
                    PermissionDecision::Allow | PermissionDecision::AllowForSession => {
                        json!({"behavior":"allow","updatedInput":request["input"]})
                    }
                    PermissionDecision::Deny => {
                        json!({"behavior":"deny","message":message.unwrap_or_else(|| "Denied by user".to_string())})
                    }
                };
                if let Err(error) = self.write_stdin(
                    &json!({"type":"control_response","response":{"subtype":"success","request_id":request_id,"response":response}}),
                ) {
                    self.emit_error(format!(
                        "Cannot respond to Claude permission request: {error}"
                    ));
                    self.emit(SessionEvent::PermissionResolved {
                        request_id,
                        decision: PermissionDecision::Deny,
                    });
                    return false;
                }
                self.state.permissions.remove(&request_id);
                if matches!(decision, PermissionDecision::Allow | PermissionDecision::AllowForSession)
                    && let Some(new_mode) = mode
                    && new_mode != self.state.permission_mode
                {
                    self.state.request_number += 1;
                    let mode_request_id = format!("req_{}", self.state.request_number);
                    let request = json!({"type":"control_request","request_id":mode_request_id,"request":{"subtype":"set_permission_mode","mode":permission_mode_name(new_mode)}});
                    if let Err(error) = self.write_stdin(&request) {
                        self.emit_error(format!("Cannot change Claude permission mode: {error}"));
                        return false;
                    }
                    self.pending_control = Some(PendingControl {
                        request_id: mode_request_id,
                        kind: PendingControlKind::Permission(new_mode),
                        input: None,
                        started_at: std::time::Instant::now(),
                    });
                }
                self.emit(SessionEvent::PermissionResolved {
                    request_id,
                    decision,
                })
            }
            DriverCommand::AnswerQuestion { request_id, answers } => {
                let Some(request) = self.state.questions.get(&request_id) else {
                    return self.emit(SessionEvent::Error {
                        message: format!("Unknown question request: {request_id}"),
                        class: None,
                        resets_at: None,
                    });
                };
                let mut updated_input = request["input"].clone();
                let mut answer_map = serde_json::Map::new();
                for (question, labels) in &answers {
                    answer_map.insert(question.clone(), Value::String(labels.join(", ")));
                }
                updated_input["answers"] = Value::Object(answer_map);
                if let Err(error) = self.write_stdin(
                    &json!({"type":"control_response","response":{"subtype":"success","request_id":request_id,"response":{"behavior":"allow","updatedInput":updated_input}}}),
                ) {
                    self.emit_error(format!(
                        "Cannot answer Claude question request: {error}"
                    ));
                    return false;
                }
                self.state.questions.remove(&request_id);
                self.emit(SessionEvent::QuestionResolved { request_id })
            }
            DriverCommand::Shutdown => {
                self.shutting_down = true;
                false
            }
            DriverCommand::RollbackConversation { .. } => {
                self.emit_error(
                    "The Claude driver cannot roll back a conversation natively; use a fresh seeded thread instead."
                        .to_string(),
                );
                true
            }
        }
    }

    fn cancel_pending_questions(&mut self) -> bool {
        let request_ids: Vec<String> = self
            .state
            .questions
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

    fn handle_line(&mut self, line: &str) -> bool {
        if line.trim().is_empty() {
            return true;
        }
        let value = match serde_json::from_str::<Value>(line) {
            Ok(value) => value,
            Err(error) => {
                return self.emit(SessionEvent::Error {
                    message: format!("Invalid Claude output: {error}"),
                    class: None,
                    resets_at: None,
                });
            }
        };
        if value["type"] == "user" && value["isReplay"] == true {
            let sent_here = value["uuid"].as_str().is_some_and(|id| self.state.sent_messages.remove(id));
            if !sent_here && let Some(text) = replayed_text(&value) {
                return self.apply_remote_message(text);
            }
        }
        if value["type"] == "control_cancel_request"
            && let Some(request_id) = value["request_id"].as_str()
        {
            return self.apply_cancelled_request(request_id);
        }
        if value["type"] == "system"
            && value["subtype"] == "status"
            && let Some(mode) = value["permissionMode"].as_str()
        {
            self.track_permission_mode(mode);
        }
        if value["type"] == "result" && !self.settle_denied_elsewhere(&value) {
            return false;
        }
        if value["type"] == "control_request"
            && value["request"]["subtype"] == "can_use_tool"
            && let Some(id) = value["request_id"].as_str()
        {
            if value["request"]["tool_name"].as_str() == Some("AskUserQuestion") {
                self.state.questions.insert(id.to_owned(), value["request"].clone());
            } else {
                self.state.permissions.insert(id.to_owned(), value["request"].clone());
            }
        }
        if value["type"] == "control_response"
            && let Some(resp_id) = value["response"]["request_id"].as_str()
        {
            if resp_id == REMOTE_CONTROL_REQUEST_ID {
                if let Some(reason) = control_error(&value["response"]) {
                    log::warn!("Claude remote control unavailable: {reason}");
                }
                return true;
            }
            if self.context_request_id.as_deref() == Some(resp_id) {
                self.context_request_id = None;
                return self.apply_context_usage(&value["response"]);
            }
            if self.state.title_request_id.as_deref() == Some(resp_id) {
                self.state.title_request_id = None;
                return self.apply_session_title(&value["response"]);
            }
            if self.mcp_status_request_id.as_deref() == Some(resp_id) {
                self.mcp_status_request_id = None;
                return self.apply_mcp_status(&value["response"]);
            }
            if let Some(action) = self.mcp_requests.remove(resp_id) {
                return self.apply_mcp_action(action, &value["response"]);
            }
            if self.state.interrupt_request_id.as_deref() == Some(resp_id) {
                self.state.interrupt_request_id = None;
                if self.state.busy {
                    self.state.busy = false;
                    self.state.interrupted_turn = true;
                    self.state.permissions.clear();
                    if !self.emit(SessionEvent::TurnInterrupted) {
                        return false;
                    }
                }
            } else if self
                .pending_control
                .as_ref()
                .is_some_and(|p| p.request_id == resp_id)
            {
                return self.handle_control_ack(&value);
            }
        }
        if !self.state.busy
            && !self.state.interrupted_turn
            && value["type"] == "stream_event"
            && value["parent_tool_use_id"].is_null()
            && value["event"]["type"] == "message_start"
        {
            self.state.busy = true;
            if !self.emit(SessionEvent::TurnStarted) {
                return false;
            }
        }
        for event in self.state.translator.translate_value(&value) {
            match event {
                SessionEvent::TurnInterrupted => {
                    self.state.busy = false;
                    self.state.permissions.clear();
                    self.state.interrupt_request_id = None;
                    if self.state.interrupted_turn {
                        continue;
                    }
                    self.state.interrupted_turn = true;
                    if !self.emit(SessionEvent::TurnInterrupted) {
                        return false;
                    }
                    if !self.cancel_pending_questions() {
                        return false;
                    }
                }
                SessionEvent::TurnCompleted { .. } => {
                    self.state.busy = false;
                    self.state.permissions.clear();
                    self.state.interrupt_request_id = None;
                    if self.state.interrupted_turn {
                        self.state.interrupted_turn = false;
                        continue;
                    }
                    if !self.emit(event) {
                        return false;
                    }
                    if !self.cancel_pending_questions() {
                        return false;
                    }
                    self.request_context_usage();
                    self.request_session_title();
                    self.request_mcp_status();
                }
                SessionEvent::ContextUsage { used_tokens, window_tokens } => {
                    self.state.last_context_tokens = Some(used_tokens);
                    let window_tokens = self.state.compact_window.or(window_tokens);
                    if !self.emit(SessionEvent::ContextUsage { used_tokens, window_tokens }) {
                        return false;
                    }
                    if self.state.compact_window.is_none() {
                        self.request_context_usage();
                    }
                }
                SessionEvent::PromptSuggestion { .. } if self.state.busy => {}
                other => {
                    if matches!(other, SessionEvent::Compacted { .. }) {
                        self.state.compacted_since_usage = true;
                    }
                    if self.state.interrupted_turn && matches!(other, SessionEvent::Error { .. }) {
                        continue;
                    }
                    if !self.emit(other) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn finish(mut self, exited_status: Option<ExitResult>) {
        self.stdin.take();
        if self.shutting_down {
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(handle) = self.stderr_handle.take() {
                let _ = handle.join();
            }
            return;
        }

        let status = match exited_status {
            Some(status) => Ok(status),
            None if self.stdout_closed => self.child.wait(),
            None => match self.child.try_wait() {
                Ok(Some(status)) => Ok(status),
                Ok(None) => {
                    let _ = self.child.kill();
                    self.child.wait()
                }
                Err(error) => {
                    let _ = self.child.kill();
                    Err(error)
                }
            },
        };

        let stderr = self
            .stderr_handle
            .take()
            .and_then(|handle| handle.join().ok())
            .map(|lines| lines.into_iter().collect::<Vec<_>>().join("\n"))
            .or_else(|| self.child.relayed_stderr())
            .unwrap_or_default();

        match status {
            Ok(exit) => {
                if !exit.success {
                    let message = if stderr.is_empty() {
                        format!("Claude exited with {}", exit.description)
                    } else {
                        format!("Claude exited with {}: {stderr}", exit.description)
                    };
                    let _ = self.events.send(SessionEvent::Error {
                        message,
                        class: None,
                        resets_at: None,
                    });
                }
                let _ = self.events.send(SessionEvent::Exited { code: exit.code });
            }
            Err(error) => {
                let message = if stderr.is_empty() {
                    format!("Cannot wait for Claude process: {error}")
                } else {
                    format!("Cannot wait for Claude process: {error}: {stderr}")
                };
                let _ = self.events.send(SessionEvent::Error {
                    message,
                    class: None,
                    resets_at: None,
                });
                let _ = self.events.send(SessionEvent::Exited { code: None });
            }
        }
        self.child.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chat_session::UserInput;
    use std::io::Cursor;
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
            self.all_lines()
                .into_iter()
                .filter(|line| {
                    let subtype = &line["request"]["subtype"];
                    subtype != "get_context_usage"
                        && subtype != "generate_session_title"
                        && subtype != "mcp_status"
                })
                .collect()
        }

        fn all_lines(&self) -> Vec<Value> {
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

    fn run_coordinator(
        exit_code: i32,
        stderr_lines: Vec<&str>,
        messages: Vec<Message>,
    ) -> (Vec<SessionEvent>, Vec<Value>) {
        let writer = SharedWriter::default();
        let (events_tx, events_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for message in messages {
            tx.send(message).unwrap();
        }
        drop(tx);
        let owned_stderr: VecDeque<String> = stderr_lines.into_iter().map(str::to_owned).collect();
        let stderr_handle = thread::spawn(move || owned_stderr);
        let coordinator = ClaudeCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(exit_code)),
            writer.clone(),
            Some(stderr_handle),
            events_tx,
        );
        coordinator.run(rx);
        let events = events_rx.into_iter().collect();
        (events, writer.lines())
    }

    struct FailingWriter;

    fn run_relayed_lines(state: DriverState, first_seq: u64, lines: &[&str]) -> Vec<SessionEvent> {
        let (events_tx, events_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for (seq, line) in (first_seq..).zip(lines) {
            tx.send(Message::RelayLine(seq, line.to_string())).unwrap();
        }
        drop(tx);
        let process = ChildProcess::Fake(FakeProcess::new(0));
        let mut coordinator = ClaudeCoordinator::new(process, SharedWriter::default(), None, events_tx);
        coordinator.state = state;
        coordinator.cursor = CursorTracker::enabled();
        coordinator.run(rx);
        events_rx.into_iter().collect()
    }

    #[test]
    fn a_turn_continues_from_the_state_of_the_last_cursor() {
        let tool_use = r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}]}}"#;
        let ask = r#"{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"sleep"}}}"#;
        let delta = r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"par"}}}"#;
        let busy = DriverState { busy: true, ..DriverState::default() };
        let events = run_relayed_lines(busy, 1, &[tool_use, ask, delta]);
        let (seq, state) = events
            .iter()
            .rev()
            .find_map(|event| match event {
                SessionEvent::RelayCursor { seq, state } => Some((*seq, state.clone())),
                _ => None,
            })
            .expect("a cursor");
        assert_eq!(seq, 2, "streamed text must stay replayable");

        let restored: DriverState = serde_json::from_value(state).unwrap();
        assert!(restored.busy);
        assert!(restored.permissions.contains_key("p1"));

        let result = r#"{"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#;
        let done = r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":1,"output_tokens":1}}"#;
        let rest = run_relayed_lines(restored, 3, &[delta, result, done]);
        assert!(!rest.contains(&SessionEvent::TurnStarted), "the turn is the same one");
        assert!(rest.iter().any(|e| matches!(e, SessionEvent::ToolResult { is_error: false, .. })));
        assert!(rest.iter().any(|e| matches!(e, SessionEvent::TurnCompleted { .. })));
    }

    #[test]
    fn mcp_status_reply_reaches_the_session_without_server_config() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Mcp(McpAction::Refresh)),
                Message::Line(r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"mcpServers":[{"name":"tracker","status":"connected","scope":"user","config":{"type":"http","headers":{"Authorization":"Bearer secret"}},"tools":[{"name":"list"},{"name":"create"}]},{"name":"notes","status":"failed","error":"ECONNREFUSED","config":{"type":"http"}}]}}}"#.into()),
            ],
        );
        let servers = events
            .iter()
            .find_map(|event| match event {
                SessionEvent::McpServersChanged { servers } => Some(servers.clone()),
                _ => None,
            })
            .expect("servers event");
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].tools, vec!["list", "create"]);
        assert_eq!(servers[1].error.as_deref(), Some("ECONNREFUSED"));
        assert!(!serde_json::to_string(&events).unwrap().contains("secret"));
    }

    #[test]
    fn mcp_authenticate_surfaces_the_sign_in_url() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Mcp(McpAction::Authenticate { server: "tracker".into() })),
                Message::Line(r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"authUrl":"https://example.test/authorize","requiresUserAction":true}}}"#.into()),
            ],
        );
        assert_eq!(written[0]["request"]["subtype"], "mcp_authenticate");
        assert_eq!(written[0]["request"]["serverName"], "tracker");
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::McpAuthRequired { server, url } if server == "tracker" && url == "https://example.test/authorize"
        )));
    }

    #[test]
    fn mcp_reconnect_failure_becomes_a_session_error() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Mcp(McpAction::Reconnect { server: "notes".into() })),
                Message::Line(r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_1","error":"ECONNREFUSED"}}"#.into()),
            ],
        );
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::Error { message, .. } if message == "MCP server notes: ECONNREFUSED"
        )));
    }

    #[test]
    fn mcp_action_reemits_an_unchanged_server_list() {
        let status = |id: &str| {
            Message::Line(format!(
                r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{id}","response":{{"mcpServers":[{{"name":"notes","status":"failed","error":"ECONNREFUSED"}}]}}}}}}"#
            ))
        };
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Mcp(McpAction::Refresh)),
                status("req_1"),
                Message::Command(DriverCommand::Mcp(McpAction::Reconnect { server: "notes".into() })),
                Message::Line(r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_2","error":"ECONNREFUSED"}}"#.into()),
                status("req_3"),
            ],
        );
        let lists = events.iter().filter(|event| matches!(event, SessionEvent::McpServersChanged { .. })).count();
        assert_eq!(lists, 2, "the list after a reconnect must reach the chip even when nothing changed");
    }

    fn replay(uuid: &str, content: &str) -> String {
        json!({"type":"user","uuid":uuid,"isReplay":true,"parent_tool_use_id":null,"message":{"role":"user","content":content}}).to_string()
    }

    #[test]
    fn a_message_typed_on_another_device_opens_a_turn() {
        let events = run_relayed_lines(DriverState::default(), 1, &[
            &replay("remote-1", "from the phone"),
            r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m1"}}}"#,
        ]);
        let shown: Vec<_> = events
            .iter()
            .filter(|event| matches!(event, SessionEvent::UserMessage { .. } | SessionEvent::TurnStarted))
            .collect();
        assert!(matches!(shown[..], [SessionEvent::UserMessage { text, .. }, SessionEvent::TurnStarted] if text == "from the phone"));
    }

    #[test]
    fn replays_of_own_and_internal_messages_are_not_shown() {
        let state = DriverState { sent_messages: HashSet::from(["mine".to_string()]), ..DriverState::default() };
        let synthetic = r#"{"type":"user","uuid":"s","isReplay":true,"isSynthetic":true,"message":{"content":"summary"}}"#;
        let events = run_relayed_lines(state, 1, &[
            &replay("mine", "typed in the tile"),
            &replay("out", "<local-command-stdout>Compacted</local-command-stdout>"),
            synthetic,
        ]);
        assert!(!events.iter().any(|event| matches!(event, SessionEvent::UserMessage { .. } | SessionEvent::TurnStarted)));
    }

    #[test]
    fn sent_messages_carry_the_uuid_their_replay_is_matched_by() {
        let writer = SharedWriter::default();
        let (events_tx, events_rx) = mpsc::channel();
        let process = ChildProcess::Fake(FakeProcess::new(0));
        let mut coordinator = ClaudeCoordinator::new(process, writer.clone(), None, events_tx);
        assert!(coordinator.send_compact());
        let uuid = writer.lines()[0]["uuid"].as_str().expect("uuid").to_owned();
        let command = "<command-name>/compact</command-name><command-args></command-args>";
        assert!(coordinator.handle_line(&replay(&uuid, command)));
        assert!(!events_rx.try_iter().any(|event| matches!(event, SessionEvent::UserMessage { .. })));
        assert!(coordinator.state.sent_messages.is_empty());
        assert!(coordinator.handle_line(&replay("remote", command)));
        assert!(events_rx.try_iter().any(|event| matches!(event, SessionEvent::UserMessage { text, .. } if text == "/compact")));
    }

    #[test]
    fn a_permission_answered_elsewhere_closes_the_prompt_and_reports_a_denial() {
        let ask = r#"{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{}}}"#;
        let cancel = r#"{"type":"control_cancel_request","request_id":"p1"}"#;
        let decisions = |result: &str| -> Vec<PermissionDecision> {
            run_relayed_lines(DriverState::default(), 1, &[ask, cancel, cancel, result])
                .into_iter()
                .filter_map(|event| match event {
                    SessionEvent::PermissionResolved { decision, .. } => Some(decision),
                    _ => None,
                })
                .collect()
        };
        let allowed = r#"{"type":"result","subtype":"success","permission_denials":[]}"#;
        let denied = r#"{"type":"result","subtype":"success","permission_denials":[{"tool_name":"Bash","tool_use_id":"t1"}]}"#;
        assert_eq!(decisions(allowed), [PermissionDecision::Allow]);
        assert_eq!(decisions(denied), [PermissionDecision::Allow, PermissionDecision::Deny]);
    }

    #[test]
    fn a_mode_picked_elsewhere_is_tracked_but_plan_is_not() {
        let (events_tx, _events_rx) = mpsc::channel();
        let process = ChildProcess::Fake(FakeProcess::new(0));
        let mut coordinator = ClaudeCoordinator::new(process, SharedWriter::default(), None, events_tx);
        let status = |mode: &str| json!({"type":"system","subtype":"status","status":null,"permissionMode":mode}).to_string();
        assert!(coordinator.handle_line(&status("bypassPermissions")));
        assert_eq!(coordinator.state.permission_mode, PermissionMode::Bypass);
        assert!(coordinator.handle_line(&status("plan")));
        assert_eq!(coordinator.state.permission_mode, PermissionMode::Bypass);
    }

    #[test]
    fn remote_control_is_switched_on_a_running_session() {
        let (events, written) = run_coordinator(0, Vec::new(), vec![
            Message::Command(DriverCommand::RemoteControl(true)),
            Message::Line(r#"{"type":"control_response","response":{"subtype":"error","request_id":"remote_control","error":"not signed in"}}"#.into()),
            Message::Command(DriverCommand::RemoteControl(false)),
        ]);
        let sent: Vec<_> = written.iter().map(|line| line["request"]["enabled"].clone()).collect();
        assert_eq!(sent, [json!(true), json!(false)]);
        assert!(!events.iter().any(|event| matches!(event, SessionEvent::Error { .. })));
    }

    #[test]
    fn auto_mode_surfaces_permission_requests_instead_of_auto_denying() {
        let writer = SharedWriter::default();
        let (events_tx, events_rx) = mpsc::channel();
        let mut coordinator = ClaudeCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            events_tx,
        );
        coordinator.state.permission_mode = PermissionMode::Auto;
        assert!(coordinator.handle_line(r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{}}}"#));
        assert!(
            writer.lines().is_empty(),
            "auto mode must not answer permission requests on its own"
        );
        assert!(events_rx.try_iter().any(|event| matches!(
            event,
            SessionEvent::PermissionRequested { request_id, .. } if request_id == "perm-1"
        )));
    }

    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn failed_permission_response_resolves_as_denied() {
        let (events_tx, events_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        tx.send(Message::Line(r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"call-1","input":{}}}"#.into())).unwrap();
        tx.send(Message::Command(DriverCommand::ResolvePermission {
            request_id: "perm-1".into(),
            decision: PermissionDecision::Allow,
            mode: None,
            message: None,
        }))
        .unwrap();
        drop(tx);
        let coordinator = ClaudeCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            FailingWriter,
            None,
            events_tx,
        );
        coordinator.run(rx);
        let events: Vec<_> = events_rx.into_iter().collect();
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::PermissionResolved {
                decision: PermissionDecision::Deny,
                ..
            }
        )));
    }

    #[test]
    fn changes_model_only_when_selection_changes() {
        let selection = chat_session::TurnSelection {
            model: Some("model-a".into()),
            effort: None,
            permission_mode: PermissionMode::Ask,
            fast: false,
        };
        let input = |text: &str| UserInput {
            text: text.into(),
            images: Vec::new(),
            selection: selection.clone(),
        };
        let (_, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(input("one"))),
                Message::Command(DriverCommand::Send(input("two"))),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        let requests: Vec<_> = written
            .iter()
            .filter(|entry| entry["request"]["subtype"] == "set_model")
            .collect();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["request"]["model"], "model-a");
    }

    #[test]
    fn queues_input_until_active_turn_completes() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "first".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection {
                        model: None,
                        effort: None,
                        permission_mode: PermissionMode::Ask,
                        fast: false,
                    },
                })),
                Message::Command(DriverCommand::Send(UserInput {
                    text: "second".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection {
                        model: None,
                        effort: None,
                        permission_mode: PermissionMode::Ask,
                        fast: false,
                    },
                })),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );

        assert_eq!(written.len(), 2);
        assert_eq!(written[0]["message"]["content"][0]["text"], "first");
        assert_eq!(written[1]["message"]["content"][0]["text"], "second");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::UserMessage { text: first, .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnCompleted { .. },
                SessionEvent::UserMessage { text: second, .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ] if first == "first" && second == "second"
        ));
    }

    #[test]
    fn interrupt_clears_queue_completes_on_control_response_and_suppresses_trailing_result() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "first".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
                })),
                Message::Command(DriverCommand::Send(UserInput {
                    text: "queued".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
                })),
                Message::Command(DriverCommand::Interrupt),
                Message::Line(
                    r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1"}}"#
                        .into(),
                ),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );

        assert_eq!(written.len(), 2);
        assert_eq!(written[0]["type"], "user");
        assert_eq!(written[1]["type"], "control_request");
        assert_eq!(written[1]["request"]["subtype"], "interrupt");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::UserMessage { text, .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnInterrupted,
                SessionEvent::Exited { code: Some(0) },
            ] if text == "first"
        ));
    }

    #[test]
    fn prompt_suggestion_is_dropped_once_the_next_turn_is_running() {
        let send = |text: &str| {
            Message::Command(DriverCommand::Send(UserInput {
                text: text.into(),
                images: Vec::new(),
                selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
            }))
        };
        let suggest = |text: &str| Message::Line(format!(r#"{{"type":"prompt_suggestion","suggestion":"{text}"}}"#));
        let result = || Message::Line(r#"{"type":"result","subtype":"success"}"#.into());
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![send("first"), result(), suggest("in time"), send("second"), suggest("too late"), result(), Message::StdoutClosed],
        );
        let suggestions: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::PromptSuggestion { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(suggestions, ["in time"]);
    }

    #[test]
    fn first_completed_turn_requests_a_session_title_once() {
        let send = |text: &str| {
            Message::Command(DriverCommand::Send(UserInput {
                text: text.into(),
                images: Vec::new(),
                selection: chat_session::TurnSelection { model: None, effort: None, permission_mode: PermissionMode::Ask, fast: false },
            }))
        };
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                send("refactor the yaml config parser"),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::Line(
                    r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2","response":{"title":"YAML config parser"}}}"#.into(),
                ),
                send("second"),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        let titles: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::TitleGenerated { title } => Some(title.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["YAML config parser"]);
    }

    #[test]
    fn self_started_turn_emits_turn_started_once() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(
                    r#"{"type":"stream_event","parent_tool_use_id":"toolu_sub","event":{"type":"message_start","message":{"id":"m0"}}}"#
                        .into(),
                ),
                Message::Line(
                    r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m1"}}}"#
                        .into(),
                ),
                Message::Line(
                    r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m2"}}}"#
                        .into(),
                ),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        let turn_events: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, SessionEvent::TurnStarted | SessionEvent::TurnCompleted { .. }))
            .collect();
        assert!(matches!(
            turn_events.as_slice(),
            [SessionEvent::TurnStarted, SessionEvent::TurnCompleted { .. }]
        ));
    }

    #[test]
    fn user_turn_message_start_does_not_restart_turn() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "first".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection {
                        model: None,
                        effort: None,
                        permission_mode: PermissionMode::Ask,
                        fast: false,
                    },
                })),
                Message::Line(
                    r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m1"}}}"#
                        .into(),
                ),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        let started = events.iter().filter(|e| matches!(e, SessionEvent::TurnStarted)).count();
        assert_eq!(started, 1);
    }

    #[test]
    fn interrupt_suppresses_the_trailing_error_result() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "first".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection {
                        model: None,
                        effort: None,
                        permission_mode: PermissionMode::Ask,
                        fast: false,
                    },
                })),
                Message::Command(DriverCommand::Interrupt),
                Message::Line(
                    r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1"}}"#
                        .into(),
                ),
                Message::Line(
                    r#"{"type":"result","is_error":true,"subtype":"error_during_execution","result":""}"#.into(),
                ),
                Message::StdoutClosed,
            ],
        );
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::UserMessage { .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnInterrupted,
                SessionEvent::Exited { .. },
            ]
        ));
    }

    #[test]
    fn malformed_json_and_non_utf8_lines_do_not_stall() {
        let raw = b"not json\n\xff\xfe\xfd\n   \n{\"type\":\"result\",\"subtype\":\"success\"}\n";
        let mut cursor = Cursor::new(raw.as_slice());
        let mut lines = Vec::new();
        while let Some(line) = read_bounded_line(&mut cursor, 64).unwrap() {
            lines.push(Message::Line(line));
        }
        lines.push(Message::StdoutClosed);

        let (events, _) = run_coordinator(0, Vec::new(), lines);
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::Error { .. },
                SessionEvent::Error { .. },
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ]
        ));
    }

    #[test]
    fn permission_request_round_trip() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(
                    r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"call-1","input":{"command":"echo hi"}}}"#
                        .into(),
                ),
                Message::Command(DriverCommand::ResolvePermission {
                    request_id: "perm-1".into(),
                    decision: PermissionDecision::Allow,
                    mode: None,
                    message: None,
                }),
                Message::StdoutClosed,
            ],
        );

        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["type"], "control_response");
        assert_eq!(written[0]["response"]["request_id"], "perm-1");
        assert_eq!(written[0]["response"]["response"]["behavior"], "allow");
        assert_eq!(
            written[0]["response"]["response"]["updatedInput"]["command"],
            "echo hi"
        );
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::PermissionRequested { request_id, .. },
                SessionEvent::PermissionResolved {
                    request_id: resolved_id,
                    decision: PermissionDecision::Allow,
                },
                SessionEvent::Exited { code: Some(0) },
            ] if request_id == "perm-1" && resolved_id == "perm-1"
        ));
    }

    #[test]
    fn permission_probe_decisions() {
        let mut lines = include_str!("../tests/fixtures/permission.jsonl").lines();
        let request: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        let allow: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        for (decision, expected) in [
            (PermissionDecision::Allow, allow.clone()),
            (
                PermissionDecision::Deny,
                json!({"type":"control_response","response":{"subtype":"success","request_id":"probe-1","response":{"behavior":"deny","message":"Denied by user"}}}),
            ),
            (
                PermissionDecision::AllowForSession,
                json!({"type":"control_response","response":{"subtype":"success","request_id":"probe-1","response":{"behavior":"allow","updatedInput":request["request"]["input"],"updatedPermissions":request["request"]["permission_suggestions"]}}}),
            ),
        ] {
            let (events, written) = run_coordinator(
                0,
                Vec::new(),
                vec![
                    Message::Line(request.to_string()),
                    Message::Command(DriverCommand::ResolvePermission {
                        request_id: "probe-1".into(),
                        decision,
                        mode: None,
                        message: None,
                    }),
                    Message::StdoutClosed,
                ],
            );
            assert_eq!(written, vec![expected]);
            assert!(events.iter().any(|event| matches!(event, SessionEvent::PermissionResolved { request_id, decision: resolved } if request_id == "probe-1" && *resolved == decision)));
        }

        let mut request = request;
        request["request"]["permission_suggestions"] = json!([]);
        let (_, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(request.to_string()),
                Message::Command(DriverCommand::ResolvePermission {
                    request_id: "probe-1".into(),
                    decision: PermissionDecision::AllowForSession,
                    mode: None,
                    message: None,
                }),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written, vec![allow]);
    }

    #[test]
    fn process_exit_emits_exited_and_error_on_nonzero_with_stderr() {
        let (events, _) = run_coordinator(1, vec!["fatal crash"], vec![Message::StdoutClosed]);
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::Error { message, .. },
                SessionEvent::Exited { code: Some(1) },
            ] if message.contains("fatal crash")
        ));
    }

    #[test]
    fn bounded_line_reader_truncates_oversized_lines_and_drains_remainder() {
        let mut cursor = Cursor::new(b"abcdefghij\nnext\n".as_slice());
        assert_eq!(
            read_bounded_line(&mut cursor, 4).unwrap(),
            Some("abcd".into())
        );
        assert_eq!(
            read_bounded_line(&mut cursor, 4).unwrap(),
            Some("next".into())
        );
        assert_eq!(read_bounded_line(&mut cursor, 4).unwrap(), None);
    }

    #[test]
    fn tail_slice_respects_utf8_boundaries() {
        assert_eq!(tail_slice("hello", 10), "hello");
        assert_eq!(tail_slice("aéé", 3), "é");
    }

    fn input_with_model(text: &str, model: Option<&str>) -> chat_session::UserInput {
        chat_session::UserInput {
            text: text.to_string(),
            images: Vec::new(),
            selection: chat_session::TurnSelection {
                model: model.map(str::to_string),
                effort: None,
                permission_mode: PermissionMode::Ask,
                fast: false,
            },
        }
    }

    #[test]
    fn prompt_sent_only_after_model_ack() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(input_with_model("hello", Some("model-b")))),
                Message::Line(
                    r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1"}}"#
                        .into(),
                ),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        let set_model_idx = written
            .iter()
            .position(|v| v["request"]["subtype"] == "set_model")
            .expect("set_model not sent");
        let prompt_idx = written
            .iter()
            .position(|v| v["type"] == "user")
            .expect("prompt not sent");
        assert!(
            set_model_idx < prompt_idx,
            "prompt sent before set_model ack"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::TurnCompleted { .. }))
        );
    }

    #[test]
    fn fast_flag_passed_per_process_only_when_selected() {
        let mut request = StartRequest {
            cwd: std::path::PathBuf::from("D:/work/app"),
            model: None,
            resume: None,
            effort: None,
            permission_mode: PermissionMode::Ask,
            fast: false,
            env: Vec::new(),
            append_system_prompt: None,
            fork: None,
            remote_control: false,
        };
        let args = claude_args(&request);
        assert!(!args.iter().any(|arg| arg == "--fast-mode"));
        request.fast = true;
        let args = claude_args(&request);
        let index = args.iter().position(|arg| arg == "--fast-mode").expect("fast flag");
        assert_eq!(args[index + 1], "on");
    }

    #[test]
    fn context_usage_updates_on_every_call_of_a_running_turn() {
        let (events_tx, events_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for line in [
            r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m1","model":"m","usage":{"input_tokens":2,"cache_read_input_tokens":52126}}}}"#,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"totalTokens":51675,"rawMaxTokens":400000,"isAutoCompactEnabled":true}}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","model":"m","content":[],"usage":{"input_tokens":2,"cache_read_input_tokens":52126}}}"#,
            r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"m2","model":"m","usage":{"input_tokens":2,"cache_read_input_tokens":52245}}}}"#,
        ] {
            tx.send(Message::Line(line.into())).unwrap();
        }
        tx.send(Message::StdoutClosed).unwrap();
        drop(tx);
        let stderr_handle = thread::spawn(VecDeque::new);
        ClaudeCoordinator::new(ChildProcess::Fake(FakeProcess::new(0)), SharedWriter::default(), Some(stderr_handle), events_tx).run(rx);
        let usages: Vec<(u64, Option<u64>)> = events_rx
            .into_iter()
            .filter_map(|event| match event {
                SessionEvent::ContextUsage { used_tokens, window_tokens } => Some((used_tokens, window_tokens)),
                _ => None,
            })
            .collect();
        assert_eq!(usages, [(52128, None), (52128, Some(400_000)), (52247, Some(400_000))]);
    }

    #[test]
    fn context_usage_drops_after_a_compaction() {
        let writer = SharedWriter::default();
        let (events_tx, events_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for line in [
            r#"{"type":"result","subtype":"success","num_turns":1,"usage":{"input_tokens":2,"cache_read_input_tokens":356000},"modelUsage":{"m":{"contextWindow":1000000}}}"#,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"totalTokens":356010,"rawMaxTokens":400000,"isAutoCompactEnabled":true}}}"#,
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":356010,"post_tokens":10665}}"#,
            r#"{"type":"result","subtype":"success","num_turns":0,"usage":{"input_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}"#,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_3","response":{"totalTokens":52326,"rawMaxTokens":400000,"isAutoCompactEnabled":true}}}"#,
        ] {
            tx.send(Message::Line(line.into())).unwrap();
        }
        tx.send(Message::StdoutClosed).unwrap();
        drop(tx);
        let stderr_handle = thread::spawn(VecDeque::new);
        ClaudeCoordinator::new(ChildProcess::Fake(FakeProcess::new(0)), writer, Some(stderr_handle), events_tx).run(rx);
        let usages: Vec<(u64, Option<u64>)> = events_rx
            .into_iter()
            .filter_map(|event| match event {
                SessionEvent::ContextUsage { used_tokens, window_tokens } => Some((used_tokens, window_tokens)),
                _ => None,
            })
            .collect();
        assert_eq!(usages, [(356002, Some(1_000_000)), (356002, Some(400_000)), (52326, Some(400_000))]);
    }

    #[test]
    fn compaction_window_replaces_the_model_window_after_a_turn() {
        let writer = SharedWriter::default();
        let (events_tx, events_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let result = r#"{"type":"result","subtype":"success","usage":{"input_tokens":4,"output_tokens":10,"cache_read_input_tokens":100000,"cache_creation_input_tokens":0},"modelUsage":{"m":{"contextWindow":1000000}},"total_cost_usd":0.1}"#;
        tx.send(Message::Line(r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"model":"m","usage":{"input_tokens":4,"cache_read_input_tokens":100000,"cache_creation_input_tokens":0}}}}"#.into())).unwrap();
        tx.send(Message::Line(result.into())).unwrap();
        tx.send(Message::Line(r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"rawMaxTokens":400000,"autoCompactThreshold":367000,"isAutoCompactEnabled":true}}}"#.into())).unwrap();
        tx.send(Message::StdoutClosed).unwrap();
        drop(tx);
        let stderr_handle = thread::spawn(VecDeque::new);
        ClaudeCoordinator::new(ChildProcess::Fake(FakeProcess::new(0)), writer.clone(), Some(stderr_handle), events_tx).run(rx);
        let events: Vec<SessionEvent> = events_rx.into_iter().collect();

        let requests: Vec<Value> = writer.all_lines().into_iter().filter(|l| l["request"]["subtype"] == "get_context_usage").collect();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["request_id"], "req_1");
        let windows: Vec<Option<u64>> = events
            .iter()
            .filter_map(|event| match event {
                SessionEvent::ContextUsage { window_tokens, .. } => Some(*window_tokens),
                _ => None,
            })
            .collect();
        assert_eq!(windows[..2], [None, Some(1_000_000)]);
        assert_eq!(windows.last().copied().flatten(), Some(400_000));
    }

    #[test]
    fn slash_command_text_passes_through_unchanged() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "/compact focus notes".into(),
                    images: Vec::new(),
                    selection: chat_session::TurnSelection {
                        model: None,
                        effort: None,
                        permission_mode: PermissionMode::Ask,
                        fast: false,
                    },
                })),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["message"]["content"][0]["text"], "/compact focus notes");
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::UserMessage { text, .. } if text == "/compact focus notes"
        )));
    }

    #[test]
    fn error_ack_emits_error_and_does_not_send_prompt() {
        let writer = SharedWriter::default();
        let (events_tx, events_rx) = mpsc::channel();
        let mut coordinator = ClaudeCoordinator::new(
            ChildProcess::Fake(FakeProcess::new(0)),
            writer.clone(),
            None,
            events_tx,
        );
        coordinator.state.model = Some("model-a".into());
        assert!(
            coordinator.handle_command(DriverCommand::Send(input_with_model(
                "hello",
                Some("model-b")
            )))
        );
        assert!(coordinator.maybe_send_next_turn());
        assert!(coordinator.handle_line(
            r#"{"type":"control_response","response":{"request_id":"req_1","subtype":"error","error":"model not found"}}"#
        ));
        let events: Vec<_> = events_rx.try_iter().collect();
        assert!(
            events.iter().any(|e| matches!(e, SessionEvent::Error { message, .. } if message.contains("model not found"))),
            "expected error event, got: {events:?}"
        );
        let sent = writer.lines();
        assert!(
            !sent.iter().any(|v| v["type"] == "user"),
            "prompt must not be sent after error ack"
        );
        assert_eq!(
            coordinator.state.model.as_deref(),
            Some("model-a"),
            "cache must not update on error"
        );
    }

    fn plain_selection() -> chat_session::TurnSelection {
        chat_session::TurnSelection {
            model: None,
            effort: None,
            permission_mode: PermissionMode::Ask,
            fast: false,
        }
    }

    #[test]
    fn plan_mode_uses_the_plan_permission_flag() {
        let request = StartRequest {
            cwd: std::path::PathBuf::from("D:/work/app"),
            model: None,
            resume: None,
            effort: None,
            permission_mode: PermissionMode::Plan,
            fast: false,
            env: Vec::new(),
            append_system_prompt: None,
            fork: None,
            remote_control: false,
        };
        let args = claude_args(&request);
        let index = args
            .iter()
            .position(|arg| arg == "--permission-mode")
            .expect("permission mode flag");
        assert_eq!(args[index + 1], "plan");
    }

    #[test]
    fn ask_user_question_emits_question_requested_and_answer_round_trips() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(
                    r#"{"type":"control_request","request_id":"q-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"c","input":{"questions":[{"question":"Which one?","header":"Pick","options":[{"label":"Red","description":"warm"},{"label":"Blue","description":"cool"}],"multiSelect":true}]}}}"#
                        .into(),
                ),
                Message::Command(DriverCommand::AnswerQuestion {
                    request_id: "q-1".into(),
                    answers: vec![("Which one?".to_string(), vec!["Red".to_string(), "Blue".to_string()])],
                }),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["response"]["request_id"], "q-1");
        assert_eq!(written[0]["response"]["response"]["behavior"], "allow");
        assert_eq!(
            written[0]["response"]["response"]["updatedInput"]["answers"],
            json!({"Which one?": "Red, Blue"})
        );
        assert_eq!(
            written[0]["response"]["response"]["updatedInput"]["questions"][0]["question"],
            "Which one?"
        );
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::QuestionRequested { request_id, questions },
                SessionEvent::QuestionResolved { request_id: resolved_id },
                SessionEvent::Exited { code: Some(0) },
            ] if request_id == "q-1"
                && resolved_id == "q-1"
                && questions.len() == 1
                && questions[0].multi_select
                && questions[0].options.len() == 2
                && questions[0].options[0].description.as_deref() == Some("warm")
        ));
    }

    #[test]
    fn deny_propagates_the_message_as_the_reason() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(
                    r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"c","input":{"command":"rm -rf x"}}}"#
                        .into(),
                ),
                Message::Command(DriverCommand::ResolvePermission {
                    request_id: "perm-1".into(),
                    decision: PermissionDecision::Deny,
                    mode: None,
                    message: Some("keep planning".into()),
                }),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written[0]["response"]["response"]["behavior"], "deny");
        assert_eq!(written[0]["response"]["response"]["message"], "keep planning");
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::PermissionResolved { decision: PermissionDecision::Deny, .. }
        )));
    }

    #[test]
    fn allow_with_mode_switches_the_permission_mode_live() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(
                    r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","tool_use_id":"c","input":{"plan":"the plan"}}}"#
                        .into(),
                ),
                Message::Command(DriverCommand::ResolvePermission {
                    request_id: "perm-1".into(),
                    decision: PermissionDecision::Allow,
                    mode: Some(PermissionMode::AcceptEdits),
                    message: None,
                }),
                Message::Line(
                    r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1"}}"#
                        .into(),
                ),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        let mode_request = written
            .iter()
            .find(|entry| entry["request"]["subtype"] == "set_permission_mode")
            .expect("set_permission_mode not sent");
        assert_eq!(mode_request["request"]["mode"], "acceptEdits");
        assert_eq!(written[0]["response"]["response"]["behavior"], "allow");
        assert!(events.iter().any(|event| matches!(
            event,
            SessionEvent::PermissionResolved { request_id, .. } if request_id == "perm-1"
        )));
    }

    #[test]
    fn steer_writes_mid_turn_and_keeps_the_turn_running() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "first".into(),
                    images: Vec::new(),
                    selection: plain_selection(),
                })),
                Message::Command(DriverCommand::Steer(UserInput {
                    text: "steered".into(),
                    images: Vec::new(),
                    selection: plain_selection(),
                })),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written.len(), 2);
        assert!(written.iter().all(|entry| entry["type"] == "user"));
        assert_eq!(written[0]["message"]["content"][0]["text"], "first");
        assert_eq!(written[1]["message"]["content"][0]["text"], "steered");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::UserMessage { text: first, .. },
                SessionEvent::TurnStarted,
                SessionEvent::UserMessage { text: steered, .. },
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ] if first == "first" && steered == "steered"
        ));
    }

    #[test]
    fn steer_when_idle_behaves_like_send() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Steer(UserInput {
                    text: "only".into(),
                    images: Vec::new(),
                    selection: plain_selection(),
                })),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["message"]["content"][0]["text"], "only");
        assert!(events.iter().any(|event| matches!(event, SessionEvent::TurnStarted)));
    }

    #[test]
    fn compact_command_sends_slash_command_without_user_message_event() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Compact),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["message"]["content"][0]["text"], "/compact");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::TurnStarted,
                SessionEvent::CompactionStarted { trigger: CompactionTrigger::Manual },
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ]
        ));
    }

    #[test]
    fn compact_waits_for_the_active_turn_to_complete() {
        let (events, written) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Command(DriverCommand::Send(UserInput {
                    text: "first".into(),
                    images: Vec::new(),
                    selection: plain_selection(),
                })),
                Message::Command(DriverCommand::Compact),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        assert_eq!(written.len(), 2);
        assert_eq!(written[0]["message"]["content"][0]["text"], "first");
        assert_eq!(written[1]["message"]["content"][0]["text"], "/compact");
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::UserMessage { text: first, .. },
                SessionEvent::TurnStarted,
                SessionEvent::TurnCompleted { .. },
                SessionEvent::TurnStarted,
                SessionEvent::CompactionStarted { trigger: CompactionTrigger::Manual },
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ] if first == "first"
        ));
    }

    #[test]
    fn interrupt_resolves_pending_questions() {
        let (events, _) = run_coordinator(
            0,
            Vec::new(),
            vec![
                Message::Line(
                    r#"{"type":"control_request","request_id":"q-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"c","input":{"questions":[{"question":"Which one?","header":"Pick","options":[],"multiSelect":false}]}}}"#
                        .into(),
                ),
                Message::Command(DriverCommand::Interrupt),
                Message::Line(r#"{"type":"result","subtype":"success"}"#.into()),
                Message::StdoutClosed,
            ],
        );
        assert!(matches!(
            events.as_slice(),
            [
                SessionEvent::QuestionRequested { request_id, .. },
                SessionEvent::QuestionResolved { request_id: resolved_id },
                SessionEvent::TurnCompleted { .. },
                SessionEvent::Exited { code: Some(0) },
            ] if request_id == "q-1" && resolved_id == "q-1"
        ));
    }
}
