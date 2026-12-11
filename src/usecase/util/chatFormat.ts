import type { ChatToolKind } from '~/domain/interfaces/chatSession.interface';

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

export const formatTimeHHMM = (ts: number): string => {
  const d = new Date(ts);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
};

export const isCollapsibleToolKind = (kind: ChatToolKind): kind is 'file_read' | 'search' | 'web' | 'command' =>
  kind === 'file_read' || kind === 'search' || kind === 'web' || kind === 'command';

type CollapsibleKind = 'file_read' | 'search' | 'web' | 'command';

const KIND_DESC: Record<CollapsibleKind, (n: number) => string> = {
  file_read: (n) => (n === 1 ? 'Read 1 file' : `Read ${n} files`),
  search: (n) => (n === 1 ? 'Searched for 1 pattern' : `Searched for ${n} patterns`),
  web: (n) => (n === 1 ? 'Fetched 1 URL' : `Fetched ${n} URLs`),
  command: (n) => (n === 1 ? 'Ran 1 shell command' : `Ran ${n} shell commands`)
};

export const buildGroupSummary = (counts: Partial<Record<CollapsibleKind, number>>): string => {
  const parts: string[] = [];
  for (const kind of ['file_read', 'search', 'web', 'command'] as const) {
    const n = counts[kind];
    if (n) parts.push(KIND_DESC[kind](n));
  }
  if (parts.length === 0) return '';
  const first = parts[0].charAt(0).toUpperCase() + parts[0].slice(1);
  if (parts.length === 1) return first;
  const rest = parts.slice(1).map((p) => p.charAt(0).toLowerCase() + p.slice(1));
  return first + ', ' + rest.join(', ');
};

const relativePath = (filePath: string, cwd: string): string => {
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
