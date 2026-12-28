import type { Tile, Frame, CanvasState } from '~/domain/interfaces/canvas.interface';
import type { ProjectViewState } from '~/domain/interfaces/projectView.interface';

import { describe, expect, test } from 'bun:test';

import { frameOf } from '~/usecase/util/frame';
import { planTileMove, planProjectMove, stripTileFromProjectView } from '~/usecase/util/spaceMove';

const makeProjectView = (): ProjectViewState => ({
  projects: ['/work/app', '/work/other'],
  activeProject: '/work/app',
  byProject: {
    '/work/app': {
      layout: {
        type: 'split',
        direction: 'vertical',
        ratio: 0.5,
        first: { type: 'leaf', groupId: 'g1' },
        second: { type: 'leaf', groupId: 'g2' }
      },
      activeGroupId: 'g1',
      groups: {
        g1: { id: 'g1', tileIds: ['t1', 't-move'], activeTileId: 't1' },
        g2: { id: 'g2', tileIds: ['t2'], activeTileId: 't2' }
      }
    },
    '/work/other': {
      layout: { type: 'leaf', groupId: 'g3' },
      activeGroupId: 'g3',
      groups: {
        g3: { id: 'g3', tileIds: ['t3', 't-move'], activeTileId: 't-move' }
      }
    }
  }
});

describe('stripTileFromProjectView', () => {
  test('undefined projectView stays undefined', () => {
    expect(stripTileFromProjectView(undefined, 't-move')).toBeUndefined();
  });

  test('removed tile is gone from every panel group in every project', () => {
    const source = makeProjectView();
    const result = stripTileFromProjectView(source, 't-move');
    expect(result?.byProject['/work/app'].groups.g1.tileIds).toEqual(['t1']);
    expect(result?.byProject['/work/other'].groups.g3.tileIds).toEqual(['t3']);
    expect(result?.byProject['/work/app'].groups.g1.tileIds).not.toContain('t-move');
  });

  test('other tiles, group layout and panel layout stay untouched', () => {
    const source = makeProjectView();
    const result = stripTileFromProjectView(source, 't-move');
    const app = result?.byProject['/work/app'];
    expect(app?.layout).toBe(source.byProject['/work/app'].layout);
    expect(app?.groups.g2).toBe(source.byProject['/work/app'].groups.g2);
    expect(app?.activeGroupId).toBe('g1');
    expect(result?.byProject['/work/other'].layout).toBe(source.byProject['/work/other'].layout);
    expect(result?.projects).toEqual(source.projects);
    expect(result?.activeProject).toBe(source.activeProject);
  });

  test('active tile falls back to a remaining tile when the moved tile was active', () => {
    const source = makeProjectView();
    const result = stripTileFromProjectView(source, 't-move');
    expect(result?.byProject['/work/other'].groups.g3.activeTileId).toBe('t3');
  });

  test('panel states without the tile keep their identity', () => {
    const source = makeProjectView();
    const result = stripTileFromProjectView(source, 't-absent');
    expect(result?.byProject['/work/app']).toBe(source.byProject['/work/app']);
    expect(result?.byProject['/work/other']).toBe(source.byProject['/work/other']);
  });

  test('source projectView is not mutated', () => {
    const source = makeProjectView();
    stripTileFromProjectView(source, 't-move');
    expect(source.byProject['/work/app'].groups.g1.tileIds).toEqual(['t1', 't-move']);
    expect(source.byProject['/work/other'].groups.g3.tileIds).toEqual(['t3', 't-move']);
  });
});

const makeTile = (id: string, x: number, y: number, extra: Partial<Tile> = {}): Tile => ({
  id, x, y, type: 'term', width: 100, height: 100, zIndex: 1, ...extra
});
const makeFrame = (id: string, x: number, path?: string): Frame => ({
  id, x, y: 0, width: 400, height: 400, title: id, color: '#fff', path
});
const makeState = (tiles: Tile[], frames: Frame[], projectView?: ProjectViewState): CanvasState => ({
  version: 1, tiles, frames, projectView, viewport: { zoom: 1, centerX: 0, centerY: 0 }
});
const spacing = { gap: 16, pad: 24, barSpace: 32 };
const overlaps = (a: Frame, b: Frame) => a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;

