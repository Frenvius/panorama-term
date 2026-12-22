use std::collections::HashMap;
use std::path::PathBuf;

use chat_session::SessionId;

use super::manager::QueuedTurn;

// Prompts waiting behind a running turn, kept on disk so a brain restart does not drop them.
pub struct QueueFile {
    path: PathBuf,
    saved: String,
}

impl QueueFile {
    pub fn open(path: PathBuf) -> (Self, HashMap<SessionId, Vec<QueuedTurn>>) {
        let saved = std::fs::read_to_string(&path).unwrap_or_default();
        let queues = if saved.is_empty() {
            HashMap::new()
        } else {
            serde_json::from_str(&saved).unwrap_or_else(|error| {
                eprintln!("[chat] could not read the prompt queue: {error}");
                HashMap::new()
            })
        };
        (Self { path, saved }, queues)
    }

    pub fn save(&mut self, queues: &HashMap<SessionId, Vec<QueuedTurn>>) {
        let waiting: std::collections::BTreeMap<String, &Vec<QueuedTurn>> = queues
            .iter()
            .filter(|(_, queued)| !queued.is_empty())
            .map(|(id, queued)| (id.to_string(), queued))
            .collect();
        if waiting.is_empty() && self.saved.is_empty() {
            return;
        }
        let written = serde_json::to_string(&waiting)
            .map_err(std::io::Error::from)
            .and_then(|next| {
                if next != self.saved {
                    crate::write_atomic(&self.path, next.as_bytes())?;
                    self.saved = next;
                }
                Ok(())
            });
        if let Err(error) = written {
            eprintln!("[chat] could not save the prompt queue: {error}");
        }
    }
}
