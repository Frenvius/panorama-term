use std::path::{Path, PathBuf};
use std::str::FromStr;

use chat_session::{
    PermissionDecision, Provider, Question, Session, SessionEvent,
    SessionId, SessionStatus, StoredEvent, ToolKind,
};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::chat_sessions::{manager, Frame, OpenRequest, PermissionResolution, QueuedPrompt, WireEvent};

const TEXT_CAP: usize = 8000;
const OUTPUT_CAP: usize = 1500;
const INITIAL_ITEMS: usize = 300;

type ImagePaths = std::collections::HashMap<String, PathBuf>;

pub(super) struct NativeChatSub {
    pub session_id: SessionId,
    cwd: PathBuf,
    pub rx: broadcast::Receiver<Frame>,
    pub last_seq: u64,
    items: Vec<Value>,
    older: Option<u64>,
    images: ImagePaths,
    pending: Vec<Value>,
    reset_pending: bool,
    queue: Value,
    status: Value,
    compacting: bool,
    hook: Value,
    model: Value,
    effort: Value,
    context: Value,
    pub prompt: Value,
    pub pending_permission_id: Option<String>,
    pub pending_question_id: Option<String>,
    live_text: String,
    live_message_id: String,
    live_seq: u64,
    pub dirty: bool,
    pub live_dirty: bool,
}

pub(super) fn provider_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::Antigravity => "acp",
        Provider::Custom => "custom",
    }
}

pub(super) fn status_value(status: &SessionStatus) -> Value {
    match status {
        SessionStatus::Running => json!("busy"),
        SessionStatus::AwaitingPermission => json!("waiting"),
        SessionStatus::Idle => json!("idle"),
        SessionStatus::Failed(_) | SessionStatus::Exited => Value::Null,
    }
}

fn shown_status(status: &Value, prompt: &Value) -> Value {
    if prompt.is_null() { status.clone() } else { json!("waiting") }
}

fn tool_kind_name(kind: &ToolKind, title: &str) -> String {
    match kind {
        ToolKind::Command => "Bash".to_string(),
        ToolKind::FileEdit => "Edit".to_string(),
        ToolKind::FileRead => "Read".to_string(),
        ToolKind::Search => "Search".to_string(),
        ToolKind::Web => "Web".to_string(),
        ToolKind::Mcp { tool, .. } => tool.clone(),
        ToolKind::Image => "Image".to_string(),
        ToolKind::Other(_) if !title.is_empty() => title.to_string(),
        ToolKind::Other(s) => s.clone(),
    }
}

fn sent_files_item(id: &str, item: &mut Value, input: &Value, cwd: &Path, images: &mut ImagePaths) {
    let sent = crate::chat::sent_files(input, cwd, id);
    images.extend(sent.entries);
    item["summary"] = json!(sent.summary);
    item["files"] = sent.files;
}

fn text_files_item(id: &str, item: &mut Value, text: &str, cwd: &Path, images: &mut ImagePaths) {
    let (files, entries) = crate::chat_refs::text_file_refs(text, cwd, id);
    if files.is_empty() {
        return;
    }
    images.extend(entries);
    item["files"] = Value::Array(files);
}

fn event_items(id: &str, event: &SessionEvent, cwd: &Path, images: &mut ImagePaths) -> Vec<Value> {
    let Some(mut item) = event_to_item(id, event) else { return Vec::new() };
    if let SessionEvent::AssistantMessage { text, .. } | SessionEvent::ProposedPlan { text } = event {
        text_files_item(id, &mut item, text.trim(), cwd, images);
        return vec![item];
    }
    if let SessionEvent::ToolCall { input, .. } = event {
        if item["name"] == crate::chat::SEND_FILE_TOOL {
            sent_files_item(id, &mut item, input, cwd, images);
        }
        return vec![item];
    }
    let SessionEvent::UserMessage { images: paths, .. } = event else { return vec![item] };
    let mut items = vec![item];
    for (n, path) in paths.iter().enumerate() {
        let image_ref = format!("{id}:{n}");
        images.insert(image_ref.clone(), PathBuf::from(path));
        items.push(json!({ "id": format!("{id}:img{n}"), "kind": "image", "ref": image_ref }));
    }
    items
}

