#[path = "../../sidecar-rs/src/config_dir.rs"]
mod config_dir;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tauri::webview::PageLoadEvent;
use tauri::{LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindowBuilder};

pub mod remote;
pub mod service_bridge;
mod git;
pub mod store;
mod docker;
mod notes;
mod fullscreen;
mod plugins;
mod claude;
mod pi;
mod history;
mod ide;
mod usage;
mod memory;
mod crashlog;
#[cfg(target_os = "linux")]
mod appimage;

pub(crate) fn hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes -oConnectTimeout=10")
        .env("GCM_INTERACTIVE", "never");
    #[cfg(target_os = "linux")]
    appimage::restore_system_env(&mut cmd);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
        if let Some(ssh) = windows_ssh() {
            cmd.env_remove("SSH_AUTH_SOCK").env(
                "GIT_SSH_COMMAND",
                format!("'{}' -oBatchMode=yes -oConnectTimeout=10", ssh.display()),
            );
        }
    }
    cmd
}

#[cfg(target_os = "windows")]
fn windows_ssh() -> Option<PathBuf> {
    let env_dir = |key: &str, fallback: &str| PathBuf::from(std::env::var(key).unwrap_or_else(|_| fallback.into()));
    [
        env_dir("ProgramFiles", "C:\\Program Files").join("OpenSSH").join("ssh.exe"),
        env_dir("WINDIR", "C:\\Windows").join("System32").join("OpenSSH").join("ssh.exe"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

pub(crate) fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    let _ = hidden_command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).status();
    #[cfg(not(windows))]
    let _ = hidden_command("kill").arg(pid.to_string()).status();
}

pub(crate) async fn blocking<F, T>(job: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(job)
        .await
        .expect("blocking task panicked")
}

const SIDECAR_PORT: u16 = if cfg!(debug_assertions) { 9877 } else { 9777 };
const HOST_PORT: u16 = if cfg!(debug_assertions) { 9878 } else { 9778 };
// Release tiles export PANORAMA_SIDECAR_PORT/HOST_PORT to their shells, so a dev build started from
// one would inherit the release ports and drive the release brain. Debug builds read DEV_ names.
const SIDECAR_PORT_ENV: &str =
    if cfg!(debug_assertions) { "PANORAMA_DEV_SIDECAR_PORT" } else { "PANORAMA_SIDECAR_PORT" };
const HOST_PORT_ENV: &str =
    if cfg!(debug_assertions) { "PANORAMA_DEV_HOST_PORT" } else { "PANORAMA_HOST_PORT" };

fn configured_port(value: Option<&str>, default: u16) -> u16 {
    value.and_then(|v| v.parse::<u16>().ok()).filter(|p| *p != 0).unwrap_or(default)
}

fn sidecar_port() -> u16 {
    configured_port(std::env::var(SIDECAR_PORT_ENV).ok().as_deref(), SIDECAR_PORT)
}

fn host_port() -> u16 {
    configured_port(std::env::var(HOST_PORT_ENV).ok().as_deref(), HOST_PORT)
}

use remote::{
    local_sidecar_endpoint, remote_bootstrap, remote_connect, remote_disconnect, remote_forget,
    remote_invoke, remote_invoke_bytes, remote_pair, remote_status, sidecar_endpoint,
};
const BRAIN_START_TIMEOUT: Duration = Duration::from_secs(5);
const LIGHT_BACKGROUND: tauri::window::Color = tauri::window::Color(0xf4, 0xf4, 0xf4, 0xff);
const NOTIF_WIDTH: f64 = 424.0;
// The overlay swallows clicks even on transparent pixels, so it must not cover the main
// window's 24px status bar.
const NOTIF_BOTTOM_GAP: f64 = 24.0;

fn port_open(port: u16, timeout: Duration) -> bool {
    TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), timeout).is_ok()
}

fn host_alive() -> bool {
    port_open(host_port(), Duration::from_millis(300))
}

fn panorama_base_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PANORAMA_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    let name = if cfg!(debug_assertions) { ".panorama-dev" } else { ".panorama" };
    Some(dirs::home_dir()?.join(name))
}

fn host_record() -> Option<PathBuf> {
    Some(panorama_base_dir()?.join("host.json"))
}

fn runtime_root() -> Option<PathBuf> {
    Some(panorama_runtime::root(&panorama_base_dir()?))
}

fn outdated_host_pid(bin: &Path) -> Option<u32> {
    let raw = std::fs::read_to_string(host_record()?).ok()?;
    let record: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let pid = u32::try_from(record.get("pid")?.as_u64()?).ok()?;
    let running = record.get("id")?.as_str()?;
    let out = hidden_command(&bin.to_string_lossy()).arg("host-id").output().ok()?;
    let wanted = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!wanted.is_empty() && wanted != running).then_some(pid)
}

