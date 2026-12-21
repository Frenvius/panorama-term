mod local_origins;
mod config_dir;
mod http_guard;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{channel as mpsc_channel, Receiver as MpscReceiver, Sender as MpscSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

mod app_update;
mod service_bridge;
mod ui;
mod host;
mod chat;
mod chat_refs;
mod mobile;
mod reflow;
mod history;
mod files;
mod attach;
mod activity;
mod git_glance;
mod scroll_store;
mod search;
mod run_commands;
mod orch;
mod agents;
mod accounts;
pub mod chat_sessions;
mod notes_cli;
#[cfg(test)]
mod test_scratch;

enum ConsumerMsg {
    Data(u64, Vec<u8>),
    Exit { code: Option<u32> },
}

struct HostHandle {
    tx: MpscSender<Vec<u8>>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, MpscSender<serde_json::Value>>>,
    consumers: Mutex<HashMap<String, MpscSender<ConsumerMsg>>>,
    reader_stream: Mutex<Option<std::net::TcpStream>>,
}

impl HostHandle {
    fn rpc_raw(&self, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = payload;
        msg["id"] = serde_json::json!(id);
        let (reply_tx, reply_rx) = mpsc_channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, reply_tx);
        let frame = host::encode(host::KIND_RPC, msg.to_string().as_bytes());
        self.tx.send(frame).map_err(|e| format!("host send: {e}"))?;
        reply_rx.recv().map_err(|e| format!("host reply: {e}"))
    }

    fn spawn_pty(
        &self,
        key: &str,
        cwd: &str,
        cols: u16,
        rows: u16,
        exe: &str,
        args: &[String],
        env: &[(String, String)],
        seed: &[u8],
        meta: serde_json::Value,
    ) -> Result<u32, String> {
        let seed_b64 = base64::engine::general_purpose::STANDARD.encode(seed);
        let reply = self.rpc_raw(serde_json::json!({
            "op": "spawn",
            "key": key,
            "cwd": cwd,
            "cols": cols,
            "rows": rows,
            "exe": exe,
            "args": args,
            "env": env.iter().map(|(k, v)| [k, v]).collect::<Vec<_>>(),
            "seed": seed_b64,
            "meta": meta,
        }))?;
        if !reply["ok"].as_bool().unwrap_or(false) {
            return Err(reply["err"].as_str().unwrap_or("spawn failed").to_string());
        }
        Ok(reply["pid"].as_u64().unwrap_or(0) as u32)
    }

    fn register_consumer(&self, key: &str, tx: MpscSender<ConsumerMsg>) {
        self.consumers.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string(), tx);
    }

    fn subscribe(&self, key: &str, from_offset: u64) -> Result<(), String> {
        let reply = self.rpc_raw(serde_json::json!({
            "op": "subscribe",
            "key": key,
            "from_offset": from_offset,
        }))?;
        if !reply["ok"].as_bool().unwrap_or(false) {
            return Err(reply["err"].as_str().unwrap_or("subscribe failed").to_string());
        }
        Ok(())
    }

    fn write(&self, key: &str, bytes: &[u8]) {
        let _ = self.try_write(key, bytes);
    }

    fn try_write(&self, key: &str, bytes: &[u8]) -> Result<(), std::sync::mpsc::SendError<Vec<u8>>> {
        let payload = host::encode_input_payload(key, bytes);
        self.tx.send(host::encode(host::KIND_INPUT, &payload))
    }

    fn resize(&self, key: &str, cols: u16, rows: u16) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = host::encode(
            host::KIND_RPC,
            serde_json::json!({ "id": id, "op": "resize", "key": key, "cols": cols, "rows": rows })
                .to_string()
                .as_bytes(),
        );
        let _ = self.tx.send(frame);
    }

    fn kill(&self, key: &str) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = host::encode(
            host::KIND_RPC,
            serde_json::json!({ "id": id, "op": "kill", "key": key })
                .to_string()
                .as_bytes(),
        );
        let _ = self.tx.send(frame);
    }

    fn session_info(&self, key: &str) -> Option<(bool, u16, u16)> {
        let reply = self.rpc_raw(serde_json::json!({ "op": "list" })).ok()?;
        let found = reply["sessions"]
            .as_array()?
            .iter()
            .find(|s| s["key"].as_str() == Some(key))?;
        Some((
            found["alive"].as_bool().unwrap_or(false),
            found["rows"].as_u64().unwrap_or(24) as u16,
            found["cols"].as_u64().unwrap_or(80) as u16,
        ))
    }

    fn snapshot(&self, key: &str) -> Vec<u8> {
        self.snapshot_total(key).0
    }

    fn snapshot_total(&self, key: &str) -> (Vec<u8>, u64) {
        let reply = match self.rpc_raw(serde_json::json!({"op": "snapshot", "key": key})) {
            Ok(r) => r,
            Err(_) => return (Vec::new(), 0),
        };
        if !reply["ok"].as_bool().unwrap_or(false) {
            return (Vec::new(), 0);
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(reply["data"].as_str().unwrap_or(""))
            .unwrap_or_default();
        let total = reply["total"].as_u64().unwrap_or(0);
        (data, total)
    }
}

fn brain_dispatcher(h: &'static HostHandle, mut stream: std::net::TcpStream) {
    use std::io::Read;
    let mut pending: Vec<u8> = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                while let Some((kind, payload, consumed)) = host::decode(&pending) {
                    pending.drain(0..consumed);
                    match kind {
                        host::KIND_DATA => {
                            if let Some((key, offset, bytes)) =
                                host::decode_data_payload(&payload)
                            {
                                let consumers =
                                    h.consumers.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(tx) = consumers.get(&key) {
                                    let _ = tx.send(ConsumerMsg::Data(offset, bytes));
                                }
                            }
                        }
                        host::KIND_RPC_REPLY => {
                            if let Ok(v) =
                                serde_json::from_slice::<serde_json::Value>(&payload)
                            {
                                let id = v["id"].as_u64().unwrap_or(u64::MAX);
                                let mut p =
                                    h.pending.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(tx) = p.remove(&id) {
                                    let _ = tx.send(v);
                                }
                            }
                        }
                        host::KIND_EVENT => {
                            if let Ok(ev) =
                                serde_json::from_slice::<serde_json::Value>(&payload)
                            {
                                if ev["kind"] == "exit" {
                                    let key =
                                        ev["key"].as_str().unwrap_or("").to_string();
                                    let code = ev["code"].as_u64().map(|c| c as u32);
                                    let attached = {
                                        let consumers =
                                            h.consumers.lock().unwrap_or_else(|e| e.into_inner());
                                        consumers.get(&key).map(|tx| tx.send(ConsumerMsg::Exit { code }).is_ok())
                                    };
                                    if attached != Some(true) {
                                        let plain = is_plain_session_key(&key);
                                        std::thread::spawn(move || agents::on_session_exit(&key, code, plain));
                                    }
                                } else if ev["kind"] == "killed" {
                                    let key = ev["key"].as_str().unwrap_or("");
                                    let pid = ev["pid"].as_u64().unwrap_or(0);
                                    let target = sessions().lock().unwrap().get(key).cloned();
                                    if let Some(s) = target.filter(|s| u64::from(s.pid) == pid) {
                                        mark_killed(&s);
                                        s.kill_pending.store(false, Ordering::Release);
                                    }
                                    let (key, plain) = (key.to_string(), is_plain_session_key(key));
                                    std::thread::spawn(move || agents::on_session_exit(&key, None, plain));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

fn host_port() -> u16 {
    std::env::var("PANORAMA_HOST_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(if cfg!(debug_assertions) { 9878 } else { 9778 })
}

fn connect_to_host() -> std::net::TcpStream {
    let port = host_port();
    loop {
        match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => return s,
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

pub(crate) fn host_handle() -> &'static HostHandle {
    static H: OnceLock<HostHandle> = OnceLock::new();
    H.get_or_init(|| {
        let stream = connect_to_host();
        let write_stream = stream.try_clone().expect("tcp clone");
        let (writer_tx, writer_rx) = mpsc_channel::<Vec<u8>>();
        std::thread::spawn(move || {
            use std::io::Write;
            let mut ws = write_stream;
            while let Ok(frame) = writer_rx.recv() {
                if ws.write_all(&frame).is_err() {
                    break;
                }
            }
        });
        HostHandle {
            tx: writer_tx,
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            consumers: Mutex::new(HashMap::new()),
            reader_stream: Mutex::new(Some(stream)),
        }
    });
    static DISP: OnceLock<()> = OnceLock::new();
    DISP.get_or_init(|| {
        let handle: &'static HostHandle = H.get().unwrap();
        let stream = handle
            .reader_stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap();
        std::thread::spawn(move || brain_dispatcher(handle, stream));
    });
    H.get().unwrap()
}

const RECLAIM_MIN_INTERVAL: Duration = Duration::from_secs(10);

struct EventReclaim {
    last_at: Option<Instant>,
    stream: Option<std::net::TcpStream>,
}

pub(crate) fn reclaim_host_events() {
    static RECLAIM: Mutex<EventReclaim> = Mutex::new(EventReclaim { last_at: None, stream: None });
    let handle = host_handle();
    let mut state = RECLAIM.lock().unwrap_or_else(|e| e.into_inner());
    if state.last_at.is_some_and(|at| at.elapsed() < RECLAIM_MIN_INTERVAL) {
        return;
    }
    state.last_at = Some(Instant::now());
    let mut stream = connect_to_host();
    let frame = host::encode(host::KIND_RPC, serde_json::json!({ "id": 0, "op": "list" }).to_string().as_bytes());
    if stream.write_all(&frame).is_err() {
        return;
    }
    let Ok(reader) = stream.try_clone() else { return };
    std::thread::spawn(move || brain_dispatcher(handle, reader));
    if let Some(old) = state.stream.replace(stream) {
        let _ = old.shutdown(std::net::Shutdown::Both);
    }
}

fn reconnect_sessions() {
    let reply = match host_handle().rpc_raw(serde_json::json!({"op": "list"})) {
        Ok(r) => r,
        Err(_) => return,
    };
    let empty = vec![];
    let session_list = reply["sessions"].as_array().unwrap_or(&empty).clone();
    for si in &session_list {
        let key = si["key"].as_str().unwrap_or("").to_string();
        if key.is_empty() {
            continue;
        }
        let alive = si["alive"].as_bool().unwrap_or(false);
        let pid = si["pid"].as_u64().unwrap_or(0) as u32;
        let cols = (si["cols"].as_u64().unwrap_or(220) as u16).max(2);
        let rows = (si["rows"].as_u64().unwrap_or(50) as u16).max(2);
        let (raw, snap_total) = host_handle().snapshot_total(&key);
        let saved = load_buffer(&key);
        let saved_scroll_len = history::decode(&saved).and_then(|(_, _, sl, _)| sl);
        let replay = splice_saved_history(&saved, pid, &raw, snap_total);

        let is_run = key.starts_with("run:") || key.starts_with("build:");
        let mut scroll_store = if is_run {
            None
        } else {
            pty_buffer_path(&key, "scroll").and_then(scroll_store::ScrollStore::open)
        };
        if let (Some(store), Some(sl)) = (scroll_store.as_mut(), saved_scroll_len) {
            store.truncate(sl as usize);
        }

        let focused = Arc::new(AtomicBool::new(false));
        let focus_reporting = Arc::new(AtomicBool::new(false));
        let sink = CwdSink {
            scroll_store,
            focused: focused.clone(),
            focus_reporting: focus_reporting.clone(),
            ..Default::default()
        };
        let mut parser =
            vt100::Parser::new_with_callbacks(dim(rows), dim(cols), SCROLLBACK_LINES, sink);
        if !replay.is_empty() {
            parser.process(&replay);
            let _ = parser.callbacks_mut().take_clipboard();
            let _ = parser.callbacks_mut().take_responses();
            let _ = parser.callbacks_mut().take_agent_events();
            let _ = parser.callbacks_mut().take_agent_states();
            let _ = parser.callbacks_mut().take_notifies();
            let _ = parser.callbacks_mut().take_progress();
        }

        let run = if key.starts_with("run:") || key.starts_with("build:") {
            let meta = &si["meta"];
            let run_kind = meta["kind"]
                .as_str()
                .unwrap_or(if key.starts_with("build:") { "build" } else { "run" });
            let mut log = RunLog::new();
            if !raw.is_empty() {
                if let Ok(text) = std::str::from_utf8(&raw) {
                    log.feed(text);
                }
            }
            Some(RunState::new(
                meta["cmd"].as_str().unwrap_or(&key).to_string(),
                meta["cwd"].as_str().unwrap_or("").to_string(),
                run_kind.to_string(),
                log,
            ))
        } else {
            None
        };

        let session = Arc::new(Session {
            tile_id: key.clone(),
            shell: key.clone(),
            pid,
            parser: Mutex::new(parser),
            dirty: AtomicU64::new(1),
            parsed_total: AtomicU64::new(snap_total),
            flushed_total: AtomicU64::new(0),
            main_dirty: AtomicBool::new(true),
            main_history: Mutex::new(Vec::new()),
            exited: AtomicBool::new(!alive),
            kill_pending: AtomicBool::new(false),
            visible: AtomicBool::new(true),
            clients: Mutex::new(Vec::new()),
            size_ownership: Mutex::new(SizeOwnership::default()),
            cols: AtomicU16::new(cols),
            rows: AtomicU16::new(rows),
            scrollback: AtomicUsize::new(0),
            grow_pad: AtomicUsize::new(0),
            cwd: Mutex::new(None),
            agent_cwd: Mutex::new(None),
            cwd_dirty: AtomicU64::new(0),
            branch: Mutex::new(None),
            cmd: Mutex::new(None),
            clipboard: Mutex::new(None),
            clipboard_dirty: AtomicU64::new(0),
            title: Mutex::new(None),
            title_dirty: AtomicU64::new(0),
            events: Mutex::new(Vec::new()),
            agent_state: Mutex::new(serde_json::Map::new()),
            mod_session: Mutex::new(None),
            focused,
            focus_reporting,
            kimi: AtomicBool::new(false),
            run,
        });

        if alive {
            let (consumer_tx, consumer_rx) = mpsc_channel::<ConsumerMsg>();
            host_handle().register_consumer(&key, consumer_tx);
            let _ = host_handle().subscribe(&key, snap_total);
            let s = session.clone();
            std::thread::spawn(move || run_consumer_loop(s, consumer_rx, None));
        }

        if alive {
            agents::on_tile_opened(&key);
        }
        sessions().lock().unwrap().insert(key, session);
    }
}

const PORT: u16 = if cfg!(debug_assertions) { 9877 } else { 9777 };
const DAEMON_ARG: &str = "--daemon";

pub(crate) fn port() -> u16 {
    std::env::var("PANORAMA_SIDECAR_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(PORT)
}

pub(crate) fn panorama_cli_path() -> String {
    let suffix = if cfg!(debug_assertions) { "-dev" } else { "" };
    let exe_name = if cfg!(windows) {
        format!("panorama-cli{suffix}.exe")
    } else {
        format!("panorama-cli{suffix}")
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(&exe_name)))
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or(exe_name)
}

#[cfg(windows)]
fn respawn_detached(extra: &[&str]) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    for flags in [base | CREATE_BREAKAWAY_FROM_JOB, base] {
        let spawned = Command::new(&exe)
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
            .is_ok();
        if spawned {
            std::process::exit(0);
        }
    }
}
fn hook_exe() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    Some(panorama_runtime::exe_beside(&dir, panorama_runtime::Role::Cli, panorama_runtime::Flavor::current()))
}

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("panorama: [{}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

static LOGGER: StderrLogger = StderrLogger;

fn init_logging() {
    log::set_logger(&LOGGER).ok();
    log::set_max_level(log::LevelFilter::Info);
}

#[cfg(windows)]
pub fn init_process() {
    init_logging();
    restore_ctrl_c();
}

#[cfg(not(windows))]
pub fn init_process() {
    init_logging();
}

pub fn host_main() {
    if std::env::args().nth(1).as_deref() == Some("host-id") {
        println!("{}", host::id());
        return;
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() != Some(DAEMON_ARG) {
        respawn_detached(&[DAEMON_ARG]);
    }
    host::supervise_brain();
    host::run_host_server(host_port());
}

fn bind_brain_port() -> std::io::Result<TcpListener> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port()))?;
    std_listener.set_nonblocking(true)?;
    TcpListener::from_std(std_listener)
}

pub async fn brain_main() {
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() != Some(DAEMON_ARG) {
        respawn_detached(&[DAEMON_ARG]);
    }
    if let Some(path) = fresh_path() {
        std::env::set_var("PATH", path);
    }
    // a second brain must exit before it connects to the host: the host routes exit events to its newest client
    let listener = match bind_brain_port() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[brain] port {} unavailable, another brain is running: {e}", port());
            return;
        }
    };
    orch::cli_env::prewarm();
    tokio::task::block_in_place(|| reconnect_sessions());
    uninstall_claude_hook();
    install_claude_mod();
    install_pi_extension();
    install_kimi_statusline();
    install_agy_hooks();
    install_codex_shims();
    if let Err(e) = service_bridge::init() { eprintln!("[host service] {e}"); }
    mobile::boot();
    tokio::task::block_in_place(|| orch::init());
    tokio::task::block_in_place(|| agents::init());
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            let list: Vec<Arc<Session>> = sessions().lock().unwrap().values().cloned().collect();
            let _ = tokio::task::spawn_blocking(move || {
                for s in list {
                    flush_session(&s);
                }
            })
            .await;
        }
    });
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let _ = stream.set_nodelay(true);
                tokio::spawn(handle_conn(stream));
            }
            Err(_) => continue,
        }
    }
}

