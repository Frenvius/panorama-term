import type { Tile, Frame } from '~/domain/interfaces/canvas.interface';

import { test, expect, describe } from 'bun:test';

import { buildProjectGroups, tileOwnerResolver } from '~/usecase/util/projectGroups';

const makeTile = (id: string, overrides: Partial<Tile> = {}): Tile => ({
  id,
  type: 'term',
  x: 0,
  y: 0,
  width: 100,
  height: 80,
  zIndex: 1,
  ...overrides
});

const makeFrame = (id: string, x: number, y: number, w: number, h: number, overrides: Partial<Frame> = {}): Frame => ({
  id,
  x,
  y,
  width: w,
  height: h,
  title: id,
  color: '#000',
  ...overrides
});

describe('buildProjectGroups - frame groups', () => {
  test('tile in smallest frame wins (tie: later frame in array)', () => {
    const large = makeFrame('large', 0, 0, 400, 400);
    const small = makeFrame('small', 50, 50, 100, 100);
    const tile = makeTile('t1', { x: 70, y: 70, width: 20, height: 20 });

    const groups = buildProjectGroups({ frames: [large, small], tiles: [tile], projects: [] });
    const largeGroup = groups.find((g) => g.frameId === 'large')!;
    const smallGroup = groups.find((g) => g.frameId === 'small')!;
    expect(smallGroup.tiles).toContain(tile);
    expect(largeGroup.tiles).toHaveLength(0);
  });

  test('explicit frame path is used over inferred', () => {
    const frame = makeFrame('f1', 0, 0, 400, 400, { path: '/explicit/path' });
    const tile = makeTile('t1', { x: 100, y: 100, cwd: '/other/path' });
    const groups = buildProjectGroups({ frames: [frame], tiles: [tile], projects: ['/explicit/path', '/other/path'] });
    const group = groups.find((g) => g.frameId === 'f1')!;
    expect(group.path).toBe('/explicit/path');
  });

  test('frame with no explicit path gets null path regardless of member tiles', () => {
    const frame = makeFrame('f1', 0, 0, 1000, 1000);
    const projects = ['/proj/a', '/proj/b'];
    const tiles = [
      makeTile('t1', { x: 100, y: 100, cwd: '/proj/a' }),
      makeTile('t2', { x: 200, y: 200, cwd: '/proj/a' }),
      makeTile('t3', { x: 300, y: 300, cwd: '/proj/b' })
    ];
    const groups = buildProjectGroups({ frames: [frame], tiles, projects });
    const group = groups.find((g) => g.frameId === 'f1')!;
    expect(group.path).toBeNull();
  });

  test('duplicate path: first frame in array wins in outside routing', () => {
    const f1 = makeFrame('f1', 0, 0, 200, 200, { path: '/proj/a' });
    const f2 = makeFrame('f2', 300, 0, 200, 200, { path: '/proj/a' });
    const outside = makeTile('t1', { x: 1000, y: 1000, cwd: '/proj/a' });
    const groups = buildProjectGroups({ frames: [f1, f2], tiles: [outside], projects: ['/proj/a'] });
    const g1 = groups.find((g) => g.frameId === 'f1')!;
    const g2 = groups.find((g) => g.frameId === 'f2')!;
    expect(g1.outside).toContain(outside);
    expect(g2.outside).toHaveLength(0);
  });

  test('path is null when no member tiles match any project', () => {
    const frame = makeFrame('f1', 0, 0, 1000, 1000);
    const tile = makeTile('t1', { x: 100, y: 100 });
    const groups = buildProjectGroups({ frames: [frame], tiles: [tile], projects: [] });
    const group = groups.find((g) => g.frameId === 'f1')!;
    expect(group.path).toBeNull();
  });

  test('drifted contains member tiles whose tileProject differs from explicit frame path', () => {
    const frame = makeFrame('f1', 0, 0, 1000, 1000, { path: '/proj/a' });
    const projects = ['/proj/a', '/proj/b'];
    const tiles = [
      makeTile('t1', { x: 100, y: 100, cwd: '/proj/a' }),
      makeTile('t2', { x: 200, y: 200, cwd: '/proj/a' }),
      makeTile('t3', { x: 300, y: 300, cwd: '/proj/b' })
    ];
    const groups = buildProjectGroups({ frames: [frame], tiles, projects });
    const group = groups.find((g) => g.frameId === 'f1')!;
    expect(group.drifted).toEqual(['t3']);
  });

  test('drifted is empty when group path is null', () => {
    const frame = makeFrame('f1', 0, 0, 1000, 1000);
    const tile = makeTile('t1', { x: 100, y: 100, cwd: '/proj/a' });
    const groups = buildProjectGroups({ frames: [frame], tiles: [tile], projects: [] });
    const group = groups.find((g) => g.frameId === 'f1')!;
    expect(group.drifted).toHaveLength(0);
  });

  test('tiles with no candidate path are not drifted even if path differs', () => {
    const frame = makeFrame('f1', 0, 0, 1000, 1000, { path: '/proj/a' });
    const tile = makeTile('t1', { x: 100, y: 100, type: 'note' });
    const groups = buildProjectGroups({ frames: [frame], tiles: [tile], projects: ['/proj/a'] });
    const group = groups.find((g) => g.frameId === 'f1')!;
    expect(group.drifted).toHaveLength(0);
  });
});