fn event_to_item(id: &str, event: &SessionEvent) -> Option<Value> {
    match event {
        SessionEvent::UserMessage { text, .. } => Some(json!({
            "id": id, "kind": "user",
            "text": crate::chat::clip(text, TEXT_CAP),
        })),
        SessionEvent::AssistantMessage { text, .. } => {
            let t = text.trim();
            (!t.is_empty()).then(|| json!({
                "id": id, "kind": "assistant",
                "text": crate::chat::clip(t, TEXT_CAP),
            }))
        }
        SessionEvent::ToolCall { call_id, kind, title, input } => Some(json!({
            "id": id, "kind": "tool",
            "toolUseId": call_id,
            "name": tool_kind_name(kind, title),
            "summary": crate::chat::tool_summary(input),
            "detail": crate::chat::clip(&input.to_string(), OUTPUT_CAP),
        })),
        SessionEvent::ToolResult { call_id, output, is_error } => Some(json!({
            "id": id, "kind": "toolResult",
            "toolUseId": call_id,
            "isError": is_error,
            "output": crate::chat::clip(output.trim(), OUTPUT_CAP),
            "images": [],
        })),
        SessionEvent::Compacted { .. } => Some(json!({
            "id": id, "kind": "notice", "text": "Conversation compacted",
        })),
        SessionEvent::Error { message, .. } => Some(json!({
            "id": id, "kind": "notice",
            "text": crate::chat::clip(message, TEXT_CAP),
        })),
        SessionEvent::TurnInterrupted => Some(json!({
            "id": id, "kind": "notice", "text": "Interrupted",
        })),
        SessionEvent::ProposedPlan { text } => Some(json!({
            "id": id, "kind": "assistant",
            "text": crate::chat::clip(text.trim(), TEXT_CAP),
        })),
        _ => None,
    }
}

struct ItemPage {
    items: Vec<Value>,
    older: Option<u64>,
}

// Counts visible items: most stored events (reasoning, usage, hooks) draw nothing on the phone.
fn last_page<'a>(
    events: impl DoubleEndedIterator<Item = (u64, &'a SessionEvent)>,
    cwd: &Path,
    images: &mut ImagePaths,
) -> ItemPage {
    let mut events = events.rev();
    let mut groups: Vec<Vec<Value>> = Vec::new();
    let mut count = 0;
    let mut first_seq = 0;
    while count < INITIAL_ITEMS {
        let Some((seq, event)) = events.next() else { break };
        let items = event_items(&seq.to_string(), event, cwd, images);
        if items.is_empty() {
            continue;
        }
        count += items.len();
        first_seq = seq;
        groups.push(items);
    }
    let has_older = events.any(|(_, event)| event_to_item("", event).is_some());
    ItemPage {
        items: groups.into_iter().rev().flatten().collect(),
        older: has_older.then_some(first_seq),
    }
}

fn stored_page(events: &[StoredEvent], cwd: &Path, images: &mut ImagePaths) -> ItemPage {
    last_page(events.iter().map(|se| (se.seq, &se.event)), cwd, images)
}

fn last_stored_seq(events: &[StoredEvent]) -> u64 {
    events.iter().map(|se| se.seq).last().unwrap_or(0)
}

fn wire_page(events: &[WireEvent], cwd: &Path, images: &mut ImagePaths) -> ItemPage {
    let stored: Vec<(u64, &SessionEvent)> = events.iter().filter_map(|we| we.seq.map(|seq| (seq, &we.event))).collect();
    last_page(stored.into_iter(), cwd, images)
}

fn last_wire_seq(events: &[WireEvent]) -> u64 {
    events.iter().filter_map(|we| we.seq).last().unwrap_or(0)
}

fn queue_value(queue: &[QueuedPrompt]) -> Value {
    Value::Array(queue.iter().map(|q| json!({ "id": q.id, "text": q.text })).collect())
}

