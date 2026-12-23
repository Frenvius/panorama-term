import type {
  ChatCompactionTrigger,
  ChatContextUsage,
  ChatErrorClass,
  ChatMcpServer,
  ChatPermissionDecision,
  ChatQuestion,
  ChatRateLimitWindow,
  ChatSessionEvent,
  ChatShell,
  ChatSlashCommand,
  ChatSubagent,
  ChatTodoItem,
  ChatToolKind,
  ChatUsage,
  ChatWireEvent
} from '~/domain/interfaces/chatSession.interface';

export interface ChatCheckpoint {
  turn: number;
  files: number;
  added: number;
  removed: number;
}

export interface ChatTurnRateLimit {
  utilization: number;
  resetsAt: number | null;
  sevenDay: ChatRateLimitWindow | null;
}

export type ChatLogRow =
  | { id: string; kind: 'user'; text: string; images: string[]; turn: number; at: number | null }
  | { id: string; kind: 'assistant'; messageId: string; text: string; streaming: boolean }
  | { id: string; kind: 'reasoning'; messageId: string; text: string | null; tokens: number | null }
  | {
      id: string;
      kind: 'tool';
      callId: string;
      toolKind: ChatToolKind;
      title: string;
      input: unknown;
      output: string;
      status: 'running' | 'ok' | 'error';
    }
  | {
      id: string;
      kind: 'permission';
      requestId: string;
      callId: string | null;
      toolKind: ChatToolKind;
      title: string;
      detail: string;
      decision: ChatPermissionDecision | null;
    }
  | {
      id: string;
      kind: 'turn';
      turn: number;
      usage: ChatUsage | null;
      costUsd: number | null;
      rateLimit: ChatTurnRateLimit | null;
      checkpoint: ChatCheckpoint | null;
      startedAt: number | null;
      completedAt: number | null;
    }
  | { id: string; kind: 'interrupted'; startedAt: number | null; completedAt: number | null }
  | { id: string; kind: 'error'; message: string; errorClass: ChatErrorClass | null; resetsAt: number | null }
  | { id: string; kind: 'todo'; items: ChatTodoItem[] }
  | { id: string; kind: 'plan'; text: string }
  | { id: string; kind: 'compacted'; trigger: ChatCompactionTrigger | null; preTokens: number | null }
  | { id: string; kind: 'notice'; text: string }
  | { id: string; kind: 'question'; requestId: string; questions: ChatQuestion[]; resolved: boolean };

export interface TurnStamp {
  startedAt: number | null;
  completedAt: number | null;
  open?: boolean;
}

export const pushTurnStamp = (stamps: TurnStamp[], stamp: TurnStamp): TurnStamp[] => {
  const last = stamps[stamps.length - 1];
  if (!last?.open) return [...stamps, stamp];
  if (stamp.open) return [...stamps.slice(0, -1), stamp];
  return [...stamps.slice(0, -1), { startedAt: last.startedAt, completedAt: stamp.completedAt }];
};

export const appendChatEvent = (events: ChatSessionEvent[], event: ChatSessionEvent): ChatSessionEvent[] => {
  const last = events[events.length - 1];
  if (event.type === 'assistant_text_delta' && last?.type === 'assistant_text_delta' && last.message_id === event.message_id) {
    const merged: ChatSessionEvent = { ...last, text: last.text + event.text };
    return [...events.slice(0, -1), merged];
  }
  return [...events, event];
};

interface RowsCache {
  events: ChatSessionEvent[];
  stamps: TurnStamp[] | undefined;
  rows: ChatLogRow[];
}

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const sameValue = (left: unknown, right: unknown): boolean => {
  if (Array.isArray(left) && Array.isArray(right)) {
    return left.length === right.length && left.every((item, index) => sameValue(item, right[index]));
  }
  if (isPlainObject(left) && isPlainObject(right)) {
    const keys = Object.keys(left);
    return keys.length === Object.keys(right).length && keys.every((key) => Object.is(left[key], right[key]));
  }
  return Object.is(left, right);
};

