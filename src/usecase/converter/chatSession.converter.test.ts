import type { ChatSessionEvent } from '~/domain/interfaces/chatSession.interface';

import { describe, expect, test } from 'bun:test';

import { appendChatEvent, buildChatRows, createChatRowsBuilder } from '~/usecase/converter/chatSession.converter';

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
  test('ignores todo, plan, compaction and notice events', () => {
    const events: ChatSessionEvent[] = [
      { type: 'user_message', text: 'hi', images: [] },
      { type: 'todo_list', items: [{ text: 'a', status: 'pending' }] },
      { type: 'proposed_plan', text: 'plan' },
      { type: 'compacted', trigger: 'auto', pre_tokens: 1 },
      { type: 'notice', text: 'n' }
    ];
    expect(buildChatRows(events)).toHaveLength(1);
  });

  test('tolerates mcp and image tool kinds', () => {
    const events: ChatSessionEvent[] = [
      { type: 'tool_call', call_id: 'c1', kind: { mcp: { server: 's', tool: 't' } }, title: 't', input: {} },
      { type: 'tool_call', call_id: 'c2', kind: 'image', title: 'img', input: {} }
    ];
    expect(buildChatRows(events)).toHaveLength(2);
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
