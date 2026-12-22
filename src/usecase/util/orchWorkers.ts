import type { RunDetail, TaskStatus } from '~/domain/interfaces/orch.interface';

// One orchestration task, as its latest worker attempt shows it, in the coordinator's tasks tile.
export interface WorkerRow {
  key: string;
  runId: string;
  runTitle: string;
  taskId: string;
  title: string;
  status: TaskStatus;
  agent?: string;
  model?: string;
  attempt: number;
  dispatchId?: string;
  // Set while the worker's terminal is open: its screen can be read and shown.
  tileId?: string;
  worktree?: string;
  live: boolean;
  // Its agent is still being launched.
  starting: boolean;
  startedAt?: number;
  endedAt?: number;
  // Why it waits or failed.
  note?: string;
  ended: boolean;
}

export const WORKER_STATUS_LABEL: Record<TaskStatus, string> = {
  pending: 'to do',
  dispatched: 'running',
  verifying: 'checking',
  review: 'review',
  completed: 'done',
  failed: 'failed',
  blocked: 'blocked',
  cancelled: 'cancelled',
  waiting: 'waiting'
};

const ENDED = new Set<TaskStatus>(['completed', 'cancelled']);

const firstLine = (text?: string) =>
  text
    ?.split('\n')
    .find((l) => l.trim())
    ?.trim();

// The tasks of the runs a terminal coordinates, newest run first, each with its latest attempt.
export const workerRows = (runs: RunDetail[]): WorkerRow[] =>
  [...runs]
    .sort((a, b) => b.run.createdAt - a.run.createdAt)
    .flatMap(({ run, tasks, dispatches }) =>
      tasks.map((task) => {
        const d = dispatches.filter((x) => x.taskId === task.id).sort((a, b) => b.startedAt - a.startedAt)[0];
        const live = Boolean(d?.live && d.tileId);
        const failed = task.status === 'failed' || d?.status === 'failed';
        return {
          key: `${run.id}:${task.id}`,
          runId: run.id,
          runTitle: run.title,
          taskId: task.id,
          title: task.title,
          status: task.status,
          agent: d?.profile ?? d?.decision?.effective.agent,
          model: d?.model ?? d?.decision?.effective.model,
          attempt: d?.attempt ?? 0,
          dispatchId: d?.id,
          tileId: live ? d?.tileId : undefined,
          worktree: d?.worktree,
          live,
          starting: Boolean(d?.starting),
          startedAt: d?.startedAt,
          endedAt: d?.endedAt,
          note: task.wait?.reason ?? (failed ? (firstLine(d?.summary) ?? d?.failureClass ?? task.lastFailure) : undefined),
          ended: ENDED.has(task.status)
        };
      })
    );