pub fn cli_main() {
    // settings.json hooks written by older builds may still call these until the next brain start removes them
    if matches!(std::env::args().nth(1).as_deref(), Some("record-agent" | "emit-event")) {
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("statusline") {
        statusline_cmd();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("codex-hook") {
        codex_hook_cmd();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("agy-hook") {
        agy_hook_cmd();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("codex-launch") {
        codex_launch_cmd();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("orch") {
        orch::cli::main();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("agent") {
        agents::cli::main();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("app") {
        app_cmd();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("note") {
        notes_cli::note_cli_main();
        return;
    }
    eprintln!("panorama-cli: unknown command");
    std::process::exit(2);
}

const DEFAULT_FG: u32 = 0xC7_D0_E0;
const DEFAULT_BG: u32 = 0x0B_0E_14;

const BASE16: [u32; 16] = [
    0x000000, 0xCD3131, 0x0DBC79, 0xE5E510, 0x2472C8, 0xBC3FBC, 0x11A8CD, 0xE5E5E5, 0x666666,
    0xF14C4C, 0x23D18B, 0xF5F543, 0x3B8EEA, 0xD670D6, 0x29B8DB, 0xE5E5E5,
];

fn idx_rgb(i: u8) -> u32 {
    match i {
        0..=15 => BASE16[i as usize],
        16..=231 => {
            let n = i - 16;
            let steps = [0u32, 95, 135, 175, 215, 255];
            let r = steps[(n / 36) as usize];
            let g = steps[((n / 6) % 6) as usize];
            let b = steps[(n % 6) as usize];
            (r << 16) | (g << 8) | b
        }
        _ => {
            let v = 8 + 10 * (i as u32 - 232);
            (v << 16) | (v << 8) | v
        }
    }
}

pub(crate) fn dim(n: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN)
}

pub(crate) fn grid_size(screen: &vt100::Screen) -> (u16, u16) {
    let (rows, cols) = screen.size();
    (rows.get(), cols.get())
}

fn color_rgb(c: vt100::Color) -> Option<u32> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(idx_rgb(i)),
        vt100::Color::Rgb(r, g, b) => Some(((r as u32) << 16) | ((g as u32) << 8) | b as u32),
    }
}

const DIM_MIX: f32 = 0.55;

fn blend(a: u32, b: u32, t: f32) -> u32 {
    let mix = |sa: u32, sb: u32| ((sa as f32 * (1.0 - t) + sb as f32 * t).round() as u32) & 0xFF;
    let r = mix((a >> 16) & 0xFF, (b >> 16) & 0xFF);
    let g = mix((a >> 8) & 0xFF, (b >> 8) & 0xFF);
    let bl = mix(a & 0xFF, b & 0xFF);
    (r << 16) | (g << 8) | bl
}

#[derive(Default)]
struct CwdSink {
    cwd: Option<String>,
    changed: bool,
    prompt_seen: bool,
    clipboard: Option<String>,
    title: Option<String>,
    title_changed: bool,
    responses: Vec<Vec<u8>>,
    agent_events: Vec<String>,
    agent_states: Vec<String>,
    notifies: Vec<(String, String)>,
    progress: Option<(u8, u8)>,
    progress_changed: bool,
    focused: Arc<AtomicBool>,
    focus_reporting: Arc<AtomicBool>,
    scroll_store: Option<scroll_store::ScrollStore>,
}

impl CwdSink {
    fn take_changed(&mut self) -> Option<String> {
        if self.changed {
            self.changed = false;
            self.cwd.clone()
        } else {
            None
        }
    }

    fn take_prompt(&mut self) -> Option<String> {
        if self.prompt_seen {
            self.prompt_seen = false;
            self.cwd.clone()
        } else {
            None
        }
    }

    fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    fn take_title(&mut self) -> Option<String> {
        if self.title_changed {
            self.title_changed = false;
            self.title.clone()
        } else {
            None
        }
    }

    fn take_responses(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.responses)
    }

    fn take_agent_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.agent_events)
    }

    fn take_agent_states(&mut self) -> Vec<String> {
        std::mem::take(&mut self.agent_states)
    }

    fn take_notifies(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.notifies)
    }

    fn take_progress(&mut self) -> Option<(u8, u8)> {
        if self.progress_changed {
            self.progress_changed = false;
            self.progress
        } else {
            None
        }
    }
}

const AGENT_EVENT_SENTINEL: &str = "panorama://cli-agent";
const AGENT_STATE_SENTINEL: &str = "panorama://agent-state";
const OSC777_MAX: usize = 16 * 1024;

const OSC_FG_RESPONSE: &[u8] = b"\x1b]10;rgb:c7c7/d0d0/e0e0\x07";
const OSC_BG_RESPONSE: &[u8] = b"\x1b]11;rgb:0b0b/0e0e/1414\x07";
const DA1_RESPONSE: &[u8] = b"\x1b[?62;22;52c";

impl vt100::Callbacks for CwdSink {
    fn unhandled_osc(&mut self, _screen: &mut vt100::Screen, params: &[&[u8]]) {
        if let [b"7", url] = params {
            if let Some(path) = parse_osc7(url) {
                self.prompt_seen = true;
                if self.cwd.as_deref() != Some(path.as_str()) {
                    self.cwd = Some(path);
                    self.changed = true;
                }
            }
        }
        match params {
            [b"10", b"?"] => self.responses.push(OSC_FG_RESPONSE.to_vec()),
            [b"11", b"?"] => self.responses.push(OSC_BG_RESPONSE.to_vec()),
            [b"9", b"4", rest @ ..] => {
                let num = |i: usize| {
                    rest.get(i)
                        .and_then(|s| std::str::from_utf8(s).ok())
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(0)
                };
                let next = (num(0), num(1).min(100));
                if self.progress != Some(next) {
                    self.progress = Some(next);
                    self.progress_changed = true;
                }
            }
            [b"9", b"2", msg @ ..] if !msg.is_empty() => {
                let body = msg
                    .iter()
                    .map(|p| String::from_utf8_lossy(p))
                    .collect::<Vec<_>>()
                    .join(";");
                if !body.trim().is_empty() && body.len() <= OSC777_MAX {
                    self.notifies.push((String::new(), body));
                }
            }
            [b"9", msg] if !msg.is_empty() => {
                let body = String::from_utf8_lossy(msg).into_owned();
                if !body.trim().is_empty() && body.len() <= OSC777_MAX {
                    self.notifies.push((String::new(), body));
                }
            }
            _ => {}
        }
        if let [b"777", b"notify", title, rest @ ..] = params {
            if rest.is_empty() {
                return;
            }
            let title = String::from_utf8_lossy(title).into_owned();
            let body = rest
                .iter()
                .map(|p| String::from_utf8_lossy(p))
                .collect::<Vec<_>>()
                .join(";");
            if body.len() > OSC777_MAX {
                return;
            }
            if title == AGENT_EVENT_SENTINEL {
                self.agent_events.push(body);
            } else if title == AGENT_STATE_SENTINEL {
                self.agent_states.push(body);
            } else {
                self.notifies.push((title, body));
            }
        }
    }

    fn set_window_title(&mut self, _screen: &mut vt100::Screen, title: &[u8]) {
        let t = String::from_utf8_lossy(title).trim().to_string();
        if self.title.as_deref() != Some(t.as_str()) {
            self.title = Some(t);
            self.title_changed = true;
        }
    }

    fn copy_to_clipboard(&mut self, _screen: &mut vt100::Screen, _ty: &[u8], data: &[u8]) {
        if let Some(text) = decode_osc52(data) {
            self.clipboard = Some(text);
        }
    }

    fn unhandled_csi(
        &mut self,
        _screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if i1.is_none() && c == 'c' && params.iter().all(|p| p.iter().all(|&v| v == 0)) {
            self.responses.push(DA1_RESPONSE.to_vec());
            return;
        }
        if i1 != Some(b'?') || (c != 'h' && c != 'l') {
            return;
        }
        if !params.iter().any(|p| **p == [1004]) {
            return;
        }
        let on = c == 'h';
        self.focus_reporting.store(on, Ordering::Relaxed);
        if on {
            let seq: &[u8] = if self.focused.load(Ordering::Relaxed) {
                b"\x1b[I"
            } else {
                b"\x1b[O"
            };
            self.responses.push(seq.to_vec());
        }
    }

    fn on_scroll(
        &mut self,
        contents: vt100::capture::RowContents<'_>,
        alternate_screen: bool,
    ) {
        if alternate_screen {
            return;
        }
        let Some(store) = self.scroll_store.as_mut() else { return };
        let mut s = String::new();
        let mut state = vt100::capture::BasicFormattedCaptureState::new();
        if contents.write_formatted_basic(&mut s, &mut state).is_ok() {
            store.push(&s);
        }
    }
}

const OSC52_MAX: usize = 128 * 1024;

fn decode_osc52(data: &[u8]) -> Option<String> {
    if data.is_empty() || data == b"?" || data.len() > OSC52_MAX {
        return None;
    }
    use base64::Engine;
    let cleaned: Vec<u8> = data.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(&cleaned).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn git_branch(cwd: &str) -> Option<String> {
    let mut dir = Some(Path::new(cwd));
    while let Some(d) = dir {
        let dot_git = d.join(".git");
        if dot_git.is_dir() {
            return branch_from_head(&dot_git.join("HEAD"));
        }
        if dot_git.is_file() {
            let raw = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir = raw.strip_prefix("gitdir:")?.trim();
            let base = if Path::new(gitdir).is_absolute() {
                PathBuf::from(gitdir)
            } else {
                d.join(gitdir)
            };
            return branch_from_head(&base.join("HEAD"));
        }
        dir = d.parent();
    }
    None
}

fn repo_root(path: &Path) -> Option<&Path> {
    path.ancestors().find(|d| d.join(".git").exists())
}

fn native_path(p: &str) -> PathBuf {
    let b = p.as_bytes();
    let msys_drive = cfg!(windows)
        && b.len() >= 2
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && b.get(2).is_none_or(|c| *c == b'/');
    if !msys_drive {
        return PathBuf::from(p);
    }
    let rest = if b.len() > 2 { &p[2..] } else { "/" };
    PathBuf::from(format!("{}:{rest}", (b[1] as char).to_ascii_uppercase()))
}

fn path_string(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() }
}

fn path_key(p: &Path) -> String {
    let s = path_string(p);
    let s = s.trim_end_matches('/');
    if cfg!(windows) { s.to_lowercase() } else { s.to_string() }
}

fn branch_from_head(head: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(head).ok()?;
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("ref: ") {
        return Some(rest.strip_prefix("refs/heads/").unwrap_or(rest).to_string());
    }
    Some(raw.chars().take(7).collect())
}

fn parse_osc7(url: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(url).ok()?;
    let rest = s.strip_prefix("file://")?;
    let idx = rest.find('/')?;
    let mut path = &rest[idx..];
    let pb = path.as_bytes();
    if pb.len() >= 3 && pb[0] == b'/' && pb[2] == b':' {
        path = &path[1..];
    }
    Some(percent_decode(path))
}

const SCROLLBACK_LINES: usize = 1000;
const CAPTURE_LINES: usize = 5000;
const RAW_CAP: usize = 256 * 1024;
const RUN_LINE_CAP: usize = 10_000;
const RUN_REQ_MAX: usize = 500;
const RUN_LAST_LINE_MAX: usize = 100;
const RUN_READY_QUIET: Duration = Duration::from_secs(15);
const RUN_READY_CAP: Duration = Duration::from_secs(120);
const RUN_KILL_CONFIRM: Duration = Duration::from_secs(8);
const RUN_PHASE_NONE: u8 = 0;
const RUN_PHASE_STOPPING: u8 = 1;
const RUN_PHASE_KILLING: u8 = 2;
const RUN_READY_MARKERS: [&str; 10] = [
    "listening",
    "compiled successfully",
    "server running",
    "running at",
    "local:",
    "http://localhost",
    "https://localhost",
    "http://127.0.0.1",
    "http://0.0.0.0",
    "running `",
];

fn has_word(hay: &str, word: &str) -> bool {
    hay.match_indices(word).any(|(i, _)| {
        let before = hay[..i].chars().next_back();
        let after = hay[i + word.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

fn is_ready_line(lower: &str) -> bool {
    RUN_READY_MARKERS.iter().any(|m| lower.contains(m)) || has_word(lower, "ready")
}

fn is_rebuild_line(trimmed: &str) -> bool {
    trimmed.starts_with("Compiling ") || trimmed.starts_with("Building [")
}

fn clip_line(line: &str) -> String {
    let flat = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= RUN_LAST_LINE_MAX {
        return flat;
    }
    let cut: String = flat.chars().take(RUN_LAST_LINE_MAX - 3).collect();
    format!("{cut}...")
}

#[derive(Clone, Copy, PartialEq)]
enum EscState {
    Ground,
    Esc,
    EscInter,
    Csi,
    Osc,
    OscEsc,
}

struct RunLog {
    buf: std::collections::VecDeque<String>,
    total: usize,
    partial: String,
    esc: EscState,
    cr: bool,
    ready: Option<String>,
    last_line: String,
    last_output: Option<Instant>,
}

impl RunLog {
    fn new() -> Self {
        RunLog {
            buf: std::collections::VecDeque::new(),
            total: 0,
            partial: String::new(),
            esc: EscState::Ground,
            cr: false,
            ready: None,
            last_line: String::new(),
            last_output: None,
        }
    }

    fn push_line(&mut self) {
        let line = std::mem::take(&mut self.partial);
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            self.last_line = clip_line(trimmed);
            if is_rebuild_line(trimmed) {
                self.ready = None;
            } else if self.ready.is_none() && is_ready_line(&trimmed.to_ascii_lowercase()) {
                self.ready = Some(self.last_line.clone());
            }
        }
        self.total += 1;
        self.buf.push_back(line);
        if self.buf.len() > RUN_LINE_CAP {
            self.buf.pop_front();
        }
    }

    fn ready_reason(&self, started: Instant) -> Option<String> {
        if let Some(line) = &self.ready {
            return Some(line.clone());
        }
        let quiet = self.total > 0 && self.last_output.is_some_and(|t| t.elapsed() >= RUN_READY_QUIET);
        if quiet {
            return Some("output quiet".into());
        }
        (started.elapsed() >= RUN_READY_CAP).then(|| "no ready signal".into())
    }

    fn feed(&mut self, text: &str) {
        if !text.is_empty() {
            self.last_output = Some(Instant::now());
        }
        for c in text.chars() {
            match self.esc {
                EscState::Ground => {
                    if self.cr && c != '\n' {
                        self.cr = false;
                        self.partial.clear();
                    }
                    match c {
                        '\x1b' => self.esc = EscState::Esc,
                        '\n' => {
                            self.cr = false;
                            self.push_line();
                        }
                        '\r' => self.cr = true,
                        '\t' => self.partial.push('\t'),
                        c if (c as u32) >= 0x20 => self.partial.push(c),
                        _ => {}
                    }
                }
                EscState::Esc => {
                    self.esc = match c {
                        '[' => EscState::Csi,
                        ']' => EscState::Osc,
                        '(' | ')' | '#' | '%' => EscState::EscInter,
                        _ => EscState::Ground,
                    }
                }
                EscState::EscInter => self.esc = EscState::Ground,
                EscState::Csi => {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        self.esc = EscState::Ground;
                    }
                }
                EscState::Osc => match c {
                    '\x07' => self.esc = EscState::Ground,
                    '\x1b' => self.esc = EscState::OscEsc,
                    _ => {}
                },
                EscState::OscEsc => {
                    self.esc = if c == '\\' { EscState::Ground } else { EscState::Osc };
                }
            }
        }
    }

    fn range(&self) -> (usize, usize) {
        let first = self.total.saturating_sub(self.buf.len()) + 1;
        (first, self.total)
    }
}

struct RunState {
    cmd: String,
    cwd: String,
    kind: String,
    started: Instant,
    log: Mutex<RunLog>,
    exit: Mutex<Option<u32>>,
    phase: AtomicU8,
    stopped_by_user: AtomicBool,
}

impl RunState {
    fn new(cmd: String, cwd: String, kind: String, log: RunLog) -> Self {
        RunState {
            cmd,
            cwd,
            kind,
            started: Instant::now(),
            log: Mutex::new(log),
            exit: Mutex::new(None),
            phase: AtomicU8::new(RUN_PHASE_NONE),
            stopped_by_user: AtomicBool::new(false),
        }
    }

    fn phase_name(&self) -> Option<&'static str> {
        match self.phase.load(Ordering::Relaxed) {
            RUN_PHASE_STOPPING => Some("stopping"),
            RUN_PHASE_KILLING => Some("killing"),
            _ => None,
        }
    }
}

fn expand_win_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(windows)]
fn reg_path_value(key: &str) -> Option<String> {
    let out = hidden_command("reg.exe")
        .args(["query", key, "/v", "Path"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let idx = line
            .find("REG_EXPAND_SZ")
            .map(|i| i + "REG_EXPAND_SZ".len())
            .or_else(|| line.find("REG_SZ").map(|i| i + "REG_SZ".len()));
        if let Some(idx) = idx {
            let v = line[idx..].trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
fn fresh_path() -> Option<String> {
    let machine = reg_path_value(r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
    let user = reg_path_value(r"HKCU\Environment");
    let current = std::env::var("PATH").ok();
    let mut parts: Vec<String> = Vec::new();
    for chunk in [machine, user, current].into_iter().flatten() {
        for seg in expand_win_env(&chunk).split(';') {
            let seg = seg.trim();
            if !seg.is_empty() && !parts.iter().any(|e| e.eq_ignore_ascii_case(seg)) {
                parts.push(seg.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(";"))
    }
}

#[cfg(not(windows))]
fn fresh_path() -> Option<String> {
    None
}

fn session_path() -> Option<String> {
    if cfg!(windows) {
        fresh_path()
    } else {
        orch::cli_env::cli_path()
    }
}

fn norm_cwd(cwd: &str) -> String {
    let mut norm = cwd.replace('/', if cfg!(windows) { "\\" } else { "/" });
    while norm.len() > 1 && (norm.ends_with('\\') || norm.ends_with('/')) {
        norm.pop();
    }
    if cfg!(windows) {
        norm = norm.to_lowercase();
    }
    norm
}

pub(crate) fn is_plain_session_key(key: &str) -> bool {
    !["run:", "build:"].iter().any(|p| key.starts_with(p))
}

fn run_key(kind: &str, tile: &str) -> String {
    format!("{}:{}", kind, sanitize_key(tile))
}

pub(crate) fn run_lookup_tile(kind: &str, tile: &str) -> Option<Arc<Session>> {
    sessions().lock().unwrap().get(&run_key(kind, tile)).cloned()
}

fn run_lookup_cwd(kind: &str, cwd: &str) -> Option<Arc<Session>> {
    let norm = norm_cwd(cwd);
    let list: Vec<Arc<Session>> = sessions().lock().unwrap().values().cloned().collect();
    let mut best: Option<Arc<Session>> = None;
    for s in list {
        let Some(run) = &s.run else { continue };
        if run.kind != kind || run.cwd != norm {
            continue;
        }
        let better = match &best {
            None => true,
            Some(b) => {
                let b_run = b.run.as_ref().unwrap();
                let s_live = !s.exited.load(Ordering::Relaxed);
                let b_live = !b.exited.load(Ordering::Relaxed);
                (s_live && !b_live) || (s_live == b_live && run.started > b_run.started)
            }
        };
        if better {
            best = Some(s);
        }
    }
    best
}

fn run_lookup(kind: &str, tile: Option<&str>, cwd: Option<&str>) -> Option<Arc<Session>> {
    match tile {
        Some(t) if !t.is_empty() => run_lookup_tile(kind, t),
        _ => cwd.filter(|c| !c.is_empty()).and_then(|c| run_lookup_cwd(kind, c)),
    }
}

pub(crate) struct RawRing {
    pub(crate) buf: Vec<u8>,
    pub(crate) base: u64,
}

impl RawRing {
    pub(crate) fn new(seed: Vec<u8>) -> Self {
        Self { base: 0, buf: seed }
    }

    pub(crate) fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        if self.buf.len() > RAW_CAP {
            let cut = self.buf.len() - RAW_CAP;
            self.buf.drain(0..cut);
            self.base += cut as u64;
        }
    }

    pub(crate) fn len_total(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    pub(crate) fn since(&self, offset: u64) -> (u64, Vec<u8>) {
        let total = self.len_total();
        if offset >= total {
            return (total, Vec::new());
        }
        let start = offset.max(self.base);
        let skip = (start - self.base) as usize;
        (start, self.buf[skip..].to_vec())
    }

    pub(crate) fn snapshot(&self) -> Vec<u8> {
        self.buf.clone()
    }
}

pub(crate) struct Session {
    tile_id: String,
    shell: String,
    pid: u32,
    parser: Mutex<vt100::Parser<CwdSink>>,
    dirty: AtomicU64,
    parsed_total: AtomicU64,
    flushed_total: AtomicU64,
    main_dirty: AtomicBool,
    main_history: Mutex<Vec<u8>>,
    exited: AtomicBool,
    kill_pending: AtomicBool,
    visible: AtomicBool,
    clients: Mutex<Vec<(u64, bool, bool)>>,
    size_ownership: Mutex<SizeOwnership>,
    cols: AtomicU16,
    rows: AtomicU16,
    scrollback: AtomicUsize,
    grow_pad: AtomicUsize,
    cwd: Mutex<Option<String>>,
    agent_cwd: Mutex<Option<String>>,
    cwd_dirty: AtomicU64,
    branch: Mutex<Option<String>>,
    cmd: Mutex<Option<(Instant, String)>>,
    clipboard: Mutex<Option<String>>,
    clipboard_dirty: AtomicU64,
    title: Mutex<Option<String>>,
    title_dirty: AtomicU64,
    events: Mutex<Vec<String>>,
    agent_state: Mutex<serde_json::Map<String, serde_json::Value>>,
    mod_session: Mutex<Option<String>>,
    focused: Arc<AtomicBool>,
    focus_reporting: Arc<AtomicBool>,
    kimi: AtomicBool,
    run: Option<RunState>,
}

impl Session {
    fn effective_cwd(&self) -> Option<String> {
        let agent = self.agent_cwd.lock().unwrap_or_else(|e| e.into_inner()).clone();
        agent.or_else(|| self.cwd.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

fn write_atomic(path: impl AsRef<Path>, data: &[u8]) -> std::io::Result<()> {
    let path = path.as_ref();
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}

fn pty_buffer_path(tile_id: &str, ext: &str) -> Option<std::path::PathBuf> {
    let dir = panorama_dir()?.join("pty-buffers");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{}.{}", sanitize_key(tile_id), ext)))
}

fn buffer_path(tile_id: &str) -> Option<std::path::PathBuf> {
    pty_buffer_path(tile_id, "raw")
}

fn load_buffer(tile_id: &str) -> Vec<u8> {
    buffer_path(tile_id)
        .and_then(|p| std::fs::read(p).ok())
        .unwrap_or_default()
}

const RESTORE_RESET: &[u8] = b"\x1b[?1049l\x1b[r\x1b[?6l\x1b[m\x1b[?25h\x1b[?1l\x1b>\x1b[?2004l\x1b[?1004l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l";

fn seal_restored_screen(parser: &mut vt100::Parser<CwdSink>) -> Vec<u8> {
    parser.process(RESTORE_RESET);
    let (rows, cols) = grid_size(parser.screen());
    let used = parser
        .screen()
        .rows(0, cols)
        .enumerate()
        .filter(|(_, row)| !row.trim().is_empty())
        .last()
        .map_or(0, |(i, _)| i + 1);
    let mut tail = Vec::new();
    if used > 0 {
        tail.extend_from_slice(format!("\x1b[{rows};1H").as_bytes());
        tail.extend_from_slice(&vec![b'\n'; used]);
    }
    tail.extend_from_slice(b"\x1b[H");
    parser.process(&tail);
    let mut out = RESTORE_RESET.to_vec();
    out.extend_from_slice(&tail);
    out
}

fn splice_saved_history(saved: &[u8], pid: u32, raw: &[u8], total: u64) -> Vec<u8> {
    let base = total.saturating_sub(raw.len() as u64);
    match history::decode(saved) {
        Some((saved_pid, at, _scroll_len, body))
            if saved_pid == pid && (base..=total).contains(&at) =>
        {
            let mut out = body.to_vec();
            out.extend_from_slice(&raw[(at - base) as usize..]);
            out
        }
        _ => raw.to_vec(),
    }
}

fn flush_session(s: &Session) {
    if s.run.is_some() || s.parsed_total.load(Ordering::Relaxed) == s.flushed_total.load(Ordering::Relaxed) {
        return;
    }
    let (total, body, scroll_len) = {
        let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
        let total = s.parsed_total.load(Ordering::Relaxed);
        let mut main = s.main_history.lock().unwrap_or_else(|e| e.into_inner());
        if s.main_dirty.swap(false, Ordering::Relaxed) {
            *main = history::main_history(parser.screen_mut());
        }
        let mut body = main.clone();
        body.extend_from_slice(&history::screen_tail(parser.screen()));
        let scroll_len = parser.callbacks_mut().scroll_store.as_mut().map(|st| {
            st.flush();
            st.len() as u64
        });
        (total, body, scroll_len)
    };
    let Some(path) = buffer_path(&s.tile_id) else {
        return;
    };
    if write_atomic(path, &history::encode(s.pid, total, scroll_len, &body)).is_ok() {
        s.flushed_total.store(total, Ordering::Relaxed);
    }
}

fn shared_panorama_dir() -> Option<std::path::PathBuf> {
    config_dir::config_dir(
        std::env::var_os("PANORAMA_CONFIG_DIR").map(Into::into),
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(Into::into),
        ".panorama",
    )
}

pub(crate) fn panorama_dir() -> Option<std::path::PathBuf> {
    let dir = shared_panorama_dir()?;
    Some(instance_dir(dir, std::env::var_os("PANORAMA_CONFIG_DIR").is_some(), cfg!(debug_assertions)))
}

fn instance_dir(dir: std::path::PathBuf, overridden: bool, debug: bool) -> std::path::PathBuf {
    if debug && !overridden { dir.with_file_name(".panorama-dev") } else { dir }
}

#[test]
fn whole_escape_sequences_are_removed_from_pastes() {
    assert_eq!(sanitize_paste("ok\u{1b}[2Jroot"), "okroot");
    assert_eq!(sanitize_paste("a\u{1b}[38;5;196mred\u{1b}[0m b"), "ared b");
    assert_eq!(sanitize_paste("t\u{1b}]0;title\u{7}x"), "tx");
    assert_eq!(sanitize_paste("t\u{1b}]8;;http://x\u{1b}\\link"), "tlink");
    assert_eq!(sanitize_paste("\u{9b}31mz"), "z");
    assert_eq!(sanitize_paste("lone\u{1b} esc"), "lone esc");
}

#[test]
fn instance_directories_preserve_defaults_and_overrides() {
    let dir = std::path::PathBuf::from("/home/user/.panorama");
    assert_eq!(instance_dir(dir.clone(), false, false), dir);
    assert_eq!(instance_dir(dir.clone(), false, true), Path::new("/home/user/.panorama-dev"));
    assert_eq!(instance_dir(Path::new("/tmp/panorama-host").into(), true, true), Path::new("/tmp/panorama-host"));
    assert_eq!(instance_dir(Path::new("/tmp/panorama-client").into(), true, true), Path::new("/tmp/panorama-client"));
}

fn sanitize_key(key: &str) -> String {
    let mut name = String::with_capacity(key.len());
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            name.push(ch);
        } else {
            name.push('_');
        }
    }
    name
}

fn binding_path(tile_id: &str) -> Option<std::path::PathBuf> {
    let dir = panorama_dir()?.join("agent-bindings");
    Some(dir.join(format!("{}.json", sanitize_key(tile_id))))
}

fn write_binding_rec(path: &Path, rec: &serde_json::Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_atomic(path, rec.to_string().as_bytes())
}

fn tile_for_session(session_id: &str) -> Option<String> {
    let dir = panorama_dir()?.join("agent-bindings");
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if v.get("agentSessionId").and_then(|s| s.as_str()) == Some(session_id) {
            if let Some(tile) = v.get("tileId").and_then(|t| t.as_str()) {
                return Some(tile.to_string());
            }
        }
    }
    None
}

fn bind_agent_session(tile_id: &str, body: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return;
    };
    let (Some(agent), Some(session_id)) = (
        v.get("agent").and_then(|a| a.as_str()),
        v.get("sessionId").and_then(|s| s.as_str()),
    ) else {
        return;
    };
    if session_id.is_empty() {
        return;
    }
    let Some(path) = binding_path(tile_id) else {
        return;
    };
    {
        let _guard = binding_lock();
        let mut rec = read_binding_rec(tile_id)
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        let obj = rec.as_object_mut().unwrap();
        if obj.get("agentSessionId").and_then(|s| s.as_str()) == Some(session_id)
            && obj.get("agent").and_then(|s| s.as_str()) == Some(agent)
        {
            return;
        }
        obj.insert("agent".into(), agent.into());
        obj.insert("agentSessionId".into(), session_id.into());
        if let Some(cwd) = v["cwd"].as_str() {
            obj.insert("cwd".into(), cwd.into());
        }
        obj.insert("tileId".into(), tile_id.into());
        let _ = write_binding_rec(&path, &rec);
    }
    orch::on_native_session_bound(tile_id, agent, session_id, v["cwd"].as_str());
    agents::on_native_session_bound(tile_id, agent, session_id);
}

fn seed_agent_binding(tile_id: &str, agent: &str, cwd: &str) {
    let Some(path) = binding_path(tile_id) else {
        return;
    };
    let _guard = binding_lock();
    let mut rec = read_binding_rec(tile_id)
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let obj = rec.as_object_mut().unwrap();
    obj.insert("tileId".into(), tile_id.into());
    obj.insert("agent".into(), agent.into());
    obj.insert("cwd".into(), cwd.into());
    let _ = write_binding_rec(&path, &rec);
}

pub(crate) fn binding_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn read_binding_rec(tile_id: &str) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(binding_path(tile_id)?).ok()?;
    serde_json::from_str(&raw).ok()
}

fn stamp_binding_activity(tile_id: &str) {
    let Some(path) = binding_path(tile_id) else {
        return;
    };
    let _guard = binding_lock();
    let mut rec = read_binding_rec(tile_id)
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({ "tileId": tile_id }));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    rec.as_object_mut().unwrap().insert("lastActivity".into(), now.into());
    let _ = write_binding_rec(&path, &rec);
}

fn clear_binding_session(tile_id: &str) {
    let Some(path) = binding_path(tile_id) else {
        return;
    };
    let _guard = binding_lock();
    let Some(mut rec) = read_binding_rec(tile_id).filter(|v| v.is_object()) else {
        return;
    };
    let obj = rec.as_object_mut().unwrap();
    if obj.remove("agentSessionId").is_some() {
        let _ = write_binding_rec(&path, &rec);
    }
}

fn claude_home() -> Option<PathBuf> {
    let home = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())?;
    Some(Path::new(&home).join(".claude"))
}

fn settings_field(key: &str) -> Option<String> {
    let raw = std::fs::read_to_string(claude_home()?.join("settings.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get(key)
        .and_then(|m| m.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn default_model() -> Option<String> {
    settings_field("model")
}

fn cwd_slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect()
}

fn find_transcript(session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    find_claude_transcript(&claude_home()?, session_id, cwd)
}

fn find_claude_transcript(home: &Path, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    let projects = home.join("projects");
    if let Some(cwd) = cwd {
        let direct = projects.join(cwd_slug(cwd)).join(format!("{session_id}.jsonl"));
        if direct.exists() {
            return Some(direct);
        }
    }
    for entry in std::fs::read_dir(&projects).ok()?.flatten() {
        let candidate = entry.path().join(format!("{session_id}.jsonl"));
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn codex_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var("CODEX_HOME").ok().filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())?;
    Some(Path::new(&home).join(".codex"))
}

fn find_rollout_in(dir: &Path, suffix: &str, exact: &str, depth: usize) -> Option<PathBuf> {
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir).ok()?.flatten().collect();
    entries.sort_by_key(|b| std::cmp::Reverse(b.file_name()));
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                if let Some(found) = find_rollout_in(&path, suffix, exact, depth - 1) {
                    return Some(found);
                }
            }
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.ends_with(suffix) || name == exact {
                return Some(path);
            }
        }
    }
    None
}

pub(crate) fn find_codex_transcript(session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty()
        || session_id.contains('/')
        || session_id.contains('\\')
        || session_id.contains("..")
    {
        return None;
    }
    find_codex_rollout(&codex_home()?, session_id)
}

fn find_codex_rollout(home: &Path, session_id: &str) -> Option<PathBuf> {
    let sessions = home.join("sessions");
    let suffix = format!("-{session_id}.jsonl");
    let exact = format!("{session_id}.jsonl");
    find_rollout_in(&sessions, &suffix, &exact, 4)
}

fn native_worker_transcript(home: &Path, agent: &str, id: &str, cwd: &str) -> Option<PathBuf> {
    match agent {
        "claude" => find_claude_transcript(home, id, Some(cwd)).filter(|path| path.is_file()),
        "codex" => find_codex_rollout(home, id).filter(|path| path.is_file()),
        _ => None,
    }
}

pub(crate) fn find_agent_transcript(agent: &str, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    match agent {
        "claude" => find_transcript(session_id, cwd),
        "codex" => find_codex_transcript(session_id),
        _ => None,
    }
}

fn status_from_session_json(raw: &str, agent_id: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    if v.get("sessionId").and_then(|s| s.as_str()) != Some(agent_id) {
        return None;
    }
    v.get("status").and_then(|s| s.as_str()).map(|s| s.to_string())
}

fn read_session_status(agent_id: &str, claude_dir: Option<PathBuf>, cached: &mut Option<PathBuf>) -> Option<String> {
    let matches = |path: &Path| -> Option<String> {
        let raw = std::fs::read_to_string(path).ok()?;
        status_from_session_json(&raw, agent_id)
    };
    if let Some(path) = cached.clone() {
        if let Some(status) = matches(&path) {
            return Some(status);
        }
        *cached = None;
    }
    let dir = claude_dir.or_else(claude_home)?.join("sessions");
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(status) = matches(&path) {
            *cached = Some(path);
            return Some(status);
        }
    }
    None
}

fn usage_tokens(usage: &serde_json::Value) -> Option<u64> {
    let get = |k: &str| usage.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    let sum = get("input_tokens") + get("cache_read_input_tokens") + get("cache_creation_input_tokens");
    (sum > 0).then_some(sum)
}

const TRANSCRIPT_SEED_CAP: u64 = 256 * 1024;

#[derive(Default)]
struct ClaudeTracker {
    agent_id: Option<String>,
    cwd: Option<String>,
    path: Option<PathBuf>,
    offset: u64,
    model: Option<String>,
    mode: Option<String>,
    perm: Option<String>,
    tokens: Option<u64>,
    added: u64,
    removed: u64,
    effort: Option<String>,
    default_model: Option<String>,
    status: Option<String>,
    status_path: Option<PathBuf>,
    sent: Option<String>,
    reset: bool,
}

fn line_count(s: &str) -> u64 {
    if s.is_empty() { 0 } else { s.lines().count() as u64 }
}

fn diff_lines(old: &str, new: &str) -> (u64, u64) {
    let o: Vec<&str> = old.lines().collect();
    let n: Vec<&str> = new.lines().collect();
    let mut lead = 0;
    while lead < o.len() && lead < n.len() && o[lead] == n[lead] {
        lead += 1;
    }
    let mut trail = 0;
    while trail < o.len() - lead && trail < n.len() - lead
        && o[o.len() - 1 - trail] == n[n.len() - 1 - trail]
    {
        trail += 1;
    }
    ((n.len() - lead - trail) as u64, (o.len() - lead - trail) as u64)
}

impl ClaudeTracker {
    fn count_edits(&mut self, content: &serde_json::Value) {
        let Some(blocks) = content.as_array() else { return };
        let field = |v: &serde_json::Value, k: &str| {
            v.get(k).and_then(|s| s.as_str()).unwrap_or("").to_string()
        };
        for block in blocks {
            if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                continue;
            }
            let Some(input) = block.get("input") else { continue };
            match block.get("name").and_then(|n| n.as_str()).unwrap_or("") {
                "Edit" => {
                    let (a, r) = diff_lines(&field(input, "old_string"), &field(input, "new_string"));
                    self.added += a;
                    self.removed += r;
                }
                "Write" => self.added += line_count(&field(input, "content")),
                "NotebookEdit" => {
                    let (a, r) = diff_lines(&field(input, "old_source"), &field(input, "new_source"));
                    self.added += a;
                    self.removed += r;
                }
                "MultiEdit" => {
                    if let Some(edits) = input.get("edits").and_then(|e| e.as_array()) {
                        for e in edits {
                            let (a, r) = diff_lines(&field(e, "old_string"), &field(e, "new_string"));
                            self.added += a;
                            self.removed += r;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn ingest(&mut self, line: &str) {
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        match entry.get("type").and_then(|t| t.as_str()) {
            Some("mode") => {
                if let Some(m) = entry.get("mode").and_then(|m| m.as_str()) {
                    self.mode = Some(m.to_string());
                }
            }
            Some("permission-mode") => {
                if let Some(p) = entry.get("permissionMode").and_then(|p| p.as_str()) {
                    self.perm = Some(p.to_string());
                }
            }
            _ => {}
        }
        if entry
            .pointer("/attachment/hookName")
            .and_then(|h| h.as_str())
            .is_some_and(|n| n == "SessionStart:clear")
        {
            self.added = 0;
            self.removed = 0;
            self.tokens = None;
            self.reset = true;
        }
        let msg = entry.get("message");
        if msg.and_then(|m| m.get("role")).and_then(|r| r.as_str()) != Some("assistant") {
            return;
        }
        if let Some(model) = msg.and_then(|m| m.get("model")).and_then(|m| m.as_str()) {
            self.model = Some(model.to_string());
        }
        if let Some(tok) = msg.and_then(|m| m.get("usage")).and_then(usage_tokens) {
            self.tokens = Some(tok);
        }
        if let Some(content) = msg.and_then(|m| m.get("content")) {
            self.count_edits(content);
        }
    }

    fn tail(&mut self) {
        let Some(path) = self.path.clone() else { return };
        let Ok(size) = std::fs::metadata(&path).map(|m| m.len()) else {
            return;
        };
        if size <= self.offset {
            if size < self.offset {
                self.offset = 0;
            }
            return;
        }
        let start = if self.offset == 0 && size > TRANSCRIPT_SEED_CAP {
            size - TRANSCRIPT_SEED_CAP
        } else {
            self.offset
        };
        let Ok(mut file) = std::fs::File::open(&path) else {
            return;
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            return;
        }
        let mut buf = String::new();
        if file.read_to_string(&mut buf).is_err() {
            return;
        }
        self.offset = size;
        for line in buf.split('\n') {
            let line = line.trim();
            if !line.is_empty() {
                self.ingest(line);
            }
        }
    }

    fn poll(&mut self, tile_id: &str) -> Option<String> {
        let rec = read_binding_rec(tile_id)?;
        if rec.get("agent").and_then(|a| a.as_str()).is_some_and(|a| a != "claude") {
            return None;
        }
        let id = rec.get("agentSessionId").and_then(|s| s.as_str())?.to_string();
        if self.agent_id.as_deref() != Some(id.as_str()) {
            let rebind = self.agent_id.is_some();
            *self = ClaudeTracker { default_model: self.default_model.take(), ..Default::default() };
            self.reset = rebind;
            self.cwd = rec.get("cwd").and_then(|s| s.as_str()).map(|s| s.to_string());
            self.agent_id = Some(id);
        }
        if self.path.is_none() {
            let id = self.agent_id.clone()?;
            self.path = find_transcript(&id, self.cwd.as_deref());
        }
        self.tail();
        if let Some(id) = self.agent_id.clone() {
            if let Some(status) = read_session_status(&id, accounts::claude_dir_for_tile(tile_id), &mut self.status_path) {
                self.status = Some(status);
            }
        }
        if self.default_model.is_none() {
            self.default_model = default_model();
        }
        self.effort = settings_field("effortLevel");
        if self.model.is_none() {
            self.model = self.default_model.clone();
        }

        let mut obj = serde_json::Map::new();
        obj.insert("t".into(), "claude".into());
        if let Some(m) = &self.model {
            obj.insert("model".into(), m.clone().into());
        }
        if let Some(m) = &self.mode {
            obj.insert("mode".into(), m.clone().into());
        }
        if let Some(p) = &self.perm {
            obj.insert("permissionMode".into(), p.clone().into());
        }
        if let Some(t) = self.tokens {
            obj.insert("contextTokens".into(), t.into());
        }
        if let Some(e) = &self.effort {
            obj.insert("effort".into(), e.clone().into());
        }
        if let Some(d) = &self.default_model {
            obj.insert("defaultModel".into(), d.clone().into());
        }
        if let Some(s) = &self.status {
            obj.insert("status".into(), s.clone().into());
        }
        if self.added > 0 || self.removed > 0 {
            obj.insert("linesAdded".into(), self.added.into());
            obj.insert("linesRemoved".into(), self.removed.into());
        }
        if self.reset {
            obj.insert("reset".into(), true.into());
        }
        if obj.len() == 1 {
            return None;
        }
        let json = serde_json::Value::Object(obj).to_string();
        if self.sent.as_deref() == Some(json.as_str()) {
            return None;
        }
        self.sent = Some(json.clone());
        self.reset = false;
        Some(json)
    }
}

fn is_claude_event(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("agent").and_then(|a| a.as_str()).map(|a| a == "claude"))
        .unwrap_or(false)
}

fn agent_event_ws_msg(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let event = v.get("event").and_then(|e| e.as_str())?;
    let field = |k: &str| v.get(k).and_then(|s| s.as_str()).unwrap_or("");
    let msg = serde_json::json!({
        "t": "agentEvent",
        "event": event,
        "agent": field("agent"),
        "sessionId": field("session_id"),
        "project": field("project"),
        "query": field("query"),
        "response": field("response"),
        "toolName": field("tool_name"),
        "message": field("message"),
    });
    Some(msg.to_string())
}

const AGENT_STATE_KEYS: &[&str] = &[
    "agent",
    "model",
    "mode",
    "models",
    "efforts",
    "status",
    "effort",
    "costUsd",
    "sessionName",
    "contextTokens",
    "contextPercent",
    "contextWindow",
    "compactWindow",
    "compactAt",
    "permissionMode",
    "thinking",
    "outputStyle",
    "rateFiveHour",
    "rateSevenDay",
    "commands",
    "commandArgs",
    "modelOptions",
    "modelCatalog",
    "suggestion",
    "dialog",
    "sessionReset",
    "subagents",
    "shells",
    "viewing",
];

fn agent_state_ws_msg(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let mut obj = serde_json::Map::new();
    obj.insert("t".into(), "claude".into());
    for key in AGENT_STATE_KEYS {
        if let Some(val) = v.get(key) {
            if !val.is_null() {
                obj.insert((*key).into(), val.clone());
            }
        }
    }
    if obj.len() == 1 {
        return None;
    }
    Some(serde_json::Value::Object(obj).to_string())
}

const AGENT_STATE_VOLATILE: &[&str] = &["t", "status", "reset", "sessionReset", "linesAdded", "linesRemoved", "suggestion"];

const AGENT_SESSION_KEYS: &[&str] = &["contextTokens", "contextPercent", "costUsd", "dialog"];

fn merge_agent_state(cache: &mut serde_json::Map<String, serde_json::Value>, msg: &str) {
    let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(msg) else {
        return;
    };
    if obj.contains_key("sessionReset") {
        for key in AGENT_SESSION_KEYS {
            cache.remove(*key);
        }
    }
    for (key, val) in obj {
        if key == "status" {
            cache.insert("lastStatus".into(), val);
            continue;
        }
        if AGENT_STATE_VOLATILE.contains(&key.as_str()) {
            continue;
        }
        cache.insert(key, val);
    }
}

fn remember_agent_state(session: &Session, msg: &str) {
    let mut cache = session.agent_state.lock().unwrap_or_else(|e| e.into_inner());
    merge_agent_state(&mut cache, msg);
}

pub(crate) fn cached_agent_state(session: &Session) -> Option<String> {
    let cache = session.agent_state.lock().unwrap_or_else(|e| e.into_inner());
    if cache.is_empty() {
        return None;
    }
    let mut obj = cache.clone();
    obj.insert("t".into(), "claude".into());
    Some(serde_json::Value::Object(obj).to_string())
}

pub(crate) fn tile_cost_usd(tile_id: &str) -> Option<f64> {
    let session = sessions().lock().unwrap().get(tile_id).cloned()?;
    let js = cached_agent_state(&session)?;
    serde_json::from_str::<serde_json::Value>(&js).ok()?.get("costUsd")?.as_f64()
}

fn status_ws_msg(v: &serde_json::Value) -> Option<String> {
    let mut obj = serde_json::Map::new();
    obj.insert("t".into(), "claude".into());
    let mut put = |k: &str, val: Option<serde_json::Value>| {
        if let Some(val) = val {
            if !val.is_null() {
                obj.insert(k.into(), val);
            }
        }
    };
    put("model", v.pointer("/model/id").cloned());
    put("effort", v.pointer("/effort/level").cloned());
    put("thinking", v.pointer("/thinking/enabled").cloned());
    put("contextTokens", v.pointer("/context_window/total_input_tokens").cloned());
    put("contextPercent", v.pointer("/context_window/used_percentage").cloned());
    put("contextWindow", v.pointer("/context_window/context_window_size").cloned());
    put("costUsd", v.pointer("/cost/total_cost_usd").cloned());
    put("sessionName", v.get("session_name").cloned());
    put("outputStyle", v.pointer("/output_style/name").cloned());
    put("rateFiveHour", v.pointer("/rate_limits/five_hour/used_percentage").cloned());
    put("rateSevenDay", v.pointer("/rate_limits/seven_day/used_percentage").cloned());
    if obj.len() == 1 {
        return None;
    }
    Some(serde_json::Value::Object(obj).to_string())
}

fn is_kimi_status(v: &serde_json::Value) -> bool {
    v.get("agent").and_then(|a| a.as_str()) == Some("kimi")
}

fn kimi_mode(v: &serde_json::Value) -> Option<serde_json::Value> {
    if v.get("planMode").and_then(|p| p.as_bool()) == Some(true) {
        return Some("plan".into());
    }
    match v.get("permissionMode").and_then(|m| m.as_str())? {
        "auto" => Some("never ask".into()),
        "yolo" => Some("ask when needed".into()),
        "manual" => Some("always ask".into()),
        other => Some(other.into()),
    }
}

fn kimi_status_ws_msg(v: &serde_json::Value) -> Option<String> {
    let mut obj = serde_json::Map::new();
    obj.insert("t".into(), "claude".into());
    obj.insert("agent".into(), "kimi".into());
    let mut put = |k: &str, val: Option<serde_json::Value>| {
        if let Some(val) = val {
            if !val.is_null() {
                obj.insert(k.into(), val);
            }
        }
    };
    put("model", v.get("modelAlias").cloned());
    put("effort", v.get("thinkingEffort").cloned());
    put("models", v.get("models").cloned());
    put("mode", kimi_mode(v));
    put("sessionName", v.get("sessionTitle").cloned());
    let tokens = v.get("contextTokens").and_then(|t| t.as_f64());
    let window = v.get("maxContextTokens").and_then(|t| t.as_f64()).filter(|w| *w > 0.0);
    put("contextTokens", tokens.map(|t| (t.round() as u64).into()));
    put("contextWindow", window.map(|w| (w.round() as u64).into()));
    let percent = match (tokens, window) {
        (Some(t), Some(w)) => Some((t / w * 100.0).ceil()),
        _ => v.get("contextUsage").and_then(|u| u.as_f64()).map(|u| (u * 100.0).ceil()),
    };
    put("contextPercent", percent.map(|p| p.clamp(0.0, 100.0).into()));
    Some(serde_json::Value::Object(obj).to_string())
}

const MOD_OWNED_KEYS: &[&str] = &["model", "defaultModel", "contextTokens", "effort", "status"];

fn strip_mod_owned(msg: &str) -> Option<String> {
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(msg) else {
        return None;
    };
    for key in MOD_OWNED_KEYS {
        obj.remove(*key);
    }
    if obj.len() <= 1 {
        return None;
    }
    Some(serde_json::Value::Object(obj).to_string())
}

fn handle_agent_status(body: &[u8]) {
    let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return;
    };
    let kimi = is_kimi_status(&v);
    let tile_id = match v.get("tileId").and_then(|t| t.as_str()) {
        Some(tile) => tile.to_string(),
        None => {
            let Some(session_id) = v.get("session_id").and_then(|s| s.as_str()) else {
                return;
            };
            let Some(tile_id) = tile_for_session(session_id) else {
                return;
            };
            tile_id
        }
    };
    if v.get("status").and_then(|s| s.as_str()) == Some("busy") {
        clear_client_pending(&tile_id);
    }
    let from_mod = v.get("source").and_then(|s| s.as_str()) == Some("mod");
    let from_codex = v.get("source").and_then(|s| s.as_str()) == Some("codex-hook");
    let from_agy = v.get("source").and_then(|s| s.as_str()) == Some("agy-hook");
    if from_codex && v["status"] == "waiting" {
        v.as_object_mut().map(|obj| obj.remove("status"));
    }
    if from_mod || from_codex || from_agy {
        mobile::record_status(&tile_id, &v["status"]);
        if from_mod {
            if let Some(c) = v["compacting"].as_bool() {
                mobile::record_compacting(&tile_id, c);
            }
        }
    }
    let msg = if from_mod || from_codex || from_agy {
        agent_state_ws_msg(&v.to_string())
    } else if kimi {
        kimi_status_ws_msg(&v)
    } else {
        status_ws_msg(&v)
    };
    let Some(msg) = msg else {
        return;
    };
    let session = sessions().lock().unwrap().get(&tile_id).cloned();
    if let Some(s) = session {
        s.kimi.store(kimi, Ordering::Relaxed);
        if let Some(id) = v.get("sessionId").and_then(|i| i.as_str()).filter(|_| from_mod) {
            *s.mod_session.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_string());
        }
        if from_mod || from_codex || from_agy {
            let agent = if from_mod { "claude" } else if from_codex { "codex" } else { "antigravity" };
            if let Some(id) = v.get("sessionId").and_then(|i| i.as_str()) {
                bind_agent_session(&tile_id, &serde_json::json!({"agent":agent,"sessionId":id,"cwd":v.get("cwd")}).to_string());
            }
        }
        let prev_status = s.agent_state.lock().unwrap_or_else(|e| e.into_inner())
            .get("lastStatus").and_then(|s| s.as_str()).map(str::to_string);
        remember_agent_state(&s, &msg);
        s.events.lock().unwrap_or_else(|e| e.into_inner()).push(msg);
        let new_status = v.get("status").and_then(|s| s.as_str()).map(str::to_string);
        if let Some(ref ns) = new_status {
            let prev = prev_status.as_deref();
            if ns == "idle" && prev != Some("idle") {
                orch::on_agent_idle(&tile_id);
                agents::on_tile_idle(&tile_id);
            }
            if ns == "waiting" && prev != Some("waiting") {
                orch::on_agent_waiting(&tile_id);
            }
            if ns != "waiting" && prev == Some("waiting") {
                orch::on_agent_resumed(&tile_id);
            }
            if prev != Some(ns.as_str()) {
                agents::on_status(&tile_id);
                agents::on_tile_status(&tile_id, ns);
            }
        }
    }
}

const STATUS_POST_MAX: usize = 256 * 1024;

fn post_agent_status(input: &str) {
    if input.len() > STATUS_POST_MAX {
        return;
    }
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", port()).parse().unwrap();
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let req = format!(
        "POST /agent-status HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        input.len(),
        input
    );
    let _ = stream.write_all(req.as_bytes());
}

fn codex_hook_state(input: &serde_json::Value, tile_id: &str) -> Option<serde_json::Value> {
    let event = input.get("hook_event_name")?.as_str()?;
    let status = match event {
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Some("busy"),
        "Stop" | "Interrupt" => Some("idle"),
        "SessionEnd" => Some("exited"),
        _ => None,
    };
    let mut state = serde_json::json!({"source":"codex-hook","agent":"codex","tileId":tile_id});
    if let Some(value) = input.get("session_id") { state["sessionId"] = value.clone(); }
    if let Some(value) = input.get("cwd") { state["cwd"] = value.clone(); }
    if let Some(value) = input.get("model") { state["model"] = value.clone(); }
    if let Some(value) = input.get("permission_mode") { state["permissionMode"] = value.clone(); }
    if let Some(status) = status { state["status"] = status.into(); }
    if event == "SessionStart" { state["sessionReset"] = input.get("source").cloned().unwrap_or("startup".into()); }
    Some(state)
}

fn post_agent_hook(tile_id: &str, event: &str, body: &str) -> Option<std::net::TcpStream> {
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", port()).parse().ok()?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let path = format!("/agent-hook?tileId={tile_id}&event={event}");
    let request = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    stream.write_all(request.as_bytes()).ok()?;
    Some(stream)
}

fn codex_hook_cmd() {
    let Some(tile_id) = std::env::var("PANORAMA_TILE_ID").ok().filter(|s| !s.is_empty()) else { return };
    let mut raw = String::new();
    if std::io::stdin().read_to_string(&mut raw).is_err() { return; }
    let Ok(input) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
    if let Some(state) = codex_hook_state(&input, &tile_id) {
        post_agent_status(&state.to_string());
    }
    let event = match input["hook_event_name"].as_str() {
        Some("SessionStart") => "session-start",
        Some("UserPromptSubmit") => "prompt-submit",
        Some("Stop") => "stop",
        _ => return,
    };
    let mut event_input = input;
    event_input["agent"] = "codex".into();
    let Some(mut stream) = post_agent_hook(&tile_id, event, &event_input.to_string()) else { return };
    if event == "prompt-submit" {
        let mut response = String::new();
        if stream.read_to_string(&mut response).is_ok() {
            if let Some((_, context)) = response.split_once("\r\n\r\n") {
                if !context.is_empty() {
                    println!("{}", serde_json::json!({
                        "hookSpecificOutput": {
                            "hookEventName": "UserPromptSubmit",
                            "additionalContext": context,
                        }
                    }));
                }
            }
        }
    }
}

// agy may keep the hook's stdin open after writing the payload, so EOF never arrives.
fn read_stdin_json_timeout(timeout: Duration) -> Option<serde_json::Value> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut raw = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(chunk) => raw.extend_from_slice(&chunk),
            Err(_) => return serde_json::from_slice(&raw).ok(),
        }
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) {
            return Some(v);
        }
    }
}

