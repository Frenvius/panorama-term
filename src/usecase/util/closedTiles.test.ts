import { expect, test } from 'bun:test';

import { closedTileIds, storedTileIds } from '~/usecase/util/closedTiles';

import type { SpaceState } from '~/domain/interfaces/space.interface';

const space = (id: string, tileIds: string[]) =>
  ({ id, name: id, state: { tiles: tileIds.map((tileId) => ({ id: tileId })) } }) as unknown as SpaceState;

test('reports tiles that no space holds anymore', () => {
  const known = storedTileIds([space('a', ['t1', 't2']), space('b', ['t3'])]);
  expect(closedTileIds(known, storedTileIds([space('a', ['t1'])]))).toEqual(['t2', 't3']);
});

test('a tile moved to another space is not closed', () => {
  const known = storedTileIds([space('a', ['t1']), space('b', [])]);
  expect(closedTileIds(known, storedTileIds([space('a', []), space('b', ['t1'])]))).toEqual([]);
});

test('a new tile that was never stored is not closed', () => {
  expect(closedTileIds(new Set(['t1']), new Set(['t1', 't2']))).toEqual([]);
});
