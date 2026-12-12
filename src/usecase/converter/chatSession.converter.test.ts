import { describe, expect, test } from 'bun:test';

import { buildChatRows } from '~/usecase/converter/chatSession.converter';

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