const sameRow = (left: ChatLogRow, right: ChatLogRow): boolean => {
  if (left === right) return true;
  if (left.id !== right.id || left.kind !== right.kind) return false;
  const keys = Object.keys(left);
  if (keys.length !== Object.keys(right).length) return false;
  return keys.every((key) => sameValue((left as Record<string, unknown>)[key], (right as Record<string, unknown>)[key]));
};

const reuseRows = (rows: ChatLogRow[], previous: ChatLogRow[] | null): ChatLogRow[] => {
  if (previous === null) return rows;
  const byId = new Map(previous.map((row): [string, ChatLogRow] => [row.id, row]));
  return rows.map((row) => {
    const old = byId.get(row.id);
    return old !== undefined && sameRow(old, row) ? old : row;
  });
};

export type ChatRowsBuilder = (events: ChatSessionEvent[], stamps?: TurnStamp[]) => ChatLogRow[];

export const createChatRowsBuilder = (): ChatRowsBuilder => {
  let cache: RowsCache | null = null;
  return (events, stamps) => {
    if (cache !== null && cache.events === events && cache.stamps === stamps) return cache.rows;
    const rows = reuseRows(computeChatRows(events, stamps), cache?.rows ?? null);
    cache = { events, stamps, rows };
    return rows;
  };
};

export const buildChatRows: ChatRowsBuilder = createChatRowsBuilder();

