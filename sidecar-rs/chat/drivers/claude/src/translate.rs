use serde_json::Value;
use chat_session::{
    SessionEvent, ShellInfo, ShellStatus, SlashCommandInfo, SubagentInfo, SubagentStatus,
    ToolKind, Usage,
};

#[derive(Default)]
pub struct Translator {
    message_id: String,
    subagents: Vec<SubagentInfo>,
    shells: Vec<ShellInfo>,
    last_call: Option<CallContext>,
}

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
    match name {
        "Bash" => ToolKind::Command,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => ToolKind::FileEdit,
        "Read" => ToolKind::FileRead,
        "Grep" | "Glob" => ToolKind::Search,
        "WebFetch" | "WebSearch" => ToolKind::Web,
        _ => ToolKind::Other(name.to_owned()),
    }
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
            "system" if value["subtype"] == "init" => {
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
            }
            "conversation_reset" => events.push(SessionEvent::SessionStarted {
                provider_session_id: string(&value["new_conversation_id"]),
                model: None,
            }),
            "system" if value["subtype"] == "permission_denied" => {
                events.push(SessionEvent::ToolResult {
                    call_id: string(&value["tool_use_id"]),
                    output: string(&value["message"]),
                    is_error: true,
                })
            }
            "system"
                if matches!(
                    value["subtype"].as_str(),
                    Some("task_started") | Some("task_updated") | Some("task_notification")
                ) =>
            {
                shells_changed = self.apply_task_update(value);
            }
            "stream_event" => {
                if !value["parent_tool_use_id"].is_null() {
                    return events;
                }
                let event = &value["event"];
                if event["type"] == "message_start" {
                    self.message_id = string(&event["message"]["id"]);
                    self.record_call(&event["message"]);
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
                    self.record_call(message);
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
                            if let Some(agent) = self
                                .subagents
                                .iter_mut()
                                .find(|agent| {
                                    agent.id == block["tool_use_id"].as_str().unwrap_or("")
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
                            frame_events.push(SessionEvent::ToolResult {
                                call_id: string(&block["tool_use_id"]),
                                output: string(&block["content"]),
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
                events.push(SessionEvent::PermissionRequested {
                    request_id: string(&value["request_id"]),
                    call_id: request["tool_use_id"].as_str().map(str::to_owned),
                    kind: kind(name),
                    title: name.to_owned(),
                    detail: string(&request["input"]),
                });
            }
            "rate_limit_event" => {
                let info = &value["rate_limit_info"];
                let window = info["unifiedWindows"]["five_hour"]
                    .as_object()
                    .map(|_| &info["unifiedWindows"]["five_hour"])
                    .unwrap_or(info);
                if let Some(utilization) = window["utilization"].as_f64() {
                    events.push(SessionEvent::RateLimit {
                        utilization: utilization as f32,
                        resets_at: window["resetsAt"].as_i64(),
                    });
                }
            }
            "result" => {
                if value["is_error"].as_bool() == Some(true)
                    || value["subtype"].as_str().is_some_and(|s| s != "success")
                {
                    let message = string(&value["result"]);
                    let message = if message.trim().is_empty() {
                        value["subtype"].as_str().unwrap_or("error").to_string()
                    } else {
                        message
                    };
                    events.push(SessionEvent::Error { message });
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
                let call = self.last_call.take().or_else(|| {
                    Some(CallContext { used_tokens: context_tokens(&value["usage"]), model: None })
                        .filter(|call| call.used_tokens > 0)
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

    fn record_call(&mut self, message: &Value) {
        let used_tokens = context_tokens(&message["usage"]);
        if used_tokens == 0 {
            return;
        }
        self.last_call = Some(CallContext {
            used_tokens,
            model: message["model"].as_str().map(str::to_owned),
        });
    }

    fn apply_task_update(&mut self, value: &Value) -> bool {
        let task_id = value["task_id"].as_str().unwrap_or("");
        if task_id.is_empty() {
            return false;
        }
        match value["subtype"].as_str().unwrap_or("") {
            "task_started" => {
                if value["is_backgrounded"].as_bool() == Some(true) {
                    self.shells.push(ShellInfo {
                        id: task_id.to_string(),
                        command: string(&value["description"]),
                        status: ShellStatus::Running,
                    });
                    true
                } else {
                    false
                }
            }
            "task_updated" => match value["patch"]["status"].as_str().and_then(task_status) {
                Some(status) => {
                    if let Some(shell) =
                        self.shells.iter_mut().find(|shell| shell.id == task_id)
                    {
                        shell.status = status;
                    }
                    true
                }
                None => false,
            },
            _ => match value["status"].as_str().and_then(task_status) {
                Some(status) => {
                    match self.shells.iter_mut().find(|shell| shell.id == task_id) {
                        Some(shell) => shell.status = status,
                        None => self.shells.push(ShellInfo {
                            id: task_id.to_string(),
                            command: string(&value["description"]),
                            status,
                        }),
                    }
                    true
                }
                None => false,
            },
        }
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
            matches!(&events[..], [SessionEvent::SessionStarted { .. }, SessionEvent::AssistantTextDelta { text, .. }, SessionEvent::AssistantMessage { .. }, SessionEvent::ContextUsage { used_tokens: 82812, window_tokens: None }, SessionEvent::TurnCompleted { usage: Some(Usage { input_tokens: 4, output_tokens: 396, cache_read_tokens: 40354, cache_write_tokens: 42454 }), cost_usd: Some(_) }] if text == "Says")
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
    fn context_usage_uses_last_main_call_and_its_model_window() {
        let mut translator = Translator::default();
        let contexts: Vec<_> = include_str!("../tests/fixtures/multi-call-usage.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .filter_map(|event| match event {
                SessionEvent::ContextUsage { used_tokens, window_tokens } => Some((used_tokens, window_tokens)),
                _ => None,
            })
            .collect();
        assert_eq!(contexts, vec![(46558, Some(1_000_000))]);
    }

    #[test]
    fn empty_error_result_falls_back_to_subtype() {
        let mut t = Translator::default();
        assert!(matches!(
            &t.translate(r#"{"type":"result","is_error":true,"subtype":"error_during_execution","result":""}"#)[..],
            [SessionEvent::Error { message }, SessionEvent::TurnCompleted { .. }] if message == "error_during_execution"
        ));
    }

    #[test]
    fn commands_context_subagents_and_shells_from_fixture() {
        let mut translator = Translator::default();
        let events: Vec<_> = include_str!("../tests/fixtures/metadata.jsonl")
            .lines()
            .flat_map(|line| translator.translate(line))
            .collect();
        assert!(matches!(&events[..3], [
            SessionEvent::SessionStarted { .. },
            SessionEvent::CommandsAvailable { commands },
            SessionEvent::ToolCall { title, .. },
        ] if commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>() == vec!["/help", "/compact"] && title == "Task"));
        assert!(events.iter().any(|event| matches!(event,
            SessionEvent::SubagentsChanged { subagents }
                if subagents.len() == 1
                    && subagents[0].id == "task-1"
                    && subagents[0].description == "scan the repo"
                    && subagents[0].status == SubagentStatus::Running)));
        assert!(events.iter().any(|event| matches!(event,
            SessionEvent::SubagentsChanged { subagents }
                if subagents[0].status == SubagentStatus::Completed)));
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
}