// A provider picked for the next message shows before the session itself changes.
fn shown_selection(session: &Session) -> (Value, Value) {
    let next = manager().and_then(|mgr| mgr.next_selection(session.id)).filter(|next| next.provider != session.provider);
    match next {
        Some(next) => (json!(next.model), json!(next.effort)),
        None => (json!(session.model), json!(session.effort)),
    }
}

fn context_value(session: &Session) -> Value {
    session.context.as_ref().map(|c| {
        let percent = c
            .window_tokens
            .filter(|&w| w > 0)
            .map(|w| ((c.used_tokens as f64 / w as f64) * 100.0).min(100.0) as u64)
            .unwrap_or(0);
        json!({ "tokens": c.used_tokens, "window": c.window_tokens, "percent": percent })
    }).unwrap_or(Value::Null)
}

fn permission_prompt(request_id: &str, kind: &ToolKind, title: &str) -> Value {
    json!({
        "id": request_id,
        "kind": "tool",
        "tool": tool_kind_name(kind, title),
        "summary": title,
        "always": Value::Null,
    })
}

// Pushes go through outside services: the tool title can quote the command, so only the tool name is kept.
pub(super) fn push_prompt(event: &SessionEvent) -> Option<Value> {
    match event {
        SessionEvent::PermissionRequested { request_id, kind, .. } => Some(permission_prompt(request_id, kind, "")),
        SessionEvent::QuestionRequested { request_id, questions } => Some(question_prompt(request_id, questions)),
        _ => None,
    }
}

fn question_prompt(request_id: &str, questions: &[Question]) -> Value {
    let qs: Vec<Value> = questions.iter().map(|q| {
        let options: Vec<Value> = q.options.iter().map(|o| {
            json!({ "label": o.label, "description": o.description })
        }).collect();
        json!({
            "question": q.question,
            "header": q.header,
            "multiSelect": q.multi_select,
            "options": options,
        })
    }).collect();
    json!({
        "id": request_id,
        "kind": "question",
        "tool": "AskUserQuestion",
        "questions": qs,
    })
}

fn derive_compacting<'a>(events: impl Iterator<Item = &'a SessionEvent>) -> bool {
    let mut compacting = false;
    for event in events {
        match event {
            SessionEvent::CompactionStarted { .. } => compacting = true,
            SessionEvent::Compacted { .. }
            | SessionEvent::TurnCompleted { .. }
            | SessionEvent::TurnInterrupted
            | SessionEvent::Exited { .. } => compacting = false,
            _ => {}
        }
    }
    compacting
}

fn derive_hook<'a>(events: impl Iterator<Item = &'a SessionEvent>) -> Value {
    let mut hook = Value::Null;
    for event in events {
        match event {
            SessionEvent::HookPhase { hook: phase } => {
                hook = phase.as_deref().map(|name| json!(name)).unwrap_or(Value::Null);
            }
            SessionEvent::TurnCompleted { .. } | SessionEvent::TurnInterrupted | SessionEvent::Exited { .. } => {
                hook = Value::Null;
            }
            _ => {}
        }
    }
    hook
}

fn find_pending_prompt<'a>(
    events: impl Iterator<Item = &'a SessionEvent>,
) -> (Value, Option<String>, Option<String>) {
    let mut perm: Option<(String, ToolKind, String)> = None;
    let mut quest: Option<(String, Vec<Question>)> = None;
    for event in events {
        match event {
            SessionEvent::PermissionRequested { request_id, kind, title, .. } => {
                perm = Some((request_id.clone(), kind.clone(), title.clone()));
            }
            SessionEvent::PermissionResolved { request_id, .. } => {
                if perm.as_ref().is_some_and(|(id, ..)| id == request_id) {
                    perm = None;
                }
            }
            SessionEvent::QuestionRequested { request_id, questions } => {
                quest = Some((request_id.clone(), questions.clone()));
            }
            SessionEvent::QuestionResolved { request_id } => {
                if quest.as_ref().is_some_and(|(id, _)| id == request_id) {
                    quest = None;
                }
            }
            SessionEvent::TurnCompleted { .. } | SessionEvent::TurnInterrupted | SessionEvent::Exited { .. } => {
                perm = None;
                quest = None;
            }
            _ => {}
        }
    }
    if let Some((id, kind, title)) = perm {
        let prompt = permission_prompt(&id, &kind, &title);
        return (prompt, Some(id), None);
    }
    if let Some((id, questions)) = quest {
        let prompt = question_prompt(&id, &questions);
        return (prompt, None, Some(id));
    }
    (Value::Null, None, None)
}

