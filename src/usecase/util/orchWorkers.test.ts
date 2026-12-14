import type { Dispatch, RunDetail, Task } from '~/domain/interfaces/orch.interface';

import { expect, test } from 'bun:test';

import { workerRows } from '~/usecase/util/orchWorkers';

const task = (id: string, extra: Partial<Task> = {}): Task => ({
  id,
  title: `task ${id}`,
  spec: '',
  deps: [],
  escalation: [],
  verify: [],
  review: false,
  status: 'dispatched',
  attempts: 1,
  ready: false,
  createdAt: 1,
  updatedAt: 1,
  ...extra
});

const dispatch = (id: string, taskId: string, startedAt: number, extra: Partial<Dispatch> = {}): Dispatch => ({
  id,
  taskId,
  attempt: 1,
  live: true,
  starting: false,
  status: 'running',
  filesModified: [],
  startedAt,
  tileId: `tile-${id}`,
  profile: 'codex',
  ...extra
});

const run = (id: string, createdAt: number, tasks: Task[], dispatches: Dispatch[]): RunDetail => ({
  run: {
    id,
    title: `run ${id}`,
    repo: '/r',
    status: 'active',
    limits: {} as RunDetail['run']['limits'],
    createdAt,
    updatedAt: createdAt
  },
  tasks,
  dispatches,
  gates: []
});

test('each task shows its latest attempt and the newest run comes first', () => {
  const old = run('r1', 1, [task('t1')], [dispatch('r1.t1.1', 't1', 5)]);
  const fresh = run(
    'r2',
    2,
    [task('t1'), task('t2', { status: 'pending' })],
    [
      dispatch('r2.t1.1', 't1', 5, { live: false, status: 'failed' }),
      dispatch('r2.t1.2', 't1', 9, { attempt: 2, profile: 'claude', model: 'opus' })
    ]
  );
  const rows = workerRows([old, fresh]);
  expect(rows.map((r) => r.key)).toEqual(['r2:t1', 'r2:t2', 'r1:t1']);
  expect(rows[0]).toMatchObject({
    dispatchId: 'r2.t1.2',
    agent: 'claude',
    model: 'opus',
    attempt: 2,
    live: true,
    tileId: 'tile-r2.t1.2',
    note: undefined
  });
  expect(rows[1]).toMatchObject({ dispatchId: undefined, attempt: 0, live: false, ended: false });
});

test('a failed launch and a wait say why, and a closed terminal is not read', () => {
  const rows = workerRows([
    run(
      'r',
      1,
      [
        task('t1', { status: 'failed' }),
        task('t2', {
          status: 'waiting',
          wait: {
            kind: 'availability',
            reason: 'short wait: claude:haiku unavailable',
            sameSession: false,
            resumeId: 'x',
            since: 1
          }
        }),
        task('t3', { status: 'completed' }),
        task('t4')
      ],
      [
        dispatch('d1', 't1', 1, {
          live: false,
          status: 'failed',
          failureClass: 'launch_failed',
          summary: '\nspawn failed: agent did not start\nmore'
        }),
        dispatch('d2', 't2', 1, { live: false, status: 'failed', failureClass: 'launch_failed' }),
        dispatch('d3', 't3', 1, { live: false, status: 'reported', endedAt: 4 }),
        dispatch('d4', 't4', 1, { live: true, starting: true, tileId: undefined })
      ]
    )
  ]);
  expect(rows.map((r) => r.note)).toEqual([
    'spawn failed: agent did not start',
    'short wait: claude:haiku unavailable',
    undefined,
    undefined
  ]);
  expect(rows.map((r) => r.tileId)).toEqual([undefined, undefined, undefined, undefined]);
  expect(rows.map((r) => r.ended)).toEqual([false, false, true, false]);
  expect(rows.map((r) => [r.live, r.starting])).toEqual([
    [false, false],
    [false, false],
    [false, false],
    [false, true]
  ]);
});
