use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use x25519_dalek::{PublicKey, StaticSecret};

pub(crate) mod desktop_tunnel;
mod tunnel;
mod wire;
#[cfg(test)]
use crypto_secretbox::{
    aead::{Aead, KeyInit},
    XSalsa20Poly1305,
};
#[cfg(test)]
use sha2::{Digest, Sha512};
#[cfg(test)]
use wire::{nonce, DIR_CLIENT};
use wire::{session_key, Channel};
use crate::chat_sessions::drafts;
use crate::local_origins::LOCAL_ORIGINS;

mod desktop_routes;
pub(crate) mod groups;
mod models;
mod native_chat;
mod presence;
mod prompt;
mod relay;
mod pacer;
pub(crate) fn remote_pty_message_allowed(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|message| message.get("t").and_then(|t| t.as_str()).map(str::to_owned))
        .is_some()
}

pub use prompt::{wait as wait_prompt, Wait as PromptWait};

use super::{
    activity, attach, build_frame, chat, files, find_agent_transcript, forget_session, git_glance, hidden_command, panorama_dir, read_binding_rec, reflow,
    run_commands, run_lookup_tile, run_start_json, run_status_json, run_stop, sessions, ui, urlenc,
    write_atomic, write_input, Session,
};

const PROTOCOL_VERSION: u64 = 1;
const PAIRING_TTL: Duration = Duration::from_secs(300);
const MIN_PORT: u16 = 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const FRAME_INTERVAL: Duration = Duration::from_millis(120);
const TEXT_ROWS: usize = 1000;
const SNIPPET_ROWS: usize = 60;
const MAX_MESSAGE: usize = 1 << 20;
const KIND_JSON: u8 = 0;
const KIND_FRAME: u8 = 1;
const PUSH_URL: &str = "https://exp.host/--/api/v2/push/send";
const PUSH_CHANNEL: &str = "agent";
const PUSH_TIMEOUT: Duration = Duration::from_secs(10);
const PUSH_TOKEN_PREFIXES: &[&str] = &["ExponentPushToken[", "ExpoPushToken["];

type Tx = Pin<Box<dyn Sink<Message, Error = WsError> + Send>>;
type Rx = Pin<Box<dyn Stream<Item = Result<Message, WsError>> + Send>>;

static LISTENING: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Device {
    id: String,
    name: String,
    public_key: [u8; 32],
    paired_at: u64,
    push_token: Option<String>,
    desktop: bool,
    only_when_away: bool,
    sound: bool,
    muted_tiles: Vec<String>,
}

struct State {
    enabled: bool,
    remote: bool,
    port: Option<u16>,
    secret: StaticSecret,
    devices: Vec<Device>,
    pairing: Option<(String, Instant, bool)>,
    listener: Option<tokio::task::AbortHandle>,
    relay: Option<tokio::task::AbortHandle>,
}

static CUSTOM_PORT: AtomicU16 = AtomicU16::new(0);

fn default_port() -> u16 {
    std::env::var("PANORAMA_MOBILE_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(if cfg!(debug_assertions) { 9879 } else { 9779 })
}

fn port() -> u16 {
    match CUSTOM_PORT.load(Ordering::Relaxed) {
        0 => default_port(),
        custom => custom,
    }
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).expect("os randomness");
    buf
}

fn decode_fixed<const N: usize>(raw: &str) -> Option<[u8; N]> {
    b64().decode(raw).ok()?.try_into().ok()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn command_line(program: &str, args: &[&str]) -> Option<String> {
    let out = hidden_command(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

// GUI apps on macOS do not inherit HOSTNAME, so ask the system for the friendly name.
fn host_name() -> String {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        std::env::var("COMPUTERNAME")
            .ok()
            .or_else(|| command_line("scutil", &["--get", "ComputerName"]))
            .or_else(|| command_line("hostname", &[]))
            .unwrap_or_else(|| "Panorama".into())
    })
    .clone()
}

fn state_path() -> Option<PathBuf> {
    Some(panorama_dir()?.join("mobile.json"))
}

fn device_from_json(d: &Value) -> Option<Device> {
    let muted_tiles: Vec<String> = d["mutedTiles"].as_array().into_iter().flatten()
        .filter_map(|v| v.as_str().map(str::to_string)).collect();
    Some(Device {
        id: d["id"].as_str()?.to_string(),
        name: d["name"].as_str().unwrap_or("Phone").to_string(),
        public_key: decode_fixed(d["publicKey"].as_str()?)?,
        paired_at: d["pairedAt"].as_u64().unwrap_or(0),
        push_token: d["pushToken"].as_str().map(str::to_string),
        desktop: d["desktop"].as_bool().unwrap_or(false),
        only_when_away: d["onlyWhenAway"].as_bool().unwrap_or(true),
        sound: d["sound"].as_bool().unwrap_or(true),
        muted_tiles: muted_tiles.into_iter().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect(),
    })
}

fn load_state() -> State {
    let saved: Value = state_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null);
    let stored_secret = saved["secretKey"].as_str().and_then(decode_fixed::<32>);
    let devices = saved["devices"]
        .as_array()
        .map(|list| {
            list.iter().filter_map(device_from_json)
                .collect()
        })
        .unwrap_or_default();
    let state = State {
        enabled: saved["enabled"].as_bool().unwrap_or(false),
        remote: saved["remote"].as_bool().unwrap_or(true),
        port: saved["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p >= MIN_PORT),
        secret: StaticSecret::from(stored_secret.unwrap_or_else(random_bytes)),
        devices,
        pairing: None,
        listener: None,
        relay: None,
    };
    CUSTOM_PORT.store(state.port.unwrap_or(0), Ordering::Relaxed);
    if stored_secret.is_none() {
        save_state(&state);
    }
    state
}

fn save_state(st: &State) {
    let Some(path) = state_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let devices: Vec<Value> = st
        .devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "publicKey": b64().encode(d.public_key),
                "pairedAt": d.paired_at,
                "pushToken": d.push_token,
                "desktop": d.desktop,
                "onlyWhenAway": d.only_when_away,
                "sound": d.sound,
                "mutedTiles": d.muted_tiles,
            })
        })
        .collect();
    let body = json!({
        "enabled": st.enabled,
        "remote": st.remote,
        "port": st.port,
        "secretKey": b64().encode(st.secret.to_bytes()),
        "devices": devices,
    });
    if let Err(e) = write_atomic(&path, body.to_string().as_bytes()) {
        eprintln!("mobile: save {}: {e}", path.display());
    }
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(load_state()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn server_public_key(st: &State) -> [u8; 32] {
    PublicKey::from(&st.secret).to_bytes()
}

fn default_route_ip() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("8.8.8.8", 53)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) => Some(ip),
        _ => None,
    }
}

fn address_rank(ip: &Ipv4Addr, primary: Option<Ipv4Addr>) -> u8 {
    let [a, b, ..] = ip.octets();
    if Some(*ip) == primary {
        0
    } else if a == 100 && (64..128).contains(&b) {
        1
    } else if ip.is_private() {
        2
    } else {
        3
    }
}

const VIRTUAL_ADAPTERS: [&str; 6] = ["vethernet", "vmware", "vmnet", "virtualbox", "vboxnet", "docker"];

fn is_virtual_adapter(name: &str) -> bool {
    let name = name.to_lowercase();
    VIRTUAL_ADAPTERS.iter().any(|marker| name.contains(marker))
}

fn lan_addresses() -> Vec<String> {
    let primary = default_route_ip();
    let mut ips: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| match iface.ip() {
            std::net::IpAddr::V4(ip) if ip.is_loopback() || ip.is_link_local() => None,
            std::net::IpAddr::V4(ip) if Some(ip) != primary && is_virtual_adapter(&iface.name) => None,
            std::net::IpAddr::V4(ip) => Some(ip),
            _ => None,
        })
        .collect();
    ips.sort_by_key(|ip| address_rank(ip, primary));
    ips.dedup();
    ips.into_iter().map(|ip| format!("{ip}:{}", port())).collect()
}

fn start_listener(st: &mut State) {
    if st.listener.is_some() {
        return;
    }
    let bound = std::net::TcpListener::bind(("0.0.0.0", port()))
        .and_then(|l| l.set_nonblocking(true).map(|_| l))
        .and_then(TcpListener::from_std);
    let listener = match bound {
        Ok(l) => l,
        Err(e) => {
            eprintln!("mobile: bind {}: {e}", port());
            return;
        }
    };
    LISTENING.store(true, Ordering::Relaxed);
    let task = tokio::spawn(async move {
        loop {
            if let Ok((stream, _)) = listener.accept().await {
                let _ = stream.set_nodelay(true);
                tokio::spawn(handle_conn(stream));
            }
        }
    });
    st.listener = Some(task.abort_handle());
}

fn stop_listener(st: &mut State) {
    if let Some(task) = st.listener.take() {
        task.abort();
    }
    LISTENING.store(false, Ordering::Relaxed);
}

fn sync_relay(st: &mut State) {
    let wanted = st.enabled && st.remote;
    match (wanted, st.relay.take()) {
        (true, Some(task)) => st.relay = Some(task),
        (true, None) => st.relay = Some(relay::spawn(st.secret.clone())),
        (false, Some(task)) => relay::stop(task),
        (false, None) => {}
    }
}

pub fn boot() {
    let mut st = state();
    if st.enabled {
        start_listener(&mut st);
    }
    sync_relay(&mut st);
}

fn state_json(st: &State) -> Value {
    let devices: Vec<Value> = st
        .devices
        .iter()
        .map(|d| json!({ "id": d.id, "name": d.name, "pairedAt": d.paired_at, "desktop": d.desktop }))
        .collect();
    json!({
        "enabled": st.enabled,
        "remote": st.remote,
        "relay": relay::status(),
        "listening": LISTENING.load(Ordering::Relaxed),
        "port": port(),
        "defaultPort": default_port(),
        "hostName": host_name(),
        "addresses": lan_addresses(),
        "devices": devices,
    })
}

fn set_enabled(on: bool) -> Value {
    let mut st = state();
    st.enabled = on;
    if on {
        start_listener(&mut st);
    } else {
        st.pairing = None;
        stop_listener(&mut st);
    }
    sync_relay(&mut st);
    save_state(&st);
    state_json(&st)
}

fn set_remote(on: bool) -> Value {
    let mut st = state();
    st.remote = on;
    sync_relay(&mut st);
    save_state(&st);
    state_json(&st)
}

fn set_port(port: Option<u16>) -> Value {
    let mut st = state();
    st.port = port.filter(|p| *p != default_port());
    CUSTOM_PORT.store(st.port.unwrap_or(0), Ordering::Relaxed);
    if st.enabled {
        stop_listener(&mut st);
        start_listener(&mut st);
    }
    save_state(&st);
    state_json(&st)
}

fn start_pairing(desktop: bool) -> Value {
    let mut st = state();
    if !st.enabled {
        st.enabled = true;
        save_state(&st);
    }
    start_listener(&mut st);
    let code = hex(&random_bytes::<8>());
    st.pairing = Some((code.clone(), Instant::now() + PAIRING_TTL, desktop));
    sync_relay(&mut st);
    let hosts = lan_addresses().join(",");
    let uri = format!(
        "panorama-mobile://pair?v={PROTOCOL_VERSION}&k={}&c={code}&n={}&h={}",
        urlenc(&b64().encode(server_public_key(&st))),
        urlenc(&host_name()),
        urlenc(&hosts),
    );
    json!({
        "code": code,
        "uri": uri,
        "expiresAt": now_ms() + PAIRING_TTL.as_millis() as u64,
    })
}

fn revoke(id: &str) -> Value {
    let mut st = state();
    st.devices.retain(|d| d.id != id);
    sync_relay(&mut st);
    save_state(&st);
    state_json(&st)
}

pub fn origin_allowed(origin: Option<&str>) -> bool {
    origin.map_or(true, |o| LOCAL_ORIGINS.contains(&o))
}

pub async fn local_route(path: &str, query: &HashMap<String, String>, origin: Option<&str>) -> Option<(u16, String)> {
    let action = path.strip_prefix("/mobile/")?;
    if !origin_allowed(origin) {
        return Some((403, json!({ "error": "origin not allowed" }).to_string()));
    }
    let body = match action {
        "state" => state_json(&state()),
        "activity" => tile_activity_json().await,
        "enable" => set_enabled(query.get("on").map(|v| v == "1").unwrap_or(false)),
        "remote" => set_remote(query.get("on").map(|v| v == "1").unwrap_or(false)),
        "port" => match query.get("value").map(String::as_str).unwrap_or_default() {
            "" => set_port(None),
            raw => match raw.parse::<u16>() {
                Ok(p) if p >= MIN_PORT => set_port(Some(p)),
                _ => return Some((400, json!({ "error": format!("Port must be {MIN_PORT}-65535") }).to_string())),
            },
        },
        "pair" => start_pairing(query.get("desktop").map(|v| v == "1").unwrap_or(false)),
        "cancel" => {
            let mut st = state();
            st.pairing = None;
            state_json(&st)
        }
        "revoke" => revoke(query.get("id").map(String::as_str).unwrap_or_default()),
        _ => return Some((404, json!({ "error": "unknown mobile route" }).to_string())),
    };
    Some((200, body.to_string()))
}

pub fn cors_origin(origin: Option<&str>) -> &str {
    origin.filter(|o| LOCAL_ORIGINS.contains(o)).unwrap_or("null")
}

fn parse_json(plain: &[u8]) -> Option<Value> {
    let (&kind, body) = plain.split_first()?;
    if kind != KIND_JSON {
        return None;
    }
    serde_json::from_slice(body).ok()
}

