import { expect, test } from 'bun:test';

import { MAX_DIFF_ROWS, computeEditDiff, computeWriteDiff } from './chatDiff';

test('computeEditDiff produces context, removed and added lines', () => {
  const { lines, overflow } = computeEditDiff('x\ny\nz', 'x\nY\nz');
  expect(lines).toEqual([
    { kind: ' ', text: 'x' },
    { kind: '-', text: 'y' },
    { kind: '+', text: 'Y' },
    { kind: ' ', text: 'z' }
  ]);
  expect(overflow).toBe(0);
});

test('computeEditDiff returns removed then added lines for a full replacement', () => {
  const { lines, overflow } = computeEditDiff('a\nb', 'c\nd\ne');
  expect(lines).toEqual([
    { kind: '-', text: 'a' },
    { kind: '-', text: 'b' },
    { kind: '+', text: 'c' },
    { kind: '+', text: 'd' },
    { kind: '+', text: 'e' }
  ]);
  expect(overflow).toBe(0);
});

test('computeEditDiff returns no lines for identical strings', () => {
  const { lines, overflow } = computeEditDiff('same\nlines', 'same\nlines');
  expect(lines).toEqual([]);
  expect(overflow).toBe(0);
});

test('computeEditDiff caps at MAX_DIFF_ROWS and reports overflow', () => {
  const old = Array.from({ length: 25 }, (_, i) => `old${i}`).join('\n');
  const next = Array.from({ length: 25 }, (_, i) => `new${i}`).join('\n');
  const { lines, overflow } = computeEditDiff(old, next);
  expect(lines.length).toBe(MAX_DIFF_ROWS);
  expect(overflow).toBe(50 - MAX_DIFF_ROWS);
});

test('computeWriteDiff returns all added lines', () => {
  const { lines, overflow } = computeWriteDiff('x\ny\nz');
  expect(lines).toEqual([
    { kind: '+', text: 'x' },
    { kind: '+', text: 'y' },
    { kind: '+', text: 'z' }
  ]);
  expect(overflow).toBe(0);
});

test('computeWriteDiff overflow', () => {
  const big = Array.from({ length: 50 }, (_, i) => `L${i}`).join('\n');
  const { lines, overflow } = computeWriteDiff(big);
  expect(lines.length).toBe(MAX_DIFF_ROWS);
  expect(overflow).toBe(50 - MAX_DIFF_ROWS);
});