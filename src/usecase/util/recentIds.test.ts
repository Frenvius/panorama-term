import { test, expect } from 'bun:test';

import { nextRecentIds } from './recentIds';

test('puts the active id first and keeps the previous ones', () => {
  expect(nextRecentIds(['a', 'b'], { openIds: ['a', 'b', 'c'], activeId: 'c', limit: 6 })).toEqual(['c', 'a', 'b']);
});

test('returns the same array when nothing changed', () => {
  const prev = ['a', 'b'];
  expect(nextRecentIds(prev, { openIds: ['a', 'b'], activeId: 'a', limit: 6 })).toBe(prev);
});

test('drops closed ids and the oldest past the limit', () => {
  expect(nextRecentIds(['a', 'x', 'b', 'c'], { openIds: ['a', 'b', 'c'], activeId: 'a', limit: 2 })).toEqual(['a', 'b']);
});

test('never drops a pinned id that is still open', () => {
  const isPinned = (id: string) => id === 'c' || id === 'x';
  expect(nextRecentIds(['a', 'b', 'c', 'x'], { openIds: ['a', 'b', 'c'], activeId: 'a', isPinned, limit: 1 })).toEqual(['a', 'c']);
});

test('keeps recent ids while nothing is active', () => {
  const prev = ['a', 'b'];
  expect(nextRecentIds(prev, { openIds: ['a', 'b'], activeId: null, limit: 6 })).toBe(prev);
});

test('treats every id as open when no list is given', () => {
  expect(nextRecentIds(['a', 'b'], { activeId: 'c', limit: 2 })).toEqual(['c', 'a']);
});