async fn send_json(tx: &mut Tx, chan: &mut Channel, v: &Value) -> Result<(), ()> {
    let mut plain = vec![KIND_JSON];
    plain.extend_from_slice(v.to_string().as_bytes());
    tx.send(Message::Binary(chan.seal(&plain))).await.map_err(|_| ())
}

async fn send_frame(tx: &mut Tx, chan: &mut Channel, tile_id: &str, frame: &[u8], pacer: &mut Option<pacer::Pacer>) -> Result<(), ()> {
    let id = tile_id.as_bytes();
    let mut plain = Vec::with_capacity(3 + id.len() + frame.len());
    plain.push(KIND_FRAME);
    plain.extend_from_slice(&(id.len() as u16).to_le_bytes());
    plain.extend_from_slice(id);
    plain.extend_from_slice(frame);
    pace(pacer, plain.len()).await;
    tx.send(Message::Binary(chan.seal(&plain))).await.map_err(|_| ())
}

async fn pace(pacer: &mut Option<pacer::Pacer>, size: usize) {
    if size > 16 * 1024 { if let Some(pacer) = pacer { pacer.take(size).await; } }
}
async fn send_paced_json(tx: &mut Tx, chan: &mut Channel, v: &Value, pacer: &mut Option<pacer::Pacer>) -> Result<(), ()> {
    let mut plain = vec![KIND_JSON];
    plain.extend_from_slice(v.to_string().as_bytes());
    pace(pacer, plain.len()).await;
    tx.send(Message::Binary(chan.seal(&plain))).await.map_err(|_| ())
}

fn codes_match(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn pairing_allowed(
    expected: &str,
    expires: Instant,
    granted: bool,
    code: &str,
    desktop: bool,
) -> bool {
    Instant::now() < expires
        && desktop == granted
        && codes_match(expected, &code.to_ascii_uppercase())
}

fn desktop_allowed(id: &str) -> bool {
    state().devices.iter().any(|d| d.id == id && d.desktop)
}

fn pair_device(public_key: [u8; 32], code: &str, name: &str, desktop: bool) -> Option<String> {
    let mut st = state();
    let (expected, expires, granted) = st.pairing.clone()?;
    if !pairing_allowed(&expected, expires, granted, code, desktop) {
        return None;
    }
    st.pairing = None;
    if let Some(known) = st.devices.iter().find(|d| d.public_key == public_key) {
        return (known.desktop == desktop).then(|| known.id.clone());
    }
    let device = Device {
        id: hex(&random_bytes::<8>()),
        name: name.chars().take(64).collect(),
        public_key,
        paired_at: now_ms(),
        push_token: None,
        desktop,
        only_when_away: true,
        sound: true,
        muted_tiles: Vec::new(),
    };
    let id = device.id.clone();
    st.devices.push(device);
    sync_relay(&mut st);
    save_state(&st);
    Some(id)
}

fn authorize(public_key: &[u8; 32]) -> Option<String> {
    state()
        .devices
        .iter()
        .find(|d| &d.public_key == public_key)
        .map(|d| d.id.clone())
}

fn device_active(id: &str) -> bool {
    let st = state();
    st.enabled && st.devices.iter().any(|d| d.id == id)
}

async fn next_data(rx: &mut Rx) -> Option<Message> {
    loop {
        match rx.next().await?.ok()? {
            Message::Ping(_) | Message::Pong(_) => continue,
            msg => return Some(msg),
        }
    }
}

async fn handshake(tx: &mut Tx, rx: &mut Rx) -> Option<(Channel, String)> {
    let Message::Text(hello) = next_data(rx).await? else {
        return None;
    };
    let hello: Value = serde_json::from_str(&hello).ok()?;
    if hello["t"] != "hello" {
        return None;
    }
    let client_pk: [u8; 32] = decode_fixed(hello["pk"].as_str()?)?;
    let client_nonce: [u8; 24] = decode_fixed(hello["n"].as_str()?)?;
    let server_nonce: [u8; 24] = random_bytes();
    let (secret, server_pk) = {
        let st = state();
        (st.secret.clone(), server_public_key(&st))
    };
    let reply = json!({
        "t": "hello",
        "v": PROTOCOL_VERSION,
        "pk": b64().encode(server_pk),
        "n": b64().encode(server_nonce),
    });
    tx.send(Message::Text(reply.to_string())).await.ok()?;

    let key = session_key(
        &secret,
        &client_pk,
        &client_pk,
        &server_pk,
        &client_nonce,
        &server_nonce,
    )?;
    let mut chan = Channel::new(&key, 1 - wire::DIR_CLIENT);
    let Message::Binary(first) = next_data(rx).await? else {
        return None;
    };
    let intro = parse_json(&chan.open(&first)?)?;
    let device_id = match intro["t"].as_str() {
        Some("pair") => pair_device(
            client_pk,
            intro["code"].as_str().unwrap_or_default(),
            intro["name"].as_str().unwrap_or("Phone"),
            intro["capability"].as_str() == Some("desktop"),
        ),
        Some("auth") => authorize(&client_pk),
        _ => None,
    };
    let Some(device_id) = device_id else {
        let _ = send_json(tx, &mut chan, &json!({ "t": "denied" })).await;
        return None;
    };
    let welcome = json!({
        "t": "welcome",
        "v": PROTOCOL_VERSION,
        "deviceId": device_id,
        "host": host_name(),
        "addresses": lan_addresses(),
    });
    send_json(tx, &mut chan, &welcome).await.ok()?;
    Some((chan, device_id))
}

fn lookup(tile_id: &str) -> Option<Arc<Session>> {
    sessions().lock().unwrap().get(tile_id).cloned()
}

fn tile_kind(tile_id: &str) -> &'static str {
    if tile_id.starts_with("run:") {
        "run"
    } else if tile_id.starts_with("build:") {
        "build"
    } else {
        "terminal"
    }
}

fn shell_snippet(session: &Session) -> Option<Value> {
    let mut parser = session.parser.lock().unwrap_or_else(|e| e.into_inner());
    if parser.screen().alternate_screen() {
        return None;
    }
    let view = reflow::logical_lines(parser.screen_mut(), SNIPPET_ROWS);
    drop(parser);
    let texts: Vec<&str> = view.lines.iter().map(reflow::TextLine::text).collect();
    activity::shell_snippet(&texts)
}

fn tile_snippet(session: &Session, agent: Option<&str>) -> Option<Value> {
    if agent.is_some() {
        return activity::agent_snippet(&session.tile_id);
    }
    if tile_kind(&session.tile_id) != "terminal" {
        return None;
    }
    shell_snippet(session)
}

pub(crate) fn transcript_mtime_ms(binding: &Value) -> Option<u64> {
    let session_id = binding["agentSessionId"].as_str()?;
    let agent = binding["agent"].as_str().unwrap_or("claude");
    let path = find_agent_transcript(agent, session_id, binding["cwd"].as_str())?;
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

struct CanvasTileInfo {
    id: String,
    tile_type: String,
    cwd: Option<String>,
    file_path: Option<String>,
    title: Option<String>,
    user_title: Option<String>,
    branch: Option<String>,
    space_id: String,
    space_name: String,
    group_info: Option<groups::TileGroupInfo>,
    space_order: usize,
    chat_session_id: Option<String>,
    chat_provider: Option<String>,
}

struct SessionView {
    tile_id: String,
    kind: &'static str,
    title: Option<String>,
    cwd: Option<String>,
    branch: Option<String>,
    alive: bool,
    agent: Option<String>,
    model: Option<Value>,
    status: Value,
    snippet: Option<Value>,
    last_activity: Option<u64>,
    subagents: Value,
    shells: Value,
}

fn state_list(state: &serde_json::Map<String, Value>, key: &str) -> Value {
    match state.get(key) {
        Some(Value::Array(items)) => Value::Array(items.clone()),
        _ => json!([]),
    }
}

fn chat_subagents_json(session: &chat_session::Session) -> Value {
    session
        .subagents
        .iter()
        .filter(|a| a.status == chat_session::SubagentStatus::Running)
        .map(|a| json!({
            "id": a.id,
            "type": Value::Null,
            "description": a.description,
            "status": "running",
            "tool": Value::Null,
            "startedAt": Value::Null,
        }))
        .collect()
}

fn chat_shells_json(session: &chat_session::Session) -> Value {
    session
        .shells
        .iter()
        .filter(|s| s.status == chat_session::ShellStatus::Running)
        .map(|s| json!({
            "id": s.id,
            "command": s.command,
            "description": Value::Null,
            "startedAt": Value::Null,
        }))
        .collect()
}

async fn read_space_index(index_name: &str, dir: &str) -> Option<Vec<CanvasTileInfo>> {
    let v = match crate::service_bridge::call("store_read", json!({"name": index_name})).await {
        Ok(v) if v.is_object() => v,
        _ => return None,
    };
    let order: Vec<String> = v["order"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if order.is_empty() { return None; }
    let mut result = Vec::new();
    for (space_order, space_id) in order.iter().enumerate() {
        let space_data = match crate::service_bridge::call(
            "store_read",
            json!({"name": format!("{dir}/{space_id}.json")}),
        ).await {
            Ok(v) if v.is_object() => v,
            _ => continue,
        };
        let space_name = space_data["name"].as_str().unwrap_or("").to_string();
        result.extend(canvas_tiles_for_space(space_id, &space_name, &space_data["state"], space_order));
    }
    Some(result)
}

async fn canvas_all_tiles() -> Vec<CanvasTileInfo> {
    if let Some(tiles) = read_space_index("spaces.json", "spaces").await {
        return tiles;
    }
    if let Some(tiles) = read_space_index("tabs.json", "tabs").await {
        return tiles;
    }
    let fallback = canvas_tiles_from_workspaces().await;
    if fallback.is_empty() {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            eprintln!("[mobile] canvas: no spaces, tabs, or workspaces found");
        }
    }
    fallback
}

async fn canvas_tiles_from_workspaces() -> Vec<CanvasTileInfo> {
    let index = match crate::service_bridge::call("store_read", json!({"name": "workspaces.json"})).await {
        Ok(v) if v.is_object() => v,
        Ok(_) => return vec![],
        Err(e) => {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                eprintln!("[mobile] workspace fallback read failed: {e}");
            }
            return vec![];
        }
    };
    let order: Vec<String> = index["order"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut result = Vec::new();
    let mut space_order = 0usize;
    for ws_id in &order {
        let ws_data = match crate::service_bridge::call(
            "store_read",
            json!({"name": format!("workspaces/{ws_id}.json")}),
        ).await {
            Ok(v) if v.is_object() => v,
            _ => continue,
        };
        let ws_name = ws_data["meta"]["name"].as_str().unwrap_or("").to_string();
        let Some(tabs) = ws_data["tabs"].as_array() else { continue };
        for tab in tabs {
            let space_id = tab["id"].as_str().unwrap_or("").to_string();
            let name = tab["name"].as_str().unwrap_or("");
            let space_name = match (order.len() > 1, tabs.len() > 1) {
                (false, _) => name.to_string(),
                (true, true) => format!("{ws_name} / {name}"),
                (true, false) => ws_name.clone(),
            };
            result.extend(canvas_tiles_for_space(&space_id, &space_name, &tab["state"], space_order));
            space_order += 1;
        }
    }
    result
}

fn canvas_tiles_for_space(space_id: &str, space_name: &str, state: &Value, space_order: usize) -> Vec<CanvasTileInfo> {
    let Some(raw_tiles) = state["tiles"].as_array() else { return vec![] };
    let all_tiles: Vec<Value> = raw_tiles.iter().cloned().collect();
    let frames: Vec<Value> = state["frames"]
        .as_array()
        .map_or_else(Vec::new, |a| a.iter().cloned().collect());
    let view_projects: Vec<String> = state["projectView"]["projects"]
        .as_array()
        .map_or_else(Vec::new, |a| {
            a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
        });
    let projects = groups::sync_project_view_with_tiles(&view_projects, &frames);
    let project_groups = groups::build_project_groups(&groups::GroupInputs {
        frames: &frames,
        tiles: &all_tiles,
        projects: &projects,
    });
    let group_map = groups::assign_group_info(&project_groups);
    let mut result = Vec::new();
    for tile in &all_tiles {
        if tile["orchWorker"].as_bool().unwrap_or(false) { continue }
        if tile["runId"].is_string() { continue }
        if tile["runCwd"].is_string() { continue }
        let Some(id) = tile["id"].as_str() else { continue };
        let tile_type = tile["type"].as_str().unwrap_or("").to_string();
        let user_title = tile["userTitle"].as_str().map(str::to_string);
        let title = user_title.clone()
            .or_else(|| tile["boardTitle"].as_str().map(str::to_string))
            .or_else(|| tile["oscTitle"].as_str().map(str::to_string))
            .or_else(|| tile["autoTitle"].as_str().map(str::to_string))
            .or_else(|| {
                tile["filePath"].as_str().and_then(|fp| {
                    std::path::Path::new(fp)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_string)
                })
            });
        let cwd = if tile_type == "term" {
            tile["cwd"].as_str().map(str::to_string)
        } else {
            tile["cwd"].as_str()
                .or_else(|| tile["folderPath"].as_str())
                .or_else(|| tile["workspacePath"].as_str())
                .map(str::to_string)
        };
        let chat_session_id = tile["chatSessionId"].as_str().map(str::to_string);
        let chat_provider = tile["chatProvider"].as_str().map(str::to_string);
        result.push(CanvasTileInfo {
            id: id.to_string(),
            tile_type,
            cwd,
            file_path: tile["filePath"].as_str().map(str::to_string),
            title,
            user_title,
            branch: tile["branch"].as_str().map(str::to_string),
            space_id: space_id.to_string(),
            space_name: space_name.to_string(),
            group_info: group_map.get(id).cloned(),
            space_order,
            chat_session_id,
            chat_provider,
        });
    }
    result
}

