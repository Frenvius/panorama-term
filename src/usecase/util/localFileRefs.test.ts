import { describe, expect, test } from 'bun:test';

import { renderMarkdown } from './markdownRender';
import { resolveLocalTarget } from './localFileRefs';

describe('resolveLocalTarget', () => {
  test('accepts absolute windows and posix paths', () => {
    expect(resolveLocalTarget('C:\\a\\shot.png', 'C:\\w', true)).toEqual({ path: 'C:\\a\\shot.png', name: 'shot.png', image: true });
    expect(resolveLocalTarget('C:/a/r.pdf', 'C:\\w', false)).toEqual({ path: 'C:/a/r.pdf', name: 'r.pdf', image: false });
    expect(resolveLocalTarget('/tmp/x.txt', '/w', false)?.name).toBe('x.txt');
  });

  test('converts and decodes file urls', () => {
    expect(resolveLocalTarget('file:///C:/x%20y/z.PNG', 'C:\\w', true)).toEqual({ path: 'C:/x y/z.PNG', name: 'z.PNG', image: true });
    expect(resolveLocalTarget('file:///tmp/q.txt', '/w', false)?.path).toBe('/tmp/q.txt');
  });

  test('ignores urls and anchors', () => {
    for (const target of ['http://x/y.png', 'https://x/y.png', 'mailto:a@b.c', '#top', '']) {
      expect(resolveLocalTarget(target, 'C:\\w', true)).toBeNull();
    }
  });

  test('resolves relative paths for images only', () => {
    expect(resolveLocalTarget('out/a.png', 'C:\\w', true)?.path).toBe('C:\\w\\out/a.png');
    expect(resolveLocalTarget('notes.txt', 'C:\\w', false)).toBeNull();
  });
});

describe('markdown targets reach the slots raw', () => {
  const collect = (src: string) => {
    const seen: string[] = [];
    const slots = {
      code: () => null,
      image: (href: string) => (seen.push(`img:${href}`), null),
      link: (href: string) => (seen.push(`link:${href}`), null)
    };
    renderMarkdown(src, slots);
    return seen;
  };

  test('windows paths, angle brackets and titles', () => {
    expect(collect('![a](C:\\x\\shot.png) [r](C:\\x\\r.pdf) ![b](<C:\\my dir\\b.png> "t")')).toEqual([
      'img:C:\\x\\shot.png',
      'link:C:\\x\\r.pdf',
      'img:C:\\my dir\\b.png'
    ]);
  });
});
