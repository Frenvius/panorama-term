use std::io::BufRead;
use std::process::{Command, Stdio};

mod agy;

pub use agy::{parse_semver, resolve_agy_program};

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
