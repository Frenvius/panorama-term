use std::io::Read;

use crate::{front_title, read_binding_rec};

const EXIT_USAGE: i32 = 2;
const EXIT_NOT_FOUND: i32 = 1;

fn caller_tile_id() -> Option<String> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    var("PANORAMA_TILE_ID").or_else(|| var("PANORAMA_CHAT_TILE_ID"))
}

struct LinkedNote {
    note_id: String,
    title: String,
    path: String,
}

fn linked_notes(tile_id: &str) -> Vec<LinkedNote> {
    let rec = match read_binding_rec(tile_id) {
        Some(v) => v,
        None => return Vec::new(),
    };
    let arr = match rec.get("notes").and_then(|n| n.as_array()) {
        Some(a) => a.clone(),
        None => return Vec::new(),
    };
    arr.iter()
        .filter_map(|n| {
            let note_id = n.get("noteId").and_then(|v| v.as_str())?.to_string();
            let path = n.get("path").and_then(|p| p.as_str()).filter(|p| !p.is_empty())?.to_string();
            let title = front_title(&path)
                .or_else(|| n.get("title").and_then(|t| t.as_str()).map(String::from))
                .unwrap_or_else(|| note_id.clone());
            Some(LinkedNote { note_id, title, path })
        })
        .collect()
}

fn cmd_list(tile_id: &str) {
    for note in linked_notes(tile_id) {
        println!("{}\t{}\t{}", note.note_id, note.title, note.path);
    }
}

fn find_note(tile_id: &str, note_id: &str) -> LinkedNote {
    let mut notes = linked_notes(tile_id);
    if let Some(i) = notes.iter().position(|n| n.note_id == note_id) {
        return notes.swap_remove(i);
    }
    let ids: Vec<&str> = notes.iter().map(|n| n.note_id.as_str()).collect();
    eprintln!("note not found: {note_id}. Available: {}", ids.join(", "));
    std::process::exit(EXIT_NOT_FOUND);
}

fn cmd_read(tile_id: &str, note_id: &str) {
    let note = find_note(tile_id, note_id);
    match std::fs::read_to_string(&note.path) {
        Ok(content) => print!("{content}"),
        Err(e) => {
            eprintln!("failed to read {}: {e}", note.path);
            std::process::exit(EXIT_NOT_FOUND);
        }
    }
}

fn cmd_append(tile_id: &str, note_id: &str, text: &str) {
    let note = find_note(tile_id, note_id);
    let existing = std::fs::read_to_string(&note.path).unwrap_or_default();
    let separator = if existing.ends_with('\n') || existing.is_empty() { "" } else { "\n" };
    let new_content = format!("{existing}{separator}{text}");
    if let Err(e) = std::fs::write(&note.path, new_content) {
        eprintln!("failed to write {}: {e}", note.path);
        std::process::exit(EXIT_NOT_FOUND);
    }
}

pub fn note_cli_main() {
    let args: Vec<String> = std::env::args().collect();
    let subcommand = args.get(2).map(|s| s.as_str()).unwrap_or("");

    let Some(tile_id) = caller_tile_id() else {
        eprintln!("panorama-cli note: PANORAMA_TILE_ID or PANORAMA_CHAT_TILE_ID must be set");
        std::process::exit(EXIT_USAGE);
    };

    match subcommand {
        "list" => cmd_list(&tile_id),
        "read" => {
            let Some(note_id) = args.get(3) else {
                eprintln!("usage: panorama-cli note read <noteId>");
                std::process::exit(EXIT_USAGE);
            };
            cmd_read(&tile_id, note_id);
        }
        "append" => {
            let Some(note_id) = args.get(3) else {
                eprintln!("usage: panorama-cli note append <noteId> [text...]");
                std::process::exit(EXIT_USAGE);
            };
            let text = if args.len() > 4 {
                args[4..].join(" ")
            } else {
                let mut buf = String::new();
                std::io::stdin().read_to_string(&mut buf).unwrap_or(0);
                buf
            };
            cmd_append(&tile_id, note_id, &text);
        }
        _ => {
            eprintln!("usage: panorama-cli note <list|read|append> [args]");
            std::process::exit(EXIT_USAGE);
        }
    }
}
