import type { ChatSessionEvent, ChatWireEvent } from '~/domain/interfaces/chatSession.interface';

import { describe, expect, test } from 'bun:test';

import { appendChatEvent, buildChatRows, createChatRowsBuilder, focusRowIdForSeq, foldChatState, nextHookWait, pushTurnStamp } from '~/usecase/converter/chatSession.converter';

describe('buildChatRows reasoning', () => {
  test('merges thinking deltas of one message into a single row', () => {
    const rows = buildChatRows([
      { type: 'reasoning', message_id: 'm1', text: null, tokens: 50 },
      { type: 'reasoning', message_id: 'm1', text: 'a', tokens: null },
      { type: 'reasoning', message_id: 'm1', text: 'b', tokens: 150 },
      { type: 'reasoning', message_id: 'm2', text: null, tokens: null }
    ]);
    expect(rows).toEqual([
      { id: 'rm1', kind: 'reasoning', messageId: 'm1', text: 'ab', tokens: 150 },
      { id: 'rm2', kind: 'reasoning', messageId: 'm2', text: null, tokens: null }
    ]);
  });
});

describe('buildChatRows row identity', () => {
  test('appending a delta keeps untouched rows identical', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hello', images: [] },
      { type: 'assistant_text_delta', message_id: 'm1', text: 'Hello' }
    ];
    const before = buildChatRows(events);
    const after = buildChatRows(appendChatEvent(events, { type: 'assistant_text_delta', message_id: 'm1', text: ' world' }));
    expect(after.length).toBe(before.length);
    expect(after[0]).toBe(before[0]);
    expect(after[1]).not.toBe(before[1]);
    expect(after[1]).toEqual({ id: 'am1', kind: 'assistant', messageId: 'm1', text: 'Hello world', streaming: true });
  });

  test('rebuilding the same events returns the cached array', () => {
    const events: ChatSessionEvent[] = [{ type: 'user_message', text: 'q', images: [] }];
    const rows = buildChatRows(events);
    expect(buildChatRows(events)).toBe(rows);
  });

  test('turn rows survive a stamps array swap', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'turn_completed', usage: null, cost_usd: null }
    ];
    const before = buildChatRows(events, [{ startedAt: 1, completedAt: 2 }]);
    const after = buildChatRows(events, [{ startedAt: 1, completedAt: 2 }, { startedAt: null, completedAt: null }]);
    expect(after.length).toBe(before.length);
    expect(after[1]).toBe(before[1]);
    expect(after[1]).toMatchObject({ kind: 'turn', startedAt: 1, completedAt: 2 });
  });
});

