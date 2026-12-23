import { expect, test } from 'bun:test';

import {
  chatDiffStat,
  buildGroupSummary,
  errorHint,
  formatDuration,
  isCollapsibleToolKind,
  lastAssistantText,
  notificationPreview,
  patchDiffLines,
  rowSearchText,
  toolMainArg,
  toolResultSummary
} from './chatFormat';

test('formatDuration formats seconds only', () => {
  expect(formatDuration(0)).toBe('0s');
  expect(formatDuration(5500)).toBe('5s');
  expect(formatDuration(59999)).toBe('59s');
});

test('formatDuration formats minutes and seconds', () => {
  expect(formatDuration(61000)).toBe('1m 1s');
  expect(formatDuration(120000)).toBe('2m 0s');
  expect(formatDuration(125000)).toBe('2m 5s');
});

test('buildGroupSummary single kind', () => {
  expect(buildGroupSummary(['file_read'], false)).toBe('Read 1 file');
  expect(buildGroupSummary(['file_read', 'file_read', 'file_read'], false)).toBe('Read 3 files');
  expect(buildGroupSummary(['search'], false)).toBe('Searched for 1 pattern');
  expect(buildGroupSummary(['command', 'command'], false)).toBe('Ran 2 shell commands');
});

test('buildGroupSummary multiple kinds in fixed order', () => {
  expect(buildGroupSummary(['command', 'file_read', 'file_read'], false)).toBe('Read 2 files, ran 1 shell command');
  expect(buildGroupSummary(['web', 'search', 'search', 'search'], false)).toBe('Searched for 3 patterns, fetched 1 URL');
});

test('buildGroupSummary counts mcp calls per server and other tools', () => {
  const kinds = [
    { other: 'mcp___hypothesi_tauri-mcp-server__webview_execute_js' },
    { other: 'mcp___hypothesi_tauri-mcp-server__driver_session' },
    { other: 'Skill' },
    'command' as const
  ];
  expect(buildGroupSummary(kinds, false)).toBe('Called hypothesi_tauri-mcp-server 2 times, called 1 tool, ran 1 shell command');
});

test('buildGroupSummary uses present tense while active', () => {
  expect(buildGroupSummary(['search', 'command'], true)).toBe('Searching for 1 pattern, running 1 shell command');
});

test('isCollapsibleToolKind', () => {
  expect(isCollapsibleToolKind('file_read')).toBe(true);
  expect(isCollapsibleToolKind('search')).toBe(true);
  expect(isCollapsibleToolKind('web')).toBe(true);
  expect(isCollapsibleToolKind('command')).toBe(true);
  expect(isCollapsibleToolKind({ other: 'mcp__x__y' })).toBe(true);
  expect(isCollapsibleToolKind('file_edit')).toBe(false);
  expect(isCollapsibleToolKind({ other: 'Agent' })).toBe(false);
  expect(isCollapsibleToolKind({ other: 'AskUserQuestion' })).toBe(false);
});

test('toolMainArg extracts relative file path', () => {
  expect(toolMainArg({ file_path: '/home/user/project/src/foo.ts' }, 'file_read', '/home/user/project')).toBe('src/foo.ts');
  expect(toolMainArg({ file_path: '/home/user/project/src/foo.ts' }, 'file_edit', '/home/user/project')).toBe('src/foo.ts');
});

test('toolMainArg returns full path when cwd does not match', () => {
  expect(toolMainArg({ file_path: '/other/foo.ts' }, 'file_read', '/home/user/project')).toBe('/other/foo.ts');
});

test('toolMainArg extracts command', () => {
  expect(toolMainArg({ command: 'ls -la' }, 'command', '/tmp')).toBe('ls -la');
});

test('toolMainArg extracts skill name', () => {
  expect(toolMainArg({ skill: 'frontend-spec' }, { other: 'skill' }, '')).toBe('frontend-spec');
});

test('toolMainArg extracts search pattern', () => {
  expect(toolMainArg({ pattern: 'useState' }, 'search', '')).toBe('useState');
});

test('toolResultSummary for Edit', () => {
  const summary = toolResultSummary('Edit', 'file_edit', { old_string: 'a\nb\nc', new_string: 'd\ne' }, '', false);
  expect(summary).toBe('removed 3 lines, added 2 lines');
});

test('toolResultSummary for Edit single line', () => {
  const summary = toolResultSummary('Edit', 'file_edit', { old_string: 'a', new_string: 'b' }, '', false);
  expect(summary).toBe('removed 1 line, added 1 line');
});

test('toolResultSummary for Write', () => {
  const summary = toolResultSummary('Write', 'file_edit', { file_path: 'x', content: 'a\nb\nc' }, '', false);
  expect(summary).toBe('Wrote 3 lines');
});

test('toolResultSummary for Read by kind', () => {
  const summary = toolResultSummary('Read', 'file_read', {}, 'line1\nline2\nline3', false);
  expect(summary).toBe('Read 3 lines');
});

