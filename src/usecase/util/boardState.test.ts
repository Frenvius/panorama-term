import { expect, test } from 'bun:test';

import type { RunStatus, RunSummary } from '~/domain/interfaces/orch.interface';

import {
  boardStateFromStatus,
  boardStateOf,
  formatRecentActivity,
  sortBoardsByState,
  taskProgress
} from '~/usecase/util/boardState';

const summary = (
  status: RunStatus,
  taskCounts: Record<string, number>,
  over: { needsUser?: number; runningDispatches?: number; updatedAt?: number; latestActivity?: number; archivedAt?: number | null } = {}
): RunSummary =>
  ({
    run: { id: 'run', title: 't', repo: 'd:/one', status, archivedAt: over.archivedAt ?? null, createdAt: 0, updatedAt: over.updatedAt ?? 0 },
    taskCounts,
    openGates: 0,
    needsUser: over.needsUser ?? 0,
    runningDispatches: over.runningDispatches ?? 0,
    latestActivity: over.latestActivity ?? over.updatedAt ?? 0
  }) as RunSummary;

test('dispatches or dispatched/verifying tasks mean running', () => {
  expect(boardStateOf(summary('active', {}, { runningDispatches: 1 }))).toBe('running');
  expect(boardStateOf(summary('active', { dispatched: 1 }))).toBe('running');
  expect(boardStateOf(summary('active', { verifying: 2 }))).toBe('running');
  expect(boardStateOf(summary('paused', {}, { runningDispatches: 1 }))).toBe('running');
});

test('needsUser wins over the run status', () => {
  expect(boardStateOf(summary('active', {}, { needsUser: 1 }))).toBe('needsYou');
  expect(boardStateOf(summary('completed', {}, { needsUser: 2 }))).toBe('needsYou');
  expect(boardStateOf(summary('active', {}, { needsUser: 0 }))).toBe('idle');
});

test('status maps to done, cancelled and paused when nothing else applies', () => {
  expect(boardStateOf(summary('completed', { completed: 3 }))).toBe('done');
  expect(boardStateOf(summary('cancelled', {}))).toBe('cancelled');
  expect(boardStateOf(summary('paused', {}))).toBe('paused');
});

test('failed only when a task failed and nothing pending or dispatched remains', () => {
  expect(boardStateOf(summary('active', { failed: 1 }))).toBe('failed');
  expect(boardStateOf(summary('active', { failed: 1, pending: 1 }))).toBe('idle');
  expect(boardStateOf(summary('active', { completed: 2, failed: 1 }))).toBe('failed');
});

test('an idle active run with nothing to do', () => {
  expect(boardStateOf(summary('active', {}))).toBe('idle');
  expect(boardStateOf(summary('active', { completed: 2 }))).toBe('idle');
  expect(boardStateOf(summary('active', { pending: 1 }))).toBe('idle');
});

test('status-only fallback maps active to idle', () => {
  expect(boardStateFromStatus('active')).toBe('idle');
  expect(boardStateFromStatus('paused')).toBe('paused');
  expect(boardStateFromStatus('completed')).toBe('done');
  expect(boardStateFromStatus('cancelled')).toBe('cancelled');
});

test('progress counts completed as done and skips cancelled tasks', () => {
  expect(taskProgress(summary('active', { completed: 2, pending: 1, cancelled: 4 }))).toEqual({ done: 2, total: 3 });
  expect(taskProgress(summary('active', {}))).toEqual({ done: 0, total: 0 });
});

test('boards sort by state order, then by most recent activity', () => {
  const idle = summary('active', {}, { updatedAt: 10, latestActivity: 10 });
  const done = summary('completed', {}, { updatedAt: 20, latestActivity: 20 });
  const running = summary('active', {}, { runningDispatches: 1, updatedAt: 5, latestActivity: 5 });
  const needsYou = summary('active', {}, { needsUser: 1, updatedAt: 6, latestActivity: 6 });
  const idleRecent = summary('active', {}, { updatedAt: 30, latestActivity: 30 });
  const paused = summary('paused', {}, { updatedAt: 7, latestActivity: 7 });
  const cancelled = summary('cancelled', {}, { updatedAt: 8, latestActivity: 8 });
  expect(sortBoardsByState([idle, done, running, needsYou, idleRecent, paused, cancelled]).map((s) => s.run.updatedAt))
    .toEqual([5, 6, 30, 10, 7, 20, 8]);
});

test('recent activity formats compactly', () => {
  const now = 1_000_000_000;
  expect(formatRecentActivity(now, now)).toBe('now');
  expect(formatRecentActivity(now - 5 * 60_000, now)).toBe('5m');
  expect(formatRecentActivity(now - 59 * 60_000, now)).toBe('59m');
  expect(formatRecentActivity(now - 2 * 3_600_000, now)).toBe('2h');
  expect(formatRecentActivity(now - 23 * 3_600_000, now)).toBe('23h');
  expect(formatRecentActivity(now - 3 * 86_400_000, now)).toBe('3d');
  expect(formatRecentActivity(now + 60_000, now)).toBe('now');
});