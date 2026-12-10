import { expect, test } from 'bun:test';

import { backgroundTargets } from '~/usecase/util/backgroundTargets';

import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { TabState } from '~/domain/interfaces/tab.interface';

const tile = (id: string, extra: Partial<Tile> = {}): Tile => ({ id, type: 'term', x: 0, y: 0, width: 1, height: 1, zIndex: 0, ...extra });
const tab = (id: string, tiles: Tile[]): TabState => ({ id, name: id, state: { version: 1, tiles, viewport: { zoom: 1, centerX: 0, centerY: 0 } } });

test('watches unmounted terminals across tabs, excluding workers', () => {
  const tabs = [tab('first', [tile('mounted')]), tab('second', [tile('new'), tile('worker', { orchWorker: true })]), tab('third', [tile('other')])];
  expect(backgroundTargets(tabs, (id) => id === 'mounted').map(({ tileId, tabId }) => [tileId, tabId]))
    .toEqual([['new', 'second'], ['other', 'third']]);
});