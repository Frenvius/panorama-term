import { Glob } from 'bun';
import { expect, test } from 'bun:test';

import { THEME_COLORS } from '~/usecase/util/pluginTheme';

const SRC = `${import.meta.dir}/../..`;
const NOT_THEMED = /^(font|shell|window-controls|os)-/;
const PLUGIN_ONLY = ['note-surface', 'note-ink'];

const files = await Promise.all(
  [...new Glob('**/*.{scss,ts,tsx}').scanSync(SRC)]
    .filter((path) => !/\.(test|spec)\.ts$/.test(path))
    .map(async (path) => ({ path: path.replaceAll('\\', '/'), text: await Bun.file(`${SRC}/${path}`).text() }))
);
const globalCss = files.find((f) => f.path === 'styles/global.scss')!.text;

const names = (text: string, pattern: RegExp): string[] => [...text.matchAll(pattern)].map((m) => m[1]);

test('every design token can be set by a plugin theme, and every themeable token exists', () => {
  const tokens = new Set(names(globalCss, /^ {2}--([\w-]+):/gm).filter((name) => !NOT_THEMED.test(name)));
  expect([...tokens].filter((name) => !THEME_COLORS.includes(name))).toEqual([]);
  expect(THEME_COLORS.filter((name) => !tokens.has(name) && !PLUGIN_ONLY.includes(name))).toEqual([]);
});

test('no style reads a CSS variable that is never set', () => {
  const known = new Set([...PLUGIN_ONLY, ...files.flatMap((f) => names(f.text, /(?<!var\()--([\w-]+)['"\]]*(?: as string\])?\s*[:,)]/g))]);
  const missing = files.flatMap((f) =>
    names(f.text, /var\(--([\w-]+)/g)
      .filter((name) => !known.has(name))
      .map((name) => `${f.path}: --${name}`)
  );
  expect(missing).toEqual([]);
});
