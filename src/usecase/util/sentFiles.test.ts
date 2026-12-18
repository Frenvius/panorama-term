import { describe, expect, test } from 'bun:test';

import { parseSentFiles } from './sentFiles';

describe('parseSentFiles', () => {
  test('keeps absolute paths, resolves relative ones against cwd and flags images', () => {
    const view = parseSentFiles({ files: ['C:\\a\\x.PNG', 'docs/n.pdf', 4], caption: ' hi ' }, 'C:\\work\\');
    expect(view.caption).toBe('hi');
    expect(view.files).toEqual([
      { path: 'C:\\a\\x.PNG', name: 'x.PNG', image: true },
      { path: 'C:\\work\\docs/n.pdf', name: 'n.pdf', image: false }
    ]);
  });

  test('tolerates missing input', () => {
    expect(parseSentFiles(undefined, '/w')).toEqual({ caption: '', files: [] });
  });
});
