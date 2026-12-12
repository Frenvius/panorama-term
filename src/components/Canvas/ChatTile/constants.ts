import type { ChatEffort, ChatPermissionMode, ChatProvider, ChatTodoStatus, ChatToolKind } from '~/domain/interfaces/chatSession.interface';
import type { ChatCheckpoint, ChatLogRow } from '~/usecase/converter/chatSession.converter';

import ClaudeLogo from '~/components/commons/ClaudeLogo';
import { AntigravityLogo, CodexLogo } from '~/components/commons/AgentIcons';
import { formatDuration, formatTimeHHMM } from '~/usecase/util/chatFormat';

export const PROVIDER_LABEL: Record<ChatProvider, string> = {
  claude: 'Claude',
  codex: 'Codex',
  antigravity: 'Antigravity'
};

export const PROVIDER_ORDER: ChatProvider[] = ['claude', 'codex', 'antigravity'];

export const PROVIDER_ICON: Record<ChatProvider, typeof ClaudeLogo> = {
  claude: ClaudeLogo,
  codex: CodexLogo,
  antigravity: AntigravityLogo
};

export const TOOL_GLYPHS: Record<Extract<ChatToolKind, string>, string> = {
  command: '$',
  file_edit: '~',
  file_read: '<',
  search: '?',
  web: '@',
  image: '#'
};

export const toolGlyph = (kind: ChatToolKind): string => (typeof kind === 'string' ? TOOL_GLYPHS[kind] : '*');

export const TODO_GLYPHS: Record<ChatTodoStatus, string> = {
  pending: '○',
  in_progress: '●',
  completed: '✓'
};

export const EFFORTS: { value: ChatEffort; label: string; tone: string }[] = [
  { value: 'low', label: 'Low', tone: 'success' },
  { value: 'medium', label: 'Medium', tone: 'success' },
  { value: 'high', label: 'High', tone: 'accent' },
  { value: 'xhigh', label: 'Xhigh', tone: 'warning' },
  { value: 'max', label: 'Max', tone: 'danger' }
];

export const PERMISSION_MODES: { value: ChatPermissionMode; label: string; tone: string }[] = [
  { value: 'ask', label: 'Ask', tone: 'muted' },
  { value: 'accept_edits', label: 'Accept edits', tone: 'accent' },
  { value: 'auto', label: 'Auto', tone: 'success' },
  { value: 'bypass', label: 'Full access', tone: 'danger' }
];

export const DECISION_LABEL: Record<string, string> = {
  allow: 'allowed',
  allow_for_session: 'allowed for session',
  deny: 'denied'
};

export const formatTokens = (n: number): string => {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
};

export const toolInputText = (input: unknown): string => {
  if (input === null || input === undefined) return '';
  if (typeof input === 'string') return input;
  return JSON.stringify(input, null, 2);
};

export const turnFooterLabel = (row: Extract<ChatLogRow, { kind: 'turn' }>): string => {
  if (row.startedAt !== null && row.completedAt !== null) {
    const duration = formatDuration(row.completedAt - row.startedAt);
    const time = formatTimeHHMM(row.completedAt);
    return `Worked for ${duration} · done ${time}`;
  }
  if (row.completedAt !== null) {
    return `Done ${formatTimeHHMM(row.completedAt)}`;
  }
  return 'Done';
};

export const turnFooterTooltip = (row: Extract<ChatLogRow, { kind: 'turn' }>): string => {
  const parts: string[] = [];
  if (row.usage) {
    parts.push(`in ${formatTokens(row.usage.input_tokens)}`);
    parts.push(`out ${formatTokens(row.usage.output_tokens)}`);
    if (row.usage.cache_read_tokens > 0) parts.push(`cache ${formatTokens(row.usage.cache_read_tokens)}`);
  }
  if (row.costUsd !== null) parts.push(`$${row.costUsd.toFixed(4)}`);
  if (row.rateLimit !== null) {
    const pct = Math.round(row.rateLimit.utilization * 100);
    if (row.rateLimit.resetsAt !== null) {
      const resets = new Date(row.rateLimit.resetsAt * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });
      parts.push(`rate limit ${pct}% (resets ${resets})`);
    } else {
      parts.push(`rate limit ${pct}%`);
    }
    if (row.rateLimit.sevenDay !== null) parts.push(`7d ${Math.round(row.rateLimit.sevenDay.utilization * 100)}%`);
  }
  return parts.join(' · ');
};

export const checkpointLabel = (checkpoint: ChatCheckpoint): string => {
  const fileWord = checkpoint.files === 1 ? 'file' : 'files';
  return `+${checkpoint.added} -${checkpoint.removed} in ${checkpoint.files} ${fileWord}`;
};

export const interruptedFooterLabel = (row: Extract<ChatLogRow, { kind: 'interrupted' }>): string => {
  if (row.completedAt !== null) return `Interrupted · done ${formatTimeHHMM(row.completedAt)}`;
  return 'Interrupted';
};

export const rateLimitText = (utilization: number, resetsAt: number | null): string => {
  const pct = Math.round(utilization * 100);
  if (resetsAt === null) return `rate limit ${pct}%`;
  const resets = new Date(resetsAt * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });
  return `rate limit ${pct}% (resets ${resets})`;
};

export interface ChatDiffEntry {
  path: string | null;
  diff: string;
}

export const fileEditDiffs = (input: unknown): ChatDiffEntry[] => {
  if (!input || typeof input !== 'object') return [];
  const changes = (input as { changes?: unknown }).changes;
  if (!Array.isArray(changes)) return [];
  const out: ChatDiffEntry[] = [];
  for (const change of changes) {
    if (!change || typeof change !== 'object') continue;
    const diff = (change as { diff?: unknown }).diff;
    if (typeof diff !== 'string') continue;
    const path = (change as { path?: unknown }).path;
    out.push({ path: typeof path === 'string' ? path : null, diff });
  }
  return out;
};

export const rowCopyText = (row: ChatLogRow): string => {
  switch (row.kind) {
    case 'user':
      return row.text;
    case 'assistant':
      return row.text;
    case 'reasoning':
      return row.text ?? (row.tokens !== null ? `reasoning (${formatTokens(row.tokens)} tokens)` : 'reasoning');
    case 'tool': {
      const input = toolInputText(row.input);
      const parts = [`${toolGlyph(row.toolKind)} ${row.title}`];
      if (input) parts.push(input);
      if (row.output) parts.push(row.output);
      return parts.join('\n');
    }
    case 'permission':
      return row.detail ? `${row.title}\n${row.detail}` : row.title;
    case 'turn':
      return turnFooterLabel(row) + (turnFooterTooltip(row) ? '\n' + turnFooterTooltip(row) : '');
    case 'interrupted':
      return interruptedFooterLabel(row);
    case 'error':
      return row.message;
    case 'todo':
      return row.items.map((item) => `${item.status === 'completed' ? 'x' : ' '} ${item.text}`).join('\n');
    case 'plan':
      return row.text;
    case 'compacted':
      return 'context compacted';
    case 'notice':
      return row.text;
    case 'question':
      return row.questions.map((question) => question.question).join('\n');
  }
};