fn session_to_view(s: &Arc<Session>) -> SessionView {
    let binding = read_binding_rec(&s.tile_id);
    let agent = binding
        .as_ref()
        .and_then(|b| b.get("agent").and_then(|a| a.as_str()).map(str::to_string));
    let last_activity = binding.as_ref().and_then(|b| {
        b.get("lastActivity").and_then(|t| t.as_u64()).or_else(|| transcript_mtime_ms(b))
    });
    let snippet = tile_snippet(s, agent.as_deref());
    let alive = !s.exited.load(Ordering::Relaxed);
    let (model, subagents, shells) = {
        let state = s.agent_state.lock().unwrap_or_else(|e| e.into_inner());
        let model = state.get("model").cloned();
        if alive {
            (model, state_list(&state, "subagents"), state_list(&state, "shells"))
        } else {
            (model, json!([]), json!([]))
        }
    };
    let cwd = s.effective_cwd().or_else(|| {
        binding.as_ref().and_then(|b| b["cwd"].as_str().map(str::to_string))
    });
    SessionView {
        tile_id: s.tile_id.clone(),
        kind: tile_kind(&s.tile_id),
        title: s.title.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        cwd,
        branch: s.branch.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        alive,
        agent,
        model,
        status: agent_status(&s.tile_id),
        snippet,
        last_activity,
        subagents,
        shells,
    }
}

fn merge_tiles(
    sessions: &[SessionView],
    canvas: &[CanvasTileInfo],
    workers: &HashMap<String, crate::orch::WorkerTile>,
    chat_sessions: &[chat_session::Session],
) -> Vec<Value> {
    let session_map: HashMap<&str, &SessionView> =
        sessions.iter().map(|s| (s.tile_id.as_str(), s)).collect();
    let canvas_ids: HashSet<&str> = canvas.iter().map(|c| c.id.as_str()).collect();

    let mut sorted_canvas: Vec<&CanvasTileInfo> = canvas.iter().collect();
    sorted_canvas.sort_by_key(|c| {
        let (gi, ti) = c
            .group_info
            .as_ref()
            .map_or((usize::MAX, usize::MAX), |g| (g.index, g.order));
        (c.space_order, gi, ti)
    });

    let mut result: Vec<Value> = Vec::new();

    for c in sorted_canvas {
        let worker = workers.get(c.id.as_str()).map(|w| json!({
            "runId": w.run_id,
            "runTitle": w.run_title,
            "taskTitle": w.task_title,
            "status": w.status,
        }));
        let space = json!({
            "id": c.space_id,
            "name": c.space_name,
        });
        let group = c.group_info.as_ref().map(|g| json!({
            "key": g.key,
            "kind": g.kind,
            "title": g.title,
            "path": g.path,
            "index": g.index,
            "outside": g.outside,
            "drifted": g.drifted,
        }));
        let order: Value = c.group_info.as_ref().map_or(Value::Null, |g| g.order.into());

        if c.tile_type == "term" {
            if let Some(sv) = session_map.get(c.id.as_str()) {
                let title = c.user_title.clone().or_else(|| sv.title.clone());
                let cwd = sv
                    .cwd
                    .clone()
                    .or_else(|| workers.get(c.id.as_str()).and_then(|w| w.worktree.clone()))
                    .or_else(|| c.cwd.clone());
                let account = sv.agent.as_deref().map(|a| crate::accounts::tile_account_json(&c.id, a)).unwrap_or(Value::Null);
                result.push(json!({
                    "tileId": c.id,
                    "type": c.tile_type,
                    "kind": sv.kind,
                    "title": title,
                    "cwd": cwd,
                    "branch": sv.branch,
                    "alive": sv.alive,
                    "agent": sv.agent,
                    "model": sv.model,
                    "status": sv.status,
                    "snippet": sv.snippet,
                    "subagents": sv.subagents,
                    "shells": sv.shells,
                    "lastActivity": sv.last_activity,
                    "dormant": false,
                    "filePath": c.file_path,
                    "group": group,
                    "order": order,
                    "space": space,
                    "worker": worker,
                    "account": account,
                }));
            } else {
                let binding = read_binding_rec(&c.id);
                let agent = binding
                    .as_ref()
                    .and_then(|b| b.get("agent").and_then(|a| a.as_str()).map(str::to_string));
                let last_activity = binding.as_ref().and_then(|b| {
                    b.get("lastActivity")
                        .and_then(|t| t.as_u64())
                        .or_else(|| transcript_mtime_ms(b))
                });
                let account = agent.as_deref().map(|a| crate::accounts::tile_account_json(&c.id, a)).unwrap_or(Value::Null);
                result.push(json!({
                    "tileId": c.id,
                    "type": c.tile_type,
                    "kind": "terminal",
                    "title": c.title,
                    "cwd": c.cwd,
                    "branch": c.branch,
                    "alive": false,
                    "agent": agent,
                    "model": Value::Null,
                    "status": Value::Null,
                    "snippet": Value::Null,
                    "subagents": json!([]),
                    "shells": json!([]),
                    "lastActivity": last_activity,
                    "dormant": true,
                    "filePath": c.file_path,
                    "group": group,
                    "order": order,
                    "space": space,
                    "worker": Value::Null,
                    "account": account,
                }));
            }
        } else if c.tile_type == "chat" {
            use std::str::FromStr as _;
            let session = c.chat_session_id.as_deref()
                .and_then(|id| chat_session::SessionId::from_str(id).ok())
                .and_then(|id| chat_sessions.iter().find(|s| s.id == id));
            let agent = session
                .map(|s| native_chat::provider_label(s.provider).to_string())
                .or_else(|| c.chat_provider.clone())
                .unwrap_or_else(|| "chat".to_string());
            let model = session.and_then(|s| s.model.as_deref()).map(|m| json!(m)).unwrap_or(Value::Null);
            let account = crate::accounts::session_account_json(&agent, session.and_then(|s| s.account.as_deref()));
            let asking = session.is_some_and(|s| {
                crate::chat_sessions::manager().is_some_and(|m| m.is_asking(s.id))
            });
            let status = match session {
                Some(_) if asking => json!("waiting"),
                Some(s) => native_chat::status_value(&s.status),
                None => json!("idle"),
            };
            let title = c.user_title.clone()
                .or_else(|| session.map(|s| s.title.clone()).filter(|t| !t.is_empty()))
                .or_else(|| c.title.clone());
            let last_activity = session.map(|s| {
                crate::chat_sessions::manager()
                    .and_then(|m| m.last_activity(s.id))
                    .unwrap_or(s.created_at * 1000)
            });
            result.push(json!({
                "tileId": c.id,
                "type": c.tile_type,
                "kind": "chat",
                "title": title,
                "cwd": c.cwd,
                "branch": Value::Null,
                "alive": true,
                "dormant": false,
                "agent": agent,
                "model": model,
                "status": status,
                "snippet": Value::Null,
                "subagents": session.map_or_else(|| json!([]), chat_subagents_json),
                "shells": session.map_or_else(|| json!([]), chat_shells_json),
                "lastActivity": last_activity,
                "filePath": c.file_path,
                "group": group,
                "order": order,
                "space": space,
                "worker": Value::Null,
                "account": account,
            }));
        } else {
            result.push(json!({
                "tileId": c.id,
                "type": c.tile_type,
                "kind": "canvas",
                "title": c.title,
                "cwd": c.cwd,
                "branch": Value::Null,
                "alive": false,
                "agent": Value::Null,
                "model": Value::Null,
                "status": Value::Null,
                "snippet": Value::Null,
                "subagents": json!([]),
                "shells": json!([]),
                "lastActivity": Value::Null,
                "dormant": false,
                "filePath": c.file_path,
                "group": group,
                "order": order,
                "space": space,
                "worker": Value::Null,
            }));
        }
    }

    let mut orphans: Vec<&SessionView> = sessions
        .iter()
        .filter(|s| !canvas_ids.contains(s.tile_id.as_str()))
        .collect();
    orphans.sort_by(|a, b| a.tile_id.cmp(&b.tile_id));

    for sv in orphans {
        let worker = workers.get(sv.tile_id.as_str()).map(|w| json!({
            "runId": w.run_id,
            "runTitle": w.run_title,
            "taskTitle": w.task_title,
            "status": w.status,
        }));
        let cwd = sv
            .cwd
            .clone()
            .or_else(|| workers.get(sv.tile_id.as_str()).and_then(|w| w.worktree.clone()));
        let account = sv.agent.as_deref().map(|a| crate::accounts::tile_account_json(&sv.tile_id, a)).unwrap_or(Value::Null);
        result.push(json!({
            "tileId": sv.tile_id,
            "type": Value::Null,
            "kind": sv.kind,
            "title": sv.title,
            "cwd": cwd,
            "branch": sv.branch,
            "alive": sv.alive,
            "agent": sv.agent,
            "model": sv.model,
            "status": sv.status,
            "snippet": sv.snippet,
            "subagents": sv.subagents,
            "shells": sv.shells,
            "lastActivity": sv.last_activity,
            "dormant": false,
            "filePath": Value::Null,
            "group": Value::Null,
            "order": Value::Null,
            "space": Value::Null,
            "worker": worker,
            "account": account,
        }));
    }

    result
}

async fn tile_activity_json() -> Value {
    let mut chats = serde_json::Map::new();
    let mut terminals = serde_json::Map::new();
    if let Value::Array(tiles) = tiles_json().await {
        for tile in tiles {
            if let (Some(id), Some(at)) = (tile["tileId"].as_str(), tile["lastActivity"].as_u64()) {
                let group = if tile["kind"] == "chat" { &mut chats } else { &mut terminals };
                group.insert(id.to_string(), json!(at));
            }
        }
    }
    json!({ "chats": chats, "terminals": terminals })
}

async fn tiles_json() -> Value {
    let session_list: Vec<Arc<Session>> = sessions().lock().unwrap().values().cloned().collect();
    let views: Vec<SessionView> = session_list.iter().map(session_to_view).collect();
    let canvas = pending_chat_canvas(canvas_all_tiles().await);
    let workers = crate::orch::worker_tiles();
    let chat_sessions = crate::chat_sessions::manager()
        .map(|m| m.list())
        .unwrap_or_default();
    Value::Array(merge_tiles(&views, &canvas, &workers, &chat_sessions))
}

fn pending_chat_canvas(canvas: Vec<CanvasTileInfo>) -> Vec<CanvasTileInfo> {
    let known: HashSet<String> = canvas.iter().map(|c| c.id.clone()).collect();
    let mut canvas = canvas;
    let sessions = crate::chat_sessions::manager()
        .map(|m| m.list())
        .unwrap_or_default();
    for (tile_id, session_id) in crate::chat_sessions::tile_sessions() {
        if known.contains(&tile_id) {
            continue;
        }
        let session = sessions.iter().find(|s| s.id == session_id);
        canvas.push(CanvasTileInfo {
            id: tile_id,
            tile_type: "chat".to_string(),
            cwd: session.map(|s| s.cwd.to_string_lossy().into_owned()),
            file_path: None,
            title: session.map(|s| s.title.clone()).filter(|t| !t.is_empty()),
            user_title: None,
            branch: None,
            space_id: String::new(),
            space_name: String::new(),
            group_info: None,
            space_order: usize::MAX,
            chat_session_id: Some(session_id.to_string()),
            chat_provider: session.map(|s| native_chat::provider_label(s.provider).to_string()),
        });
    }
    canvas
}

fn str_param<'a>(p: &'a Value, key: &str) -> Result<&'a str, String> {
    p.get(key).and_then(|v| v.as_str()).ok_or_else(|| format!("missing {key}"))
}

fn live_session(tile_id: &str) -> Result<Arc<Session>, String> {
    lookup(tile_id).ok_or_else(|| "no session for tile".to_string())
}

fn agent_statuses() -> MutexGuard<'static, HashMap<String, Value>> {
    static STATUS: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    STATUS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn agent_compactings() -> MutexGuard<'static, HashMap<String, bool>> {
    static COMPACTING: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    COMPACTING
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn record_status(tile_id: &str, status: &Value) {
    if !status.is_string() {
        return;
    }
    if status != "waiting" {
        prompt::clear(tile_id);
    }
    if status == "exited" {
        agent_statuses().remove(tile_id);
        agent_compactings().remove(tile_id);
        return;
    }
    agent_statuses().insert(tile_id.to_string(), status.clone());
}

pub fn record_compacting(tile_id: &str, compacting: bool) {
    if compacting {
        agent_compactings().insert(tile_id.to_string(), true);
    } else {
        agent_compactings().remove(tile_id);
    }
}

fn agent_status(tile_id: &str) -> Value {
    agent_statuses().get(tile_id).cloned().unwrap_or(Value::Null)
}

fn agent_compacting(tile_id: &str) -> bool {
    agent_compactings().get(tile_id).copied().unwrap_or(false)
}

pub(crate) fn model_label_from(model_id: &str, catalog: Option<&Vec<Value>>) -> String {
    let base_id = model_id.split('[').next().unwrap_or(model_id).to_lowercase();
    let is_1m = model_id.to_lowercase().contains("[1m]");
    let entry = catalog.and_then(|c| {
        c.iter().find(|e| e["id"].as_str().map_or(false, |id| id == base_id))
    });
    if let Some(entry) = entry {
        let name = entry["name"].as_str().unwrap_or(model_id);
        let ctx_window = entry["contextWindow"].as_u64();
        const OPTIONAL_1M: &[&str] = &["claude-opus-4-6", "claude-sonnet-4-6"];
        let is_optional_1m = OPTIONAL_1M.contains(&base_id.as_str());
        let context = if is_optional_1m {
            Some(if is_1m { "1M" } else { "200k" }.to_string())
        } else {
            match ctx_window {
                None => if is_1m { Some("1M".to_string()) } else { None },
                Some(w) if w >= 1_000_000 => Some("1M".to_string()),
                Some(w) => Some(format!("{}k", (w + 500) / 1000)),
            }
        };
        match context {
            Some(c) => format!("{name} \u{00b7} {c}"),
            None => name.to_string(),
        }
    } else {
        model_id.to_string()
    }
}

