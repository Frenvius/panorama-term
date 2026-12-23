import type { DiffLine } from '~/usecase/util/chatDiff';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { ChatErrorClass, ChatSessionEvent, ChatToolKind } from '~/domain/interfaces/chatSession.interface';

import { MAX_DIFF_ROWS } from '~/usecase/util/chatDiff';

export interface ChatDiffStat {
  added: number;
  removed: number;
}

export const SPINNER_GLYPHS = ['·', '✢', '✳', '✶', '✻', '✽'] as const;
export const SPINNER_VERBS = ['Working', 'Churning', 'Cooking', 'Thinking'] as const;

export const spinnerGlyph = (tick: number): string => SPINNER_GLYPHS[tick % SPINNER_GLYPHS.length];
export const spinnerVerb = (tick: number): string => SPINNER_VERBS[Math.floor(tick / 3) % SPINNER_VERBS.length];

export const formatDuration = (ms: number): string => {
  const totalSecs = Math.floor(ms / 1000);
  const mins = Math.floor(totalSecs / 60);
  const secs = totalSecs % 60;
  if (mins > 0) return `${mins}m ${secs}s`;
  return `${secs}s`;
};

export const stoppedLabel = ({ startedAt, completedAt }: { startedAt: number | null; completedAt: number | null }): string =>
  startedAt === null || completedAt === null ? 'You stopped this response' : `You stopped after ${formatDuration(completedAt - startedAt)}`;

export const formatTimeHHMM = (ts: number): string => {
  const d = new Date(ts);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
};

const NON_COLLAPSIBLE_TOOLS = new Set(['Agent', 'Task', 'AskUserQuestion', 'ExitPlanMode', 'permission']);

export const isCollapsibleToolKind = (kind: ChatToolKind): boolean => {
  if (typeof kind === 'object') return 'other' in kind ? !NON_COLLAPSIBLE_TOOLS.has(kind.other) : true;
  return kind !== 'file_edit';
};

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

const mcpServer = (name: string): string | null => {
  if (!name.startsWith('mcp__')) return null;
  return name.slice(5).split('__')[0].replace(/^_+/, '') || null;
};

interface SummaryPart {
  verb: [string, string];
  object: string;
}

const summaryParts = (kinds: ChatToolKind[]): SummaryPart[] => {
  let search = 0;
  let read = 0;
  let web = 0;
  let command = 0;
  let other = 0;
  const servers = new Map<string, number>();
  for (const kind of kinds) {
    if (kind === 'search') search++;
    else if (kind === 'file_read') read++;
    else if (kind === 'web') web++;
    else if (kind === 'command') command++;
    else if (kind === 'image') other++;
    else if (typeof kind === 'object') {
      const server = 'mcp' in kind ? kind.mcp.server || null : mcpServer(kind.other);
      if (server) servers.set(server, (servers.get(server) ?? 0) + 1);
      else other++;
    }
  }
  const parts: SummaryPart[] = [];
  if (search) parts.push({ verb: ['Searched for', 'Searching for'], object: plural(search, 'pattern', 'patterns') });
  if (read) parts.push({ verb: ['Read', 'Reading'], object: plural(read, 'file', 'files') });
  if (web) parts.push({ verb: ['Fetched', 'Fetching'], object: plural(web, 'URL', 'URLs') });
  for (const [server, n] of servers) {
    parts.push({ verb: ['Called', 'Calling'], object: `${server} ${plural(n, 'time', 'times')}` });
  }
  if (other) parts.push({ verb: ['Called', 'Calling'], object: plural(other, 'tool', 'tools') });
  if (command) parts.push({ verb: ['Ran', 'Running'], object: plural(command, 'shell command', 'shell commands') });
  return parts;
};

export const buildGroupSummary = (kinds: ChatToolKind[], active: boolean): string =>
  summaryParts(kinds)
    .map(({ verb, object }, index) => {
      const text = active ? verb[1] : verb[0];
      return `${index === 0 ? text : text.charAt(0).toLowerCase() + text.slice(1)} ${object}`;
    })
    .join(', ');