describe('buildProjectGroups - outside routing', () => {
  test('deduplicates tile ids before assigning frame, outside, path and loose groups', () => {
    const frame = makeFrame('f1', 0, 0, 200, 200, { path: '/proj/a' });
    const tiles = [
      makeTile('inside', { x: 10, y: 10, cwd: '/proj/b' }),
      makeTile('outside', { x: 500, y: 500, cwd: '/proj/a' }),
      makeTile('path', { x: 500, y: 500, cwd: '/proj/b' }),
      makeTile('loose', { x: 500, y: 500 })
    ];
    const groups = buildProjectGroups({ frames: [frame], tiles: tiles.flatMap((tile) => [tile, { ...tile }]), projects: ['/proj/a', '/proj/b'] });
    expect(groups.map((group) => [group.kind, group.tiles.map((tile) => tile.id), group.outside.map((tile) => tile.id), group.drifted])).toEqual([
      ['frame', ['inside'], ['outside'], ['inside']],
      ['loose', ['path', 'loose'], [], []]
    ]);
  });

  test('non-frame tile matching explicit frame path goes to frame outside, not loose', () => {
    const frame = makeFrame('f1', 0, 0, 200, 200, { path: '/proj/a' });
    const projects = ['/proj/a'];
    const inFrame = makeTile('t1', { x: 50, y: 50, width: 20, height: 20, cwd: '/proj/a' });
    const outside = makeTile('t2', { x: 500, y: 500, cwd: '/proj/a' });

    const groups = buildProjectGroups({ frames: [frame], tiles: [inFrame, outside], projects });
    const frameGroup = groups.find((g) => g.frameId === 'f1')!;
    const looseGroup = groups.find((g) => g.kind === 'loose');

    expect(frameGroup.outside).toContain(outside);
    expect(looseGroup).toBeUndefined();
  });

  test('non-frame tile whose project has no frame goes to loose', () => {
    const projects = ['/proj/a'];
    const tile = makeTile('t1', { x: 0, y: 0, cwd: '/proj/a' });
    const groups = buildProjectGroups({ frames: [], tiles: [tile], projects });
    const looseGroup = groups.find((g) => g.kind === 'loose');
    expect(looseGroup).toBeDefined();
    expect(looseGroup!.tiles).toContain(tile);
  });


  test('non-frame tile with no cwd goes to loose group', () => {
    const tile = makeTile('t1', { x: 0, y: 0 });
    const groups = buildProjectGroups({ frames: [], tiles: [tile], projects: [] });
    const looseGroup = groups.find((g) => g.kind === 'loose');
    expect(looseGroup).toBeDefined();
    expect(looseGroup!.tiles).toContain(tile);
  });

  test('loose group is omitted when empty', () => {
    const groups = buildProjectGroups({ frames: [], tiles: [], projects: [] });
    expect(groups.find((g) => g.kind === 'loose')).toBeUndefined();
  });
});

