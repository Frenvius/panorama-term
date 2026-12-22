import { test, expect } from 'bun:test';

import { formatGb, formatMemory, memoryPercent, panoramaMemory } from '~/usecase/util/memory';

const MB = 1024 ** 2;

test('keeps one decimal only below ten gigabytes', () => {
  expect(formatGb(2094 * MB)).toBe('2.0');
  expect(formatGb(9.97 * 1024 * MB)).toBe('10');
  expect(formatGb(63032 * MB)).toBe('62');
});

test('switches from megabytes to gigabytes at 1024 MB', () => {
  expect(formatMemory(611.6 * MB)).toBe('612 MB');
  expect(formatMemory(1023.7 * MB)).toBe('1.0 GB');
});

test('totals only the Panorama processes', () => {
  expect(panoramaMemory({ app: 1, services: 2, terminals: 4, systemUsed: 100, systemTotal: 200 })).toBe(7);
});

test('clamps the percentage and tolerates an unknown total', () => {
  expect(memoryPercent(1, 4)).toBe(25);
  expect(memoryPercent(8, 4)).toBe(100);
  expect(memoryPercent(1, 0)).toBe(0);
});
