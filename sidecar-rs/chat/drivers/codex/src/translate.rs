use serde::Deserialize;
use serde_json::{Value, json};
use chat_session::{
    CompactionTrigger, ErrorClass, PermissionMode, Question, QuestionOption, SessionEvent,
    SubagentInfo, SubagentStatus, TodoItem, TodoStatus, ToolKind, Usage,
};

use crate::protocol::{
    ApprovalDecision, IncomingMessage, RequestId, approval_response, parse_message,
    rpc_error_response,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub request_id: String,
    pub rpc_id: RequestId,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct PendingQuestion {
    pub request_id: String,
    pub rpc_id: RequestId,
    pub questions: Vec<Question>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TranslationOutput {
    pub events: Vec<SessionEvent>,
    pub auto_responses: Vec<Value>,
    pub pending_approval: Option<PendingApproval>,
    pub pending_question: Option<PendingQuestion>,
    pub turn_finished: bool,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct TranslatorState {
    permission_mode: PermissionMode,
    thread_id: Option<String>,
    active_turn_id: Option<String>,
    latest_usage: Option<Usage>,
    session_started_emitted: bool,
    subagents: Vec<SubagentInfo>,
    plan_delta: String,
}

impl TranslatorState {
    pub fn new(permission_mode: PermissionMode) -> Self {
        Self {
            permission_mode,
            thread_id: None,
            active_turn_id: None,
            latest_usage: None,
            session_started_emitted: false,
            subagents: Vec::new(),
            plan_delta: String::new(),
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
                class: None,
                resets_at: None,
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
                class: None,
                resets_at: None,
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
    let child = params["threadId"]
        .as_str()
        .filter(|tid| state.thread_id.as_deref().is_some_and(|main| main != *tid))
        .map(str::to_owned);
    if let Some(ref child_id) = child {
        return translate_child_notification(method, params, child_id, state);
    }
    match method {
        "thread/started" => translate_thread_started(params, state),
        "turn/started" => translate_turn_started(params, state),
        "turn/completed" => translate_turn_completed(params, state),
        "item/started" => translate_main_item_started(params),
        "item/completed" => translate_main_item_completed(params, state),
        "item/agentMessage/delta" => translate_agent_delta(params),
        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
            translate_reasoning_delta(params)
        }
        "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
            translate_tool_output_delta(params)
        }
        "thread/tokenUsage/updated" => translate_token_usage(params, state),
        "account/rateLimits/updated" => translate_rate_limits(params),
        "turn/plan/updated" => translate_plan_updated(params),
        "item/plan/delta" => {
            if let Ok(parsed) = serde_json::from_value::<ItemDeltaParams>(params.clone()) {
                state.plan_delta.push_str(&parsed.delta);
            }
            TranslationOutput::default()
        }
        "model/rerouted" => translate_model_rerouted(params),
        "thread/compacted" => translate_thread_compacted(params),
        "error" => translate_error_notification(params),
        _ => {
            log::debug!("Ignored codex notification: {method}");
            TranslationOutput::default()
        }
    }
}

fn translate_child_notification(
    method: &str,
    params: &Value,
    child_id: &str,
    state: &mut TranslatorState,
) -> TranslationOutput {
    match method {
        "turn/started" => TranslationOutput::default(),
        "turn/completed" => {
            let status_str = params["turn"]["status"].as_str().unwrap_or("");
            let final_status = match status_str {
                "failed" | "interrupted" => SubagentStatus::Failed,
                _ => SubagentStatus::Completed,
            };
            let changed = mark_or_register_subagent(state, child_id, final_status, false);
            if changed {
                TranslationOutput {
                    events: vec![SessionEvent::SubagentsChanged {
                        subagents: state.subagents.clone(),
                    }],
                    ..TranslationOutput::default()
                }
            } else {
                TranslationOutput::default()
            }
        }
        "thread/tokenUsage/updated" => TranslationOutput::default(),
        "item/started"
        | "item/completed"
        | "item/agentMessage/delta"
        | "item/reasoning/textDelta"
        | "item/reasoning/summaryTextDelta"
        | "item/commandExecution/outputDelta"
        | "item/fileChange/outputDelta"
        | "error" => {
            let mut agents_changed = ensure_child_registered(state, child_id);
            let inner = match method {
                "item/started" => translate_item_started(params),
                "item/completed" => {
                    let item_type = params["item"]["type"].as_str().unwrap_or("");
                    if item_type == "userMessage" {
                        translate_child_user_message(params)
                    } else {
                        translate_item_completed(params)
                    }
                }
                "item/agentMessage/delta" => translate_agent_delta(params),
                "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
                    translate_reasoning_delta(params)
                }
                "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                    translate_tool_output_delta(params)
                }
                "error" => translate_error_notification(params),
                _ => TranslationOutput::default(),
            };
            let mut events: Vec<SessionEvent> = inner
                .events
                .into_iter()
                .map(|e| SessionEvent::SubagentEvent {
                    parent_id: child_id.to_owned(),
                    event: Box::new(e),
                })
                .collect();
            for event in &events {
                if let SessionEvent::SubagentEvent { event, .. } = event
                    && let SessionEvent::UserMessage { text, .. } = event.as_ref()
                {
                    agents_changed |= describe_placeholder_subagent(state, child_id, text);
                }
            }
            if agents_changed {
                events.push(SessionEvent::SubagentsChanged {
                    subagents: state.subagents.clone(),
                });
            }
            TranslationOutput {
                events,
                auto_responses: inner.auto_responses,
                pending_approval: inner.pending_approval,
                pending_question: inner.pending_question,
                turn_finished: false,
            }
        }
        _ => TranslationOutput::default(),
    }
}

fn subagent_description(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(80).collect())
}

