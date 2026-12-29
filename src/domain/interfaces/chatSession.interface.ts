export type ChatProvider = 'codex' | 'claude' | 'custom' | 'antigravity';

export type ChatEffort = 'low' | 'medium' | 'high' | 'xhigh' | 'max';

export type ChatPermissionMode = 'ask' | 'accept_edits' | 'auto' | 'bypass' | 'plan';

export type ChatSteerKind = 'native' | 'interrupt';

export type ChatPermissionDecision = 'allow' | 'allow_for_session' | 'deny';

export type ChatToolKind = 'command' | 'file_edit' | 'file_read' | 'search' | 'web' | 'image' | { mcp: { server: string; tool: string } } | { other: string };

export type ChatSessionStatus = 'idle' | 'running' | 'awaiting_permission' | 'exited' | { failed: string };

export interface ChatUsage {
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
}

export interface ChatSlashCommand {
  name: string;
  description: string | null;
  argument_hint: string | null;
}

export interface ChatContextUsage {
  used_tokens: number;
  window_tokens: number | null;
}

export type ChatSubagentStatus = 'running' | 'completed' | 'failed';

export interface ChatSubagent {
  id: string;
  description: string;
  status: ChatSubagentStatus;
}

export type ChatTodoStatus = 'pending' | 'in_progress' | 'completed';

export interface ChatTodoItem {
  text: string;
  status: ChatTodoStatus;
}

export interface ChatFileStat {
  path: string;
  added: number;
  removed: number;
}

export interface ChatTurnFiles {
  turn: number;
  files: ChatFileStat[];
}

export type ChatCompactionTrigger = 'manual' | 'auto';

export interface ChatQuestionOption {
  label: string;
  description?: string;
}

export interface ChatQuestion {
  id?: string;
  question: string;
  header: string;
  options?: ChatQuestionOption[];
  multi_select: boolean;
}

export type ChatErrorClass = 'usage_limit' | 'prompt_too_long' | 'auth' | 'provider_error' | 'transport_error' | 'unknown';

export interface ChatRateLimitWindow {
  utilization: number;
  resets_at: number | null;
}

export type ChatShellStatus = 'running' | 'completed' | 'failed' | 'killed';

export interface ChatShell {
  id: string;
  command: string;
  status: ChatShellStatus;
  output_file?: string;
}

export interface ChatParkedThread {
  provider: ChatProvider;
  provider_session_id: string;
  synced_events: number;
}

export interface ChatMcpServer {
  name: string;
  status: string;
  scope: string | null;
  error: string | null;
  tools: string[];
}

export type ChatMcpAction = { kind: 'refresh' } | { kind: 'reconnect'; server: string } | { kind: 'authenticate'; server: string };

export interface ChatSession {
  id: string;
  provider: ChatProvider;
  cwd: string;
  title: string;
  provider_session_id: string | null;
  model: string | null;
  account?: string | null;
  effort?: ChatEffort | null;
  permission_mode?: ChatPermissionMode | null;
  parked_threads?: ChatParkedThread[];
  fast?: boolean;
  commands?: ChatSlashCommand[];
  context?: ChatContextUsage | null;
  subagents?: ChatSubagent[];
  shells?: ChatShell[];
  mcp_servers?: ChatMcpServer[];
  created_at: number;
  status: ChatSessionStatus;
}

export type ChatSessionEvent =
  | { type: 'session_started'; provider_session_id: string; model: string | null }
  | { type: 'user_message'; text: string; images?: string[] }
  | { type: 'turn_started' }
  | { type: 'turn_completed'; usage: ChatUsage | null; cost_usd: number | null }
  | { type: 'turn_interrupted' }
  | { type: 'exited'; code: number | null }
  | { type: 'assistant_text_delta'; message_id: string; text: string }
  | { type: 'assistant_message'; message_id: string; text: string }
  | { type: 'reasoning'; message_id: string; text: string | null; tokens: number | null }
  | { type: 'tool_call'; call_id: string; kind: ChatToolKind; title: string; input: unknown }
  | { type: 'tool_output_delta'; call_id: string; text: string }
  | { type: 'tool_result'; call_id: string; output: string; is_error: boolean }
  | {
      type: 'permission_requested';
      request_id: string;
      call_id: string | null;
      kind: ChatToolKind;
      title: string;
      detail: string;
    }
  | { type: 'permission_resolved'; request_id: string; decision: ChatPermissionDecision }
  | { type: 'rate_limit'; utilization: number; resets_at: number | null; seven_day?: ChatRateLimitWindow | null }
  | { type: 'commands_available'; commands: ChatSlashCommand[] }
  | { type: 'context_usage'; used_tokens: number; window_tokens: number | null }
  | { type: 'subagents_changed'; subagents: ChatSubagent[] }
  | { type: 'shells_changed'; shells: ChatShell[] }
  | { type: 'mcp_servers_changed'; servers: ChatMcpServer[] }
  | { type: 'mcp_auth_required'; server: string; url: string }
  | { type: 'subagent_event'; parent_id: string; event: ChatSessionEvent }
  | { type: 'todo_list'; items: ChatTodoItem[] }
  | { type: 'proposed_plan'; text: string }
  | { type: 'compaction_started'; trigger: ChatCompactionTrigger }
  | { type: 'compacted'; trigger?: ChatCompactionTrigger | null; pre_tokens?: number | null }
  | { type: 'hook_phase'; hook: string | null }
  | { type: 'notice'; text: string }
  | { type: 'title_generated'; title: string }
  | { type: 'prompt_suggestion'; text: string }
  | { type: 'question_requested'; request_id: string; questions: ChatQuestion[] }
  | { type: 'question_resolved'; request_id: string }
  | { type: 'error'; message: string; class?: ChatErrorClass | null; resets_at?: number | null }
  | { type: 'checkpoint'; turn: number; files: number; added: number; removed: number };

