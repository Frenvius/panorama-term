use serde_json::Value;
use chat_session::{SessionEvent, ToolKind, Usage};

#[derive(Default)]
pub struct Translator {
    message_id: String,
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
        match value["type"].as_str().unwrap_or("") {
            "system" if value["subtype"] == "init" => events.push(SessionEvent::SessionStarted {
                provider_session_id: string(&value["session_id"]),
                model: value["model"].as_str().map(str::to_owned),
            }),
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
            "stream_event" => {
                let event = &value["event"];
                if event["type"] == "message_start" {
                    self.message_id = string(&event["message"]["id"]);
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
                let message = &value["message"];
                let id = message["id"].as_str().unwrap_or(&self.message_id);
                if let Some(blocks) = message["content"].as_array() {
                    for block in blocks {
                        match block["type"].as_str() {
                            Some("text") => events.push(SessionEvent::AssistantMessage {
                                message_id: id.to_owned(),
                                text: string(&block["text"]),
                            }),
                            Some("tool_use") => {
                                let name = block["name"].as_str().unwrap_or("");
                                events.push(SessionEvent::ToolCall {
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
            }
            "user" => {
                if let Some(blocks) = value["message"]["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "tool_result" {
                            events.push(SessionEvent::ToolResult {
                                call_id: string(&block["tool_use_id"]),
                                output: string(&block["content"]),
                                is_error: block["is_error"].as_bool().unwrap_or(false),
                            });
                        } else if block["type"] == "text"
                            && block["text"] == "[Request interrupted by user]"
                        {
                            events.push(SessionEvent::TurnInterrupted);
                        }
                    }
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
                events.push(SessionEvent::TurnCompleted {
                    usage,
                    cost_usd: value["total_cost_usd"].as_f64(),
                });
            }
            _ => log::debug!("Ignored Claude output: {value}"),
        }
        events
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
            matches!(&events[..], [SessionEvent::SessionStarted { .. }, SessionEvent::AssistantTextDelta { text, .. }, SessionEvent::AssistantMessage { .. }, SessionEvent::TurnCompleted { usage: Some(Usage { input_tokens: 4, output_tokens: 396, cache_read_tokens: 40354, cache_write_tokens: 42454 }), cost_usd: Some(_) }] if text == "Says")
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
    fn empty_error_result_falls_back_to_subtype() {
        let mut t = Translator::default();
        assert!(matches!(
            &t.translate(r#"{"type":"result","is_error":true,"subtype":"error_during_execution","result":""}"#)[..],
            [SessionEvent::Error { message }, SessionEvent::TurnCompleted { .. }] if message == "error_during_execution"
        ));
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
