use std::collections::{HashMap, HashSet};
use chat_session::serde::{Deserialize, Serialize};
use serde_json::Value;
use chat_session::{
    CompactionTrigger, ErrorClass, Question, QuestionOption, RateLimitWindow, SessionEvent,
    ShellInfo, ShellStatus, SlashCommandInfo, SubagentInfo, SubagentStatus, TodoItem, TodoStatus,
    ToolKind, Usage,
};

#[derive(Default, Serialize, Deserialize)]
#[serde(crate = "chat_session::serde", default)]
pub struct Translator {
    message_id: String,
    subagents: Vec<SubagentInfo>,
    shells: Vec<ShellInfo>,
    last_call: Option<CallContext>,
    agent_task_map: HashMap<String, String>,
    background_agents: HashSet<String>,
    announced: bool,
    hook_phase: Option<String>,
}

const TURN_BLOCKING_HOOKS: [&str; 3] = ["SessionStart", "UserPromptSubmit", "Stop"];

#[derive(Serialize, Deserialize)]
#[serde(crate = "chat_session::serde")]
struct CallContext {
    used_tokens: u64,
    model: Option<String>,
}

fn context_tokens(usage: &Value) -> u64 {
    ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"]
        .iter()
        .map(|key| usage[*key].as_u64().unwrap_or(0))
        .sum()
}

fn context_window(model_usage: &Value, model: Option<&str>) -> Option<u64> {
    let models = model_usage.as_object()?;
    model
        .and_then(|name| models.get(name))
        .and_then(|entry| entry["contextWindow"].as_u64())
        .or_else(|| models.values().filter_map(|entry| entry["contextWindow"].as_u64()).max())
}

fn task_status(status: &str) -> Option<ShellStatus> {
    match status {
        "completed" => Some(ShellStatus::Completed),
        "failed" => Some(ShellStatus::Failed),
        "killed" => Some(ShellStatus::Killed),
        _ => None,
    }
}

fn agent_status(status: &str) -> Option<SubagentStatus> {
    match status {
        "completed" => Some(SubagentStatus::Completed),
        "failed" | "killed" => Some(SubagentStatus::Failed),
        _ => None,
    }
}

fn parse_background_output(text: &str) -> Option<(&str, &str)> {
    let id_prefix = "with ID: ";
    let path_prefix = "Output is being written to: ";
    let id_start = text.find(id_prefix)? + id_prefix.len();
    let id_end = text[id_start..].find('.')? + id_start;
    let task_id = &text[id_start..id_end];
    let path_start = text.find(path_prefix)? + path_prefix.len();
    let path_end = text[path_start..].find(". ").map(|i| i + path_start).unwrap_or(text.len());
    let output_file = &text[path_start..path_end];
    if task_id.is_empty() || output_file.is_empty() {
        return None;
    }
    Some((task_id, output_file))
}

fn slash_command(entry: &Value) -> Option<SlashCommandInfo> {
    let name = match entry {
        Value::String(text) => text.clone(),
        Value::Object(_) => entry["name"].as_str()?.to_string(),
        _ => return None,
    };
    let name = name.strip_prefix('/').unwrap_or(&name).to_string();
    let name = format!("/{name}");
    Some(SlashCommandInfo {
        name,
        description: entry["description"].as_str().map(str::to_owned),
        argument_hint: entry["input"]["hint"]
            .as_str()
            .or_else(|| entry["argumentHint"].as_str())
            .map(str::to_owned),
    })
}

fn string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        _ => value.to_string(),
    }
}

fn kind(name: &str) -> ToolKind {
    if let Some(rest) = name.strip_prefix("mcp__")
        && let Some((server, tool)) = rest.split_once("__")
        && !server.is_empty()
        && !tool.is_empty()
    {
        return ToolKind::Mcp {
            server: server.to_owned(),
            tool: tool.to_owned(),
        };
    }
    match name {
        "Bash" => ToolKind::Command,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => ToolKind::FileEdit,
        "Read" => ToolKind::FileRead,
        "Grep" | "Glob" => ToolKind::Search,
        "WebFetch" | "WebSearch" => ToolKind::Web,
        _ => ToolKind::Other(name.to_owned()),
    }
}