test('toolResultSummary error returns first line', () => {
  const summary = toolResultSummary('Bash', 'command', {}, 'error: file not found\nmore details', true);
  expect(summary).toBe('error: file not found');
});

test('chatDiffStat sums finished edits and writes only', () => {
  const tool = (id: string, input: unknown, status: 'running' | 'ok' | 'error' = 'ok') => ({
    id,
    kind: 'tool' as const,
    callId: id,
    toolKind: 'file_edit' as const,
    title: 'Edit',
    input,
    output: '',
    status
  });
  expect(
    chatDiffStat([
      tool('a', { old_string: 'x\ny', new_string: 'x\ny\nz' }),
      tool('b', { content: 'one\ntwo' }),
      tool('c', { edits: [{ old_string: 'p', new_string: '' }, { old_string: '', new_string: 'q' }] }),
      tool('d', { old_string: 'skip', new_string: 'skip' }, 'error'),
      tool('e', { content: 'skip' }, 'running'),
      tool('f', { changes: [{ path: 'a', diff: '@@ -1 +1 @@\n-old\n+new' }] })
    ])
  ).toEqual({ added: 7, removed: 4 });
  expect(chatDiffStat([])).toEqual({ added: 0, removed: 0 });
});

test('mcp and image tool kinds do not crash summaries or collapsing', () => {
  const mcp = { mcp: { server: 'srv', tool: 'do' } } as const;
  expect(isCollapsibleToolKind(mcp)).toBe(true);
  expect(isCollapsibleToolKind('image')).toBe(true);
  expect(buildGroupSummary([mcp, mcp, 'image'], false)).toBe('Called srv 2 times, called 1 tool');
});

test('patchDiffLines strips git headers and keeps body lines', () => {
  const patch = [
    'diff --git a/x.txt b/x.txt',
    'index 1234567..89abcde 100644',
    '--- a/x.txt',
    '+++ b/x.txt',
    '@@ -1,2 +1,3 @@',
    ' ctx',
    '-old',
    '+new',
    '\\ No newline at end of file'
  ].join('\n');
  expect(patchDiffLines(patch)).toEqual({ lines: [{ kind: ' ', text: 'ctx' }, { kind: '-', text: 'old' }, { kind: '+', text: 'new' }], overflow: 0 });
});

test('patchDiffLines caps rows and reports overflow', () => {
  const patch = Array.from({ length: 5 }, (_, i) => `+line${i}`).join('\n');
  expect(patchDiffLines(patch, 3)).toEqual({ lines: [{ kind: '+', text: 'line0' }, { kind: '+', text: 'line1' }, { kind: '+', text: 'line2' }], overflow: 2 });
});

test('errorHint covers usage limit, long prompt and auth', () => {
  expect(errorHint('usage_limit', 0)).toContain('resets');
  expect(errorHint('usage_limit', null)).toBe('');
  expect(errorHint('prompt_too_long', null)).toBe('context too long - compact to continue');
  expect(errorHint('auth', null)).toBe('sign in again to continue');
  expect(errorHint(null, null)).toBe('');
});

test('rowSearchText covers user, assistant and tool title/summary only', () => {
  expect(rowSearchText({ id: 'u0', kind: 'user', text: 'hello world', images: [], turn: 0, at: null })).toBe('hello world');
  expect(rowSearchText({ id: 'am1', kind: 'assistant', messageId: 'm1', text: 'hi there', streaming: false })).toBe('hi there');
  const tool = {
    id: 't1',
    kind: 'tool',
    callId: 'c1',
    toolKind: 'command',
    title: 'Bash',
    input: { command: 'ls' },
    output: 'file.txt',
    status: 'ok'
  } as const;
  const text = rowSearchText(tool);
  expect(text).toContain('Bash');
  expect(text).toContain('file.txt');
  expect(rowSearchText({ id: 'p1', kind: 'permission', requestId: 'r', callId: null, toolKind: 'command', title: 'x', detail: 'y', decision: null })).toBe('');
});

test('lastAssistantText picks the latest assistant text from a batch', () => {
  expect(lastAssistantText([{ type: 'assistant_message', message_id: 'm1', text: 'first' }, { type: 'turn_completed', usage: null, cost_usd: null }])).toBe('first');
  expect(
    lastAssistantText([
      { type: 'assistant_text_delta', message_id: 'm1', text: 'ab' },
      { type: 'assistant_text_delta', message_id: 'm1', text: 'cd' },
      { type: 'turn_completed', usage: null, cost_usd: null }
    ])
  ).toBe('abcd');
  expect(lastAssistantText([{ type: 'tool_call', call_id: 'c1', kind: 'command', title: 'x', input: null }])).toBe('');
});

test('notificationPreview sanitizes whitespace and truncates at 200 chars', () => {
  expect(notificationPreview('  a\n\nb  ')).toBe('a b');
  expect(notificationPreview('line1\u0000line2')).toBe('line1 line2');
  const long = notificationPreview('x'.repeat(250));
  expect(long).toHaveLength(200);
  expect(long.endsWith('...')).toBe(true);
});
