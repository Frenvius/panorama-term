import type { AccountUsage, ProviderUsage } from '~/domain/interfaces/usage.interface';

import { test, expect } from 'bun:test';

import { splitByAccount } from '~/usecase/util/usageAccounts';

const work: AccountUsage = {
  id: 'work',
  label: 'Work',
  error: null,
  seenAt: 5,
  windows: [{ key: 'weekly', used: 70, label: 'wk', resetsAt: null }]
};

const usageOf = (patch: Partial<ProviderUsage>): ProviderUsage => ({
  error: null,
  seenAt: null,
  others: [],
  windows: [],
  provider: 'claude',
  accountLabel: null,
  ...patch
});

test('a single account keeps one unlabeled segment', () => {
  const usage = usageOf({});
  expect(splitByAccount(usage)).toEqual([{ id: 'claude', usage, switchTo: null }]);
});

test('each account gets its own segment, the default one first', () => {
  const segments = splitByAccount(usageOf({ others: [work], accountLabel: 'System' }));
  expect(segments.map((s) => [s.id, s.usage.accountLabel])).toEqual([
    ['claude', 'System (default)'],
    ['claude:work', 'Work']
  ]);
  expect(segments[1].usage.windows).toBe(work.windows);
  expect(segments[1].usage.seenAt).toBe(5);
  expect(segments.every((s) => s.switchTo === null)).toBe(true);
  expect(segments.every((s) => s.usage.others.length === 0)).toBe(true);
});

test('only the inactive antigravity accounts can be switched to', () => {
  const segments = splitByAccount(usageOf({ others: [work], provider: 'antigravity', accountLabel: 'Home' }));
  expect(segments.map((s) => [s.usage.accountLabel, s.switchTo])).toEqual([
    ['Home (active)', null],
    ['Work', 'work']
  ]);
});