describe('planTileMove', () => {
  test('moves the tile on top and opens its project in the target', () => {
    const source = makeState([makeTile('t1', 50, 50, { workspacePath: '/work/app' }), makeTile('t2', 200, 50)], [makeFrame('app', 0, '/work/app')]);
    const plan = planTileMove({ tileId: 't1', source, target: makeState([makeTile('x', 900, 50, { zIndex: 5 })], []), spacing });
    expect(plan?.source.tiles.map((t) => t.id)).toEqual(['t2']);
    expect(plan?.source.frames?.map((f) => f.id)).toEqual(['app']);
    expect(plan?.target.tiles.map((t) => [t.id, t.zIndex])).toEqual([['x', 5], ['t1', 6]]);
    expect(plan?.target.frames?.map((f) => f.path)).toEqual(['/work/app']);
  });

  const only = (tile: Tile, frames: Frame[] = []) => makeState([tile], frames);
  const moveOne = (source: CanvasState, target: CanvasState) => {
    const plan = planTileMove({ tileId: 't1', source, target, spacing });
    if (!plan) throw new Error('expected a plan');
    const tile = plan.target.tiles.find((t) => t.id === 't1')!;
    return { tile, target: plan.target, frames: plan.target.frames ?? [], owner: frameOf(plan.target.frames ?? [], tile) };
  };

  test('lands inside the project with the same folder, wherever it is', () => {
    const app = makeFrame('mine', 3000, '/work/APP');
    const source = only(makeTile('t1', 50, 50, { workspacePath: '/work/app' }), [makeFrame('app', 0, '/work/app')]);
    const roomy = moveOne(source, makeState([makeTile('x', 3024, 24)], [makeFrame('busy', 0, '/work/busy'), app]));
    expect(roomy.owner?.id).toBe('mine');
    expect(roomy.frames).toHaveLength(2);
    expect(roomy.target.projectView?.activeProject).toBe('/work/APP');

    const full = makeTile('x', 3024, 24, { width: 352, height: 352 });
    const walls = [makeFrame('right', 3410, '/work/r'), { ...makeFrame('below', 3000, '/work/b'), y: 410 }];
    const tight = moveOne(source, makeState([full], [app, ...walls]));
    expect(tight.owner?.id).toBe('mine');
    expect(frameOf(tight.frames, tight.target.tiles.find((t) => t.id === 'x')!)?.id).toBe('mine');
  });

  test('brings its project along instead of landing in another one', () => {
    const source = only(makeTile('t1', 50, 50, { cwd: '/work/app' }), [{ ...makeFrame('app', 0, '/work/app'), title: 'My app' }]);
    const { owner, frames } = moveOne(source, makeState([], [makeFrame('busy', 0, '/work/busy')]));
    expect(owner?.path).toBe('/work/app');
    expect(owner?.title).toBe('My app');
    expect(overlaps(frames[0]!, frames[1]!)).toBe(false);
  });

  test('a tile without a project stays out of existing projects and tiles', () => {
    const { tile, owner, frames } = moveOne(only(makeTile('t1', 50, 50)), makeState([makeTile('x', 420, 50)], [makeFrame('busy', 0, '/work/busy')]));
    expect(owner).toBeNull();
    expect(frames).toHaveLength(1);
    const box = { ...makeFrame('t', tile.x), y: tile.y, width: tile.width, height: tile.height };
    expect(overlaps(box, frames[0]!)).toBe(false);
    expect(overlaps(box, { ...box, x: 420, y: 50 })).toBe(false);
  });

  test('a tile without a project keeps its position when it is free', () => {
    const { tile } = moveOne(only(makeTile('t1', 50, 50)), makeState([], [makeFrame('busy', 2000, '/work/busy')]));
    expect([tile.x, tile.y]).toEqual([50, 50]);
  });

  test('returns null for an unknown tile', () => {
    expect(planTileMove({ tileId: 'nope', source: makeState([], []), target: makeState([], []), spacing })).toBeNull();
  });
});

