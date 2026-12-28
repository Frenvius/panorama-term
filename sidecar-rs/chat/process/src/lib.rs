use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod agy;

// A leftover child can keep the output pipes open after the command itself is gone.
const PIPE_GRACE: Duration = Duration::from_secs(2);
const MAX_POLL: Duration = Duration::from_millis(20);

pub use agy::{parse_semver, resolve_agy_program};

pub fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    let (program, args) = (
        "taskkill",
        vec![
            "/T".to_string(),
            "/F".into(),
            "/PID".into(),
            pid.to_string(),
        ],
    );
    #[cfg(not(windows))]
    let (program, args) = ("kill", vec!["-9".to_string(), format!("-{pid}")]);
    let _ = hidden_command(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

struct PipeDrain {
    bytes: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl PipeDrain {
    fn start(pipe: Option<impl Read + Send + 'static>) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let reader = thread::spawn(move || {
            let Some(mut pipe) = pipe else { return };
            let mut chunk = [0u8; 8192];
            while let Ok(read) = pipe.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                sink.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&chunk[..read]);
            }
        });
        Self { bytes, reader }
    }

    fn collect(self, until: Instant) -> Vec<u8> {
        while !self.reader.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(1));
        }
        std::mem::take(&mut *self.bytes.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

// Like `Command::output`, but never outlives the timeout: the process tree is killed when it expires.
pub fn output_within(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let stdout = PipeDrain::start(child.stdout.take());
    let stderr = PipeDrain::start(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            kill_process_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("timed out after {}s", timeout.as_secs()),
            ));
        }
        thread::sleep(pause);
        pause = (pause * 2).min(MAX_POLL);
    };
    let until = Instant::now() + PIPE_GRACE;
    Ok(Output { status, stdout: stdout.collect(until), stderr: stderr.collect(until) })
}

pub fn hidden_command(program: &str) -> Command {
    #[cfg(target_os = "windows")]
    let resolved = resolve_program(program);
    #[cfg(target_os = "windows")]
    let program = resolved
        .as_deref()
        .unwrap_or_else(|| std::ffi::OsStr::new(program));
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn resolve_program(program: &str) -> Option<std::ffi::OsString> {
    resolve_program_in(program, &std::env::var_os("PATH").unwrap_or_default())
}

#[cfg(target_os = "windows")]
pub fn resolve_program_in(program: &str, path_env: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    let extensions = std::env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    resolve_in_path(program, path_env, &extensions)
}

#[cfg(not(target_os = "windows"))]
pub fn resolve_program_in(program: &str, path_env: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    use std::path::Path;

    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file().then(|| path.as_os_str().to_os_string());
    }
    for directory in std::env::split_paths(path_env) {
        let candidate = directory.join(path);
        if candidate.is_file() {
            return Some(candidate.into_os_string());
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn resolve_in_path(
    program: &str,
    path_env: &std::ffi::OsStr,
    extensions: &std::ffi::OsStr,
) -> Option<std::ffi::OsString> {
    use std::path::Path;

    let path = Path::new(program);
    let directories = if path.components().count() > 1 {
        vec![std::path::PathBuf::new()]
    } else {
        std::env::split_paths(path_env).collect()
    };
    for directory in directories {
        let candidate = directory.join(path);
        if path.extension().is_none() {
            for extension in extensions.to_string_lossy().split(';') {
                let mut name = candidate.as_os_str().to_os_string();
                name.push(extension);
                if Path::new(&name).is_file() {
                    return Some(name);
                }
            }
        }
        if candidate.is_file() {
            return Some(candidate.into_os_string());
        }
    }
    None
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn output_within_returns_when_a_leftover_child_holds_the_pipe() {
        let mut command = hidden_command("cmd");
        command.args(["/C", "echo ready & start /B ping -n 15 127.0.0.1"]);
        let started = Instant::now();
        let output = output_within(&mut command, Duration::from_secs(30)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(8));
        assert!(String::from_utf8_lossy(&output.stdout).contains("ready"));
    }

    #[test]
    fn output_within_kills_a_command_that_never_ends() {
        let mut command = hidden_command("ping");
        command.args(["-n", "30", "127.0.0.1"]);
        let started = Instant::now();
        let error = output_within(&mut command, Duration::from_millis(500)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn finds_cmd_shim_in_path() {
        let directory =
            std::env::temp_dir().join(format!("panorama-process-find-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let shim = directory.join("codex.CMD");
        std::fs::write(&shim, "@echo off").unwrap();
        let found = resolve_in_path("codex", directory.as_os_str(), ".EXE;.CMD".as_ref());
        std::fs::remove_file(&shim).unwrap();
        std::fs::remove_dir(&directory).unwrap();
        assert_eq!(found.as_deref(), Some(shim.as_os_str()));
    }

    #[test]
    fn prefers_cmd_shim_over_extensionless_file() {
        let directory =
            std::env::temp_dir().join(format!("panorama-process-prefer-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let script = directory.join("codex");
        let shim = directory.join("codex.CMD");
        std::fs::write(&script, "#!/bin/sh").unwrap();
        std::fs::write(&shim, "@echo off").unwrap();
        let found = resolve_in_path("codex", directory.as_os_str(), ".EXE;.CMD".as_ref());
        std::fs::remove_file(&script).unwrap();
        std::fs::remove_file(&shim).unwrap();
        std::fs::remove_dir(&directory).unwrap();
        assert_eq!(found.as_deref(), Some(shim.as_os_str()));
    }
}
