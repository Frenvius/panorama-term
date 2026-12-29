use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

// Lets drivers derive serde without a Cargo.lock change, which would restart the host and end every terminal.
pub use serde;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

mod handoff;
mod judge;
pub mod relay;
mod store;
mod transition;
pub use judge::{JudgeRequest, PermissionJudge, Verdict, cli_mode};
pub use handoff::{HANDOFF_TOKEN_BUDGET, build_handoff, strip_handoff, with_handoff};
pub use store::{EventStore, SearchHit, StoredEvent, StoreError};
pub use transition::{ConversationState, RequestedTurn, Transition, decide_transition};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(Uuid);

impl SessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::str::FromStr for SessionId {
    type Err = uuid::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(Uuid::parse_str(s)?))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Claude,
    Codex,
    Antigravity,
    Custom,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub provider: Provider,
    pub title: String,
    pub updated_at: i64,
    pub message_count: usize,
}

const MAX_HISTORY_TITLE_CHARS: usize = 120;

pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("...");
    out
}

pub fn strip_image_markers(text: &str) -> String {
    const OPEN: &str = "[Image #";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        let after = &rest[start + OPEN.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let (before, end) = if digits > 0 && after[digits..].starts_with(']') {
            (start, start + OPEN.len() + digits + 1)
        } else {
            (start + OPEN.len(), start + OPEN.len())
        };
        out.push_str(&rest[..before]);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub fn one_line_title(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&flat, MAX_HISTORY_TITLE_CHARS)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub provider: Provider,
    pub cwd: PathBuf,
    pub title: String,
    pub provider_session_id: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub parked_threads: Vec<ParkedThread>,
    #[serde(default)]
    pub fast: bool,
    #[serde(default)]
    pub commands: Vec<SlashCommandInfo>,
    #[serde(default)]
    pub context: Option<ContextUsageInfo>,
    #[serde(default)]
    pub subagents: Vec<SubagentInfo>,
    #[serde(default)]
    pub shells: Vec<ShellInfo>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerInfo>,
    pub created_at: i64,
    pub status: SessionStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedThread {
    pub provider: Provider,
    pub provider_session_id: String,
    pub synced_events: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommandInfo {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub argument_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerInfo {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpAction {
    Refresh,
    Reconnect { server: String },
    Authenticate { server: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsageInfo {
    pub used_tokens: u64,
    #[serde(default)]
    pub window_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentInfo {
    pub id: String,
    pub description: String,
    pub status: SubagentStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellStatus {
    Running,
    Completed,
    Failed,
    Killed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellInfo {
    pub id: String,
    pub command: String,
    pub status: ShellStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    AwaitingPermission,
    Failed(String),
    Exited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Command,
    FileEdit,
    FileRead,
    Search,
    Web,
    Mcp { server: String, tool: String },
    Image,
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    Allow,
    AllowForSession,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionTrigger {
    Manual,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    UsageLimit,
    PromptTooLong,
    Auth,
    ProviderError,
    TransportError,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RateLimitWindow {
    pub utilization: f32,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub question: String,
    #[serde(default)]
    pub header: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    SessionStarted {
        provider_session_id: String,
        model: Option<String>,
    },
    UserMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<String>,
    },
    TurnStarted,
    TurnCompleted {
        usage: Option<Usage>,
        cost_usd: Option<f64>,
    },
    TurnInterrupted,
    Exited {
        code: Option<i32>,
    },
    AssistantTextDelta {
        message_id: String,
        text: String,
    },
    AssistantMessage {
        message_id: String,
        text: String,
    },
    Reasoning {
        message_id: String,
        text: Option<String>,
        tokens: Option<u64>,
    },
    ToolCall {
        call_id: String,
        kind: ToolKind,
        title: String,
        input: Value,
    },
    ToolOutputDelta {
        call_id: String,
        text: String,
    },
    ToolResult {
        call_id: String,
        output: String,
        is_error: bool,
    },
    PermissionRequested {
        request_id: String,
        call_id: Option<String>,
        kind: ToolKind,
        title: String,
        detail: String,
    },
    PermissionResolved {
        request_id: String,
        decision: PermissionDecision,
    },
    RateLimit {
        utilization: f32,
        resets_at: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seven_day: Option<RateLimitWindow>,
    },
    CommandsAvailable {
        commands: Vec<SlashCommandInfo>,
    },
    ContextUsage {
        used_tokens: u64,
        window_tokens: Option<u64>,
    },
    SubagentsChanged {
        subagents: Vec<SubagentInfo>,
    },
    ShellsChanged {
        shells: Vec<ShellInfo>,
    },
    McpServersChanged {
        servers: Vec<McpServerInfo>,
    },
    McpAuthRequired {
        server: String,
        url: String,
    },
    SubagentEvent {
        parent_id: String,
        event: Box<SessionEvent>,
    },
    Error {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class: Option<ErrorClass>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<i64>,
    },
    TodoList {
        items: Vec<TodoItem>,
    },
    ProposedPlan {
        text: String,
    },
    Compacted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<CompactionTrigger>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pre_tokens: Option<u64>,
    },
    CompactionStarted {
        trigger: CompactionTrigger,
    },
    HookPhase {
        hook: Option<String>,
    },
    Notice {
        text: String,
    },
    PromptSuggestion {
        text: String,
    },
    TitleGenerated {
        title: String,
    },
    Checkpoint {
        turn: usize,
        files: usize,
        added: usize,
        removed: usize,
    },
    QuestionRequested {
        request_id: String,
        questions: Vec<Question>,
    },
    QuestionResolved {
        request_id: String,
    },
    // Internal: everything before it can be stored, and `state` rebuilds the driver from there.
    #[serde(skip)]
    RelayCursor {
        seq: u64,
        state: Value,
    },
}

pub type CommitCursor = std::sync::Arc<dyn Fn(u64, Value) + Send + Sync>;

impl SessionEvent {
    // Driver startup and reconnects also emit events; those must not refresh the age of a chat.
    pub fn is_interaction(&self) -> bool {
        match self {
            SessionEvent::UserMessage { .. }
            | SessionEvent::AssistantMessage { .. }
            | SessionEvent::ToolCall { .. }
            | SessionEvent::PermissionRequested { .. }
            | SessionEvent::QuestionRequested { .. } => true,
            SessionEvent::SubagentEvent { event, .. } => event.is_interaction(),
            _ => false,
        }
    }

    pub fn absorb_reasoning(&mut self, next: &SessionEvent) -> bool {
        let (
            SessionEvent::Reasoning { message_id, text, tokens },
            SessionEvent::Reasoning { message_id: next_id, text: next_text, tokens: next_tokens },
        ) = (self, next)
        else {
            return false;
        };
        if message_id != next_id {
            return false;
        }
        if let Some(next_text) = next_text {
            text.get_or_insert_with(String::new).push_str(next_text);
        }
        if next_tokens.is_some() {
            *tokens = *next_tokens;
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Ask,
    AcceptEdits,
    Auto,
    Bypass,
    Plan,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" => Some(Self::Xhigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkSpec {
    pub thread_id: String,
    pub turn_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartRequest {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub resume: Option<String>,
    pub effort: Option<Effort>,
    pub permission_mode: PermissionMode,
    pub fast: bool,
    #[serde(skip)]
    pub env: Vec<(OsString, OsString)>,
    pub append_system_prompt: Option<String>,
    pub fork: Option<ForkSpec>,
    // Codex keeps this request in its relay state, which an older version may have written.
    #[serde(default)]
    pub remote_control: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInput {
    pub text: String,
    pub images: Vec<PathBuf>,
    pub selection: TurnSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSelection {
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub permission_mode: PermissionMode,
    pub fast: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRequest {
    pub text: String,
    pub images: Vec<PathBuf>,
    pub provider: Provider,
    pub account: Option<String>,
    pub selection: TurnSelection,
}

impl TurnRequest {
    pub fn into_input(self) -> UserInput {
        UserInput {
            text: self.text,
            images: self.images,
            selection: self.selection,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSelection {
    pub provider: Provider,
    pub account: Option<String>,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub permission_mode: PermissionMode,
    pub fast: bool,
}

impl AgentSelection {
    // A custom endpoint is picked as a model but owns its credentials, so switching endpoints must restart like an account switch.
    pub fn account_for_provider(&self) -> Option<String> {
        match self.provider {
            Provider::Custom => self.model.clone(),
            _ => self.account.clone(),
        }
    }

    pub fn into_turn(self, text: String, images: Vec<PathBuf>) -> TurnRequest {
        TurnRequest {
            text,
            images,
            provider: self.provider,
            account: self.account_for_provider(),
            selection: TurnSelection {
                model: self.model,
                effort: self.effort,
                permission_mode: self.permission_mode,
                fast: self.fast,
            },
        }
    }
}

pub fn image_mime_type(path: &std::path::Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

#[derive(Debug)]
pub enum DriverCommand {
    Send(UserInput),
    Steer(UserInput),
    Interrupt,
    ResolvePermission {
        request_id: String,
        decision: PermissionDecision,
        mode: Option<PermissionMode>,
        message: Option<String>,
    },
    AnswerQuestion {
        request_id: String,
        answers: Vec<(String, Vec<String>)>,
    },
    Shutdown,
    RollbackConversation {
        turn_index: usize,
    },
    Compact,
    Mcp(McpAction),
    RemoteControl(bool),
}

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("driver unavailable: {0}")]
    Unavailable(String),
    #[error("driver session has stopped")]
    Disconnected,
}

pub trait Driver {
    fn start(&self, request: StartRequest) -> Result<DriverSession, DriverError>;
}

pub struct DriverSession {
    pub events: Receiver<SessionEvent>,
    commands: Sender<DriverCommand>,
    pinned_model: Option<String>,
    judge: Option<judge::JudgeHandle>,
    pub commit_cursor: Option<CommitCursor>,
}

impl DriverSession {
    pub fn new(events: Receiver<SessionEvent>, commands: Sender<DriverCommand>) -> Self {
        Self { events, commands, pinned_model: None, judge: None, commit_cursor: None }
    }

    // Every turn carries this model instead of the picked one, so the driver never asks the CLI to switch.
    pub fn pin_model(mut self, model: String) -> Self {
        self.pinned_model = Some(model);
        self
    }

    fn with_pinned_model(&self, mut input: UserInput) -> UserInput {
        if let Some(model) = &self.pinned_model {
            input.selection.model = Some(model.clone());
        }
        if let Some(judge) = &self.judge {
            judge.record_request(&input.text);
            input.selection.permission_mode = judge.cli_mode(input.selection.permission_mode);
        }
        input
    }

    pub fn send(&self, input: UserInput) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::Send(self.with_pinned_model(input)))
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn interrupt(&self) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::Interrupt)
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn resolve_permission(
        &self,
        request_id: String,
        decision: PermissionDecision,
        mode: Option<PermissionMode>,
        message: Option<String>,
    ) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::ResolvePermission {
                request_id,
                decision,
                mode: mode.map(|mode| self.judge.as_ref().map_or(mode, |judge| judge.cli_mode(mode))),
                message,
            })
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn answer_question(
        &self,
        request_id: String,
        answers: Vec<(String, Vec<String>)>,
    ) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::AnswerQuestion { request_id, answers })
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn steer(&self, input: UserInput) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::Steer(self.with_pinned_model(input)))
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn shutdown(&self) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::Shutdown)
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn rollback_conversation(&self, turn_index: usize) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::RollbackConversation { turn_index })
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn compact(&self) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::Compact)
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn mcp(&self, action: McpAction) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::Mcp(action))
            .map_err(|_| DriverError::Disconnected)
    }

    pub fn set_remote_control(&self, enabled: bool) -> Result<(), DriverError> {
        self.commands
            .send(DriverCommand::RemoteControl(enabled))
            .map_err(|_| DriverError::Disconnected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reasoning(id: &str, text: Option<&str>, tokens: Option<u64>) -> SessionEvent {
        SessionEvent::Reasoning { message_id: id.into(), text: text.map(Into::into), tokens }
    }

    #[test]
    fn image_markers_are_stripped_and_lookalikes_kept() {
        assert_eq!(strip_image_markers("fix [Image #1] and [Image #12]"), "fix  and ");
        assert_eq!(strip_image_markers("[Image #x] [Image #1"), "[Image #x] [Image #1");
    }

    #[test]
    fn absorb_reasoning_concatenates_text_and_keeps_latest_tokens() {
        let mut event = reasoning("m", None, Some(5));
        assert!(event.absorb_reasoning(&reasoning("m", Some("ab"), None)));
        assert!(event.absorb_reasoning(&reasoning("m", Some("c"), Some(9))));
        assert!(event.absorb_reasoning(&reasoning("m", None, None)));
        assert_eq!(event, reasoning("m", Some("abc"), Some(9)));
    }

    #[test]
    fn absorb_reasoning_rejects_other_messages_and_event_kinds() {
        let mut event = reasoning("m", Some("a"), None);
        assert!(!event.absorb_reasoning(&reasoning("n", Some("b"), None)));
        assert!(!event.absorb_reasoning(&SessionEvent::TurnStarted));
        assert_eq!(event, reasoning("m", Some("a"), None));
    }

    #[test]
    fn custom_endpoint_is_its_own_account() {
        let selection = AgentSelection {
            provider: Provider::Custom,
            account: Some("ignored".into()),
            model: Some("qwen-local".into()),
            effort: None,
            permission_mode: PermissionMode::Auto,
            fast: false,
        };
        assert_eq!(serde_json::to_value(Provider::Custom).unwrap(), "custom");
        assert_eq!(selection.clone().into_turn(String::new(), Vec::new()).account.as_deref(), Some("qwen-local"));
        let claude = AgentSelection { provider: Provider::Claude, ..selection };
        assert_eq!(claude.account_for_provider().as_deref(), Some("ignored"));
    }

    #[test]
    fn pinned_model_replaces_the_picked_model_on_send_and_steer() {
        let (_events_tx, events_rx) = std::sync::mpsc::channel();
        let (commands_tx, commands_rx) = std::sync::mpsc::channel();
        let session = DriverSession::new(events_rx, commands_tx).pin_model("endpoint-model".into());
        let input = UserInput {
            text: "hi".into(),
            images: Vec::new(),
            selection: TurnSelection {
                model: Some("endpoint-id".into()),
                effort: None,
                permission_mode: PermissionMode::Auto,
                fast: false,
            },
        };
        session.send(input.clone()).unwrap();
        session.steer(input).unwrap();
        for command in commands_rx.try_iter() {
            match command {
                DriverCommand::Send(sent) | DriverCommand::Steer(sent) => {
                    assert_eq!(sent.selection.model.as_deref(), Some("endpoint-model"));
                }
                _ => panic!("unexpected command"),
            }
        }
    }

    #[test]
    fn new_variants_serialize_to_the_typescript_shapes() {
        let json = |event: SessionEvent| serde_json::to_value(event).unwrap();
        assert_eq!(
            json(SessionEvent::ToolCall {
                call_id: "c".into(),
                kind: ToolKind::Mcp { server: "s".into(), tool: "t".into() },
                title: "t".into(),
                input: serde_json::json!({}),
            })["kind"],
            serde_json::json!({"mcp": {"server": "s", "tool": "t"}})
        );
        assert_eq!(serde_json::to_value(ToolKind::Image).unwrap(), serde_json::json!("image"));
        assert_eq!(
            json(SessionEvent::TodoList {
                items: vec![TodoItem { text: "a".into(), status: TodoStatus::InProgress }]
            }),
            serde_json::json!({"type": "todo_list", "items": [{"text": "a", "status": "in_progress"}]})
        );
        assert_eq!(
            json(SessionEvent::Error { message: "m".into(), class: Some(ErrorClass::PromptTooLong), resets_at: None }),
            serde_json::json!({"type": "error", "message": "m", "class": "prompt_too_long"})
        );
        assert_eq!(
            json(SessionEvent::Compacted { trigger: None, pre_tokens: Some(5) }),
            serde_json::json!({"type": "compacted", "pre_tokens": 5})
        );
        assert_eq!(
            json(SessionEvent::PromptSuggestion { text: "run it".into() }),
            serde_json::json!({"type": "prompt_suggestion", "text": "run it"})
        );
        assert_eq!(
            json(SessionEvent::RateLimit { utilization: 0.5, resets_at: None, seven_day: None }),
            serde_json::json!({"type": "rate_limit", "utilization": 0.5, "resets_at": null})
        );
        assert_eq!(
            json(SessionEvent::QuestionRequested {
                request_id: "q".into(),
                questions: vec![Question {
                    id: None,
                    question: "Which one?".into(),
                    header: "Pick".into(),
                    options: vec![QuestionOption { label: "Red".into(), description: None }],
                    multi_select: false,
                }],
            }),
            serde_json::json!({
                "type": "question_requested",
                "request_id": "q",
                "questions": [{"question": "Which one?", "header": "Pick", "options": [{"label": "Red"}], "multi_select": false}]
            })
        );
        assert_eq!(
            json(SessionEvent::QuestionResolved { request_id: "q".into() }),
            serde_json::json!({"type": "question_resolved", "request_id": "q"})
        );
    }

    #[test]
    fn event_serde_round_trip() {
        let events = [
            SessionEvent::SessionStarted {
                provider_session_id: "id".into(),
                model: Some("model".into()),
            },
            SessionEvent::UserMessage {
                text: "hello".into(),
                images: vec!["C:/tmp/a.png".into()],
            },
            SessionEvent::TurnStarted,
            SessionEvent::TurnCompleted {
                usage: Some(Usage {
                    input_tokens: 1,
                    output_tokens: 2,
                    cache_read_tokens: 3,
                    cache_write_tokens: 4,
                }),
                cost_usd: Some(0.5),
            },
            SessionEvent::TurnInterrupted,
            SessionEvent::Exited { code: Some(0) },
            SessionEvent::AssistantTextDelta {
                message_id: "m".into(),
                text: "delta".into(),
            },
            SessionEvent::AssistantMessage {
                message_id: "m".into(),
                text: "final".into(),
            },
            SessionEvent::Reasoning {
                message_id: "m".into(),
                text: None,
                tokens: Some(9),
            },
            SessionEvent::ToolCall {
                call_id: "c".into(),
                kind: ToolKind::Mcp {
                    server: "srv".into(),
                    tool: "tool".into(),
                },
                title: "tool".into(),
                input: serde_json::json!({"x": 1}),
            },
            SessionEvent::ToolOutputDelta {
                call_id: "c".into(),
                text: "delta".into(),
            },
            SessionEvent::ToolResult {
                call_id: "c".into(),
                output: "result".into(),
                is_error: false,
            },
            SessionEvent::PermissionRequested {
                request_id: "r".into(),
                call_id: Some("c".into()),
                kind: ToolKind::Image,
                title: "run".into(),
                detail: "detail".into(),
            },
            SessionEvent::PermissionResolved {
                request_id: "r".into(),
                decision: PermissionDecision::AllowForSession,
            },
            SessionEvent::RateLimit {
                utilization: 0.5,
                resets_at: Some(123),
                seven_day: Some(RateLimitWindow {
                    utilization: 0.25,
                    resets_at: Some(456),
                }),
            },
            SessionEvent::CommandsAvailable {
                commands: vec![SlashCommandInfo {
                    name: "/help".into(),
                    description: Some("Show help".into()),
                    argument_hint: None,
                }],
            },
            SessionEvent::ContextUsage {
                used_tokens: 1000,
                window_tokens: Some(200000),
            },
            SessionEvent::SubagentsChanged {
                subagents: vec![SubagentInfo {
                    id: "s1".into(),
                    description: "scan repo".into(),
                    status: SubagentStatus::Running,
                }],
            },
            SessionEvent::ShellsChanged {
                shells: vec![ShellInfo {
                    id: "sh1".into(),
                    command: "sleep 1".into(),
                    status: ShellStatus::Running,
                    output_file: None,
                }],
            },
            SessionEvent::Error {
                message: "error".into(),
                class: Some(ErrorClass::UsageLimit),
                resets_at: Some(999),
            },
            SessionEvent::TodoList {
                items: vec![
                    TodoItem {
                        text: "step one".into(),
                        status: TodoStatus::Completed,
                    },
                    TodoItem {
                        text: "step two".into(),
                        status: TodoStatus::InProgress,
                    },
                ],
            },
            SessionEvent::ProposedPlan {
                text: "the plan".into(),
            },
            SessionEvent::Compacted {
                trigger: Some(CompactionTrigger::Auto),
                pre_tokens: Some(180000),
            },
            SessionEvent::Notice {
                text: "model rerouted".into(),
            },
            SessionEvent::QuestionRequested {
                request_id: "q".into(),
                questions: vec![Question {
                    id: Some("q1".into()),
                    question: "Which one?".into(),
                    header: "Pick".into(),
                    options: vec![QuestionOption {
                        label: "Red".into(),
                        description: Some("warm".into()),
                    }],
                    multi_select: true,
                }],
            },
            SessionEvent::QuestionResolved {
                request_id: "q".into(),
            },
        ];
        for event in events {
            let json = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<SessionEvent>(&json).unwrap(), event);
        }
    }
}
