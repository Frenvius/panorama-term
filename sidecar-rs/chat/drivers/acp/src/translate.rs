use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};
use chat_session::{SessionEvent, SlashCommandInfo, ToolKind, Usage};

use crate::fs_read::read_text_file;
use crate::protocol::{
    IncomingMessage, PermissionOption, RequestId, fs_read_text_file_response, parse_message,
    rpc_error_response,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPermission {
    pub request_id: String,
    pub rpc_id: RequestId,
    pub options: Vec<PermissionOption>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TranslationOutput {
    pub events: Vec<SessionEvent>,
    pub auto_responses: Vec<Value>,
    pub pending_permission: Option<PendingPermission>,
}

#[derive(Debug, Clone)]
pub struct TranslatorState {
    cwd: PathBuf,
    session_id: Option<String>,
    current_mode: Option<String>,
    turn_counter: u64,
    message_seq: u64,
    active_message_id: Option<String>,
    active_message_text: String,
    active_thought_id: Option<String>,
    latest_usage: Option<Usage>,
    session_started_emitted: bool,
}

impl TranslatorState {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            session_id: None,
            current_mode: None,
            turn_counter: 0,
            message_seq: 0,
            active_message_id: None,
            active_message_text: String::new(),
            active_thought_id: None,
            latest_usage: None,
            session_started_emitted: false,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn current_mode(&self) -> Option<&str> {
        self.current_mode.as_deref()
    }

    pub fn record_session_started(
        &mut self,
        session_id: String,
        model: Option<String>,
        mode: Option<String>,
    ) -> Option<SessionEvent> {
        self.session_id = Some(session_id.clone());
        if mode.is_some() {
            self.current_mode = mode;
        }
        if self.session_started_emitted {
            return None;
        }
        self.session_started_emitted = true;
        Some(SessionEvent::SessionStarted {
            provider_session_id: session_id,
            model,
        })
    }

    pub fn begin_turn(&mut self) -> SessionEvent {
        self.turn_counter += 1;
        self.active_message_id = None;
        self.active_message_text.clear();
        self.active_thought_id = None;
        self.latest_usage = None;
        SessionEvent::TurnStarted
    }

    pub fn flush_assistant_message(&mut self) -> Option<SessionEvent> {
        let message_id = self.active_message_id.take()?;
        let text = std::mem::take(&mut self.active_message_text);
        if text.is_empty() {
            return None;
        }
        Some(SessionEvent::AssistantMessage { message_id, text })
    }

    pub fn finish_turn(
        &mut self,
        stop_reason: Option<&str>,
        prompt_usage: Option<Usage>,
    ) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        if let Some(final_message) = self.flush_assistant_message() {
            events.push(final_message);
        }
        self.active_thought_id = None;
        let usage = prompt_usage.or_else(|| self.latest_usage.take());
        if stop_reason == Some("cancelled") {
            events.push(SessionEvent::TurnInterrupted);
        } else {
            events.push(SessionEvent::TurnCompleted {
                usage,
                cost_usd: None,
            });
        }
        events
    }

    fn next_id(&mut self, prefix: &str) -> String {
        self.message_seq += 1;
        format!("{prefix}-{}-{}", self.turn_counter, self.message_seq)
    }
}

pub fn translate_line(line: &str, state: &mut TranslatorState) -> TranslationOutput {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return TranslationOutput::default();
    }
    match parse_message(trimmed) {
        Ok(message) => translate_message(&message, state),
        Err(err) => TranslationOutput {
            events: vec![SessionEvent::Error {
                message: format!("malformed acp message: {err}"),
            }],
            ..TranslationOutput::default()
        },
    }
}

pub fn translate_message(
    message: &IncomingMessage,
    state: &mut TranslatorState,
) -> TranslationOutput {
    match message {
        IncomingMessage::Notification { method, params } => {
            translate_notification(method, params.as_ref(), state)
        }
        IncomingMessage::Request { id, method, params } => {
            translate_request(id, method, params.as_ref(), state)
        }
        IncomingMessage::Error { error, .. } => TranslationOutput {
            events: vec![SessionEvent::Error {
                message: format!("acp rpc error {}: {}", error.code, error.message),
            }],
            ..TranslationOutput::default()
        },
        IncomingMessage::Response { .. } => TranslationOutput::default(),
    }
}

pub fn parse_prompt_usage(result: &Value) -> Option<Usage> {
    let usage = result.get("usage")?;
    let parsed = serde_json::from_value::<AcpUsageFields>(usage.clone()).ok()?;
    parsed.into_usage()
}

