import { expect, test } from 'bun:test';

import { browsePickerRows, searchPickerRows } from './modelPickerSections';

const providers = [
  {
    provider: 'claude',
    label: 'Claude',
    models: [
      { id: 'opus-5-6', label: 'Opus 5.6' },
      { id: 'haiku-5-5', label: 'Haiku 5.5' },
      { id: 'opus-5-5', label: 'Opus 5.5', older: true }
    ]
  },
  { provider: 'custom', label: 'Custom', models: [{ id: 'local:8b', label: 'Local 8B' }] }
];

const shape = (sections: ReturnType<typeof browsePickerRows>) => sections.map((s) => [s.id, s.label, s.rows.map((r) => r.label)]);

test('without favorites the current models come first and carry no heading', () => {
  expect(shape(browsePickerRows({ providers, favorites: [] }, 'claude'))).toEqual([
    ['provider', null, ['Opus 5.6', 'Haiku 5.5']],
    ['older', 'Older', ['Opus 5.5']]
  ]);
});

test('favorites from every provider stay on top of any tab and are not repeated below', () => {
  const favorites = ['claude:opus-5-6', 'custom:local:8b'];
  expect(shape(browsePickerRows({ providers, favorites }, 'claude'))).toEqual([
    ['favorites', 'Favorites', ['Opus 5.6', 'Local 8B']],
    ['provider', 'Claude', ['Haiku 5.5']],
    ['older', 'Older', ['Opus 5.5']]
  ]);
  expect(shape(browsePickerRows({ providers, favorites }, 'custom'))).toEqual([
    ['favorites', 'Favorites', ['Opus 5.6', 'Local 8B']]
  ]);
});

test('a favorite missing from the catalog shows its id, a malformed one is skipped', () => {
  const favorites = ['claude:gone', 'broken', 'claude:'];
  expect(shape(browsePickerRows({ providers, favorites }, 'custom'))[0]).toEqual(['favorites', 'Favorites', ['gone']]);
});

test('search covers every provider and matches the provider name', () => {
  expect(searchPickerRows({ providers, favorites: [] }, ' 5.5 ')[0].rows.map((r) => r.label)).toEqual(['Haiku 5.5', 'Opus 5.5']);
  expect(searchPickerRows({ providers, favorites: [] }, 'custom')[0].rows.map((r) => r.label)).toEqual(['Local 8B']);
  expect(searchPickerRows({ providers, favorites: [] }, 'zzz')).toEqual([]);
});
