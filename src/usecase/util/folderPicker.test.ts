import type { DirEntry } from '~/adapter/fs/fs.client';

import { test, expect } from 'bun:test';

import { completionFor, buildFolderSections } from '~/usecase/util/folderPicker';
import { asFolder, splitQuery, folderCrumbs, folderTarget, parentFolder, isAbsolutePath, cleanPastedPath } from '~/usecase/util/folderPath';

const dir = (name: string, ignored = false): DirEntry => ({ name, ignored, dir: true, path: `D:/work\\${name}` });

const names = (needle: string, folders: DirEntry[], recents: string[] = []) =>
  buildFolderSections({ needle, folders, recents }).map((s) => [s.kind, ...s.rows.map((r) => r.name)]);

test('splits a query into the folder to list and the text to match', () => {
  expect(splitQuery('D:/work/pan')).toEqual({ dir: 'D:/work/', needle: 'pan' });
  expect(splitQuery('D:/work/')).toEqual({ dir: 'D:/work/', needle: '' });
  expect(splitQuery('pan')).toEqual({ dir: '', needle: 'pan' });
});

test('walks up to the drive list and to the unix root', () => {
  expect(parentFolder('D:/work/app/')).toBe('D:/work/');
  expect(parentFolder('D:/work/')).toBe('D:/');
  expect(parentFolder('D:/')).toBe('');
  expect(parentFolder('/usr/')).toBe('/');
  expect(parentFolder('/')).toBe('');
  expect(parentFolder('')).toBe('');
});

test('keeps the slash only on roots', () => {
  expect(folderTarget('D:/')).toBe('D:/');
  expect(folderTarget('/')).toBe('/');
  expect(folderTarget('D:/work/')).toBe('D:/work');
  expect(asFolder('D:/work')).toBe('D:/work/');
  expect(asFolder('')).toBe('');
});

test('builds one crumb per level', () => {
  expect(folderCrumbs('D:/work/app/').map((c) => c.label)).toEqual(['Computer', 'D:', 'work', 'app']);
  expect(folderCrumbs('/usr/lib/').map((c) => c.dir)).toEqual(['', '/', '/usr/', '/usr/lib/']);
  expect(folderCrumbs('')).toEqual([{ dir: '', label: 'Computer' }]);
});

test('accepts quoted and backslash paths from the clipboard', () => {
  expect(cleanPastedPath(' "D:\\work\\app" ')).toBe('D:/work/app');
  expect(isAbsolutePath('D:/work')).toBe(true);
  expect(isAbsolutePath('~/work')).toBe(true);
  expect(isAbsolutePath('/usr')).toBe(true);
  expect(isAbsolutePath('app')).toBe(false);
});

test('without a needle recents come first and noise folders sink', () => {
  expect(names('', [dir('.git-hooks'), dir('dist', true), dir('src')], ['C:/x/app'])).toEqual([
    ['recent', 'app'],
    ['folder', 'src', '.git-hooks', 'dist']
  ]);
});

test('prefix beats substring beats fuzzy', () => {
  expect(names('pan', [dir('p-a-n'), dir('my-pan'), dir('panorama'), dir('pan')])).toEqual([
    ['folder', 'pan', 'panorama', 'my-pan', 'p-a-n']
  ]);
});

test('the section with the best match leads and duplicates collapse into folders', () => {
  expect(names('pmo', [dir('panorama-mobile')], ['C:/x/pmo-core'])[0][0]).toBe('recent');
  expect(names('app', [dir('app')], ['D:/work/app'])).toEqual([['folder', 'app']]);
});

test('recents also match by parent path', () => {
  expect(names('tinnova', [], ['C:/tinnova/core'])).toEqual([['recent', 'core']]);
});

test('completes only a folder that starts with the typed text', () => {
  const [section] = buildFolderSections({ needle: 'PAN', recents: [], folders: [dir('panorama')] });
  expect(completionFor(section.rows[0], 'PAN')).toBe('orama');
  expect(completionFor(section.rows[0], 'rama')).toBe('');
  expect(completionFor(null, '')).toBe('');
});
