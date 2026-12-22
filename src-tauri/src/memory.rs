use std::collections::HashMap;

use serde::Serialize;

const SERVICE_NAMES: [&str; 3] = ["panorama-host", "panorama-brain", "panorama-cli"];

pub(crate) struct ProcessSample {
    pid: u32,
    parent: u32,
    started: u64,
    memory: u64,
    name: String,
}

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryUsage {
    app: u64,
    services: u64,
    terminals: u64,
    system_used: u64,
    system_total: u64,
}

fn is_service(name: &str) -> bool {
    SERVICE_NAMES.iter().any(|service| name.starts_with(service))
}

// Windows keeps the parent pid after the parent exits, so a recycled pid can point at a younger process.
fn nearest_root(process: &ProcessSample, by_pid: &HashMap<u32, &ProcessSample>, roots: &[u32]) -> Option<u32> {
    let mut current = process;
    for _ in 0..by_pid.len() {
        if roots.contains(&current.pid) {
            return Some(current.pid);
        }
        let parent = by_pid.get(&current.parent)?;
        if parent.started > current.started {
            return None;
        }
        current = parent;
    }
    None
}

fn attribute(processes: &[ProcessSample], app_pid: u32, host_pid: Option<u32>) -> MemoryUsage {
    let by_pid: HashMap<u32, &ProcessSample> = processes.iter().map(|p| (p.pid, p)).collect();
    let host = host_pid.filter(|pid| by_pid.get(pid).is_some_and(|p| is_service(&p.name)));
    let roots: Vec<u32> = std::iter::once(app_pid).chain(host).collect();
    let mut usage = MemoryUsage::default();
    for process in processes {
        match nearest_root(process, &by_pid, &roots) {
            Some(root) if root == app_pid => usage.app += process.memory,
            Some(_) if is_service(&process.name) => usage.services += process.memory,
            Some(_) => usage.terminals += process.memory,
            None => {}
        }
    }
    usage
}

fn host_pid() -> Option<u32> {
    let raw = std::fs::read_to_string(crate::host_record()?).ok()?;
    let record: serde_json::Value = serde_json::from_str(&raw).ok()?;
    u32::try_from(record.get("pid")?.as_u64()?).ok()
}

fn collect() -> Result<MemoryUsage, String> {
    let (system_used, system_total) = platform::system_memory()?;
    let usage = attribute(&platform::processes()?, std::process::id(), host_pid());
    Ok(MemoryUsage { system_used, system_total, ..usage })
}

#[tauri::command]
pub async fn memory_usage() -> Result<MemoryUsage, String> {
    crate::blocking(collect).await
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
    use windows_sys::Win32::Foundation::{STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    use super::ProcessSample;

    const INITIAL_BYTES: usize = 1024 * 1024;
    const SLACK_BYTES: usize = 64 * 1024;
    const MAX_ATTEMPTS: usize = 5;

    // windows-sys exposes these fields only as reserved bytes.
    #[repr(C)]
    struct ProcessRecord {
        next_entry_offset: u32,
        thread_count: u32,
        private_working_set: i64,
        hard_faults: u32,
        peak_threads: u32,
        cycle_time: u64,
        create_time: i64,
        user_time: i64,
        kernel_time: i64,
        image_name: UNICODE_STRING,
        base_priority: i32,
        pid: usize,
        parent_pid: usize,
    }

    pub fn system_memory() -> Result<(u64, u64), String> {
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok((status.ullTotalPhys.saturating_sub(status.ullAvailPhys), status.ullTotalPhys))
    }

    pub fn processes() -> Result<Vec<ProcessSample>, String> {
        let buffer = query()?;
        let base = buffer.as_ptr().cast::<u8>();
        let mut samples = Vec::new();
        let mut offset = 0;
        loop {
            // SAFETY: the kernel wrote a chain of aligned records into `buffer`, which outlives this read.
            let record = unsafe { &*base.add(offset).cast::<ProcessRecord>() };
            samples.push(ProcessSample {
                pid: record.pid as u32,
                parent: record.parent_pid as u32,
                started: record.create_time.max(0) as u64,
                memory: record.private_working_set.max(0) as u64,
                name: unsafe { image_name(&record.image_name) },
            });
            if record.next_entry_offset == 0 {
                return Ok(samples);
            }
            offset += record.next_entry_offset as usize;
        }
    }

    unsafe fn image_name(name: &UNICODE_STRING) -> String {
        if name.Buffer.is_null() {
            return String::new();
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(name.Buffer, name.Length as usize / 2))
    }

    fn query() -> Result<Vec<u64>, String> {
        let mut size = INITIAL_BYTES;
        for _ in 0..MAX_ATTEMPTS {
            let mut buffer = vec![0u64; size.div_ceil(8)];
            let capacity = (buffer.len() * 8) as u32;
            let mut needed = 0u32;
            let target = buffer.as_mut_ptr().cast::<c_void>();
            let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, target, capacity, &mut needed) };
            if status >= 0 {
                return Ok(buffer);
            }
            if status != STATUS_INFO_LENGTH_MISMATCH {
                return Err(format!("process query failed: {status:#x}"));
            }
            size = size.max(needed as usize) + SLACK_BYTES;
        }
        Err("process list kept growing".into())
    }
}

#[cfg(unix)]
mod platform {
    use super::ProcessSample;