fn agent_model_label(tile_id: &str) -> Value {
    let Some(session) = lookup(tile_id) else { return Value::Null; };
    let state = session.agent_state.lock().unwrap_or_else(|e| e.into_inner());
    let model_id = match state.get("model").and_then(|v| v.as_str()) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => return Value::Null,
    };
    let catalog = state.get("modelCatalog").and_then(|v| v.as_array());
    Value::String(model_label_from(&model_id, catalog))
}

fn agent_effort(tile_id: &str) -> Value {
    let Some(session) = lookup(tile_id) else { return Value::Null; };
    let state = session.agent_state.lock().unwrap_or_else(|e| e.into_inner());
    state.get("effort").cloned().unwrap_or(Value::Null)
}

fn agent_context(tile_id: &str) -> Value {
    let Some(session) = lookup(tile_id) else { return Value::Null; };
    let state = session.agent_state.lock().unwrap_or_else(|e| e.into_inner());
    context_view(&state)
}

fn context_view(state: &serde_json::Map<String, Value>) -> Value {
    let tokens = state.get("contextTokens").cloned().unwrap_or(Value::Null);
    let mut percent = state.get("contextPercent").cloned().unwrap_or(Value::Null);
    let mut window = state.get("contextWindow").cloned().unwrap_or(Value::Null);
    if tokens.is_null() && percent.is_null() && window.is_null() {
        return Value::Null;
    }
    let compact_at = state.get("compactAt").and_then(Value::as_f64).filter(|t| *t > 0.0);
    if let (Some(at), Some(used)) = (compact_at, tokens.as_f64()) {
        percent = Value::from((used / at * 100.0).round());
        if let Some(w) = state.get("compactWindow").filter(|w| w.as_u64().is_some()) {
            window = w.clone();
        }
    }
    serde_json::json!({ "tokens": tokens, "percent": percent, "window": window })
}

fn has_devices() -> bool {
    let st = state();
    st.enabled && !st.devices.is_empty()
}

fn agent_name(agent: &str) -> &'static str {
    match agent {
        "codex" => "Codex",
        "acp" | "antigravity" => "Antigravity",
        _ => "Claude",
    }
}

fn prompt_title(name: &str, view: &Value) -> String {
    match view["kind"].as_str() {
        Some("question") => format!("{name} has a question"),
        Some("plan") => format!("{name} has a plan ready"),
        _ => format!("{name} wants to use {}", view["tool"].as_str().unwrap_or("a tool")),
    }
}

fn prompt_push(view: &Value) -> Value {
    let category = match (view["kind"].as_str(), view["always"].is_string()) {
        (Some("tool"), true) => Value::from("permission-always"),
        (Some("tool"), false) => Value::from("permission"),
        _ => Value::Null,
    };
    json!({ "promptId": view["id"], "kind": view["kind"], "categoryId": category })
}

pub fn agent_event(tile_id: &str, event: &str, evt: &Value) -> Option<String> {
    let worker = crate::orch::worker_tiles().contains_key(tile_id);
    match event {
        "permission" if has_devices() => {
            let view = prompt::open(tile_id, evt);
            if !worker {
                notify(&terminal_push(tile_id, prompt_title("Claude", &view), Some(&view)));
            }
            view["id"].as_str().map(str::to_string)
        }
        "stop" if worker => None,
        "stop" => {
            let title = format!("{} finished", agent_name(evt["agent"].as_str().unwrap_or_default()));
            notify(&terminal_push(tile_id, title, None));
            None
        }
        _ => None,
    }
}

fn terminal_push<'a>(tile_id: &'a str, title: String, prompt: Option<&'a Value>) -> AgentPush<'a> {
    let cwd = lookup(tile_id).and_then(|s| s.effective_cwd()).unwrap_or_default();
    let agent = read_binding_rec(tile_id)
        .and_then(|b| b["agent"].as_str().map(String::from))
        .unwrap_or_else(|| "claude".into());
    AgentPush { tile_id, title, prompt, agent, project: project_name(std::path::Path::new(&cwd)) }
}

pub fn chat_event(session: chat_session::Session, event: chat_session::SessionEvent) {
    if !has_devices() {
        return;
    }
    tokio::spawn(async move {
        let Some(tile_id) = chat_session_tile(session.id).await else { return };
        if crate::orch::worker_tiles().contains_key(&tile_id) {
            return;
        }
        let agent = native_chat::provider_label(session.provider);
        let prompt = native_chat::push_prompt(&event);
        let title = match &prompt {
            Some(view) => prompt_title(agent_name(agent), view),
            None => format!("{} finished", agent_name(agent)),
        };
        notify(&AgentPush {
            tile_id: &tile_id,
            title,
            prompt: prompt.as_ref(),
            agent: agent.to_string(),
            project: project_name(&session.cwd),
        });
    });
}

// Only mounted chats are in the tile map, so a chat in another space is found through the saved canvas.
async fn chat_session_tile(session_id: chat_session::SessionId) -> Option<String> {
    let id = session_id.to_string();
    let saved = canvas_all_tiles().await.into_iter().find(|tile| tile.chat_session_id.as_deref() == Some(id.as_str()));
    saved.map(|tile| tile.id).or_else(|| {
        crate::chat_sessions::tile_sessions().into_iter().find(|(_, session)| *session == session_id).map(|(tile, _)| tile)
    })
}

fn is_push_token(token: &str) -> bool {
    token.len() <= 256 && token.ends_with(']') && PUSH_TOKEN_PREFIXES.iter().any(|p| token.starts_with(p))
}

fn register_push(device_id: &str, token: &str) {
    let mut st = state();
    let mut changed = false;
    for device in st.devices.iter_mut() {
        let next = if device.id == device_id {
            Some(token.to_string())
        } else if device.push_token.as_deref() == Some(token) {
            None
        } else {
            device.push_token.clone()
        };
        if device.push_token != next {
            device.push_token = next;
            changed = true;
        }
    }
    if changed {
        save_state(&st);
    }
}

fn drop_push_tokens(tokens: &[String]) {
    let mut st = state();
    for device in st.devices.iter_mut() {
        if device.push_token.as_ref().is_some_and(|t| tokens.contains(t)) {
            device.push_token = None;
        }
    }
    save_state(&st);
}

fn project_name(cwd: &std::path::Path) -> String {
    cwd.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Panorama")
        .to_string()
}

fn push_devices<'a>(devices: &'a [Device], tile_id: &str, desktop_in_use: bool) -> Vec<(&'a str, bool)> {
    devices.iter()
        .filter(|d| !d.muted_tiles.iter().any(|tile| tile == tile_id) && !(d.only_when_away && desktop_in_use))
        .filter_map(|d| d.push_token.as_deref().map(|token| (token, d.sound)))
        .collect()
}

fn set_push_sound(msg: &mut Value, sound: bool) {
    if sound {
        msg["sound"] = json!("default");
    }
}

struct AgentPush<'a> {
    tile_id: &'a str,
    title: String,
    project: String,
    agent: String,
    prompt: Option<&'a Value>,
}

fn notify(push: &AgentPush) {
    let AgentPush { tile_id, title, project, agent, prompt } = push;
    let (devices, host_key) = {
        let st = state();
        if !st.enabled {
            return;
        }
        (st.devices.clone(), b64().encode(server_public_key(&st)))
    };
    let devices = push_devices(&devices, tile_id, presence::desktop_in_use());
    if devices.is_empty() {
        return;
    }
    let body = format!("{project} · {}", host_name());
    let extra = prompt.map(prompt_push).unwrap_or(Value::Null);
    let messages: Vec<Value> = devices
        .iter()
        .map(|(to, sound)| {
            let mut msg = json!({
                "to": to,
                "title": title,
                "body": body,
                "priority": "high",
                "channelId": PUSH_CHANNEL,
                "tag": tile_id,
                "collapseId": tile_id,
                "data": {
                    "tag": tile_id,
                    "hostKey": host_key,
                    "tileId": tile_id,
                    "title": project,
                    "agent": agent,
                    "promptId": extra["promptId"],
                    "kind": extra["kind"],
                },
            });
            set_push_sound(&mut msg, *sound);
            if extra["categoryId"].is_string() {
                msg["categoryId"] = extra["categoryId"].clone();
            }
            msg
        })
        .collect();
    std::thread::spawn(move || send_push(&messages));
}

fn send_push(messages: &[Value]) {
    let agent = ureq::AgentBuilder::new().timeout(PUSH_TIMEOUT).build();
    let reply = agent
        .post(PUSH_URL)
        .set("accept", "application/json")
        .set("content-type", "application/json")
        .send_string(&Value::from(messages.to_vec()).to_string())
        .map_err(|e| e.to_string())
        .and_then(|res| res.into_string().map_err(|e| e.to_string()));
    let body = match reply {
        Ok(body) => body,
        Err(e) => {
            eprintln!("mobile: push failed: {e}");
            return;
        }
    };
    let tickets: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let gone = unregistered_tokens(messages, &tickets);
    if !gone.is_empty() {
        drop_push_tokens(&gone);
    }
}

fn unregistered_tokens(messages: &[Value], tickets: &Value) -> Vec<String> {
    let Some(list) = tickets["data"].as_array() else {
        return Vec::new();
    };
    list.iter()
        .zip(messages)
        .filter(|(ticket, _)| ticket["details"]["error"] == "DeviceNotRegistered")
        .filter_map(|(_, msg)| msg["to"].as_str().map(str::to_string))
        .collect()
}

#[derive(Default)]
struct TermSub {
    hash: u64,
    text: bool,
    lines: Vec<reflow::TextLine>,
    cursor: Option<[u32; 2]>,
}

#[derive(Default)]
struct Subs {
    device_id: String,
    terms: HashMap<String, TermSub>,
    chats: HashMap<String, ChatCursor>,
    live_seen: HashMap<String, Value>,
    native_chats: HashMap<String, native_chat::NativeChatSub>,
    native_checked: Option<std::time::Instant>,
    drafts_seen: HashMap<String, u64>,
}

fn live_states() -> MutexGuard<'static, HashMap<String, Value>> {
    static LIVE: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    LIVE.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn live_seq(live: &Value) -> u64 {
    live["seq"].as_u64().unwrap_or(0)
}

pub fn record_live(body: &[u8]) {
    let Ok(mut live) = serde_json::from_slice::<Value>(body) else {
        return;
    };
    let Some(tile_id) = live["tileId"].as_str().map(str::to_string) else {
        return;
    };
    if let Some(obj) = live.as_object_mut() {
        obj.remove("tileId");
    }
    let mut states = live_states();
    let newer = states.get(&tile_id).map_or(true, |prev| {
        live["turnId"] != prev["turnId"] || live_seq(&live) > live_seq(prev)
    });
    if newer {
        states.insert(tile_id, live);
    }
}

fn live_snapshot(tile_id: &str) -> Option<Value> {
    live_states().get(tile_id).cloned()
}
#[derive(Clone, Default, PartialEq)]
struct ChatCursor {
    session_id: String,
    offset: u64,
    status: Value,
    compacting: bool,
    prompt: Value,
    model: Value,
    effort: Value,
    context: Value,
}

fn transcript_for(tile_id: &str) -> Result<(String, Option<PathBuf>), String> {
    let binding = read_binding_rec(tile_id).ok_or("tile has no agent")?;
    let agent = binding["agent"].as_str().unwrap_or_default();
    if agent != "claude" && agent != "codex" {
        return Err("chat is only available for Claude and Codex tiles".into());
    }
    let Some(session_id) = binding["agentSessionId"].as_str().filter(|s| !s.is_empty()) else {
        return Ok((String::new(), None));
    };
    Ok((session_id.to_string(), find_agent_transcript(agent, session_id, binding["cwd"].as_str())))
}

fn chat_update(tile_id: &str, cursor: Option<&ChatCursor>) -> Result<(ChatCursor, Value), String> {
    let (session_id, path) = transcript_for(tile_id)?;
    let offset = cursor.filter(|c| c.session_id == session_id).map(|c| c.offset);
    let chunk = match path {
        Some(path) => chat::read_chunk(&path, offset).map_err(|e| e.to_string())?,
        None => chat::ChatChunk {
            items: Vec::new(),
            offset: offset.unwrap_or(0),
            older: None,
        },
    };
    let model = agent_model_label(tile_id);
    let effort = agent_effort(tile_id);
    let context = agent_context(tile_id);
    let compacting = agent_compacting(tile_id);
    let next = ChatCursor {
        session_id: session_id.clone(),
        offset: chunk.offset,
        status: agent_status(tile_id),
        compacting,
        prompt: prompt::current(tile_id),
        model: model.clone(),
        effort: effort.clone(),
        context: context.clone(),
    };
    let body = json!({
        "sessionId": session_id,
        "reset": offset.is_none(),
        "offset": chunk.offset,
        "older": chunk.older,
        "items": chunk.items,
        "status": next.status,
        "compacting": compacting,
        "prompt": next.prompt,
        "model": model,
        "effort": effort,
        "context": context,
    });
    Ok((next, body))
}

fn chat_changed(tile_id: &str, cursor: &ChatCursor) -> bool {
    let Ok((session_id, path)) = transcript_for(tile_id) else {
        return false;
    };
    let grown = path
        .and_then(|p| std::fs::metadata(p).ok())
        .map_or(false, |m| m.len() > cursor.offset);
    session_id != cursor.session_id
        || grown
        || agent_status(tile_id) != cursor.status
        || agent_compacting(tile_id) != cursor.compacting
        || prompt::current(tile_id) != cursor.prompt
        || agent_model_label(tile_id) != cursor.model
        || agent_effort(tile_id) != cursor.effort
        || agent_context(tile_id) != cursor.context
}

