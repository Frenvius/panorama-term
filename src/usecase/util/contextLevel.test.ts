import { test, expect } from 'bun:test';

import { contextLevel } from '~/usecase/util/contextLevel';

test('small context on a large window stays fresh', () => {
  expect(contextLevel(20, 80_000)).toBe('fresh');
});

test('absolute token count escalates even when far from compaction', () => {
  expect(contextLevel(30, 120_000)).toBe('warm');
  expect(contextLevel(55, 220_000)).toBe('heavy');
  expect(contextLevel(80, 320_000)).toBe('critical');
});

test('nearing the compaction point escalates on small windows', () => {
  expect(contextLevel(50, 80_000)).toBe('warm');
  expect(contextLevel(70, 110_000)).toBe('heavy');
  expect(contextLevel(90, 140_000)).toBe('critical');
});

test('unknown token count falls back to progress alone', () => {
  expect(contextLevel(40)).toBe('fresh');
  expect(contextLevel(86)).toBe('critical');
});