fn stop_host(pid: u32) {
    kill_process_tree(pid);
    for _ in 0..30 {
        if !host_alive() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sidecar_dir() -> PathBuf {
    if cfg!(debug_assertions) {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("sidecar-rs")
            .join("target")
            .join("debug");
    }

    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn remove_retired_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().contains(".old-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn gc_extra_keep() -> Vec<PathBuf> {
    host_record()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("exe")?.as_str().map(PathBuf::from))
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .into_iter()
        .collect()
}

fn is_named_copy(name: &str, base: &str) -> bool {
    name == base
        || name
            .strip_prefix(base)
            .and_then(|tail| tail.strip_prefix('-'))
            .is_some_and(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()))
}

fn is_legacy_host_dir(name: &str) -> bool {
    is_named_copy(name, if cfg!(debug_assertions) { "panorama-host-dev" } else { "panorama-host" })
}

fn is_legacy_brain_copy(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(std::env::consts::EXE_SUFFIX) else { return false };
    is_named_copy(stem, if cfg!(debug_assertions) { "panorama-brain" } else { "panorama-brain-release" })
}

// the other flavor may still run an older build whose host lives in these temp copies
fn cleanup_legacy_temp() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() && is_legacy_host_dir(&name) {
            let exe = path.join(format!("panorama-host{}", std::env::consts::EXE_SUFFIX));
            if std::fs::remove_file(&exe).is_ok() || !exe.exists() {
                let _ = std::fs::remove_dir_all(&path);
            }
        } else if path.is_file() && is_legacy_brain_copy(&name) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn start_gc_thread(root: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        panorama_runtime::gc(&root, &gc_extra_keep());
        cleanup_legacy_temp();
    });
}