describe('buildChatRows new event types', () => {
  test('tolerates mcp and image tool kinds', () => {
    const events: ChatSessionEvent[] = [
      { type: 'tool_call', call_id: 'c1', kind: { mcp: { server: 's', tool: 't' } }, title: 't', input: {} },
      { type: 'tool_call', call_id: 'c2', kind: 'image', title: 'img', input: {} }
    ];
    expect(buildChatRows(events)).toHaveLength(2);
  });

  test('renders todo, plan, compacted and notice rows', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'todo_list', items: [{ text: 'a', status: 'pending' }] },
      { type: 'proposed_plan', text: 'plan' },
      { type: 'compacted', trigger: 'auto', pre_tokens: 1500 },
      { type: 'notice', text: 'n' }
    ];
    expect(buildChatRows(events)).toEqual([
      { id: 'u0', kind: 'user', text: 'hi', images: [], turn: 0, at: null },
      { id: 'td0', kind: 'todo', items: [{ text: 'a', status: 'pending' }] },
      { id: 'pl0', kind: 'plan', text: 'plan' },
      { id: 'c3', kind: 'compacted', trigger: 'auto', preTokens: 1500 },
      { id: 'n4', kind: 'notice', text: 'n' }
    ]);
  });

  test('todo and plan update in place with latest wins', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'todo_list', items: [{ text: 'a', status: 'pending' }, { text: 'b', status: 'pending' }] },
      { type: 'todo_list', items: [{ text: 'a', status: 'completed' }, { text: 'b', status: 'in_progress' }] },
      { type: 'proposed_plan', text: 'first' },
      { type: 'proposed_plan', text: 'second' }
    ];
    const rows = buildChatRows(events);
    expect(rows).toHaveLength(3);
    expect(rows[1]).toMatchObject({ id: 'td0', kind: 'todo', items: [{ text: 'a', status: 'completed' }, { text: 'b', status: 'in_progress' }] });
    expect(rows[2]).toMatchObject({ id: 'pl0', kind: 'plan', text: 'second' });
  });

  test('todo row keeps identity when untouched rows change', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'todo_list', items: [{ text: 'a', status: 'pending' }] }
    ];
    const before = buildChatRows(events);
    const after = buildChatRows(appendChatEvent(events, { type: 'assistant_text_delta', message_id: 'm1', text: 'Hello' }));
    expect(after.length).toBe(before.length + 1);
    expect(after[0]).toBe(before[0]);
    expect(after[1]).toBe(before[1]);
  });

  test('question rows toggle resolved on question_resolved', () => {
    const events: ChatSessionEvent[] = [
      { type: 'question_requested', request_id: 'q1', questions: [{ question: 'Which?', header: 'Pick', multi_select: false }] },
      { type: 'question_resolved', request_id: 'q1' }
    ];
    expect(buildChatRows(events)).toEqual([
      { id: 'qq1', kind: 'question', requestId: 'q1', questions: [{ question: 'Which?', header: 'Pick', multi_select: false }], resolved: true }
    ]);
  });

  test('error rows carry class and reset time', () => {
    const events: ChatSessionEvent[] = [{ type: 'error', message: 'limited', class: 'usage_limit', resets_at: 100 }];
    expect(buildChatRows(events)).toEqual([{ id: 'e0', kind: 'error', message: 'limited', errorClass: 'usage_limit', resetsAt: 100 }]);
  });

  test('rate limit keeps the seven day window on the turn row', () => {
    const events: ChatSessionEvent[] = [
      { type: 'turn_completed', usage: null, cost_usd: null },
      { type: 'rate_limit', utilization: 0.5, resets_at: 10, seven_day: { utilization: 0.2, resets_at: 20 } }
    ];
    const rows = buildChatRows(events);
    expect(rows[0]).toMatchObject({
      kind: 'turn',
      rateLimit: { utilization: 0.5, resetsAt: 10, sevenDay: { utilization: 0.2, resets_at: 20 } }
    });
  });

  test('checkpoint attaches to its turn row', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'turn_completed', usage: null, cost_usd: null },
      { type: 'checkpoint', turn: 0, files: 2, added: 5, removed: 1 }
    ];
    const rows = buildChatRows(events);
    expect(rows[1]).toMatchObject({ kind: 'turn', turn: 0, checkpoint: { turn: 0, files: 2, added: 5, removed: 1 } });
  });

  test('checkpoint arriving before the turn row is attached on creation', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'checkpoint', turn: 0, files: 1, added: 2, removed: 0 },
      { type: 'turn_completed', usage: null, cost_usd: null }
    ];
    const rows = buildChatRows(events);
    expect(rows[1]).toMatchObject({ kind: 'turn', turn: 0, checkpoint: { turn: 0, files: 1, added: 2, removed: 0 } });
  });

  test('turn rows number turns by user message like the sidecar so steered turns keep their checkpoint', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'first', images: [] },
      { type: 'user_message', text: 'steer', images: [] },
      { type: 'turn_completed', usage: null, cost_usd: null },
      { type: 'checkpoint', turn: 1, files: 1, added: 3, removed: 0 },
      { type: 'user_message', text: 'next', images: [] },
      { type: 'turn_completed', usage: null, cost_usd: null },
      { type: 'checkpoint', turn: 2, files: 1, added: 1, removed: 1 }
    ];
    const rows = buildChatRows(events);
    expect(rows.map((row) => (row.kind === 'user' || row.kind === 'turn' ? `${row.kind}${row.turn}` : row.kind))).toEqual([
      'user0',
      'user1',
      'turn1',
      'user2',
      'turn2'
    ]);
    expect(rows[2]).toMatchObject({ checkpoint: { turn: 1, added: 3 } });
    expect(rows[4]).toMatchObject({ checkpoint: { turn: 2, added: 1 } });
  });
});

describe('createChatRowsBuilder', () => {
  test('builders do not share caches', () => {
    const first = createChatRowsBuilder();
    const second = createChatRowsBuilder();
    const a: ChatSessionEvent[] = [{ type: 'user_message', text: 'a', images: [] }];
    const b: ChatSessionEvent[] = [{ type: 'user_message', text: 'b', images: [] }];
    const rowsA = first(a);
    second(b);
    expect(first(a)).toBe(rowsA);
  });
});