const NATIVE_FOLLOW_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

async fn follow_native_sessions(subs: &mut Subs) {
    if subs.native_chats.is_empty() || subs.native_checked.is_some_and(|at| at.elapsed() < NATIVE_FOLLOW_INTERVAL) {
        return;
    }
    subs.native_checked = Some(std::time::Instant::now());
    let canvas = canvas_all_tiles().await;
    let tile_ids: Vec<String> = subs.native_chats.keys().cloned().collect();
    for tile_id in tile_ids {
        let Some(ct) = canvas.iter().find(|c| c.id == tile_id && c.tile_type == "chat") else { continue };
        if let Some(session_id) = ct.chat_session_id.as_deref().filter(|s| !s.is_empty()) {
            follow_native_session(subs, &tile_id, session_id, ct.cwd.as_deref());
        }
    }
}

fn follow_native_session(subs: &mut Subs, tile_id: &str, session_id: &str, cwd: Option<&str>) {
    let Some(sub) = subs.native_chats.get(tile_id) else { return };
    if sub.session_id.to_string() == session_id {
        return;
    }
    match native_chat::subscribe(session_id, cwd, None, None) {
        Ok((mut sub, _)) => {
            sub.force_reset();
            subs.native_chats.insert(tile_id.to_string(), sub);
        }
        Err(e) => eprintln!("[mobile] chat tile {tile_id}: follow session {session_id} failed: {e}"),
    }
}

async fn native_chat_target(tile_id: &str, subs: &mut Subs) -> Result<Option<chat_session::SessionId>, String> {
    use std::str::FromStr as _;
    if live_session(tile_id).is_ok() {
        return Ok(None);
    }
    let canvas = canvas_tiles_settled().await;
    let Some(ct) = canvas.iter().find(|c| c.id == tile_id && c.tile_type == "chat") else {
        if let Some(session_id) = crate::chat_sessions::tile_session(tile_id) {
            let session_str = session_id.to_string();
            follow_native_session(subs, tile_id, &session_str, None);
            return Ok(Some(session_id));
        }
        return Ok(subs.native_chats.get(tile_id).map(|sub| sub.session_id));
    };
    let session_id = ct
        .chat_session_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| crate::chat_sessions::tile_session(tile_id).map(|id| id.to_string()))
        .ok_or_else(|| "open this chat on the desktop first".to_string())?;
    follow_native_session(subs, tile_id, &session_id, ct.cwd.as_deref());
    chat_session::SessionId::from_str(&session_id).map(Some).map_err(|_| "invalid session id".to_string())
}

async fn canvas_tiles_settled() -> Vec<CanvasTileInfo> {
    for _ in 0..10 {
        let tiles = canvas_all_tiles().await;
        if !tiles.is_empty() {
            return tiles;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Vec::new()
}

async fn subscribe_chat(p: &Value, subs: &mut Subs) -> Result<Value, String> {
    let tile_id = str_param(p, "tileId")?;
    let canvas = if live_session(tile_id).is_ok() { Vec::new() } else { canvas_tiles_settled().await };
    if let Some(ct) = canvas.iter().find(|c| c.id == tile_id && c.tile_type == "chat") {
        let session_id = ct
            .chat_session_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| crate::chat_sessions::tile_session(tile_id).map(|id| id.to_string()));
        let Some(session_id) = session_id else {
            subs.native_chats.remove(tile_id);
            return Ok(native_chat::empty_body());
        };
        let (sub, body) = native_chat::subscribe(&session_id, ct.cwd.as_deref(), p["offset"].as_u64(), p["sessionId"].as_str())?;
        subs.native_chats.insert(tile_id.to_string(), sub);
        return Ok(body);
    }
    if let Some(session_id) = crate::chat_sessions::tile_session(tile_id) {
        let (sub, body) = native_chat::subscribe(&session_id.to_string(), None, p["offset"].as_u64(), p["sessionId"].as_str())?;
        subs.native_chats.insert(tile_id.to_string(), sub);
        return Ok(body);
    }
    let resume = p["sessionId"].as_str().map(|session_id| ChatCursor {
        session_id: session_id.to_string(),
        offset: p["offset"].as_u64().unwrap_or(0),
        ..Default::default()
    });
    let (cursor, mut body) = chat_update(tile_id, resume.as_ref())?;
    subs.chats.insert(tile_id.to_string(), cursor);
    let live = live_snapshot(tile_id);
    let live = live.unwrap_or(Value::Null);
    subs.live_seen.insert(tile_id.to_string(), live.clone());
    body["live"] = live;
    Ok(body)
}

fn chat_endpoints() -> Value {
    let providers = crate::panorama_dir()
        .map(|base| crate::orch::settings::load(&base).providers)
        .unwrap_or_default();
    let endpoints: Vec<Value> = providers.iter().map(|p| json!({ "id": p.id, "label": p.label })).collect();
    json!({ "endpoints": endpoints })
}

async fn agent_history(p: &Value) -> Result<Value, String> {
    let tile_id = p["tileId"].as_str();
    let binding = tile_id.and_then(read_binding_rec);
    let agent = match p["agent"].as_str() {
        Some(agent) => agent.to_string(),
        None => binding.as_ref().and_then(|b| b["agent"].as_str()).ok_or("tile has no agent")?.to_string(),
    };
    let cwd = match p["cwd"].as_str() {
        Some(cwd) => cwd.to_string(),
        None => {
            let tile_id = tile_id.ok_or("missing cwd or tileId")?;
            tile_cwd(tile_id).or_else(|e| {
                binding.as_ref().and_then(|b| b["cwd"].as_str()).map(String::from).ok_or(e)
            })?
        }
    };
    let agent = if agent == "custom" { "claude".to_string() } else { agent };
    crate::service_bridge::call("agent_history", json!({ "agent": agent, "cwd": cwd, "tileId": tile_id }))
        .await
}

fn tile_cwd(tile_id: &str) -> Result<String, String> {
    match live_session(tile_id) {
        Ok(session) => session.effective_cwd().ok_or_else(|| "tile has no folder yet".to_string()),
        Err(e) => chat_tile_cwd(tile_id).ok_or(e),
    }
}

async fn work_cwd(tile_id: &str) -> Result<String, String> {
    let err = match tile_cwd(tile_id) {
        Ok(cwd) => return Ok(cwd),
        Err(e) => e,
    };
    let canvas = canvas_all_tiles().await;
    let tile = canvas.iter().find(|c| c.id == tile_id).ok_or(err)?;
    tile.cwd.clone().ok_or_else(|| "tile has no folder yet".to_string())
}

fn chat_tile_cwd(tile_id: &str) -> Option<String> {
    let session_id = crate::chat_sessions::tile_session(tile_id)?;
    let cwd = crate::chat_sessions::manager()?.session_cwd(session_id)?;
    cwd.to_str().map(String::from)
}

async fn file_scope(tile_id: &str, path: &str) -> Result<(String, String), String> {
    if let Ok(cwd) = tile_cwd(tile_id) {
        return Ok((cwd, path.to_string()));
    }
    let canvas = canvas_all_tiles().await;
    let tile = canvas.iter().find(|c| c.id == tile_id).ok_or_else(|| "no session for tile".to_string())?;
    if let Some(file_path) = tile.file_path.as_deref().filter(|fp| *fp == path) {
        let file = std::path::Path::new(file_path);
        let dir = file.parent().and_then(|d| d.to_str()).ok_or_else(|| "invalid path".to_string())?;
        let name = file.file_name().and_then(|n| n.to_str()).ok_or_else(|| "invalid path".to_string())?;
        return Ok((dir.to_string(), name.to_string()));
    }
    let cwd = tile.cwd.clone().ok_or_else(|| "tile has no folder yet".to_string())?;
    Ok((cwd, path.to_string()))
}

fn run_kind(p: &Value) -> &'static str {
    match p["kind"].as_str() {
        Some("build") => "build",
        _ => "run",
    }
}

fn parse_body(body: String) -> Result<Value, String> {
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    match v.get("error").and_then(Value::as_str) {
        Some(err) => Err(err.to_string()),
        None => Ok(v),
    }
}

async fn blocking<F>(f: F) -> Result<Value, String>
where
    F: FnOnce() -> Result<Value, String> + Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

async fn run_overview(tile_id: &str) -> Result<Value, String> {
    let cwd = work_cwd(tile_id).await?;
    let detect_cwd = cwd.clone();
    let commands = blocking(move || Ok(run_commands::detect_json(&detect_cwd))).await?;
    let status = |kind: &str| parse_body(run_status_json(run_lookup_tile(kind, tile_id)));
    Ok(json!({ "cwd": cwd, "commands": commands, "run": status("run")?, "build": status("build")? }))
}

fn stop_run(tile_id: &str, kind: &str) {
    let Some(s) = run_lookup_tile(kind, tile_id) else { return };
    if s.exited.load(Ordering::Relaxed) {
        forget_session(&s);
    } else {
        run_stop(&s);
    }
}

const METHODS: &[&str] = &[
    "caps", "ping", "host.call", "tiles.list", "tile.open", "chat.open", "chat.endpoints", "tile.rename", "tile.close",
    "run.list", "run.start", "run.stop", "git.status", "git.diff", "git.stage", "git.unstage",
    "git.commit", "git.push", "fs.list", "fs.read", "fs.search", "fs.image", "fs.dirs", "term.subscribe",
    "term.unsubscribe", "chat.subscribe", "chat.unsubscribe", "chat.older", "chat.image", "chat.draft", "chat.setDraft", "term.input",
    "agent.answer", "agent.attach", "agent.send", "agent.stop", "agent.rewind", "push.register", "push.prefs", "push.setPrefs", "push.mute",
    "agent.usage", "agent.history", "agent.models", "agent.select", "accounts.list", "accounts.switch", "accounts.rename",
    "accounts.project", "accounts.setProject",
];

async fn accounts_call(cmd: &str, body: Value) -> Result<Value, String> {
    let raw = crate::accounts::handle(cmd, body.to_string().as_bytes()).await;
    let v: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if v["ok"].as_bool() == Some(true) {
        return Ok(v);
    }
    Err(v["error"]["message"].as_str().unwrap_or("accounts error").to_string())
}

async fn set_tile_chat_session(tile_id: &str, session_id: &str) -> Result<(), String> {
    if ui::set_tile_chat_session(tile_id, session_id) {
        return Ok(());
    }
    patch_canvas_tile(tile_id, |tile| {
        tile["chatSessionId"] = json!(session_id);
        if let Some(obj) = tile.as_object_mut() {
            obj.remove("autoTitle");
            obj.remove("chatResumeProvider");
            obj.remove("chatResumeId");
        }
    })
    .await
}