export const relativePath = (filePath: string, cwd: string): string => {
  if (!cwd) return filePath;
  const file = filePath.replace(/\\/g, '/');
  const base = cwd.replace(/\\/g, '/').replace(/\/?$/, '/');
  if (file.toLowerCase().startsWith(base.toLowerCase())) return file.slice(base.length);
  return filePath;
};

export const toolMainArg = (input: unknown, kind: ChatToolKind, cwd: string): string => {
  if (!input || typeof input !== 'object') return '';
  const inp = input as Record<string, unknown>;
  if (kind === 'file_edit' || kind === 'file_read') {
    const fp = typeof inp.file_path === 'string' ? inp.file_path : '';
    return fp ? relativePath(fp, cwd) : '';
  }
  if (kind === 'command') {
    const cmd = typeof inp.command === 'string' ? inp.command : '';
    return cmd.length > 80 ? `${cmd.slice(0, 77)}...` : cmd;
  }
  if (kind === 'search') {
    const val = typeof inp.pattern === 'string' ? inp.pattern : typeof inp.path === 'string' ? inp.path : '';
    return val.length > 60 ? `${val.slice(0, 57)}...` : val;
  }
  if (kind === 'web') {
    const url = typeof inp.url === 'string' ? inp.url : '';
    return url.length > 60 ? `${url.slice(0, 57)}...` : url;
  }
  if (typeof inp.skill === 'string') return inp.skill;
  return '';
};

export const toolResultSummary = (title: string, kind: ChatToolKind, input: unknown, output: string, isError: boolean): string => {
  if (isError) {
    const firstLine = output.split('\n').find((l) => l.trim()) ?? output;
    return firstLine.length > 80 ? `${firstLine.slice(0, 77)}...` : firstLine;
  }
  const inp = (input && typeof input === 'object' ? input : {}) as Record<string, unknown>;
  const isEdit = title === 'Edit' || (kind === 'file_edit' && 'old_string' in inp);
  const isWrite = title === 'Write' || (kind === 'file_edit' && 'content' in inp && !('old_string' in inp));
  if (isEdit) {
    const oldStr = typeof inp.old_string === 'string' ? inp.old_string : '';
    const newStr = typeof inp.new_string === 'string' ? inp.new_string : '';
    const removed = oldStr ? oldStr.split('\n').length : 0;
    const added = newStr ? newStr.split('\n').length : 0;
    const parts: string[] = [];
    if (removed > 0) parts.push(`removed ${removed} line${removed === 1 ? '' : 's'}`);
    if (added > 0) parts.push(`added ${added} line${added === 1 ? '' : 's'}`);
    return parts.join(', ') || 'edited';
  }
  if (isWrite) {
    const content = typeof inp.content === 'string' ? inp.content : '';
    const lines = content ? content.split('\n').length : 0;
    return `Wrote ${lines} line${lines === 1 ? '' : 's'}`;
  }
  if (kind === 'file_read') {
    if (!output) return '';
    const lines = output.split('\n').length;
    return `Read ${lines} line${lines === 1 ? '' : 's'}`;
  }
  if (kind === 'command') {
    if (!output) return 'done';
    const firstLine = output.split('\n').find((l) => l.trim()) ?? '';
    return firstLine.length > 80 ? `${firstLine.slice(0, 77)}...` : firstLine || 'done';
  }
  return '';
};

const lineCount = (value: unknown): number => (typeof value === 'string' && value ? value.split('\n').length : 0);

const patchDiff = (patch: string): ChatDiffStat => {
  const { lines } = patchDiffLines(patch, Infinity);
  return { added: lines.filter((line) => line.kind === '+').length, removed: lines.filter((line) => line.kind === '-').length };
};