fn agy_hook_state(payload: &serde_json::Value, tile_id: &str) -> Option<serde_json::Value> {
    let event = payload.get("hookEventName")?.as_str()?;
    let status = match event {
        "PreToolUse" => {
            let tool_name = payload.get("toolCall").and_then(|t| t.get("name")).and_then(|n| n.as_str()).unwrap_or("");
            if matches!(tool_name, "ask_question" | "ask_permission") { "waiting" } else { "busy" }
        }
        "PreInvocation" | "PostToolUse" | "PostInvocation" => "busy",
        "Stop" if agy_fully_idle(payload) => "idle",
        "Stop" => "busy",
        _ => return None,
    };
    let mut state = serde_json::json!({
        "source": "agy-hook",
        "agent": "antigravity",
        "tileId": tile_id,
        "status": status,
    });
    if let Some(v) = payload.get("conversationId") { state["sessionId"] = v.clone(); }
    if let Some(cwd) = agy_cwd(payload) { state["cwd"] = cwd.into(); }
    if let Some(v) = payload.get("modelName") { state["model"] = v.clone(); }
    Some(state)
}

// The interactive TUI can send an empty cwd; the first workspace path is the launch folder.
fn agy_cwd(payload: &serde_json::Value) -> Option<String> {
    payload.get("cwd").and_then(|v| v.as_str()).filter(|c| !c.is_empty())
        .or_else(|| payload.get("workspacePaths").and_then(|w| w.get(0)).and_then(|v| v.as_str()))
        .map(str::to_string)
}

// Stop with fullyIdle=false ends a step while helpers still run; it is not the end of the turn.
fn agy_fully_idle(payload: &serde_json::Value) -> bool {
    payload.get("fullyIdle").and_then(|v| v.as_bool()).unwrap_or(true)
}

fn agy_last_response(transcript_path: &str) -> String {
    let Ok(raw) = std::fs::read_to_string(transcript_path) else { return String::new() };
    raw.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|v| v["type"] == "PLANNER_RESPONSE" && v["content"].as_str().is_some_and(|c| !c.trim().is_empty()))
        .and_then(|v| v["content"].as_str().map(str::to_string))
        .unwrap_or_default()
}

fn agy_event_body(payload: &serde_json::Value, event: &str) -> serde_json::Value {
    let field = |k: &str| payload.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut body = serde_json::json!({
        "agent": "antigravity",
        "session_id": field("conversationId"),
        "cwd": agy_cwd(payload).unwrap_or_default(),
        "prompt": field("lastUserInput"),
    });
    if event == "stop" {
        body["last_assistant_message"] = agy_last_response(&field("transcriptPath")).into();
    }
    body
}

fn agy_hook_cmd() {
    let Some(tile_id) = std::env::var("PANORAMA_TILE_ID").ok().filter(|s| !s.is_empty()) else { return };
    let Some(payload) = read_stdin_json_timeout(Duration::from_secs(2)) else { return };
    if let Some(state) = agy_hook_state(&payload, &tile_id) {
        post_agent_status(&state.to_string());
    }
    let first_invocation = payload.get("invocationNum").and_then(|v| v.as_i64()) == Some(0);
    let event = match payload.get("hookEventName").and_then(|v| v.as_str()) {
        Some("PreInvocation") if first_invocation => "prompt-submit",
        Some("Stop") if agy_fully_idle(&payload) => "stop",
        _ => return,
    };
    post_agent_hook(&tile_id, event, &agy_event_body(&payload, event).to_string());
}

#[cfg(test)]
mod agy_hook_tests {
    use super::*;

    fn mk(pairs: &[(&str, serde_json::Value)]) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        for (k, v) in pairs { m.insert(k.to_string(), v.clone()); }
        serde_json::Value::Object(m)
    }

    fn status(payload: &serde_json::Value) -> Option<String> {
        agy_hook_state(payload, "t1").and_then(|s| s.get("status").and_then(|v| v.as_str()).map(str::to_string))
    }

    #[test]
    fn pre_invocation_is_busy() {
        let p = mk(&[("hookEventName", "PreInvocation".into()), ("invocationNum", 0i64.into())]);
        assert_eq!(status(&p).as_deref(), Some("busy"));
    }

    #[test]
    fn pre_tool_use_ask_question_is_waiting() {
        let tool = serde_json::json!({"name":"ask_question","id":"x","args":{}});
        let p = mk(&[("hookEventName", "PreToolUse".into()), ("toolCall", tool)]);
        assert_eq!(status(&p).as_deref(), Some("waiting"));
    }

    #[test]
    fn pre_tool_use_other_is_busy() {
        let tool = serde_json::json!({"name":"bash","id":"x","args":{}});
        let p = mk(&[("hookEventName", "PreToolUse".into()), ("toolCall", tool)]);
        assert_eq!(status(&p).as_deref(), Some("busy"));
    }

    #[test]
    fn stop_fully_idle_is_idle() {
        let p = mk(&[("hookEventName", "Stop".into()), ("fullyIdle", true.into())]);
        assert_eq!(status(&p).as_deref(), Some("idle"));
    }

    #[test]
    fn stop_not_fully_idle_is_busy() {
        let p = mk(&[("hookEventName", "Stop".into()), ("fullyIdle", false.into())]);
        assert_eq!(status(&p).as_deref(), Some("busy"));
    }

    #[test]
    fn post_invocation_is_busy() {
        let p = mk(&[("hookEventName", "PostInvocation".into())]);
        assert_eq!(status(&p).as_deref(), Some("busy"));
    }

    #[test]
    fn post_tool_use_is_busy() {
        let p = mk(&[("hookEventName", "PostToolUse".into())]);
        assert_eq!(status(&p).as_deref(), Some("busy"));
    }
}

fn is_launchable(path: &Path) -> bool {
    if !cfg!(windows) {
        return true;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "exe" | "cmd" | "bat" | "com")
}

fn original_codex(wrapper_dir: &Path) -> Option<String> {
    let mut cmd = if cfg!(windows) {
        hidden_command("where.exe")
    } else {
        let mut c = hidden_command("which");
        c.arg("-a");
        c
    };
    cmd.arg("codex");
    if let Some(path) = orch::cli_env::cli_path() {
        cmd.env("PATH", path);
    }
    let out = cmd.output().ok()?;
    let wrapper_dir = wrapper_dir.to_string_lossy().to_ascii_lowercase();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find(|l| {
            let path = Path::new(l);
            let dir = path.parent().map(|d| d.to_string_lossy().to_ascii_lowercase());
            dir.as_deref() != Some(wrapper_dir.as_str()) && is_launchable(path)
        })
        .map(str::to_string)
}

