use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use chat_session::{PermissionDecision, PermissionMode, StartRequest, UserInput};

#[derive(Debug, thiserror::Error)]
pub enum CodexProtocolError {
    #[error("invalid json: {0}")]
    MalformedJson(#[from] serde_json::Error),
    #[error("message is not a valid json-rpc envelope")]
    InvalidEnvelope,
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
        id: RequestId,
        error: RpcError,
    },
}

#[derive(Deserialize)]
struct RawEnvelope {
    id: Option<RequestId>,
    method: Option<String>,
    params: Option<Value>,
    result: Option<Value>,
    error: Option<RpcError>,
}

pub fn parse_message(line: &str) -> Result<IncomingMessage, CodexProtocolError> {
    let raw: RawEnvelope = serde_json::from_str(line)?;
    match (raw.id, raw.method, raw.result, raw.error) {
        (Some(id), Some(method), _, _) => Ok(IncomingMessage::Request {
            id,
            method,
            params: raw.params,
        }),
        (None, Some(method), _, _) => Ok(IncomingMessage::Notification {
            method,
            params: raw.params,
        }),
        (Some(id), None, _, Some(error)) => Ok(IncomingMessage::Error { id, error }),
        (Some(id), None, Some(result), None) => Ok(IncomingMessage::Response { id, result }),
        _ => Err(CodexProtocolError::InvalidEnvelope),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
}

impl ApprovalDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptForSession => "acceptForSession",
            Self::Decline => "decline",
        }
    }
}

impl From<PermissionDecision> for ApprovalDecision {
    fn from(value: PermissionDecision) -> Self {
        match value {
            PermissionDecision::Allow => Self::Accept,
            PermissionDecision::AllowForSession => Self::AcceptForSession,
            PermissionDecision::Deny => Self::Decline,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionPolicy {
    pub approval_policy: &'static str,
    pub sandbox: &'static str,
}

impl PermissionPolicy {
    pub fn from_mode(mode: PermissionMode) -> Self {
        match mode {
            PermissionMode::Ask | PermissionMode::Plan => Self {
                approval_policy: "untrusted",
                sandbox: "read-only",
            },
            PermissionMode::AcceptEdits | PermissionMode::Auto => Self {
                approval_policy: "on-request",
                sandbox: "workspace-write",
            },
            PermissionMode::Bypass => Self {
                approval_policy: "never",
                sandbox: "danger-full-access",
            },
        }
    }
}

pub fn initialize_request(id: i64) -> Value {
    json!({
        "id": id,
        "method": "initialize",
        "params": {
            "clientInfo": {
                "name": "panorama",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "capabilities": Value::Null,
        }
    })
}

pub fn initialized_notification() -> Value {
    json!({
        "method": "initialized"
    })
}

fn thread_params(request: &StartRequest) -> Map<String, Value> {
    let policy = PermissionPolicy::from_mode(request.permission_mode);
    let mut params = Map::new();
    params.insert(
        "cwd".to_string(),
        Value::String(request.cwd.to_string_lossy().into_owned()),
    );
    if let Some(model) = &request.model {
        params.insert("model".to_string(), Value::String(model.clone()));
    }
    params.insert(
        "approvalPolicy".to_string(),
        Value::String(policy.approval_policy.to_string()),
    );
    params.insert(
        "sandbox".to_string(),
        Value::String(policy.sandbox.to_string()),
    );
    params
}

pub fn thread_start_request(id: i64, request: &StartRequest) -> Value {
    json!({
        "id": id,
        "method": "thread/start",
        "params": Value::Object(thread_params(request)),
    })
}

pub fn thread_resume_request(id: i64, thread_id: &str, request: &StartRequest) -> Value {
    let mut params = thread_params(request);
    params.insert("threadId".to_string(), Value::String(thread_id.to_string()));
    json!({
        "id": id,
        "method": "thread/resume",
        "params": Value::Object(params),
    })
}

fn input_items(input: &UserInput) -> Vec<Value> {
    let mut items = vec![json!({"type": "text", "text": input.text, "text_elements": []})];
    items.extend(
        input
            .images
            .iter()
            .map(|path| json!({"type": "localImage", "path": path})),
    );
    items
}

pub fn turn_start_request(id: i64, thread_id: &str, input: &UserInput) -> Value {
    let policy = PermissionPolicy::from_mode(input.selection.permission_mode);
    let sandbox = match input.selection.permission_mode {
        PermissionMode::Ask | PermissionMode::Plan => "readOnly",
        PermissionMode::AcceptEdits | PermissionMode::Auto => "workspaceWrite",
        PermissionMode::Bypass => "dangerFullAccess",
    };
    json!({
        "id": id,
        "method": "turn/start",
        "params": {
            "threadId": thread_id,
            "input": input_items(input),
            "model": input.selection.model,
            "effort": input.selection.effort,
            "approvalPolicy": policy.approval_policy,
            "sandboxPolicy": {"type": sandbox},
        }
    })
}

pub fn turn_steer_request(id: i64, thread_id: &str, input: &UserInput, expected_turn_id: &str) -> Value {
    json!({
        "id": id,
        "method": "turn/steer",
        "params": {
            "threadId": thread_id,
            "input": input_items(input),
            "expectedTurnId": expected_turn_id,
        }
    })
}

pub fn turn_interrupt_request(id: i64, thread_id: &str, turn_id: &str) -> Value {
    json!({
        "id": id,
        "method": "turn/interrupt",
        "params": {
            "threadId": thread_id,
            "turnId": turn_id,
        }
    })
}

pub fn thread_turns_list_request(id: i64, thread_id: &str) -> Value {
    json!({
        "id": id,
        "method": "thread/turns/list",
        "params": {
            "threadId": thread_id,
            "sortDirection": "asc",
        }
    })
}

pub fn thread_revert_request(id: i64, thread_id: &str, before_turn_id: &str) -> Value {
    json!({
        "id": id,
        "method": "thread/revert",
        "params": {
            "threadId": thread_id,
            "beforeTurnId": before_turn_id,
        }
    })
}

pub fn thread_compact_start_request(id: i64, thread_id: &str) -> Value {
    json!({
        "id": id,
        "method": "thread/compact/start",
        "params": {
            "threadId": thread_id,
        }
    })
}

pub fn thread_fork_request(id: i64, thread_id: &str, last_turn_id: Option<&str>) -> Value {
    let mut params = Map::new();
    params.insert("threadId".to_string(), Value::String(thread_id.to_string()));
    if let Some(last_turn_id) = last_turn_id {
        params.insert("lastTurnId".to_string(), Value::String(last_turn_id.to_string()));
    }
    json!({
        "id": id,
        "method": "thread/fork",
        "params": Value::Object(params),
    })
}

pub fn approval_response(id: &RequestId, decision: ApprovalDecision) -> Value {
    json!({
        "id": id,
        "result": {
            "decision": decision.as_str(),
        }
    })
}

pub fn user_input_response(id: &RequestId, answers: &Map<String, Value>) -> Value {
    json!({
        "id": id,
        "result": {
            "answers": answers,
        }
    })
}

pub fn rpc_error_response(id: &RequestId, code: i64, message: &str) -> Value {
    json!({
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}