describe('focusRowIdForSeq', () => {
  const wires: ChatWireEvent[] = [
    { seq: 1, event: { type: 'user_message', text: 'first' } },
    { seq: 2, event: { type: 'assistant_message', message_id: 'm1', text: 'reply' } },
    { seq: 3, event: { type: 'user_message', text: 'second' } }
  ];

  test('resolves assistant and user message rows by seq', () => {
    expect(focusRowIdForSeq(wires, 1)).toBe('u0');
    expect(focusRowIdForSeq(wires, 2)).toBe('am1');
    expect(focusRowIdForSeq(wires, 3)).toBe('u2');
  });

  test('returns null for unknown seq and non-message events', () => {
    expect(focusRowIdForSeq(wires, 99)).toBeNull();
    expect(focusRowIdForSeq([{ seq: 4, event: { type: 'turn_started' } }], 4)).toBeNull();
  });
});

describe('foldChatState suggestion', () => {
  test('null when no prompt suggestion events arrived', () => {
    const folded = foldChatState([{ type: 'user_message', text: 'hi', images: [] }]);
    expect(folded.suggestion).toBeNull();
  });

  test('latest prompt suggestion wins', () => {
    const folded = foldChatState([
      { type: 'prompt_suggestion', text: 'first' },
      { type: 'prompt_suggestion', text: 'second' }
    ]);
    expect(folded.suggestion).toBe('second');
  });

  test('user message clears the suggestion', () => {
    const folded = foldChatState([
      { type: 'prompt_suggestion', text: 'first' },
      { type: 'user_message', text: 'hi', images: [] }
    ]);
    expect(folded.suggestion).toBeNull();
  });

  test('a turn without a user message clears the suggestion', () => {
    const folded = foldChatState([{ type: 'prompt_suggestion', text: 'first' }, { type: 'turn_started' }]);
    expect(folded.suggestion).toBeNull();
  });

  test('prompt suggestion does not create chat log rows', () => {
    const rows = buildChatRows([{ type: 'prompt_suggestion', text: 'suggest' }]);
    expect(rows).toEqual([]);
  });
});

describe('foldChatState mcp servers', () => {
  const server = (status: string) => ({ name: 'notes', status, scope: 'user', error: null, tools: [] });

  test('null until the driver reports a server list', () => {
    expect(foldChatState([{ type: 'turn_started' }]).mcpServers).toBeNull();
  });

  test('latest server list wins and adds no chat log rows', () => {
    const events = [
      { type: 'mcp_servers_changed' as const, servers: [server('pending')] },
      { type: 'mcp_servers_changed' as const, servers: [server('connected')] }
    ];
    expect(foldChatState(events).mcpServers?.[0]?.status).toBe('connected');
    expect(buildChatRows(events)).toEqual([]);
  });
});

describe('nextHookWait', () => {
  const stop: ChatSessionEvent = { type: 'hook_phase', hook: 'Stop' };

  test('keeps the wait through unrelated events and drops it when the phase or the turn ends', () => {
    const waiting = nextHookWait(null, stop, 100);
    expect(waiting).toEqual({ hook: 'Stop', since: 100 });
    expect(nextHookWait(waiting, { type: 'context_usage', used_tokens: 1, window_tokens: null }, 200)).toBe(waiting);
    expect(nextHookWait(waiting, { type: 'hook_phase', hook: null }, 200)).toBeNull();
    expect(nextHookWait(waiting, { type: 'turn_completed', usage: null, cost_usd: null }, 200)).toBeNull();
    expect(nextHookWait(waiting, { type: 'turn_interrupted' }, 200)).toBeNull();
  });

  test('adds no row to the log', () => {
    expect(buildChatRows([stop])).toEqual([]);
  });
});

describe('pushTurnStamp', () => {
  test('an open stamp is closed by the next completion', () => {
    const open = pushTurnStamp([{ startedAt: 1, completedAt: 2 }], { startedAt: 5, completedAt: null, open: true });
    expect(open).toEqual([{ startedAt: 1, completedAt: 2 }, { startedAt: 5, completedAt: null, open: true }]);
    expect(pushTurnStamp(open, { startedAt: null, completedAt: 9 })).toEqual([{ startedAt: 1, completedAt: 2 }, { startedAt: 5, completedAt: 9 }]);
  });

  test('a new start replaces an open stamp that never completed', () => {
    const stamps = pushTurnStamp([{ startedAt: 5, completedAt: null, open: true }], { startedAt: 7, completedAt: null, open: true });
    expect(stamps).toEqual([{ startedAt: 7, completedAt: null, open: true }]);
  });
});