pub(super) fn empty_body() -> Value {
    json!({
        "sessionId": Value::Null, "reset": true, "offset": 0u64,
        "items": [], "status": "idle", "compacting": false, "hook": Value::Null,
        "prompt": Value::Null, "model": Value::Null,
        "effort": Value::Null, "context": Value::Null,
    })
}

pub(super) fn subscribe(
    session_id_str: &str,
    cwd: Option<&str>,
    after_seq_param: Option<u64>,
    param_session_id: Option<&str>,
) -> Result<(NativeChatSub, Value), String> {
    let mgr = manager().ok_or_else(|| "chat sessions unavailable".to_string())?;

    let session_id = SessionId::from_str(session_id_str)
        .map_err(|_| "invalid session id".to_string())?;

    let after_seq = param_session_id
        .filter(|&s| s == session_id_str)
        .and(after_seq_param);

    let cwd_path = PathBuf::from(cwd.unwrap_or("."));

    let outcome = mgr.open(OpenRequest {
        session_id: Some(session_id),
        cwd: cwd_path.clone(),
        tile_id: None,
        selection: None,
        resume: None,
        after_seq,
    })?;

    let session = &outcome.session;
    let events = &outcome.events;
    let full = outcome.full;

    let last_seq = last_stored_seq(events);
    let mut images = ImagePaths::new();
    let ItemPage { items, older } = stored_page(events, &cwd_path, &mut images);
    let status = status_value(&session.status);
    let compacting = derive_compacting(events.iter().map(|se| &se.event));
    let hook = derive_hook(events.iter().map(|se| &se.event));
    let (model, effort) = shown_selection(session);
    let context = context_value(session);
    let queue = queue_value(&outcome.queue);
    let (prompt, pending_permission_id, pending_question_id) =
        find_pending_prompt(events.iter().map(|se| &se.event));

    let body = json!({
        "sessionId": session_id_str,
        "reset": full || after_seq.is_none() || older.is_some(),
        "older": older,
        "offset": last_seq,
        "items": items,
        "status": shown_status(&status, &prompt),
        "compacting": compacting,
        "hook": hook,
        "prompt": prompt,
        "model": model,
        "effort": effort,
        "context": context,
        "queue": queue,
        "live": Value::Null,
    });

    let sub = NativeChatSub {
        session_id,
        cwd: cwd_path,
        rx: outcome.rx,
        last_seq,
        items,
        older,
        images,
        pending: Vec::new(),
        reset_pending: false,
        queue,
        status,
        compacting,
        hook,
        model,
        effort,
        context,
        prompt,
        pending_permission_id,
        pending_question_id,
        live_text: String::new(),
        live_message_id: String::new(),
        live_seq: 0,
        dirty: false,
        live_dirty: false,
    };

    Ok((sub, body))
}

pub(super) fn process_frames(sub: &mut NativeChatSub) {
    loop {
        match sub.rx.try_recv() {
            Ok(frame) => apply_frame(sub, frame),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                reopen_sub(sub);
                break;
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
        }
    }
}

fn reopen_sub(sub: &mut NativeChatSub) {
    let Some(mgr) = manager() else { return };
    let Ok(outcome) = mgr.open(OpenRequest {
        session_id: Some(sub.session_id),
        cwd: sub.cwd.clone(),
        tile_id: None,
        selection: None,
        resume: None,
        after_seq: None,
    }) else {
        return;
    };
    sub.rx = outcome.rx;
    sub.last_seq = last_stored_seq(&outcome.events);
    let cwd = sub.cwd.clone();
    let page = stored_page(&outcome.events, &cwd, &mut sub.images);
    (sub.items, sub.older) = (page.items, page.older);
    sub.queue = queue_value(&outcome.queue);
    sub.status = status_value(&outcome.session.status);
    sub.compacting = derive_compacting(outcome.events.iter().map(|se| &se.event));
    (sub.model, sub.effort) = shown_selection(&outcome.session);
    sub.context = context_value(&outcome.session);
    let (prompt, perm_id, quest_id) =
        find_pending_prompt(outcome.events.iter().map(|se| &se.event));
    sub.prompt = prompt;
    sub.pending_permission_id = perm_id;
    sub.pending_question_id = quest_id;
    sub.hook = derive_hook(outcome.events.iter().map(|se| &se.event));
    sub.live_text.clear();
    sub.live_message_id.clear();
    sub.force_reset();
}

