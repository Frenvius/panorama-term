use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Error, ErrorKind, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DriverError, DriverSession, SessionEvent};

const STDOUT_LINE_LIMIT: usize = 8 * 1024 * 1024;
const STDERR_LINE_LIMIT: usize = 4096;
const STDERR_TAIL_LINES: usize = 20;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const OUTPUT_DRAIN: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(50);
const ABANDONED_AFTER: Duration = Duration::from_secs(30 * 60);

pub struct RelayTarget {
    pub relay_exe: PathBuf,
    pub record: PathBuf,
    pub token: String,
}

pub struct RelayLaunch {
    pub target: RelayTarget,
    pub program: OsString,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub strip_env: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct ChildSpec {
    token: String,
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Record {
    port: u16,
    token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayExit {
    pub success: bool,
    pub code: Option<i32>,
    pub description: String,
    pub stderr: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum ToRelay {
    Input { line: String },
    Cursor { seq: u64, state: Value },
    Kill,
    Release,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum RelayFrame {
    Hello { state: Value },
    Output { seq: u64, line: String },
    Exit(RelayExit),
}

pub fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut saw_any = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            break;
        }
        saw_any = true;
        let (chunk, done) = match available.iter().position(|&b| b == b'\n') {
            Some(idx) => (&available[..=idx], true),
            None => (available, false),
        };
        let remaining = max_bytes.saturating_sub(buf.len());
        let to_copy = chunk.len().min(remaining);
        if to_copy > 0 {
            buf.extend_from_slice(&chunk[..to_copy]);
        }
        let consumed = chunk.len();
        reader.consume(consumed);
        if done {
            break;
        }
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn write_line(stream: &mut TcpStream, value: &impl Serialize) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)
}

// ---- Client side, inside the brain ----

#[derive(Clone)]
pub struct RelayHandle(Arc<Mutex<TcpStream>>);

impl RelayHandle {
    fn post(&self, message: &ToRelay) -> std::io::Result<()> {
        write_line(&mut lock(&self.0), message)
    }

    // Everything up to `seq` is stored: the relay forgets it and hands `state` to the next client.
    pub fn commit(&self, seq: u64, state: Value) -> std::io::Result<()> {
        self.post(&ToRelay::Cursor { seq, state })
    }

    pub fn kill(&self) -> std::io::Result<()> {
        self.post(&ToRelay::Kill)
    }

    pub fn release(&self) -> std::io::Result<()> {
        self.post(&ToRelay::Release)
    }

    pub fn input(&self) -> RelayInput {
        RelayInput { handle: self.clone(), pending: Vec::new() }
    }
}

pub struct RelayInput {
    handle: RelayHandle,
    pending: Vec<u8>,
}

impl Write for RelayInput {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.pending.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let bytes = std::mem::take(&mut self.pending);
        if bytes.is_empty() {
            return Ok(());
        }
        let line = String::from_utf8(bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        self.handle.post(&ToRelay::Input { line })
    }
}

pub struct RelayClient {
    pub handle: RelayHandle,
    pub state: Value,
    pub frames: RelayFrames,
}

pub struct RelayFrames(BufReader<TcpStream>);

impl RelayFrames {
    pub fn next_frame(&mut self) -> std::io::Result<Option<RelayFrame>> {
        let mut line = String::new();
        if self.0.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&line)?))
    }
}

