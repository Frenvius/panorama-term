import { describe, it, expect } from 'bun:test';

import type { Tile } from '~/domain/interfaces/canvas.interface';

import { isHeadlessTile } from '~/usecase/util/headlessTile';

describe('isHeadlessTile', () => {
  const baseTile: Tile = { id: 't1', type: 'term', x: 0, y: 0, width: 400, height: 300, zIndex: 1 };
  it('returns false for plain tile', () => expect(isHeadlessTile(baseTile)).toBe(false));
  it('returns true for orchWorker tile', () => expect(isHeadlessTile({ ...baseTile, orchWorker: true })).toBe(true));
});
