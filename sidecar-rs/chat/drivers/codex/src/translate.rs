use serde::Deserialize;
use serde_json::{Value, json};
use chat_session::{PermissionMode, SessionEvent, ToolKind, Usage};

use crate::protocol::{
    ApprovalDecision, IncomingMessage, RequestId, approval_response, parse_message,
    rpc_error_response,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub request_id: String,
    pub rpc_id: RequestId,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TranslationOutput {
    pub events: Vec<SessionEvent>,
    pub auto_responses: Vec<Value>,
    pub pending_approval: Option<PendingApproval>,
    pub turn_finished: bool,
}

#[derive(Debug, Clone)]
pub struct TranslatorState {
    permission_mode: PermissionMode,
    thread_id: Option<String>,
    active_turn_id: Option<String>,
    latest_usage: Option<Usage>,
    session_started_emitted: bool,
}

impl TranslatorState {
    pub fn new(permission_mode: PermissionMode) -> Self {
        Self {
            permission_mode,
            thread_id: None,
            active_turn_id: None,
            latest_usage: None,
            session_started_emitted: false,
        }
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) {
        self.permission_mode = mode;
    }

    pub fn thread_id(&self) -> Option<&str> {
        self.thread_id.as_deref()
    }

    pub fn active_turn_id(&self) -> Option<&str> {
        self.active_turn_id.as_deref()
    }

    pub fn record_thread_started(
        &mut self,
        thread_id: String,
        model: Option<String>,
    ) -> Option<SessionEvent> {
        self.thread_id = Some(thread_id.clone());
        if self.session_started_emitted {
            return None;
        }
        self.session_started_emitted = true;
        Some(SessionEvent::SessionStarted {
            provider_session_id: thread_id,
            model,
        })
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
                message: format!("malformed codex message: {err}"),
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
                message: format!("codex rpc error {}: {}", error.code, error.message),
            }],
            ..TranslationOutput::default()
        },
        IncomingMessage::Response { .. } => TranslationOutput::default(),
    }
}

fn translate_notification(
    method: &str,
    params: Option<&Value>,
    state: &mut TranslatorState,
) -> TranslationOutput {
    let Some(params) = params else {
        return TranslationOutput::default();
    };
    match method {
        "thread/started" => translate_thread_started(params, state),
        "turn/started" => translate_turn_started(params, state),
        "turn/completed" => translate_turn_completed(params, state),
        "item/started" => translate_item_started(params),
        "item/completed" => translate_item_completed(params),
        "item/agentMessage/delta" => translate_agent_delta(params),
        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
            translate_reasoning_delta(params)
        }
        "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
            translate_tool_output_delta(params)
        }
        "thread/tokenUsage/updated" => translate_token_usage(params, state),
        "account/rateLimits/updated" => translate_rate_limits(params),
        "error" => translate_error_notification(params),
        _ => TranslationOutput::default(),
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
        "item/commandExecution/requestApproval" => translate_command_approval(id, params),
        "item/fileChange/requestApproval" => {
            translate_file_change_approval(id, params, state.permission_mode)
        }
        _ => TranslationOutput {
            auto_responses: vec![rpc_error_response(
                id,
                -32601,
                &format!("unsupported request method: {method}"),
            )],
            ..TranslationOutput::default()
        },
    }
}

#[derive(Deserialize)]
struct ThreadStartedParams {
    thread: ThreadSummary,
}

#[derive(Deserialize)]
struct ThreadSummary {
    id: String,
    #[serde(default)]
    model: Option<String>,
}

fn translate_thread_started(params: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ThreadStartedParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    let mut output = TranslationOutput::default();
    if let Some(event) = state.record_thread_started(parsed.thread.id, parsed.thread.model) {
        output.events.push(event);
    }
    output
}

#[derive(Deserialize)]
struct TurnNotificationParams {
    turn: TurnSummary,
}

#[derive(Deserialize)]
struct TurnSummary {
    id: String,
    status: String,
    #[serde(default)]
    error: Option<TurnErrorPayload>,
}

#[derive(Deserialize)]
struct TurnErrorPayload {
    message: String,
}

fn translate_turn_started(params: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<TurnNotificationParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    state.active_turn_id = Some(parsed.turn.id);
    state.latest_usage = None;
    TranslationOutput {
        events: vec![SessionEvent::TurnStarted],
        ..TranslationOutput::default()
    }
}

