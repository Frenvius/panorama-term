import { expect, test } from 'bun:test';

import {
  buildGroupSummary,
  formatDuration,
  isCollapsibleToolKind,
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
  expect(buildGroupSummary({ file_read: 1 })).toBe('Read 1 file');
  expect(buildGroupSummary({ file_read: 3 })).toBe('Read 3 files');
  expect(buildGroupSummary({ search: 1 })).toBe('Searched for 1 pattern');
  expect(buildGroupSummary({ command: 2 })).toBe('Ran 2 shell commands');
});

test('buildGroupSummary multiple kinds', () => {
  expect(buildGroupSummary({ file_read: 2, command: 1 })).toBe('Read 2 files, ran 1 shell command');
  expect(buildGroupSummary({ search: 3, web: 1 })).toBe('Searched for 3 patterns, fetched 1 URL');
});

test('isCollapsibleToolKind', () => {
  expect(isCollapsibleToolKind('file_read')).toBe(true);
  expect(isCollapsibleToolKind('search')).toBe(true);
  expect(isCollapsibleToolKind('web')).toBe(true);
  expect(isCollapsibleToolKind('command')).toBe(true);
  expect(isCollapsibleToolKind('file_edit')).toBe(false);
  expect(isCollapsibleToolKind({ other: 'x' })).toBe(false);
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
