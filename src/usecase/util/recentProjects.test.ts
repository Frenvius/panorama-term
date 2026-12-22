import { test, expect } from 'bun:test';

import { mergeRecentProjects } from '~/usecase/util/recentProjects';

test('switching projects orders by use, not by the open project order', () => {
  const known = ['D:/a', 'D:/b', 'D:/c', 'D:/d'];
  const recent = ['D:/c', 'D:/a', 'D:/d', 'D:/b'].reduce<string[]>(
    (prev, path) => mergeRecentProjects({ known, opened: [path], recent: prev }),
    []
  );
  expect(recent).toEqual(['D:/b', 'D:/d', 'D:/a', 'D:/c']);
});

test('known projects never push out used ones', () => {
  const recent = Array.from({ length: 12 }, (_, i) => `D:/used-${i}`);
  expect(mergeRecentProjects({ recent, known: ['D:/x', 'D:/y'] })).toEqual(recent);
});

test('ignores the default project, blanks and case or slash duplicates', () => {
  expect(mergeRecentProjects({ opened: ['~', null, 'D:\\Work\\App\\'], recent: ['d:/work/app', 'D:/b'] })).toEqual([
    'D:/Work/App',
    'D:/b'
  ]);
});
