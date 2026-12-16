use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

// Libtest runs every test on its own thread, so thread-local scratch is dropped when the
// test ends, whether it passed or panicked.
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in &self.0 {
            if std::fs::remove_dir_all(path).is_err() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = const { RefCell::new(Scratch(Vec::new())) };
}

pub(crate) fn scratch_path(prefix: &str) -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{serial}", std::process::id()));
    SCRATCH.with(|scratch| scratch.borrow_mut().0.push(path.clone()));
    path
}

pub(crate) fn scratch_dir(prefix: &str) -> PathBuf {
    let dir = scratch_path(prefix);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_is_removed_when_the_thread_ends_even_on_panic() {
        let (tx, rx) = std::sync::mpsc::channel();
        let outcome = std::thread::spawn(move || {
            let dir = scratch_dir("scratch-selftest");
            std::fs::write(dir.join("f.txt"), "x").unwrap();
            tx.send(dir).unwrap();
            panic!("test failure");
        })
        .join();
        assert!(outcome.is_err());
        let dir = rx.recv().unwrap();
        assert!(!dir.exists());
    }
}
