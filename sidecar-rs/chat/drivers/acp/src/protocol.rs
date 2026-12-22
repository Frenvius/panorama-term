use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use chat_session::{PermissionDecision, PermissionMode};

#[derive(Debug, thiserror::Error)]
pub enum AcpProtocolError {
    #[error("invalid json: {0}")]
    MalformedJson(#[from] serde_json::Error),
    #[error("message is not a valid json-rpc envelope")]
    InvalidEnvelope,
    #[error("unsupported json-rpc version, expected \"2.0\"")]
    UnsupportedJsonRpcVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::String(s) => f.write_str(s),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IncomingMessage {
    Request {
        id: RequestId,
        method: String,
        params: Option<Value>,
    },
    Notification {
        method: String,
        params: Option<Value>,
    },
    Response {
        id: RequestId,
        result: Value,
    },
    Error {
        id: Option<RequestId>,
        error: RpcError,
    },
}

pub fn parse_message(line: &str) -> Result<IncomingMessage, AcpProtocolError> {
    let value: Value = serde_json::from_str(line)?;
    let Some(obj) = value.as_object() else {
        return Err(AcpProtocolError::InvalidEnvelope);
    };
    if obj.get("jsonrpc") != Some(&Value::String("2.0".to_string())) {
        return Err(AcpProtocolError::UnsupportedJsonRpcVersion);
    }
    let id = match obj.get("id") {
        None | Some(Value::Null) => None,
        Some(raw_id) => Some(
            serde_json::from_value::<RequestId>(raw_id.clone())
                .map_err(|_| AcpProtocolError::InvalidEnvelope)?,
        ),
    };
    let method = match obj.get("method") {
        None => None,
        Some(Value::String(method)) => Some(method.clone()),
        Some(_) => return Err(AcpProtocolError::InvalidEnvelope),
    };
    let error = match obj.get("error") {
        None | Some(Value::Null) => None,
        Some(raw_error) => Some(
            serde_json::from_value::<RpcError>(raw_error.clone())
                .map_err(|_| AcpProtocolError::InvalidEnvelope)?,
        ),
    };
    let has_result = obj.contains_key("result");
    match (id, method, has_result, error) {
        (Some(id), Some(method), _, _) => Ok(IncomingMessage::Request {
            id,
            method,
            params: obj.get("params").cloned(),
        }),
        (None, Some(method), _, _) => Ok(IncomingMessage::Notification {
            method,
            params: obj.get("params").cloned(),
        }),
        (id, None, _, Some(error)) => Ok(IncomingMessage::Error { id, error }),
        (Some(id), None, true, None) => Ok(IncomingMessage::Response {
            id,
            result: obj.get("result").cloned().unwrap_or(Value::Null),
        }),
        _ => Err(AcpProtocolError::InvalidEnvelope),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
}

pub fn resolve_permission_option(
    options: &[PermissionOption],
    decision: PermissionDecision,
) -> Option<&str> {
    let preferred: &[&str] = match decision {
        PermissionDecision::Allow => &["allow_once", "allow_always"],
        PermissionDecision::AllowForSession => &["allow_always", "allow_once"],
        PermissionDecision::Deny => &["reject_once", "reject_always"],
    };
    for kind in preferred {
        if let Some(option) = options.iter().find(|opt| opt.kind == *kind) {
            return Some(option.option_id.as_str());
        }
    }
    None
}

pub fn select_mode_id(mode: PermissionMode, available_modes: &[String]) -> Option<String> {
    let candidates: &[&str] = match mode {
        PermissionMode::Ask => &["default", "ask"],
        PermissionMode::AcceptEdits => &["accept-edits", "accept_edits", "acceptEdits"],
        PermissionMode::Auto => &["auto", "bypass"],
        PermissionMode::Bypass => &["bypass", "auto"],
        PermissionMode::Plan => &["plan"],
    };
    for candidate in candidates {
        if available_modes
            .iter()
            .any(|available| available == candidate)
        {
            return Some((*candidate).to_string());
        }
    }
    if mode == PermissionMode::Plan {
        return available_modes
            .iter()
            .find(|available| available.to_lowercase().contains("plan"))
            .cloned();
    }
    None
}

pub fn initialize_request(id: i64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {
                    "readTextFile": true,
                    "writeTextFile": false,
                },
                "terminal": false,
            },
            "clientInfo": {
                "name": "panorama",
                "title": "Panorama",
                "version": env!("CARGO_PKG_VERSION"),
            },
        }
    })
}

pub fn session_new_request(id: i64, cwd: &Path) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": {
            "cwd": cwd.to_string_lossy(),
            "mcpServers": [],
        }
    })
}

pub fn session_load_request(id: i64, session_id: &str, cwd: &Path) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/load",
        "params": {
            "sessionId": session_id,
            "cwd": cwd.to_string_lossy(),
            "mcpServers": [],
        }
    })
}

pub fn session_set_mode_request(id: i64, session_id: &str, mode_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/set_mode",
        "params": {
            "sessionId": session_id,
            "modeId": mode_id,
        }
    })
}

pub fn session_set_model_request(id: i64, session_id: &str, model_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/set_model",
        "params": {
            "sessionId": session_id,
            "modelId": model_id,
        }
    })
}

pub fn session_prompt_request(id: i64, session_id: &str, prompt: Vec<Value>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": prompt,
        }
    })
}

pub fn session_cancel_notification(session_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/cancel",
        "params": {
            "sessionId": session_id,
        }
    })
}

pub fn permission_selected_response(id: &RequestId, option_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            }
        }
    })
}

pub fn permission_cancelled_response(id: &RequestId) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "outcome": {
                "outcome": "cancelled",
            }
        }
    })
}

pub fn fs_read_text_file_response(id: &RequestId, content: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": content,
        }
    })
}

pub fn rpc_error_response(id: &RequestId, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_mode_selects_advertised_plan_id() {
        let modes = vec!["default".to_string(), "plan".to_string()];
        assert_eq!(
            select_mode_id(PermissionMode::Plan, &modes).as_deref(),
            Some("plan")
        );
        let partial = vec!["default".to_string(), "plan-mode".to_string()];
        assert_eq!(
            select_mode_id(PermissionMode::Plan, &partial).as_deref(),
            Some("plan-mode")
        );
        assert_eq!(select_mode_id(PermissionMode::Plan, &[]), None);
        assert_eq!(
            select_mode_id(PermissionMode::Ask, &modes).as_deref(),
            Some("default")
        );
    }
}
