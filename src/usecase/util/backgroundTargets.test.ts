import { expect, test } from 'bun:test';

import { backgroundTargets } from '~/usecase/util/backgroundTargets';

import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { SpaceState } from '~/domain/interfaces/space.interface';

const tile = (id: string, extra: Partial<Tile> = {}): Tile => ({ id, type: 'term', x: 0, y: 0, width: 1, height: 1, zIndex: 0, ...extra });
const space = (id: string, tiles: Tile[]): SpaceState => ({ id, name: id, state: { version: 1, tiles, viewport: { zoom: 1, centerX: 0, centerY: 0 } } });

test('watches unmounted terminals across spaces, excluding workers', () => {
  const spaces = [space('first', [tile('mounted')]), space('second', [tile('new'), tile('worker', { orchWorker: true })]), space('third', [tile('other')])];
  expect(backgroundTargets(spaces, (id) => id === 'mounted').map(({ tileId, spaceId }) => [tileId, spaceId]))
    .toEqual([['new', 'second'], ['other', 'third']]);
});