describe('planProjectMove', () => {
  const source = () =>
    makeState(
      [
        makeTile('t1', 50, 50, { workspacePath: '/work/app', zIndex: 9 }),
        makeTile('t-out', 50, 900, { workspacePath: '/work/app', zIndex: 3 }),
        makeTile('t-other', 1050, 50, { workspacePath: '/work/other' })
      ],
      [makeFrame('app', 0, '/work/app'), makeFrame('other', 1000, '/work/other')],
      {
        projects: ['/work/app', '/work/other'],
        activeProject: '/work/app',
        byProject: {
          '/work/app': { layout: { type: 'leaf', groupId: 'a' }, activeGroupId: 'a', groups: { a: { id: 'a', tileIds: ['t1', 't-out'], activeTileId: 't-out' } } },
          '*': { layout: { type: 'leaf', groupId: 'g' }, activeGroupId: 'g', groups: { g: { id: 'g', tileIds: ['t1', 't-other'], activeTileId: 't1' } } }
        }
      }
    );
  const move = (from: CanvasState, target: CanvasState, frameId = 'app') => {
    const plan = planProjectMove({ frameId, source: from, target, spacing });
    if (!plan) throw new Error('expected a plan');
    return plan;
  };

  test('takes the frame, its tiles and its panels out of the source', () => {
    const plan = move(source(), makeState([], []));
    expect(plan.source.tiles.map((t) => t.id)).toEqual(['t-other']);
    expect(plan.source.frames?.map((f) => f.id)).toEqual(['other']);
    expect(plan.source.projectView?.activeProject).toBe('/work/other');
    expect(plan.source.projectView?.byProject['/work/app']).toBeUndefined();
    expect(plan.source.projectView?.byProject['*']?.groups.g?.tileIds).toEqual(['t-other']);
  });

  test('lands on a free spot with panels, stacking order and active project', () => {
    const plan = move(source(), makeState([makeTile('x', 50, 50, { zIndex: 5 })], [makeFrame('busy', 0, '/work/busy')]));
    const frames = plan.target.frames ?? [];
    const app = frames.find((f) => f.id === 'app')!;
    const tile = (id: string) => plan.target.tiles.find((t) => t.id === id)!;
    expect(overlaps(app, frames.find((f) => f.id === 'busy')!)).toBe(false);
    expect(tile('t1').x - app.x).toBe(50);
    expect(frameOf(frames, tile('t1'))?.id).toBe('app');
    expect(tile('t-out').zIndex).toBe(6);
    expect(tile('t1').zIndex).toBe(7);
    expect(plan.target.projectView?.activeProject).toBe('/work/app');
    expect(plan.target.projectView?.byProject['/work/app']?.groups.a?.activeTileId).toBe('t-out');
    expect(plan.target.viewport.centerX).toBe(app.x + app.width / 2);
  });

  test('merges into the frame that already holds the same folder', () => {
    const target = makeState([makeTile('x', 24, 24)], [makeFrame('mine', 0, '/work/APP'), makeFrame('beside', 420, '/work/z')]);
    const frames = move(source(), target).target;
    expect(frames.frames?.map((f) => f.id)).toEqual(['mine', 'beside']);
    expect(frames.tiles.map((t) => frameOf(frames.frames ?? [], t)?.id)).toEqual(['mine', 'mine', 'mine']);
    expect(overlaps(frames.frames![0]!, frames.frames![1]!)).toBe(false);
  });

  test('moves an empty project and one without a folder', () => {
    const from = makeState([makeTile('t1', 50, 50)], [makeFrame('plain', 0), makeFrame('empty', 1000, '/work/empty')]);
    expect(move(from, makeState([], []), 'plain').target.tiles.map((t) => t.id)).toEqual(['t1']);
    expect(move(from, makeState([], []), 'empty').target.frames?.map((f) => f.id)).toEqual(['empty']);
  });

  test('returns null for an unknown frame', () => {
    expect(planProjectMove({ frameId: 'nope', source: source(), target: makeState([], []), spacing })).toBeNull();
  });
});