    fn output(program: &str, args: &[&str]) -> Result<String, String> {
        let out = crate::hidden_command(program).args(args).output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("{program} exited with {}", out.status));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn processes() -> Result<Vec<ProcessSample>, String> {
        Ok(output("ps", &["-eo", "pid=,ppid=,rss=,comm="])?.lines().filter_map(parse_process).collect())
    }

    fn parse_process(line: &str) -> Option<ProcessSample> {
        let mut fields = line.split_whitespace();
        let pid = fields.next()?.parse().ok()?;
        let parent = fields.next()?.parse().ok()?;
        let resident_kb: u64 = fields.next()?.parse().ok()?;
        let command = fields.collect::<Vec<_>>().join(" ");
        let name = command.rsplit('/').next()?.to_string();
        Some(ProcessSample { pid, parent: owner(pid, parent, &name), started: 0, memory: resident_kb * 1024, name })
    }

    #[cfg(not(target_os = "macos"))]
    fn owner(_pid: u32, parent: u32, _name: &str) -> u32 {
        parent
    }

    // launchd parents the webview processes; only the responsible pid links them back to the app.
    #[cfg(target_os = "macos")]
    fn owner(pid: u32, parent: u32, name: &str) -> u32 {
        extern "C" {
            fn responsibility_get_pid_responsible_for_pid(pid: i32) -> i32;
        }
        if !name.starts_with("com.apple.WebKit") {
            return parent;
        }
        let responsible = unsafe { responsibility_get_pid_responsible_for_pid(pid as i32) };
        u32::try_from(responsible).unwrap_or(parent)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn system_memory() -> Result<(u64, u64), String> {
        let info = std::fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?;
        let field = |key: &str| -> Result<u64, String> {
            let line = info.lines().find_map(|line| line.strip_prefix(key));
            let kb = line.and_then(|rest| rest.split_whitespace().next()).and_then(|kb| kb.parse::<u64>().ok());
            kb.map(|kb| kb * 1024).ok_or_else(|| format!("missing {key} in meminfo"))
        };
        let total = field("MemTotal:")?;
        Ok((total.saturating_sub(field("MemAvailable:")?), total))
    }

    #[cfg(target_os = "macos")]
    pub fn system_memory() -> Result<(u64, u64), String> {
        let sizes = output("sysctl", &["-n", "hw.memsize", "hw.pagesize"])?;
        let mut sizes = sizes.split_whitespace().filter_map(|n| n.parse::<u64>().ok());
        let (Some(total), Some(page)) = (sizes.next(), sizes.next()) else {
            return Err("unexpected sysctl output".into());
        };
        let stats = output("vm_stat", &[])?;
        let pages = |key: &str| -> u64 {
            let line = stats.lines().find_map(|line| line.strip_prefix(key));
            line.and_then(|rest| rest.trim().trim_end_matches('.').parse().ok()).unwrap_or(0)
        };
        let available = (pages("Pages free:") + pages("Pages inactive:") + pages("Pages speculative:")) * page;
        Ok((total.saturating_sub(available), total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, started: u64, memory: u64, name: &str) -> ProcessSample {
        ProcessSample { pid, parent, started, memory, name: name.into() }
    }

    #[test]
    fn splits_app_services_and_terminals() {
        let processes = [
            process(10, 1, 1, 1, "panorama.exe"),
            process(11, 10, 2, 2, "msedgewebview2.exe"),
            process(20, 1, 1, 4, "panorama-host.exe"),
            process(21, 20, 2, 8, "panorama-brain.exe"),
            process(22, 20, 2, 16, "pwsh.exe"),
            process(23, 22, 3, 32, "claude.exe"),
            process(30, 1, 1, 64, "explorer.exe"),
        ];
        let usage = attribute(&processes, 10, Some(20));
        assert_eq!((usage.app, usage.services, usage.terminals), (3, 12, 48));
    }

    #[test]
    fn nested_root_owns_its_own_tree() {
        let host_under_app = [
            process(10, 1, 1, 1, "panorama.exe"),
            process(20, 10, 2, 2, "panorama-host.exe"),
            process(21, 20, 3, 4, "bash"),
        ];
        let usage = attribute(&host_under_app, 10, Some(20));
        assert_eq!((usage.app, usage.services, usage.terminals), (1, 2, 4));
    }

    #[test]
    fn ignores_recycled_parent_and_stale_host_pid() {
        let processes = [
            process(10, 1, 5, 1, "panorama.exe"),
            process(11, 10, 2, 2, "older-than-parent.exe"),
            process(20, 1, 1, 4, "notepad.exe"),
        ];
        let usage = attribute(&processes, 10, Some(20));
        assert_eq!((usage.app, usage.services, usage.terminals), (1, 0, 0));
    }

    #[test]
    fn parent_cycle_terminates() {
        let processes = [process(1, 2, 0, 1, "a"), process(2, 1, 0, 1, "b")];
        assert_eq!(attribute(&processes, 10, None), MemoryUsage::default());
    }

    #[test]
    fn reads_this_process_from_the_system() {
        let started = std::time::Instant::now();
        let usage = collect().unwrap();
        println!("{usage:?} in {:?}", started.elapsed());
        assert!(usage.app > 0);
        assert!(usage.system_used > 0 && usage.system_used < usage.system_total);
    }
}