describe('buildProjectGroups - empty project groups', () => {
  test('does not emit a path group for a project with no frame', () => {
    const groups = buildProjectGroups({ frames: [], tiles: [], projects: ['/proj/a'] });
    const pg = groups.find((g) => g.kind === 'path');
    expect(pg).toBeUndefined();
  });

  test('does not emit path group for project covered by frame path', () => {
    const frame = makeFrame('f1', 0, 0, 200, 200, { path: '/proj/a' });
    const groups = buildProjectGroups({ frames: [frame], tiles: [], projects: ['/proj/a'] });
    const pathGroups = groups.filter((g) => g.kind === 'path');
    expect(pathGroups).toHaveLength(0);
  });

  test('does not emit empty path group for a project whose tiles sit in another project frame', () => {
    const frame = makeFrame('f1', 0, 0, 1000, 1000, { path: '/game/client' });
    const tiles = [makeTile('c', { x: 10, y: 10, cwd: '/game/client' }), makeTile('s', { x: 10, y: 400, cwd: '/game/server' })];
    const groups = buildProjectGroups({ frames: [frame], tiles, projects: ['/game/client', '/game/server'] });
    expect(groups.filter((g) => g.kind === 'path')).toHaveLength(0);
    expect(groups[0]!.tiles.map((t) => t.id)).toEqual(['c', 's']);
  });
});

describe('buildProjectGroups - ordering', () => {
  test('frame groups come first in frames order', () => {
    const f1 = makeFrame('f1', 0, 0, 100, 100);
    const f2 = makeFrame('f2', 200, 0, 100, 100);
    const groups = buildProjectGroups({ frames: [f1, f2], tiles: [], projects: [] });
    expect(groups[0]?.frameId).toBe('f1');
    expect(groups[1]?.frameId).toBe('f2');
  });

  test('frame groups follow frames array order', () => {
    const f1 = makeFrame('f1', 0, 0, 100, 100, { path: '/proj/a' });
    const f2 = makeFrame('f2', 200, 0, 100, 100, { path: '/proj/b' });
    const groups = buildProjectGroups({ frames: [f1, f2], tiles: [], projects: ['/proj/b', '/proj/a'] });
    expect(groups[0]?.frameId).toBe('f1');
    expect(groups[1]?.frameId).toBe('f2');
  });

  test('loose group is last', () => {
    const projects = ['/proj/a'];
    const tiles = [
      makeTile('t1', { x: 0, y: 0, cwd: '/proj/a' }),
      makeTile('t2', { x: 0, y: 0 })
    ];
    const groups = buildProjectGroups({ frames: [], tiles, projects });
    expect(groups[groups.length - 1]?.kind).toBe('loose');
  });

  test('frame group key uses frame id', () => {
    const frame = makeFrame('f1', 0, 0, 100, 100, { path: '/proj/a' });
    const groups = buildProjectGroups({ frames: [frame], tiles: [], projects: ['/proj/a'] });
    const fg = groups.find((g) => g.kind === 'frame')!;
    expect(fg.key).toBe('frame:f1');
  });
});

describe('tileOwnerResolver', () => {
  test('gives a pathless note inside a project frame to that frame project', () => {
    const frame: Frame = { id: 'f1', x: 0, y: 0, width: 800, height: 600, title: 'B', color: '#6b7280', path: '/b/bar' };
    const note = makeTile('n1', { x: 20, y: 20, type: 'note' });
    expect(tileOwnerResolver({ frames: [frame], tiles: [note], projects: ['/a/foo', '/b/bar'] })(note)).toBe('/b/bar');
  });

  test('lets the frame win over a terminal path, like the canvas groups do', () => {
    const frame: Frame = { id: 'f1', x: 0, y: 0, width: 800, height: 600, title: 'B', color: '#6b7280', path: '/b/bar' };
    const term = makeTile('t1', { x: 20, y: 20, cwd: '/a/foo' });
    expect(tileOwnerResolver({ frames: [frame], tiles: [term], projects: ['/a/foo', '/b/bar'] })(term)).toBe('/b/bar');
  });

  test('falls back to the tile path outside frames', () => {
    const term = makeTile('t1', { x: 2000, y: 2000, cwd: '/a/foo' });
    expect(tileOwnerResolver({ frames: [], tiles: [term], projects: ['/a/foo', '/b/bar'] })(term)).toBe('/a/foo');
  });
});