fn clear_prompt(sub: &mut NativeChatSub) {
    sub.prompt = Value::Null;
    sub.pending_permission_id = None;
    sub.pending_question_id = None;
}

fn push_item(sub: &mut NativeChatSub, item: Value) {
    sub.items.push(item.clone());
    sub.pending.push(item);
    sub.dirty = true;
}

fn push_event(sub: &mut NativeChatSub, seq: Option<u64>, event: &SessionEvent) {
    let Some(seq) = seq else { return };
    for item in event_items(&seq.to_string(), event, &sub.cwd, &mut sub.images) {
        push_item(sub, item);
        sub.last_seq = seq;
    }
}

fn apply_frame(sub: &mut NativeChatSub, frame: Frame) {
    match frame {
        Frame::Snapshot { session, events, queue, .. } => {
            sub.last_seq = last_wire_seq(&events);
            let cwd = sub.cwd.clone();
            let page = wire_page(&events, &cwd, &mut sub.images);
            (sub.items, sub.older) = (page.items, page.older);
            sub.queue = queue_value(&queue);
            sub.status = status_value(&session.status);
            sub.compacting = derive_compacting(events.iter().map(|we| &we.event));
            (sub.model, sub.effort) = shown_selection(&session);
            sub.context = context_value(&session);
            let (prompt, perm_id, quest_id) =
                find_pending_prompt(events.iter().map(|we| &we.event));
            sub.prompt = prompt;
            sub.pending_permission_id = perm_id;
            sub.pending_question_id = quest_id;
            sub.hook = derive_hook(events.iter().map(|we| &we.event));
            sub.live_text.clear();
            sub.live_message_id.clear();
            sub.force_reset();
        }
        Frame::Events { events } => {
            for we in events {
                let seq = we.seq;
                match we.event {
                    SessionEvent::AssistantTextDelta { ref message_id, ref text } => {
                        if sub.live_message_id != *message_id {
                            sub.live_text.clear();
                            sub.live_message_id = message_id.clone();
                            sub.live_seq = sub.last_seq;
                        }
                        sub.live_text.push_str(text);
                        sub.live_dirty = true;
                    }
                    SessionEvent::AssistantMessage { .. } | SessionEvent::TurnCompleted { .. } => {
                        if !sub.live_text.is_empty() {
                            sub.live_text.clear();
                            sub.live_message_id.clear();
                            sub.live_dirty = true;
                        }
                        push_event(sub, seq, &we.event);
                        if matches!(we.event, SessionEvent::TurnCompleted { .. }) {
                            clear_prompt(sub);
                            sub.hook = Value::Null;
                        }
                        sub.compacting = false;
                        sub.dirty = true;
                    }
                    SessionEvent::TurnInterrupted | SessionEvent::Exited { .. } => {
                        clear_prompt(sub);
                        sub.hook = Value::Null;
                        sub.compacting = false;
                        sub.dirty = true;
                        push_event(sub, seq, &we.event);
                    }
                    SessionEvent::Compacted { .. } => {
                        sub.compacting = false;
                        sub.dirty = true;
                        push_event(sub, seq, &we.event);
                    }
                    SessionEvent::CompactionStarted { .. } => {
                        sub.compacting = true;
                        sub.dirty = true;
                    }
                    SessionEvent::HookPhase { ref hook } => {
                        sub.hook = hook.as_deref().map(|name| json!(name)).unwrap_or(Value::Null);
                        sub.dirty = true;
                    }
                    SessionEvent::PermissionRequested { ref request_id, ref kind, ref title, .. } => {
                        sub.prompt = permission_prompt(request_id, kind, title);
                        sub.pending_permission_id = Some(request_id.clone());
                        sub.pending_question_id = None;
                        sub.dirty = true;
                    }
                    SessionEvent::PermissionResolved { .. } => {
                        if sub.pending_permission_id.is_some() {
                            sub.prompt = Value::Null;
                            sub.pending_permission_id = None;
                            sub.dirty = true;
                        }
                    }
                    SessionEvent::QuestionRequested { ref request_id, ref questions } => {
                        sub.prompt = question_prompt(request_id, questions);
                        sub.pending_question_id = Some(request_id.clone());
                        sub.pending_permission_id = None;
                        sub.dirty = true;
                    }
                    SessionEvent::QuestionResolved { .. } => {
                        if sub.pending_question_id.is_some() {
                            sub.prompt = Value::Null;
                            sub.pending_question_id = None;
                            sub.dirty = true;
                        }
                    }
                    SessionEvent::ContextUsage { used_tokens, window_tokens } => {
                        let percent = window_tokens
                            .filter(|&w| w > 0)
                            .map(|w| ((used_tokens as f64 / w as f64) * 100.0).min(100.0) as u64)
                            .unwrap_or(0);
                        sub.context = json!({ "tokens": used_tokens, "window": window_tokens, "percent": percent });
                        sub.dirty = true;
                    }
                    ref event => push_event(sub, seq, event),
                }
            }
        }
        Frame::Session { session, queue, .. } => {
            let new_queue = queue_value(&queue);
            if new_queue != sub.queue {
                sub.queue = new_queue;
                sub.dirty = true;
            }
            let new_status = status_value(&session.status);
            let (new_model, new_effort) = shown_selection(&session);
            let new_context = context_value(&session);
            if new_status != sub.status
                || new_model != sub.model
                || new_effort != sub.effort
                || new_context != sub.context
            {
                sub.status = new_status;
                sub.model = new_model;
                sub.effort = new_effort;
                sub.context = new_context;
                sub.dirty = true;
            }
        }
        Frame::Error { message } => {
            let id = format!("err-{}", sub.last_seq.wrapping_add(1));
            push_item(sub, json!({ "id": id, "kind": "notice", "text": message }));
        }
        Frame::Reverted { .. } => reopen_sub(sub),
        Frame::Forked { .. } | Frame::NewChat { .. } => {}
    }
}