export const editDiff = (input: Record<string, unknown>): ChatDiffStat => {
  const parts = input.edits ?? input.changes;
  if (Array.isArray(parts)) {
    return parts.reduce<ChatDiffStat>((sum, edit) => {
      const part = editDiff((edit && typeof edit === 'object' ? edit : {}) as Record<string, unknown>);
      return { added: sum.added + part.added, removed: sum.removed + part.removed };
    }, { added: 0, removed: 0 });
  }
  if (typeof input.diff === 'string') return patchDiff(input.diff);
  if ('old_string' in input) return { added: lineCount(input.new_string), removed: lineCount(input.old_string) };
  return { added: lineCount(input.content), removed: 0 };
};

export const chatDiffStat = (rows: ChatLogRow[]): ChatDiffStat =>
  rows.reduce<ChatDiffStat>((sum, row) => {
    if (row.kind !== 'tool' || row.toolKind !== 'file_edit' || row.status !== 'ok') return sum;
    const part = editDiff((row.input && typeof row.input === 'object' ? row.input : {}) as Record<string, unknown>);
    return { added: sum.added + part.added, removed: sum.removed + part.removed };
  }, { added: 0, removed: 0 });

const PATCH_SKIP_PREFIXES = ['diff --git', 'index ', '--- ', '+++ ', '@@', '\\', 'old mode', 'new mode', 'similarity ', 'dissimilarity ', 'rename '];

export const patchDiffLines = (patch: string, maxRows: number = MAX_DIFF_ROWS): { lines: DiffLine[]; overflow: number } => {
  const lines: DiffLine[] = [];
  for (const line of patch.split('\n')) {
    if (line.length === 0 || PATCH_SKIP_PREFIXES.some((prefix) => line.startsWith(prefix))) continue;
    const kind = line[0] === '+' ? '+' : line[0] === '-' ? '-' : ' ';
    lines.push({ kind, text: line.slice(1) });
  }
  const overflow = Math.max(0, lines.length - maxRows);
  return { lines: lines.slice(0, maxRows), overflow };
};

export const rowSearchText = (row: ChatLogRow): string => {
  switch (row.kind) {
    case 'user':
      return row.text;
    case 'assistant':
      return row.text;
    case 'tool': {
      const summary = row.status === 'running' ? '' : toolResultSummary(row.title, row.toolKind, row.input, row.output, row.status === 'error');
      return `${row.title} ${summary}`;
    }
    default:
      return '';
  }
};

export const lastAssistantText = (events: ChatSessionEvent[]): string => {
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event.type === 'assistant_message') {
      if (event.text.trim()) return event.text;
      continue;
    }
    if (event.type === 'assistant_text_delta') {
      let text = '';
      let at = i;
      while (at >= 0 && events[at].type === 'assistant_text_delta') {
        const delta = events[at];
        if (delta.type === 'assistant_text_delta') text = delta.text + text;
        at--;
      }
      if (text.trim()) return text;
    }
  }
  return '';
};

export const notificationPreview = (text: string): string => {
  const clean = text.replace(/[\u0000-\u001F\u007F]/g, ' ').replace(/\s+/g, ' ').trim();
  return clean.length > 200 ? `${clean.slice(0, 197)}...` : clean;
};

export const errorHint = (errorClass: ChatErrorClass | null, resetsAt: number | null): string => {
  if (errorClass === 'usage_limit' && resetsAt !== null) {
    const resets = new Date(resetsAt * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });
    return `resets ${resets}`;
  }
  if (errorClass === 'prompt_too_long') return 'context too long - compact to continue';
  if (errorClass === 'auth') return 'sign in again to continue';
  return '';
};

const RECOMMENDED_SUFFIX = /\s*\(recommended\)\s*$/i;

export const splitRecommended = (label: string) => ({
  text: label.replace(RECOMMENDED_SUFFIX, ''),
  recommended: RECOMMENDED_SUFFIX.test(label)
});