fn describe_placeholder_subagent(state: &mut TranslatorState, id: &str, text: &str) -> bool {
    let Some(description) = subagent_description(text) else {
        return false;
    };
    match state.subagents.iter_mut().find(|a| a.id == id) {
        Some(agent) if agent.description == "Sub-agent" => {
            agent.description = description;
            true
        }
        _ => false,
    }
}

fn ensure_child_registered(state: &mut TranslatorState, child_id: &str) -> bool {
    if state.subagents.iter().any(|a| a.id == child_id) {
        return false;
    }
    state.subagents.push(SubagentInfo {
        id: child_id.to_owned(),
        description: "Sub-agent".to_owned(),
        status: SubagentStatus::Running,
    });
    true
}

fn mark_or_register_subagent(
    state: &mut TranslatorState,
    id: &str,
    status: SubagentStatus,
    only_from_running: bool,
) -> bool {
    if let Some(agent) = state.subagents.iter_mut().find(|a| a.id == id) {
        if only_from_running && agent.status != SubagentStatus::Running {
            return false;
        }
        if agent.status == status {
            return false;
        }
        agent.status = status;
        return true;
    }
    state.subagents.push(SubagentInfo {
        id: id.to_owned(),
        description: "Sub-agent".to_owned(),
        status,
    });
    true
}

fn translate_child_user_message(params: &Value) -> TranslationOutput {
    let content = &params["item"]["content"];
    let text = content
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter(|part| part["type"].as_str() == Some("text"))
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    TranslationOutput {
        events: vec![SessionEvent::UserMessage {
            text,
            images: vec![],
        }],
        ..TranslationOutput::default()
    }
}

fn translate_main_item_started(params: &Value) -> TranslationOutput {
    let item_type = params["item"]["type"].as_str().unwrap_or("");
    if item_type == "collabAgentToolCall" {
        return translate_collab_item_started(params);
    }
    translate_item_started(params)
}

fn translate_collab_item_started(params: &Value) -> TranslationOutput {
    let item = &params["item"];
    let id = item["id"].as_str().unwrap_or("").to_owned();
    let tool = item["tool"].as_str().unwrap_or("").to_owned();
    let prompt = item["prompt"].clone();
    let receivers = item["receiverThreadIds"].clone();
    TranslationOutput {
        events: vec![SessionEvent::ToolCall {
            call_id: id,
            kind: ToolKind::Other("Agent".into()),
            title: tool,
            input: json!({ "prompt": prompt, "receivers": receivers }),
        }],
        ..TranslationOutput::default()
    }
}