const computeChatRows = (events: ChatSessionEvent[], stamps?: TurnStamp[]): ChatLogRow[] => {
  const rows: ChatLogRow[] = [];
  const byMessage = new Map<string, number>();
  const byCall = new Map<string, number>();
  const byReasoning = new Map<string, number>();
  const byRequest = new Map<string, number>();
  const byTodo = new Map<number, number>();
  const byPlan = new Map<number, number>();
  let pendingRateLimit: ChatTurnRateLimit | null = null;
  let pendingCheckpoint: ChatCheckpoint | null = null;
  let turnIndex = 0;
  let userTurn = 0;

  for (const event of events) {
    switch (event.type) {
      case 'user_message':
        rows.push({
          id: `u${rows.length}`,
          kind: 'user',
          text: event.text,
          images: event.images ?? [],
          turn: userTurn,
          at: stamps?.[turnIndex]?.startedAt ?? null
        });
        userTurn++;
        break;
      case 'assistant_text_delta': {
        const existing = byMessage.get(event.message_id);
        if (existing !== undefined) {
          const row = rows[existing];
          if (row.kind === 'assistant') rows[existing] = { ...row, text: row.text + event.text };
        } else {
          byMessage.set(event.message_id, rows.length);
          rows.push({ id: `a${event.message_id}`, kind: 'assistant', messageId: event.message_id, text: event.text, streaming: true });
        }
        break;
      }
      case 'assistant_message': {
        const existing = byMessage.get(event.message_id);
        const row: ChatLogRow = { id: `a${event.message_id}`, kind: 'assistant', messageId: event.message_id, text: event.text, streaming: false };
        if (existing !== undefined) {
          rows[existing] = row;
          break;
        }
        const interruptedAt = rows.length - 1;
        if (rows[interruptedAt]?.kind === 'interrupted') {
          byMessage.set(event.message_id, interruptedAt);
          rows.splice(interruptedAt, 0, row);
          break;
        }
        byMessage.set(event.message_id, rows.length);
        rows.push(row);
        break;
      }
      case 'reasoning': {
        const existing = byReasoning.get(event.message_id);
        const row = existing === undefined ? undefined : rows[existing];
        if (existing !== undefined && row?.kind === 'reasoning') {
          const text = event.text === null ? row.text : (row.text ?? '') + event.text;
          rows[existing] = { ...row, text, tokens: event.tokens ?? row.tokens };
          break;
        }
        byReasoning.set(event.message_id, rows.length);
        rows.push({ id: `r${event.message_id}`, kind: 'reasoning', messageId: event.message_id, text: event.text, tokens: event.tokens });
        break;
      }
      case 'tool_call': {
        byCall.set(event.call_id, rows.length);
        rows.push({
          id: `t${event.call_id}`,
          kind: 'tool',
          callId: event.call_id,
          toolKind: event.kind,
          title: event.title,
          input: event.input,
          output: '',
          status: 'running'
        });
        break;
      }
      case 'tool_output_delta': {
        const index = byCall.get(event.call_id);
        if (index !== undefined) {
          const row = rows[index];
          if (row.kind === 'tool') rows[index] = { ...row, output: row.output + event.text };
        }
        break;
      }
      case 'tool_result': {
        const index = byCall.get(event.call_id);
        if (index !== undefined) {
          const row = rows[index];
          if (row.kind === 'tool') rows[index] = { ...row, output: event.output, status: event.is_error ? 'error' : 'ok' };
        }
        break;
      }
      case 'permission_requested': {
        byRequest.set(event.request_id, rows.length);
        rows.push({
          id: `p${event.request_id}`,
          kind: 'permission',
          requestId: event.request_id,
          callId: event.call_id,
          toolKind: event.kind,
          title: event.title,
          detail: event.detail,
          decision: null
        });
        break;
      }
      case 'permission_resolved': {
        const index = byRequest.get(event.request_id);
        if (index !== undefined) {
          const row = rows[index];
          if (row.kind === 'permission') rows[index] = { ...row, decision: event.decision };
        }
        break;
      }
      case 'turn_completed': {
        const stamp = stamps?.[turnIndex] ?? null;
        const previous = rows[rows.length - 1];
        if (previous?.kind === 'turn' || previous?.kind === 'interrupted') {
          turnIndex++;
          break;
        }
        const turn = userTurn - 1;
        const checkpoint = pendingCheckpoint !== null && pendingCheckpoint.turn === turn ? pendingCheckpoint : null;
        pendingCheckpoint = null;
        rows.push({
          id: `f${rows.length}`,
          kind: 'turn',
          turn,
          usage: event.usage,
          costUsd: event.cost_usd,
          rateLimit: pendingRateLimit,
          checkpoint,
          startedAt: stamp?.startedAt ?? null,
          completedAt: stamp?.completedAt ?? null
        });
        pendingRateLimit = null;
        turnIndex++;
        break;
      }
      case 'turn_interrupted': {
        const stamp = stamps?.[turnIndex] ?? null;
        rows.push({
          id: `i${rows.length}`,
          kind: 'interrupted',
          startedAt: stamp?.startedAt ?? null,
          completedAt: stamp?.completedAt ?? null
        });
        turnIndex++;
        break;
      }
      case 'rate_limit': {
        pendingRateLimit = { utilization: event.utilization, resetsAt: event.resets_at, sevenDay: event.seven_day ?? null };
        for (let i = rows.length - 1; i >= 0; i--) {
          const r = rows[i];
          if (r.kind === 'turn') {
            rows[i] = { ...r, rateLimit: pendingRateLimit };
            pendingRateLimit = null;
            break;
          }
        }
        break;
      }
      case 'checkpoint': {
        const checkpoint: ChatCheckpoint = { turn: event.turn, files: event.files, added: event.added, removed: event.removed };
        let attached = false;
        for (let i = rows.length - 1; i >= 0; i--) {
          const r = rows[i];
          if (r.kind === 'turn' && r.turn === checkpoint.turn && r.checkpoint === null) {
            rows[i] = { ...r, checkpoint };
            attached = true;
            break;
          }
        }
        if (!attached) pendingCheckpoint = checkpoint;
        break;
      }
      case 'error':
        rows.push({ id: `e${rows.length}`, kind: 'error', message: event.message, errorClass: event.class ?? null, resetsAt: event.resets_at ?? null });
        break;
      case 'todo_list': {
        const existing = byTodo.get(turnIndex);
        if (existing !== undefined) {
          const row = rows[existing];
          if (row.kind === 'todo') rows[existing] = { ...row, items: event.items };
          break;
        }
        byTodo.set(turnIndex, rows.length);
        rows.push({ id: `td${turnIndex}`, kind: 'todo', items: event.items });
        break;
      }
      case 'proposed_plan': {
        const existing = byPlan.get(turnIndex);
        if (existing !== undefined) {
          const row = rows[existing];
          if (row.kind === 'plan') rows[existing] = { ...row, text: event.text };
          break;
        }
        byPlan.set(turnIndex, rows.length);
        rows.push({ id: `pl${turnIndex}`, kind: 'plan', text: event.text });
        break;
      }
      case 'compacted':
        rows.push({ id: `c${rows.length}`, kind: 'compacted', trigger: event.trigger ?? null, preTokens: event.pre_tokens ?? null });
        break;
      case 'notice':
        rows.push({ id: `n${rows.length}`, kind: 'notice', text: event.text });
        break;
      case 'question_requested': {
        byRequest.set(event.request_id, rows.length);
        rows.push({ id: `q${event.request_id}`, kind: 'question', requestId: event.request_id, questions: event.questions, resolved: false });
        break;
      }
      case 'question_resolved': {
        const index = byRequest.get(event.request_id);
        if (index !== undefined) {
          const row = rows[index];
          if (row.kind === 'question') rows[index] = { ...row, resolved: true };
        }
        break;
      }
      case 'compaction_started':
      case 'hook_phase':
      case 'session_started':
      case 'turn_started':
      case 'exited':
      case 'commands_available':
      case 'context_usage':
      case 'subagents_changed':
      case 'shells_changed':
      case 'mcp_servers_changed':
      case 'mcp_auth_required':
      case 'subagent_event':
      case 'title_generated':
        break;
    }
  }
  return rows;
};

