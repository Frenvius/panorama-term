import { expect, test } from 'bun:test';

import { getTileActivity, seedActivityAt, syncChatActivityAt } from './tileActivity';

test('a chat age follows the brain even when it moves back', () => {
  seedActivityAt('chat-old', 5000);
  syncChatActivityAt('chat-old', 1000, 9000);
  expect(getTileActivity().get('chat-old')?.at).toBe(1000);
});

test('a reply requested before a local event does not overwrite it', () => {
  seedActivityAt('chat-live', 5000);
  syncChatActivityAt('chat-live', 1000, 4000);
  expect(getTileActivity().get('chat-live')?.at).toBe(5000);
});