fn translate_main_item_completed(
    params: &Value,
    state: &mut TranslatorState,
) -> TranslationOutput {
    let item_type = params["item"]["type"].as_str().unwrap_or("");
    if item_type == "collabAgentToolCall" {
        return translate_collab_item_completed(params, state);
    }
    if item_type == "plan"
        && params["item"]["text"].as_str().is_some_and(|text| !text.trim().is_empty())
    {
        state.plan_delta.clear();
    }
    translate_item_completed(params)
}

fn translate_collab_item_completed(
    params: &Value,
    state: &mut TranslatorState,
) -> TranslationOutput {
    let item = &params["item"];
    let id = item["id"].as_str().unwrap_or("").to_owned();
    let tool = item["tool"].as_str().unwrap_or("");
    let status_str = item["status"].as_str().unwrap_or("");
    let mut agents_changed = false;
    if tool == "spawnAgent" {
        if let Some(receivers) = item["receiverThreadIds"].as_array() {
            let prompt_first_line = item["prompt"]
                .as_str()
                .and_then(subagent_description)
                .unwrap_or_else(|| "Sub-agent".to_owned());
            for tid in receivers {
                let Some(tid) = tid.as_str() else { continue };
                if let Some(agent) = state.subagents.iter_mut().find(|a| a.id == tid) {
                    if agent.description == "Sub-agent" {
                        agent.description = prompt_first_line.clone();
                        agents_changed = true;
                    }
                    if agent.status != SubagentStatus::Running {
                        agent.status = SubagentStatus::Running;
                        agents_changed = true;
                    }
                } else {
                    state.subagents.push(SubagentInfo {
                        id: tid.to_owned(),
                        description: prompt_first_line.clone(),
                        status: SubagentStatus::Running,
                    });
                    agents_changed = true;
                }
            }
        }
    }
    if let Some(agents_states) = item["agentsStates"].as_object() {
        for (tid, agent_state) in agents_states {
            let final_status = match agent_state["status"].as_str().unwrap_or("") {
                "errored" | "notFound" | "interrupted" => Some(SubagentStatus::Failed),
                "completed" | "shutdown" => Some(SubagentStatus::Completed),
                _ => None,
            };
            if let Some(final_status) = final_status {
                let changed = mark_or_register_subagent(state, tid, final_status, true);
                if changed {
                    agents_changed = true;
                }
            }
        }
    }
    let output = item["agentsStates"]
        .as_object()
        .map(|states| {
            states
                .values()
                .filter_map(|s| s["message"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let is_error = status_str == "failed";
    let mut events = Vec::new();
    if agents_changed {
        events.push(SessionEvent::SubagentsChanged {
            subagents: state.subagents.clone(),
        });
    }
    events.push(SessionEvent::ToolResult {
        call_id: id,
        output,
        is_error,
    });
    TranslationOutput {
        events,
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
        "item/commandExecution/requestApproval" => translate_command_approval(id, params),
        "item/fileChange/requestApproval" => {
            translate_file_change_approval(id, params, state.permission_mode)
        }
        "item/tool/requestUserInput" => translate_user_input_request(id, params),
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

fn translate_user_input_request(id: &RequestId, params: &Value) -> TranslationOutput {
    let invalid = || TranslationOutput {
        auto_responses: vec![rpc_error_response(
            id,
            -32602,
            "invalid user input params",
        )],
        ..TranslationOutput::default()
    };
    let Some(entries) = params["questions"].as_array() else {
        return invalid();
    };
    let questions: Vec<Question> = entries
        .iter()
        .filter_map(|entry| {
            Some(Question {
                id: entry["id"].as_str().map(str::to_owned),
                question: entry["question"].as_str()?.to_owned(),
                header: entry["header"].as_str().unwrap_or("").to_owned(),
                options: entry["options"]
                    .as_array()
                    .map(|options| {
                        options
                            .iter()
                            .filter_map(|option| {
                                Some(QuestionOption {
                                    label: option["label"].as_str()?.to_owned(),
                                    description: option["description"]
                                        .as_str()
                                        .map(str::to_owned),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                multi_select: false,
            })
        })
        .collect();
    if questions.is_empty() {
        return invalid();
    }
    TranslationOutput {
        events: vec![SessionEvent::QuestionRequested {
            request_id: id.to_string(),
            questions: questions.clone(),
        }],
        pending_question: Some(PendingQuestion {
            request_id: id.to_string(),
            rpc_id: id.clone(),
            questions,
        }),
        ..TranslationOutput::default()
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
    #[serde(default)]
    resets_at: Option<i64>,
}

fn classify_turn_error(message: &str) -> ErrorClass {
    let lower = message.to_lowercase();
    if lower.contains("usage limit")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("429")
    {
        ErrorClass::UsageLimit
    } else if lower.contains("context length")
        || lower.contains("prompt is too long")
        || lower.contains("too many tokens")
    {
        ErrorClass::PromptTooLong
    } else if lower.contains("unauthorized")
        || lower.contains("authentication")
        || lower.contains("api key")
        || lower.contains("401")
    {
        ErrorClass::Auth
    } else {
        ErrorClass::ProviderError
    }
}

fn translate_turn_started(params: &Value, state: &mut TranslatorState) -> TranslationOutput {
    let Ok(parsed) = serde_json::from_value::<TurnNotificationParams>(params.clone()) else {
        return TranslationOutput::default();
    };
    state.active_turn_id = Some(parsed.turn.id);
    state.latest_usage = None;
    state.plan_delta.clear();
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
    if parsed.turn.status.as_str() != "interrupted" && !state.plan_delta.trim().is_empty() {
        events.push(SessionEvent::ProposedPlan {
            text: std::mem::take(&mut state.plan_delta),
        });
    }
    match parsed.turn.status.as_str() {
        "interrupted" => events.push(SessionEvent::TurnInterrupted),
        "failed" => {
            if let Some(error) = parsed.turn.error {
                let class = classify_turn_error(&error.message);
                events.push(SessionEvent::Error {
                    message: error.message,
                    class: Some(class),
                    resets_at: error.resets_at,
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
    #[serde(default)]
    diff: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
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

fn item_id(item: &Value) -> String {
    item["id"].as_str().unwrap_or("").to_owned()
}

fn image_path(item: &Value) -> String {
    item["path"]
        .as_str()
        .or_else(|| item["file_path"].as_str())
        .or_else(|| item["filePath"].as_str())
        .unwrap_or("")
        .to_owned()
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
        "mcpToolCall" => {
            let item = &envelope.item;
            let server = item["server"].as_str().unwrap_or("");
            let tool = item["tool"].as_str().unwrap_or("");
            let title = match (server.is_empty(), tool.is_empty()) {
                (false, false) => format!("{server}/{tool}"),
                (false, true) => server.to_owned(),
                (true, false) => tool.to_owned(),
                (true, true) => "MCP tool".to_owned(),
            };
            SessionEvent::ToolCall {
                call_id: item_id(item),
                kind: ToolKind::Mcp {
                    server: server.to_owned(),
                    tool: tool.to_owned(),
                },
                title,
                input: json!({
                    "server": server,
                    "tool": tool,
                    "arguments": item.get("arguments").cloned().unwrap_or(Value::Null),
                }),
            }
        }
        "webSearch" => {
            let item = &envelope.item;
            let query = item["query"]
                .as_str()
                .or_else(|| item["input"].as_str())
                .unwrap_or("");
            SessionEvent::ToolCall {
                call_id: item_id(item),
                kind: ToolKind::Web,
                title: query.to_owned(),
                input: json!({ "query": query }),
            }
        }
        "dynamicToolCall" => {
            let item = &envelope.item;
            let name = item["tool"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .unwrap_or("");
            SessionEvent::ToolCall {
                call_id: item_id(item),
                kind: ToolKind::Other(name.to_owned()),
                title: name.to_owned(),
                input: item.get("arguments").cloned().unwrap_or(Value::Null),
            }
        }
        "imageView" | "imageGeneration" => {
            let item = &envelope.item;
            let path = image_path(item);
            SessionEvent::ToolCall {
                call_id: item_id(item),
                kind: ToolKind::Image,
                title: path.clone(),
                input: json!({ "path": path }),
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
        "mcpToolCall" => {
            let item = &envelope.item;
            let output = item["result"]
                .as_str()
                .or_else(|| item["error"]["message"].as_str())
                .unwrap_or("");
            let is_error =
                matches!(item["status"].as_str(), Some("failed")) || item.get("error").is_some();
            SessionEvent::ToolResult {
                call_id: item_id(item),
                output: output.to_owned(),
                is_error,
            }
        }
        "webSearch" => {
            let item = &envelope.item;
            let output = item["result"]
                .as_str()
                .or_else(|| item["results"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| web_search_results_text(&item["results"]));
            SessionEvent::ToolResult {
                call_id: item_id(item),
                output,
                is_error: matches!(item["status"].as_str(), Some("failed")),
            }
        }
        "dynamicToolCall" => {
            let item = &envelope.item;
            let output = item["result"]
                .as_str()
                .or_else(|| item["output"].as_str())
                .unwrap_or("");
            SessionEvent::ToolResult {
                call_id: item_id(item),
                output: output.to_owned(),
                is_error: matches!(item["status"].as_str(), Some("failed")),
            }
        }
        "imageView" | "imageGeneration" => {
            let item = &envelope.item;
            SessionEvent::ToolResult {
                call_id: item_id(item),
                output: image_path(item),
                is_error: matches!(item["status"].as_str(), Some("failed")),
            }
        }
        "contextCompaction" => {
            let item = &envelope.item;
            let pre_tokens = item["preTokens"]
                .as_u64()
                .or_else(|| item["pre_tokens"].as_u64());
            SessionEvent::Compacted {
                trigger: None,
                pre_tokens,
            }
        }
        "plan" => {
            let text = envelope.item["text"].as_str().unwrap_or("");
            if text.trim().is_empty() {
                return TranslationOutput::default();
            }
            SessionEvent::ProposedPlan {
                text: text.to_owned(),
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
            seven_day: None,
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
    let class = classify_turn_error(&parsed.error.message);
    TranslationOutput {
        events: vec![SessionEvent::Error {
            message: parsed.error.message,
            class: Some(class),
            resets_at: parsed.error.resets_at,
        }],
        ..TranslationOutput::default()
    }
}

fn plan_step_status(status: Option<&str>) -> TodoStatus {
    match status {
        Some("completed") => TodoStatus::Completed,
        Some("inProgress") | Some("in_progress") => TodoStatus::InProgress,
        _ => TodoStatus::Pending,
    }
}

fn web_search_results_text(results: &Value) -> String {
    let Some(results) = results.as_array() else {
        return String::new();
    };
    results
        .iter()
        .filter_map(|entry| {
            let title = entry["title"].as_str().filter(|title| !title.is_empty());
            let url = entry["url"].as_str().filter(|url| !url.is_empty());
            match (title, url) {
                (Some(title), Some(url)) => Some(format!("{title}\n{url}")),
                (Some(only), None) | (None, Some(only)) => Some(only.to_owned()),
                (None, None) => None,
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn translate_plan_updated(params: &Value) -> TranslationOutput {
    let entries = params["plan"]
        .as_array()
        .or_else(|| params["plan"]["steps"].as_array())
        .or_else(|| params["plan"]["entries"].as_array())
        .or_else(|| params["steps"].as_array());
    let Some(entries) = entries else {
        return TranslationOutput::default();
    };
    let items: Vec<TodoItem> = entries
        .iter()
        .filter_map(|entry| {
            let text = entry["step"]
                .as_str()
                .or_else(|| entry["content"].as_str())
                .or_else(|| entry["text"].as_str())?;
            Some(TodoItem {
                text: text.to_owned(),
                status: plan_step_status(entry["status"].as_str()),
            })
        })
        .collect();
    if items.is_empty() {
        return TranslationOutput::default();
    }
    TranslationOutput {
        events: vec![SessionEvent::TodoList { items }],
        ..TranslationOutput::default()
    }
}

fn translate_model_rerouted(params: &Value) -> TranslationOutput {
    let model = params["model"]
        .as_str()
        .or_else(|| params["toModel"].as_str())
        .or_else(|| params["to_model"].as_str());
    let text = match model {
        Some(model) => format!("Model rerouted to {model}"),
        None => "Model rerouted".to_owned(),
    };
    TranslationOutput {
        events: vec![SessionEvent::Notice { text }],
        ..TranslationOutput::default()
    }
}

fn translate_thread_compacted(params: &Value) -> TranslationOutput {
    let trigger = match params["trigger"].as_str() {
        Some("manual") => Some(CompactionTrigger::Manual),
        Some("auto") => Some(CompactionTrigger::Auto),
        _ => None,
    };
    let pre_tokens = params["preTokens"]
        .as_u64()
        .or_else(|| params["pre_tokens"].as_u64());
    TranslationOutput {
        events: vec![SessionEvent::Compacted { trigger, pre_tokens }],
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

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(state: &mut TranslatorState, lines: &[&str]) -> Vec<SessionEvent> {
        lines
            .iter()
            .flat_map(|line| translate_line(line, state).events)
            .collect()
    }

    fn make_state() -> TranslatorState {
        let mut state = TranslatorState::new(PermissionMode::Ask);
        translate_line(
            r#"{"jsonrpc":"2.0","method":"thread/started","params":{"thread":{"id":"M","model":"codex-mini"}}}"#,
            &mut state,
        );
        state
    }

    #[test]
    fn child_turn_started_emits_nothing() {
        let mut state = make_state();
        let out = translate_line(
            r#"{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"C","turn":{"id":"t1","status":"inProgress"}}}"#,
            &mut state,
        );
        assert!(out.events.is_empty());
        assert!(!out.turn_finished);
        assert!(state.active_turn_id.is_none());
    }

    #[test]
    fn child_turn_completed_does_not_set_turn_finished() {
        let mut state = make_state();
        feed(
            &mut state,
            &[r#"{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"C","turn":{"id":"t1","status":"inProgress"}}}"#],
        );
        let out = translate_line(
            r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"C","turn":{"id":"t1","status":"completed"}}}"#,
            &mut state,
        );
        assert!(!out.turn_finished);
        assert!(out.events.iter().all(|e| !matches!(e, SessionEvent::TurnCompleted { .. })));
        assert!(out.events.iter().any(|e| matches!(
            e,
            SessionEvent::SubagentsChanged { subagents }
            if subagents.iter().any(|a| a.id == "C" && a.status == SubagentStatus::Completed)
        )));
    }

    #[test]
    fn child_events_wrapped_and_user_message_translated() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"threadId":"C","item":{"type":"userMessage","id":"u1","content":[{"type":"text","text":"Run the shell command: echo PONG"}]}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"threadId":"C","item":{"type":"agentMessage","id":"a1","text":"PONG"}}}"#,
            ],
        );
        assert!(events.iter().all(|e| matches!(
            e,
            SessionEvent::SubagentEvent { parent_id, .. } if parent_id == "C"
        ) || matches!(e, SessionEvent::SubagentsChanged { .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::SubagentEvent { event, .. }
            if matches!(event.as_ref(), SessionEvent::UserMessage { text, .. } if text == "Run the shell command: echo PONG")
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::SubagentEvent { event, .. }
            if matches!(event.as_ref(), SessionEvent::AssistantMessage { .. })
        )));
    }

    #[test]
    fn spawn_agent_emits_subagents_changed_and_tool_call_result() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"item/started","params":{"item":{"type":"collabAgentToolCall","id":"exec-1","tool":"spawnAgent","status":"inProgress","senderThreadId":"M","receiverThreadIds":[],"prompt":"Run the shell command: echo PONG","agentsStates":{}}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"type":"collabAgentToolCall","id":"exec-1","tool":"spawnAgent","status":"completed","senderThreadId":"M","receiverThreadIds":["C"],"prompt":"Run the shell command: echo PONG","agentsStates":{"C":{"status":"pendingInit","message":null}}}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolCall { kind: ToolKind::Other(k), title, .. }
            if k == "Agent" && title == "spawnAgent"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::SubagentsChanged { subagents }
            if subagents.iter().any(|a| a.id == "C" && a.status == SubagentStatus::Running && a.description == "Run the shell command: echo PONG")
        )));
        assert!(events.iter().any(|e| matches!(e, SessionEvent::ToolResult { call_id, .. } if call_id == "exec-1")));
    }

    #[test]
    fn main_turn_completed_still_yields_turn_completed() {
        let mut state = make_state();
        feed(
            &mut state,
            &[r#"{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"M","turn":{"id":"t1","status":"inProgress"}}}"#],
        );
        let out = translate_line(
            r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"M","turn":{"id":"t1","status":"completed"}}}"#,
            &mut state,
        );
        assert!(out.turn_finished);
        assert!(out.events.iter().any(|e| matches!(e, SessionEvent::TurnCompleted { .. })));
    }

    #[test]
    fn child_unregistered_auto_registers_on_first_event() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[r#"{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"NEW","itemId":"a1","delta":"hi"}}"#],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::SubagentsChanged { subagents }
            if subagents.iter().any(|a| a.id == "NEW" && a.status == SubagentStatus::Running)
        )));
    }

    #[test]
    fn child_prompt_names_a_subagent_spawned_without_collab_item() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[r#"{"jsonrpc":"2.0","method":"item/completed","params":{"threadId":"NEW","item":{"type":"userMessage","id":"u1","content":[{"type":"text","text":"\nRodar o comando echo PONG\nsegunda linha"}]}}}"#],
        );
        let last = events.iter().rev().find_map(|e| match e {
            SessionEvent::SubagentsChanged { subagents } => Some(subagents),
            _ => None,
        });
        assert_eq!(last.unwrap()[0].description, "Rodar o comando echo PONG");
    }

    #[test]
    fn mcp_tool_call_items_become_tool_call_and_result() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"item/started","params":{"item":{"type":"mcpToolCall","id":"mcp-1","server":"github","tool":"search_code","arguments":{"q":"panorama"}}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"type":"mcpToolCall","id":"mcp-1","server":"github","tool":"search_code","status":"completed","result":"3 matches"}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolCall {
                kind: ToolKind::Mcp { server, tool },
                title,
                input,
                ..
            } if server == "github"
                && tool == "search_code"
                && title == "github/search_code"
                && input["arguments"]["q"].as_str() == Some("panorama")
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolResult {
                call_id,
                output,
                is_error: false,
                ..
            } if call_id == "mcp-1" && output == "3 matches"
        )));
    }

    #[test]
    fn web_search_and_dynamic_tool_and_image_items_become_tool_calls() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"item/started","params":{"item":{"type":"webSearch","id":"web-1","query":"rust async tokio"}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/started","params":{"item":{"type":"dynamicToolCall","id":"dyn-1","tool":"render_chart","arguments":{}}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/started","params":{"item":{"type":"imageView","id":"img-1","path":"C:/tmp/out.png"}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolCall {
                kind: ToolKind::Web,
                title,
                ..
            } if title == "rust async tokio"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolCall {
                call_id,
                kind: ToolKind::Other(name),
                ..
            } if call_id == "dyn-1" && name == "render_chart"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolCall {
                call_id,
                kind: ToolKind::Image,
                title,
                ..
            } if call_id == "img-1" && title == "C:/tmp/out.png"
        )));
    }

    #[test]
    fn context_compaction_and_plan_items_become_compacted_and_proposed_plan() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"type":"contextCompaction","id":"cc-1","preTokens":150000}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"type":"plan","id":"plan-1","text":"1. read\n2. write"}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Compacted {
                trigger: None,
                pre_tokens: Some(150000),
            }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ProposedPlan { text } if text == "1. read\n2. write"
        )));
    }

    #[test]
    fn plan_deltas_emit_proposed_plan_on_turn_completion() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"turn/started","params":{"turn":{"id":"t1","status":"inProgress"}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/plan/delta","params":{"itemId":"plan-1","delta":"hello "}}"#,
                r#"{"jsonrpc":"2.0","method":"item/plan/delta","params":{"itemId":"plan-1","delta":"world"}}"#,
                r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ProposedPlan { text } if text == "hello world"
        )));
    }

    #[test]
    fn plan_item_completion_suppresses_the_accumulated_delta_plan() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"turn/started","params":{"turn":{"id":"t1","status":"inProgress"}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/plan/delta","params":{"itemId":"plan-1","delta":"partial "}}"#,
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"type":"plan","id":"plan-1","text":"full plan"}}}"#,
                r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}"#,
            ],
        );
        let plans: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::ProposedPlan { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(plans, vec!["full plan"]);
    }

    #[test]
    fn plan_updated_notification_becomes_todo_list() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[r#"{"jsonrpc":"2.0","method":"turn/plan/updated","params":{"turnId":"t1","plan":{"steps":[{"step":"read the file","status":"completed"},{"step":"write tests","status":"inProgress"},{"step":"run cargo","status":"pending"}]}}}"#],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::TodoList { items } if items.len() == 3
                && items[0].text == "read the file"
                && items[0].status == TodoStatus::Completed
                && items[1].status == TodoStatus::InProgress
                && items[2].status == TodoStatus::Pending
        )));
    }

    #[test]
    fn model_rerouted_and_thread_compacted_notifications_are_not_ignored() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"model/rerouted","params":{"model":"gpt-6.2-astra"}}"#,
                r#"{"jsonrpc":"2.0","method":"thread/compacted","params":{"preTokens":90000,"trigger":"auto"}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Notice { text } if text == "Model rerouted to gpt-6.2-astra"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Compacted {
                trigger: Some(CompactionTrigger::Auto),
                pre_tokens: Some(90000),
            }
        )));
    }

    #[test]
    fn failed_turns_classify_usage_prompt_and_auth_errors() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t1","status":"failed","error":{"message":"429 usage limit reached","resets_at":1700000000}}}}"#,
                r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t2","status":"failed","error":{"message":"Prompt is too long"}}}}"#,
                r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t3","status":"failed","error":{"message":"Invalid API key"}}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Error {
                class: Some(ErrorClass::UsageLimit),
                resets_at: Some(1700000000),
                ..
            }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Error {
                class: Some(ErrorClass::PromptTooLong),
                ..
            }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::Error {
                class: Some(ErrorClass::Auth),
                ..
            }
        )));
    }

    #[test]
    fn file_change_items_carry_diffs_and_tolerate_missing_kind() {
        let mut state = make_state();
        let events = feed(
            &mut state,
            &[
                r#"{"jsonrpc":"2.0","method":"item/started","params":{"item":{"type":"fileChange","id":"fc-1","changes":[{"path":"src/main.rs","kind":"update","diff":"@@ -1 +1 @@\n-old\n+new"},{"path":"README.md"}],"status":"inProgress"}}}"#,
                r#"{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"type":"fileChange","id":"fc-1","changes":[{"path":"src/main.rs","kind":"update","diff":"@@ -1 +1 @@\n-old\n+new"}],"status":"completed"}}}"#,
            ],
        );
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolCall {
                call_id,
                kind: ToolKind::FileEdit,
                title,
                input,
                ..
            } if call_id == "fc-1"
                && title == "src/main.rs (+1 more)"
                && input["changes"][0]["diff"].as_str() == Some("@@ -1 +1 @@\n-old\n+new")
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            SessionEvent::ToolResult {
                call_id,
                output,
                is_error: false,
                ..
            } if call_id == "fc-1"
                && output.contains("@@ -1 +1 @@\n-old\n+new")
                && output.contains("src/main.rs")
        )));
    }
}