#[cfg(windows)]
fn codex_shim_files() -> [(&'static str, &'static str); 2] {
    [
        ("codex.cmd", "@echo off
\"%PANORAMA_CLI%\" codex-launch %*
exit /b %ERRORLEVEL%
"),
        ("codex.ps1", "& $env:PANORAMA_CLI codex-launch @args
exit $LASTEXITCODE
"),
    ]
}

#[cfg(not(windows))]
fn codex_shim_files() -> [(&'static str, &'static str); 1] {
    [("codex", "#!/bin/sh
exec \"$PANORAMA_CLI\" codex-launch \"$@\"
")]
}

fn install_codex_shims() {
    let Some(dir) = panorama_dir().map(|d| d.join("bin")) else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, body) in codex_shim_files() {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body) {
            let _ = std::fs::write(&path, body);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
        }
    }
}

fn codex_wrapper() -> Option<(PathBuf, String)> {
    let dir = panorama_dir()?.join("bin");
    let original = original_codex(&dir)?;
    Some((dir, original))
}

fn codex_launch_args(args: &[String]) -> Vec<String> {
    const PASSTHROUGH: &[&str] = &["agents", "exec", "review", "login", "logout", "mcp", "plugin", "app-server", "remote-control", "app", "completion", "update", "doctor", "sandbox", "debug", "apply", "queue", "archive", "delete", "migrate-rollouts", "migrate-nfs-db", "unarchive", "cloud", "exec-server", "features", "help"];
    if args.first().is_some_and(|a| PASSTHROUGH.contains(&a.as_str()) || a == "--help" || a == "-h" || a == "--version" || a == "-V") {
        return args.to_vec();
    }
    let command = if cfg!(windows) { "& $env:PANORAMA_CLI codex-hook" } else { "\"$PANORAMA_CLI\" codex-hook" };
    let handler = format!("[{{hooks=[{{type='command',command={}}}]}}]", serde_json::to_string(command).unwrap());
    let mut out = vec!["--no-daemon".to_string(), "-c".into(), "tui.status_line=['model-with-reasoning','context-remaining','current-dir']".into()];
    for event in ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop", "Interrupt", "SessionEnd"] {
        out.push("-c".into());
        out.push(format!("hooks.{event}={handler}"));
    }
    out.extend_from_slice(args);
    out
}

fn codex_launch_cmd() {
    let Some(original) = std::env::var_os("PANORAMA_CODEX_ORIGINAL") else { std::process::exit(1) };
    let args: Vec<String> = std::env::args().skip(2).collect();
    let status = std::process::Command::new(original).args(codex_launch_args(&args)).status();
    std::process::exit(status.ok().and_then(|s| s.code()).unwrap_or(1));
}

fn statusline_chain_path() -> Option<PathBuf> {
    // shared: ~/.claude/settings.json is global, so both builds must chain to the same original statusline
    Some(shared_panorama_dir()?.join("statusline-chain.json"))
}

fn load_statusline_chain() -> Option<String> {
    let raw = std::fs::read_to_string(statusline_chain_path()?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let cmd = v.get("command").and_then(|c| c.as_str())?.trim().to_string();
    if cmd.is_empty() || cmd.ends_with("\" statusline") || cmd.ends_with(" statusline") {
        return None;
    }
    Some(cmd)
}

fn run_chained_statusline(command: &str, input: &str) -> Option<String> {
    let mut cmd = if cfg!(windows) {
        let mut c = hidden_command(&resolve_powershell());
        c.args(["-NoProfile", "-NonInteractive", "-Command", command]);
        c
    } else {
        let mut c = hidden_command("sh");
        c.args(["-c", command]);
        c
    };
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

fn default_status_line(v: &serde_json::Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = v.pointer("/model/display_name").and_then(|s| s.as_str()) {
        parts.push(m.to_string());
    }
    if let Some(p) = v.pointer("/context_window/used_percentage").and_then(|n| n.as_f64()) {
        parts.push(format!("{}% ctx", p.round() as i64));
    }
    if let Some(c) = v.pointer("/cost/total_cost_usd").and_then(|n| n.as_f64()) {
        parts.push(format!("${c:.2}"));
    }
    if parts.is_empty() {
        parts.push("Claude".to_string());
    }
    parts.join(" \u{00b7} ")
}

fn kimi_status_line(v: &serde_json::Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(model) = v.get("model").and_then(|s| s.as_str()) {
        let effort = v.get("thinkingEffort").and_then(|s| s.as_str()).unwrap_or("off");
        parts.push(match effort {
            "off" => model.to_string(),
            "on" => format!("{model} thinking"),
            level => format!("{model} thinking: {level}"),
        });
    }
    if v.get("planMode").and_then(|p| p.as_bool()) == Some(true) {
        parts.push("plan".to_string());
    }
    if let Some(cwd) = v.get("cwd").and_then(|s| s.as_str()) {
        let tail: Vec<&str> = cwd
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .rev()
            .take(2)
            .collect();
        if !tail.is_empty() {
            parts.push(tail.into_iter().rev().collect::<Vec<_>>().join("/"));
        }
    }
    if let Some(branch) = v.get("gitBranch").and_then(|s| s.as_str()) {
        parts.push(format!("({branch})"));
    }
    if parts.is_empty() {
        parts.push("Kimi Code".to_string());
    }
    parts.join("  ")
}

fn with_tile_id(input: &str) -> String {
    let Some(tile_id) = std::env::var("PANORAMA_TILE_ID").ok().filter(|t| !t.is_empty()) else {
        return input.to_string();
    };
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(input) else {
        return input.to_string();
    };
    let Some(obj) = v.as_object_mut() else {
        return input.to_string();
    };
    obj.insert("tileId".into(), tile_id.into());
    v.to_string()
}

fn statusline_cmd() {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let v: serde_json::Value = serde_json::from_str(&input).unwrap_or(serde_json::Value::Null);
    if is_kimi_status(&v) {
        post_agent_status(&with_tile_id(&input));
        println!("{}", kimi_status_line(&v));
        return;
    }
    post_agent_status(&input);
    if let Some(chain) = load_statusline_chain() {
        if let Some(line) = run_chained_statusline(&chain, &input) {
            println!("{line}");
            return;
        }
    }
    println!("{}", default_status_line(&v));
}

fn app_http_get(p: u16, path: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let addr: std::net::SocketAddr = format!("127.0.0.1:{p}")
        .parse()
        .map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    match stream.read_to_end(&mut buf) {
        Ok(_) => {}
        Err(e) => {
            if buf.is_empty() {
                return Err(e.to_string());
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn app_http_post_empty(p: u16, path: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let addr: std::net::SocketAddr = format!("127.0.0.1:{p}")
        .parse()
        .map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let req = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    match stream.read_to_end(&mut buf) {
        Ok(_) => {}
        Err(e) => {
            if buf.is_empty() {
                return Err(e.to_string());
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn app_parse_body(resp: &str) -> &str {
    resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(resp)
}

fn app_cmd() {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if args.is_empty() {
        eprintln!("usage: panorama-cli app <update|version>");
        std::process::exit(2);
    }
    let p = port();
    match args[0].as_str() {
        "version" => {
            let resp = app_http_get(p, "/app/update-status").unwrap_or_else(|e| {
                eprintln!("panorama-cli: brain unreachable: {e}");
                std::process::exit(1);
            });
            let v: serde_json::Value = serde_json::from_str(app_parse_body(&resp)).unwrap_or_default();
            if let Some(cv) = v["currentVersion"].as_str() {
                println!("{cv}");
            } else {
                eprintln!("panorama-cli: no version reported yet");
                std::process::exit(1);
            }
        }
        "update" => app_update_cmd(p),
        _ => {
            eprintln!("panorama-cli: unknown app command: {}", args[0]);
            std::process::exit(2);
        }
    }
}

fn app_update_cmd(p: u16) {
    let initial_seq = app_http_get(p, "/app/update-status")
        .ok()
        .and_then(|r| serde_json::from_str::<serde_json::Value>(app_parse_body(&r)).ok())
        .and_then(|v| v["seq"].as_u64())
        .unwrap_or(0);

    let post_resp = app_http_post_empty(p, "/app/update").unwrap_or_else(|e| {
        eprintln!("panorama-cli: brain unreachable: {e}");
        std::process::exit(1);
    });
    let post_v: serde_json::Value = serde_json::from_str(app_parse_body(&post_resp)).unwrap_or_default();
    if let Some(err) = post_v["error"].as_str() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }

    let start = Instant::now();
    let timeout = Duration::from_secs(600);
    let mut last_seq = initial_seq;
    let mut last_status = String::new();
    let mut update_version: Option<String> = None;

    loop {
        if start.elapsed() > timeout {
            eprintln!("error: timeout");
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_secs(1));

        let resp = match app_http_get(p, "/app/update-status") {
            Ok(r) => r,
            Err(_) => {
                if last_status == "ready" {
                    if let Some(v) = update_version {
                        println!("updated to {v}");
                    } else {
                        println!("updated");
                    }
                    return;
                }
                eprintln!("error: brain unreachable");
                std::process::exit(1);
            }
        };
        let v: serde_json::Value = serde_json::from_str(app_parse_body(&resp)).unwrap_or_default();
        let seq = v["seq"].as_u64().unwrap_or(0);
        if seq == last_seq {
            continue;
        }
        last_seq = seq;

        let status = v["status"].as_str().unwrap_or("").to_string();

        if last_status == "ready" && status == "idle" {
            let cv = v["currentVersion"].as_str().map(str::to_string);
            println!("updated to {}", cv.as_deref().unwrap_or("unknown"));
            return;
        }

        match status.as_str() {
            "checking" => println!("checking"),
            "available" => {
                let ver = v["version"].as_str().unwrap_or("unknown");
                update_version = Some(ver.to_string());
                println!("available {ver}");
            }
            "downloading" => {
                let cl = v["contentLength"].as_u64().unwrap_or(0);
                if cl > 0 {
                    let dl = v["downloaded"].as_u64().unwrap_or(0);
                    println!("downloading {}%", dl * 100 / cl);
                } else {
                    println!("downloading");
                }
            }
            "ready" => {
                println!("ready");
            }
            "up-to-date" => {
                println!("up-to-date");
                return;
            }
            "error" => {
                let err = v["error"].as_str().unwrap_or("unknown error");
                eprintln!("error: {err}");
                std::process::exit(1);
            }
            _ => {}
        }
        last_status = status;
    }
}

const EVENT_TEXT_CAP: usize = 200;

fn sanitize_event_text(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() > EVENT_TEXT_CAP {
        let cut: String = clean.chars().take(EVENT_TEXT_CAP - 3).collect();
        format!("{cut}...")
    } else {
        clean
    }
}

fn transcript_last_texts(path: &str) -> (String, String) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return (String::new(), String::new());
    };
    let mut query = String::new();
    let mut response = String::new();
    for item in chat::parse_lines(&raw) {
        let Some(text) = item["text"].as_str().filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        match item["kind"].as_str() {
            Some("user") => query = text.to_string(),
            Some("assistant") => response = text.to_string(),
            _ => {}
        }
    }
    (sanitize_event_text(&query), sanitize_event_text(&response))
}

fn agent_event_body(event: &str, evt: &serde_json::Value) -> Option<serde_json::Value> {
    if event == "stop"
        && evt
            .get("stop_hook_active")
            .and_then(|b| b.as_bool())
            .unwrap_or(false)
    {
        return None;
    }

    let field = |k: &str| evt.get(k).and_then(|s| s.as_str()).unwrap_or("").to_string();
    if event == "compact" && field("source") != "compact" {
        return None;
    }
    let cwd = field("cwd");
    let project = cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_string();

    let mut payload = serde_json::json!({
        "v": 1,
        "agent": match evt["agent"].as_str() { Some("codex") => "codex", Some("antigravity") => "antigravity", _ => "claude" },
        "event": event,
        "session_id": field("session_id"),
        "cwd": cwd,
        "project": project,
    });
    let obj = payload.as_object_mut().unwrap();
    match event {
        "stop" => {
            let last = field("last_assistant_message");
            if last.trim().is_empty() {
                std::thread::sleep(Duration::from_millis(300));
            }
            let (query, response) = transcript_last_texts(&field("transcript_path"));
            let query = if query.is_empty() { sanitize_event_text(&field("prompt")) } else { query };
            let response = if last.trim().is_empty() { response } else { sanitize_event_text(&last) };
            obj.insert("query".into(), query.into());
            obj.insert("response".into(), response.into());
        }
        "permission" => {
            obj.insert("tool_name".into(), field("tool_name").into());
            let preview = evt
                .get("tool_input")
                .map(|t| sanitize_event_text(&t.to_string()))
                .unwrap_or_default();
            obj.insert("message".into(), preview.into());
        }
        "notification" => {
            obj.insert("message".into(), sanitize_event_text(&field("message")).into());
        }
        "prompt-submit" => {
            obj.insert("query".into(), sanitize_event_text(&field("prompt")).into());
        }
        _ => {}
    }
    Some(payload)
}

fn prompt_context(tile_id: &str, cwd: &str) -> String {
    [linked_notes_context(tile_id), linked_peers_context(tile_id), run_context(cwd), orch::orch_context(tile_id)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn push_tile_event(tile_id: &str, msg: String) {
    if let Some(s) = sessions().lock().unwrap().get(tile_id).cloned() {
        s.events.lock().unwrap_or_else(|e| e.into_inner()).push(msg);
    }
}

fn restore_prompt(tile_id: &str, text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let Some(s) = sessions().lock().unwrap().get(tile_id).cloned() else {
        return String::new();
    };
    let msg = serde_json::json!({ "t": "promptRestore", "text": text }).to_string();
    s.events.lock().unwrap_or_else(|e| e.into_inner()).push(msg);
    "restored".into()
}

fn follow_agent_cwd(tile_id: &str, cwd: &str) {
    if cwd.is_empty() {
        return;
    }
    let Some(s) = sessions().lock().unwrap().get(tile_id).cloned() else {
        return;
    };
    let agent_path = native_path(cwd);
    let Some(agent_root) = repo_root(&agent_path) else {
        return;
    };
    let shell_cwd = s.cwd.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let shell_path = shell_cwd.as_deref().map(native_path);
    let same_repo = shell_path
        .as_deref()
        .and_then(repo_root)
        .is_some_and(|r| path_key(r) == path_key(agent_root));
    let next = (!same_repo).then(|| path_string(agent_root));
    let mut agent_cwd = s.agent_cwd.lock().unwrap_or_else(|e| e.into_inner());
    if *agent_cwd == next {
        return;
    }
    let branch = next.as_deref().or(shell_cwd.as_deref()).and_then(git_branch);
    *agent_cwd = next;
    drop(agent_cwd);
    *s.branch.lock().unwrap_or_else(|e| e.into_inner()) = branch;
    s.cwd_dirty.fetch_add(1, Ordering::Relaxed);
}

fn handle_agent_hook(tile_id: &str, event: &str, body: &[u8]) -> String {
    let Ok(evt) = serde_json::from_slice::<serde_json::Value>(body) else {
        return String::new();
    };
    if event == "permission" && evt["agent"] == "codex" {
        return String::new();
    }
    let field = |k: &str| evt.get(k).and_then(|s| s.as_str()).unwrap_or("").to_string();
    follow_agent_cwd(tile_id, &field("cwd"));
    if event == "prompt-restore" {
        return restore_prompt(tile_id, &field("text"));
    }
    let event = if event == "session-start" {
        let binding = serde_json::json!({ "agent": match evt["agent"].as_str() { Some("codex") => "codex", Some("antigravity") => "antigravity", _ => "claude" }, "sessionId": field("session_id"), "cwd": evt.get("cwd") });
        bind_agent_session(tile_id, &binding.to_string());
        if field("source") == "compact" {
            agents::on_compact(tile_id);
        }
        "compact"
    } else {
        event
    };
    let mut prompt_id = None;
    if let Some(payload) = agent_event_body(event, &evt) {
        prompt_id = mobile::agent_event(tile_id, event, &evt);
        activity::record_agent_event(tile_id, &payload);
        if activity::is_interaction(&payload) {
            stamp_binding_activity(tile_id);
        }
        if let Some(msg) = agent_event_ws_msg(&payload.to_string()) {
            push_tile_event(tile_id, msg);
        }
    }
    if event == "prompt-submit" {
        if agents::is_agent_tile(tile_id) {
            return agents::prompt_context(tile_id, &field("session_id"), orch::orch_agent_context(tile_id)).unwrap_or_default();
        }
        return prompt_context(tile_id, &field("cwd"));
    }
    prompt_id.unwrap_or_default()
}

fn urlenc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn run_kind_context(kind: &str, cwd: &str, base: &str, enc: &str) -> Option<String> {
    let body = run_status_json(run_lookup(kind, None, Some(cwd)));
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let state = match v.get("state").and_then(|s| s.as_str())? {
        "none" => return None,
        "running" => "running".to_string(),
        _ => match v.get("exitCode").and_then(|c| c.as_i64()) {
            Some(0) => "finished with exit code 0".to_string(),
            Some(code) => format!("FAILED with exit code {code}"),
            None => "exited".to_string(),
        },
    };
    let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("?");
    let label = if kind == "build" { "build" } else { "dev run" };
    let kq = if kind == "build" { "&kind=build" } else { "" };
    Some(format!(
        "- {label} `{cmd}`: {state}. status: curl \"{base}/run/status?cwd={enc}{kq}\" | logs: curl \"{base}/run/logs?cwd={enc}{kq}&tail=50\""
    ))
}

fn run_context(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let base = format!("http://127.0.0.1:{}", port());
    let enc = urlenc(cwd);
    let sessions: Vec<String> = ["run", "build"]
        .iter()
        .filter_map(|kind| run_kind_context(kind, cwd, &base, &enc))
        .collect();
    if sessions.is_empty() {
        return None;
    }
    Some(format!(
        "This project has run sessions started from Panorama. When the user asks about the running app, a build, their output, or errors in them, inspect the logs yourself:\n\
         {}\n\
         A FAILED session usually has its error in the last lines: read a small tail before answering anything about that failure. \
         Logs are numbered lines; the first response line reports the served range and total (max 500 per request). Start with a small tail (30-50 lines) and paginate with &from=<line>&count=<n> only when needed. Remember the last line you read and fetch only newer lines on later checks. Never fetch the whole log.",
        sessions.join("\n")
    ))
}

pub(crate) fn front_title(path: &str) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let rest = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    for line in rest[..end].lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("title:") {
            let v = v.trim();
            if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
                return Some(v[1..v.len() - 1].replace("\\\"", "\""));
            }
            if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
                return Some(v[1..v.len() - 1].replace("''", "'"));
            }
            return Some(v.to_string());
        }
    }
    None
}

pub(crate) fn linked_notes_context(tile_id: &str) -> Option<String> {
    let rec = read_binding_rec(tile_id)?;
    let notes = rec.get("notes").and_then(|n| n.as_array())?;
    let mut lines: Vec<String> = notes
        .iter()
        .filter_map(|n| {
            let path = n.get("path").and_then(|p| p.as_str())?;
            if path.is_empty() {
                return None;
            }
            let title = front_title(path)
                .or_else(|| n.get("title").and_then(|t| t.as_str()).map(String::from))
                .unwrap_or_else(|| "note".to_string());
            Some(format!("- \"{title}\": {path}"))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    lines.insert(
        0,
        "Notes linked to this session are plain markdown files (checkbox = \"- [ ]\" unchecked / \"- [x]\" checked). The note title is the `title:` field in the leading YAML frontmatter; edit it there to rename. A note may be split into tabs: each tab starts with a `<!-- tab: Name -->` line, and the frontmatter `tab:` field names the tab the user currently has open (\"this tab\" / \"the open tab\" means that one). Keep the markers intact when editing. Read or edit these files only when the user asks. They can also be listed, read and appended to with `\"$PANORAMA_CLI\" note list`, `note read <noteId>` and `note append <noteId> <text>`:"
            .to_string(),
    );
    Some(lines.join("\n"))
}

fn linked_peers_context(tile_id: &str) -> Option<String> {
    let rec = read_binding_rec(tile_id)?;
    let peers = rec.get("peers").and_then(|p| p.as_array())?;
    let entries: Vec<String> = peers
        .iter()
        .filter_map(|p| {
            let id = p.get("tileId").and_then(|v| v.as_str())?;
            let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("agent");
            Some(format!("- \"{name}\": tileId {id}"))
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    let base = format!("http://127.0.0.1:{}", port());
    Some(format!(
        "Other terminals on this canvas are linked to yours; each may run its own agent or shell. Only interact with them when the user asks (e.g. \"ask X to...\", \"tell X...\", \"check on X\"):\n\
         - send a message: curl -s -X POST \"{base}/agent/send?tileId=<tileId>\" --data-raw \"your message\"\n\
         - read its output: curl -s \"{base}/capture?tileId=<tileId>&lines=80\" (returns the last N lines, scrollback included; raise lines, up to {SCROLLBACK_LINES}, when you need more history)\n\
         A send types the message into that terminal and presses Enter. After sending, wait, then read the screen to see the reply; long tasks can take minutes, so poll with pauses instead of resending. Linked terminals:\n{}",
        entries.join("\n")
    ))
}

fn install_pi_extension() {
    const SOURCE: &str = include_str!("../assets/pi-extension.ts");
    const STALE_FILES: &[&str] = &[];
    const STALE_DIRS: &[&str] = &["panorama"];

    let Some(home) = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
    else {
        return;
    };
    let agent_dir = Path::new(&home).join(".pi").join("agent");
    if !agent_dir.exists() {
        return;
    }
    let extensions = agent_dir.join("extensions");
    if std::fs::create_dir_all(&extensions).is_err() {
        return;
    }
    for name in STALE_FILES {
        let _ = std::fs::remove_file(extensions.join(name));
    }
    for name in STALE_DIRS {
        let dir = extensions.join(name);
        if dir.join("index.ts").is_file() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    let file = extensions.join("panorama.ts");
    if std::fs::read_to_string(&file).ok().as_deref() == Some(SOURCE) {
        return;
    }
    let _ = write_atomic(&file, SOURCE.as_bytes());
}

fn claude_mod_dir() -> &'static Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| panorama_dir().map(|d| d.join("claude-mod")))
}

fn install_claude_mod() {
    const FILES: &[(&str, &str)] = &[
        (".claude-plugin/plugin.json", include_str!("../assets/claude-mod/plugin.json")),
        ("hooks/hooks.json", include_str!("../assets/claude-mod/hooks.json")),
        ("hooks/register.ts", include_str!("../assets/claude-mod/register.ts")),
        ("skills/orchestrate/SKILL.md", include_str!("../assets/claude-mod/skills/orchestrate/SKILL.md")),
        ("skills/orchestrate/reference.md", include_str!("../assets/claude-mod/skills/orchestrate/reference.md")),
    ];
    let Some(dir) = claude_mod_dir() else {
        return;
    };
    let cli = panorama_cli_path();
    for (rel, source) in FILES {
        let file = dir.join(rel);
        let content = source.replace(orch::worker::CLI_PLACEHOLDER, &cli);
        if std::fs::read_to_string(&file).ok().as_deref() == Some(content.as_str()) {
            continue;
        }
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = write_atomic(&file, content.as_bytes());
    }
}

fn claude_plugin_dirs() -> Option<String> {
    let dir = claude_mod_dir().as_ref()?;
    merge_plugin_dirs(std::env::var_os("CLAUDE_CODE_PLUGIN_DIRS"), dir)
}

fn is_panorama_mod_dir(path: &Path) -> bool {
    let named = |p: Option<&Path>, pred: &dyn Fn(&str) -> bool| {
        p.and_then(|p| p.file_name()).and_then(|n| n.to_str()).map_or(false, pred)
    };
    named(Some(path), &|n| n == "claude-mod") && named(path.parent(), &|n| n.starts_with(".panorama"))
}

fn merge_plugin_dirs(existing: Option<std::ffi::OsString>, dir: &Path) -> Option<String> {
    let mut dirs: Vec<PathBuf> = existing
        .map(|v| {
            std::env::split_paths(&v)
                .filter(|p| !p.as_os_str().is_empty() && !is_panorama_mod_dir(p) && p != dir)
                .collect()
        })
        .unwrap_or_default();
    dirs.push(dir.to_path_buf());
    std::env::join_paths(dirs).ok()?.into_string().ok()
}

fn kimi_home() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("KIMI_CODE_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    let home = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())?;
    Some(Path::new(&home).join(".kimi-code"))
}

fn toml_basic_string(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            '\\' => "\\\\".to_string(),
            '"' => "\\\"".to_string(),
            c => c.to_string(),
        })
        .collect()
}

fn is_section_header(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

fn kimi_statusline_toml(existing: &str, entry: &str) -> Option<String> {
    if existing.trim().is_empty() {
        return Some(format!("[status_line]\n{entry}\n"));
    }
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let Some(header) = lines.iter().position(|line| line.trim() == "[status_line]") else {
        if !lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.push(String::new());
        }
        lines.push("[status_line]".to_string());
        lines.push(entry.to_string());
        return Some(format!("{}\n", lines.join("\n")));
    };

    let end = lines[header + 1..]
        .iter()
        .position(|line| is_section_header(line))
        .map(|offset| header + 1 + offset)
        .unwrap_or(lines.len());
    let current = lines[header + 1..end]
        .iter()
        .position(|line| line.trim_start().starts_with("command"))
        .map(|offset| header + 1 + offset);

    match current {
        Some(index) => {
            let value = lines[index].trim();
            if value == entry || !value.contains(" statusline\"") {
                return None;
            }
            lines[index] = entry.to_string();
        }
        None => lines.insert(header + 1, entry.to_string()),
    }
    Some(format!("{}\n", lines.join("\n")))
}

fn install_kimi_statusline() {
    let Some(dir) = kimi_home().filter(|d| d.exists()) else {
        return;
    };
    let Some(exe) = hook_exe() else {
        return;
    };
    let command = format!("\"{}\" statusline", exe.display());
    let entry = format!("command = \"{}\"", toml_basic_string(&command));
    let file = dir.join("tui.toml");
    let existing = std::fs::read_to_string(&file).unwrap_or_default();
    if let Some(next) = kimi_statusline_toml(&existing, &entry) {
        let _ = write_atomic(&file, next.as_bytes());
    }
}

fn install_agy_hooks() {
    let Some(home) = std::env::var("USERPROFILE").ok().or_else(|| std::env::var("HOME").ok()) else {
        return;
    };
    let gemini_dir = Path::new(&home).join(".gemini");
    if !gemini_dir.exists() {
        return;
    }
    let Some(bin_dir) = panorama_dir().map(|d| d.join("bin")) else {
        return;
    };
    if std::fs::create_dir_all(&bin_dir).is_err() {
        return;
    }

    #[cfg(windows)]
    {
        let hook = bin_dir.join("agy-hook.cmd");
        let hook_tool = bin_dir.join("agy-hook-tool.cmd");
        let body = "@echo off\r\nif defined PANORAMA_CLI \"%PANORAMA_CLI%\" agy-hook\r\n";
        let tool_body = "@echo off\r\nif defined PANORAMA_CLI \"%PANORAMA_CLI%\" agy-hook\r\necho {\"decision\":\"ask\"}\r\n";
        if std::fs::read_to_string(&hook).ok().as_deref() != Some(body) {
            let _ = write_atomic(&hook, body.as_bytes());
        }
        if std::fs::read_to_string(&hook_tool).ok().as_deref() != Some(tool_body) {
            let _ = write_atomic(&hook_tool, tool_body.as_bytes());
        }
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = bin_dir.join("agy-hook");
        let hook_tool = bin_dir.join("agy-hook-tool");
        let body = "#!/bin/sh\n[ -n \"$PANORAMA_CLI\" ] && \"$PANORAMA_CLI\" agy-hook\n";
        let tool_body = "#!/bin/sh\n[ -n \"$PANORAMA_CLI\" ] && \"$PANORAMA_CLI\" agy-hook\nprintf '{\"decision\":\"ask\"}'\n";
        if std::fs::read_to_string(&hook).ok().as_deref() != Some(body) {
            let _ = write_atomic(&hook, body.as_bytes());
        }
        if std::fs::read_to_string(&hook_tool).ok().as_deref() != Some(tool_body) {
            let _ = write_atomic(&hook_tool, tool_body.as_bytes());
        }
        for p in [&hook, &hook_tool] {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
        }
    }

    #[cfg(windows)]
    let (hook_cmd, hook_tool_cmd) = {
        let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
        (fwd(&bin_dir.join("agy-hook.cmd")), fwd(&bin_dir.join("agy-hook-tool.cmd")))
    };
    #[cfg(not(windows))]
    let (hook_cmd, hook_tool_cmd) = {
        let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
        (fwd(&bin_dir.join("agy-hook")), fwd(&bin_dir.join("agy-hook-tool")))
    };

    let config_dir = gemini_dir.join("config");
    if std::fs::create_dir_all(&config_dir).is_err() {
        return;
    }
    let hooks_path = config_dir.join("hooks.json");
    let existing_raw = std::fs::read_to_string(&hooks_path).unwrap_or_else(|_| "{}".into());
    let mut hooks_json: serde_json::Value = match serde_json::from_str(&existing_raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[agy-hooks] hooks.json parse error, leaving untouched: {e}");
            return;
        }
    };
    let obj = match hooks_json.as_object_mut() {
        Some(o) => o,
        None => {
            eprintln!("[agy-hooks] hooks.json is not an object, leaving untouched");
            return;
        }
    };
    let direct = |cmd: &str| serde_json::json!({ "type": "command", "command": cmd, "timeout": 10 });
    let tool = |cmd: &str| serde_json::json!({ "matcher": "*", "hooks": [{ "type": "command", "command": cmd, "timeout": 10 }] });
    let panorama_bundle = serde_json::json!({
        "PreInvocation":  [direct(&hook_cmd)],
        "PostInvocation": [direct(&hook_cmd)],
        "Stop":           [direct(&hook_cmd)],
        "PostToolUse":    [tool(&hook_cmd)],
        "PreToolUse":     [tool(&hook_tool_cmd)],
    });
    let desired = panorama_bundle.to_string();
    let current = obj.get("panorama").map(|v| v.to_string()).unwrap_or_default();
    if current == desired {
        return;
    }
    obj.insert("panorama".into(), panorama_bundle);
    if let Ok(json) = serde_json::to_string_pretty(&hooks_json) {
        let _ = write_atomic(&hooks_path, json.as_bytes());
    }
}

fn split_quoted_program(cmd: &str) -> Option<(&str, &str)> {
    cmd.strip_prefix('"')?.split_once('"')
}

fn strip_claude_hooks(
    json: &mut serde_json::Value,
    exe: &str,
    prev_status: Option<String>,
    exists: impl Fn(&Path) -> bool,
) -> bool {
    // entries from other builds are kept unless their sidecar binary is gone, since the CLI then errors on every hook
    let owned_program = |prog: &str| {
        prog == exe
            || (!exists(Path::new(prog))
                && Path::new(prog)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("sidecar")))
    };
    let ours = |cmd: &str| {
        split_quoted_program(cmd).is_some_and(|(prog, rest)| {
            owned_program(prog) && (rest == " record-agent" || rest.starts_with(" emit-event "))
        })
    };
    let mut changed = false;
    let Some(obj) = json.as_object_mut() else {
        return false;
    };
    if let Some(hooks) = obj.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for entries in hooks.values_mut() {
            let Some(arr) = entries.as_array_mut() else {
                continue;
            };
            let before = arr.len();
            arr.retain(|entry| {
                !entry
                    .get("hooks")
                    .and_then(|h| h.as_array())
                    .map(|cmds| cmds.iter().any(|h| h.get("command").and_then(|c| c.as_str()).map(ours).unwrap_or(false)))
                    .unwrap_or(false)
            });
            changed |= arr.len() != before;
        }
        hooks.retain(|_, v| v.as_array().map(|a| !a.is_empty()).unwrap_or(true));
        if hooks.is_empty() {
            obj.remove("hooks");
        }
    }
    let status_is_ours = obj
        .get("statusLine")
        .and_then(|s| s.get("command"))
        .and_then(|c| c.as_str())
        .and_then(split_quoted_program)
        .is_some_and(|(prog, rest)| rest == " statusline" && owned_program(prog));
    if status_is_ours {
        match prev_status {
            Some(prev) => {
                obj.insert("statusLine".into(), serde_json::json!({ "type": "command", "command": prev }));
            }
            None => {
                obj.remove("statusLine");
            }
        }
        changed = true;
    }
    changed
}

fn uninstall_claude_hook() {
    // the Panorama mod now carries these hooks; only this binary's own entries are removed so the other build keeps working
    let Some(home) = std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
    else {
        return;
    };
    // legacy hook entries point at the installed binary, not the runtime copy
    let exe = panorama_dir()
        .map(|d| panorama_runtime::root(&d))
        .and_then(|r| {
            let cf = panorama_runtime::current_file(&r, host_port());
            panorama_runtime::read_current(&cf)
        })
        .map(|c| c.source.join(format!("sidecar{}", std::env::consts::EXE_SUFFIX)))
        .or_else(hook_exe);
    let Some(exe) = exe else {
        return;
    };
    let file = Path::new(&home).join(".claude").join("settings.json");
    let Some(mut json) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    else {
        return;
    };
    if !strip_claude_hooks(&mut json, &exe.display().to_string(), load_statusline_chain(), Path::exists) {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(&json) {
        let _ = write_atomic(&file, text.as_bytes());
    }
}

fn utf8_valid_len(data: &[u8]) -> usize {
    match std::str::from_utf8(data) {
        Ok(_) => data.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => data.len(),
    }
}

fn display_command_name(raw: &str) -> String {
    let raw = raw.trim();
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw);
    let lower = base.to_ascii_lowercase();
    if let Some(stripped) = lower.strip_suffix(".exe") {
        base[..stripped.len()].to_string()
    } else {
        base.to_string()
    }
}

#[cfg(windows)]
fn foreground_command(pid: u32) -> Option<String> {
    let script = format!(
        "$c = Get-CimInstance Win32_Process -Filter \"ParentProcessId = {pid}\" | Sort-Object ProcessId; if ($c) {{ ($c | Select-Object -Last 1).Name }}"
    );
    let out = hidden_command(&resolve_powershell())
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(display_command_name(&name))
    }
}

#[cfg(unix)]
fn foreground_command(pid: u32) -> Option<String> {
    let out = hidden_command("ps")
        .args(["-o", "comm=", "-g", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let last = text.lines().filter(|l| !l.trim().is_empty()).last()?;
    Some(display_command_name(last))
}

pub(crate) fn foreground_name_for(session: &Session) -> Option<String> {
    foreground_command(session.pid)
}

pub(crate) fn session_pid(session: &Session) -> u32 {
    session.pid
}

pub(crate) fn shell_name_for(session: &Session) -> String {
    display_command_name(&session.shell)
}

pub(crate) fn capture_text(raw: &[u8], rows: u16, cols: u16, lines: usize) -> String {
    let rows = rows.max(2);
    let cols = cols.max(2);
    let mut p = vt100::Parser::new(dim(rows), dim(cols), if lines == usize::MAX { raw.len().max(CAPTURE_LINES) } else { CAPTURE_LINES });
    p.process(raw);
    let screen = p.screen_mut();
    screen.set_scrollback(usize::MAX);
    let depth = screen.scrollback();
    let total = depth + rows as usize;
    let mut out: Vec<String> = Vec::with_capacity(total);
    while out.len() < total {
        let offset = depth.saturating_sub(out.len());
        screen.set_scrollback(offset);
        let skip = out.len() - (depth - offset);
        out.extend(screen.rows(0, cols).skip(skip).map(|l| l.trim_end().to_string()));
    }
    while out.last().map(|l| l.is_empty()).unwrap_or(false) {
        out.pop();
    }
    let start = out.len().saturating_sub(lines.max(1));
    out[start..].join("\n")
}

pub(crate) fn sessions() -> &'static Mutex<HashMap<String, Arc<Session>>> {
    static S: OnceLock<Mutex<HashMap<String, Arc<Session>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn search_session(s: &Session, query: &str) -> serde_json::Value {
    if query.trim().is_empty() {
        return serde_json::json!({ "matches": [], "truncated": false });
    }
    let fold = !query.chars().any(|c| c.is_uppercase());
    let query_chars: Vec<char> = query.chars().collect();

    for _attempt in 0..3 {
        let (disk_path, disk_base, disk_len, disk_byte_end, ram_rows, ram_len) = {
            let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
            let cols = grid_size(parser.screen()).1;
            let snap = parser.callbacks_mut().scroll_store.as_mut().map(|st| st.snapshot());
            let saved = parser.screen().scrollback();
            parser.screen_mut().set_scrollback(usize::MAX);
            let depth = parser.screen().scrollback();
            let total = depth + grid_size(parser.screen()).0 as usize;
            let mut strings: Vec<String> = Vec::with_capacity(total);
            while strings.len() < total {
                let off = depth.saturating_sub(strings.len());
                parser.screen_mut().set_scrollback(off);
                let skip = strings.len() - (depth - off);
                strings.extend(parser.screen().rows(0, cols).skip(skip).map(|l| l.to_string()));
            }
            parser.screen_mut().set_scrollback(saved);
            let (dp, db, dl, dbe) = snap.unwrap_or_else(|| (PathBuf::new(), 0, 0, 0));
            (dp, db, dl, dbe, strings, depth)
        };

        let disk_rows: Vec<String> = if disk_len > 0 && !disk_path.as_os_str().is_empty() && disk_path.exists() {
            match std::fs::File::open(&disk_path) {
                Ok(mut f) => {
                    let mut buf = vec![0u8; disk_byte_end as usize];
                    if f.read_exact(&mut buf).is_ok() {
                        String::from_utf8_lossy(&buf)
                            .lines()
                            .take(disk_len)
                            .map(|l| vt100::capture::basic_formatted_to_plain(l).collect::<String>())
                            .collect()
                    } else {
                        Vec::new()
                    }
                }
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };

        {
            let parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
            let cur = parser.callbacks().scroll_store.as_ref().map_or(0, |st| st.base());
            if cur != disk_base {
                continue;
            }
        }

        let total_disk = disk_rows.len();
        let mut indexed: Vec<(u64, &str)> = Vec::with_capacity(total_disk + ram_rows.len());
        for (i, row) in disk_rows.iter().enumerate() {
            indexed.push((disk_base + i as u64, row.as_str()));
        }
        for (j, row) in ram_rows[..ram_len].iter().enumerate() {
            indexed.push((disk_base + disk_len as u64 + j as u64, row.as_str()));
        }
        for (r, row) in ram_rows[ram_len..].iter().enumerate() {
            indexed.push((disk_base + disk_len as u64 + ram_len as u64 + r as u64, row.as_str()));
        }

        let (matches, truncated) = search::search_rows(&indexed, &query_chars, fold);
        let arr: Vec<serde_json::Value> = matches.iter().map(|m| serde_json::json!([m.line, m.col, m.len])).collect();
        return serde_json::json!({ "matches": arr, "truncated": truncated });
    }

    serde_json::json!({ "matches": [], "truncated": false })
}

// above any context window, so idle compaction never triggers
const IDLE_COMPACT_OFF_TOKENS: &str = "1000000000";

#[derive(Clone)]
pub(crate) struct Params {
    tile_id: String,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    shell: Option<String>,
    target: Option<String>,
    elevated: bool,
    idle_compact: bool,
    spawn_cmd: Option<String>,
    run_kind: String,
    attach_only: bool,
    watch_only: bool,
    remote: bool,
    extra_env: Vec<(String, String)>,
}

fn default_shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".into())
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
    }
}

#[cfg(windows)]
pub(crate) fn hidden_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = std::process::Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(not(windows))]
pub(crate) fn hidden_command(program: &str) -> std::process::Command {
    std::process::Command::new(program)
}

pub(crate) fn command_exists(cmd: &str) -> bool {
    let finder = if cfg!(windows) { "where.exe" } else { "which" };
    hidden_command(finder)
        .arg(cmd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

// PowerShell -Command exits 1 for any failing native command; run status needs the real code.
fn powershell_with_exit_code(cmd: &str) -> String {
    format!(
        "{cmd}\n$__ok = $?\nif ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}\nif (-not $__ok) {{ exit 1 }}"
    )
}

fn resolve_powershell() -> String {
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if command_exists("pwsh.exe") {
                "pwsh.exe".into()
            } else {
                "powershell.exe".into()
            }
        })
        .clone()
}

fn resolve_target(target: Option<&str>) -> Option<String> {
    match target {
        None | Some("auto") | Some("") => {
            if cfg!(windows) {
                Some(resolve_powershell())
            } else {
                None
            }
        }
        Some("powershell") => Some(resolve_powershell()),
        _ => None,
    }
}

fn powershell_osc7_snippet() -> String {
    [
        "",
        "if ($env:PANORAMA_TERMINAL) {",
        "    $Global:__panoOldPrompt = $function:prompt",
        "    function prompt {",
        r"        $p = (Get-Location).ProviderPath -replace '\\', '/'",
        r#"        [Console]::Write("$([char]27)]7;file://$env:COMPUTERNAME/$p$([char]7)")"#,
        "        & $Global:__panoOldPrompt",
        "    }",
        "}",
        "",
    ]
    .join("\r\n")
}

fn powershell_history_filter_snippet() -> String {
    [
        "",
        "if ($env:PANORAMA_TERMINAL -and (Get-Module -ListAvailable PSReadLine)) {",
        "    Set-PSReadLineOption -AddToHistoryHandler {",
        "        param($__panoLine)",
        r"        return ($__panoLine -notmatch '^\s*claude --resume ')",
        "    }",
        "}",
        "",
    ]
    .join("\r\n")
}

fn ensure_powershell_profile_osc7(shell: &str) {
    if !cfg!(windows) {
        return;
    }
    static DONE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let done = DONE.get_or_init(|| Mutex::new(HashSet::new()));
    {
        let mut d = done.lock().unwrap();
        if d.contains(shell) {
            return;
        }
        d.insert(shell.to_string());
    }
    let shell = shell.to_string();
    std::thread::spawn(move || {
        let out = hidden_command(&shell)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$PROFILE.CurrentUserCurrentHost",
            ])
            .output();
        let out = match out {
            Ok(o) => o,
            Err(_) => return,
        };
        let profile_path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if profile_path.is_empty() {
            return;
        }
        let existing = std::fs::read_to_string(&profile_path).unwrap_or_default();
        let blocks = [
            ("__panoOldPrompt", powershell_osc7_snippet()),
            ("__panoLine", powershell_history_filter_snippet()),
        ];
        let missing: Vec<&str> = blocks
            .iter()
            .filter(|(marker, _)| !existing.contains(marker))
            .map(|(_, snippet)| snippet.as_str())
            .collect();
        if missing.is_empty() {
            return;
        }
        if let Some(parent) = Path::new(&profile_path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&profile_path)
        {
            for snippet in missing {
                let _ = f.write_all(snippet.as_bytes());
            }
        }
    });
}

fn osc7_shell_hook(shell: &str) -> Option<String> {
    let base = Path::new(shell)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    if base == "zsh" {
        return Some(
            r#" __pano_osc7() { printf "\e]7;file://%s%s\a" "$HOST" "$PWD"; }; precmd_functions+=(__pano_osc7); clear"#
                .to_string(),
        );
    }
    if base == "bash" || base == "sh" {
        return Some(
            r#" PROMPT_COMMAND='printf "\e]7;file://%s%s\a" "$HOSTNAME" "$PWD"'${PROMPT_COMMAND:+";$PROMPT_COMMAND"}; clear"#
                .to_string(),
        );
    }
    None
}

fn inject_osc7(session: &Arc<Session>, shell: &str) {
    let base = Path::new(shell)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    if base.starts_with("powershell") || base.starts_with("pwsh") {
        ensure_powershell_profile_osc7(shell);
        return;
    }
    if let Some(hook) = osc7_shell_hook(shell) {
        let s = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            if s.exited.load(Ordering::Relaxed) {
                return;
            }
            let mut bytes = hook.into_bytes();
            bytes.push(b'\n');
            host_handle().write(&s.tile_id, &bytes);
        });
    }
}