pub fn parse_prompt_stop_reason(result: &Value) -> Option<&str> {
    result.get("stopReason").and_then(Value::as_str)
}

fn translate_notification(
    method: &str,
    params: Option<&Value>,
    state: &mut TranslatorState,
) -> TranslationOutput {
    if method != "session/update" {
        return TranslationOutput::default();
    }
    let Some(params) = params else {
        return TranslationOutput::default();
    };
    let Some(update) = params.get("update") else {
        return TranslationOutput::default();
    };
    let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
        return TranslationOutput::default();
    };
    match kind {
        "agent_message_chunk" => translate_message_chunk(update, state),
        "agent_thought_chunk" => translate_thought_chunk(update, state),
        "tool_call" => translate_tool_call(update, state),
        "tool_call_update" => translate_tool_call_update(update),
        "plan" => translate_plan(update, state),
        "usage_update" => translate_usage_update(update, state),
        "current_mode_update" => translate_current_mode_update(update, state),
        "available_commands_update" => translate_available_commands(update),
        _ => TranslationOutput::default(),
    }
}

fn translate_available_commands(update: &Value) -> TranslationOutput {
    let Some(commands) = update.get("availableCommands").and_then(Value::as_array) else {
        return TranslationOutput::default();
    };
    let commands = commands
        .iter()
        .filter_map(|command| {
            let name = command.get("name").and_then(Value::as_str)?;
            Some(SlashCommandInfo {
                name: name.to_string(),
                description: command
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                argument_hint: command
                    .pointer("/input/hint")
                    .and_then(Value::as_str)
                    .or_else(|| command.get("argumentHint").and_then(Value::as_str))
                    .map(str::to_string),
            })
        })
        .collect::<Vec<_>>();
    if commands.is_empty() {
        return TranslationOutput::default();
    }
    TranslationOutput {
        events: vec![SessionEvent::CommandsAvailable { commands }],
        ..TranslationOutput::default()
    }
}

fn translate_request(
    id: &RequestId,
    method: &str,
    params: Option<&Value>,
    state: &mut TranslatorState,
) -> TranslationOutput {
    let Some(params) = params else {
        return TranslationOutput {
            auto_responses: vec![rpc_error_response(id, -32602, "missing request params")],
            ..TranslationOutput::default()
        };
    };
    match method {
        "session/request_permission" => translate_request_permission(id, params),
        "fs/read_text_file" => translate_fs_read_text_file(id, params, state),
        _ => TranslationOutput {
            auto_responses: vec![rpc_error_response(
                id,
                -32601,
                &format!("method not found: {method}"),
            )],
            ..TranslationOutput::default()
        },
    }
}

fn translate_message_chunk(update: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Some(text) = update.get("content").and_then(extract_content_text) else {
        return TranslationOutput::default();
    };
    if text.is_empty() {
        return TranslationOutput::default();
    }
    let message_id = match &state.active_message_id {
        Some(id) => id.clone(),
        None => {
            let id = state.next_id("msg");
            state.active_message_id = Some(id.clone());
            id
        }
    };
    state.active_message_text.push_str(&text);
    TranslationOutput {
        events: vec![SessionEvent::AssistantTextDelta { message_id, text }],
        ..TranslationOutput::default()
    }
}

