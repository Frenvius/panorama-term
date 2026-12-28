use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const SAVE_DELAY: Duration = Duration::from_millis(500);
const KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// The unsent text of one chat tile, shared by the desktop and the phones.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    pub at: u64,
}

// An emptied draft stays as an entry, so a device that was away learns it was cleared.
#[derive(Default)]
struct Drafts(HashMap<String, Draft>);

impl Drafts {
    fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else { return Self::default() };
        match serde_json::from_str(&raw) {
            Ok(drafts) => Self(drafts),
            Err(error) => {
                eprintln!("[chat] could not read the drafts: {error}");
                Self::default()
            }
        }
    }

    fn get(&self, tile_id: &str) -> Draft {
        self.0.get(tile_id).cloned().unwrap_or_default()
    }

    fn set(&mut self, tile_id: &str, text: &str, now: u64) -> (Draft, bool) {
        let previous = self.get(tile_id);
        if previous.at > 0 && previous.text == text {
            return (previous, false);
        }
        let draft = Draft { text: text.to_string(), at: now.max(previous.at + 1) };
        self.0.insert(tile_id.to_string(), draft.clone());
        (draft, true)
    }

    fn to_saved(&mut self, now: u64) -> serde_json::Result<String> {
        self.0.retain(|_, draft| draft.at + KEEP_MS > now);
        serde_json::to_string(&self.0)
    }
}

fn drafts_path() -> Option<PathBuf> {
    crate::panorama_dir().map(|dir| dir.join("chat-drafts.json"))
}

fn drafts() -> MutexGuard<'static, Drafts> {
    static DRAFTS: OnceLock<Mutex<Drafts>> = OnceLock::new();
    DRAFTS
        .get_or_init(|| Mutex::new(drafts_path().map(|path| Drafts::load(&path)).unwrap_or_default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn schedule_save() {
    static SCHEDULED: AtomicBool = AtomicBool::new(false);
    if SCHEDULED.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async {
        tokio::time::sleep(SAVE_DELAY).await;
        SCHEDULED.store(false, Ordering::Release);
        let _ = tokio::task::spawn_blocking(|| {
            let Some(path) = drafts_path() else { return };
            let saved = drafts().to_saved(crate::mobile::now_ms());
            let written = saved.map_err(std::io::Error::from).and_then(|raw| crate::write_atomic(&path, raw.as_bytes()));
            if let Err(error) = written {
                eprintln!("[chat] could not save the drafts: {error}");
            }
        })
        .await;
    });
}

pub fn get(tile_id: &str) -> Draft {
    drafts().get(tile_id)
}

pub fn set(tile_id: &str, text: &str, origin: &str) -> Draft {
    let (draft, changed) = drafts().set(tile_id, text, crate::mobile::now_ms());
    if changed {
        crate::ui::broadcast_chat_draft(tile_id, &draft, origin);
        schedule_save();
    }
    draft
}

/// Clears the draft when it is the prompt that was just sent, and leaves any other text alone.
pub fn clear_sent(tile_id: &str, sent: &str) {
    let draft = get(tile_id);
    if !draft.text.is_empty() && draft.text.trim() == sent.trim() {
        set(tile_id, "", "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_always_move_forward_and_repeats_change_nothing() {
        let mut drafts = Drafts::default();
        assert_eq!(drafts.get("a"), Draft::default());
        assert_eq!(drafts.set("a", "hi", 10), (Draft { text: "hi".into(), at: 10 }, true));
        assert_eq!(drafts.set("a", "hi", 20), (Draft { text: "hi".into(), at: 10 }, false));
        assert_eq!(drafts.set("a", "", 5), (Draft { text: String::new(), at: 11 }, true));
        assert_eq!(drafts.get("b"), Draft::default());
    }

    #[test]
    fn drafts_survive_a_restart_and_old_ones_are_dropped() {
        let path = crate::test_scratch::scratch_dir("chat-drafts").join("chat-drafts.json");
        let mut drafts = Drafts::default();
        drafts.set("old", "gone", 1);
        drafts.set("new", "kept", KEEP_MS + 5);
        std::fs::write(&path, drafts.to_saved(KEEP_MS + 10).unwrap()).unwrap();
        let loaded = Drafts::load(&path);
        assert_eq!(loaded.get("new").text, "kept");
        assert_eq!(loaded.get("old"), Draft::default());
    }
}
