import { expect, test } from 'bun:test';

import { deliverFirstPrompt, queueFirstPrompt } from './chatFirstPrompt';

test('keeps the prompt until a send succeeds, then delivers it only once', () => {
  const sent: string[] = [];
  const accept = (text: string) => {
    sent.push(text);
    return true;
  };
  queueFirstPrompt('a', { text: 'hi', images: [] });
  deliverFirstPrompt('b', accept);
  deliverFirstPrompt('a', () => false);
  expect(sent).toEqual([]);
  deliverFirstPrompt('a', accept);
  deliverFirstPrompt('a', accept);
  expect(sent).toEqual(['hi']);
});
