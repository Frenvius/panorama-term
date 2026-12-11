import { expect, test } from 'bun:test';

import { MAX_DIFF_ROWS, computeEditDiff, computeWriteDiff } from './chatDiff';

test('computeEditDiff returns removed then added lines', () => {
  const { lines, overflow } = computeEditDiff('a\nb', 'c\nd\ne');
  expect(lines[0]).toEqual({ kind: '-', text: 'a' });
  expect(lines[1]).toEqual({ kind: '-', text: 'b' });
  expect(lines[2]).toEqual({ kind: '+', text: 'c' });
  expect(lines[3]).toEqual({ kind: '+', text: 'd' });
  expect(lines[4]).toEqual({ kind: '+', text: 'e' });
  expect(lines.length).toBe(5);
  expect(overflow).toBe(0);
});

test('computeEditDiff caps at MAX_DIFF_ROWS and reports overflow', () => {
  const big = Array.from({ length: 30 }, (_, i) => `line${i}`).join('\n');
  const { lines, overflow } = computeEditDiff(big, big);
  expect(lines.length).toBe(MAX_DIFF_ROWS);
  expect(overflow).toBe(60 - MAX_DIFF_ROWS);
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
