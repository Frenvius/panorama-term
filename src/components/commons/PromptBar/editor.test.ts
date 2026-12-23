import { expect, test } from 'bun:test';

import { draftToSendParts, withImageMarkers } from './editor';

test('restored images get markers that map back to their paths', () => {
  const draft = withImageMarkers('look', ['a.png', 'b.png']);
  expect(draft.text).toBe('look [Image #1] [Image #2]');
  expect(draftToSendParts(draft).filter((part) => part.type === 'image')).toEqual([
    { type: 'image', path: 'a.png' },
    { type: 'image', path: 'b.png' }
  ]);
});

test('markers already in the text are kept in place and not repeated', () => {
  expect(withImageMarkers('use [Image #1] here', ['a.png', 'b.png']).text).toBe('use [Image #1] here [Image #2]');
});

test('an image-only prompt restores without leading space, and plain text is untouched', () => {
  expect(withImageMarkers('', ['a.png']).text).toBe('[Image #1]');
  expect(withImageMarkers('plain', [])).toEqual({ text: 'plain', images: [] });
});