fn tool_result_output(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .map(|block| match block["type"].as_str().unwrap_or("") {
                "image" => "[image]".to_string(),
                other => block["text"]
                    .as_str()
                    .or_else(|| block["content"].as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("[{other}]")),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => string(other),
    }
}

fn todo_item(entry: &Value) -> Option<TodoItem> {
    Some(TodoItem {
        text: entry["content"].as_str()?.to_owned(),
        status: match entry["status"].as_str() {
            Some("completed") => TodoStatus::Completed,
            Some("in_progress") => TodoStatus::InProgress,
            _ => TodoStatus::Pending,
        },
    })
}

fn question_items(request: &Value) -> Vec<Question> {
    request["input"]["questions"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    Some(Question {
                        id: None,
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
                        multi_select: entry["multiSelect"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn rate_limit_window(entry: &Value) -> Option<RateLimitWindow> {
    entry.as_object()?;
    Some(RateLimitWindow {
        utilization: entry["utilization"].as_f64().unwrap_or(0.0) as f32,
        resets_at: entry["resetsAt"].as_i64(),
    })
}

fn compaction_trigger(value: &Value) -> Option<CompactionTrigger> {
    match value["trigger"].as_str() {
        Some("manual") => Some(CompactionTrigger::Manual),
        Some("auto") => Some(CompactionTrigger::Auto),
        _ => None,
    }
}

fn classify_error(value: &Value, message: &str) -> (ErrorClass, Option<i64>) {
    let status = value["api_error_status"].as_i64().unwrap_or(0);
    let lower = message.to_lowercase();
    if status == 429 || lower.contains("usage limit") || lower.contains("rate limit") {
        return (ErrorClass::UsageLimit, value["resets_at"].as_i64());
    }
    if status == 401 || lower.contains("authentication") {
        return (ErrorClass::Auth, None);
    }
    if lower.contains("prompt is too long") || lower.contains("prompt_too_long") {
        return (ErrorClass::PromptTooLong, None);
    }
    (ErrorClass::ProviderError, None)
}

impl Translator {
    #[cfg(test)]
    pub fn translate(&mut self, line: &str) -> Vec<SessionEvent> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        let value: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                return vec![SessionEvent::Error {
                    message: format!("Invalid Claude output: {error}"),
                    class: None,
                    resets_at: None,
                }];
            }
        };
        self.translate_value(&value)
    }

    pub(crate) fn translate_value(&mut self, value: &Value) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        let mut agents_changed = false;
        let mut shells_changed = false;
        match value["type"].as_str().unwrap_or("") {
            "system" if value["subtype"] == "hook_started" => {
                let hook = value["hook_event"].as_str().unwrap_or("");
                if TURN_BLOCKING_HOOKS.contains(&hook) && self.hook_phase.as_deref() != Some(hook) {
                    self.hook_phase = Some(hook.to_owned());
                    events.push(SessionEvent::HookPhase { hook: self.hook_phase.clone() });
                }
            }
            "system" if value["subtype"] == "init" => {
                events.extend(self.end_hook_phase());
                events.push(SessionEvent::SessionStarted {
                    provider_session_id: string(&value["session_id"]),
                    model: value["model"].as_str().map(str::to_owned),
                });
                let commands: Vec<SlashCommandInfo> = value["slash_commands"]
                    .as_array()
                    .map(|entries| entries.iter().filter_map(slash_command).collect())
                    .unwrap_or_default();
                if !commands.is_empty() {
                    events.push(SessionEvent::CommandsAvailable { commands });
                }
                if !self.announced {
                    self.announced = true;
                    agents_changed = true;
                    shells_changed = true;
                }
            }
            "conversation_reset" => events.push(SessionEvent::SessionStarted {
                provider_session_id: string(&value["new_conversation_id"]),
                model: None,
            }),
            "system" if value["subtype"] == "compact_boundary" => {
                let meta = &value["compact_metadata"];
                let trigger = compaction_trigger(if meta.is_object() { meta } else { &value });
                let pre_tokens = meta["pre_tokens"]
                    .as_u64()
                    .or_else(|| meta["preTokens"].as_u64())
                    .or_else(|| value["pre_tokens"].as_u64());
                events.push(SessionEvent::Compacted { trigger, pre_tokens });
            }
            "system"
                if value["subtype"] == "status" && value["status"] == "compacting" =>
            {
                events.push(SessionEvent::CompactionStarted {
                    trigger: CompactionTrigger::Auto,
                });
            }
            "system" if value["subtype"] == "permission_denied" => {
                events.push(SessionEvent::ToolResult {
                    call_id: string(&value["tool_use_id"]),
                    output: string(&value["message"]),
                    is_error: true,
                })
            }
            "system" if value["subtype"] == "background_tasks_changed" => {
                let (sc, ac) = self.apply_snapshot(value);
                shells_changed |= sc;
                agents_changed |= ac;
            }
            "system"
                if matches!(
                    value["subtype"].as_str(),
                    Some("task_started") | Some("task_updated") | Some("task_notification")
                ) =>
            {
                let (sc, ac) = self.apply_task_update(value);
                shells_changed |= sc;
                agents_changed |= ac;
            }
            "stream_event" => {
                if !value["parent_tool_use_id"].is_null() {
                    return events;
                }
                let event = &value["event"];
                if event["type"] == "message_start" {
                    events.extend(self.end_hook_phase());
                    self.message_id = string(&event["message"]["id"]);
                    events.extend(self.record_call(&event["message"]));
                }
                let delta = &event["delta"];
                match delta["type"].as_str() {
                    Some("text_delta") => events.push(SessionEvent::AssistantTextDelta {
                        message_id: self.message_id.clone(),
                        text: string(&delta["text"]),
                    }),
                    Some("thinking_delta") => events.push(SessionEvent::Reasoning {
                        message_id: self.message_id.clone(),
                        text: delta["thinking"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                        tokens: delta["estimated_tokens"].as_u64(),
                    }),
                    _ => log::debug!("Ignored Claude stream event: {event}"),
                }
            }
            "assistant" => {
                let parent = value["parent_tool_use_id"].as_str().map(str::to_owned);
                let message = &value["message"];
                if parent.is_none() {
                    events.extend(self.record_call(message));
                }
                let id = message["id"].as_str().unwrap_or(&self.message_id);
                let mut frame_events: Vec<SessionEvent> = Vec::new();
                if let Some(blocks) = message["content"].as_array() {
                    for block in blocks {
                        match block["type"].as_str() {
                            Some("text") => frame_events.push(SessionEvent::AssistantMessage {
                                message_id: id.to_owned(),
                                text: string(&block["text"]),
                            }),
                            Some("tool_use") => {
                                let name = block["name"].as_str().unwrap_or("");
                                if matches!(name, "Task" | "Agent") {
                                    let description = block["input"]["description"]
                                        .as_str()
                                        .or_else(|| block["input"]["subagent_type"].as_str())
                                        .unwrap_or(name);
                                    self.subagents.push(SubagentInfo {
                                        id: string(&block["id"]),
                                        description: description.to_string(),
                                        status: SubagentStatus::Running,
                                    });
                                    agents_changed = true;
                                }
                                if name == "KillShell" {
                                    let bash_id = block["input"]["bash_id"]
                                        .as_str()
                                        .or_else(|| block["input"]["shell_id"].as_str())
                                        .unwrap_or("");
                                    if let Some(shell) = self
                                        .shells
                                        .iter_mut()
                                        .find(|shell| shell.id == bash_id && shell.status == ShellStatus::Running)
                                    {
                                        shell.status = ShellStatus::Killed;
                                        shells_changed = true;
                                    }
                                }
                                frame_events.push(SessionEvent::ToolCall {
                                    call_id: string(&block["id"]),
                                    kind: kind(name),
                                    title: name.to_owned(),
                                    input: block["input"].clone(),
                                });
                                if name == "TodoWrite" {
                                    let items: Vec<TodoItem> = block["input"]["todos"]
                                        .as_array()
                                        .map(|entries| entries.iter().filter_map(todo_item).collect())
                                        .unwrap_or_default();
                                    if !items.is_empty() {
                                        frame_events.push(SessionEvent::TodoList { items });
                                    }
                                }
                                if name == "ExitPlanMode" {
                                    if let Some(plan) =
                                        block["input"]["plan"].as_str().filter(|plan| !plan.is_empty())
                                    {
                                        frame_events.push(SessionEvent::ProposedPlan {
                                            text: plan.to_owned(),
                                        });
                                    }
                                }
                            }
                            _ => log::debug!("Ignored Claude assistant block: {block}"),
                        }
                    }
                }
                if let Some(pid) = parent {
                    for e in frame_events {
                        events.push(SessionEvent::SubagentEvent { parent_id: pid.clone(), event: Box::new(e) });
                    }
                } else {
                    events.extend(frame_events);
                }
            }
            "user" => {
                let parent = value["parent_tool_use_id"].as_str().map(str::to_owned);
                let mut frame_events: Vec<SessionEvent> = Vec::new();
                if let Some(blocks) = value["message"]["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "tool_result" {
                            let is_error = block["is_error"].as_bool().unwrap_or(false);
                            let tool_id = block["tool_use_id"].as_str().unwrap_or("");
                            let is_background = self.background_agents.contains(tool_id);
                            if !is_background {
                                if let Some(agent) = self
                                    .subagents
                                    .iter_mut()
                                    .find(|agent| {
                                        agent.id == tool_id
                                            && agent.status == SubagentStatus::Running
                                    })
                                {
                                    agent.status = if is_error {
                                        SubagentStatus::Failed
                                    } else {
                                        SubagentStatus::Completed
                                    };
                                    agents_changed = true;
                                }
                            }
                            if let Some(content_text) = block["content"].as_str() {
                                if let Some((task_id, output_file)) = parse_background_output(content_text) {
                                    if let Some(shell) = self.shells.iter_mut().find(|s| s.id == task_id) {
                                        shell.output_file = Some(output_file.to_string());
                                        shells_changed = true;
                                    }
                                }
                            }
                            frame_events.push(SessionEvent::ToolResult {
                                call_id: string(&block["tool_use_id"]),
                                output: tool_result_output(&block["content"]),
                                is_error,
                            });
                        } else if block["type"] == "text"
                            && block["text"] == "[Request interrupted by user]"
                        {
                            frame_events.push(SessionEvent::TurnInterrupted);
                        } else if block["type"] == "text" && parent.is_some() {
                            frame_events.push(SessionEvent::UserMessage {
                                text: string(&block["text"]),
                                images: Vec::new(),
                            });
                        }
                    }
                } else if let (Some(text), Some(_)) = (value["message"]["content"].as_str(), &parent) {
                    frame_events.push(SessionEvent::UserMessage {
                        text: text.to_owned(),
                        images: Vec::new(),
                    });
                }
                if let Some(pid) = parent {
                    for e in frame_events {
                        events.push(SessionEvent::SubagentEvent { parent_id: pid.clone(), event: Box::new(e) });
                    }
                } else {
                    events.extend(frame_events);
                }
            }
            "control_request" if value["request"]["subtype"] == "can_use_tool" => {
                let request = &value["request"];
                let name = request["tool_name"].as_str().unwrap_or("");
                let questions =
                    if name == "AskUserQuestion" { question_items(request) } else { Vec::new() };
                if !questions.is_empty() {
                    events.push(SessionEvent::QuestionRequested {
                        request_id: string(&value["request_id"]),
                        questions,
                    });
                } else {
                    events.push(SessionEvent::PermissionRequested {
                        request_id: string(&value["request_id"]),
                        call_id: request["tool_use_id"].as_str().map(str::to_owned),
                        kind: kind(name),
                        title: name.to_owned(),
                        detail: string(&request["input"]),
                    });
                }
            }
            "prompt_suggestion" => {
                let text = string(&value["suggestion"]);
                if !text.trim().is_empty() {
                    events.push(SessionEvent::PromptSuggestion { text });
                }
            }
            "rate_limit_event" => {
                let info = &value["rate_limit_info"];
                let window = info["unifiedWindows"]["five_hour"]
                    .as_object()
                    .map(|_| &info["unifiedWindows"]["five_hour"])
                    .unwrap_or(info);
                if let Some(utilization) = window["utilization"].as_f64() {
                    let seven_day = rate_limit_window(&info["unifiedWindows"]["seven_day"])
                        .or_else(|| rate_limit_window(&info["seven_day"]));
                    events.push(SessionEvent::RateLimit {
                        utilization: utilization as f32,
                        resets_at: window["resetsAt"].as_i64(),
                        seven_day,
                    });
                }
            }
            "result" => {
                self.hook_phase = None;
                if value["is_error"].as_bool() == Some(true)
                    || value["subtype"].as_str().is_some_and(|s| s != "success")
                {
                    let message = string(&value["result"]);
                    let message = if message.trim().is_empty() {
                        value["subtype"].as_str().unwrap_or("error").to_string()
                    } else {
                        message
                    };
                    let (class, resets_at) = classify_error(&value, &message);
                    events.push(SessionEvent::Error {
                        message,
                        class: Some(class),
                        resets_at,
                    });
                }
                let usage = value["usage"].as_object().map(|_| {
                    let u = &value["usage"];
                    Usage {
                        input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
                        output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
                        cache_read_tokens: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
                        cache_write_tokens: u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
                    }
                });
                let single_call = value["num_turns"].as_u64().unwrap_or(1) <= 1;
                let call = self.last_call.take().or_else(|| {
                    Some(CallContext { used_tokens: context_tokens(&value["usage"]), model: None })
                        .filter(|call| single_call && call.used_tokens > 0)
                });
                if let Some(call) = call {
                    events.push(SessionEvent::ContextUsage {
                        used_tokens: call.used_tokens,
                        window_tokens: context_window(&value["modelUsage"], call.model.as_deref()),
                    });
                }
                events.push(SessionEvent::TurnCompleted {
                    usage,
                    cost_usd: value["total_cost_usd"].as_f64(),
                });
            }
            _ => log::debug!("Ignored Claude output: {value}"),
        }
        if agents_changed {
            events.push(SessionEvent::SubagentsChanged {
                subagents: self.subagents.clone(),
            });
        }
        if shells_changed {
            events.push(SessionEvent::ShellsChanged {
                shells: self.shells.clone(),
            });
        }
        events
    }

    // Async hooks report their response long after the turn moved on, so the phase ends on turn progress instead.
    fn end_hook_phase(&mut self) -> Option<SessionEvent> {
        self.hook_phase.take().map(|_| SessionEvent::HookPhase { hook: None })
    }

    fn record_call(&mut self, message: &Value) -> Option<SessionEvent> {
        let used_tokens = context_tokens(&message["usage"]);
        if used_tokens == 0 {
            return None;
        }
        let changed = self.last_call.as_ref().is_none_or(|call| call.used_tokens != used_tokens);
        self.last_call = Some(CallContext {
            used_tokens,
            model: message["model"].as_str().map(str::to_owned),
        });
        changed.then_some(SessionEvent::ContextUsage { used_tokens, window_tokens: None })
    }

    fn apply_task_update(&mut self, value: &Value) -> (bool, bool) {
        let task_id = value["task_id"].as_str().unwrap_or("");
        if task_id.is_empty() {
            return (false, false);
        }
        match value["subtype"].as_str().unwrap_or("") {
            "task_started" => {
                if value["is_backgrounded"].as_bool() == Some(true) {
                    if value["task_type"].as_str() == Some("local_agent") {
                        let tool_use_id = value["tool_use_id"].as_str().unwrap_or("");
                        if !tool_use_id.is_empty() {
                            self.agent_task_map.insert(task_id.to_string(), tool_use_id.to_string());
                            self.background_agents.insert(tool_use_id.to_string());
                            if let Some(agent) = self.subagents.iter_mut().find(|a| a.id == tool_use_id) {
                                agent.status = SubagentStatus::Running;
                            }
                        }
                        (false, true)
                    } else {
                        if !self.shells.iter().any(|s| s.id == task_id) {
                            self.shells.push(ShellInfo {
                                id: task_id.to_string(),
                                command: string(&value["description"]),
                                status: ShellStatus::Running,
                                output_file: None,
                            });
                            (true, false)
                        } else {
                            (false, false)
                        }
                    }
                } else {
                    (false, false)
                }
            }
            "task_updated" => {
                if let Some(subagent_id) = self.agent_task_map.get(task_id).cloned() {
                    if let Some(status) = value["patch"]["status"].as_str().and_then(agent_status) {
                        if let Some(agent) = self.subagents.iter_mut().find(|a| a.id == subagent_id) {
                            agent.status = status;
                        }
                        (false, true)
                    } else {
                        (false, false)
                    }
                } else {
                    match value["patch"]["status"].as_str().and_then(task_status) {
                        Some(status) => {
                            if let Some(shell) = self.shells.iter_mut().find(|s| s.id == task_id) {
                                shell.status = status;
                            }
                            (true, false)
                        }
                        None => (false, false),
                    }
                }
            }
            _ => {
                if let Some(subagent_id) = self.agent_task_map.get(task_id).cloned() {
                    if let Some(status) = value["status"].as_str().and_then(agent_status) {
                        if let Some(agent) = self.subagents.iter_mut().find(|a| a.id == subagent_id) {
                            agent.status = status;
                        }
                        (false, true)
                    } else {
                        (false, false)
                    }
                } else {
                    let mut sc = false;
                    if let Some(shell) = self.shells.iter_mut().find(|s| s.id == task_id) {
                        if let Some(status) = value["status"].as_str().and_then(task_status) {
                            shell.status = status;
                            sc = true;
                        }
                        if let Some(of) = value["output_file"].as_str() {
                            shell.output_file = Some(of.to_string());
                            sc = true;
                        }
                    }
                    (sc, false)
                }
            }
        }
    }
    fn apply_snapshot(&mut self, value: &Value) -> (bool, bool) {
        let tasks = match value["tasks"].as_array() {
            Some(t) => t,
            None => return (false, false),
        };
        let running_ids: HashSet<&str> = tasks.iter().filter_map(|t| t["task_id"].as_str()).collect();
        let mut shells_changed = false;
        let mut agents_changed = false;
        for task in tasks {
            if task["task_type"].as_str() == Some("local_bash") {
                let task_id = task["task_id"].as_str().unwrap_or("");
                if !task_id.is_empty() && !self.shells.iter().any(|s| s.id == task_id) {
                    self.shells.push(ShellInfo {
                        id: task_id.to_string(),
                        command: string(&task["description"]),
                        status: ShellStatus::Running,
                        output_file: None,
                    });
                    shells_changed = true;
                }
            }
        }
        for shell in self.shells.iter_mut() {
            if shell.status == ShellStatus::Running && !running_ids.contains(shell.id.as_str()) {
                shell.status = ShellStatus::Completed;
                shells_changed = true;
            }
        }
        for (task_id, tool_use_id) in &self.agent_task_map {
            if !running_ids.contains(task_id.as_str()) {
                if let Some(agent) = self.subagents.iter_mut().find(|a| a.id == *tool_use_id && a.status == SubagentStatus::Running) {
                    agent.status = SubagentStatus::Completed;
                    agents_changed = true;
                }
            }
        }
        (shells_changed, agents_changed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_protocol_examples() {
        let mut translator = Translator::default();
        let lines = include_str!("../tests/fixtures/text.jsonl");
        let events: Vec<_> = lines
            .lines()
            .flat_map(|line| translator.translate(line))
            .collect();
        assert!(
            matches!(&events[..], [SessionEvent::SessionStarted { .. }, SessionEvent::SubagentsChanged { .. }, SessionEvent::ShellsChanged { .. }, SessionEvent::AssistantTextDelta { text, .. }, SessionEvent::AssistantMessage { .. }, SessionEvent::ContextUsage { used_tokens: 82812, window_tokens: None }, SessionEvent::TurnCompleted { usage: Some(Usage { input_tokens: 4, output_tokens: 396, cache_read_tokens: 40354, cache_write_tokens: 42454 }), cost_usd: Some(_) }] if text == "Says")
        );
        let events: Vec<_> = include_str!("../tests/fixtures/tool-interrupt.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .collect();
        assert!(
            matches!(&events[..], [SessionEvent::ToolCall { kind: ToolKind::Command, .. }, SessionEvent::ToolResult { call_id, output, is_error: false }, SessionEvent::TurnInterrupted] if call_id == "toolu_01Uvcd..." && output == "hello")
        );
    }

    #[test]
    fn context_usage_follows_main_calls_and_ends_with_the_model_window() {
        let mut translator = Translator::default();
        let contexts: Vec<_> = include_str!("../tests/fixtures/multi-call-usage.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .filter_map(|event| match event {
                SessionEvent::ContextUsage { used_tokens, window_tokens } => Some((used_tokens, window_tokens)),
                _ => None,
            })
            .collect();
        assert_eq!(contexts, vec![(46389, None), (46558, None), (46558, Some(1_000_000))]);
    }

    #[test]
    fn empty_error_result_falls_back_to_subtype() {
        let mut t = Translator::default();
        assert!(matches!(
            &t.translate(r#"{"type":"result","is_error":true,"subtype":"error_during_execution","result":""}"#)[..],
            [SessionEvent::Error { message, .. }, SessionEvent::TurnCompleted { .. }] if message == "error_during_execution"
        ));
    }

    #[test]
    fn commands_context_subagents_and_shells_from_fixture() {
        let mut translator = Translator::default();
        let events: Vec<_> = include_str!("../tests/fixtures/metadata.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .collect();
        assert!(matches!(&events[..5], [
            SessionEvent::SessionStarted { .. },
            SessionEvent::CommandsAvailable { commands },
            SessionEvent::SubagentsChanged { subagents },
            SessionEvent::ShellsChanged { shells },
            SessionEvent::ToolCall { title, .. },
        ] if commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>() == vec!["/help", "/compact"]
            && subagents.is_empty() && shells.is_empty() && title == "Task"));
        assert!(events.iter().any(|event| matches!(event,
            SessionEvent::SubagentsChanged { subagents }
                if subagents.len() == 1
                    && subagents[0].id == "task-1"
                    && subagents[0].description == "scan the repo"
                    && subagents[0].status == SubagentStatus::Running)));
        assert!(events.iter().any(|event| matches!(event,
            SessionEvent::SubagentsChanged { subagents }
                if subagents.first().is_some_and(|a| a.status == SubagentStatus::Completed))));
        assert!(events.iter().any(|event| matches!(event,
            SessionEvent::ShellsChanged { shells }
                if shells.len() == 2
                    && shells[0].status == ShellStatus::Completed
                    && shells[1].status == ShellStatus::Running)));
        assert!(events.iter().any(|event| matches!(event,
            SessionEvent::ShellsChanged { shells }
                if shells.len() == 2
                    && shells[0].status == ShellStatus::Completed
                    && shells[1].status == ShellStatus::Killed)));
        assert!(matches!(&events[events.len() - 2..], [
            SessionEvent::ContextUsage { used_tokens: 170, window_tokens: Some(200000) },
            SessionEvent::TurnCompleted { .. },
        ]));
    }

    #[test]
    fn subagent_events_are_wrapped_and_stream_events_with_parent_are_dropped() {
        let mut t = Translator::default();
        let assistant_frame = r#"{"type":"assistant","parent_tool_use_id":"toolu_X","message":{"id":"m1","content":[{"type":"text","text":"hello"},{"type":"tool_use","id":"c1","name":"Bash","input":{"command":"ls"}}]}}"#;
        let user_frame = r#"{"type":"user","parent_tool_use_id":"toolu_X","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":"ok","is_error":false}]}}"#;
        let stream_with_parent = r#"{"type":"stream_event","parent_tool_use_id":"toolu_X","event":{"type":"message_start","message":{"id":"m2"}}}"#;
        let events_a = t.translate(assistant_frame);
        let events_u = t.translate(user_frame);
        let events_s = t.translate(stream_with_parent);
        assert!(events_s.is_empty(), "stream_event with parent must emit nothing");
        assert!(
            events_a.iter().all(|e| matches!(e, SessionEvent::SubagentEvent { parent_id, .. } if parent_id == "toolu_X")),
            "all assistant frame events must be wrapped"
        );
        assert_eq!(events_a.len(), 2);
        assert!(matches!(&events_a[0], SessionEvent::SubagentEvent { event, .. } if matches!(event.as_ref(), SessionEvent::AssistantMessage { .. })));
        assert!(matches!(&events_a[1], SessionEvent::SubagentEvent { event, .. } if matches!(event.as_ref(), SessionEvent::ToolCall { .. })));
        assert!(
            events_u.iter().all(|e| matches!(e, SessionEvent::SubagentEvent { parent_id, .. } if parent_id == "toolu_X")),
            "all user frame events must be wrapped"
        );
        assert_eq!(events_u.len(), 1);
        assert!(matches!(&events_u[0], SessionEvent::SubagentEvent { event, .. } if matches!(event.as_ref(), SessionEvent::ToolResult { .. })));
        let prompt_frame = r#"{"type":"user","parent_tool_use_id":"toolu_X","message":{"content":[{"type":"text","text":"do it"}]}}"#;
        let events_p = t.translate(prompt_frame);
        assert!(matches!(&events_p[..], [SessionEvent::SubagentEvent { event, .. }] if matches!(event.as_ref(), SessionEvent::UserMessage { text, .. } if text == "do it")));
    }

    #[test]
    fn message_ids_tools_permissions_and_malformed_lines() {
        let mut t = Translator::default();
        assert!(matches!(
            &t.translate("bad")[..],
            [SessionEvent::Error { .. }]
        ));
        t.translate(
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m"}}}"#,
        );
        assert!(
            matches!(&t.translate(r#"{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Hi"}}}"#)[..], [SessionEvent::AssistantTextDelta { message_id, .. }] if message_id == "m")
        );
        assert!(matches!(&t.translate(r#"{"type":"assistant","message":{"id":"m","content":[{"type":"text","text":"Hi"},{"type":"tool_use","id":"c","name":"Bash","input":{"command":"echo hi"}}]}}"#)[..], [SessionEvent::AssistantMessage { .. }, SessionEvent::ToolCall { kind: ToolKind::Command, .. }]));
        assert!(
            matches!(&t.translate(r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"c","input":{"command":"echo hi"}}}"#)[..], [SessionEvent::PermissionRequested { request_id, .. }] if request_id == "r")
        );
    }

    #[test]
    fn tool_result_arrays_join_text_and_placeholder_images() {
        let mut t = Translator::default();
        let frame = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":[{"type":"text","text":"line one"},{"type":"image","source":{"type":"base64","data":"AAA"}},{"type":"text","text":"line two"}],"is_error":false}]}}"#;
        assert!(matches!(
            &t.translate(frame)[..],
            [SessionEvent::ToolResult { output, .. }] if output == "line one\n[image]\nline two"
        ));
    }

    #[test]
    fn multi_call_result_usage_is_not_context() {
        let mut translator = Translator::default();
        let events = translator.translate(
            r#"{"type":"result","subtype":"success","num_turns":40,"usage":{"input_tokens":1011773,"cache_read_input_tokens":7983104,"output_tokens":9}}"#,
        );
        assert!(!events.iter().any(|e| matches!(e, SessionEvent::ContextUsage { .. })));
    }

    #[test]
    fn compact_boundary_emits_compacted() {
        let mut t = Translator::default();
        let events = t.translate(
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":180000}}"#,
        );
        assert!(matches!(
            &events[..],
            [SessionEvent::Compacted {
                trigger: Some(CompactionTrigger::Auto),
                pre_tokens: Some(180000),
                ..
            }]
        ));
    }

    #[test]
    fn hook_phase_opens_once_and_closes_when_the_turn_moves_on() {
        let mut t = Translator::default();
        let started = |hook: &str| format!(r#"{{"type":"system","subtype":"hook_started","hook_event":"{hook}"}}"#);
        let phase = |hook: Option<&str>| SessionEvent::HookPhase { hook: hook.map(str::to_owned) };

        assert_eq!(t.translate(&started("UserPromptSubmit")), vec![phase(Some("UserPromptSubmit"))]);
        assert!(t.translate(&started("UserPromptSubmit")).is_empty());
        assert!(t.translate(r#"{"type":"system","subtype":"hook_response","hook_event":"UserPromptSubmit"}"#).is_empty());
        let init = t.translate(r#"{"type":"system","subtype":"init","session_id":"s"}"#);
        assert_eq!(init[0], phase(None));

        assert!(t.translate(&started("PreToolUse")).is_empty());
        assert_eq!(t.translate(&started("Stop")), vec![phase(Some("Stop"))]);
        let resumed = t.translate(r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m"}}}"#);
        assert_eq!(resumed, vec![phase(None)]);

        t.translate(&started("Stop"));
        let result = t.translate(r#"{"type":"result","subtype":"success"}"#);
        assert!(!result.iter().any(|event| matches!(event, SessionEvent::HookPhase { .. })));
        assert_eq!(t.translate(&started("Stop")), vec![phase(Some("Stop"))]);
    }

    #[test]
    fn prompt_suggestion_is_forwarded_unless_blank() {
        let mut t = Translator::default();
        assert_eq!(
            t.translate(r#"{"type":"prompt_suggestion","suggestion":"run the tests","session_id":"s"}"#),
            vec![SessionEvent::PromptSuggestion { text: "run the tests".into() }]
        );
        assert!(t.translate(r#"{"type":"prompt_suggestion","suggestion":" "}"#).is_empty());
    }

    #[test]
    fn system_status_compacting_emits_compaction_started() {
        let mut t = Translator::default();
        let events = t.translate(
            r#"{"type":"system","subtype":"status","status":"compacting"}"#,
        );
        assert!(matches!(
            &events[..],
            [SessionEvent::CompactionStarted { trigger: CompactionTrigger::Auto }]
        ));
    }

    #[test]
    fn system_status_other_values_ignored() {
        let mut t = Translator::default();
        let events = t.translate(
            r#"{"type":"system","subtype":"status","status":"requesting"}"#,
        );
        assert!(events.is_empty());
    }

    #[test]
    fn error_results_classify_usage_prompt_and_auth() {
        let mut t = Translator::default();
        let usage = t.translate(
            r#"{"type":"result","is_error":true,"api_error_status":429,"resets_at":1700000000,"result":"usage limit reached"}"#,
        );
        assert!(matches!(
            &usage[0],
            SessionEvent::Error {
                class: Some(ErrorClass::UsageLimit),
                resets_at: Some(1700000000),
                ..
            }
        ));
        let long = t.translate(r#"{"type":"result","is_error":true,"result":"Prompt is too long"}"#);
        assert!(matches!(
            &long[0],
            SessionEvent::Error {
                class: Some(ErrorClass::PromptTooLong),
                ..
            }
        ));
        let auth = t.translate(
            r#"{"type":"result","is_error":true,"api_error_status":401,"result":"authentication failed"}"#,
        );
        assert!(matches!(
            &auth[0],
            SessionEvent::Error {
                class: Some(ErrorClass::Auth),
                ..
            }
        ));
    }

    #[test]
    fn rate_limit_reads_seven_day_window() {
        let mut t = Translator::default();
        let events = t.translate(r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":100},"seven_day":{"utilization":0.25,"resetsAt":200}}}}"#);
        assert!(matches!(
            &events[..],
            [SessionEvent::RateLimit {
                utilization,
                resets_at: Some(100),
                seven_day: Some(window),
            }] if *utilization == 0.5 && window.utilization == 0.25 && window.resets_at == Some(200)
        ));
    }

    #[test]
    fn todo_write_and_exit_plan_mode_emit_extra_events() {
        let mut t = Translator::default();
        let todos = t.translate(r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"c1","name":"TodoWrite","input":{"todos":[{"content":"step one","status":"completed"},{"content":"step two","status":"in_progress"}]}}]}}"#);
        assert!(matches!(
            &todos[..],
            [
                SessionEvent::ToolCall { .. },
                SessionEvent::TodoList { items },
            ] if items.len() == 2
                && items[0].text == "step one"
                && items[0].status == TodoStatus::Completed
                && items[1].status == TodoStatus::InProgress
        ));
        let plan = t.translate(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"c2","name":"ExitPlanMode","input":{"plan":"the plan text"}}]}}"#,
        );
        assert!(matches!(
            &plan[..],
            [
                SessionEvent::ToolCall { .. },
                SessionEvent::ProposedPlan { text },
            ] if text == "the plan text"
        ));
    }

    #[test]
    fn ask_user_question_control_request_emits_question_requested() {
        let mut t = Translator::default();
        let events = t.translate(
            r#"{"type":"control_request","request_id":"q-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"c","input":{"questions":[{"question":"Which one?","header":"Pick","options":[{"label":"Red","description":"warm"}],"multiSelect":true}]}}}"#,
        );
        assert!(matches!(
            &events[..],
            [SessionEvent::QuestionRequested { request_id, questions }]
                if request_id == "q-1"
                    && questions.len() == 1
                    && questions[0].question == "Which one?"
                    && questions[0].header == "Pick"
                    && questions[0].multi_select
                    && questions[0].id.is_none()
        ));
        let fallback = t.translate(
            r#"{"type":"control_request","request_id":"q-2","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"c","input":{}}}"#,
        );
        assert!(matches!(
            &fallback[..],
            [SessionEvent::PermissionRequested { request_id, .. }] if request_id == "q-2"
        ));
    }

    #[test]
    fn background_agent_running_after_tool_result_and_resolved_via_task_notification() {
        let mut translator = Translator::default();
        let events: Vec<_> = include_str!("../tests/fixtures/background-tasks.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .collect();
        let agent_snapshots: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::SubagentsChanged { subagents } => Some(subagents.clone()),
                _ => None,
            })
            .collect();
        let shell_snapshots: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::ShellsChanged { shells } => Some(shells.clone()),
                _ => None,
            })
            .collect();
        assert!(
            agent_snapshots.iter().any(|s| s.iter().any(|a| a.id == "agent-bg" && a.status == SubagentStatus::Running)),
            "agent-bg must be Running at some point"
        );
        assert!(
            !agent_snapshots.iter().any(|s| s.iter().any(|a| a.id == "agent-bg" && a.status == SubagentStatus::Completed)),
            "agent-bg must never be Completed"
        );
        let last_agents = agent_snapshots.last().expect("at least one SubagentsChanged");
        assert_eq!(last_agents.len(), 1);
        assert_eq!(last_agents[0].id, "agent-bg");
        assert_eq!(last_agents[0].status, SubagentStatus::Failed);
        assert!(
            shell_snapshots.iter().all(|s| s.iter().all(|sh| sh.id != "task-agent")),
            "task-agent must never appear as a shell"
        );
        let last_shells = shell_snapshots.last().expect("at least one ShellsChanged");
        assert_eq!(last_shells.len(), 1);
        assert_eq!(last_shells[0].id, "task-bash");
        assert_eq!(last_shells[0].status, ShellStatus::Completed);
    }

    #[test]
    fn background_snapshot_output_file_and_completion() {
        let mut translator = Translator::default();
        let events: Vec<_> = include_str!("../tests/fixtures/background-snapshot.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .collect();
        let shell_snapshots: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::ShellsChanged { shells } => Some(shells.clone()),
                _ => None,
            })
            .collect();
        let agent_snapshots: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::SubagentsChanged { subagents } => Some(subagents.clone()),
                _ => None,
            })
            .collect();
        assert!(
            shell_snapshots.iter().any(|s| s.iter().any(|sh| sh.id == "snap-bash" && sh.output_file.as_deref() == Some("C:\\tmp\\tasks\\snap-bash.output"))),
            "snap-bash must receive output_file from tool_result"
        );
        let last_shells = shell_snapshots.last().expect("at least one ShellsChanged");
        let snap_bash = last_shells.iter().find(|s| s.id == "snap-bash").expect("snap-bash must exist in last snapshot");
        assert_ne!(snap_bash.status, ShellStatus::Running, "snap-bash must not be Running after snapshot excluded it");
        assert!(
            agent_snapshots.iter().any(|s| s.iter().any(|a| a.id == "tu-agent" && a.status == SubagentStatus::Running)),
            "tu-agent must stay Running after immediate tool_result ack"
        );
        let last_agents = agent_snapshots.last().expect("at least one SubagentsChanged");
        let tu_agent = last_agents.iter().find(|a| a.id == "tu-agent").expect("tu-agent must exist");
        assert_eq!(tu_agent.status, SubagentStatus::Completed, "tu-agent must end Completed");
    }

    #[test]
    fn snapshot_only_unknown_bash_becomes_running_shell() {
        let mut translator = Translator::default();
        let events = translator.translate(
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"orphan-bash","task_type":"local_bash","description":"orphan cmd","start_time":1234}]}"#,
        );
        assert!(
            matches!(&events[..], [SessionEvent::ShellsChanged { shells }] if shells.iter().any(|s| s.id == "orphan-bash" && s.status == ShellStatus::Running)),
            "orphan local_bash from snapshot must become a Running shell"
        );
    }

    #[test]
    fn mcp_tool_names_map_to_mcp_kind() {
        let mut t = Translator::default();
        let events = t.translate(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"c1","name":"mcp__github__search_code","input":{}}]}}"#,
        );
        assert!(matches!(
            &events[..],
            [SessionEvent::ToolCall {
                kind: ToolKind::Mcp { server, tool },
                ..
            }] if server == "github" && tool == "search_code"
        ));
    }
}