async fn patch_canvas_tile(tile_id: &str, patch: impl Fn(&mut Value)) -> Result<(), String> {
    let index = crate::service_bridge::call("store_read", json!({"name": "spaces.json"}))
        .await
        .map_err(|_| "open this chat on the desktop first".to_string())?;
    let order: Vec<String> = index["order"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if order.is_empty() {
        return Err("open this chat on the desktop first".to_string());
    }
    for space_id in &order {
        let name = format!("spaces/{space_id}.json");
        let mut space_data = match crate::service_bridge::call("store_read", json!({"name": &name})).await {
            Ok(v) if v.is_object() => v,
            _ => continue,
        };
        let has_tile = space_data["state"]["tiles"]
            .as_array()
            .is_some_and(|tiles| tiles.iter().any(|t| t["id"].as_str() == Some(tile_id)));
        if !has_tile {
            continue;
        }
        if let Some(tiles) = space_data["state"]["tiles"].as_array_mut() {
            for tile in tiles.iter_mut() {
                if tile["id"].as_str() != Some(tile_id) {
                    continue;
                }
                patch(tile);
                break;
            }
        }
        crate::service_bridge::call(
            "store_write",
            json!({"name": name, "value": space_data, "origin": serde_json::Value::Null}),
        )
        .await?;
        return Ok(());
    }
    Err("open this chat on the desktop first".to_string())
}

fn run_slash_command(
    mgr: &Arc<crate::chat_sessions::ChatSessions>,
    session_id: chat_session::SessionId,
    text: &str,
) -> Result<bool, String> {
    match text.trim() {
        "/compact" => mgr.compact(session_id).map(|_| true),
        _ => Ok(false),
    }
}

async fn dispatch(method: &str, p: &Value, subs: &mut Subs) -> Result<Value, String> {
    match method {
        "caps" => Ok(json!({ "methods": METHODS })),
        "ping" => Ok(json!({})),
        "host.call" => {
            if !desktop_allowed(&subs.device_id) {
                return Err("Desktop capability required".into());
            }
            crate::service_bridge::call(
                str_param(p, "command")?,
                p.get("args").cloned().unwrap_or(Value::Null),
            )
            .await
        }

        "tiles.list" => Ok(tiles_json().await),
        "tile.open" => ui::open_tile(str_param(p, "cwd")?, p["agent"].as_str(), p["resume"].as_str(), p["spaceId"].as_str()),
        "chat.open" => {
            let cwd = str_param(p, "cwd")?.to_string();
            let agent = p["agent"].as_str().map(str::to_string);
            let model = p["model"].as_str().map(str::to_string);
            let resume = p["resume"].as_str().map(str::to_string);
            let space_id = p["spaceId"].as_str().map(str::to_string);
            blocking(move || {
                ui::open_chat_tile(ui::ChatTileRequest {
                    cwd: &cwd,
                    agent: agent.as_deref(),
                    model: model.as_deref(),
                    resume: resume.as_deref(),
                    space_id: space_id.as_deref(),
                })
            })
            .await
        }
        "chat.endpoints" => Ok(chat_endpoints()),
        "agent.history" => agent_history(p).await,
        "agent.models" => {
            let tile_id = str_param(p, "tileId")?;
            let chat = native_chat_target(tile_id, subs).await?;
            models::options(tile_id, chat).await
        }
        "agent.select" => {
            let tile_id = str_param(p, "tileId")?;
            let chat = native_chat_target(tile_id, subs).await?;
            models::select(tile_id, chat, p).await?;
            Ok(json!({}))
        }
        "tile.rename" => ui::rename_tile(str_param(p, "tileId")?, str_param(p, "title")?),
        "tile.close" => ui::close_tile(str_param(p, "tileId")?),
        "run.list" => run_overview(str_param(p, "tileId")?).await,
        "run.start" => {
            let tile_id = str_param(p, "tileId")?;
            let cwd = work_cwd(tile_id).await?;
            parse_body(run_start_json(run_kind(p), tile_id, &cwd, str_param(p, "cmd")?).await)
        }
        "run.stop" => {
            stop_run(str_param(p, "tileId")?, run_kind(p));
            Ok(json!({}))
        }
        "git.status" => {
            let cwd = work_cwd(str_param(p, "tileId")?).await?;
            blocking(move || git_glance::status_json(&cwd)).await
        }
        "git.diff" => {
            let cwd = work_cwd(str_param(p, "tileId")?).await?;
            let path = str_param(p, "path")?.to_string();
            blocking(move || git_glance::diff_json(&cwd, &path)).await
        }
        "git.stage" | "git.unstage" => {
            let cwd = work_cwd(str_param(p, "tileId")?).await?;
            let paths = match p.get("paths") {
                None => None,
                Some(value) => Some(value.as_array().ok_or("invalid paths")?.iter()
                    .map(|path| path.as_str().map(str::to_string).ok_or("invalid path".to_string()))
                    .collect::<Result<Vec<_>, _>>()?),
            };
            let all = match p.get("all") {
                None => false,
                Some(value) => value.as_bool().ok_or("invalid all")?,
            };
            let unstage = method == "git.unstage";
            blocking(move || git_glance::stage_json(&cwd, paths, all, unstage)).await
        }
        "git.commit" => {
            let cwd = work_cwd(str_param(p, "tileId")?).await?;
            let message = str_param(p, "message")?.to_string();
            blocking(move || git_glance::commit_json(&cwd, &message)).await
        }
        "git.push" => {
            let cwd = work_cwd(str_param(p, "tileId")?).await?;
            blocking(move || git_glance::push_json(&cwd)).await
        }
        "fs.list" => {
            let (cwd, path) = file_scope(str_param(p, "tileId")?, p["path"].as_str().unwrap_or_default()).await?;
            blocking(move || files::list_json(&cwd, &path)).await
        }
        "fs.read" => {
            let (cwd, path) = file_scope(str_param(p, "tileId")?, str_param(p, "path")?).await?;
            blocking(move || files::read_json(&cwd, &path)).await
        }
        "fs.search" => {
            let (cwd, _) = file_scope(str_param(p, "tileId")?, "").await?;
            let query = str_param(p, "query")?.to_string();
            let limit = p["limit"].as_u64().unwrap_or(100).min(200) as usize;
            blocking(move || files::search_json(&cwd, &query, limit)).await
        }
        "fs.dirs" => {
            let prefix = str_param(p, "prefix")?.to_string();
            blocking(move || Ok(files::complete_dirs_json(&prefix))).await
        }
        "fs.image" => {
            let (cwd, path) = file_scope(str_param(p, "tileId")?, str_param(p, "path")?).await?;
            blocking(move || files::image_json(&cwd, &path)).await
        }
        "term.subscribe" => {
            let tile_id = str_param(p, "tileId")?;
            if live_session(tile_id).is_err() {
                let canvas = canvas_all_tiles().await;
                let ct = canvas.iter().find(|c| c.id == tile_id)
                    .ok_or_else(|| "no session for tile".to_string())?;
                let params = crate::Params {
                    tile_id: tile_id.to_string(),
                    cols: 120,
                    rows: 30,
                    cwd: ct.cwd.clone(),
                    shell: None,
                    target: None,
                    elevated: false,
                    idle_compact: false,
                    spawn_cmd: None,
                    run_kind: "terminal".into(),
                    attach_only: false,
                    watch_only: false,
                    remote: false,
                    extra_env: vec![],
                };
                crate::get_or_create(&params).await?;
                ui::broadcast_tile_wake(tile_id);
            }
            let text = p["view"].as_str() == Some("text");
            subs.terms.insert(tile_id.to_string(), TermSub { text, ..Default::default() });
            Ok(json!({}))
        }
        "term.unsubscribe" => {
            subs.terms.remove(str_param(p, "tileId")?);
            Ok(json!({}))
        }
        "chat.subscribe" => subscribe_chat(p, subs).await,
        "chat.image" => {
            let tile_id = str_param(p, "tileId")?;
            let offset = p["offset"].as_u64().unwrap_or(0) as usize;
            if let Some(sub) = subs.native_chats.get(tile_id) {
                let path = sub.image_path(str_param(p, "ref")?).ok_or("image not found")?;
                return blocking(move || chat::image_file_chunk(&path, offset)).await;
            }
            let (_, path) = transcript_for(tile_id)?;
            let path = path.ok_or("tile has no transcript")?;
            let image_ref = str_param(p, "ref")?.to_string();
            blocking(move || chat::image_chunk(&path, &image_ref, offset)).await
        }
        "chat.older" => {
            let tile_id = str_param(p, "tileId")?;
            let session_id = str_param(p, "sessionId")?;
            let before = p["before"].as_u64().ok_or("before required")?;
            if let Some(sub) = subs.native_chats.get_mut(tile_id) {
                if sub.session_id.to_string() != session_id {
                    return Err("conversation changed".into());
                }
                return sub.older_items(before);
            }
            let (current, path) = transcript_for(tile_id)?;
            if current != session_id {
                return Err("conversation changed".into());
            }
            let path = path.ok_or("tile has no transcript")?;
            blocking(move || {
                let page = chat::read_older(&path, before).map_err(|e| e.to_string())?;
                Ok(json!({ "items": page.items, "older": page.older }))
            })
            .await
        }
        "chat.unsubscribe" => {
            let tile_id = str_param(p, "tileId")?;
            subs.chats.remove(tile_id);
            subs.live_seen.remove(tile_id);
            subs.native_chats.remove(tile_id);
            subs.drafts_seen.remove(tile_id);
            Ok(json!({}))
        }
        "chat.draft" => {
            let tile_id = str_param(p, "tileId")?;
            let draft = drafts::get(tile_id);
            subs.drafts_seen.insert(tile_id.to_string(), draft.at);
            Ok(json!(draft))
        }
        "chat.setDraft" => {
            let tile_id = str_param(p, "tileId")?;
            let draft = drafts::set(tile_id, str_param(p, "text")?, &subs.device_id);
            if let Some(seen) = subs.drafts_seen.get_mut(tile_id) {
                *seen = draft.at;
            }
            Ok(json!({ "at": draft.at }))
        }
        "term.input" => {
            let session = live_session(str_param(p, "tileId")?)?;
            if session.exited.load(Ordering::Relaxed) {
                return Err("tile has exited".into());
            }
            write_input(&session, str_param(p, "data")?);
            Ok(json!({}))
        }
        "agent.answer" => {
            let tile_id = str_param(p, "tileId")?;
            let prompt_id = str_param(p, "promptId")?;
            if let Some(session_id) = native_chat_target(tile_id, subs).await? {
                let sub = subs.native_chats.get(tile_id).ok_or("chat is not open on this phone")?;
                let kind = sub.prompt["kind"].as_str().unwrap_or("tool");
                let is_question = kind == "question";
                let is_plan = kind == "plan";
                if is_question {
                    native_chat::answer_question(session_id, prompt_id.to_string(), &p["answer"]["answers"])?;
                } else if is_plan {
                    return Err("plan approval not supported from mobile".into());
                } else {
                    let action = p["answer"]["action"].as_str().unwrap_or("deny");
                    native_chat::resolve_permission(session_id, prompt_id.to_string(), action)?;
                }
            } else {
                prompt::answer(tile_id, prompt_id, &p["answer"])?;
            }
            Ok(json!({}))
        }
        "agent.attach" => {
            let p = p.clone();
            blocking(move || attach::save(&p)).await
        }
        "agent.send" => {
            let tile_id = str_param(p, "tileId")?;
            let text = str_param(p, "text")?.to_string();
            let images: Vec<String> = p["images"]
                .as_array()
                .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let files: Vec<String> = p["files"]
                .as_array()
                .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            if let Some(session_id) = native_chat_target(tile_id, subs).await? {
                let mgr = crate::chat_sessions::manager()
                    .ok_or_else(|| "chat sessions unavailable".to_string())?;
                if matches!(text.trim(), "/new" | "/clear") {
                    let old_cwd = mgr.list().iter().find(|s| s.id == session_id).map(|s| s.cwd.to_string_lossy().into_owned());
                    let new_id = mgr.start_fresh(session_id, Some(tile_id.to_string()))?;
                    let new_id_str = new_id.to_string();
                    set_tile_chat_session(tile_id, &new_id_str).await?;
                    follow_native_session(subs, tile_id, &new_id_str, old_cwd.as_deref());
                    subs.native_checked = Some(std::time::Instant::now());
                    return Ok(json!({}));
                }
                if run_slash_command(&mgr, session_id, &text)? {
                    return Ok(json!({}));
                }
                let selection = mgr
                    .next_selection(session_id)
                    .ok_or_else(|| "open this chat on the desktop first".to_string())?;
                if images.iter().chain(&files).any(|path| !attach::is_attachment(path)) {
                    return Err("unknown attachment".into());
                }
                let prompt = attach::build_send_text(&text, &files);
                let images = images.iter().map(PathBuf::from).collect();
                mgr.send(session_id, selection.into_turn(prompt, images))?;
                drafts::clear_sent(tile_id, &text);
            } else {
                attach::send(tile_id, &text, &images, &files).await?;
            }
            Ok(json!({}))
        }
        "agent.stop" => {
            let tile_id = str_param(p, "tileId")?;
            if let Some(session_id) = native_chat_target(tile_id, subs).await? {
                let mgr = crate::chat_sessions::manager()
                    .ok_or_else(|| "chat sessions unavailable".to_string())?;
                if p["takeBack"].as_bool() == Some(true) {
                    let taken = mgr.take_back(session_id)?;
                    let taken_back = taken.map(|(text, images)| json!({ "text": text, "images": images.len() }));
                    return Ok(json!({ "takenBack": taken_back }));
                }
                mgr.interrupt(session_id)?;
            } else {
                let session = live_session(tile_id)?;
                if !session.exited.load(Ordering::Relaxed) {
                    write_input(&session, "\x1b");
                }
            }
            Ok(json!({}))
        }
        "agent.rewind" => {
            let tile_id = str_param(p, "tileId")?;
            let seq = str_param(p, "itemId")?.parse::<u64>().map_err(|_| "invalid message id".to_string())?;
            let restore = str_param(p, "restore")?;
            let target = crate::chat_sessions::parse_revert_target(restore)
                .ok_or_else(|| format!("invalid restore: {restore}"))?;
            let session_id = native_chat_target(tile_id, subs)
                .await?
                .ok_or_else(|| "rewind is only available in chats".to_string())?;
            let mgr = crate::chat_sessions::manager()
                .ok_or_else(|| "chat sessions unavailable".to_string())?;
            blocking(move || {
                let (text, images) = mgr.rewind_to_message(session_id, seq, target)?;
                Ok(json!({ "text": text, "images": images.len() }))
            })
            .await
        }
        "push.register" => {
            let token = str_param(p, "token")?;
            if !is_push_token(token) {
                return Err("invalid push token".into());
            }
            register_push(&subs.device_id, token);
            Ok(json!({}))
        }
        "push.prefs" | "push.setPrefs" | "push.mute" => {
            let only_when_away = if method == "push.setPrefs" && !p["onlyWhenAway"].is_null() {
                Some(p["onlyWhenAway"].as_bool().ok_or("invalid onlyWhenAway")?)
            } else { None };
            let sound = if method == "push.setPrefs" && !p["sound"].is_null() {
                Some(p["sound"].as_bool().ok_or("invalid sound")?)
            } else { None };
            let mute = if method == "push.mute" {
                Some((str_param(p, "tileId")?, p["muted"].as_bool().ok_or("invalid muted")?))
            } else { None };
            let mut st = state();
            let device = st.devices.iter_mut().find(|d| d.id == subs.device_id).ok_or("device not found")?;
            if let Some(value) = only_when_away { device.only_when_away = value; }
            if let Some(value) = sound { device.sound = value; }
            if let Some((tile, muted)) = mute {
                if muted && !device.muted_tiles.iter().any(|id| id == tile) {
                    device.muted_tiles.push(tile.to_string());
                    if device.muted_tiles.len() > 500 { device.muted_tiles.remove(0); }
                } else if !muted {
                    device.muted_tiles.retain(|id| id != tile);
                }
            }
            let result = json!({ "onlyWhenAway": device.only_when_away, "sound": device.sound, "mutedTiles": device.muted_tiles });
            if method != "push.prefs" { save_state(&st); }
            Ok(result)
        }
        "agent.usage" => {
            let tile_id = str_param(p, "tileId")?.to_string();
            let fresh = p["fresh"].as_bool().unwrap_or(false);
            blocking(move || crate::usage::get(&tile_id, fresh)).await
        }
        "accounts.list" => {
            let mut v = accounts_call("list", json!({})).await?;
            if let Some(obj) = v.as_object_mut() { obj.remove("ok"); }
            Ok(v)
        }
        "accounts.switch" => {
            let tile_id = str_param(p, "tileId")?.to_string();
            let agent = str_param(p, "agent")?.to_string();
            let id = str_param(p, "id")?.to_string();
            let chat_session = if agent == "claude" || agent == "codex" {
                native_chat_target(&tile_id, subs).await.ok().flatten()
            } else {
                None
            };
            if let Some(session_id) = chat_session {
                let manager = crate::chat_sessions::manager().ok_or("chat sessions unavailable")?;
                manager.set_account(session_id, Some(id.clone()))?;
                return Ok(json!({ "restarted": true }));
            }
            let event = if agent == "claude" || agent == "codex" {
                accounts_call("tile-set", json!({ "tileId": tile_id, "agent": agent, "id": id })).await?;
                json!({ "t": "accounts.switch", "agent": agent, "id": id, "tileId": tile_id })
            } else if agent == "antigravity" {
                let v = accounts_call("activate", json!({ "agent": agent, "id": id })).await?;
                let tiles = v.get("tiles").cloned().unwrap_or_else(|| json!([]));
                json!({ "t": "accounts.switch", "agent": agent, "id": id, "tiles": tiles })
            } else {
                return Err(format!("unknown agent: {agent}"));
            };
            let mut event = event;
            event["label"] = crate::accounts::tile_account_json(&tile_id, &agent)["label"].clone();
            Ok(json!({ "restarted": ui::accounts_switch_broadcast(event) }))
        }
        "accounts.rename" => {
            let agent = str_param(p, "agent")?;
            let id = str_param(p, "id")?;
            let label = p["label"].as_str().unwrap_or("");
            accounts_call("rename", json!({"agent": agent, "id": id, "label": label})).await?;
            Ok(json!({}))
        }
        "accounts.project" => {
            let mut v = accounts_call("project-get", json!({ "path": str_param(p, "path")? })).await?;
            if let Some(obj) = v.as_object_mut() { obj.remove("ok"); }
            Ok(v)
        }
        "accounts.setProject" => {
            let body = json!({ "path": str_param(p, "path")?, "agent": str_param(p, "agent")?, "id": p["id"] });
            accounts_call("project-set", body).await?;
            Ok(json!({}))
        }
        _ => Err(format!("unknown method {method}")),
    }
}

async fn reply_for(req: &Value, subs: &mut Subs) -> Value {
    let method = req["m"].as_str().unwrap_or_default();
    match dispatch(method, &req["p"], subs).await {
        Ok(r) => json!({ "t": "res", "id": req["id"], "ok": true, "r": r }),
        Err(e) => json!({ "t": "res", "id": req["id"], "ok": false, "err": e }),
    }
}

fn frame_hash(frame: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    frame.hash(&mut h);
    h.finish()
}

async fn push_chats(tx: &mut Tx, chan: &mut Channel, subs: &mut Subs, pacer: &mut Option<pacer::Pacer>) -> Result<(), ()> {
    for (tile_id, cursor) in subs.chats.iter_mut() {
        if !chat_changed(tile_id, cursor) {
            continue;
        }
        let Ok((next, body)) = chat_update(tile_id, Some(cursor)) else {
            continue;
        };
        let quiet = next.session_id == cursor.session_id
            && next.status == cursor.status
            && next.prompt == cursor.prompt
            && next.model == cursor.model
            && next.effort == cursor.effort
            && body["items"] == json!([]);
        *cursor = next;
        if quiet {
            continue;
        }
        send_paced_json(tx, chan, &json!({ "t": "evt", "e": "chat", "tileId": tile_id, "r": body }), pacer).await?;
    }
    for (tile_id, seen) in subs.live_seen.iter_mut() {
        let Some(live) = live_snapshot(tile_id) else {
            continue;
        };
        if live == *seen {
            continue;
        }
        *seen = live.clone();
        send_paced_json(tx, chan, &json!({ "t": "evt", "e": "live", "tileId": tile_id, "r": live }), pacer).await?;
    }
    Ok(())
}

async fn push_native_chats(tx: &mut Tx, chan: &mut Channel, subs: &mut Subs, pacer: &mut Option<pacer::Pacer>) -> Result<(), ()> {
    follow_native_sessions(subs).await;
    let tile_ids: Vec<String> = subs.native_chats.keys().cloned().collect();
    for tile_id in tile_ids {
        let Some(sub) = subs.native_chats.get_mut(&tile_id) else { continue };
        native_chat::process_frames(sub);
        let send_live = sub.live_dirty;
        let send_chat = sub.dirty;
        if send_live {
            sub.live_dirty = false;
        }
        if send_chat {
            sub.dirty = false;
        }
        let live_body = send_live.then(|| native_chat::live_body(sub));
        let chat_body = send_chat.then(|| native_chat::take_push_body(sub));
        if let Some(live) = live_body {
            send_paced_json(tx, chan, &json!({ "t": "evt", "e": "live", "tileId": tile_id, "r": live }), pacer).await?;
        }
        if let Some(body) = chat_body {
            send_paced_json(tx, chan, &json!({ "t": "evt", "e": "chat", "tileId": tile_id, "r": body }), pacer).await?;
        }
    }
    Ok(())
}

async fn push_drafts(tx: &mut Tx, chan: &mut Channel, subs: &mut Subs, pacer: &mut Option<pacer::Pacer>) -> Result<(), ()> {
    for (tile_id, seen) in subs.drafts_seen.iter_mut() {
        let draft = drafts::get(tile_id);
        if draft.at == *seen {
            continue;
        }
        *seen = draft.at;
        send_paced_json(tx, chan, &json!({ "t": "evt", "e": "draft", "tileId": tile_id, "r": draft }), pacer).await?;
    }
    Ok(())
}

fn text_view(session: &Session) -> Option<reflow::TextView> {
    let mut parser = session.parser.lock().unwrap_or_else(|e| e.into_inner());
    if parser.screen().alternate_screen() {
        return None;
    }
    Some(reflow::logical_lines(parser.screen_mut(), TEXT_ROWS))
}

async fn push_terms(tx: &mut Tx, chan: &mut Channel, subs: &mut Subs, pacer: &mut Option<pacer::Pacer>) -> Result<(), ()> {
    for (tile_id, sub) in subs.terms.iter_mut() {
        let Some(session) = lookup(tile_id) else {
            continue;
        };
        let frame = build_frame(&session);
        let hash = frame_hash(&frame);
        if hash == sub.hash {
            continue;
        }
        sub.hash = hash;
        let Some(view) = sub.text.then(|| text_view(&session)).flatten() else {
            sub.lines.clear();
            send_frame(tx, chan, tile_id, &frame, pacer).await?;
            continue;
        };
        let patch = reflow::patch(&sub.lines, &view.lines);
        let moved = view.cursor != sub.cursor;
        sub.lines = view.lines;
        sub.cursor = view.cursor;
        if patch.is_none() && !moved {
            continue;
        }
        let mut r = patch.unwrap_or_else(|| json!({ "drop": 0, "keep": sub.lines.len(), "lines": [] }));
        r["cursor"] = json!(view.cursor);
        send_paced_json(tx, chan, &json!({ "t": "evt", "e": "text", "tileId": tile_id, "r": r }), pacer).await?;
    }
    Ok(())
}

fn event_or_resync(
    event: Result<Value, tokio::sync::broadcast::error::RecvError>,
) -> Option<Value> {
    match event {
        Ok(event) => Some(event),
        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Some(json!({"event":"resync"})),
        Err(_) => None,
    }
}

fn reset_idle(deadline: std::pin::Pin<&mut tokio::time::Sleep>, timeout: std::time::Duration) {
    deadline.reset(tokio::time::Instant::now() + timeout);
}

async fn before_deadline<T>(deadline: tokio::time::Instant, future: impl std::future::Future<Output = T>) -> Result<T, tokio::time::error::Elapsed> {
    tokio::time::timeout_at(deadline, future).await
}

async fn serve(mut tx: Tx, mut rx: Rx, mut chan: Channel, device_id: String, relay: bool) {
    let mut pacer = relay.then(|| pacer::Pacer::new(950_000, 256 * 1024));
    static NEXT_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let session_id = NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let desktop = desktop_allowed(&device_id);
    let mut calls = tokio::task::JoinSet::new();
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(45));
    tokio::pin!(deadline);
    let mut subs = Subs {
        device_id,
        ..Default::default()
    };
    let (stream_tx, mut stream_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let mut mux = tunnel::Mux::new(stream_tx.clone());
    let mut tick = tokio::time::interval(FRAME_INTERVAL);
    let mut host_events = crate::service_bridge::subscribe();
    let mut subscribed = false;
    macro_rules! bounded {
        ($future:expr) => {
            if desktop { before_deadline(deadline.deadline(), $future).await.unwrap_or(Err(())) }
            else { $future.await }
        };
    }
    loop {
        tokio::select! {
            _ = &mut deadline, if desktop => break,
            Some(_) = calls.join_next(), if !calls.is_empty() => {},
            _ = tick.tick() => {
                if !device_active(&subs.device_id)
                    || bounded!(push_terms(&mut tx, &mut chan, &mut subs, &mut pacer)).is_err()
                    || bounded!(push_chats(&mut tx, &mut chan, &mut subs, &mut pacer)).is_err()
                    || bounded!(push_native_chats(&mut tx, &mut chan, &mut subs, &mut pacer)).is_err()
                    || bounded!(push_drafts(&mut tx, &mut chan, &mut subs, &mut pacer)).is_err()
                {
                    break;
                }
            }
            event = host_events.recv(), if subscribed => {
                let Some(event) = event_or_resync(event) else { break };
                let message = json!({
                    "t": "host.event", "event": event["event"], "payload": event["payload"]
                });
                if bounded!(send_paced_json(&mut tx, &mut chan, &message, &mut pacer)).is_err() { break; }
            }
            Some(plain) = stream_rx.recv() => {
                mux.sent(&plain);
                pace(&mut pacer, plain.len()).await;
                if bounded!(async { tx.send(Message::Binary(chan.seal(&plain))).await.map_err(|_| ()) }).is_err() { break; }
            }
            msg = rx.next() => {
                if msg.as_ref().is_some_and(|m| m.is_ok()) { reset_idle(deadline.as_mut(), std::time::Duration::from_secs(45)); }
                match msg {
                Some(Ok(Message::Binary(sealed))) => {
                    if !device_active(&subs.device_id) { break; }
                    let Some(plain) = chan.open(&sealed) else {
                        break;
                    };
                    if plain.first() == Some(&2) { if !mux.handle(&plain) { break; } continue; }
                    let Some(req) = parse_json(&plain) else { continue; };
                    if req["t"] == "heartbeat" {
                        if bounded!(send_json(&mut tx, &mut chan, &json!({"t":"heartbeat"}))).is_err() { break; }
                        continue;
                    }
                    if req["t"] == "stream" {
                        if !desktop_allowed(&subs.device_id) { break; }
                        if req["op"] == "open" { desktop_tunnel::open(&req, &mut mux, &stream_tx).await; }
                        else if !mux.handle(&plain) { break; }
                        continue;
                    }
                    if req["m"] == "host.call" && desktop_allowed(&subs.device_id) {
                        let out = stream_tx.clone();
                        calls.spawn(async move {
                            let result = match req["p"]["command"].as_str() {
                                Some(command) => crate::service_bridge::call_scoped(command, req["p"]["args"].clone(), Some(session_id)).await,
                                None => Err("Missing command".into()),
                            };
                            let reply = match result {
                                Ok(r) => json!({"t":"res", "id":req["id"], "ok":true, "r":r}),
                                Err(e) => json!({"t":"res", "id":req["id"], "ok":false, "err":e}),
                            };
                            let mut plain = vec![0];
                            plain.extend_from_slice(reply.to_string().as_bytes());
                            let _ = out.send(plain).await;
                        });
                        continue;
                    }
                    let reply = if req["m"] == "host.subscribe" && desktop_allowed(&subs.device_id) {
                        subscribed = true;
                        json!({"t":"res", "id":req["id"], "ok":true, "r":null})
                    } else { reply_for(&req, &mut subs).await };
                    if !device_active(&subs.device_id) { break; }
                    if bounded!(send_paced_json(&mut tx, &mut chan, &reply, &mut pacer)).is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Ping(_))) => { if bounded!(async { tx.flush().await.map_err(|_| ()) }).is_err() { break; } }
                Some(Ok(Message::Pong(_))) => {}
                _ => break,
            }}
        }
    }
    drop(stream_rx);
    while calls.join_next().await.is_some() {}
    if desktop {
        let _ = crate::service_bridge::call_scoped("release", json!({}), Some(session_id)).await;
    }
    if desktop {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), tx.close()).await;
    } else {
        let _ = tx.close().await;
    }
}

