import type { RunStatus, RunSummary } from '~/domain/interfaces/orch.interface';

export type BoardState = 'running' | 'needsYou' | 'idle' | 'paused' | 'done' | 'failed' | 'cancelled';

export const BOARD_STATE_ORDER: BoardState[] = ['running', 'needsYou', 'idle', 'paused', 'done', 'failed', 'cancelled'];

export const BOARD_STATE_LABELS: Record<BoardState, string> = {
  running: 'Running',
  needsYou: 'Needs you',
  idle: 'Idle',
  paused: 'Paused',
  done: 'Done',
  failed: 'Failed',
  cancelled: 'Cancelled'
};

export const boardStateOf = (summary: RunSummary): BoardState => {
  const counts = summary.taskCounts;
  const inFlight = summary.runningDispatches > 0 || (counts['dispatched'] ?? 0) > 0 || (counts['verifying'] ?? 0) > 0;
  if (inFlight) return 'running';
  if ((summary.needsUser ?? 0) > 0) return 'needsYou';
  const status = summary.run.status;
  if (status === 'completed') return 'done';
  if (status === 'cancelled') return 'cancelled';
  if (status === 'paused') return 'paused';
  if ((counts['failed'] ?? 0) > 0 && (counts['pending'] ?? 0) === 0 && (counts['dispatched'] ?? 0) === 0) return 'failed';
  return 'idle';
};

export const boardStateFromStatus = (status: RunStatus): BoardState => {
  if (status === 'completed') return 'done';
  if (status === 'cancelled') return 'cancelled';
  if (status === 'paused') return 'paused';
  return 'idle';
};

export const taskProgress = (summary: RunSummary): { done: number; total: number } => {
  let done = 0;
  let total = 0;
  for (const [status, count] of Object.entries(summary.taskCounts)) {
    if (status === 'cancelled') continue;
    total += count;
    if (status === 'completed') done += count;
  }
  return { done, total };
};

export const formatRecentActivity = (at: number, now: number = Date.now()): string => {
  const mins = Math.max(0, Math.floor((now - at) / 60_000));
  if (mins < 1) return 'now';
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
};

export const sortBoardsByState = (summaries: RunSummary[]): RunSummary[] => {
  const activityOf = (s: RunSummary): number => Math.max(s.run.updatedAt, s.latestActivity ?? 0);
  return [...summaries].sort((a, b) => {
    const byState = BOARD_STATE_ORDER.indexOf(boardStateOf(a)) - BOARD_STATE_ORDER.indexOf(boardStateOf(b));
    if (byState !== 0) return byState;
    return activityOf(b) - activityOf(a);
  });
};

export const boardRowMeta = (s: RunSummary): string => {
  const { done, total } = taskProgress(s);
  const activity = formatRecentActivity(s.latestActivity ?? s.run.updatedAt);
  return `${BOARD_STATE_LABELS[boardStateOf(s)]} · ${done}/${total} tasks · ${activity}`;
};