impl NativeChatSub {
    pub(super) fn image_path(&self, image_ref: &str) -> Option<PathBuf> {
        self.images.get(image_ref).cloned()
    }

    pub(super) fn older_items(&mut self, before: u64) -> Result<Value, String> {
        let mgr = manager().ok_or_else(|| "chat sessions unavailable".to_string())?;
        let events = mgr.stored_events(self.session_id)?;
        let end = events.partition_point(|se| se.seq < before);
        let page = stored_page(&events[..end], &self.cwd, &mut self.images);
        Ok(json!({ "items": page.items, "older": page.older }))
    }

    pub(super) fn force_reset(&mut self) {
        self.pending.clear();
        self.reset_pending = true;
        self.dirty = true;
    }
}

pub(super) fn take_push_body(sub: &mut NativeChatSub) -> Value {
    let reset = std::mem::take(&mut sub.reset_pending);
    let pending = std::mem::take(&mut sub.pending);
    let items = if reset { Value::Array(sub.items.clone()) } else { Value::Array(pending) };
    json!({
        "sessionId": sub.session_id.to_string(),
        "reset": reset,
        "older": sub.older,
        "offset": sub.last_seq,
        "items": items,
        "queue": sub.queue,
        "status": shown_status(&sub.status, &sub.prompt),
        "compacting": sub.compacting,
        "hook": sub.hook,
        "prompt": sub.prompt,
        "model": sub.model,
        "effort": sub.effort,
        "context": sub.context,
    })
}

pub(super) fn live_body(sub: &NativeChatSub) -> Value {
    if sub.live_text.is_empty() {
        return Value::Null;
    }
    json!({
        "seq": sub.live_seq,
        "text": sub.live_text,
        "turnId": sub.live_message_id,
        "phase": "text",
    })
}