async fn handle_conn(stream: TcpStream) {
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_MESSAGE);
    config.max_frame_size = Some(MAX_MESSAGE);
    let Ok(ws) = tokio_tungstenite::accept_async_with_config(stream, Some(config)).await else {
        return;
    };
    let (tx, rx) = ws.split();
    serve_session(Box::pin(tx), Box::pin(rx), false).await;
}

async fn serve_session(mut tx: Tx, mut rx: Rx, relay: bool) {
    let Ok(Some((chan, device_id))) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(&mut tx, &mut rx)).await else {
        let _ = tx.close().await;
        return;
    };
    serve(tx, rx, chan, device_id, relay).await;
}

#[cfg(test)]
mod tests {
    #[test]
    fn mobile_caps_match_dispatch() {
        let source = include_str!("mobile.rs");
        let dispatch = source.split("async fn dispatch(method:").nth(1).unwrap()
            .split("async fn reply_for(").next().unwrap();
        let mut arms: Vec<&str> = dispatch.lines()
            .filter_map(|line| {
                let line = line.trim();
                line.starts_with('"').then(|| line.split(" =>").next().unwrap())
            })
            .flat_map(|arm| arm.split(" | ").map(|name| name.trim_matches('"')))
            .collect();
        let mut methods = super::METHODS.to_vec();
        arms.sort_unstable();
        methods.sort_unstable();
        assert_eq!(methods, arms);
    }
    #[tokio::test]
    async fn blocked_send_obeys_deadline() {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(20);
        assert!(super::before_deadline(deadline, std::future::pending::<()>()).await.is_err());
    }
    #[tokio::test]
    async fn idle_deadline_is_extended_by_incoming_traffic() {
        let timeout = std::time::Duration::from_millis(80);
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        super::reset_idle(deadline.as_mut(), timeout);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), deadline.as_mut()).await.is_err());
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), deadline.as_mut()).await.is_ok());
    }

    #[tokio::test]
    async fn lost_host_events_request_resync() {
        let (sender, mut receiver) = tokio::sync::broadcast::channel(1);
        sender.send(serde_json::json!({"event":"first"})).unwrap();
        sender.send(serde_json::json!({"event":"second"})).unwrap();
        assert_eq!(
            super::event_or_resync(receiver.recv().await).unwrap()["event"],
            "resync"
        );
        assert_eq!(
            super::event_or_resync(receiver.recv().await).unwrap()["event"],
            "second"
        );
    }
    use super::*;

    #[test]
    fn channel_round_trips_and_rejects_replay() {
        let key = [7u8; 32];
        let mut server = Channel::new(&key, 1 - wire::DIR_CLIENT);
        let client = XSalsa20Poly1305::new((&key).into());
        let sealed = client.encrypt(&nonce(DIR_CLIENT, 0), b"\x00{}".as_slice()).unwrap();
        assert_eq!(server.open(&sealed).as_deref(), Some(b"\x00{}".as_slice()));
        assert!(server.open(&sealed).is_none());
    }

    #[test]
    fn session_key_matches_both_sides() {
        let server = StaticSecret::from([1u8; 32]);
        let client = StaticSecret::from([2u8; 32]);
        let client_pk = PublicKey::from(&client).to_bytes();
        let (cn, sn) = ([3u8; 24], [4u8; 24]);
        let key = session_key(
            &server,
            &client_pk,
            &client_pk,
            PublicKey::from(&server).as_bytes(),
            &cn,
            &sn,
        )
        .unwrap();
        let shared = client.diffie_hellman(&PublicKey::from(&server));
        let mut h = Sha512::new();
        h.update(shared.as_bytes());
        h.update(client_pk);
        h.update(PublicKey::from(&server).as_bytes());
        h.update(cn);
        h.update(sn);
        assert_eq!(key, h.finalize()[..32]);
    }

    #[test]
    fn rejects_low_order_client_key() {
        assert!(session_key(
            &StaticSecret::from([1u8; 32]),
            &[0u8; 32],
            &[0u8; 32],
            &[1u8; 32],
            &[0; 24],
            &[0; 24]
        )
        .is_none());
    }

    #[test]
    fn live_keeps_newest_seq_within_a_turn() {
        record_live(br#"{"tileId":"live-test","turnId":"a","seq":5,"text":"new"}"#);
        record_live(br#"{"tileId":"live-test","turnId":"a","seq":3,"text":"stale"}"#);
        assert_eq!(live_snapshot("live-test").unwrap()["text"], "new");
        record_live(br#"{"tileId":"live-test","turnId":"b","seq":1,"text":"next turn"}"#);
        assert_eq!(live_snapshot("live-test").unwrap()["text"], "next turn");
        assert!(live_snapshot("live-test").unwrap().get("tileId").is_none());
    }

    #[test]
    fn push_device_defaults_and_filtering() {
        let saved = json!({ "id": "one", "publicKey": b64().encode([0u8; 32]), "pushToken": "one" });
        let mut one = device_from_json(&saved).unwrap();
        assert!(one.only_when_away && one.sound && one.muted_tiles.is_empty());
        let mut two = one.clone();
        two.push_token = Some("two".into());
        two.only_when_away = false;
        two.sound = false;
        let mut three = two.clone();
        three.push_token = Some("three".into());
        three.muted_tiles.push("tile".into());
        one.muted_tiles.push("other".into());
        let devices = vec![one, two, three];
        assert_eq!(push_devices(&devices, "tile", true), vec![("two", false)]);
        assert_eq!(push_devices(&devices, "tile", false), vec![("one", true), ("two", false)]);
        let mut msg = json!({});
        set_push_sound(&mut msg, false);
        assert!(msg.get("sound").is_none());
        set_push_sound(&mut msg, true);
        assert_eq!(msg["sound"], "default");
    }

    #[test]
    fn push_token_shape_is_checked() {
        assert!(is_push_token("ExponentPushToken[abc123]"));
        assert!(is_push_token("ExpoPushToken[abc123]"));
        assert!(!is_push_token("https://evil.example/ExponentPushToken[x]"));
        assert!(!is_push_token("ExponentPushToken[abc"));
    }

    #[test]
    fn unregistered_tickets_map_back_to_tokens() {
        let messages = vec![json!({ "to": "ExpoPushToken[a]" }), json!({ "to": "ExpoPushToken[b]" })];
        let tickets = json!({ "data": [
            { "status": "ok", "id": "x" },
            { "status": "error", "details": { "error": "DeviceNotRegistered" } },
        ] });
        assert_eq!(unregistered_tokens(&messages, &tickets), vec!["ExpoPushToken[b]".to_string()]);
    }

    #[test]
    fn remote_terminal_allows_resize() {
        assert!(remote_pty_message_allowed(r#"{"t":"resize"}"#));
        assert!(remote_pty_message_allowed(r#"{"t":"in","d":"hello"}"#));
        assert!(!remote_pty_message_allowed("invalid"));
    }

    #[test]
    fn desktop_pairing_requires_explicit_matching_grant_and_live_code() {
        let future = Instant::now() + Duration::from_secs(10);
        let past = Instant::now() - Duration::from_secs(1);
        assert!(pairing_allowed("AB12", future, false, "ab12", false));
        assert!(pairing_allowed("AB12", future, true, "AB12", true));
        assert!(!pairing_allowed("AB12", future, false, "AB12", true));
        assert!(!pairing_allowed("AB12", future, true, "AB12", false));
        assert!(!pairing_allowed("AB12", past, true, "AB12", true));
        assert!(!pairing_allowed("AB12", future, true, "wrong", true));
    }

    #[test]
    fn pairing_code_compare_is_exact() {
        assert!(codes_match("ABCD", "ABCD"));
        assert!(!codes_match("ABCD", "ABCE"));
        assert!(!codes_match("ABCD", "ABC"));
    }

    #[test]
    fn merge_worker_tagged() {
        let mut workers = HashMap::new();
        workers.insert("tile1".into(), crate::orch::WorkerTile {
            run_id: "r1".into(),
            run_title: "My Run".into(),
            task_title: "Task 1".into(),
            status: "running".into(),
            worktree: None,
        });
        let sessions = vec![SessionView {
            tile_id: "tile1".into(),
            kind: "terminal",
            title: None,
            cwd: Some("/tmp/x".into()),
            branch: None,
            alive: true,
            agent: None,
            model: None,
            status: Value::Null,
            snippet: None,
            last_activity: None,
            subagents: json!([]),
            shells: json!([]),
        }];
        let result = merge_tiles(&sessions, &[], &workers, &[]);
        assert_eq!(result[0]["worker"]["runId"], "r1");
        assert_eq!(result[0]["worker"]["status"], "running");
        assert_eq!(result[0]["dormant"], false);
    }

    #[test]
    fn merge_dormant_canvas_tile_appended() {
        let canvas = vec![CanvasTileInfo {
            id: "canvas1".into(),
            tile_type: "term".into(),
            cwd: Some("/canvas".into()),
            file_path: None,
            title: Some("My Canvas Tile".into()),
            user_title: None,
            branch: None,
            space_id: "tab1".into(),
            space_name: "Main".into(),
            group_info: None,
            space_order: 0,
            chat_session_id: None,
            chat_provider: None,
        }];
        let result = merge_tiles(&[], &canvas, &HashMap::new(), &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["dormant"], true);
        assert_eq!(result[0]["tileId"], "canvas1");
        assert_eq!(result[0]["cwd"], "/canvas");
    }

    #[test]
    fn merge_tab_attached() {
        let canvas = vec![CanvasTileInfo {
            id: "tile2".into(),
            tile_type: "term".into(),
            cwd: Some("/ws".into()),
            file_path: None,
            title: None,
            user_title: None,
            branch: None,
            space_id: "tab2".into(),
            space_name: "Frontend".into(),
            group_info: None,
            space_order: 0,
            chat_session_id: None,
            chat_provider: None,
        }];
        let sessions = vec![SessionView {
            tile_id: "tile2".into(),
            kind: "terminal",
            title: None,
            cwd: Some("/ws".into()),
            branch: None,
            alive: true,
            agent: None,
            model: None,
            status: Value::Null,
            snippet: None,
            last_activity: None,
            subagents: json!([]),
            shells: json!([]),
        }];
        let result = merge_tiles(&sessions, &canvas, &HashMap::new(), &[]);
        assert_eq!(result[0]["space"]["id"], "tab2");
        assert_eq!(result[0]["space"]["name"], "Frontend");
    }

    #[test]
    fn merge_cwd_fallback_uses_worker_worktree() {
        let mut workers = HashMap::new();
        workers.insert("tile3".into(), crate::orch::WorkerTile {
            run_id: "r3".into(),
            run_title: "".into(),
            task_title: "".into(),
            status: "running".into(),
            worktree: Some("/worktree".into()),
        });
        let sessions = vec![SessionView {
            tile_id: "tile3".into(),
            kind: "terminal",
            title: None,
            cwd: None,
            branch: None,
            alive: true,
            agent: None,
            model: None,
            status: Value::Null,
            snippet: None,
            last_activity: None,
            subagents: json!([]),
            shells: json!([]),
        }];
        let result = merge_tiles(&sessions, &[], &workers, &[]);
        assert_eq!(result[0]["cwd"], "/worktree");
    }

    #[test]
    fn merge_carries_background_work() {
        let state = json!({ "subagents": [{ "id": "a1", "type": "Explore", "description": "scan", "status": "running" }], "shells": "bad" });
        let state = state.as_object().cloned().unwrap();
        let sessions = vec![SessionView {
            tile_id: "tile4".into(),
            kind: "terminal",
            title: None,
            cwd: None,
            branch: None,
            alive: true,
            agent: Some("claude".into()),
            model: None,
            status: Value::Null,
            snippet: None,
            last_activity: None,
            subagents: state_list(&state, "subagents"),
            shells: state_list(&state, "shells"),
        }];
        let result = merge_tiles(&sessions, &[], &HashMap::new(), &[]);
        assert_eq!(result[0]["subagents"][0]["type"], "Explore");
        assert_eq!(result[0]["shells"], json!([]));
    }

    #[test]
    fn context_view_measures_against_compaction_point() {
        let state = |v: Value| v.as_object().cloned().unwrap();
        let base = json!({ "contextTokens": 183500, "contextPercent": 18, "contextWindow": 1_000_000 });
        assert_eq!(context_view(&state(base.clone())), json!({ "tokens": 183500, "percent": 18, "window": 1_000_000 }));

        let mut compacting = base.clone();
        compacting["compactWindow"] = json!(400_000);
        compacting["compactAt"] = json!(367_000);
        assert_eq!(context_view(&state(compacting)), json!({ "tokens": 183500, "percent": 50.0, "window": 400_000 }));

        let mut off = base;
        off["compactWindow"] = json!(1_000_000);
        off["compactAt"] = json!(0);
        assert_eq!(context_view(&state(off)), json!({ "tokens": 183500, "percent": 18, "window": 1_000_000 }));
    }

    #[test]
    fn model_label_uses_catalog_name_and_context() {
        let catalog = vec![
            json!({ "id": "claude-sonnet-4-6", "name": "Claude Sonnet 4.6", "contextWindow": 200000u64 }),
            json!({ "id": "claude-opus-5-5", "name": "Claude Opus 5.5", "contextWindow": 1_000_000u64 }),
            json!({ "id": "claude-haiku-4-5", "name": "Claude Haiku 4.5", "contextWindow": 48000u64 }),
        ];
        let cat = Some(&catalog);

        assert_eq!(model_label_from("claude-sonnet-4-6", cat), "Claude Sonnet 4.6 \u{00b7} 200k");
        assert_eq!(model_label_from("claude-sonnet-4-6[1m]", cat), "Claude Sonnet 4.6 \u{00b7} 1M");
        assert_eq!(model_label_from("claude-opus-5-5", cat), "Claude Opus 5.5 \u{00b7} 1M");
        assert_eq!(model_label_from("claude-haiku-4-5", cat), "Claude Haiku 4.5 \u{00b7} 48k");
        assert_eq!(model_label_from("unknown-model", cat), "unknown-model");
        assert_eq!(model_label_from("claude-sonnet-4-6", None), "claude-sonnet-4-6");
    }

    #[test]
    fn compacting_set_clear_and_exited_cleanup() {
        let tile = "tile-compact-test";
        assert!(!agent_compacting(tile));
        record_compacting(tile, true);
        assert!(agent_compacting(tile));
        record_compacting(tile, false);
        assert!(!agent_compacting(tile));
        record_compacting(tile, true);
        assert!(agent_compacting(tile));
        record_status(tile, &serde_json::json!("exited"));
        assert!(!agent_compacting(tile));
    }
}