pub fn launch(spec: RelayLaunch) -> std::io::Result<RelayClient> {
    let mut command = Command::new(&spec.target.relay_exe);
    for key in &spec.strip_env {
        command.env_remove(key);
    }
    command
        .arg("chat-relay")
        .arg(&spec.target.record)
        .envs(spec.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut relay = command.spawn()?;
    let child_spec = ChildSpec {
        token: spec.target.token,
        program: spec.program.to_string_lossy().into_owned(),
        args: spec.args,
        cwd: spec.cwd,
    };
    let mut stdin = relay.stdin.take().ok_or(ErrorKind::BrokenPipe)?;
    serde_json::to_writer(&mut stdin, &child_spec)?;
    drop(stdin);
    let mut reply = String::new();
    // the program inherits this pipe, so end of file would only come when it exits
    BufReader::new(relay.stdout.take().ok_or(ErrorKind::BrokenPipe)?).read_line(&mut reply)?;
    // reaps the relay on unix, where an exited child stays a zombie until waited for
    thread::spawn(move || relay.wait());
    match reply.trim() {
        "ok" => attach(&spec.target.record),
        "" => Err(Error::other("the chat relay stopped before starting the program")),
        message => Err(Error::other(message.to_owned())),
    }
}

pub fn attach(record: &Path) -> std::io::Result<RelayClient> {
    let record: Record = serde_json::from_slice(&std::fs::read(record)?)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, record.port));
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    writeln!(stream, "{}", record.token)?;
    let mut frames = RelayFrames(BufReader::new(stream.try_clone()?));
    let Some(RelayFrame::Hello { state }) = frames.next_frame()? else {
        return Err(Error::new(ErrorKind::InvalidData, "not a chat relay"));
    };
    // Windows keeps the timeout per handle: clearing it on `stream` would leave the reading clone with it
    frames.0.get_ref().set_read_timeout(None)?;
    Ok(RelayClient { handle: RelayHandle(Arc::new(Mutex::new(stream))), state, frames })
}

// ---- What every driver needs to run its program under a relay ----

pub struct Reattached {
    pub session: DriverSession,
    pub busy: bool,
    pub awaiting_permission: bool,
    pub awaiting_answer: bool,
}

#[derive(Clone)]
pub struct RelayedProcess {
    pub handle: RelayHandle,
    exit: Arc<Mutex<Option<RelayExit>>>,
}

impl RelayedProcess {
    // The frames end up as messages of the driver's own loop; `closed` follows the last one.
    pub fn follow<M: Send + 'static>(
        client: RelayClient,
        tx: mpsc::Sender<M>,
        output: fn(u64, String) -> M,
        closed: M,
    ) -> Self {
        let process = Self { handle: client.handle, exit: Arc::default() };
        let exit = process.exit.clone();
        let mut frames = client.frames;
        thread::spawn(move || {
            while let Ok(Some(frame)) = frames.next_frame() {
                match frame {
                    RelayFrame::Output { seq, line } => {
                        if tx.send(output(seq, line)).is_err() {
                            return;
                        }
                    }
                    RelayFrame::Exit(status) => {
                        *lock(&exit) = Some(status);
                        break;
                    }
                    RelayFrame::Hello { .. } => {}
                }
            }
            let _ = tx.send(closed);
        });
        process
    }

    pub fn exit(&self) -> Option<RelayExit> {
        lock(&self.exit).clone()
    }

    pub fn wait(&self) -> std::io::Result<RelayExit> {
        self.exit().ok_or_else(|| Error::other("lost the connection to the agent process"))
    }

    pub fn stderr(&self) -> Option<String> {
        self.exit().map(|exit| exit.stderr)
    }
}

// Tells how far the relay's output is handled. Streamed text alone never moves it: the text is replayed until its full message arrives.
#[derive(Default)]
pub struct CursorTracker {
    enabled: bool,
    seq: u64,
    dirty: bool,
}

impl CursorTracker {
    pub fn enabled() -> Self {
        Self { enabled: true, ..Self::default() }
    }

    pub fn received(&mut self, seq: u64) {
        self.seq = seq;
    }

    pub fn mark(&mut self) {
        self.dirty = true;
    }

    pub fn mark_for(&mut self, event: &SessionEvent) {
        self.dirty |= !matches!(
            event,
            SessionEvent::AssistantTextDelta { .. }
                | SessionEvent::ToolOutputDelta { .. }
                | SessionEvent::Reasoning { .. }
        );
    }