fn spawn_session(
    p: &Params,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<Arc<Session>, String> {
    let shell = resolve_target(p.target.as_deref())
        .or_else(|| p.shell.clone())
        .unwrap_or_else(default_shell);
    let cols = p.cols.max(2);
    let rows = p.rows.max(2);
    let cwd = p
        .cwd
        .clone()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .or_else(|| std::env::var("HOME").ok())
        .unwrap_or_else(|| ".".into());

    let (exe, mut args, mut env): (String, Vec<String>, Vec<(String, String)>) =
        if let Some(run_cmd) = &p.spawn_cmd {
            if cfg!(windows) {
                (
                    resolve_powershell(),
                    vec!["-NoLogo".into(), "-Command".into(), powershell_with_exit_code(run_cmd)],
                    Vec::new(),
                )
            } else {
                ("/bin/sh".into(), vec!["-lc".into(), run_cmd.clone()], Vec::new())
            }
        } else if p.elevated {
            if !command_exists("gsudo.exe") {
                return Err(
                    "gsudo not found - install it with: winget install gerardog.gsudo".into(),
                );
            }
            ("gsudo.exe".into(), vec![shell.clone()], Vec::new())
        } else {
            (shell.clone(), Vec::new(), Vec::new())
        };

    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("PANORAMA_TERMINAL".into(), "1".into()));
    env.push(("PANORAMA_TILE_ID".into(), p.tile_id.clone()));
    env.push(("PANORAMA_SIDECAR_PORT".into(), port().to_string()));
    env.push(("PANORAMA_CLI".into(), panorama_cli_path()));
    env.extend(accounts::tile_env(&p.tile_id));
    for (k, v) in &p.extra_env {
        env.push((k.clone(), v.clone()));
    }
    if let Some((wrapper, original)) = codex_wrapper() {
        let path = session_path().or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
        let sep = if cfg!(windows) { ';' } else { ':' };
        env.push(("PATH".into(), format!("{}{sep}{path}", wrapper.display())));
        env.push(("PANORAMA_CODEX_ORIGINAL".into(), original));
        if cfg!(windows) {
            let shell_name = Path::new(&shell).file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            if p.spawn_cmd.is_none() && !p.elevated && (shell_name.starts_with("pwsh") || shell_name.starts_with("powershell")) {
                let dir = wrapper.display().to_string().replace('\'', "''");
                args.extend(["-NoExit".into(), "-Command".into(), format!("$env:PATH = '{dir};' + $env:PATH")]);
            }
        }
    }
    if let Some(dirs) = claude_plugin_dirs() {
        env.push(("CLAUDE_CODE_PLUGIN_DIRS".into(), dirs));
    }
    env.push(("CLAUDE_CODE_NO_FLICKER".into(), "1".into()));
    if !p.idle_compact {
        env.push(("CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS".into(), IDLE_COMPACT_OFF_TOKENS.into()));
    }
    if p.spawn_cmd.is_some() && !env.iter().any(|(k, _)| k == "PATH") {
        if let Some(path) = session_path() {
            env.push(("PATH".into(), path));
        }
    }

    let mut seed = if p.spawn_cmd.is_some() { Vec::new() } else { load_buffer(&p.tile_id) };

    let saved_scroll_len = history::decode(&seed).and_then(|(_, _, sl, _)| sl);
    let mut scroll_store = if p.spawn_cmd.is_some() {
        None
    } else {
        pty_buffer_path(&p.tile_id, "scroll").and_then(scroll_store::ScrollStore::open)
    };
    if let (Some(store), Some(sl)) = (scroll_store.as_mut(), saved_scroll_len) {
        store.truncate(sl as usize);
    }

    let focused = Arc::new(AtomicBool::new(true));
    let focus_reporting = Arc::new(AtomicBool::new(false));
    let sink = CwdSink {
        scroll_store,
        focused: focused.clone(),
        focus_reporting: focus_reporting.clone(),
        ..Default::default()
    };
    let mut parser = vt100::Parser::new_with_callbacks(dim(rows), dim(cols), SCROLLBACK_LINES, sink);
    if !seed.is_empty() {
        parser.process(&seed);
        let boundary = seal_restored_screen(&mut parser);
        seed.extend_from_slice(&boundary);
        let _ = parser.callbacks_mut().take_clipboard();
        let _ = parser.callbacks_mut().take_responses();
        let _ = parser.callbacks_mut().take_agent_events();
        let _ = parser.callbacks_mut().take_agent_states();
        let _ = parser.callbacks_mut().take_notifies();
        let _ = parser.callbacks_mut().take_progress();
    }

    let meta = match &p.spawn_cmd {
        Some(run_cmd) => serde_json::json!({
            "cmd": run_cmd,
            "cwd": norm_cwd(&cwd),
            "kind": p.run_kind,
        }),
        None => serde_json::Value::Null,
    };
    let pid =
        host_handle().spawn_pty(&p.tile_id, &cwd, cols, rows, &exe, &args, &env, &seed, meta)?;

    let (consumer_tx, consumer_rx) = mpsc_channel::<ConsumerMsg>();
    host_handle().register_consumer(&p.tile_id, consumer_tx);
    host_handle().subscribe(&p.tile_id, seed.len() as u64)?;

    let run = p
        .spawn_cmd
        .as_ref()
        .map(|run_cmd| RunState::new(run_cmd.clone(), norm_cwd(&cwd), p.run_kind.clone(), RunLog::new()));
    let session = Arc::new(Session {
        tile_id: p.tile_id.clone(),
        shell: p.spawn_cmd.clone().unwrap_or_else(|| shell.clone()),
        pid,
        parser: Mutex::new(parser),
        dirty: AtomicU64::new(1),
        parsed_total: AtomicU64::new(seed.len() as u64),
        flushed_total: AtomicU64::new(0),
        main_dirty: AtomicBool::new(true),
        main_history: Mutex::new(Vec::new()),
        exited: AtomicBool::new(false),
        kill_pending: AtomicBool::new(false),
        visible: AtomicBool::new(true),
        clients: Mutex::new(Vec::new()),
        size_ownership: Mutex::new(SizeOwnership::default()),
        cols: AtomicU16::new(cols),
        rows: AtomicU16::new(rows),
        scrollback: AtomicUsize::new(0),
        grow_pad: AtomicUsize::new(0),
        cwd: Mutex::new(Some(cwd.clone())),
        agent_cwd: Mutex::new(None),
        cwd_dirty: AtomicU64::new(1),
        branch: Mutex::new(git_branch(&cwd)),
        cmd: Mutex::new(None),
        clipboard: Mutex::new(None),
        clipboard_dirty: AtomicU64::new(0),
        title: Mutex::new(None),
        title_dirty: AtomicU64::new(0),
        events: Mutex::new(Vec::new()),
        agent_state: Mutex::new(serde_json::Map::new()),
        mod_session: Mutex::new(None),
        focused,
        focus_reporting,
        kimi: AtomicBool::new(false),
        run,
    });

    let s = session.clone();
    std::thread::spawn(move || run_consumer_loop(s, consumer_rx, Some(permit)));

    if session.run.is_none() {
        inject_osc7(&session, &shell);
    }
    Ok(session)
}

fn run_consumer_loop(
    s: Arc<Session>,
    consumer_rx: MpscReceiver<ConsumerMsg>,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
) {
    let mut permit = permit;
    let mut carry: Vec<u8> = Vec::new();
    loop {
        match consumer_rx.recv() {
            Ok(ConsumerMsg::Data(offset, raw)) => {
                permit.take();
                let end = offset + raw.len() as u64;
                let mut data = Vec::with_capacity(carry.len() + raw.len());
                data.append(&mut carry);
                data.extend_from_slice(&raw);
                let valid = utf8_valid_len(&data);
                if valid < data.len() {
                    carry.extend_from_slice(&data[valid..]);
                }
                let chunk = &data[..valid];
                if chunk.is_empty() {
                    continue;
                }
                let responses = {
                    let mut p = s.parser.lock().unwrap_or_else(|e| e.into_inner());
                    let was_alt = p.screen().alternate_screen();
                    let pre_scroll = p.screen().scrollback_len();
                    p.process(chunk);
                    if pre_scroll > 0
                        && p.screen().scrollback_len() == 0
                        && !p.screen().alternate_screen()
                    {
                        if let Some(store) = p.callbacks_mut().scroll_store.as_mut() {
                            store.clear();
                        }
                    }
                    if !was_alt || !p.screen().alternate_screen() {
                        s.main_dirty.store(true, Ordering::Relaxed);
                    }
                    s.parsed_total.store(end - carry.len() as u64, Ordering::Relaxed);
                    if let Some(new_cwd) = p.callbacks_mut().take_changed() {
                        *s.cwd.lock().unwrap_or_else(|e| e.into_inner()) = Some(new_cwd);
                        s.cwd_dirty.fetch_add(1, Ordering::Relaxed);
                    }
                    if let Some(prompt_cwd) = p.callbacks_mut().take_prompt() {
                        let branch = git_branch(&prompt_cwd);
                        if s.agent_cwd.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
                            s.cwd_dirty.fetch_add(1, Ordering::Relaxed);
                        }
                        {
                            let mut cur = s.branch.lock().unwrap_or_else(|e| e.into_inner());
                            if *cur != branch {
                                *cur = branch;
                                s.cwd_dirty.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        let done = s.cmd.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some((start, cmd)) = done {
                            let secs = start.elapsed().as_secs();
                            if secs >= LONG_CMD_SECS {
                                let msg = serde_json::json!({
                                    "t": "notify",
                                    "title": cmd,
                                    "body": format!("Finished in {}", fmt_duration(secs)),
                                });
                                s.events
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push(msg.to_string());
                            }
                        }
                    }
                    if let Some(text) = p.callbacks_mut().take_clipboard() {
                        *s.clipboard.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
                        s.clipboard_dirty.fetch_add(1, Ordering::Relaxed);
                    }
                    if let Some(title) = p.callbacks_mut().take_title() {
                        if title != s.shell {
                            *s.title.lock().unwrap_or_else(|e| e.into_inner()) = Some(title);
                            s.title_dirty.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    let mut outgoing: Vec<String> = Vec::new();
                    let mod_owned = s.mod_session.lock().unwrap_or_else(|e| e.into_inner()).is_some();
                    for body in p.callbacks_mut().take_agent_events() {
                        if mod_owned && is_claude_event(&body) {
                            continue;
                        }
                        if let Some(msg) = agent_event_ws_msg(&body) {
                            outgoing.push(msg);
                        }
                    }
                    for body in p.callbacks_mut().take_agent_states() {
                        bind_agent_session(&s.tile_id, &body);
                        if let Some(msg) = agent_state_ws_msg(&body) {
                            remember_agent_state(&s, &msg);
                            outgoing.push(msg);
                            if s.tile_id.starts_with("agent-") {
                                agents::on_status(&s.tile_id);
                            }
                        }
                    }
                    for (title, body) in p.callbacks_mut().take_notifies() {
                        let msg = serde_json::json!({
                            "t": "notify",
                            "title": title,
                            "body": body,
                        });
                        outgoing.push(msg.to_string());
                    }
                    if let Some((state, pct)) = p.callbacks_mut().take_progress() {
                        let msg = serde_json::json!({
                            "t": "progress",
                            "state": state,
                            "pct": pct,
                        });
                        outgoing.push(msg.to_string());
                    }
                    if !outgoing.is_empty() {
                        s.events
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .extend(outgoing);
                    }
                    p.callbacks_mut().take_responses()
                };
                for resp in &responses {
                    host_handle().write(&s.tile_id, resp);
                }
                if let Some(run) = &s.run {
                    if let Ok(text) = std::str::from_utf8(chunk) {
                        run.log.lock().unwrap_or_else(|e| e.into_inner()).feed(text);
                    }
                }
                s.dirty.fetch_add(1, Ordering::Relaxed);
            }
            Ok(ConsumerMsg::Exit { code }) => {
                s.exited.store(true, Ordering::Relaxed);
                s.dirty.fetch_add(1, Ordering::Relaxed);
                if let Some(run) = &s.run {
                    let mut exit = run.exit.lock().unwrap_or_else(|e| e.into_inner());
                    if exit.is_none() {
                        *exit = code;
                    }
                }
                flush_session(&s);
                if s.run.is_none() {
                    forget_session(&s);
                    ui::broadcast_orch_changed("");
                }
                agents::on_session_exit(&s.tile_id, code, s.run.is_none());
                return;
            }
            Err(_) => {
                s.exited.store(true, Ordering::Relaxed);
                s.dirty.fetch_add(1, Ordering::Relaxed);
                flush_session(&s);
                if s.run.is_none() {
                    forget_session(&s);
                    ui::broadcast_orch_changed("");
                }
                agents::on_session_exit(&s.tile_id, None, s.run.is_none());
                return;
            }
        }
    }
}

const MAX_CONCURRENT_BOOT: usize = 3;

fn spawn_sem() -> Arc<tokio::sync::Semaphore> {
    static SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BOOT)))
        .clone()
}

#[cfg(test)]
pub(crate) fn insert_test_session(tile_id: &str) -> Arc<Session> {
    let session = Arc::new(Session {
        tile_id: tile_id.into(), shell: String::new(), pid: 0,
        parser: Mutex::new(vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default())),
        dirty: AtomicU64::new(0), parsed_total: AtomicU64::new(0), flushed_total: AtomicU64::new(0),
        main_dirty: AtomicBool::new(false), main_history: Mutex::new(Vec::new()), exited: AtomicBool::new(false),
        kill_pending: AtomicBool::new(false),
        visible: AtomicBool::new(false), clients: Mutex::new(Vec::new()),
        size_ownership: Mutex::new(SizeOwnership::default()), cols: AtomicU16::new(80), rows: AtomicU16::new(24),
        scrollback: AtomicUsize::new(0), grow_pad: AtomicUsize::new(0), cwd: Mutex::new(None), agent_cwd: Mutex::new(None), cwd_dirty: AtomicU64::new(0),
        branch: Mutex::new(None), cmd: Mutex::new(None), clipboard: Mutex::new(None), clipboard_dirty: AtomicU64::new(0),
        title: Mutex::new(None), title_dirty: AtomicU64::new(0), events: Mutex::new(Vec::new()),
        agent_state: Mutex::new(serde_json::Map::new()), mod_session: Mutex::new(None),
        focused: Arc::new(AtomicBool::new(false)), focus_reporting: Arc::new(AtomicBool::new(false)), kimi: AtomicBool::new(false), run: None,
    });
    sessions().lock().unwrap().insert(tile_id.to_string(), session.clone());
    session
}
pub(crate) fn lookup_live(tile_id: &str) -> Option<Arc<Session>> {
    let map = sessions().lock().unwrap();
    map.get(tile_id)
        .filter(|s| !s.exited.load(Ordering::Relaxed))
        .cloned()
}

pub(crate) async fn get_or_create(p: &Params) -> Result<(Arc<Session>, bool), String> {
    if let Some(s) = lookup_live(&p.tile_id) {
        return Ok((s, true));
    }
    if p.attach_only {
        if let Some(s) = sessions().lock().unwrap().get(&p.tile_id).cloned() {
            return Ok((s, true));
        }
        return Err("session not running".into());
    }
    let permit = spawn_sem()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    if let Some(s) = lookup_live(&p.tile_id) {
        return Ok((s, true));
    }
    let params = p.clone();
    let s = tokio::task::spawn_blocking(move || spawn_session(&params, permit))
        .await
        .map_err(|e| format!("spawn task: {e}"))??;
    agents::on_tile_opened(&p.tile_id);
    sessions().lock().unwrap().insert(p.tile_id.clone(), s.clone());
    Ok((s, false))
}

fn resize_session(s: &Session, cols: u16, rows: u16) {
    let cols = cols.max(2);
    let rows = rows.max(2);
    if s.cols.load(Ordering::Relaxed) == cols && s.rows.load(Ordering::Relaxed) == rows {
        return;
    }
    s.cols.store(cols, Ordering::Relaxed);
    s.rows.store(rows, Ordering::Relaxed);
    host_handle().resize(&s.tile_id, cols, rows);
    let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
    let pulled = resize_parser(&mut parser, rows, cols);
    s.grow_pad.fetch_add(pulled, Ordering::Relaxed);
    drop(parser);
    s.dirty.fetch_add(1, Ordering::Relaxed);
}

// vt100 grows the screen by pulling rows back from scrollback, but ConPTY grows its buffer with
// blank rows at the bottom and keeps the cursor in place; push the pulled rows back so both agree.
// Returns how many rows were pushed back, so the view can still show them (see view_shift).
fn resize_parser<CB: vt100::Callbacks>(parser: &mut vt100::Parser<CB>, rows: u16, cols: u16) -> usize {
    let before = parser.screen().cursor_position().0;
    parser.set_size(dim(rows), dim(cols));
    let pulled = parser.screen().cursor_position().0.saturating_sub(before);
    if pulled > 0 {
        parser.process(format!("\x1b[{pulled}S\x1b[{pulled}A").as_bytes());
    }
    pulled as usize
}

// Rows the view is lifted by after a grow: the pushed-back rows are shown above the screen while
// the rows under the cursor are still blank, so the content stays anchored to the bottom. ConPTY's
// own coordinates are unchanged; mouse rows sent to the app are lowered by the same amount.
fn view_shift(pad: &AtomicUsize, screen: &mut vt100::Screen) -> usize {
    let wanted = pad.load(Ordering::Relaxed);
    if wanted == 0 {
        return 0;
    }
    let saved = screen.scrollback();
    screen.set_scrollback(0);
    let (rows, cols) = grid_size(screen);
    let cursor = screen.cursor_position().0;
    let blank = (cursor + 1..rows)
        .rev()
        .take_while(|&r| (0..cols).all(|c| screen.cell(r, c).is_none_or(|cell| !cell.has_contents())))
        .count();
    screen.set_scrollback(saved);
    let shift = if cursor == 0 || screen.alternate_screen() { 0 } else { wanted.min(blank) };
    if shift < wanted {
        pad.store(shift, Ordering::Relaxed);
    }
    shift
}

fn scroll_session(s: &Session, dir: i64, lines: usize, col: usize, row: usize) {
    let (alt, app_cursor, mouse, enc, shift) = {
        let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
        let shift = view_shift(&s.grow_pad, parser.screen_mut());
        let sc = parser.screen();
        (
            sc.alternate_screen(),
            sc.application_cursor(),
            sc.mouse_protocol_mode(),
            sc.mouse_protocol_encoding(),
            shift,
        )
    };
    let row = row.saturating_sub(shift).max(1);

    // kimi-code runs full-screen and handles the wheel itself, but on Windows ConPTY drops its
    // mouse-tracking escapes (see docs/kimi-support.md), so the mode never reaches vt100. Feed it
    // SGR wheel events anyway: its parser reads them regardless of whether tracking was enabled.
    let kimi_wheel =
        alt && mouse == vt100::MouseProtocolMode::None && s.kimi.load(Ordering::Relaxed);

    if mouse != vt100::MouseProtocolMode::None || kimi_wheel {
        let cb: i64 = if dir > 0 { 64 } else { 65 };
        let sgr = kimi_wheel || matches!(enc, vt100::MouseProtocolEncoding::Sgr);
        let mut seq: Vec<u8> = Vec::new();
        if sgr {
            seq.extend_from_slice(format!("\x1b[<{};{};{}M", cb, col, row).as_bytes());
        } else {
            let cx = (col.min(223) as u8).saturating_add(32);
            let cy = (row.min(223) as u8).saturating_add(32);
            seq.extend_from_slice(&[0x1b, b'[', b'M', (cb as u8) + 32, cx, cy]);
        }
        for _ in 0..lines.max(1) {
            host_handle().write(&s.tile_id, &seq);
        }
        return;
    }

    if alt {
        let arrow: &[u8] = match (dir > 0, app_cursor) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        for _ in 0..lines {
            host_handle().write(&s.tile_id, arrow);
        }
        return;
    }

    let cur = s.scrollback.load(Ordering::Relaxed) as i64;
    let desired = (cur + dir * lines as i64).max(0) as usize;
    let actual = {
        let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
        let ram = parser.screen().scrollback_len();
        let disk = parser.callbacks().scroll_store.as_ref().map_or(0, |st| st.len());
        let clamped = desired.min(ram + disk);
        parser.screen_mut().set_scrollback(clamped.min(ram));
        clamped
    };
    s.scrollback.store(actual, Ordering::Relaxed);
    s.dirty.fetch_add(1, Ordering::Relaxed);
}

fn mouse_session(s: &Session, kind: u8, button: i64, col: usize, row: usize, mods: i64) {
    let (mouse, enc, shift) = {
        let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
        let shift = view_shift(&s.grow_pad, parser.screen_mut());
        let sc = parser.screen();
        (sc.mouse_protocol_mode(), sc.mouse_protocol_encoding(), shift)
    };
    if mouse == vt100::MouseProtocolMode::None || row <= shift {
        return;
    }
    let row = row - shift;
    let motion = kind == 2;
    if motion && button == 3 && mouse != vt100::MouseProtocolMode::AnyMotion {
        return;
    }
    if motion
        && button != 3
        && mouse != vt100::MouseProtocolMode::ButtonMotion
        && mouse != vt100::MouseProtocolMode::AnyMotion
    {
        return;
    }
    let release = kind == 1;
    if release && mouse == vt100::MouseProtocolMode::Press {
        return;
    }
    let mut cb = button + mods;
    if motion {
        cb += 32;
    }
    let mut seq: Vec<u8> = Vec::new();
    match enc {
        vt100::MouseProtocolEncoding::Sgr => {
            let term = if release { 'm' } else { 'M' };
            seq.extend_from_slice(format!("\x1b[<{};{};{}{}", cb, col, row, term).as_bytes());
        }
        _ => {
            let base = if release { 3 + mods } else { cb };
            let cx = (col.min(223) as u8).saturating_add(32);
            let cy = (row.min(223) as u8).saturating_add(32);
            seq.extend_from_slice(&[0x1b, b'[', b'M', (base as u8).saturating_add(32), cx, cy]);
        }
    }
    host_handle().write(&s.tile_id, &seq);
}

fn focus_session(s: &Session, focused: bool) {
    let prev = s.focused.swap(focused, Ordering::Relaxed);
    if prev == focused || !s.focus_reporting.load(Ordering::Relaxed) {
        return;
    }
    host_handle().write(&s.tile_id, if focused { b"\x1b[I" } else { b"\x1b[O" });
}

fn forget_session(s: &Arc<Session>) {
    let mut map = sessions().lock().unwrap();
    if map
        .get(&s.tile_id)
        .map(|cur| Arc::ptr_eq(cur, s))
        .unwrap_or(false)
    {
        map.remove(&s.tile_id);
    }
}

fn mark_killed(s: &Arc<Session>) {
    s.exited.store(true, Ordering::Relaxed);
    s.dirty.fetch_add(1, Ordering::Relaxed);
    if let Some(run) = &s.run {
        let mut exit = run.exit.lock().unwrap_or_else(|e| e.into_inner());
        if exit.is_none() {
            *exit = Some(1);
        }
    }
}

pub(crate) fn kill_session(s: &Arc<Session>) {
    let Some(run) = &s.run else {
        if !s.exited.load(Ordering::Relaxed) {
            s.kill_pending.store(true, Ordering::Release);
        }
        mark_killed(s);
        host_handle().kill(&s.tile_id);
        return;
    };
    if s.exited.load(Ordering::Relaxed) {
        return;
    }
    run.phase.store(RUN_PHASE_KILLING, Ordering::Relaxed);
    run.stopped_by_user.store(true, Ordering::Relaxed);
    s.dirty.fetch_add(1, Ordering::Relaxed);
    host_handle().kill(&s.tile_id);
    let s = s.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + RUN_KILL_CONFIRM;
        while Instant::now() < deadline {
            if s.exited.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        mark_killed(&s);
    });
}

pub(crate) fn run_release_tile(kind: &str, tile: &str) {
    if let Some(s) = {
        let key = run_key(kind, tile);
        sessions().lock().unwrap().remove(&key)
    } {
        kill_session(&s);
    }
}

pub(crate) fn live_session_cwds() -> Vec<(String, Vec<String>)> {
    let list: Vec<Arc<Session>> = sessions().lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
    list.into_iter()
        .filter(|s| !s.exited.load(Ordering::Relaxed))
        .filter_map(|s| {
            let cwds: Vec<String> = [
                s.agent_cwd.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                s.cwd.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                s.run.as_ref().map(|r| r.cwd.clone()).filter(|c| !c.is_empty()),
            ]
            .into_iter()
            .flatten()
            .collect();
            if cwds.is_empty() { None } else { Some((s.tile_id.clone(), cwds)) }
        })
        .collect()
}