fn translate_thought_chunk(update: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Some(text) = update.get("content").and_then(extract_content_text) else {
        return TranslationOutput::default();
    };
    if text.is_empty() {
        return TranslationOutput::default();
    }
    let message_id = match &state.active_thought_id {
        Some(id) => id.clone(),
        None => {
            let id = state.next_id("thought");
            state.active_thought_id = Some(id.clone());
            id
        }
    };
    TranslationOutput {
        events: vec![SessionEvent::Reasoning {
            message_id,
            text: Some(text),
            tokens: None,
        }],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolCallPayload {
    tool_call_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    raw_input: Option<Value>,
    #[serde(default)]
    args: Option<Value>,
}

fn translate_tool_call(update: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ToolCallPayload>(update.clone()) else {
        return TranslationOutput::default();
    };
    let mut events = Vec::new();
    if let Some(final_message) = state.flush_assistant_message() {
        events.push(final_message);
    }
    let kind = map_tool_kind(parsed.kind.as_deref());
    let title = parsed
        .title
        .filter(|value| !value.trim().is_empty())
        .or_else(|| parsed.name.filter(|value| !value.trim().is_empty()))
        .unwrap_or_else(|| "Tool call".to_string());
    let input = parsed
        .raw_input
        .or(parsed.args)
        .unwrap_or_else(|| json!({}));
    events.push(SessionEvent::ToolCall {
        call_id: parsed.tool_call_id,
        kind,
        title,
        input,
    });
    TranslationOutput {
        events,
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolCallUpdatePayload {
    tool_call_id: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    content: Option<Value>,
    #[serde(default)]
    raw_output: Option<Value>,
}

fn translate_tool_call_update(update: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ToolCallUpdatePayload>(update.clone()) else {
        return TranslationOutput::default();
    };
    let status = parsed.status.as_deref().unwrap_or("");
    let text_from_content = parsed
        .content
        .as_ref()
        .and_then(extract_tool_content_text)
        .unwrap_or_default();
    match status {
        "completed" | "failed" | "cancelled" => {
            let output = if !text_from_content.is_empty() {
                text_from_content
            } else {
                parsed
                    .raw_output
                    .as_ref()
                    .and_then(extract_raw_output_text)
                    .unwrap_or_default()
            };
            let exit_nonzero = parsed
                .raw_output
                .as_ref()
                .and_then(|raw| raw.get("exit_code").or_else(|| raw.get("exitCode")))
                .and_then(Value::as_i64)
                .is_some_and(|code| code != 0);
            let is_error = status != "completed" || exit_nonzero;
            TranslationOutput {
                events: vec![SessionEvent::ToolResult {
                    call_id: parsed.tool_call_id,
                    output,
                    is_error,
                }],
                ..TranslationOutput::default()
            }
        }
        _ => {
            if text_from_content.is_empty() {
                return TranslationOutput::default();
            }
            TranslationOutput {
                events: vec![SessionEvent::ToolOutputDelta {
                    call_id: parsed.tool_call_id,
                    text: text_from_content,
                }],
                ..TranslationOutput::default()
            }
        }
    }
}

#[derive(Deserialize)]
struct PlanEntry {
    content: String,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
struct PlanUpdatePayload {
    #[serde(default)]
    entries: Vec<PlanEntry>,
}

fn translate_plan(update: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<PlanUpdatePayload>(update.clone()) else {
        return TranslationOutput::default();
    };
    let lines: Vec<String> = parsed
        .entries
        .into_iter()
        .filter(|entry| !entry.content.trim().is_empty())
        .map(|entry| match entry.status.as_deref() {
            Some(status) if !status.is_empty() => format!("- [{status}] {}", entry.content),
            _ => format!("- {}", entry.content),
        })
        .collect();
    if lines.is_empty() {
        return TranslationOutput::default();
    }
    let message_id = state.next_id("plan");
    TranslationOutput {
        events: vec![SessionEvent::Reasoning {
            message_id,
            text: Some(lines.join("\n")),
            tokens: None,
        }],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcpUsageFields {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cached_read_tokens: Option<u64>,
    #[serde(default)]
    cached_write_tokens: Option<u64>,
    #[serde(default)]
    used: Option<u64>,
}

impl AcpUsageFields {
    fn into_usage(self) -> Option<Usage> {
        if self.input_tokens.is_some()
            || self.output_tokens.is_some()
            || self.cached_read_tokens.is_some()
            || self.cached_write_tokens.is_some()
        {
            return Some(Usage {
                input_tokens: self.input_tokens.unwrap_or(0),
                output_tokens: self.output_tokens.unwrap_or(0),
                cache_read_tokens: self.cached_read_tokens.unwrap_or(0),
                cache_write_tokens: self.cached_write_tokens.unwrap_or(0),
            });
        }
        self.used.map(|used| Usage {
            input_tokens: used,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
        })
    }
}

fn translate_usage_update(update: &Value, state: &mut TranslatorState) -> TranslationOutput {
    if let Ok(parsed) = serde_json::from_value::<AcpUsageFields>(update.clone())
        && let Some(usage) = parsed.into_usage()
    {
        let used_tokens =
            usage.input_tokens + usage.cache_read_tokens + usage.cache_write_tokens;
        state.latest_usage = Some(usage);
        return TranslationOutput {
            events: vec![SessionEvent::ContextUsage {
                used_tokens,
                window_tokens: None,
            }],
            ..TranslationOutput::default()
        };
    }
    TranslationOutput::default()
}

fn translate_current_mode_update(update: &Value, state: &mut TranslatorState) -> TranslationOutput {
    if let Some(mode_id) = update
        .get("currentModeId")
        .or_else(|| update.get("modeId"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        state.current_mode = Some(mode_id.to_string());
    }
    TranslationOutput::default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestPermissionParams {
    #[serde(default)]
    tool_call: Option<ToolCallPayload>,
    #[serde(default)]
    options: Vec<PermissionOption>,
}

fn translate_request_permission(id: &RequestId, params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<RequestPermissionParams>(params.clone()) else {
        return TranslationOutput {
            auto_responses: vec![rpc_error_response(
                id,
                -32602,
                "invalid permission request params",
            )],
            ..TranslationOutput::default()
        };
    };
    let request_id = id.to_string();
    let (call_id, kind, title, detail) = match parsed.tool_call {
        Some(tool) => {
            let kind = map_tool_kind(tool.kind.as_deref());
            let title = tool
                .title
                .filter(|value| !value.trim().is_empty())
                .or_else(|| tool.name.filter(|value| !value.trim().is_empty()))
                .unwrap_or_else(|| "Permission required".to_string());
            let detail = tool
                .raw_input
                .or(tool.args)
                .as_ref()
                .map(summarize_permission_input)
                .unwrap_or_default();
            (Some(tool.tool_call_id), kind, title, detail)
        }
        None => (
            None,
            ToolKind::Other("permission".to_string()),
            "Permission required".to_string(),
            String::new(),
        ),
    };
    TranslationOutput {
        events: vec![SessionEvent::PermissionRequested {
            request_id: request_id.clone(),
            call_id,
            kind,
            title,
            detail,
        }],
        pending_permission: Some(PendingPermission {
            request_id,
            rpc_id: id.clone(),
            options: parsed.options,
        }),
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
struct ReadTextFileParams {
    path: String,
    #[serde(default)]
    line: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

fn translate_fs_read_text_file(
    id: &RequestId,
    params: &Value,
    state: &TranslatorState,
) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ReadTextFileParams>(params.clone()) else {
        return TranslationOutput {
            auto_responses: vec![rpc_error_response(
                id,
                -32602,
                "invalid fs/read_text_file params",
            )],
            ..TranslationOutput::default()
        };
    };
    let response = match read_text_file(&state.cwd, &parsed.path, parsed.line, parsed.limit) {
        Ok(content) => fs_read_text_file_response(id, &content),
        Err(err) => rpc_error_response(id, -32000, &err.to_string()),
    };
    TranslationOutput {
        auto_responses: vec![response],
        ..TranslationOutput::default()
    }
}

fn map_tool_kind(kind: Option<&str>) -> ToolKind {
    match kind {
        Some("execute") => ToolKind::Command,
        Some("read") => ToolKind::FileRead,
        Some("edit" | "delete" | "move") => ToolKind::FileEdit,
        Some("search") => ToolKind::Search,
        Some("fetch") => ToolKind::Web,
        Some(other) if !other.is_empty() => ToolKind::Other(other.to_string()),
        _ => ToolKind::Other("tool".to_string()),
    }
}

fn extract_content_text(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(array) = value.as_array() {
        let parts: Vec<String> = array.iter().filter_map(extract_content_text).collect();
        return (!parts.is_empty()).then(|| parts.join(""));
    }
    let content_type = value.get("type").and_then(Value::as_str);
    match content_type {
        Some("text") | None => value
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("content") => value.get("content").and_then(extract_content_text),
        _ => None,
    }
}

fn extract_tool_content_text(value: &Value) -> Option<String> {
    if let Some(array) = value.as_array() {
        let parts: Vec<String> = array
            .iter()
            .filter_map(|item| match item.get("type").and_then(Value::as_str) {
                Some("content") => item.get("content").and_then(extract_content_text),
                Some("text") => item.get("text").and_then(Value::as_str).map(str::to_string),
                Some("diff") => item
                    .get("path")
                    .and_then(Value::as_str)
                    .map(|path| format!("Updated {path}")),
                _ => None,
            })
            .filter(|part| !part.is_empty())
            .collect();
        return (!parts.is_empty()).then(|| parts.join("\n"));
    }
    extract_content_text(value)
}

fn extract_raw_output_text(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(output) = value.get("output").and_then(Value::as_str) {
        return Some(output.to_string());
    }
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    (!value.is_null()).then(|| value.to_string())
}

fn summarize_permission_input(input: &Value) -> String {
    for key in ["CommandLine", "command", "path", "file_path", "url"] {
        if let Some(value) = input.get(key).and_then(Value::as_str)
            && !value.is_empty()
        {
            return value.to_string();
        }
    }
    if input.as_object().is_some_and(|map| map.is_empty()) || input.is_null() {
        return String::new();
    }
    input.to_string()
}