    pub fn take(&mut self, state: &impl Serialize) -> Option<SessionEvent> {
        if !std::mem::take(&mut self.dirty) || !self.enabled {
            return None;
        }
        match serde_json::to_value(state) {
            Ok(state) => Some(SessionEvent::RelayCursor { seq: self.seq, state }),
            Err(error) => {
                eprintln!("[chat] could not save the driver state: {error}");
                None
            }
        }
    }
}

// `None` means the previous client left before it saved anything.
pub fn attach_with_state<S: DeserializeOwned>(record: &Path) -> Result<(RelayClient, Option<S>), DriverError> {
    let client = attach(record).map_err(|error| DriverError::Unavailable(error.to_string()))?;
    match serde_json::from_value(client.state.clone()) {
        Ok(state) => Ok((client, state)),
        Err(error) => {
            let _ = client.handle.kill();
            Err(DriverError::Unavailable(format!("unreadable relay state: {error}")))
        }
    }
}

impl DriverSession {
    pub fn committing_to(mut self, relay: RelayHandle) -> Self {
        self.commit_cursor = Some(Arc::new(move |seq, state| {
            if let Err(error) = relay.commit(seq, state) {
                eprintln!("[chat] could not move the relay cursor: {error}");
            }
        }));
        self
    }
}

// ---- Relay process ----

struct Shared {
    journal: VecDeque<(u64, String)>,
    next_seq: u64,
    state: Value,
    client: Option<(u64, TcpStream)>,
    next_client: u64,
    detached_since: Instant,
    exit: Option<RelayExit>,
    kill: bool,
    released: bool,
}

impl Shared {
    fn send(&mut self, frame: &RelayFrame) {
        if let Some((_, stream)) = &mut self.client
            && write_line(stream, frame).is_err()
        {
            self.detach();
        }
    }

    fn detach(&mut self) {
        if let Some((_, stream)) = self.client.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.detached_since = Instant::now();
    }

    fn push(&mut self, line: String) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.journal.push_back((seq, line.clone()));
        self.send(&RelayFrame::Output { seq, line });
    }

    fn commit(&mut self, seq: u64, state: Value) {
        while self.journal.front().is_some_and(|(first, _)| *first <= seq) {
            self.journal.pop_front();
        }
        self.state = state;
    }

    fn adopt(&mut self, stream: TcpStream) -> u64 {
        self.detach();
        let id = self.next_client;
        self.next_client += 1;
        self.client = Some((id, stream));
        self.send(&RelayFrame::Hello { state: self.state.clone() });
        for (seq, line) in self.journal.clone() {
            self.send(&RelayFrame::Output { seq, line });
        }
        if let Some(exit) = self.exit.clone() {
            self.send(&RelayFrame::Exit(exit));
        }
        id
    }

    fn abandoned(&self) -> bool {
        self.client.is_none() && self.detached_since.elapsed() > ABANDONED_AFTER
    }
}

pub fn relay_main(record: &Path) {
    let started = start_child(record);
    let reply = match &started {
        Ok(_) => "ok".to_owned(),
        Err(error) => error.to_string(),
    };
    println!("{}", reply.replace(['\r', '\n'], " "));
    if let Ok((child, shared)) = started {
        supervise(child, &shared);
        let _ = std::fs::remove_file(record);
    }
}

