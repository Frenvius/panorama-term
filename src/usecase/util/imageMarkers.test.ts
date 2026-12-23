import { expect, test } from 'bun:test';

import { splitImageMarkers, stripImageMarkers } from './imageMarkers';

test('markers become image segments in place, in any order', () => {
  expect(splitImageMarkers('use [Image #2] not [Image #1].', ['a.png', 'b.png'])).toEqual([
    { kind: 'text', text: 'use ' },
    { kind: 'image', label: 'Image #2', path: 'b.png' },
    { kind: 'text', text: ' not ' },
    { kind: 'image', label: 'Image #1', path: 'a.png' },
    { kind: 'text', text: '.' }
  ]);
});

test('a marker without a matching image stays as text', () => {
  expect(splitImageMarkers('typed [Image #3]', ['a.png'])).toEqual([{ kind: 'text', text: 'typed [Image #3]' }]);
});

test('stripping leaves only what was typed', () => {
  expect(stripImageMarkers('/compact [Image #1]')).toBe('/compact');
  expect(stripImageMarkers('[Image #1] [Image #2]')).toBe('');
});