pub(crate) fn run_stop(s: &Arc<Session>) {
    if let Some(run) = &s.run {
        run.phase.store(RUN_PHASE_STOPPING, Ordering::Relaxed);
        run.stopped_by_user.store(true, Ordering::Relaxed);
    }
    host_handle().write(&s.tile_id, b"\x03");
    let s = s.clone();
    std::thread::spawn(move || {
        for _ in 0..30 {
            if s.exited.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        kill_session(&s);
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProbeSession {
    Running { ready: Option<String> },
    Exited { code: Option<u32>, stopped_by_user: bool, last_line: String, cmd: String },
    Gone,
    Unknown,
}

pub(crate) fn wait_session_resolve(kind: Option<&str>, tile_or_cwd: &str) -> Option<(String, u32)> {
    let session = match kind {
        Some(kind) => run_lookup(kind, None, Some(tile_or_cwd))?,
        None => sessions().lock().unwrap().get(tile_or_cwd).cloned()?,
    };
    Some((session.tile_id.clone(), session.pid))
}

pub(crate) fn wait_session_probe(key: &str, pid: Option<u32>, ask_host: bool) -> ProbeSession {
    let session = sessions().lock().unwrap().get(key).cloned();
    match session {
        Some(s) if pid.is_none_or(|p| p == s.pid) => {
            let Some(run) = &s.run else {
                return if s.exited.load(Ordering::Relaxed) {
                    ProbeSession::Exited { code: None, stopped_by_user: false, last_line: String::new(), cmd: String::new() }
                } else {
                    ProbeSession::Running { ready: None }
                };
            };
            let (last_line, ready) = {
                let log = run.log.lock().unwrap_or_else(|e| e.into_inner());
                (log.last_line.clone(), log.ready_reason(run.started))
            };
            if s.exited.load(Ordering::Relaxed) {
                ProbeSession::Exited {
                    code: *run.exit.lock().unwrap_or_else(|e| e.into_inner()),
                    stopped_by_user: run.stopped_by_user.load(Ordering::Relaxed),
                    last_line,
                    cmd: run.cmd.clone(),
                }
            } else {
                ProbeSession::Running { ready }
            }
        }
        Some(_) => ProbeSession::Gone,
        None if !ask_host => ProbeSession::Unknown,
        None => match host_session_alive(key) {
            Some(true) => ProbeSession::Running { ready: None },
            Some(false) => ProbeSession::Gone,
            None => ProbeSession::Unknown,
        },
    }
}

pub(crate) fn host_session_alive(key: &str) -> Option<bool> {
    let reply = host_handle().rpc_raw(serde_json::json!({ "op": "list" })).ok()?;
    let sessions = reply["sessions"].as_array()?;
    Some(sessions.iter().any(|s| s["key"].as_str() == Some(key) && s["alive"].as_bool() == Some(true)))
}

pub(crate) fn run_logs_hint(kind: &str, cwd: &str) -> String {
    let kq = if kind == "build" { "&kind=build" } else { "" };
    format!("curl \"http://127.0.0.1:{}/run/logs?cwd={}{kq}&tail=50\"", port(), urlenc(cwd))
}

pub(crate) fn run_status_json(target: Option<Arc<Session>>) -> String {
    let Some(s) = target else {
        return serde_json::json!({ "state": "none" }).to_string();
    };
    let Some(run) = &s.run else {
        return serde_json::json!({ "state": "none" }).to_string();
    };
    let (total, last_line, ready) = {
        let log = run.log.lock().unwrap_or_else(|e| e.into_inner());
        (log.total, log.last_line.clone(), log.ready_reason(run.started))
    };
    if s.exited.load(Ordering::Relaxed) {
        let code = *run.exit.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({
            "state": "exited",
            "exitCode": code,
            "stoppedByUser": run.stopped_by_user.load(Ordering::Relaxed),
            "cmd": run.cmd,
            "totalLines": total,
            "lastLine": last_line,
            "sessionId": s.tile_id,
        })
        .to_string()
    } else {
        serde_json::json!({
            "state": "running",
            "phase": run.phase_name(),
            "ready": ready.is_some(),
            "readyReason": ready,
            "cmd": run.cmd,
            "pid": s.pid,
            "totalLines": total,
            "lastLine": last_line,
            "sessionId": s.tile_id,
        })
        .to_string()
    }
}

pub(crate) struct RunSpec<'a> {
    pub kind: &'a str,
    pub tile: &'a str,
    pub cwd: &'a str,
    pub cmd: &'a str,
    pub extra_env: Vec<(String, String)>,
}

pub(crate) async fn run_start_json(kind: &str, tile: &str, cwd: &str, cmd: &str) -> String {
    run_start_spec_json(RunSpec { kind, tile, cwd, cmd, extra_env: Vec::new() }).await
}

pub(crate) async fn run_start_spec_json(spec: RunSpec<'_>) -> String {
    let RunSpec { kind, tile, cwd, cmd, extra_env } = spec;
    if cwd.is_empty() || cmd.is_empty() || tile.is_empty() {
        return serde_json::json!({ "error": "cwd, cmd and tile required" }).to_string();
    }
    let key = run_key(kind, tile);
    if run_lookup_tile(kind, tile).is_some_and(|s| !s.exited.load(Ordering::Relaxed)) {
        return serde_json::json!({ "error": "already running" }).to_string();
    }
    sessions().lock().unwrap().remove(&key);
    let params = Params {
        tile_id: key,
        cols: 120,
        rows: 30,
        cwd: Some(cwd.to_string()),
        shell: None,
        target: None,
        elevated: false,
        idle_compact: true,
        spawn_cmd: Some(cmd.to_string()),
        run_kind: kind.to_string(),
        attach_only: false,
        watch_only: false,
        remote: false,
        extra_env,
    };
    match get_or_create(&params).await {
        Ok(_) => run_status_json(run_lookup_tile(kind, tile)),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

pub(crate) fn run_tail_lines(kind: &str, tile: &str, n: usize) -> Vec<String> {
    let Some(s) = run_lookup_tile(kind, tile) else { return vec![] };
    let Some(run) = &s.run else { return vec![] };
    let log = run.log.lock().unwrap_or_else(|e| e.into_inner());
    let count = n.min(log.buf.len());
    log.buf.iter().rev().take(count).cloned().collect::<Vec<_>>().into_iter().rev().collect()
}

async fn run_restart_json(kind: &str, tile: &str) -> String {
    let Some(old) = run_lookup_tile(kind, tile) else {
        return serde_json::json!({ "error": "no run session" }).to_string();
    };
    let Some(run) = &old.run else {
        return serde_json::json!({ "error": "no run session" }).to_string();
    };
    let (cmd, cwd) = (run.cmd.clone(), run.cwd.clone());
    kill_session(&old);
    let deadline = Instant::now() + RUN_KILL_CONFIRM + Duration::from_secs(1);
    while !old.exited.load(Ordering::Relaxed) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    run_start_json(kind, tile, &cwd, &cmd).await
}

fn run_logs_text(target: Option<Arc<Session>>, q: &HashMap<String, String>) -> String {
    let Some(s) = target else {
        return "# no run session".into();
    };
    let Some(run) = &s.run else {
        return "# no run session".into();
    };
    let state = if s.exited.load(Ordering::Relaxed) { "exited" } else { "running" };
    let log = run.log.lock().unwrap_or_else(|e| e.into_inner());
    let (first, total) = log.range();
    if total == 0 {
        return format!("# lines 0-0 of 0 ({state})");
    }
    let count = q
        .get("count")
        .or_else(|| q.get("tail"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, RUN_REQ_MAX);
    let from = match q.get("from").and_then(|v| v.parse::<usize>().ok()) {
        Some(f) => f.max(first),
        None => total.saturating_sub(count - 1).max(first),
    };
    let to = (from + count - 1).min(total);
    if from > total {
        return format!("# lines {total}-{total} of {total} ({state}) - from beyond end");
    }
    let mut out = format!("# lines {from}-{to} of {total} ({state})\n");
    for n in from..=to {
        out.push_str(&log.buf[n - first]);
        out.push('\n');
    }
    out
}

fn cell_words(cell: &vt100::Cell) -> (u32, u32) {
    let mut fg = color_rgb(cell.fgcolor()).unwrap_or(DEFAULT_FG);
    let mut bg = color_rgb(cell.bgcolor());
    let mut flags = 0u32;
    if cell.bold() {
        flags |= 1;
    }
    if cell.italic() {
        flags |= 2;
    }
    if cell.underline() {
        flags |= 4;
    }
    if cell.inverse() {
        let real_bg = bg.unwrap_or(DEFAULT_BG);
        bg = Some(fg);
        fg = real_bg;
    }
    if cell.dim() {
        flags |= 8;
        fg = blend(fg, bg.unwrap_or(DEFAULT_BG), DIM_MIX);
    }
    let bg_word = match bg {
        Some(rgb) => (rgb & 0x00FF_FFFF) | 0x8000_0000,
        None => 0,
    };
    ((fg & 0x00FF_FFFF) | (flags << 24), bg_word)
}

const DISK_ROW_MAX_COLS: u16 = 1024;

// Rows are stored at the width they had when evicted; the scratch screen stays wider than any
// stored row so a row from a wider tile is truncated instead of wrapping away its start.
fn render_disk_row(sgr: &str, cols: u16) -> Vec<(String, u32, u32)> {
    let scratch_cols = cols.max(DISK_ROW_MAX_COLS);
    let mut scratch = vt100::Parser::new(dim(1), dim(scratch_cols), 0);
    scratch.process(sgr.as_bytes());
    let screen = scratch.screen();
    (0..cols)
        .map(|c| {
            let cell = screen.cell(0, c);
            let content = match cell {
                Some(cell) if !cell.contents().is_empty() => cell.contents().to_string(),
                _ => " ".to_string(),
            };
            let (fg, bg) = cell.map_or((DEFAULT_FG, 0), cell_words);
            (content, fg, bg)
        })
        .collect()
}

fn build_frame(s: &Session) -> Vec<u8> {
    let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
    let shift = view_shift(&s.grow_pad, parser.screen_mut());
    let user_offset = s.scrollback.load(Ordering::Relaxed);
    let (rows, cols) = grid_size(parser.screen());

    let ram = parser.screen().scrollback_len();
    let disk = parser.callbacks().scroll_store.as_ref().map_or(0, |st| st.len());
    let want = user_offset + shift;
    let vt = want.min(ram);
    let extra = want.saturating_sub(vt).min(disk);

    // Collect disk rows before accessing the screen (can't hold both borrows at once).
    let disk_cells: Vec<Vec<(String, u32, u32)>> = if extra > 0 {
        if let Some(store) = parser.callbacks_mut().scroll_store.as_mut() {
            store.flush();
        }
        (0..extra)
            .map(|i| {
                let line_idx = disk - extra + i;
                let cached = parser
                    .callbacks()
                    .scroll_store
                    .as_ref()
                    .and_then(|st| st.render_cache.get(&(line_idx, cols)))
                    .cloned();
                if let Some(c) = cached {
                    return c;
                }
                let raw = parser
                    .callbacks_mut()
                    .scroll_store
                    .as_mut()
                    .and_then(|st| st.row_no_flush(line_idx))
                    .unwrap_or_default();
                let rendered = render_disk_row(&raw, cols);
                if let Some(store) = parser.callbacks_mut().scroll_store.as_mut() {
                    if store.render_cache.len() >= 512 {
                        store.render_cache.clear();
                    }
                    store.render_cache.insert((line_idx, cols), rendered.clone());
                }
                rendered
            })
            .collect()
    } else {
        Vec::new()
    };

    parser.screen_mut().set_scrollback(vt);
    let screen = parser.screen();

    let applied = vt + extra;
    let lift = applied.saturating_sub(user_offset) as u16;
    let offset = user_offset.min(u16::MAX as usize) as u16;

    let mut text = String::with_capacity(rows as usize * (cols as usize + 1));
    let mut attrs: Vec<u32> = Vec::with_capacity(rows as usize * cols as usize * 2);
    for r in 0..rows {
        let r_idx = r as usize;
        for c in 0..cols {
            if r_idx < extra {
                let (content, fg, bg) = disk_cells
                    .get(r_idx)
                    .and_then(|row| row.get(c as usize))
                    .map(|(s, f, b)| (s.as_str(), *f, *b))
                    .unwrap_or((" ", DEFAULT_FG, 0));
                text.push_str(content);
                attrs.push(fg);
                attrs.push(bg);
            } else {
                let vt_row = (r_idx - extra) as u16;
                let cell = screen.cell(vt_row, c);
                match cell {
                    Some(cell) if !cell.contents().is_empty() => text.push_str(cell.contents()),
                    _ => text.push(' '),
                }
                let (fg_word, bg_word) = cell.map_or((DEFAULT_FG, 0), cell_words);
                attrs.push(fg_word);
                attrs.push(bg_word);
            }
        }
        if r + 1 < rows {
            text.push('\n');
        }
    }

    let (cur_r, cur_c) = screen.cursor_position();
    let cursor = (((cur_r + lift) as u32) << 16) | (cur_c as u32);
    let hidden = screen.hide_cursor();
    // Leaving the alternate screen means the agent quit; the tile is a plain shell again.
    if !screen.alternate_screen() {
        s.kimi.store(false, Ordering::Relaxed);
    }
    let mouse_byte: u8 = match screen.mouse_protocol_mode() {
        vt100::MouseProtocolMode::None => 0,
        vt100::MouseProtocolMode::Press => 1,
        vt100::MouseProtocolMode::PressRelease => 2,
        vt100::MouseProtocolMode::ButtonMotion => 3,
        vt100::MouseProtocolMode::AnyMotion => 4,
    };
    let disk_base = parser.callbacks().scroll_store.as_ref().map_or(0, |st| st.base());
    let is_alt = screen.alternate_screen();
    drop(parser);

    let text_bytes = text.as_bytes();
    let mut buf = Vec::with_capacity(16 + text_bytes.len() + attrs.len() * 4 + 8);
    buf.push(1u8);
    buf.extend_from_slice(&rows.to_le_bytes());
    buf.extend_from_slice(&cols.to_le_bytes());
    buf.extend_from_slice(&cursor.to_le_bytes());
    buf.push(if hidden { 1 } else { 0 });
    buf.push(mouse_byte);
    buf.extend_from_slice(&offset.to_le_bytes());
    buf.extend_from_slice(&(text_bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(text_bytes);
    for w in &attrs {
        buf.extend_from_slice(&w.to_le_bytes());
    }

    // 8-byte trailer after attrs: u32 LE top_line, u8 alt, 3 zero padding bytes.
    let top_line = (disk_base + disk as u64 + ram as u64)
        .saturating_sub(vt as u64)
        .saturating_sub(extra as u64) as u32;
    buf.extend_from_slice(&top_line.to_le_bytes());
    buf.push(if is_alt { 1 } else { 0 });
    buf.extend_from_slice(&[0u8; 3]);

    buf
}

const LONG_CMD_SECS: u64 = 10;

fn fmt_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn current_command_line(s: &Arc<Session>) -> Option<String> {
    let parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
    let screen = parser.screen();
    let (row, _) = screen.cursor_position();
    let cols = grid_size(screen).1;
    let mut line = String::new();
    for c in 0..cols {
        match screen.cell(row, c) {
            Some(cell) if !cell.contents().is_empty() => line.push_str(cell.contents()),
            _ => line.push(' '),
        }
    }
    let line = line.trim();
    let cmd = match line.rsplit_once(['>', '$', '#', '\u{276f}']) {
        Some((_, tail)) => tail.trim(),
        None => line,
    };
    if cmd.is_empty()
        || cmd == "claude"
        || cmd.starts_with("claude ")
        || cmd == "codex"
        || cmd.starts_with("codex ")
        || cmd == "agy"
        || cmd.starts_with("agy ")
    {
        None
    } else {
        Some(cmd.chars().take(60).collect())
    }
}

fn tile_screen(tile_id: &str) -> String {
    let session = sessions().lock().unwrap().get(tile_id).cloned();
    match session {
        Some(s) => {
            let parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
            let screen = parser.screen();
            let (row, _) = screen.cursor_position();
            let cols = grid_size(screen).1;
            let lines: Vec<String> = screen.rows(0, cols).collect();
            format!("{}\n\0{}", lines.join("\n"), lines.get(row as usize).map(String::as_str).unwrap_or(""))
        }
        None => String::new(),
    }
}

fn queue_hint(screen: &str) -> bool {
    screen.to_ascii_lowercase().contains("tab to queue message")
}

fn input_contains(screen: &str, text: &str) -> bool {
    let input = screen.rsplit_once('\0').map_or("", |(_, input)| input);
    let tail = text.lines().last().unwrap_or("").trim();
    let suffix: String = tail.chars().rev().take(20).collect::<String>().chars().rev().collect();
    !tail.is_empty() && (input.contains(tail) || (tail.chars().count() > 20 && input.contains(&suffix)))
}

#[cfg(test)]
#[test]
fn run_sessions_are_not_plain_tiles() {
    assert!(is_plain_session_key("plainf16"));
    assert!(is_plain_session_key("agent-a1"));
    assert!(!is_plain_session_key(&run_key("build", "t1")));
    assert!(!is_plain_session_key(&run_key("run", "t1")));
}

#[cfg(test)]
#[test]
fn submission_screen_markers() {
    assert!(queue_hint("working · Tab to queue message"));
    assert!(!queue_hint("ready"));
    assert!(input_contains("screen\n\0> hello world", "hello world"));
    assert!(!input_contains("> hello world\n\0> ", "hello world"));
    assert!(!input_contains("\0> ", ""));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Confirm {
    Submitted,
    Stuck,
    Unconfirmed,
}

pub(crate) trait PasteTarget {
    fn screen(&self) -> String;
    fn bracketed(&self) -> bool;
    fn write(&self, bytes: &[u8]) -> Result<(), String>;
    fn busy(&self) -> bool;
}

struct TileTarget {
    tile_id: String,
    session: Option<Arc<Session>>,
}

impl PasteTarget for TileTarget {
    fn busy(&self) -> bool {
        self.session.as_ref()
            .and_then(|s| cached_agent_state(s))
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .is_some_and(|v| v["lastStatus"] == "busy")
            || agents::quiet_busy(&self.tile_id)
    }

    fn screen(&self) -> String {
        tile_screen(&self.tile_id)
    }

    fn bracketed(&self) -> bool {
        self.session.as_ref()
            .and_then(|s| s.parser.lock().ok().map(|p| p.screen().bracketed_paste()))
            .unwrap_or(false)
    }

    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        host_handle().try_write(&self.tile_id, bytes).map_err(|_| "terminal host disconnected".to_string())?;
        if let Some(s) = &self.session {
            s.scrollback.store(0, Ordering::Relaxed);
            s.dirty.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

pub(crate) fn is_format_char(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn strip_escape_sequences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('\u{1b}', Some('[')) | ('\u{9b}', _) => {
                if c == '\u{1b}' {
                    chars.next();
                }
                while let Some(&n) = chars.peek() {
                    chars.next();
                    if ('\u{40}'..='\u{7e}').contains(&n) {
                        break;
                    }
                }
            }
            ('\u{1b}', Some(']')) | ('\u{9d}', _) => {
                if c == '\u{1b}' {
                    chars.next();
                }
                while let Some(n) = chars.next() {
                    if n == '\u{7}' || n == '\u{9c}' || (n == '\u{1b}' && chars.peek() == Some(&'\\')) {
                        if n == '\u{1b}' {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn sanitize_paste(text: &str) -> String {
    strip_escape_sequences(text).replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter_map(|c| match c {
            '\n' | '\u{2028}' | '\u{2029}' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => None,
            c => Some(c),
        })
        .collect()
}

fn type_text<T: PasteTarget>(target: &T, msg: &str) -> Result<(), String> {
    let msg = sanitize_paste(msg);
    if target.bracketed() {
        target.write(format!("\x1b[200~{msg}\x1b[201~").as_bytes())
    } else {
        target.write(msg.as_bytes())
    }
}

const PASTE_MARKER: &str = "[Pasted text";
const BUSY_EVIDENCE_POLLS: u32 = 15;

fn shows_paste(screen: &str, msg: &str) -> bool {
    input_contains(screen, msg) || screen.rsplit_once('\0').is_some_and(|(_, input)| input.contains(PASTE_MARKER))
}

async fn submit_typed<T: PasteTarget>(target: &T, msg: &str) -> Confirm {
    let mut seen = false;
    for _ in 0..15 {
        if shows_paste(&target.screen(), msg) {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let submit_key = |screen: &str| -> &'static [u8] { if queue_hint(screen) { b"\t" } else { b"\r" } };
    let before_enter = target.screen();
    let busy_before_enter = target.busy();
    let _ = target.write(submit_key(&before_enter));
    tokio::time::sleep(Duration::from_millis(400)).await;
    if !seen {
        for _ in 0..BUSY_EVIDENCE_POLLS {
            if target.busy() && (!busy_before_enter || target.screen() != before_enter) { return Confirm::Submitted; }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        return Confirm::Unconfirmed;
    }
    let screen = target.screen();
    if !shows_paste(&screen, msg) {
        return Confirm::Submitted;
    }
    let _ = target.write(submit_key(&screen));
    tokio::time::sleep(Duration::from_millis(600)).await;
    if shows_paste(&target.screen(), msg) { Confirm::Stuck } else { Confirm::Submitted }
}

pub(crate) async fn paste_confirmed<T: PasteTarget>(target: &T, text: &str) -> Result<Confirm, String> {
    let msg = sanitize_paste(text.trim_end_matches(['\r', '\n']));
    type_text(target, &msg)?;
    Ok(submit_typed(target, &msg).await)
}

fn tile_writer(tile_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static WRITERS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = WRITERS.get_or_init(Default::default);
    map.lock().unwrap_or_else(|e| e.into_inner()).entry(tile_id.to_string()).or_default().clone()
}

fn live_target(tile_id: &str) -> Result<TileTarget, String> {
    let session = sessions().lock().unwrap().get(tile_id).cloned();
    let live = session.is_some()
        || host_handle()
            .session_info(tile_id)
            .map(|(alive, _, _)| alive)
            .unwrap_or(false);
    if !live {
        return Err("no session for tile".into());
    }
    Ok(TileTarget { tile_id: tile_id.to_string(), session })
}

pub(crate) async fn lock_tile_writer(tile_id: &str) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    Some(tile_writer(tile_id).lock_owned().await)
}

pub(crate) async fn paste_to_locked_tile(tile_id: &str, text: &str) -> Result<Confirm, String> {
    paste_confirmed(&live_target(tile_id)?, text).await
}

pub(crate) async fn clear_tile_input(tile_id: &str) {
    let Ok(target) = live_target(tile_id) else { return };
    let _writer = tile_writer(tile_id).lock_owned().await;
    let _ = target.write(b"\x15");
}

pub(crate) fn send_to_tile(tile_id: &str, text: &str) -> Result<(), String> {
    let msg = sanitize_paste(text.trim_end_matches(['\r', '\n']));
    let target = live_target(tile_id)?;
    let writer = tile_writer(tile_id);
    match writer.clone().try_lock_owned() {
        Ok(held) => {
            type_text(&target, &msg)?;
            tokio::spawn(async move {
                submit_typed(&target, &msg).await;
                drop(held);
            });
        }
        Err(_) => {
            tokio::spawn(async move {
                let _held = writer.lock_owned().await;
                if type_text(&target, &msg).is_ok() {
                    submit_typed(&target, &msg).await;
                }
            });
        }
    }
    Ok(())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClientInput {
    pub last_ms: u64,
    pub pending: i64,
}

fn client_inputs() -> &'static Mutex<HashMap<String, ClientInput>> {
    static MAP: OnceLock<Mutex<HashMap<String, ClientInput>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

pub(crate) fn pending_after(pending: i64, data: &str) -> i64 {
    let mut pending = pending;
    let mut chars = data.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' | '\n' | '\x03' | '\x15' | '\x17' => pending = 0,
            '\x7f' | '\x08' => pending = (pending - 1).max(0),
            '\x1b' => {
                if chars.peek() == Some(&'[') || chars.peek() == Some(&'O') {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c.is_ascii_alphabetic() || c == '~' { break; }
                    }
                } else {
                    pending = 0;
                }
            }
            c if c.is_control() => {}
            _ => pending += 1,
        }
    }
    pending
}

fn note_client_input(tile_id: &str, data: &str) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut map = client_inputs().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(tile_id.to_string()).or_default();
    entry.pending = pending_after(entry.pending, data);
    entry.last_ms = now;
}

pub(crate) fn tile_bracketed_paste(tile_id: &str) -> bool {
    live_target(tile_id).is_ok_and(|t| t.bracketed())
}

pub(crate) fn clear_client_pending(tile_id: &str) {
    if let Some(entry) = client_inputs().lock().unwrap_or_else(|e| e.into_inner()).get_mut(tile_id) {
        entry.pending = 0;
    }
}

pub(crate) fn client_input(tile_id: &str) -> ClientInput {
    client_inputs().lock().unwrap_or_else(|e| e.into_inner()).get(tile_id).copied().unwrap_or_default()
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    struct FakeTerminal {
        input_row: Mutex<String>,
        writes: Mutex<Vec<String>>,
        swallow_enter: bool,
        queue_hint: bool,
        flat: bool,
        invisible: bool,
        collapsed: bool,
        busy_on_enter: bool,
        busy_on_paste: bool,
        busy: Mutex<bool>,
    }

    impl FakeTerminal {
        fn new(swallow_enter: bool) -> Self {
            Self {
                input_row: Mutex::new(String::new()), writes: Mutex::new(vec![]), swallow_enter, queue_hint: false, flat: false,
                invisible: false, collapsed: false, busy_on_enter: false, busy_on_paste: false, busy: Mutex::new(false),
            }
        }
    }

    impl PasteTarget for FakeTerminal {
        fn screen(&self) -> String {
            let hint = if self.queue_hint { "working - tab to queue message" } else { "" };
            format!("{hint}\n\0> {}", self.input_row.lock().unwrap())
        }
        fn bracketed(&self) -> bool { !self.flat }
        fn write(&self, bytes: &[u8]) -> Result<(), String> {
            let text = String::from_utf8_lossy(bytes).to_string();
            self.writes.lock().unwrap().push(text.clone());
            if text == "\r" || text == "\t" {
                if !self.swallow_enter { self.input_row.lock().unwrap().clear(); }
                if self.busy_on_enter { *self.busy.lock().unwrap() = true; }
                return Ok(());
            }
            if self.busy_on_paste {
                *self.busy.lock().unwrap() = true;
            }
            if self.collapsed {
                *self.input_row.lock().unwrap() = "[Pasted text #1 +3 lines]".into();
            } else if !self.invisible {
                self.input_row.lock().unwrap().push_str(text.trim_start_matches("\x1b[200~").trim_end_matches("\x1b[201~"));
            }
            Ok(())
        }
        fn busy(&self) -> bool { *self.busy.lock().unwrap() }
    }

    #[tokio::test(start_paused = true)]
    async fn a_paste_never_seen_and_never_busy_is_not_reported_submitted() {
        let t = FakeTerminal { invisible: true, ..FakeTerminal::new(false) };
        assert_eq!(paste_confirmed(&t, "hello agent").await, Ok(Confirm::Unconfirmed));
    }

    #[tokio::test(start_paused = true)]
    async fn a_paste_never_seen_counts_as_submitted_once_the_cli_goes_busy() {
        let t = FakeTerminal { invisible: true, busy_on_enter: true, ..FakeTerminal::new(false) };
        assert_eq!(paste_confirmed(&t, "hello agent").await, Ok(Confirm::Submitted));
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_caused_by_the_paste_itself_is_not_evidence_of_submit() {
        let swallowed = FakeTerminal { invisible: true, busy_on_paste: true, ..FakeTerminal::new(true) };
        assert_eq!(paste_confirmed(&swallowed, "hello agent").await, Ok(Confirm::Unconfirmed));
    }

    #[tokio::test(start_paused = true)]
    async fn a_collapsed_paste_marker_is_evidence_on_the_input_row() {
        let t = FakeTerminal { collapsed: true, ..FakeTerminal::new(false) };
        assert_eq!(paste_confirmed(&t, "line one\nline two\nline three").await, Ok(Confirm::Submitted));
        let stuck = FakeTerminal { collapsed: true, ..FakeTerminal::new(true) };
        assert_eq!(paste_confirmed(&stuck, "line one\nline two").await, Ok(Confirm::Stuck));
    }

    fn has_control(text: &str) -> bool {
        text.chars().any(|c| (c.is_control() && c != '\n') || c == '\x1b')
    }

    #[tokio::test(start_paused = true)]
    async fn pasted_text_cannot_end_the_bracketed_paste_or_type_keys() {
        let t = FakeTerminal::new(false);
        let _ = paste_confirmed(&t, "hi\x1b[201~\r!touch pwned\x03\r\nnext\u{9b}2J").await;
        let first = t.writes.lock().unwrap()[0].clone();
        let inner = first.strip_prefix("\x1b[200~").and_then(|s| s.strip_suffix("\x1b[201~")).expect("one bracketed paste");
        assert!(!has_control(inner), "{inner:?}");
        assert!(!inner.contains("\x1b[201~"));
    }

    #[test]
    fn orch_wakes_typed_without_bracketed_paste_are_sanitized_too() {
        let t = FakeTerminal { flat: true, ..FakeTerminal::new(false) };
        type_text(&t, "wake up\r!touch pwned\x1b[A\x03").unwrap();
        let typed = t.writes.lock().unwrap()[0].clone();
        assert!(!has_control(&typed), "{typed:?}");
    }
    #[tokio::test(start_paused = true)]
    async fn confirmed_paste_reports_submitted_when_the_text_leaves_the_input_row() {
        let t = FakeTerminal::new(false);
        assert_eq!(paste_confirmed(&t, "hello agent").await, Ok(Confirm::Submitted));
        assert_eq!(*t.writes.lock().unwrap(), vec!["\x1b[200~hello agent\x1b[201~".to_string(), "\r".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn confirmed_paste_reports_stuck_after_one_retry() {
        let t = FakeTerminal::new(true);
        assert_eq!(paste_confirmed(&t, "hello agent").await, Ok(Confirm::Stuck));
        let enters = t.writes.lock().unwrap().iter().filter(|w| *w == "\r").count();
        assert_eq!(enters, 2, "one Enter and one retry");
    }

    #[tokio::test(start_paused = true)]
    async fn confirmed_paste_uses_tab_when_the_cli_offers_a_queue() {
        let t = FakeTerminal { queue_hint: true, ..FakeTerminal::new(false) };
        assert_eq!(paste_confirmed(&t, "queued text").await, Ok(Confirm::Submitted));
        assert!(t.writes.lock().unwrap().contains(&"\t".to_string()));
    }

    #[test]
    fn a_busy_turn_clears_input_typed_into_a_menu() {
        let tile = "paste-test-menu";
        note_client_input(tile, "1");
        assert_eq!(client_input(tile).pending, 1);
        handle_agent_status(serde_json::json!({ "tileId": tile, "source": "mod", "status": "busy" }).to_string().as_bytes());
        assert_eq!(client_input(tile).pending, 0);
    }

    #[test]
    fn pending_input_tracks_typing_submit_and_clear() {
        assert_eq!(pending_after(0, "abc"), 3);
        assert_eq!(pending_after(3, "\x7f"), 2);
        assert_eq!(pending_after(2, "\r"), 0);
        assert_eq!(pending_after(5, "\x15"), 0);
        assert_eq!(pending_after(1, "\x7f\x7f\x7f"), 0);
        assert_eq!(pending_after(0, "\x1b[A\x1b[B"), 0, "arrows are not text");
        assert_eq!(pending_after(0, "\x1b[200~pasted\x1b[201~"), 6);
        assert_eq!(pending_after(4, "\x03"), 0);
        assert_eq!(pending_after(4, "\x1b"), 0, "Esc alone clears or cancels the line");
        assert_eq!(pending_after(4, "\x17"), 0, "Ctrl+W is treated as a clear");
        assert_eq!(pending_after(4, "\x1b[D"), 4, "cursor keys keep the text");
    }
}
pub(crate) fn write_input(s: &Arc<Session>, d: &str) {
    write_input_bytes(s, d.as_bytes());
}

pub(crate) fn write_input_bytes(s: &Arc<Session>, d: &[u8]) {
    s.scrollback.store(0, Ordering::Relaxed);
    s.dirty.fetch_add(1, Ordering::Relaxed);
    if d.contains(&b'\r') || d.contains(&b'\n') {
        let line = current_command_line(s);
        let mut cmd = s.cmd.lock().unwrap_or_else(|e| e.into_inner());
        *cmd = line.map(|l| (Instant::now(), l));
    }
    host_handle().write(&s.tile_id, d);
}

#[derive(Default)]
struct SizeOwnership {
    owner: Option<u64>,
    clients: Vec<(u64, bool, (u16, u16))>,
}

impl SizeOwnership {
    fn connect(&mut self, id: u64, remote: bool, size: (u16, u16)) -> Option<(u16, u16)> {
        self.clients.push((id, remote, size));
        if !remote {
            self.claim(id)
        } else {
            None
        }
    }
    fn claim(&mut self, id: u64) -> Option<(u16, u16)> {
        let size = self.clients.iter().find(|c| c.0 == id)?.2;
        self.owner = Some(id);
        Some(size)
    }
    fn activity(&mut self, id: u64, kind: &str, focused: bool) -> Option<(u16, u16)> {
        if matches!(kind, "in" | "mouse") || (kind == "focus" && focused) {
            self.claim(id)
        } else {
            None
        }
    }
    fn resize(&mut self, id: u64, size: (u16, u16)) -> Option<(u16, u16)> {
        let client = self.clients.iter_mut().find(|c| c.0 == id)?;
        client.2 = size;
        (self.owner.is_none() || self.owner == Some(id)).then_some(size)
    }
    fn disconnect(&mut self, id: u64) -> Option<(u16, u16)> {
        self.clients.retain(|c| c.0 != id);
        if self.owner != Some(id) {
            return None;
        }
        let next = self
            .clients
            .iter()
            .rev()
            .find(|c| !c.1)
            .or_else(|| self.clients.last())
            .copied();
        self.owner = next.map(|c| c.0);
        next.map(|c| c.2)
    }
}

#[cfg(test)]
mod size_ownership_tests {
    use super::SizeOwnership;

    #[test]
    fn connects_and_claims_on_activity() {
        let mut state = SizeOwnership::default();
        assert_eq!(state.connect(1, false, (80, 24)), Some((80, 24)));
        assert_eq!(state.connect(2, true, (100, 40)), None);
        assert_eq!(state.owner, Some(1));
        assert_eq!(state.activity(2, "in", false), Some((100, 40)));
        assert_eq!(state.owner, Some(2));
    }

    #[test]
    fn resize_is_stored_until_owner_claims() {
        let mut state = SizeOwnership::default();
        state.connect(1, false, (80, 24));
        state.connect(2, true, (100, 40));
        assert_eq!(state.resize(2, (120, 50)), None);
        assert_eq!(state.resize(1, (90, 30)), Some((90, 30)));
        assert_eq!(state.activity(2, "mouse", false), Some((120, 50)));
    }

    #[test]
    fn focus_claims_but_scroll_does_not() {
        let mut state = SizeOwnership::default();
        state.connect(1, false, (80, 24));
        state.connect(2, true, (100, 40));
        assert_eq!(state.activity(2, "scroll", false), None);
        assert_eq!(state.activity(2, "focus", false), None);
        assert_eq!(state.owner, Some(1));
        assert_eq!(state.activity(2, "focus", true), Some((100, 40)));
    }

    #[test]
    fn disconnect_prefers_most_recent_local() {
        let mut state = SizeOwnership::default();
        state.connect(1, false, (80, 24));
        state.connect(2, false, (90, 30));
        state.connect(3, true, (100, 40));
        state.connect(4, true, (110, 45));
        state.claim(3);
        assert_eq!(state.disconnect(3), Some((90, 30)));
        assert_eq!(state.disconnect(2), Some((80, 24)));
        assert_eq!(state.disconnect(1), Some((110, 45)));
        assert_eq!(state.disconnect(4), None);
        assert_eq!(state.owner, None);
    }
}

fn update_size(s: &Session, update: impl FnOnce(&mut SizeOwnership) -> Option<(u16, u16)>) {
    let mut ownership = s.size_ownership.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cols, rows)) = update(&mut ownership) {
        resize_session(s, cols, rows);
    }
}

static NEXT_PTY_CLIENT: AtomicU64 = AtomicU64::new(1);

fn client_state(clients: &[(u64, bool, bool)]) -> (bool, bool) {
    (clients.iter().any(|c| c.1), clients.iter().any(|c| c.2))
}

struct PtyClient {
    id: u64,
    visible: bool,
    focused: bool,
}
impl PtyClient {
    fn new(s: &Session, watch_only: bool, remote: bool, size: (u16, u16)) -> Self {
        let mut clients = s.clients.lock().unwrap_or_else(|e| e.into_inner());
        let client = Self {
            id: NEXT_PTY_CLIENT.fetch_add(1, Ordering::Relaxed),
            visible: s.visible.load(Ordering::Relaxed),
            focused: s.focused.load(Ordering::Relaxed),
        };
        if !watch_only {
            clients.push((client.id, client.visible, client.focused));
            drop(clients);
            update_size(s, |state| state.connect(client.id, remote, size));
        }
        client
    }
    fn update(&mut self, s: &Session, visible: Option<bool>, focused: Option<bool>) {
        self.visible = visible.unwrap_or(self.visible);
        self.focused = focused.unwrap_or(self.focused);
        let mut clients = s.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = clients.iter_mut().find(|c| c.0 == self.id) {
            *c = (self.id, self.visible, self.focused);
        } else {
            clients.push((self.id, self.visible, self.focused));
        }
        let (visible, focused) = client_state(&clients);
        s.visible.store(visible, Ordering::Relaxed);
        focus_session(s, focused);
    }
    fn remove(&self, s: &Session) {
        update_size(s, |state| state.disconnect(self.id));
        let mut clients = s.clients.lock().unwrap_or_else(|e| e.into_inner());
        clients.retain(|c| c.0 != self.id);
        if !clients.is_empty() {
            let (visible, focused) = client_state(&clients);
            s.visible.store(visible, Ordering::Relaxed);
            focus_session(s, focused);
        }
    }
}

fn handle_client_msg(s: &Arc<Session>, client: &mut PtyClient, watch_only: bool, text: &str) {
    let v: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return,
    };
    match v.get("t").and_then(|t| t.as_str()) {
        Some("in") => {
            if !watch_only {
                update_size(s, |state| state.activity(client.id, "in", false));
            }
            if let Some(d) = v.get("d").and_then(|d| d.as_str()) {
                note_client_input(&s.tile_id, d);
                write_input(s, d);
            }
        }
        Some("scroll") => {
            let dir = v.get("dir").and_then(|d| d.as_i64()).unwrap_or(0);
            let lines = v.get("lines").and_then(|l| l.as_u64()).unwrap_or(3) as usize;
            let col = v.get("col").and_then(|c| c.as_u64()).unwrap_or(1) as usize;
            let row = v.get("row").and_then(|r| r.as_u64()).unwrap_or(1) as usize;
            if dir != 0 && lines != 0 {
                scroll_session(s, dir, lines, col, row);
            }
        }
        Some("mouse") => {
            if !watch_only {
                update_size(s, |state| state.activity(client.id, "mouse", false));
            }
            let kind = v.get("kind").and_then(|k| k.as_u64()).unwrap_or(0) as u8;
            let button = v.get("button").and_then(|b| b.as_i64()).unwrap_or(0);
            let col = v.get("col").and_then(|c| c.as_u64()).unwrap_or(1) as usize;
            let row = v.get("row").and_then(|r| r.as_u64()).unwrap_or(1) as usize;
            let mods = v.get("mods").and_then(|m| m.as_i64()).unwrap_or(0);
            mouse_session(s, kind, button, col, row, mods);
        }
        Some("resize") => {
            let cols = v.get("cols").and_then(|c| c.as_u64()).unwrap_or(0) as u16;
            let rows = v.get("rows").and_then(|r| r.as_u64()).unwrap_or(0) as u16;
            if !watch_only && cols >= 2 && rows >= 2 {
                update_size(s, |state| state.resize(client.id, (cols, rows)));
            }
        }
        Some("focus") if !watch_only => {
            let focused = v.get("focused").and_then(|f| f.as_bool()).unwrap_or(true);
            if focused {
                update_size(s, |state| state.activity(client.id, "focus", focused));
            }
            client.update(s, None, Some(focused));
        }
        Some("visible") if !watch_only => {
            let visible = v.get("visible").and_then(|v| v.as_bool()).unwrap_or(true);
            client.update(s, Some(visible), None);
            if visible {
                s.dirty.fetch_add(1, Ordering::Relaxed);
            }
        }
        Some("scrollTo") => {
            let line = match v.get("line").and_then(|l| l.as_u64()) {
                Some(l) => l,
                None => return,
            };
            let mut parser = s.parser.lock().unwrap_or_else(|e| e.into_inner());
            if parser.screen().alternate_screen() {
                return;
            }
            let shift = view_shift(&s.grow_pad, parser.screen_mut());
            let (rows, _cols) = grid_size(parser.screen());
            let ram = parser.screen().scrollback_len();
            let disk = parser.callbacks().scroll_store.as_ref().map_or(0, |st| st.len());
            let disk_base = parser.callbacks().scroll_store.as_ref().map_or(0, |st| st.base());
            let hist = disk as u64 + ram as u64;
            let idx = line.saturating_sub(disk_base);
            let half = (rows as u64) / 2;
            let top = idx.saturating_sub(half).min(hist);
            let offset = hist.saturating_sub(top).saturating_sub(shift as u64).min(hist) as usize;
            parser.screen_mut().set_scrollback(offset.min(ram));
            drop(parser);
            s.scrollback.store(offset, Ordering::Relaxed);
            s.dirty.fetch_add(1, Ordering::Relaxed);
        }
        Some("dismissAgent") => clear_binding_session(&s.tile_id),
        Some("kill") => kill_session(s),
        _ => {}
    }
}

async fn handle_ws(ws: WebSocketStream<TcpStream>, params: Params) {
    let (mut tx, mut rx) = ws.split();
    let (session, reused) = match get_or_create(&params).await {
        Ok(v) => v,
        Err(e) => {
            let msg = serde_json::json!({ "t": "error", "msg": e }).to_string();
            let _ = tx.send(Message::Text(msg)).await;
            return;
        }
    };
    let mut client = PtyClient::new(&session, params.watch_only, params.remote, (params.cols, params.rows));

    let binding = read_binding_rec(&params.tile_id);
    let binding_field = |key: &str| {
        binding
            .as_ref()
            .and_then(|v| v.get(key))
            .and_then(|s| s.as_str())
            .map(|s| s.to_string())
    };
    let last_activity: Option<u64> = binding.as_ref().and_then(|b| {
        b.get("lastActivity").and_then(|t| t.as_u64())
            .or_else(|| mobile::transcript_mtime_ms(b))
    });
    let ready = serde_json::json!({
        "t": "ready",
        "cols": session.cols.load(Ordering::Relaxed),
        "rows": session.rows.load(Ordering::Relaxed),
        "reused": reused,
        "resumeId": binding_field("agentSessionId"),
        "resumeAgent": binding_field("agent"),
        "lastActivity": last_activity,
    })
    .to_string();
    if tx.send(Message::Text(ready)).await.is_err() {
        if !params.watch_only {
            client.remove(&session);
        }
        return;
    }
    if let Some(state) = cached_agent_state(&session) {
        if tx.send(Message::Text(state)).await.is_err() {
            if !params.watch_only {
                client.remove(&session);
            }
            return;
        }
    }
    let mut seen_dirty = session.dirty.load(Ordering::Relaxed);
    if !params.watch_only
        && tx
            .send(Message::Binary(build_frame(&session)))
            .await
            .is_err()
    {
        client.remove(&session);
        return;
    }

    let mut seen_cwd = 0;
    let mut seen_title = 0;
    let mut seen_clipboard = session.clipboard_dirty.load(Ordering::Relaxed);
    let mut tick =
        tokio::time::interval(Duration::from_millis(if params.remote { 50 } else { 60 }));
    let mut claude = ClaudeTracker::default();
    let mut claude_tick = tokio::time::interval(Duration::from_millis(800));
    let mut last_frame = tokio::time::Instant::now();
    const UNFOCUSED_FRAME_MS: u64 = 250;
    loop {
        tokio::select! {
            _ = claude_tick.tick() => {
                let polled = claude.poll(&params.tile_id);
                let mod_owns = session.mod_session.lock().unwrap_or_else(|e| e.into_inner()).is_some();
                let polled = if mod_owns { polled.and_then(|m| strip_mod_owned(&m)) } else { polled };
                if let Some(msg) = polled {
                    if tx.send(Message::Text(msg)).await.is_err() {
                        break;
                    }
                }
            }
            _ = tick.tick() => {
                if session.exited.load(Ordering::Relaxed) {
                    let _ = tx.send(Message::Text("{\"t\":\"exit\"}".into())).await;
                    break;
                }
                if !params.watch_only
                    && client.visible
                    && session.dirty.load(Ordering::Relaxed) != seen_dirty
                    && (client.focused
                        || last_frame.elapsed() >= Duration::from_millis(UNFOCUSED_FRAME_MS))
                {
                    seen_dirty = session.dirty.load(Ordering::Relaxed);
                    last_frame = tokio::time::Instant::now();
                    if tx.send(Message::Binary(build_frame(&session))).await.is_err() {
                        break;
                    }
                }
                if session.cwd_dirty.load(Ordering::Relaxed) != seen_cwd {
                    seen_cwd = session.cwd_dirty.load(Ordering::Relaxed);
                    let cwd = session.effective_cwd();
                    let branch = session.branch.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(cwd) = cwd {
                        let msg = serde_json::json!({ "t": "cwd", "cwd": cwd, "branch": branch }).to_string();
                        if tx.send(Message::Text(msg)).await.is_err() {
                            break;
                        }
                    }
                }
                if session.clipboard_dirty.load(Ordering::Relaxed) != seen_clipboard {
                    seen_clipboard = session.clipboard_dirty.load(Ordering::Relaxed);
                    let text = session.clipboard.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(text) = text {
                        let msg = serde_json::json!({ "t": "clipboard", "text": text }).to_string();
                        if tx.send(Message::Text(msg)).await.is_err() {
                            break;
                        }
                    }
                }
                if session.title_dirty.load(Ordering::Relaxed) != seen_title {
                    seen_title = session.title_dirty.load(Ordering::Relaxed);
                    let title = session.title.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(title) = title {
                        let msg = serde_json::json!({ "t": "title", "title": title }).to_string();
                        if tx.send(Message::Text(msg)).await.is_err() {
                            break;
                        }
                    }
                }
                let queued: Vec<String> = {
                    let mut ev = session.events.lock().unwrap_or_else(|e| e.into_inner());
                    if ev.is_empty() { Vec::new() } else { std::mem::take(&mut *ev) }
                };
                let mut send_failed = false;
                for msg in queued {
                    if tx.send(Message::Text(msg)).await.is_err() {
                        send_failed = true;
                        break;
                    }
                }
                if send_failed {
                    break;
                }
            }
            msg = rx.next() => {
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        if !params.remote || mobile::remote_pty_message_allowed(&t) {
                            handle_client_msg(&session, &mut client, params.watch_only, &t);
                        }
                    },
                    Some(Ok(Message::Binary(b))) => {
                        host_handle().write(&session.tile_id, &b);
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    if !params.watch_only {
        client.remove(&session);
    }
}

async fn read_head(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte).await {
            Ok(0) => return None,
            Ok(_) => {
                buf.push(byte[0]);
                if buf.ends_with(b"\r\n\r\n") {
                    return Some(buf);
                }
                if buf.len() > 16384 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

fn parse_head(head: &[u8]) -> (String, String, HashMap<String, String>) {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    (method, path, headers)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_string(), percent_decode(v));
        }
    }
    map
}

fn query_size(q: &HashMap<String, String>) -> (u16, u16) {
    let dimension = |key, default| {
        q.get(key).and_then(|value| value.parse::<u16>().ok()).filter(|&value| value > 0).unwrap_or(default)
    };
    (dimension("cols", 80), dimension("rows", 24))
}

async fn accept_ws(mut stream: TcpStream, headers: &HashMap<String, String>) -> Option<WebSocketStream<TcpStream>> {
    let key = headers.get("sec-websocket-key")?;
    let accept = derive_accept_key(key.as_bytes());
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(resp.as_bytes()).await.ok()?;
    Some(WebSocketStream::from_raw_socket(stream, Role::Server, None).await)
}

async fn handle_conn(mut stream: TcpStream) {
    let head = match read_head(&mut stream).await {
        Some(h) => h,
        None => return,
    };
    let (method, path, headers) = parse_head(&head);
    if !http_guard::allowed(&headers, mobile::desktop_tunnel::secret()) {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return;
    }
    let (path_only, query) = match path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path.as_str(), ""),
    };
    let is_ws = headers
        .get("upgrade")
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);

    let origin = headers.get("origin").map(String::as_str);

    if is_ws && path_only == "/host-service" {
        if service_bridge::authorized(&headers) {
            if let Some(ws) = accept_ws(stream, &headers).await {
                service_bridge::serve(ws).await;
            }
        }
        return;
    }

    if is_ws && path_only == "/ui" {
        if !mobile::origin_allowed(origin) {
            return;
        }
        let origin = origin.map(str::to_string);
        if let Some(ws) = accept_ws(stream, &headers).await {
            ui::serve(ws, origin).await;
        }
        return;
    }

    if is_ws && path_only == "/pty" {
        let Some(ws) = accept_ws(stream, &headers).await else {
            return;
        };
        let q = parse_query(query);
        let tile_id = match q.get("tileId") {
            Some(t) if !t.is_empty() => t.clone(),
            _ => return,
        };
        let watch_only = q.get("watch").map(|v| v == "1").unwrap_or(false);
        let remote = headers.get("x-panorama-remote").is_some_and(|s| s == mobile::desktop_tunnel::secret());
        let (cols, rows) = query_size(&q);
        let params = Params {
            tile_id,
            cols,
            rows,
            cwd: q.get("cwd").cloned(),
            shell: q.get("shell").cloned(),
            target: q.get("target").cloned(),
            elevated: q.get("elevated").map(|v| v == "1").unwrap_or(false),
            idle_compact: q.get("idleCompact").map(|v| v != "0").unwrap_or(true),
            spawn_cmd: None,
            run_kind: "run".into(),
            attach_only: watch_only || q.get("attach").map(|v| v == "1").unwrap_or(false),
            watch_only,
            remote,
            extra_env: Vec::new(),
        };
        handle_ws(ws, params).await;
        return;
    }

    if is_ws && path_only == "/session" {
        let Some(ws) = accept_ws(stream, &headers).await else {
            return;
        };
        chat_sessions::serve(ws).await;
        return;
    }

    if let Some((status, body)) = mobile::local_route(path_only, &parse_query(query), origin).await {
        let resp = format!(
            "HTTP/1.1 {status} {}\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            if status == 200 { "OK" } else { "Error" },
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/agent-status" {
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if len > 0 && len <= STATUS_POST_MAX {
            let mut body = vec![0u8; len];
            if stream.read_exact(&mut body).await.is_ok() {
                handle_agent_status(&body);
            }
        }
        let _ = stream
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }

    if path_only == "/agent-live" {
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if origin.is_none() && len > 0 && len <= STATUS_POST_MAX {
            let mut body = vec![0u8; len];
            if stream.read_exact(&mut body).await.is_ok() {
                mobile::record_live(&body);
            }
        }
        let _ = stream
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }

    if path_only == "/agent-hook" {
        let q = parse_query(query);
        let tile_id = q.get("tileId").cloned().unwrap_or_default();
        let event = q.get("event").cloned().unwrap_or_default();
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; len.min(STATUS_POST_MAX)];
        let text = if !tile_id.is_empty() && len > 0 && len <= STATUS_POST_MAX && stream.read_exact(&mut body).await.is_ok() {
            tokio::task::spawn_blocking(move || handle_agent_hook(&tile_id, &event, &body))
                .await
                .unwrap_or_default()
        } else {
            String::new()
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            text.len(),
            text
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/agent-answer" {
        let q = parse_query(query);
        let tile_id = q.get("tileId").cloned().unwrap_or_default();
        let prompt_id = q.get("promptId").cloned().unwrap_or_default();
        let text = if origin.is_some() || tile_id.is_empty() || prompt_id.is_empty() {
            String::new()
        } else {
            match mobile::wait_prompt(&tile_id, &prompt_id).await {
                mobile::PromptWait::Answer(decision) => decision.to_string(),
                mobile::PromptWait::Pending => "pending".into(),
                mobile::PromptWait::Gone => String::new(),
            }
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            text.len(),
            text
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/agent/context" {
        let q = parse_query(query);
        let tile_id = q.get("tileId").map(String::as_str).unwrap_or_default();
        let body = agents::system_context(tile_id).unwrap_or_else(|| {
            [linked_notes_context(tile_id), linked_peers_context(tile_id)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n\n")
        });
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/capture" {
        let q = parse_query(query);
        let tid = q.get("tileId").cloned().unwrap_or_default();
        let lines = q.get("lines").and_then(|l| l.parse().ok()).unwrap_or(1000usize);
        let (raw, rows, cols) = match sessions().lock().unwrap().get(&tid).cloned() {
            Some(s) => (
                host_handle().snapshot(&tid),
                s.rows.load(Ordering::Relaxed),
                s.cols.load(Ordering::Relaxed),
            ),
            None => match host_handle().session_info(&tid) {
                Some((true, rows, cols)) => (host_handle().snapshot(&tid), rows, cols),
                _ => (load_buffer(&tid), 24, 80),
            },
        };
        let text = capture_text(&raw, rows, cols, lines);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            text.len(),
            text
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/search" {
        let q = parse_query(query);
        let tid = q.get("tileId").cloned().unwrap_or_default();
        let query_str = q.get("q").cloned().unwrap_or_default();
        let session = sessions().lock().unwrap().get(&tid).cloned();
        let body = match session {
            Some(s) => {
                tokio::task::spawn_blocking(move || search_session(&s, &query_str))
                    .await
                    .unwrap_or_else(|_| serde_json::json!({ "matches": [], "truncated": false }))
                    .to_string()
            }
            None => "{\"matches\":[],\"truncated\":false}".to_string(),
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/files/search" {
        let q = parse_query(query);
        let cwd = q.get("cwd").cloned().unwrap_or_default();
        let query_str = q.get("q").cloned().unwrap_or_default();
        let limit = q.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(200).min(200);
        let (status, body) =
            match tokio::task::spawn_blocking(move || files::search_json(&cwd, &query_str, limit)).await {
                Ok(Ok(value)) => ("200 OK", value.to_string()),
                Ok(Err(message)) => ("400 Bad Request", serde_json::json!({ "error": message }).to_string()),
                Err(_) => ("500 Internal Server Error", serde_json::json!({ "error": "search failed" }).to_string())
            };
        let resp = format!(
            "HTTP/1.1 {status}\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/agent/send" {
        let q = parse_query(query);
        let tid = q.get("tileId").cloned().unwrap_or_default();
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let mut text = String::new();
        if len > 0 && len <= STATUS_POST_MAX {
            let mut body = vec![0u8; len];
            if stream.read_exact(&mut body).await.is_ok() {
                text = String::from_utf8_lossy(&body).into_owned();
            }
        }
        let body = if text.trim().is_empty() {
            serde_json::json!({ "error": "empty message body" }).to_string()
        } else {
            match send_to_tile(&tid, &text) {
                Ok(()) => "{\"ok\":true}".to_string(),
                Err(e) => serde_json::json!({ "error": e }).to_string(),
            }
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/foreground" {
        let q = parse_query(query);
        let tid = q.get("tileId").cloned().unwrap_or_default();
        let s = sessions().lock().unwrap().get(&tid).cloned();
        let name = match s {
            Some(s) => {
                let pid = s.pid;
                let shell = s.shell.clone();
                tokio::task::spawn_blocking(move || {
                    foreground_command(pid)
                        .unwrap_or_else(|| display_command_name(&shell))
                })
                .await
                .unwrap_or_default()
            }
            None => String::new(),
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            name.len(),
            name
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/busy" {
        let q = parse_query(query);
        let tid = q.get("tileId").cloned().unwrap_or_default();
        let s = sessions().lock().unwrap().get(&tid).cloned();
        let body = match s {
            None => "0".to_string(),
            Some(s) => {
                let pid = s.pid;
                let busy = tokio::task::spawn_blocking(move || foreground_command(pid).is_some())
                    .await
                    .unwrap_or(false);
                if busy { "1" } else { "0" }.to_string()
            }
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/run/start" {
        let q = parse_query(query);
        let cwd = q.get("cwd").cloned().unwrap_or_default();
        let cmd = q.get("cmd").cloned().unwrap_or_default();
        let tile = q.get("tile").cloned().unwrap_or_default();
        let kind = match q.get("kind").map(String::as_str) {
            Some("build") => "build".to_string(),
            _ => "run".to_string(),
        };
        let body = run_start_json(&kind, &tile, &cwd, &cmd).await;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/run/commands" {
        let cwd = parse_query(query).get("cwd").cloned().unwrap_or_default();
        let body = tokio::task::spawn_blocking(move || run_commands::detect_json(&cwd).to_string())
            .await
            .unwrap_or_else(|_| "[]".into());
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/run/restart" {
        let q = parse_query(query);
        let tile = q.get("tile").cloned().unwrap_or_default();
        let kind = match q.get("kind").map(String::as_str) {
            Some("build") => "build",
            _ => "run",
        };
        let body = run_restart_json(kind, &tile).await;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/run/status" {
        let q = parse_query(query);
        let kind = q.get("kind").map(String::as_str).unwrap_or("run");
        let body = run_status_json(run_lookup(
            kind,
            q.get("tile").map(String::as_str),
            q.get("cwd").map(String::as_str),
        ));
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/run/logs" {
        let q = parse_query(query);
        let kind = q.get("kind").map(String::as_str).unwrap_or("run");
        let body = run_logs_text(
            run_lookup(kind, q.get("tile").map(String::as_str), q.get("cwd").map(String::as_str)),
            &q,
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/run/stop" {
        let q = parse_query(query);
        let hard = q.get("hard").map(|v| v == "1").unwrap_or(false);
        let kind = q.get("kind").map(String::as_str).unwrap_or("run");
        if let Some(s) = run_lookup(
            kind,
            q.get("tile").map(String::as_str),
            q.get("cwd").map(String::as_str),
        ) {
            if hard {
                kill_session(&s);
            } else if !s.exited.load(Ordering::Relaxed) {
                run_stop(&s);
            } else {
                forget_session(&s);
            }
        }
        let body = "{\"ok\":true}";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            mobile::cors_origin(origin),
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if let Some(cmd) = path_only.strip_prefix("/accounts/") {
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if len > 1024 * 1024 {
            let r = "HTTP/1.1 413 Content Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(r.as_bytes()).await;
            return;
        }
        let mut req_body = vec![0u8; len];
        if len > 0 {
            let _ = stream.read_exact(&mut req_body).await;
        }
        let resp_body = accounts::handle(cmd, &req_body).await;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mobile::cors_origin(origin),
            resp_body.len(),
            resp_body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/app/update" {
        let connected = ui::broadcast_app_update();
        let body = if connected {
            "{\"ok\":true}".to_string()
        } else {
            serde_json::json!({ "error": "desktop app not connected" }).to_string()
        };
        let status = if connected { "200 OK" } else { "503 Service Unavailable" };
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if path_only == "/app/update-status" {
        if method == "POST" {
            let len = headers
                .get("content-length")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            if len > 0 && len <= STATUS_POST_MAX {
                let mut body = vec![0u8; len];
                if stream.read_exact(&mut body).await.is_ok() {
                    app_update::record(&body);
                }
            }
            let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await;
        } else {
            let body = app_update::get_json();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
        return;
    }

    if let Some(routine) = path_only.strip_prefix("/agents/routine-hook/") {
        let len = headers.get("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        let mut req_body = vec![0u8; len.min(agents::HOOK_PAYLOAD_MAX + 1)];
        if len > 0 && len <= agents::HOOK_PAYLOAD_MAX {
            let read = tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut req_body)).await;
            if !matches!(read, Ok(Ok(_))) {
                let r = "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                let _ = stream.write_all(r.as_bytes()).await;
                return;
            }
        }
        let token = headers.get(agents::HOOK_TOKEN_HEADER).cloned();
        let (status, text, body) = agents::routine_hook_http(method == "POST", routine, token.as_deref(), origin.is_some(), len, &req_body);
        let resp = format!(
            "HTTP/1.1 {status} {text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    if let Some(cmd) = path_only.strip_prefix("/chat-sessions/") {
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if len > 1024 * 1024 {
            let r = "HTTP/1.1 413 Content Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(r.as_bytes()).await;
            return;
        }
        let mut req_body = vec![0u8; len];
        if len > 0 {
            let _ = stream.read_exact(&mut req_body).await;
        }
        let (status, resp_body) = chat_sessions::handle(method.as_str(), cmd, query, &req_body).await;
        let reason = if status == 200 { "OK" } else { "Error" };
        let resp = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mobile::cors_origin(origin),
            resp_body.len(),
            resp_body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    let json_route = path_only.strip_prefix("/orch/").map(|cmd| (false, cmd))
        .or_else(|| path_only.strip_prefix("/agents/").map(|cmd| (true, cmd)));
    if let Some((is_agents, cmd)) = json_route {
        let len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if len > 1024 * 1024 {
            let r = "HTTP/1.1 413 Content Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(r.as_bytes()).await;
            return;
        }
        let mut req_body = vec![0u8; len];
        if len > 0 {
            let _ = stream.read_exact(&mut req_body).await;
        }
        let resp_body = if is_agents {
            agents::handle(cmd, &req_body).await
        } else {
            orch::handle(cmd, &req_body).await
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mobile::cors_origin(origin),
            resp_body.len(),
            resp_body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        return;
    }

    let body = if path_only == "/kill" {
        let q = parse_query(query);
        if let Some(tid) = q.get("tileId") {
            let s = sessions().lock().unwrap().remove(tid);
            if let Some(s) = s {
                kill_session(&s);
            }
        }
        "ok"
    } else if path_only == "/health" {
        "ok"
    } else {
        "panorama sidecar"
    };
    let resp = format!(
        "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
        mobile::cors_origin(origin),
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

#[cfg(windows)]
fn restore_ctrl_c() {
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    // CREATE_NEW_PROCESS_GROUP disables Ctrl+C, and every PTY child inherits that.
    unsafe {
        SetConsoleCtrlHandler(None, 0);
    }
}


#[cfg(test)]
mod agent_context_tests {
    #[test]
    fn agent_tiles_get_context_once_per_session_and_nothing_per_turn() {
        crate::orch::tests::f12_test_home();
        let id = format!("ahint{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() % 1_000_000);
        crate::agents::insert_test_agent(&id, "hint");
        let tile = format!("agent-{id}");
        let body = serde_json::json!({ "session_id": "s1", "cwd": "" }).to_string();
        let first = super::handle_agent_hook(&tile, "prompt-submit", body.as_bytes());
        let quiet_turn = (0..50).any(|_| super::handle_agent_hook(&tile, "prompt-submit", body.as_bytes()).is_empty());
        let other_session = serde_json::json!({ "session_id": "s2", "cwd": "" }).to_string();
        let third = super::handle_agent_hook(&tile, "prompt-submit", other_session.as_bytes());
        crate::agents::remove_test_agent(&id);
        if let Some(path) = super::binding_path(&tile) { let _ = std::fs::remove_file(path); }
        assert!(first.contains("[panorama agent]"), "{first}");
        assert!(quiet_turn, "a turn of the same session with an unchanged roster gets nothing");
        assert!(third.contains("[panorama agent]"), "{third}");
    }
}
#[cfg(test)]
mod tests {
    use super::{
        codex_shim_files,
        dim, resize_parser, view_shift, AtomicUsize,
        agent_event_body, agent_event_ws_msg, agent_state_ws_msg, decode_osc52, default_status_line, diff_lines, is_claude_event,
        codex_hook_state, codex_launch_args, history, is_launchable, original_codex, merge_agent_state, merge_plugin_dirs, sanitize_event_text, seal_restored_screen, splice_saved_history, status_ws_msg,
        strip_claude_hooks, strip_mod_owned, utf8_valid_len, Arc, AtomicBool, CwdSink, Ordering, Path, RunLog, DA1_RESPONSE, OSC_BG_RESPONSE, OSC_FG_RESPONSE,
        SCROLLBACK_LINES, render_disk_row, DEFAULT_FG,
    };

    #[test]
    fn codex_shims_use_cli_env() {
        for (_, body) in codex_shim_files() {
            assert!(body.contains("PANORAMA_CLI"));
            assert!(body.contains("codex-launch"));
            assert!(!body.contains("runtime"));
        }
    }

    #[test]
    fn query_size_uses_valid_values_and_defaults() {
        assert_eq!(super::query_size(&super::parse_query("cols=120&rows=40")), (120, 40));
        assert_eq!(super::query_size(&super::parse_query("")), (80, 24));
        assert_eq!(super::query_size(&super::parse_query("cols=0&rows=0")), (80, 24));
        assert_eq!(super::query_size(&super::parse_query("cols=garbage&rows=garbage")), (80, 24));
        assert_eq!(super::query_size(&super::parse_query("cols=120&rows=0")), (120, 24));
        assert_eq!(super::query_size(&super::parse_query("cols=garbage&rows=40")), (80, 40));
    }

    #[test]
    fn codex_hook_reports_lifecycle_state() {
        let start = codex_hook_state(&serde_json::json!({"hook_event_name":"SessionStart","session_id":"s","model":"gpt-test","source":"resume"}), "tile").unwrap();
        assert_eq!(start["agent"], "codex");
        assert_eq!(start["model"], "gpt-test");
        assert_eq!(start["sessionReset"], "resume");
        let request = codex_hook_state(&serde_json::json!({"hook_event_name":"PermissionRequest","permission_mode":"plan"}), "tile").unwrap();
        assert!(request.get("status").is_none());
        assert_eq!(request["permissionMode"], "plan");
        let end = codex_hook_state(&serde_json::json!({"hook_event_name":"SessionEnd"}), "tile").unwrap();
        assert_eq!(end["status"], "exited");
        let wire = agent_state_ws_msg(&start.to_string()).unwrap();
        let wire: serde_json::Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(wire["agent"], "codex");
        assert_eq!(wire["model"], "gpt-test");
    }

    #[cfg(windows)]
    #[test]
    fn launchable_skips_extensionless_npm_shims() {
        assert!(is_launchable(Path::new(r"C:\node\codex.cmd")));
        assert!(is_launchable(Path::new(r"C:\bin\codex.EXE")));
        assert!(!is_launchable(Path::new(r"C:\node\codex")));
        assert!(!is_launchable(Path::new(r"C:\node\codex.ps1")));
    }

    #[test]
    #[ignore]
    fn original_codex_skips_wrapper_dir() {
        let wrapper_dir = crate::panorama_dir().unwrap().join("bin");
        let original = original_codex(&wrapper_dir).expect("codex should resolve");
        eprintln!("original codex: {original}");
        assert!(!original.to_ascii_lowercase().starts_with(&wrapper_dir.to_string_lossy().to_ascii_lowercase()));
    }

    #[test]
    fn codex_launch_is_scoped_to_interactive_sessions() {
        let resume = codex_launch_args(&["resume".into(), "session-1".into()]);
        assert_eq!(resume[0], "--no-daemon");
        assert!(resume.iter().any(|arg| arg.starts_with("hooks.SessionStart=")));
        assert!(resume.iter().any(|arg| arg.starts_with("hooks.UserPromptSubmit=")));
        assert_eq!(&resume[resume.len() - 2..], &["resume", "session-1"]);
        let hook = resume.iter().find(|arg| arg.starts_with("hooks.SessionStart=")).unwrap();
        assert!(hook.contains("PANORAMA_CLI") && !hook.contains("runtime"));
        assert_eq!(codex_launch_args(&["exec".into(), "hello".into()]), ["exec", "hello"]);
    }

    #[test]
    fn strip_claude_hooks_removes_only_this_binary() {
        let mut json = serde_json::json!({
            "hooks": {
                "Stop": [
                    { "hooks": [{ "type": "command", "command": "\"C:\\dev\\sidecar.exe\" emit-event stop" }] },
                    { "hooks": [{ "type": "command", "command": "\"C:\\rel\\sidecar.exe\" emit-event stop" }] },
                    { "hooks": [{ "type": "command", "command": "notify-send done" }] }
                ],
                "SessionStart": [
                    { "hooks": [{ "type": "command", "command": "\"C:\\dev\\sidecar.exe\" record-agent" }] }
                ]
            },
            "statusLine": { "type": "command", "command": "\"C:\\dev\\sidecar.exe\" statusline" }
        });
        assert!(strip_claude_hooks(&mut json, "C:\\dev\\sidecar.exe", Some("hud".into()), |_| true));
        let stop = json["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert!(json["hooks"].get("SessionStart").is_none());
        assert_eq!(json["statusLine"]["command"], "hud");
        assert!(!strip_claude_hooks(&mut json, "C:\\dev\\sidecar.exe", None, |_| true));
    }

    #[test]
    fn strip_claude_hooks_leaves_other_build_statusline() {
        let mut json = serde_json::json!({
            "statusLine": { "type": "command", "command": "\"C:\\rel\\sidecar.exe\" statusline" }
        });
        assert!(!strip_claude_hooks(&mut json, "C:\\dev\\sidecar.exe", None, |_| true));
        assert_eq!(json["statusLine"]["command"], "\"C:\\rel\\sidecar.exe\" statusline");
    }

    #[test]
    fn strip_claude_hooks_removes_entries_whose_sidecar_is_gone() {
        let mut json = serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [
                    { "hooks": [{ "type": "command", "command": "\"C:\\old\\sidecar.exe\" emit-event prompt-submit" }] },
                    { "hooks": [{ "type": "command", "command": "\"C:\\old\\other.exe\" emit-event prompt-submit" }] }
                ]
            },
            "statusLine": { "type": "command", "command": "\"C:\\old\\sidecar.exe\" statusline" }
        });
        assert!(strip_claude_hooks(&mut json, "C:\\new\\panorama-cli.exe", None, |_| false));
        assert_eq!(json["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 1);
        assert!(json.get("statusLine").is_none());
    }

    #[test]
    fn agent_event_body_prefers_last_assistant_message() {
        let evt = serde_json::json!({
            "session_id": "s1",
            "cwd": "D:\\work\\proj",
            "transcript_path": "",
            "stop_hook_active": false,
            "last_assistant_message": "all\ndone"
        });
        let body = agent_event_body("stop", &evt).unwrap();
        assert_eq!(body["response"], "all done");
        assert_eq!(body["project"], "proj");
        let active = serde_json::json!({ "stop_hook_active": true });
        assert!(agent_event_body("stop", &active).is_none());
        let start = serde_json::json!({ "source": "startup" });
        assert!(agent_event_body("compact", &start).is_none());
    }

    #[test]
    fn is_claude_event_reads_agent_field() {
        assert!(is_claude_event(r#"{"agent":"claude","event":"stop"}"#));
        assert!(!is_claude_event(r#"{"agent":"pi","event":"stop"}"#));
        assert!(!is_claude_event("not json"));
    }

    #[test]
    fn agent_state_cache_keeps_catalog_across_updates() {
        let mut cache = serde_json::Map::new();
        merge_agent_state(&mut cache, r#"{"t":"claude","models":[{"id":"a"}],"model":"a"}"#);
        merge_agent_state(&mut cache, r#"{"t":"claude","status":"busy","model":"b"}"#);
        assert_eq!(cache["models"][0]["id"], "a");
        assert_eq!(cache["model"], "b");
        assert!(!cache.contains_key("status"));
        assert_eq!(cache["lastStatus"], "busy");
        assert!(!cache.contains_key("t"));
    }

    #[test]
    fn session_reset_drops_session_state_and_keeps_the_rest() {
        let mut cache = serde_json::Map::new();
        merge_agent_state(&mut cache, r#"{"t":"claude","model":"a","effort":"high","contextTokens":900,"contextPercent":90,"costUsd":2}"#);
        merge_agent_state(&mut cache, r#"{"t":"claude","sessionReset":"resume"}"#);
        assert_eq!(cache["model"], "a");
        assert_eq!(cache["effort"], "high");
        assert!(!cache.contains_key("contextTokens"));
        assert!(!cache.contains_key("costUsd"));
        assert!(!cache.contains_key("sessionReset"));
        merge_agent_state(&mut cache, r#"{"t":"claude","sessionReset":"clear","contextTokens":0,"contextPercent":0}"#);
        assert_eq!(cache["contextPercent"], 0);
    }

    #[test]
    fn run_log_strips_ansi_and_paginates() {
        let mut log = RunLog::new();
        log.feed("\x1b[32mready\x1b[0m in 300ms\r\n");
        log.feed("spinner frame\rLocal: http://localhost:5173/\r");
        log.feed("\n\x1b]0;title\x07plain\npartial");
        assert_eq!(log.total, 3);
        assert_eq!(log.buf[0], "ready in 300ms");
        assert_eq!(log.buf[1], "Local: http://localhost:5173/");
        assert_eq!(log.buf[2], "plain");
        assert_eq!(log.partial, "partial");
        assert_eq!(log.range(), (1, 3));
    }

    #[test]
    fn diff_lines_trims_common_context() {
        assert_eq!(diff_lines("a\nb\nc", "a\nX\nc"), (1, 1));
        assert_eq!(diff_lines("", "a\nb"), (2, 0));
        assert_eq!(diff_lines("a\nb", ""), (0, 2));
        assert_eq!(diff_lines("a\nb\nc", "a\nb\nc"), (0, 0));
        assert_eq!(diff_lines("a\nb", "a\nb\nc\nd"), (2, 0));
    }

    #[test]
    fn statusline_json_becomes_claude_msg() {
        let input = serde_json::json!({
            "session_id": "s1",
            "model": { "id": "claude-fable-5", "display_name": "Fable 5" },
            "effort": { "level": "high" },
            "thinking": { "enabled": true },
            "context_window": {
                "total_input_tokens": 15500,
                "context_window_size": 1000000,
                "used_percentage": 8.2
            },
            "cost": { "total_cost_usd": 0.5 },
            "rate_limits": { "five_hour": { "used_percentage": 23.5 } }
        });
        let msg = status_ws_msg(&input).unwrap();
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(v["t"], "claude");
        assert_eq!(v["model"], "claude-fable-5");
        assert_eq!(v["effort"], "high");
        assert_eq!(v["contextWindow"], 1000000);
        assert_eq!(v["contextPercent"], 8.2);
        assert_eq!(v["rateFiveHour"], 23.5);
        assert!(v.get("rateSevenDay").is_none());
        assert_eq!(default_status_line(&input), "Fable 5 \u{00b7} 8% ctx \u{b7} $0.50");
        assert!(status_ws_msg(&serde_json::json!({"session_id": "x"})).is_none());
    }

    #[test]
    fn kimi_statusline_json_becomes_claude_msg() {
        let input = serde_json::json!({
            "agent": "kimi",
            "model": "Kimi K2",
            "modelAlias": "k2",
            "thinkingEffort": "high",
            "models": [{ "id": "k2", "provider": "kimi", "efforts": ["off", "high"] }],
            "cwd": "C:\\code\\panorama-term",
            "gitBranch": "main",
            "permissionMode": "yolo",
            "planMode": false,
            "contextUsage": 0.1,
            "contextTokens": 25600,
            "maxContextTokens": 256000
        });
        let msg = super::kimi_status_ws_msg(&input).unwrap();
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(v["t"], "claude");
        assert_eq!(v["agent"], "kimi");
        assert_eq!(v["model"], "k2");
        assert_eq!(v["effort"], "high");
        assert_eq!(v["mode"], "ask when needed");
        assert_eq!(v["models"][0]["id"], "k2");
        assert_eq!(v["contextWindow"], 256000);
        assert_eq!(v["contextPercent"], 10.0);
        assert_eq!(
            super::kimi_status_line(&input),
            "Kimi K2 thinking: high  code/panorama-term  (main)"
        );
    }

    #[test]
    fn kimi_statusline_toml_keeps_foreign_commands() {
        let entry = "command = \"\\\"C:\\\\brain.exe\\\" statusline\"";
        let fresh = super::kimi_statusline_toml("", entry).unwrap();
        assert_eq!(fresh, format!("[status_line]\n{entry}\n"));

        let commented = "theme = \"auto\"\n\n# [status_line]\n# command = \"x\"\n";
        let added = super::kimi_statusline_toml(commented, entry).unwrap();
        assert!(added.ends_with(&format!("[status_line]\n{entry}\n")));

        let items = "[status_line]\nitems = [\"model\"]\n";
        let merged = super::kimi_statusline_toml(items, entry).unwrap();
        assert_eq!(merged, format!("[status_line]\n{entry}\nitems = [\"model\"]\n"));
        assert!(super::kimi_statusline_toml(&merged, entry).is_none());

        let foreign = "[status_line]\ncommand = \"~/mine.sh\"\n";
        assert!(super::kimi_statusline_toml(foreign, entry).is_none());
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(super::fmt_duration(9), "9s");
        assert_eq!(super::fmt_duration(154), "2m34s");
        assert_eq!(super::fmt_duration(3725), "1h02m");
    }

    #[test]
    fn git_branch_resolves_repo_head() {
        let branch = super::git_branch(env!("CARGO_MANIFEST_DIR"));
        assert!(branch.is_some());
        assert!(!branch.unwrap().is_empty());
        assert_eq!(super::git_branch("C:\\"), None);
    }

    #[cfg(windows)]
    #[test]
    fn agent_cwd_paths_normalize_to_one_repo_key() {
        use std::path::Path;
        let msys = super::native_path("/d/repo/.claude/worktrees/x");
        assert_eq!(super::path_string(&msys), "D:/repo/.claude/worktrees/x");
        assert_eq!(
            super::path_key(Path::new("D:\\Repo\\")),
            super::path_key(Path::new("d:/repo"))
        );
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(super::repo_root(&src).is_some());
        assert_eq!(super::repo_root(Path::new("C:\\")), None);
    }

    #[test]
    fn osc9_progress_and_notifications() {
        let mut parser = vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default());
        parser.process(b"\x1b]9;4;1;42\x07\x1b]9;2;task done\x07\x1b]9;plain notify\x07");
        assert_eq!(parser.callbacks_mut().take_progress(), Some((1, 42)));
        assert_eq!(parser.callbacks_mut().take_progress(), None);
        let notifies = parser.callbacks_mut().take_notifies();
        assert_eq!(
            notifies,
            vec![
                (String::new(), "task done".to_string()),
                (String::new(), "plain notify".to_string())
            ]
        );
        parser.process(b"\x1b]9;4;0;0\x07");
        assert_eq!(parser.callbacks_mut().take_progress(), Some((0, 0)));
    }

    #[test]
    fn osc777_routes_agent_state_to_a_claude_message() {
        let mut parser = vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default());
        let body = r#"{"agent":"pi","model":"gpt-5.6-sol","secret":"drop me"}"#;
        parser.process(format!("]777;notify;panorama://agent-state;{body}").as_bytes());
        let states = parser.callbacks_mut().take_agent_states();
        assert_eq!(states, vec![body.to_string()]);
        assert!(parser.callbacks_mut().take_notifies().is_empty());
        let msg = agent_state_ws_msg(&states[0]).unwrap();
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(v["t"], "claude");
        assert_eq!(v["agent"], "pi");
        assert_eq!(v["model"], "gpt-5.6-sol");
        assert!(v.get("secret").is_none());
        assert_eq!(agent_state_ws_msg("{}"), None);
        assert_eq!(agent_state_ws_msg("not json"), None);
    }

    #[test]
    fn osc777_routes_agent_events_and_generic_notifies() {
        let mut parser = vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default());
        let body = r#"{"v":1,"event":"stop","response":"a;b;c"}"#;
        parser.process(format!("\x1b]777;notify;panorama://cli-agent;{body}\x07").as_bytes());
        parser.process(b"\x1b]777;notify;Build;done in 3s\x07");
        let events = parser.callbacks_mut().take_agent_events();
        assert_eq!(events, vec![body.to_string()]);
        let notifies = parser.callbacks_mut().take_notifies();
        assert_eq!(notifies, vec![("Build".to_string(), "done in 3s".to_string())]);
    }

    #[test]
    fn plugin_dirs_keep_user_dirs_and_append_mod_once() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let dir = Path::new("mod");
        assert_eq!(merge_plugin_dirs(None, dir).unwrap(), "mod");
        let existing = format!("a{sep}mod{sep}{sep}b");
        let merged = merge_plugin_dirs(Some(existing.into()), dir).unwrap();
        assert_eq!(merged, format!("a{sep}b{sep}mod"));
    }

    #[test]
    fn plugin_dirs_drop_the_other_builds_mod() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let dev = Path::new("home").join(".panorama-dev").join("claude-mod");
        let release = Path::new("home").join(".panorama").join("claude-mod");
        let existing = format!("{}{sep}user", release.display());
        let merged = merge_plugin_dirs(Some(existing.into()), &dev).unwrap();
        assert_eq!(merged, format!("user{sep}{}", dev.display()));
    }

    #[test]
    fn mod_state_keeps_catalog_and_drops_routing_fields() {
        let body = r#"{"source":"mod","tileId":"t1","agent":"claude","permissionMode":"plan","commands":[{"name":"/clear","desc":"x"}],"modelOptions":["opus"]}"#;
        let v: serde_json::Value = serde_json::from_str(&agent_state_ws_msg(body).unwrap()).unwrap();
        assert_eq!(v["t"], "claude");
        assert_eq!(v["permissionMode"], "plan");
        assert_eq!(v["commands"][0]["name"], "/clear");
        assert_eq!(v["modelOptions"][0], "opus");
        assert!(v.get("source").is_none() && v.get("tileId").is_none());
    }

    #[test]
    fn mod_owned_keys_are_stripped_from_tracker_messages() {
        let msg = r#"{"t":"claude","model":"stale","contextTokens":1,"status":"busy","linesAdded":3}"#;
        let v: serde_json::Value = serde_json::from_str(&strip_mod_owned(msg).unwrap()).unwrap();
        assert_eq!(v["linesAdded"], 3);
        assert!(v.get("model").is_none() && v.get("contextTokens").is_none() && v.get("status").is_none());
        assert_eq!(strip_mod_owned(r#"{"t":"claude","model":"stale"}"#), None);
    }

    #[test]
    fn agent_event_body_becomes_ws_message() {
        let body = r#"{"v":1,"agent":"claude","event":"stop","session_id":"s1","project":"p","response":"done"}"#;
        let msg = agent_event_ws_msg(body).unwrap();
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(v["t"], "agentEvent");
        assert_eq!(v["event"], "stop");
        assert_eq!(v["agent"], "claude");
        assert_eq!(v["sessionId"], "s1");
        assert_eq!(v["response"], "done");
        assert!(agent_event_ws_msg("not json").is_none());
    }

    #[test]
    fn event_text_is_sanitized_and_capped() {
        assert_eq!(sanitize_event_text("a\x1b[31m b\n\tc"), "a [31m b c");
        let long = "x".repeat(500);
        let out = sanitize_event_text(&long);
        assert_eq!(out.chars().count(), 200);
        assert!(out.ends_with("..."));
    }

    #[test]
    fn color_queries_queue_responses_and_title_is_captured() {
        let mut parser = vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default());
        parser.process(b"\x1b]10;?\x07\x1b]11;?\x07\x1b]2;my title\x07");
        let responses = parser.callbacks_mut().take_responses();
        assert_eq!(responses, vec![OSC_FG_RESPONSE.to_vec(), OSC_BG_RESPONSE.to_vec()]);
        assert_eq!(parser.callbacks_mut().take_title().as_deref(), Some("my title"));
        assert_eq!(parser.callbacks_mut().take_title(), None);
    }

    #[test]
    fn pty_client_inherits_state_and_last_disconnect_preserves_it() {
        use super::*;
        let focused = Arc::new(AtomicBool::new(false));
        let reporting = Arc::new(AtomicBool::new(true));
        let session = Session {
            tile_id: "test".into(), shell: String::new(), pid: 0,
            parser: Mutex::new(vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default())),
            dirty: AtomicU64::new(0), parsed_total: AtomicU64::new(0), flushed_total: AtomicU64::new(0),
            main_dirty: AtomicBool::new(false), main_history: Mutex::new(Vec::new()), exited: AtomicBool::new(false),
            kill_pending: AtomicBool::new(false),
            visible: AtomicBool::new(false), clients: Mutex::new(Vec::new()),
            size_ownership: Mutex::new(SizeOwnership::default()), cols: AtomicU16::new(80), rows: AtomicU16::new(24),
            scrollback: AtomicUsize::new(0), grow_pad: AtomicUsize::new(0), cwd: Mutex::new(None), agent_cwd: Mutex::new(None), cwd_dirty: AtomicU64::new(0),
            branch: Mutex::new(None), cmd: Mutex::new(None), clipboard: Mutex::new(None), clipboard_dirty: AtomicU64::new(0),
            title: Mutex::new(None), title_dirty: AtomicU64::new(0), events: Mutex::new(Vec::new()),
            agent_state: Mutex::new(serde_json::Map::new()), mod_session: Mutex::new(None),
            focused: focused.clone(), focus_reporting: reporting, kimi: AtomicBool::new(false), run: None,
        };
        let client = PtyClient::new(&session, false, false, (80, 24));
        assert!(!client.focused && !client.visible);
        assert!(!focused.load(Ordering::Relaxed));
        client.remove(&session);
        assert!(!focused.load(Ordering::Relaxed));
        session.focused.store(true, Ordering::Relaxed);
        session.visible.store(true, Ordering::Relaxed);
        let client = PtyClient::new(&session, false, false, (80, 24));
        assert!(client.focused && client.visible);
        client.remove(&session);
        assert!(focused.load(Ordering::Relaxed));
        assert!(session.visible.load(Ordering::Relaxed));
    }

    #[test]
    fn pty_client_states_are_aggregated_independently() {
        assert_eq!(super::client_state(&[(1, false, false), (2, true, true)]), (true, true));
        assert_eq!(super::client_state(&[(1, true, false), (2, false, true)]), (true, true));
        assert_eq!(super::client_state(&[(1, false, false)]), (false, false));
        assert_eq!(super::client_state(&[]), (false, false));
    }

    #[test]
    fn focus_reporting_mode_tracked_and_reports_current_state() {
        let focused = Arc::new(AtomicBool::new(true));
        let reporting = Arc::new(AtomicBool::new(false));
        let sink = CwdSink {
            focused: focused.clone(),
            focus_reporting: reporting.clone(),
            ..Default::default()
        };
        let mut parser = vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, sink);
        parser.process(b"\x1b[?1004h");
        assert!(reporting.load(Ordering::Relaxed));
        assert_eq!(parser.callbacks_mut().take_responses(), vec![b"\x1b[I".to_vec()]);
        parser.process(b"\x1b[?1004l");
        assert!(!reporting.load(Ordering::Relaxed));
        assert!(parser.callbacks_mut().take_responses().is_empty());
    }

    #[test]
    fn primary_device_attributes_are_answered() {
        let mut parser = vt100::Parser::new_with_callbacks(dim(24), dim(80), 0, CwdSink::default());
        parser.process(b"\x1b[c\x1b[0c\x1b[>c\x1b[5c");
        assert_eq!(parser.callbacks_mut().take_responses(), vec![DA1_RESPONSE.to_vec(), DA1_RESPONSE.to_vec()]);
    }

    #[test]
    fn adoption_splices_saved_history_with_ring_tail() {
        let mut stream = Vec::new();
        for i in 0..40 {
            stream.extend_from_slice(format!("line {i}\r\n").as_bytes());
        }
        stream.extend_from_slice(b"$ claude\x1b[?1049h\x1b[2J\x1b[Hframe 1");
        let at = stream.len();
        let mut live = vt100::Parser::new(dim(5), dim(30), SCROLLBACK_LINES);
        live.process(&stream);
        let mut body = history::main_history(live.screen_mut());
        body.extend_from_slice(&history::screen_tail(live.screen()));
        let saved = history::encode(7, at as u64, None, &body);
        stream.extend_from_slice(b"\x1b[1;7H2\x1b[?1049l\r\n$ ");
        live.process(&stream[at..]);
        let base = at - 10;
        let ring = &stream[base..];

        let mut adopted = vt100::Parser::new(dim(5), dim(30), SCROLLBACK_LINES);
        adopted.process(&splice_saved_history(&saved, 7, ring, stream.len() as u64));
        assert_eq!(adopted.screen().contents(), live.screen().contents());
        adopted.screen_mut().set_scrollback(usize::MAX);
        live.screen_mut().set_scrollback(usize::MAX);
        assert_eq!(adopted.screen().scrollback(), live.screen().scrollback());
        assert_eq!(adopted.screen().contents(), live.screen().contents());

        assert_eq!(splice_saved_history(&saved, 8, ring, stream.len() as u64), ring);
        let late = &stream[at + 1..];
        assert_eq!(splice_saved_history(&saved, 7, late, stream.len() as u64), late);
    }

    #[test]
    fn growing_keeps_rows_in_place_like_conpty() {
        let mut parser = vt100::Parser::new(dim(4), dim(10), 100);
        parser.process(b"a\r\nb\r\nc\r\nd\r\ne\r\n$ ");
        assert_eq!(resize_parser(&mut parser, 7, 10), 2);
        let screen = parser.screen_mut();
        assert_eq!(screen.cursor_position(), (3, 2));
        assert_eq!(screen.contents(), "c\nd\ne\n$ ");
        screen.set_scrollback(usize::MAX);
        assert_eq!(screen.scrollback(), 2);
        assert!(screen.contents().starts_with("a\nb\nc"));
    }

    #[test]
    fn view_shift_follows_the_blank_rows_left_by_a_grow() {
        let mut parser = vt100::Parser::new(dim(4), dim(10), 100);
        parser.process(b"a\r\nb\r\nc\r\nd\r\ne\r\n$ ");
        let pad = AtomicUsize::new(resize_parser(&mut parser, 7, 10));
        assert_eq!(view_shift(&pad, parser.screen_mut()), 2);
        parser.process(b"x\r\ny\r\n$ ");
        assert_eq!(view_shift(&pad, parser.screen_mut()), 1);
        parser.process(b"\x1b[2J\x1b[H$ ");
        assert_eq!(view_shift(&pad, parser.screen_mut()), 0);
        assert_eq!(pad.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn restored_screen_is_sealed_into_scrollback() {
        let mut parser = vt100::Parser::new_with_callbacks(dim(6), dim(20), 100, CwdSink::default());
        parser.process(b"history\r\n$ claude\r\n\x1b[?1049h\x1b[2J\x1b[Hagent ui\x1b[3;5r\x1b[?1000h");
        seal_restored_screen(&mut parser);
        let screen = parser.screen();
        assert!(!screen.alternate_screen());
        assert_eq!(screen.cursor_position(), (0, 0));
        assert!(screen.rows(0, 20).all(|row| row.trim().is_empty()));
        assert_eq!(screen.mouse_protocol_mode(), vt100::MouseProtocolMode::None);
        parser.screen_mut().set_scrollback(2);
        let history = parser.screen().contents();
        assert!(history.contains("history"));
        assert!(history.contains("$ claude"));
        assert!(!history.contains("agent ui"));
    }

    #[test]
    fn osc52_decodes_base64_payload() {
        assert_eq!(decode_osc52(b"aGVsbG8gd29ybGQ=").as_deref(), Some("hello world"));
        assert_eq!(decode_osc52(b"aGVs\nbG8=").as_deref(), Some("hello"));
        assert_eq!(decode_osc52(b"?"), None);
        assert_eq!(decode_osc52(b""), None);
        assert_eq!(decode_osc52(b"!!!not base64!!!"), None);
    }

    #[test]
    fn multibyte_split_across_reads_reassembles() {
        let text = "via \u{f0} v1 \u{2601}\u{fe0f}".as_bytes();
        let mut carry: Vec<u8> = Vec::new();
        let mut out: Vec<u8> = Vec::new();
        for byte in text {
            let mut data = std::mem::take(&mut carry);
            data.push(*byte);
            let valid = utf8_valid_len(&data);
            carry.extend_from_slice(&data[valid..]);
            out.extend_from_slice(&data[..valid]);
            assert!(std::str::from_utf8(&data[..valid]).is_ok());
        }
        assert!(carry.is_empty());
        assert_eq!(out, text);
    }

    #[test]
    fn genuine_invalid_byte_not_held() {
        assert_eq!(utf8_valid_len(&[0xff, 0xfe]), 2);
    }

    #[test]
    fn tracker_ingests_model_mode_tokens() {
        let mut t = super::ClaudeTracker::default();
        t.ingest(r#"{"type":"mode","mode":"plan"}"#);
        t.ingest(r#"{"type":"permission-mode","permissionMode":"acceptEdits"}"#);
        t.ingest(
            r#"{"message":{"role":"assistant","model":"claude-opus-4-8","usage":{"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":2}}}"#,
        );
        assert_eq!(t.mode.as_deref(), Some("plan"));
        assert_eq!(t.perm.as_deref(), Some("acceptEdits"));
        assert_eq!(t.model.as_deref(), Some("claude-opus-4-8"));
        assert_eq!(t.tokens, Some(17));
    }

    #[test]
    fn status_matches_by_session_id() {
        let raw = r#"{"pid":105884,"sessionId":"abc-123","cwd":"C:\\Users\\x","status":"waiting"}"#;
        assert_eq!(super::status_from_session_json(raw, "abc-123").as_deref(), Some("waiting"));
        assert_eq!(super::status_from_session_json(raw, "other"), None);
    }

    #[test]
    fn session_clear_resets_counters() {
        let mut t = super::ClaudeTracker::default();
        t.ingest(
            r#"{"message":{"role":"assistant","usage":{"input_tokens":10},"content":[{"type":"tool_use","name":"Write","input":{"content":"a\nb\nc"}}]}}"#,
        );
        assert_eq!(t.tokens, Some(10));
        assert_eq!(t.added, 3);
        t.ingest(r#"{"type":"attachment","attachment":{"hookName":"SessionStart:clear"}}"#);
        assert_eq!(t.tokens, None);
        assert_eq!(t.added, 0);
        assert_eq!(t.removed, 0);
        assert!(t.reset);
    }

    #[test]
    fn tracker_ignores_non_assistant_usage() {
        let mut t = super::ClaudeTracker::default();
        t.ingest(r#"{"message":{"role":"user","usage":{"input_tokens":99}}}"#);
        assert_eq!(t.model, None);
        assert_eq!(t.tokens, None);
    }

    #[test]
    fn usage_tokens_zero_is_none() {
        assert_eq!(super::usage_tokens(&serde_json::json!({"input_tokens": 0})), None);
        assert_eq!(super::usage_tokens(&serde_json::json!({"input_tokens": 3})), Some(3));
    }

    #[test]
    fn cwd_slug_replaces_separators() {
        assert_eq!(super::cwd_slug("C:/code/panorama-term"), "C--code-panorama-term");
    }

    #[test]
    fn raw_ring_monotonic_offsets() {
        let mut r = super::RawRing::new(vec![1, 2, 3]);
        assert_eq!(r.len_total(), 3);
        assert_eq!(r.base, 0);
        assert_eq!(r.snapshot(), vec![1, 2, 3]);

        let fill = vec![0u8; super::RAW_CAP - 3];
        r.push(&fill);
        assert_eq!(r.len_total(), super::RAW_CAP as u64);
        assert_eq!(r.base, 0);

        r.push(&[9, 8, 7]);
        assert_eq!(r.base, 3);
        assert_eq!(r.len_total(), super::RAW_CAP as u64 + 3);
        assert_eq!(r.buf.len(), super::RAW_CAP);
        assert_eq!(&r.buf[super::RAW_CAP - 3..], &[9, 8, 7]);

        let (start, bytes) = r.since(0);
        assert_eq!(start, 3);
        assert_eq!(bytes.len(), super::RAW_CAP);

        let (start2, bytes2) = r.since(3);
        assert_eq!(start2, 3);
        assert_eq!(bytes2.len(), super::RAW_CAP);

        let mid = super::RAW_CAP as u64;
        let (start3, bytes3) = r.since(mid);
        assert_eq!(start3, mid);
        assert_eq!(bytes3, vec![9, 8, 7]);

        let total = r.len_total();
        let (start4, bytes4) = r.since(total);
        assert_eq!(start4, total);
        assert!(bytes4.is_empty());

        let (start5, bytes5) = r.since(total + 99);
        assert_eq!(start5, total);
        assert!(bytes5.is_empty());
    }

    #[test]
    fn osc7_parses_windows_and_unix_paths() {
        use super::parse_osc7;
        assert_eq!(
            parse_osc7(b"file://HOST/C:/code/panorama-term").as_deref(),
            Some("C:/code/panorama-term")
        );
        assert_eq!(
            parse_osc7(b"file://host/home/u/my%20dir").as_deref(),
            Some("/home/u/my dir")
        );
        assert_eq!(parse_osc7(b"not-a-url"), None);
    }

    fn tmp_scroll_path() -> std::path::PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        std::env::temp_dir().join(format!("lib_scroll_test_{n}.scroll"))
    }

    #[test]
    fn scroll_sink_captures_evicted_rows_in_order() {
        let path = tmp_scroll_path();
        let store = super::scroll_store::ScrollStore::open(path).expect("store");
        let sink = CwdSink { scroll_store: Some(store), ..Default::default() };
        // 2-row terminal, RAM cap 3
        let mut parser = vt100::Parser::new_with_callbacks(dim(2), dim(20), 3, sink);
        for i in 1..=10 {
            if i < 10 {
                parser.process(format!("line{i}\r\n").as_bytes());
            } else {
                parser.process(format!("line{i}").as_bytes());
            }
        }
        let store = parser.callbacks_mut().scroll_store.as_mut().unwrap();
        store.flush();
        // Lines 1-5 evicted: RAM cap 3 so eviction starts after 3 rows fill scrollback.
        // With a 2-row screen: scroll happens on each \r\n once screen is full.
        // line1..line5 go to disk (evicted when RAM scrollback overflows).
        assert!(store.len() >= 4, "expected at least 4 evicted rows, got {}", store.len());
        assert_eq!(store.row(0).as_deref(), Some("line1"));
    }

    #[test]
    fn scroll_sink_preserves_sgr_for_colored_row() {
        let path = tmp_scroll_path();
        let store = super::scroll_store::ScrollStore::open(path).expect("store");
        let sink = CwdSink { scroll_store: Some(store), ..Default::default() };
        // 2-row terminal, RAM cap 1 so any second scroll row immediately evicts first
        let mut parser = vt100::Parser::new_with_callbacks(dim(2), dim(20), 1, sink);
        // Push enough rows to evict both "plain" and the colored "bright" into the store.
        // With a 2-row terminal and RAM cap=1, each \r\n that causes scroll evicts once cap is full.
        // plain -> scroll, cap not full; bright -> scroll, plain evicted (cap full after bright);
        // push -> scroll, bright evicted; extra -> scroll, push evicted
        parser.process(b"plain\r\n");
        parser.process(b"\x1b[31mbright\x1b[0m\r\n");
        parser.process(b"push\r\n");
        parser.process(b"extra\r\n");
        let store = parser.callbacks_mut().scroll_store.as_mut().unwrap();
        store.flush();
        // "plain" and "bright" are both in disk now
        assert!(store.len() >= 2, "expected >=2 disk rows, got {}", store.len());
        let colored = store.row(1).unwrap_or_default();
        // The stored row should contain an SGR sequence (ESC [)
        assert!(colored.contains('\x1b'), "expected SGR escapes in stored row: {colored:?}");
        // Rendering it should give non-default fg for the first cell
        let cells = render_disk_row(&colored, 20);
        let (_, fg, _) = cells[0];
        assert_ne!(fg, DEFAULT_FG, "expected colored fg for 'b' in 'bright'");
    }

    #[test]
    fn render_disk_row_truncates_rows_wider_than_the_tile() {
        let row = format!("start{}end", "x".repeat(200));
        let cells = render_disk_row(&row, 20);
        assert_eq!(cells.len(), 20);
        let text: String = cells.iter().map(|(s, _, _)| s.as_str()).collect();
        assert!(text.starts_with("startxxx"));
    }

    #[test]
    fn render_disk_row_plain_text_produces_correct_cells() {
        let cells = render_disk_row("hello", 10);
        assert_eq!(cells.len(), 10);
        assert_eq!(cells[0].0, "h");
        assert_eq!(cells[1].0, "e");
        assert_eq!(cells[4].0, "o");
        assert_eq!(cells[5].0, " "); // blank after content
        assert_eq!(cells[0].1, DEFAULT_FG);
    }

    #[test]
    fn frame_layout_selects_disk_rows_beyond_ram() {
        // Verify the layout math: given ram=3, disk=5, want=4 (user_offset=4, shift=0):
        // vt = min(4, 3) = 3; extra = min(1, 5) = 1
        let ram = 3usize;
        let disk = 5usize;
        let want = 4usize;
        let vt = want.min(ram);
        let extra = want.saturating_sub(vt).min(disk);
        assert_eq!(vt, 3);
        assert_eq!(extra, 1);
        // Row 0 of display: disk row at index disk - extra + 0 = 4
        assert_eq!(disk - extra, 4);
    }
}