fn start_child(record: &Path) -> std::io::Result<(Child, Arc<Mutex<Shared>>)> {
    let spec: ChildSpec = serde_json::from_reader(std::io::stdin().lock())?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    if let Err(error) = write_record(record, &Record { port, token: spec.token.clone() }) {
        let _ = child.kill();
        return Err(error);
    }
    let shared = Arc::new(Mutex::new(Shared {
        journal: VecDeque::new(),
        next_seq: 1,
        state: Value::Null,
        client: None,
        next_client: 1,
        detached_since: Instant::now(),
        exit: None,
        kill: false,
        released: false,
    }));
    let (input_tx, input_rx) = mpsc::channel::<String>();
    if let Some(mut stdin) = child.stdin.take() {
        thread::spawn(move || {
            for line in input_rx {
                if stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });
    }
    let accepting = shared.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (shared, token, input) = (accepting.clone(), spec.token.clone(), input_tx.clone());
            thread::spawn(move || serve(stream, &token, &shared, &input));
        }
    });
    Ok((child, shared))
}

fn write_record(path: &Path, record: &Record) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("tmp");
    std::fs::write(&partial, serde_json::to_vec(record)?)?;
    std::fs::rename(&partial, path)
}

fn serve(stream: TcpStream, token: &str, shared: &Mutex<Shared>, input: &mpsc::Sender<String>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let Ok(writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    match read_bounded_line(&mut reader, 256) {
        Ok(Some(line)) if line == token => {}
        _ => return,
    }
    let _ = reader.get_ref().set_read_timeout(None);
    let id = lock(shared).adopt(writer);
    let mut line = String::new();
    while matches!(reader.read_line(&mut line), Ok(count) if count > 0) {
        let message = serde_json::from_str::<ToRelay>(&line);
        line.clear();
        match message {
            Ok(ToRelay::Input { line }) => {
                let _ = input.send(line);
            }
            Ok(ToRelay::Cursor { seq, state }) => lock(shared).commit(seq, state),
            Ok(ToRelay::Kill) => lock(shared).kill = true,
            Ok(ToRelay::Release) => lock(shared).released = true,
            Err(_) => break,
        }
    }
    let mut shared = lock(shared);
    if shared.client.as_ref().is_some_and(|(current, _)| *current == id) {
        shared.detach();
    }
}

fn supervise(mut child: Child, shared: &Arc<Mutex<Shared>>) {
    let stdout = child.stdout.take().map(|stdout| {
        let shared = shared.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(line)) = read_bounded_line(&mut reader, STDOUT_LINE_LIMIT) {
                lock(&shared).push(line);
            }
        })
    });
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let stderr = child.stderr.take().map(|stderr| {
        let tail = tail.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            while let Ok(Some(line)) = read_bounded_line(&mut reader, STDERR_LINE_LIMIT) {
                let mut tail = lock(&tail);
                tail.push_back(line);
                if tail.len() > STDERR_TAIL_LINES {
                    tail.pop_front();
                }
            }
        })
    });

    let status = loop {
        let stop = {
            let shared = lock(shared);
            shared.kill || shared.abandoned()
        };
        if stop {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        match child.try_wait() {
            Ok(None) => thread::sleep(POLL),
            other => break other,
        }
    };

    // a grandchild can keep the pipes open long after the program exits
    let drain_until = Instant::now() + OUTPUT_DRAIN;
    let draining = |reader: &Option<thread::JoinHandle<()>>| reader.as_ref().is_some_and(|r| !r.is_finished());
    while (draining(&stdout) || draining(&stderr)) && Instant::now() < drain_until {
        thread::sleep(POLL);
    }
    let stderr = lock(&tail).iter().cloned().collect::<Vec<_>>().join("\n");
    let exit = match status {
        Ok(Some(status)) => RelayExit {
            success: status.success(),
            code: status.code(),
            description: status.to_string(),
            stderr,
        },
        Ok(None) => unreachable!("the loop only ends with a status or an error"),
        Err(error) => RelayExit { success: false, code: None, description: error.to_string(), stderr },
    };
    {
        let mut shared = lock(shared);
        shared.exit = Some(exit.clone());
        shared.send(&RelayFrame::Exit(exit));
    }
    loop {
        {
            let shared = lock(shared);
            if shared.released || shared.kill || shared.abandoned() {
                return;
            }
        }
        thread::sleep(POLL);
    }
}