pub(super) fn permission_decision(action: &str) -> Result<PermissionDecision, String> {
    match action {
        "allow" => Ok(PermissionDecision::Allow),
        "always" => Ok(PermissionDecision::AllowForSession),
        "deny" => Ok(PermissionDecision::Deny),
        _ => Err(format!("unknown action: {action}")),
    }
}

pub(super) fn resolve_permission(
    session_id: SessionId,
    request_id: String,
    action: &str,
) -> Result<(), String> {
    let mgr = manager().ok_or_else(|| "chat sessions unavailable".to_string())?;
    let decision = permission_decision(action)?;
    mgr.resolve_permission(
        session_id,
        PermissionResolution {
            request_id,
            decision,
            mode: None,
            message: None,
        },
    )
}

pub(super) fn answer_question(
    session_id: SessionId,
    request_id: String,
    answers_json: &Value,
) -> Result<(), String> {
    let mgr = manager().ok_or_else(|| "chat sessions unavailable".to_string())?;
    let obj = answers_json
        .as_object()
        .ok_or_else(|| "answers must be an object".to_string())?;
    let answers: Vec<(String, Vec<String>)> = obj
        .iter()
        .map(|(q, a)| {
            let ans = a.as_str().unwrap_or_default().to_string();
            (q.clone(), vec![ans])
        })
        .collect();
    mgr.answer_question(session_id, request_id, answers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(raw: Value) -> Vec<SessionEvent> {
        serde_json::from_value(raw).unwrap()
    }

    fn asked() -> Value {
        json!({ "type": "question_requested", "request_id": "q1", "questions": [{ "question": "Pick?" }] })
    }

    #[test]
    fn hook_phase_holds_until_cleared_or_the_turn_ends() {
        let held = |raw: Value| derive_hook(events(raw).iter());
        assert_eq!(held(json!([{ "type": "hook_phase", "hook": "Stop" }])), json!("Stop"));
        assert_eq!(held(json!([{ "type": "hook_phase", "hook": "Stop" }, { "type": "hook_phase", "hook": null }])), Value::Null);
        assert_eq!(held(json!([{ "type": "hook_phase", "hook": "Stop" }, { "type": "turn_interrupted" }])), Value::Null);
    }

    #[test]
    fn send_user_file_tool_carries_files_and_registers_refs() {
        let list = events(json!([{
            "type": "tool_call", "call_id": "c1", "kind": { "other": "SendUserFile" }, "title": "SendUserFile",
            "input": { "files": ["/abs/x.png", "rel/y.pdf"], "caption": "done" }
        }]));
        let mut images = ImagePaths::new();
        let items = event_items("7", &list[0], Path::new("/work"), &mut images);
        assert_eq!(items[0]["summary"], "done");
        assert_eq!(items[0]["files"][0], json!({ "ref": "7:f0", "name": "x.png", "image": true }));
        assert_eq!(items[0]["files"][1], json!({ "ref": "7:f1", "name": "y.pdf", "image": false }));
        assert_eq!(images["7:f1"], Path::new("/work").join("rel/y.pdf"));
    }

    #[test]
    fn assistant_text_carries_files_and_registers_refs() {
        let list = events(json!([{ "type": "assistant_message", "message_id": "m1", "text": "see ![s](C:\\a\\s.png) and [r](C:\\a\\r.pdf)" }]));
        let mut images = ImagePaths::new();
        let items = event_items("9", &list[0], Path::new("/work"), &mut images);
        assert_eq!(items[0]["files"][0], json!({ "target": "C:\\a\\s.png", "ref": "9:f0", "name": "s.png", "image": true }));
        assert_eq!(items[0]["files"][1]["ref"], "9:f1");
        assert_eq!(images["9:f1"], PathBuf::from("C:\\a\\r.pdf"));
        let plain = events(json!([{ "type": "assistant_message", "message_id": "m2", "text": "no files" }]));
        assert!(event_items("10", &plain[0], Path::new("/work"), &mut images)[0].get("files").is_none());
    }

    #[test]
    fn pages_count_visible_items_and_link_to_the_older_page() {
        let total = INITIAL_ITEMS as u64 + 5;
        let stored: Vec<StoredEvent> = (0..total)
            .flat_map(|n| {
                let hidden = json!({ "type": "hook_phase", "hook": null });
                events(json!([{ "type": "user_message", "text": format!("m{n}"), "images": [] }, hidden, hidden]))
            })
            .zip(1u64..)
            .map(|(event, seq)| StoredEvent { seq, at: 0, event })
            .collect();
        let mut images = ImagePaths::new();
        let newest = stored_page(&stored, Path::new("/work"), &mut images);
        assert_eq!(newest.items.len(), INITIAL_ITEMS);
        assert_eq!(newest.items[0]["text"], "m5");
        let end = stored.partition_point(|se| se.seq < newest.older.unwrap());
        let oldest = stored_page(&stored[..end], Path::new("/work"), &mut images);
        assert_eq!(oldest.items.len(), 5);
        assert_eq!(oldest.items[0]["text"], "m0");
        assert_eq!(oldest.older, None);
    }

    fn empty_sub() -> NativeChatSub {
        NativeChatSub {
            session_id: SessionId::from_str("00000000-0000-4000-8000-000000000001").unwrap(),
            cwd: PathBuf::from("/work"),
            rx: broadcast::channel(1).1,
            last_seq: 0,
            items: Vec::new(),
            older: None,
            images: ImagePaths::new(),
            pending: Vec::new(),
            reset_pending: false,
            queue: json!([]),
            status: json!("busy"),
            compacting: false,
            hook: Value::Null,
            model: Value::Null,
            effort: Value::Null,
            context: Value::Null,
            prompt: Value::Null,
            pending_permission_id: None,
            pending_question_id: None,
            live_text: String::new(),
            live_message_id: String::new(),
            live_seq: 0,
            dirty: false,
            live_dirty: false,
        }
    }

    #[test]
    fn live_assistant_message_pushes_files_and_registers_refs() {
        let event = events(json!([{ "type": "assistant_message", "message_id": "m1", "text": "![s](C:\\a\\s.png)" }])).remove(0);
        let mut sub = empty_sub();
        apply_frame(&mut sub, Frame::Events { events: vec![WireEvent { seq: Some(9), at: 0, event }] });
        let body = take_push_body(&mut sub);
        assert_eq!(body["offset"], 9);
        assert_eq!(body["items"][0]["files"][0]["ref"], "9:f0");
        assert_eq!(sub.image_path("9:f0"), Some(PathBuf::from("C:\\a\\s.png")));
    }

    #[test]
    fn push_prompt_names_the_tool_without_its_title() {
        let list = events(json!([
            { "type": "permission_requested", "request_id": "p1", "call_id": null, "kind": { "other": "Task" }, "title": "secret plan", "detail": "secret" },
            asked(),
            { "type": "turn_completed", "usage": null, "cost_usd": null },
        ]));
        let permission = push_prompt(&list[0]).unwrap();
        assert_eq!((permission["id"].as_str(), permission["tool"].as_str()), (Some("p1"), Some("Task")));
        assert!(!permission.to_string().contains("secret"));
        assert_eq!(push_prompt(&list[1]).unwrap()["kind"], "question");
        assert!(push_prompt(&list[2]).is_none());
    }

    #[test]
    fn pending_prompt_keeps_an_open_question() {
        let list = events(json!([asked()]));
        let (prompt, _, quest) = find_pending_prompt(list.iter());
        assert_eq!(prompt["kind"], "question");
        assert_eq!(quest.as_deref(), Some("q1"));
    }

    #[test]
    fn pending_prompt_drops_an_answered_question() {
        let list = events(json!([asked(), { "type": "question_resolved", "request_id": "q1" }]));
        assert!(find_pending_prompt(list.iter()).0.is_null());
    }

    #[test]
    fn pending_prompt_drops_a_question_when_the_turn_ends() {
        let list = events(json!([asked(), { "type": "turn_interrupted" }]));
        assert!(find_pending_prompt(list.iter()).0.is_null());
    }
}