export interface HookWait {
  hook: string;
  since: number;
}

export const nextHookWait = (current: HookWait | null, event: ChatSessionEvent, at: number): HookWait | null => {
  switch (event.type) {
    case 'hook_phase':
      return event.hook === null ? null : { hook: event.hook, since: at };
    case 'turn_completed':
    case 'turn_interrupted':
    case 'exited':
      return null;
    default:
      return current;
  }
};

export interface ChatStateFold {
  commands: ChatSlashCommand[];
  context: ChatContextUsage | null;
  subagents: ChatSubagent[];
  shells: ChatShell[];
  mcpServers: ChatMcpServer[] | null;
  suggestion: string | null;
  lastUsage: ChatUsage | null;
  turnCount: number;
  compactions: number;
}

export const foldChatState = (events: ChatSessionEvent[]): ChatStateFold => {
  let commands: ChatSlashCommand[] = [];
  let context: ChatContextUsage | null = null;
  let subagents: ChatSubagent[] = [];
  let shells: ChatShell[] = [];
  let mcpServers: ChatMcpServer[] | null = null;
  let suggestion: string | null = null;
  let lastUsage: ChatUsage | null = null;
  let turnCount = 0;
  let compactions = 0;
  for (const event of events) {
    switch (event.type) {
      case 'turn_completed':
        turnCount += 1;
        if (event.usage) lastUsage = event.usage;
        break;
      case 'compacted':
        compactions += 1;
        break;
      case 'commands_available':
        commands = event.commands;
        break;
      case 'context_usage':
        context = { used_tokens: event.used_tokens, window_tokens: event.window_tokens };
        break;
      case 'subagents_changed':
        subagents = event.subagents;
        break;
      case 'shells_changed':
        shells = event.shells;
        break;
      case 'mcp_servers_changed':
        mcpServers = event.servers;
        break;
      case 'prompt_suggestion':
        suggestion = event.text;
        break;
      case 'user_message':
      case 'turn_started':
        suggestion = null;
        break;
      default:
        break;
    }
  }
  return { commands, context, subagents, shells, mcpServers, suggestion, lastUsage, turnCount, compactions };
};

export const subagentEvents = (events: ChatSessionEvent[], parentId: string): ChatSessionEvent[] =>
  events.flatMap((e) => (e.type === 'subagent_event' && e.parent_id === parentId ? [e.event] : []));

export const focusRowIdForSeq = (wires: ChatWireEvent[], seq: number): string | null => {
  const index = wires.findIndex((wire) => wire.seq === seq);
  if (index === -1) return null;
  const event = wires[index].event;
  if (event.type === 'assistant_message' || event.type === 'assistant_text_delta') return `a${event.message_id}`;
  if (event.type !== 'user_message') return null;
  const prefix = wires.slice(0, index + 1).map((wire) => wire.event);
  const rows = createChatRowsBuilder()(prefix);
  return rows[rows.length - 1]?.id ?? null;
};