export interface ChatWireEvent {
  seq?: number;
  at?: number;
  event: ChatSessionEvent;
}

export interface ChatAgentSelection {
  provider: ChatProvider;
  account?: string | null;
  model?: string | null;
  effort?: ChatEffort | null;
  permissionMode: ChatPermissionMode;
  fast?: boolean;
}

export interface ChatOpenFrame {
  type: 'open';
  sessionId?: string;
  cwd: string;
  tileId?: string;
  selection?: ChatAgentSelection;
  resume?: { provider: ChatProvider; providerSessionId: string };
  afterSeq?: number;
}

export interface ChatSendFrame {
  type: 'send';
  text: string;
  images: string[];
  selection: ChatAgentSelection;
}

export interface ChatInterruptFrame {
  type: 'interrupt';
}

export interface ChatTakeBackFrame {
  type: 'take_back';
}

export interface ChatPermissionFrame {
  type: 'permission';
  requestId: string;
  decision: 'allow' | 'allowForSession' | 'deny';
  mode?: ChatPermissionMode;
  message?: string;
}

export interface ChatAnswerFrame {
  type: 'answer';
  requestId: string;
  answers: Record<string, string[]>;
}

export interface ChatQueueRemoveFrame {
  type: 'queue_remove';
  id: string;
}

export interface ChatQueueEditFrame {
  type: 'queue_edit';
  id: string;
  text: string;
}

export interface ChatQueueSteerFrame {
  type: 'queue_steer';
  id: string;
}

export interface ChatSteerFrame {
  type: 'steer';
  text: string;
  images?: string[];
}

export interface ChatStopFrame {
  type: 'stop';
}

export interface ChatRevertFrame {
  type: 'revert';
  turn: number;
  restore: 'files' | 'conversation' | 'both';
}

export interface ChatCompactFrame {
  type: 'compact';
}

export interface ChatForkFrame {
  type: 'fork';
  turn: number;
}

export interface ChatMcpFrame {
  type: 'mcp';
  action: ChatMcpAction;
}

export type ChatClientFrame =
  | ChatOpenFrame
  | ChatSendFrame
  | ChatInterruptFrame
  | ChatTakeBackFrame
  | ChatPermissionFrame
  | ChatAnswerFrame
  | ChatQueueRemoveFrame
  | ChatQueueEditFrame
  | ChatQueueSteerFrame
  | ChatSteerFrame
  | ChatStopFrame
  | ChatRevertFrame
  | ChatCompactFrame
  | ChatMcpFrame
  | ChatForkFrame;

export interface ChatQueuedPrompt {
  id: string;
  text: string;
  images: string[];
}

export interface ChatSnapshotFrame {
  type: 'snapshot';
  session: ChatSession;
  events: ChatWireEvent[];
  queued: number;
  queue: ChatQueuedPrompt[];
  full: boolean;
}

export interface ChatEventsFrame {
  type: 'events';
  events: ChatWireEvent[];
}

export interface ChatSessionFrame {
  type: 'session';
  session: ChatSession;
  queued: number;
  queue: ChatQueuedPrompt[];
}

export interface ChatErrorFrame {
  type: 'error';
  message: string;
}

export interface ChatRevertedFrame {
  type: 'reverted';
  turn: number;
  prompt: string;
  images?: string[];
}

export interface ChatForkedFrame {
  type: 'forked';
  sessionId: string;
}

export interface ChatNewChatFrame {
  type: 'new_chat';
  sessionId: string;
}

export type ChatServerFrame =
  | ChatSnapshotFrame
  | ChatEventsFrame
  | ChatSessionFrame
  | ChatErrorFrame
  | ChatNewChatFrame
  | ChatRevertedFrame
  | ChatForkedFrame;

export interface ChatCatalogModel {
  id: string;
  label: string;
  efforts?: ChatEffort[];
  defaultEffort?: ChatEffort | null;
  contextWindow?: number | null;
  section?: 'main' | 'more';
  fast?: boolean;
}

export interface ChatCatalogAccount {
  id: string;
  label: string;
  isDefault: boolean;
}

export type ChatConversationRollback = 'native' | 'handoff' | 'unsupported';

export interface ChatCatalogProvider {
  provider: ChatProvider;
  label: string;
  models: ChatCatalogModel[];
  defaultModel?: string | null;
  accounts: ChatCatalogAccount[];
  conversationRollback?: ChatConversationRollback;
  permissionModes: ChatPermissionMode[];
  steer: ChatSteerKind;
  compact: boolean;
}

export interface ChatCatalog {
  providers: ChatCatalogProvider[];
  refreshError?: string;
}

export interface ChatPrefs {
  favorites: string[];
  lastSelection?: ChatAgentSelection;
  idleCompact?: Record<string, boolean>;
  remoteControl?: boolean;
}

export type ChatSearchRole = 'user' | 'assistant';

export interface ChatSearchHit {
  sessionId: string;
  title: string;
  provider: ChatProvider;
  cwd: string;
  seq: number;
  role: ChatSearchRole;
  /** Message excerpt with matches wrapped in \u0001 (open) and \u0002 (close) markers. */
  snippet: string;
  at: number;
}

export interface ChatHistoryEntry {
  provider: ChatProvider;
  providerSessionId: string;
  title: string;
  updatedAt: number;
}

export interface SharedDraft {
  at: number;
  text: string;
}