fn translate_turn_completed(params: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<TurnNotificationParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    state.active_turn_id = None;
    let usage = state.latest_usage.take();
    let mut events = Vec::new();
    match parsed.turn.status.as_str() {
        "interrupted" => events.push(SessionEvent::TurnInterrupted),
        "failed" => {
            if let Some(error) = parsed.turn.error {
                events.push(SessionEvent::Error {
                    message: error.message,
                });
            }
            events.push(SessionEvent::TurnCompleted {
                usage,
                cost_usd: None,
            });
        }
        _ => events.push(SessionEvent::TurnCompleted {
            usage,
            cost_usd: None,
        }),
    }
    TranslationOutput {
        events,
        turn_finished: true,
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
struct ItemEnvelope {
    item: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandExecutionItem {
    id: String,
    command: String,
    cwd: String,
    status: String,
    #[serde(default)]
    aggregated_output: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
}

#[derive(Deserialize, serde::Serialize)]
struct FileChangeEntry {
    path: String,
    diff: String,
    kind: Value,
}

#[derive(Deserialize)]
struct FileChangeItem {
    id: String,
    changes: Vec<FileChangeEntry>,
    status: String,
}

#[derive(Deserialize)]
struct AgentMessageItem {
    id: String,
    text: String,
}

#[derive(Deserialize)]
struct ReasoningItem {
    id: String,
    #[serde(default)]
    summary: Vec<String>,
    #[serde(default)]
    content: Vec<String>,
}

fn translate_item_started(params: &Value) -> TranslationOutput {
    let Ok(envelope) = serde_json::from_value::<ItemEnvelope>(params.clone()) else {
        return TranslationOutput::default();
    };
    let Some(item_type) = envelope.item.get("type").and_then(Value::as_str) else {
        return TranslationOutput::default();
    };
    let event = match item_type {
        "commandExecution" => {
            let Ok(item) = serde_json::from_value::<CommandExecutionItem>(envelope.item) else {
                return TranslationOutput::default();
            };
            SessionEvent::ToolCall {
                call_id: item.id,
                kind: ToolKind::Command,
                title: item.command.clone(),
                input: json!({
                    "command": item.command,
                    "cwd": item.cwd,
                }),
            }
        }
        "fileChange" => {
            let Ok(item) = serde_json::from_value::<FileChangeItem>(envelope.item) else {
                return TranslationOutput::default();
            };
            let title = summarize_file_paths(&item.changes);
            SessionEvent::ToolCall {
                call_id: item.id,
                kind: ToolKind::FileEdit,
                title,
                input: json!({
                    "changes": item.changes,
                }),
            }
        }
        _ => return TranslationOutput::default(),
    };
    TranslationOutput {
        events: vec![event],
        ..TranslationOutput::default()
    }
}

fn translate_item_completed(params: &Value) -> TranslationOutput {
    let Ok(envelope) = serde_json::from_value::<ItemEnvelope>(params.clone()) else {
        return TranslationOutput::default();
    };
    let Some(item_type) = envelope.item.get("type").and_then(Value::as_str) else {
        return TranslationOutput::default();
    };
    let event = match item_type {
        "agentMessage" => {
            let Ok(item) = serde_json::from_value::<AgentMessageItem>(envelope.item) else {
                return TranslationOutput::default();
            };
            SessionEvent::AssistantMessage {
                message_id: item.id,
                text: item.text,
            }
        }
        "reasoning" => {
            let Ok(item) = serde_json::from_value::<ReasoningItem>(envelope.item) else {
                return TranslationOutput::default();
            };
            let parts: Vec<&str> = item
                .summary
                .iter()
                .chain(item.content.iter())
                .map(String::as_str)
                .filter(|part| !part.is_empty())
                .collect();
            let text = (!parts.is_empty()).then(|| parts.join("\n"));
            SessionEvent::Reasoning {
                message_id: item.id,
                text,
                tokens: None,
            }
        }
        "commandExecution" => {
            let Ok(item) = serde_json::from_value::<CommandExecutionItem>(envelope.item) else {
                return TranslationOutput::default();
            };
            let is_error = item.exit_code.is_some_and(|code| code != 0)
                || matches!(item.status.as_str(), "failed" | "declined");
            SessionEvent::ToolResult {
                call_id: item.id,
                output: item.aggregated_output.unwrap_or_default(),
                is_error,
            }
        }
        "fileChange" => {
            let Ok(item) = serde_json::from_value::<FileChangeItem>(envelope.item) else {
                return TranslationOutput::default();
            };
            let is_error = matches!(item.status.as_str(), "failed" | "declined");
            let output = format_file_changes(&item.changes);
            SessionEvent::ToolResult {
                call_id: item.id,
                output,
                is_error,
            }
        }
        _ => return TranslationOutput::default(),
    };
    TranslationOutput {
        events: vec![event],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemDeltaParams {
    item_id: String,
    delta: String,
}

fn translate_agent_delta(params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ItemDeltaParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    TranslationOutput {
        events: vec![SessionEvent::AssistantTextDelta {
            message_id: parsed.item_id,
            text: parsed.delta,
        }],
        ..TranslationOutput::default()
    }
}

fn translate_reasoning_delta(params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ItemDeltaParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    TranslationOutput {
        events: vec![SessionEvent::Reasoning {
            message_id: parsed.item_id,
            text: Some(parsed.delta),
            tokens: None,
        }],
        ..TranslationOutput::default()
    }
}

fn translate_tool_output_delta(params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ItemDeltaParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    TranslationOutput {
        events: vec![SessionEvent::ToolOutputDelta {
            call_id: parsed.item_id,
            text: parsed.delta,
        }],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenUsageUpdatedParams {
    token_usage: ThreadTokenUsage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadTokenUsage {
    last: TokenUsageBreakdown,
    #[serde(default)]
    model_context_window: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenUsageBreakdown {
    input_tokens: i64,
    output_tokens: i64,
    cached_input_tokens: i64,
    #[serde(default)]
    cache_write_input_tokens: i64,
}

fn translate_token_usage(params: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<TokenUsageUpdatedParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    let last = parsed.token_usage.last;
    let usage = Usage {
        input_tokens: last.input_tokens.max(0) as u64,
        output_tokens: last.output_tokens.max(0) as u64,
        cache_read_tokens: last.cached_input_tokens.max(0) as u64,
        cache_write_tokens: last.cache_write_input_tokens.max(0) as u64,
    };
    let used_tokens = usage.input_tokens;
    state.latest_usage = Some(usage);
    TranslationOutput {
        events: vec![SessionEvent::ContextUsage {
            used_tokens,
            window_tokens: parsed
                .token_usage
                .model_context_window
                .filter(|window| *window > 0)
                .map(|window| window as u64),
        }],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitsUpdatedParams {
    rate_limits: RateLimitsSnapshot,
}

#[derive(Deserialize)]
struct RateLimitsSnapshot {
    #[serde(default)]
    primary: Option<RateLimitWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitWindow {
    used_percent: f32,
    #[serde(default)]
    resets_at: Option<i64>,
}

fn translate_rate_limits(params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<RateLimitsUpdatedParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    let Some(primary) = parsed.rate_limits.primary else {
        return TranslationOutput::default();
    };
    TranslationOutput {
        events: vec![SessionEvent::RateLimit {
            utilization: primary.used_percent / 100.0,
            resets_at: primary.resets_at,
        }],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ErrorNotificationParams {
    error: TurnErrorPayload,
    #[serde(default)]
    will_retry: bool,
}

fn translate_error_notification(params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<ErrorNotificationParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    if parsed.will_retry {
        return TranslationOutput::default();
    }
    TranslationOutput {
        events: vec![SessionEvent::Error {
            message: parsed.error.message,
        }],
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandApprovalParams {
    item_id: String,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

fn translate_command_approval(id: &RequestId, params: &Value) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<CommandApprovalParams>(params.clone()) else {
        return TranslationOutput {
            auto_responses: vec![rpc_error_response(
                id,
                -32602,
                "invalid command approval params",
            )],
            ..TranslationOutput::default()
        };
    };
    let request_id = id.to_string();
    let title = parsed
        .command
        .clone()
        .unwrap_or_else(|| "Run command".to_string());
    let detail = match (parsed.reason, parsed.cwd) {
        (Some(reason), Some(cwd)) => format!("{reason} ({cwd})"),
        (Some(reason), None) => reason,
        (None, Some(cwd)) => cwd,
        (None, None) => String::new(),
    };
    TranslationOutput {
        events: vec![SessionEvent::PermissionRequested {
            request_id: request_id.clone(),
            call_id: Some(parsed.item_id),
            kind: ToolKind::Command,
            title,
            detail,
        }],
        pending_approval: Some(PendingApproval {
            request_id,
            rpc_id: id.clone(),
        }),
        ..TranslationOutput::default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileChangeApprovalParams {
    item_id: String,
    #[serde(default)]
    grant_root: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

fn translate_file_change_approval(
    id: &RequestId,
    params: &Value,
    permission_mode: PermissionMode,
) -> TranslationOutput {
    if permission_mode == PermissionMode::AcceptEdits {
        return TranslationOutput {
            auto_responses: vec![approval_response(id, ApprovalDecision::Accept)],
            ..TranslationOutput::default()
        };
    }
    let Ok(parsed) = serde_json::from_value::<FileChangeApprovalParams>(params.clone()) else {
        return TranslationOutput {
            auto_responses: vec![rpc_error_response(
                id,
                -32602,
                "invalid file change approval params",
            )],
            ..TranslationOutput::default()
        };
    };
    let request_id = id.to_string();
    let detail = match (parsed.reason, parsed.grant_root) {
        (Some(reason), Some(root)) => format!("{reason} ({root})"),
        (Some(reason), None) => reason,
        (None, Some(root)) => root,
        (None, None) => String::new(),
    };
    TranslationOutput {
        events: vec![SessionEvent::PermissionRequested {
            request_id: request_id.clone(),
            call_id: Some(parsed.item_id),
            kind: ToolKind::FileEdit,
            title: "Apply file changes".to_string(),
            detail,
        }],
        pending_approval: Some(PendingApproval {
            request_id,
            rpc_id: id.clone(),
        }),
        ..TranslationOutput::default()
    }
}

fn summarize_file_paths(changes: &[FileChangeEntry]) -> String {
    match changes {
        [] => "File change".to_string(),
        [single] => single.path.clone(),
        [first, rest @ ..] => format!("{} (+{} more)", first.path, rest.len()),
    }
}

fn format_file_changes(changes: &[FileChangeEntry]) -> String {
    changes
        .iter()
        .map(|entry| {
            if entry.diff.is_empty() {
                entry.path.clone()
            } else {
                format!("{}\n{}", entry.path, entry.diff)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