// A job without BREAKAWAY_OK (cargo run puts the dev app in one) kills the host when the app is
// rebuilt. Processes created by WMI are parented by WmiPrvSE, outside any job of the caller.
#[cfg(windows)]
fn spawn_outside_job(host: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let command_line = format!(
        "cmd.exe /d /c set \"PANORAMA_HOST_PORT={}\" && set \"PANORAMA_SIDECAR_PORT={}\" && start \"\" /b \"{}\"",
        host_port(),
        sidecar_port(),
        host.display()
    );
    let script = format!(
        "$s = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{{ShowWindow=[uint16]0}}; \
         (Invoke-CimMethod -ClassName Win32_Process -MethodName Create \
         -Arguments @{{CommandLine='{}'; ProcessStartupInformation=$s}}).ReturnValue",
        command_line.replace('\'', "''")
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    let code = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if code == "0" {
        Ok(())
    } else {
        Err(format!("Win32_Process.Create returned '{code}': {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn spawn_sidecar() {
    let dir = sidecar_dir();
    remove_retired_files(&dir);
    let source_host = panorama_runtime::source_exe(&dir, panorama_runtime::Role::Host);
    if !source_host.exists() {
        eprintln!("[panorama] sidecar binary missing: {}", source_host.display());
        return;
    }

    let Some(root) = runtime_root() else {
        eprintln!("[panorama] could not determine runtime root");
        return;
    };

    let flavor = panorama_runtime::Flavor::current();

    let host = match panorama_runtime::prepare(&dir, &root, flavor) {
        Ok(runtime_dir) => {
            let cf = panorama_runtime::current_file(&root, host_port());
            if let Err(e) = panorama_runtime::publish(&cf, &runtime_dir, &dir) {
                eprintln!("[panorama] publish failed: {e}");
            }
            panorama_runtime::exe(&runtime_dir, panorama_runtime::Role::Host, flavor)
        }
        Err(e) => {
            eprintln!("[panorama] runtime prepare failed: {e}, running source binary directly");
            source_host
        }
    };

    if host_alive() {
        match outdated_host_pid(&host) {
            Some(pid) => stop_host(pid),
            None => {
                start_gc_thread(root);
                return;
            }
        }
    }

    let make = || {
        let mut cmd = Command::new(&host);
        cmd.env("PANORAMA_HOST_PORT", host_port().to_string())
            .env("PANORAMA_SIDECAR_PORT", sidecar_port().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        appimage::restore_system_env(&mut cmd);
        cmd
    };

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
        let mut cmd = make();
        cmd.creation_flags(base | CREATE_BREAKAWAY_FROM_JOB);
        if let Err(e) = cmd.spawn() {
            eprintln!("[panorama] host breakaway from job denied ({e}), spawning via WMI");
            match spawn_outside_job(&host) {
                Ok(()) => {
                    start_gc_thread(root);
                    return;
                }
                Err(e) => eprintln!("[panorama] WMI host spawn failed: {e}, host will die with this job"),
            }
            let mut fallback = make();
            fallback.creation_flags(base);
            if let Err(e) = fallback.spawn() {
                eprintln!("[panorama] failed to spawn sidecar: {e}");
            }
        }
        start_gc_thread(root);
        return;
    }

    #[cfg(not(windows))]
    {
        let mut cmd = make();
        if let Err(e) = cmd.spawn() {
            eprintln!("[panorama] failed to spawn sidecar: {e}");
        }
        start_gc_thread(root);
    }
}

static SIDECAR_STARTING: OnceLock<tokio::sync::watch::Receiver<()>> = OnceLock::new();

// Replacing an outdated host takes seconds and setup() blocks the webview, so this runs off the
// main thread. The sender closing is the signal: it also fires if the thread panics.
fn start_sidecar() {
    let (starting, started) = tokio::sync::watch::channel(());
    let _ = SIDECAR_STARTING.set(started);
    std::thread::spawn(move || {
        let _starting = starting;
        spawn_sidecar();
        let deadline = Instant::now() + BRAIN_START_TIMEOUT;
        while Instant::now() < deadline && !port_open(sidecar_port(), Duration::from_millis(100)) {
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

#[tauri::command]
async fn sidecar_started() {
    let Some(mut started) = SIDECAR_STARTING.get().cloned() else { return };
    while started.changed().await.is_ok() {}
}

#[tauri::command]
fn write_temp_image(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let name = request
        .headers()
        .get("x-image-name")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("expected raw image body".into());
    };
    save_temp_image(name, bytes)
}

fn save_temp_image(name: &str, bytes: &[u8]) -> Result<String, String> {
    let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    if safe.is_empty() || safe != name || safe == "." || safe == ".." || bytes.len() > 5 * 1024 * 1024 { return Err("invalid image".into()); }
    let path = std::env::temp_dir().join("panorama-paste").join(safe);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        remove_stale_temp_images(dir, &path);
    }
    Ok(path.to_string_lossy().into_owned())
}

fn remove_stale_temp_images(dir: &std::path::Path, keep: &std::path::Path) {
    let Some(cutoff) = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(24 * 60 * 60))
    else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() && meta.modified().is_ok_and(|m| m < cutoff) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[tauri::command]
fn read_temp_image(path: String) -> Result<tauri::ipc::Response, String> {
    let base = std::env::temp_dir().join("panorama-paste");
    let target = PathBuf::from(&path);
    if target.parent() != Some(base.as_path()) {
        return Err("path not allowed".into());
    }
    let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
fn has_clipboard_image() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, IsClipboardFormatAvailable, OpenClipboard,
        };
        use windows_sys::Win32::System::Ole::{CF_BITMAP, CF_DIB};

        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            let has_image = IsClipboardFormatAvailable(CF_DIB as u32) != 0
                || IsClipboardFormatAvailable(CF_BITMAP as u32) != 0;
            CloseClipboard();
            has_image
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
fn exclude_from_switcher(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    let Ok(handle) = win.hwnd() else {
        return;
    };
    let hwnd = handle.0 as HWND;
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let next = (ex & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
    }
}

fn paint_light_background(app: &tauri::AppHandle) {
    let Some(main) = app.get_webview_window("main") else { return };
    let config = store::read_value("config.json").ok().flatten().unwrap_or_default();
    let light = match config["theme"].as_str() {
        Some("light") => true,
        Some("dark") => false,
        _ => matches!(main.theme(), Ok(tauri::Theme::Light)),
    };
    if light {
        let _ = main.set_background_color(Some(LIGHT_BACKGROUND));
    }
}

fn create_notif_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    if app.get_webview_window("notif").is_some() {
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, "notif", WebviewUrl::App("index.html".into()))
        .title("Panorama Notifications")
        .inner_size(NOTIF_WIDTH, 120.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .focused(false)
        .focusable(false)
        .visible(false)
        .content_protected(true)
        .build()?;
    #[cfg(target_os = "windows")]
    exclude_from_switcher(&win);
    let _ = win;
    Ok(())
}

fn raise_notif_window(app: &tauri::AppHandle) {
    let Some(notif) = app.get_webview_window("notif") else {
        return;
    };
    if notif.is_visible().unwrap_or(false) {
        show_overlay_on_top(&notif);
    }
}

#[cfg(target_os = "windows")]
fn show_overlay_on_top(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    let Ok(handle) = win.hwnd() else {
        return;
    };
    unsafe {
        SetWindowPos(
            handle.0 as HWND,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(target_os = "windows")]
fn hide_overlay(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

    let Ok(handle) = win.hwnd() else {
        return;
    };
    unsafe {
        ShowWindow(handle.0 as HWND, SW_HIDE);
    }
}

#[cfg(not(target_os = "windows"))]
fn show_overlay_on_top(win: &tauri::WebviewWindow) {
    let _ = win.show();
    let _ = win.set_always_on_top(false);
    let _ = win.set_always_on_top(true);
}

#[cfg(not(target_os = "windows"))]
fn hide_overlay(win: &tauri::WebviewWindow) {
    let _ = win.hide();
}

#[derive(serde::Serialize)]
struct MonitorInfo {
    name: String,
    width: u32,
    height: u32,
    primary: bool,
}

#[tauri::command]
fn list_monitors(app: tauri::AppHandle) -> Result<Vec<MonitorInfo>, String> {
    let win = app.get_webview_window("main").ok_or("no main window")?;
    let primary = win
        .primary_monitor()
        .ok()
        .flatten()
        .and_then(|m| m.name().cloned());
    let monitors = win.available_monitors().map_err(|e| e.to_string())?;
    Ok(monitors
        .into_iter()
        .map(|m| {
            let name = m.name().cloned().unwrap_or_default();
            let size = m.size();
            MonitorInfo {
                primary: primary.as_deref() == Some(name.as_str()),
                name,
                width: size.width,
                height: size.height,
            }
        })
        .collect())
}

fn notif_monitor(
    app: &tauri::AppHandle,
    win: &tauri::WebviewWindow,
    monitor: Option<String>,
) -> Option<tauri::Monitor> {
    monitor
        .and_then(|name| {
            win.available_monitors()
                .ok()?
                .into_iter()
                .find(|m| m.name().map(|n| n.as_str()) == Some(name.as_str()))
        })
        .or_else(|| {
            app.get_webview_window("main")
                .and_then(|main| main.current_monitor().ok().flatten())
        })
        .or_else(|| win.primary_monitor().ok().flatten())
}

#[tauri::command]
fn notif_fullscreen(app: tauri::AppHandle, monitor: Option<String>) -> Result<bool, String> {
    let win = app.get_webview_window("notif").ok_or("no overlay window")?;
    let monitor = notif_monitor(&app, &win, monitor).ok_or("no monitor")?;
    Ok(fullscreen::other_app_fullscreen_on(&monitor))
}

#[tauri::command]
fn notif_layout(
    app: tauri::AppHandle,
    height: f64,
    corner: Option<String>,
    monitor: Option<String>,
) -> Result<(), String> {
    let win = app.get_webview_window("notif").ok_or("no overlay window")?;
    if height <= 0.0 {
        hide_overlay(&win);
        return Ok(());
    }
    let corner = corner.unwrap_or_else(|| "bottom-right".into());
    let monitor = notif_monitor(&app, &win, monitor).ok_or("no monitor")?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let size = area.size.to_logical::<f64>(scale);
    let pos = area.position.to_logical::<f64>(scale);
    let h = height.clamp(1.0, size.height - NOTIF_BOTTOM_GAP);
    let current = win
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    let x = if corner.ends_with("left") {
        pos.x
    } else {
        pos.x + size.width - NOTIF_WIDTH
    };
    let y = if corner.starts_with("top") {
        pos.y
    } else {
        pos.y + size.height - NOTIF_BOTTOM_GAP - h
    };
    let target_size = LogicalSize::new(NOTIF_WIDTH, h);
    let target_pos = LogicalPosition::new(x, y);

    if h > current.height {
        win.set_position(target_pos).map_err(|e| e.to_string())?;
        win.set_size(target_size).map_err(|e| e.to_string())?;
    } else {
        win.set_size(target_size).map_err(|e| e.to_string())?;
        win.set_position(target_pos).map_err(|e| e.to_string())?;
    }

    show_overlay_on_top(&win);
    Ok(())
}

#[tauri::command]
fn focus_main(app: tauri::AppHandle) -> Result<(), String> {
    let win = app.get_webview_window("main").ok_or("no main window")?;
    if win.is_minimized().unwrap_or(false) {
        let _ = win.unminimize();
    }
    win.show().map_err(|e| e.to_string())?;
    let _ = win.set_always_on_top(true);
    let _ = win.set_focus();
    raise_notif_window(&app);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        let _ = win.set_always_on_top(false);
        raise_notif_window(&app);
    });
    Ok(())
}

#[cfg(target_os = "windows")]
const BADGE_FONT: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

#[cfg(target_os = "windows")]
const BADGE_PLUS: [u8; 5] = [0b000, 0b010, 0b111, 0b010, 0b000];

#[cfg(target_os = "windows")]
fn badge_icon(count: u32) -> tauri::image::Image<'static> {
    const SIZE: usize = 32;
    const SCALE: usize = 3;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let center = (SIZE as f32 - 1.0) / 2.0;
    let radius = center;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            if (dx * dx + dy * dy).sqrt() <= radius {
                let i = (y * SIZE + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[0xd9, 0x77, 0x57, 0xff]);
            }
        }
    }
    let glyphs: Vec<[u8; 5]> = if count > 9 {
        vec![BADGE_FONT[9], BADGE_PLUS]
    } else {
        vec![BADGE_FONT[count.max(1) as usize % 10]]
    };
    let glyph_w = 3 * SCALE;
    let glyph_h = 5 * SCALE;
    let gap = SCALE;
    let total_w = glyphs.len() * glyph_w + (glyphs.len() - 1) * gap;
    let x0 = (SIZE - total_w) / 2;
    let y0 = (SIZE - glyph_h) / 2;
    for (g, glyph) in glyphs.iter().enumerate() {
        let gx = x0 + g * (glyph_w + gap);
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                for sy in 0..SCALE {
                    for sx in 0..SCALE {
                        let px = gx + col * SCALE + sx;
                        let py = y0 + row * SCALE + sy;
                        let i = (py * SIZE + px) * 4;
                        rgba[i..i + 4].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
                    }
                }
            }
        }
    }
    tauri::image::Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

#[tauri::command]
fn set_pending_count(app: tauri::AppHandle, count: u32) -> Result<(), String> {
    let win = app.get_webview_window("main").ok_or("no main window")?;
    let title = if count > 0 {
        format!("Panorama ({count})")
    } else {
        "Panorama".to_string()
    };
    let _ = win.set_title(&title);
    #[cfg(target_os = "windows")]
    {
        if count == 0 {
            let _ = win.set_overlay_icon(None);
        } else {
            let _ = win.set_overlay_icon(Some(badge_icon(count)));
        }
    }
    Ok(())
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let spawn = |cmd: &str, args: &[&str]| {
        hidden_command(cmd)
            .args(args)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    #[cfg(target_os = "windows")]
    return spawn("rundll32", &["url.dll,FileProtocolHandler", &url]);
    #[cfg(target_os = "macos")]
    return spawn("open", &[&url]);
    #[cfg(all(unix, not(target_os = "macos")))]
    return spawn("xdg-open", &[&url]);
}

#[tauri::command]
fn reveal_path(path: String) -> Result<(), String> {
    let spawn = |cmd: &str, args: &[&str]| {
        hidden_command(cmd)
            .args(args)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    #[cfg(target_os = "windows")]
    return spawn("cmd", &["/C", "start", "", &path]);
    #[cfg(target_os = "macos")]
    return spawn("open", &[&path]);
    #[cfg(all(unix, not(target_os = "macos")))]
    return spawn("xdg-open", &[&path]);
}

#[tauri::command]
fn show_in_folder(path: String) -> Result<(), String> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err("File no longer exists".into());
    }
    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = hidden_command("explorer.exe");
        cmd.raw_arg(format!("/select,\"{}\"", path.replace('/', "\\")));
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = hidden_command("open");
        cmd.arg("-R").arg(&target);
        cmd
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut cmd = hidden_command("xdg-open");
        cmd.arg(target.parent().unwrap_or(&target));
        cmd
    };
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

const MAX_TEXT_FILE: u64 = 8 * 1024 * 1024;
const MAX_BINARY_FILE: u64 = 64 * 1024 * 1024;

#[derive(serde::Serialize)]
struct DirEntry {
    name: String,
    path: String,
    dir: bool,
    ignored: bool,
}

fn ignored_names(dir: &str, names: &[String]) -> std::collections::HashSet<String> {
    use std::io::Write;

    let mut set = std::collections::HashSet::new();
    let Ok(mut child) = hidden_command("git")
        .args(["-C", dir, "check-ignore", "-z", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return set;
    };

    if let Some(mut stdin) = child.stdin.take() {
        for name in names {
            if stdin.write_all(name.as_bytes()).is_err() || stdin.write_all(b"\0").is_err() {
                break;
            }
        }
    }

    let Ok(out) = child.wait_with_output() else {
        return set;
    };
    for raw in String::from_utf8_lossy(&out.stdout).split('\0') {
        if !raw.is_empty() {
            set.insert(raw.to_string());
        }
    }
    set
}

#[tauri::command]
async fn read_dir(path: String) -> Result<Vec<DirEntry>, String> {
    blocking(move || list_dir(&path)).await
}

fn drive_roots() -> Vec<DirEntry> {
    if !cfg!(windows) {
        return vec![DirEntry { name: "/".into(), path: "/".into(), dir: true, ignored: false }];
    }
    (b'A'..=b'Z')
        .map(|letter| format!("{}:\\", letter as char))
        .filter(|root| std::path::Path::new(root).is_dir())
        .map(|root| DirEntry { name: root[..2].to_string(), path: root, dir: true, ignored: false })
        .collect()
}

fn list_dir(path: &str) -> Result<Vec<DirEntry>, String> {
    if path.is_empty() {
        return Ok(drive_roots());
    }
    let mut out: Vec<DirEntry> = std::fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                return None;
            }
            let dir = entry.file_type().ok()?.is_dir();
            let path = entry.path().to_string_lossy().into_owned();
            Some(DirEntry { name, path, dir, ignored: false })
        })
        .collect();

    let names: Vec<String> = out.iter().map(|e| e.name.clone()).collect();
    let ignored = ignored_names(path, &names);
    for entry in out.iter_mut() {
        entry.ignored = ignored.contains(&entry.name);
    }

    out.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

#[tauri::command]
fn read_text_file(path: String) -> Result<String, String> {
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_TEXT_FILE {
        return Err(format!("file too large ({} bytes)", meta.len()));
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Err("binary file".into());
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

#[tauri::command]
fn read_file_head(path: String, max_bytes: u64) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|e| e.to_string())?
        .take(max_bytes.min(MAX_TEXT_FILE))
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[tauri::command]
fn read_file_tail(path: String, max_bytes: u64) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let start = len.saturating_sub(max_bytes.min(MAX_TEXT_FILE));
    file.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[tauri::command]
fn read_file_bytes(path: String) -> Result<tauri::ipc::Response, String> {
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_BINARY_FILE {
        return Err(format!("file too large ({} bytes)", meta.len()));
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
fn write_text_file(path: String, content: String) -> Result<(), String> {
    store::write_atomic(std::path::Path::new(&path), content.as_bytes())
}

#[tauri::command]
fn create_entry(path: String, dir: bool) -> Result<(), String> {
    let path = std::path::Path::new(&path);
    if path.exists() {
        return Err("already exists".into());
    }
    if dir {
        return std::fs::create_dir_all(path).map_err(|e| e.to_string());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn run_watchers() -> &'static std::sync::Mutex<std::collections::HashMap<u32, notify::RecommendedWatcher>> {
    static W: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u32, notify::RecommendedWatcher>>> =
        std::sync::OnceLock::new();
    W.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

static NEXT_RUN_WATCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

#[tauri::command]
fn run_watch_manifests(app: tauri::AppHandle, path: String) -> Result<u32, String> {
    use notify::Watcher;
    use tauri::Emitter;
    let dir = PathBuf::from(&path);
    let root = path.clone();
    let mut watcher = notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
        let Ok(event) = res else { return };
        if event.kind.is_access() {
            return;
        }
        let relevant = event.paths.iter().any(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n == "package.json"
                    || n == "Cargo.toml"
                    || n.eq_ignore_ascii_case("Taskfile.yml")
                    || n.eq_ignore_ascii_case("Taskfile.yaml")
                    || n.ends_with(".sln")
                    || n.ends_with(".csproj")
            })
        });
        if relevant {
            let _ = app.emit("run:manifests", serde_json::json!({ "path": root }));
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(&dir, notify::RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    let id = NEXT_RUN_WATCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    run_watchers().lock().unwrap().insert(id, watcher);
    Ok(id)
}

fn file_watchers() -> &'static std::sync::Mutex<std::collections::HashMap<u32, notify::RecommendedWatcher>> {
    static W: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u32, notify::RecommendedWatcher>>> =
        std::sync::OnceLock::new();
    W.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

static NEXT_FILE_WATCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

#[tauri::command]
fn watch_text_file(app: tauri::AppHandle, path: String) -> Result<u32, String> {
    use notify::Watcher;
    use tauri::Emitter;
    let full = PathBuf::from(&path);
    let dir = full.parent().ok_or("no parent dir")?.to_path_buf();
    let name = full.file_name().ok_or("no file name")?.to_os_string();
    let target = path.clone();
    let mut watcher = notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
        let Ok(event) = res else { return };
        if event.kind.is_access() {
            return;
        }
        if event.paths.iter().any(|p| p.file_name().is_some_and(|n| n == name)) {
            let _ = app.emit("file:changed", serde_json::json!({ "path": target }));
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(&dir, notify::RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    let id = NEXT_FILE_WATCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    file_watchers().lock().unwrap().insert(id, watcher);
    Ok(id)
}

#[tauri::command]
fn unwatch_text_file(id: u32) {
    file_watchers().lock().unwrap().remove(&id);
}

#[tauri::command]
fn run_unwatch_manifests(id: u32) {
    run_watchers().lock().unwrap().remove(&id);
}

// AppKit has no size option for the traffic lights: shrink the frame while keeping the bounds at the
// original size so the button draws scaled; bounds stay put, which keeps this idempotent across resizes
#[cfg(target_os = "macos")]
fn compact_traffic_lights(ns_window: tauri::Result<*mut std::ffi::c_void>) {
    use objc2_app_kit::{NSWindow, NSWindowButton};
    use objc2_foundation::{NSPoint, NSSize};
    const SCALE: f64 = 0.85;
    const SPACING: f64 = 17.0;

    let Ok(ptr) = ns_window else { return };
    let ns_window = unsafe { &*ptr.cast::<NSWindow>() };
    let kinds = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton];
    let Some(left) = ns_window.standardWindowButton(kinds[0]).map(|b| b.frame().origin.x) else { return };
    for (i, kind) in kinds.into_iter().enumerate() {
        let Some(button) = ns_window.standardWindowButton(kind) else { continue };
        let frame = button.frame();
        let full = button.bounds().size;
        let size = NSSize::new(full.width * SCALE, full.height * SCALE);
        let center_y = frame.origin.y + frame.size.height / 2.0;
        button.setFrameSize(size);
        button.setBoundsSize(full);
        button.setFrameOrigin(NSPoint::new(left + i as f64 * SPACING, center_y - size.height / 2.0));
    }
}

// Suspected cause, not reproduced: on Wayland, WebKitGTK's DMABUF renderer leaves the main window
// black after it is maximized while the toast overlay is up (reported on KDE with an AMD GPU).
// The older renderer avoids it but costs a lot: canvas frames take ~2.6x longer (about 23 fps
// instead of 60 when panning), so it stays limited to KDE, where the report came from. A value
// the user set wins, so WEBKIT_DISABLE_DMABUF_RENDERER=1 still works anywhere.
#[cfg(any(target_os = "linux", test))]
fn disable_dmabuf(session: Option<&str>, desktop: Option<&str>, user_set: bool) -> bool {
    let kde = desktop.is_some_and(|d| d.split(':').any(|part| part.eq_ignore_ascii_case("kde")));
    session == Some("wayland") && kde && !user_set
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    appimage::use_bundled_fontconfig();
    #[cfg(target_os = "linux")]
    if disable_dmabuf(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_some(),
    ) {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init());

    #[cfg(debug_assertions)]
    {
        builder = builder.plugin(
            tauri_plugin_mcp_bridge::Builder::new()
                .bind_address("127.0.0.1")
                .base_port(9523)
                .build(),
        );
    }

    let mut context = tauri::generate_context!();
    if let Ok(id) = std::env::var("PANORAMA_INSTANCE_ID") {
        context.config_mut().identifier = id;
    }
    builder
        .on_page_load(|webview, payload| {
            if webview.label() != "main" || payload.event() != PageLoadEvent::Finished {
                return;
            }
            let app = webview.app_handle().clone();
            // building a window inside a webview callback deadlocks WebView2
            std::thread::spawn(move || {
                if let Err(e) = create_notif_window(&app) {
                    eprintln!("[panorama] notification window failed: {e}");
                }
            });
        })
        .setup(|app| {
            if let Err(err) = store::init() {
                eprintln!("[store] init failed: {err}");
            }
            store::set_app(app.handle().clone());
            paint_light_background(app.handle());
            start_sidecar();
            service_bridge::start(app.handle().clone());
            #[cfg(target_os = "macos")]
            if let Some(main) = app.get_webview_window("main") {
                compact_traffic_lights(main.ns_window());
            }
            notes::start_notes_watch(app.handle().clone());
            plugins::start_plugins_watch(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Destroyed => window.app_handle().exit(0),
                tauri::WindowEvent::Focused(true) => {
                    raise_notif_window(window.app_handle());
                }
                #[cfg(target_os = "macos")]
                tauri::WindowEvent::Resized(_) => compact_traffic_lights(window.ns_window()),
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            sidecar_started,
            sidecar_endpoint,
            local_sidecar_endpoint,
            remote_bootstrap,
            remote_pair,
            remote_connect,
            remote_disconnect,
            remote_forget,
            remote_status,
            remote_invoke,
            remote_invoke_bytes,
            write_temp_image,
            read_temp_image,
            has_clipboard_image,
            notif_layout,
            notif_fullscreen,
            list_monitors,
            focus_main,
            set_pending_count,
            reveal_path,
            show_in_folder,
            read_dir,
            read_text_file,
            read_file_head,
            read_file_tail,
            read_file_bytes,
            watch_text_file,
            unwatch_text_file,
            write_text_file,
            create_entry,
            run_watch_manifests,
            run_unwatch_manifests,
            open_url,
            usage::agent_usage,
            memory::memory_usage,
            crashlog::log_ui_error,
            store::store_read,
            store::store_write,
            store::store_write_many,
            store::store_delete,
            store::store_list,
            git::git_branches,
            git::git_checkout,
            git::git_fetch,
            git::git_create_branch,
            git::git_rename_branch,
            git::git_delete_branch,
            git::git_resolve_ref,
            git::git_operation,
            git::git_merge_branch,
            git::git_rebase_onto,
            git::git_update_branch,
            git::git_push_current,
            git::git_set_upstream,
            git::git_compare_with_current,
            git::git_toggle_branch_favorite,
            git::git_root,
            git::git_repos,
            git::git_blob,
            git::git_status,
            git::git_commit,
            git::git_log_messages,
            git::git_log_graph,
            git::git_remote_url,
            git::git_unpushed_commits,
            git::git_diff_file,
            git::git_commit_files,
            git::git_diff_with_ref,
            git::git_commit_diff_file,
            git::git_add_ignore,
            git::git_rollback_file,
            git::git_revert_hunk,
            git::git_watch_file,
            git::git_unwatch_file,
            git::git_watch_repo,
            git::git_unwatch_repo,
            docker::docker_available,
            docker::docker_ps,
            docker::docker_action,
            docker::docker_engine,
            notes::link_note,
            notes::unlink_note,
            notes::link_term,
            notes::unlink_term,
            notes::read_note,
            notes::write_note,
            notes::delete_note,
            plugins::plugins_scan,
            claude::claude_session_summary,
            pi::pi_session_summary,
            history::agent_history,
            history::agent_history_search,
            ide::detect_ides,
            ide::open_in_ide
        ])
        .run(context)
        .expect("error while running tauri application");
}

#[cfg(test)]
mod instance_tests {
    use super::*;
    #[test]
    fn dmabuf_is_disabled_only_on_kde_wayland_when_the_user_did_not_choose() {
        assert!(disable_dmabuf(Some("wayland"), Some("KDE"), false));
        assert!(!disable_dmabuf(Some("wayland"), Some("KDE"), true));
        assert!(!disable_dmabuf(Some("x11"), Some("KDE"), false));
        assert!(!disable_dmabuf(None, Some("KDE"), false));
        assert!(!disable_dmabuf(Some("wayland"), Some("Hyprland"), false));
        assert!(!disable_dmabuf(Some("wayland"), Some("GNOME"), false));
        assert!(!disable_dmabuf(Some("wayland"), None, false));
    }

    #[test]
    fn ports_use_defaults_and_overrides() {
        assert_eq!(configured_port(None, SIDECAR_PORT), if cfg!(debug_assertions) { 9877 } else { 9777 });
        assert_eq!(configured_port(None, HOST_PORT), if cfg!(debug_assertions) { 9878 } else { 9778 });
        assert_eq!(configured_port(Some("19877"), SIDECAR_PORT), 19877);
        assert_eq!(configured_port(Some("bad"), HOST_PORT), HOST_PORT);
        assert_eq!(configured_port(Some("0"), HOST_PORT), HOST_PORT);
    }

    #[test]
    fn legacy_temp_cleanup_only_matches_own_flavor() {
        let exe = std::env::consts::EXE_SUFFIX;
        let (host, other_host, brain, other_brain) = if cfg!(debug_assertions) {
            ("panorama-host-dev", "panorama-host", "panorama-brain", "panorama-brain-release")
        } else {
            ("panorama-host", "panorama-host-dev", "panorama-brain-release", "panorama-brain")
        };
        assert!(is_legacy_host_dir(host));
        assert!(is_legacy_host_dir(&format!("{host}-19878")));
        assert!(!is_legacy_host_dir(other_host));
        assert!(!is_legacy_host_dir(&format!("{other_host}-19878")));
        assert!(!is_legacy_host_dir(&format!("{host}-x")));
        assert!(is_legacy_brain_copy(&format!("{brain}{exe}")));
        assert!(is_legacy_brain_copy(&format!("{brain}-19878{exe}")));
        assert!(!is_legacy_brain_copy(&format!("{other_brain}{exe}")));
        assert!(!is_legacy_brain_copy(&format!("{other_brain}-19878{exe}")));
    }
}
