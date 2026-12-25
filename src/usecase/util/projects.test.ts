import { expect, test } from 'bun:test';

import type { Frame, Tile } from '~/domain/interfaces/canvas.interface';

import { layoutSpacing } from '~/usecase/util/reorderLayout';
import { placeTileInFrame } from '~/usecase/util/frameLayout';
import { tileInFrame } from '~/usecase/util/frame';
import {
  projectPaths,
  findProjectFrame,
  deriveProjects,
  planProjectFrame,
  sharedProjectPath,
  fitTermInFrame,
  ensureProjectFrame,
  openProjectWithTile,
  migrateProjectFrames,
  reorderFramesByPaths,
  applySetProjectFolder,
  applyDeleteProject
} from '~/usecase/util/projects';

const spacing = layoutSpacing('default', 20);

const makeFrame = (id: string, overrides: Partial<Frame> = {}): Frame => ({
  id,
  x: 0,
  y: 0,
  width: 400,
  height: 300,
  title: 'Frame',
  color: '#6b7280',
  ...overrides
});

const makeTile = (id: string, overrides: Partial<Tile> = {}): Tile => ({
  id,
  type: 'term',
  x: 0,
  y: 0,
  width: 400,
  height: 300,
  zIndex: 1,
  ...overrides
});

const emptyPv = () => ({ projects: [], activeProject: null, byProject: {} });

test('projectPaths returns normalized deduplicated paths from frames', () => {
  const frames = [
    makeFrame('f1', { path: '/work/app' }),
    makeFrame('f2', { path: '/work/lib' }),
    makeFrame('f3', { path: '/work/app' })
  ];
  expect(projectPaths(frames)).toEqual(['/work/app', '/work/lib']);
});

test('projectPaths excludes ~ and empty paths', () => {
  const frames = [makeFrame('f1', { path: '~' }), makeFrame('f2'), makeFrame('f3', { path: '/work/app' })];
  expect(projectPaths(frames)).toEqual(['/work/app']);
});

test('findProjectFrame finds frame by path case-insensitively', () => {
  const frames = [makeFrame('f1', { path: '/Work/App' }), makeFrame('f2', { path: '/work/lib' })];
  expect(findProjectFrame(frames, '/work/app')?.id).toBe('f1');
  expect(findProjectFrame(frames, '/WORK/LIB')?.id).toBe('f2');
  expect(findProjectFrame(frames, '/work/other')).toBeUndefined();
});

test('deriveProjects returns paths from frames in order', () => {
  const frames = [makeFrame('f1', { path: '/work/a' }), makeFrame('f2', { path: '/work/b' })];
  expect(deriveProjects(frames, [])).toEqual(['/work/a', '/work/b']);
});

test('deriveProjects adds ~ when no frames and tiles exist', () => {
  expect(deriveProjects([], [makeTile('t1')])).toEqual(['~']);
  expect(deriveProjects([], [])).toEqual([]);
});

test('deriveProjects removes ~ when other projects exist and no tile is explicitly on ~', () => {
  const frames = [makeFrame('f1', { path: '/work/a' }), makeFrame('f2', { path: '~' })];
  const tiles = [makeTile('t1', { workspacePath: '/work/a' })];
  expect(deriveProjects(frames, tiles)).toEqual(['/work/a']);
});

test('deriveProjects keeps ~ when a tile explicitly belongs to it', () => {
  const frames = [makeFrame('f1', { path: '/work/a' }), makeFrame('f2', { path: '~' })];
  const tiles = [makeTile('t1', { workspacePath: '~', cwd: '~' })];
  expect(deriveProjects(frames, tiles)).toContain('~');
});

test('ensureProjectFrame returns existing frame without creating', () => {
  const frames = [makeFrame('f1', { path: '/work/a' })];
  const result = ensureProjectFrame({ frames, tiles: [], path: '/work/a', spacing });
  expect(result.created).toBe(false);
  expect(result.frameId).toBe('f1');
  expect(result.frames).toBe(frames);
});

test('ensureProjectFrame creates a new frame when path not found', () => {
  const frames = [makeFrame('f1', { path: '/work/a', x: 0, y: 0, width: 400, height: 300 })];
  const result = ensureProjectFrame({
    frames,
    tiles: [],
    path: '/work/b',
    spacing,
    createId: () => 'new-id'
  });
  expect(result.created).toBe(true);
  expect(result.frameId).toBe('new-id');
  expect(result.frames).toHaveLength(2);
  expect(result.frames.find((f) => f.id === 'new-id')?.path).toBe('/work/b');
});

test('planProjectFrame returns FRAME_WIDTH x FRAME_HEIGHT when no project tiles', () => {
  const rect = planProjectFrame({ frames: [], tiles: [], path: '/work/a', spacing });
  expect(rect.width).toBe(400);
  expect(rect.height).toBe(300);
});

test('migrateProjectFrames is idempotent', () => {
  const tiles = [makeTile('t1', { workspacePath: '/work/a' })];
  const frames = [makeFrame('f1', { path: '/work/a' })];
  const state = { version: 1 as const, tiles, frames, viewport: { zoom: 1, centerX: 0, centerY: 0 }, projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} } };
  const { state: migrated, changed } = migrateProjectFrames(state, spacing);
  expect(changed).toBe(false);
  expect(migrated).toBe(state);
});

test('migrateProjectFrames creates rect for path without frame', () => {
  const tiles = [makeTile('t1', { workspacePath: '/work/a' })];
  const state = {
    version: 1 as const,
    tiles,
    frames: [],
    viewport: { zoom: 1, centerX: 0, centerY: 0 },
    projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} }
  };
  const { state: migrated, changed } = migrateProjectFrames(state, spacing);
  expect(changed).toBe(true);
  expect(migrated.frames).toHaveLength(1);
  expect(migrated.frames![0]!.path).toBe('/work/a');
});

test('migrateProjectFrames removes path from duplicate frame', () => {
  const tiles: Tile[] = [];
  const frames = [makeFrame('f1', { path: '/work/a' }), makeFrame('f2', { path: '/work/a', x: 500, y: 0 })];
  const state = {
    version: 1 as const,
    tiles,
    frames,
    viewport: { zoom: 1, centerX: 0, centerY: 0 },
    projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} }
  };
  const { state: migrated, changed } = migrateProjectFrames(state, spacing);
  expect(changed).toBe(true);
  const paths = migrated.frames!.map((f) => f.path).filter(Boolean);
  expect(paths).toHaveLength(1);
  expect(paths[0]).toBe('/work/a');
});

test('migrateProjectFrames tiles are never moved', () => {
  const tiles = [makeTile('t1', { workspacePath: '/work/a', x: 100, y: 200 })];
  const state = {
    version: 1 as const,
    tiles,
    frames: [],
    viewport: { zoom: 1, centerX: 0, centerY: 0 },
    projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} }
  };
  const { state: migrated } = migrateProjectFrames(state, spacing);
  expect(migrated.tiles[0]!.x).toBe(100);
  expect(migrated.tiles[0]!.y).toBe(200);
});

test('migrateProjectFrames second load returns changed: false', () => {
  const tiles = [makeTile('t1', { workspacePath: '/work/a' })];
  const state = {
    version: 1 as const,
    tiles,
    frames: [],
    viewport: { zoom: 1, centerX: 0, centerY: 0 },
    projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} }
  };
  const { state: once } = migrateProjectFrames(state, spacing);
  const { changed: secondChanged } = migrateProjectFrames(once, spacing);
  expect(secondChanged).toBe(false);
});

test('reorderFramesByPaths puts path frames into slots by order, leaves pathless in place', () => {
  const f1 = makeFrame('f1');
  const f2 = makeFrame('f2', { path: '/work/a' });
  const f3 = makeFrame('f3');
  const f4 = makeFrame('f4', { path: '/work/b' });
  const frames = [f1, f2, f3, f4];
  const reordered = reorderFramesByPaths(frames, ['/work/b', '/work/a']);
  expect(reordered[0]).toBe(f1);
  expect(reordered[1]!.path).toBe('/work/b');
  expect(reordered[2]).toBe(f3);
  expect(reordered[3]!.path).toBe('/work/a');
});

test('sharedProjectPath returns the folder every tile shares, ignoring tiles without one', () => {
  const tiles = [makeTile('t1', { cwd: '/work/a' }), makeTile('t2', { workspacePath: '/work/a' }), makeTile('n1', { type: 'note' })];
  expect(sharedProjectPath(tiles, [])).toBe('/work/a');
  expect(sharedProjectPath([makeTile('t1', { cwd: '/work/a/src' }), makeTile('t2', { cwd: '/work/a' })], ['/work/a'])).toBe('/work/a');
});

test('sharedProjectPath returns null when folders differ or are unknown', () => {
  expect(sharedProjectPath([makeTile('t1', { cwd: '/work/a' }), makeTile('t2', { cwd: '/work/b' })], [])).toBeNull();
  expect(sharedProjectPath([makeTile('t1', { cwd: '~' })], ['~'])).toBeNull();
  expect(sharedProjectPath([makeTile('n1', { type: 'note' })], ['/work/a'])).toBeNull();
});

test('applySetProjectFolder sets path and retitles when title matches old path name', () => {
  const frames = [makeFrame('f1', { title: 'a', path: '/work/a' })];
  const result = applySetProjectFolder({ frames, tiles: [], projectView: emptyPv(), frameId: 'f1', path: '/work/b' });
  expect(result.conflict).toBeNull();
  expect(result.frames.find((f) => f.id === 'f1')?.path).toBe('/work/b');
  expect(result.frames.find((f) => f.id === 'f1')?.title).toBe('b');
});

test('applySetProjectFolder names a default-titled frame after its folder', () => {
  const frames = [makeFrame('f1', { title: 'Group' })];
  const result = applySetProjectFolder({ frames, tiles: [], projectView: emptyPv(), frameId: 'f1', path: '/work/b' });
  expect(result.frames[0]?.title).toBe('b');
});

test('applySetProjectFolder returns conflict when another frame already has the path', () => {
  const frames = [makeFrame('f1', { path: '/work/a' }), makeFrame('f2', { path: '/work/b' })];
  const result = applySetProjectFolder({ frames, tiles: [], projectView: emptyPv(), frameId: 'f1', path: '/work/b' });
  expect(result.conflict?.id).toBe('f2');
  expect(result.frames).toBe(frames);
});

test('applyDeleteProject removes frame and clears workspacePath on tiles', () => {
  const frames = [makeFrame('f1', { path: '/work/a' })];
  const tiles = [makeTile('t1', { workspacePath: '/work/a' }), makeTile('t2', { workspacePath: '/work/b' })];
  const pv = { projects: ['/work/a'], activeProject: '/work/a', byProject: {} };
  const result = applyDeleteProject({ frames, tiles, projectView: pv, frameId: 'f1' });
  expect(result.frames).toHaveLength(0);
  expect(result.tiles.find((t) => t.id === 't1')?.workspacePath).toBeUndefined();
  expect(result.tiles.find((t) => t.id === 't2')?.workspacePath).toBe('/work/b');
  expect(result.projectView.projects).toHaveLength(0);
});

const term = { id: 'new', type: 'term' as const, cwd: '/work/b', width: 640, height: 400 };
const sizing = { match: true, width: 1400, height: 900 };
const openArgs = { spacing, sizing, cellW: 8, tile: term, path: '/work/b', near: { x: 100, y: 100 }, createId: () => 'f2' };
const overlaps = (a: Frame, b: Frame | Tile): boolean =>
  a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;
const contains = (frame: Frame, tile: Tile): boolean =>
  tile.x >= frame.x && tile.y >= frame.y && tile.x + tile.width <= frame.x + frame.width && tile.y + tile.height <= frame.y + frame.height;

test('openProjectWithTile uses the default size and puts the terminal inside', () => {
  const { frames, tiles } = openProjectWithTile({ ...openArgs, tiles: [], frames: [] });
  expect(frames[0]!.width).toBe(1400);
  expect(frames[0]!.height).toBe(900);
  expect(contains(frames[0]!, tiles[0]!)).toBe(true);
});

test('openProjectWithTile matches the size of the project in use and lines up beside it', () => {
  const used = makeFrame('f1', { path: '/work/a', width: 1300, height: 1200 });
  const inside = makeTile('t1', { x: 20, y: 20 });
  const { frames, tiles, frameId } = openProjectWithTile({ ...openArgs, tiles: [inside], frames: [used] });
  const frame = frames.find((f) => f.id === frameId)!;
  expect(frame.width).toBe(1300);
  expect(frame.height).toBe(1200);
  expect(frame.y).toBe(used.y);
  expect(frame.x).toBe(1320);
  expect(contains(frame, tiles.find((t) => t.id === 'new')!)).toBe(true);
});

test('openProjectWithTile opens beside a project on the side closest to the clicked point', () => {
  const used = makeFrame('f1', { path: '/work/a', width: 1400, height: 900 });
  const at = (x: number, y: number): Frame =>
    openProjectWithTile({ ...openArgs, nearestSide: true, near: { x, y }, tiles: [makeTile('t1', { x: 20, y: 20 })], frames: [used] }).frames[1]!;
  expect([at(1820, 180).x, at(1820, 180).y]).toEqual([1420, 0]);
  expect([at(-300, 400).x, at(-300, 400).y]).toEqual([-1420, 0]);
  expect([at(700, 1200).x, at(700, 1200).y]).toEqual([0, 948]);
  expect([at(700, -300).x, at(700, -300).y]).toEqual([0, -948]);
});

test('openProjectWithTile ignores existing sizes when matching is off, and empty projects always', () => {
  const used = makeFrame('f1', { path: '/work/a', width: 1300, height: 1200 });
  const fixed = openProjectWithTile({ ...openArgs, sizing: { ...sizing, match: false }, tiles: [makeTile('t1', { x: 20, y: 20 })], frames: [used] });
  expect(fixed.frames[1]!.width).toBe(1400);
  const empty = openProjectWithTile({ ...openArgs, tiles: [], frames: [makeFrame('f1', { path: '/work/a' })] });
  expect(empty.frames[1]!.width).toBe(1400);
});

test('openProjectWithTile shrinks the terminal to fit a small project', () => {
  const { frames, tiles } = openProjectWithTile({ ...openArgs, sizing: { match: true, width: 400, height: 300 }, tiles: [], frames: [] });
  expect(frames[0]!.width).toBe(400);
  expect(frames[0]!.height).toBe(300);
  expect(contains(frames[0]!, tiles[0]!)).toBe(true);
});

test('openProjectWithTile avoids loose tiles', () => {
  const loose = makeTile('t1', { x: 500, y: 0 });
  const { frames } = openProjectWithTile({ ...openArgs, tiles: [loose], frames: [makeFrame('f1', { path: '/work/a' })] });
  expect(overlaps(frames[1]!, loose)).toBe(false);
  expect(overlaps(frames[1]!, frames[0]!)).toBe(false);
});

test('openProjectWithTile adds the terminal to an existing project frame, even boxed in', () => {
  const frames = [makeFrame('f1', { path: '/work/b' }), makeFrame('right', { x: 420 }), makeFrame('below', { y: 320 })];
  const occupant = makeTile('t1', { width: 340, height: 240, x: 20, y: 20 });
  const result = openProjectWithTile({ ...openArgs, frames, tile: { ...term, width: 340, height: 280 }, tiles: [occupant] });
  const frame = result.frames.find((f) => f.id === 'f1')!;
  expect(result.frameId).toBe('f1');
  expect(result.frames).toHaveLength(3);
  expect(tileInFrame(frame, result.tiles.find((t) => t.id === 'new')!)).toBe(true);
  expect(overlaps(frame, result.frames.find((f) => f.id === 'below')!)).toBe(false);
});

test('openProjectWithTile narrows the terminal instead of growing over the project on the right', () => {
  const frames = [makeFrame('f1', { path: '/work/b' }), makeFrame('right', { path: '/work/a', x: 420 })];
  const result = openProjectWithTile({ ...openArgs, frames, tiles: [] });
  const frame = result.frames.find((f) => f.id === 'f1')!;
  expect(frame.width).toBe(400);
  expect(contains(frame, result.tiles[0]!)).toBe(true);
  expect(overlaps(frame, result.frames.find((f) => f.id === 'right')!)).toBe(false);
});

test('openProjectWithTile keeps the title bar clear of loose tiles', () => {
  const used = makeFrame('f1', { path: '/work/a', width: 1400, height: 900 });
  const inside = makeTile('in', { x: 20, y: 20 });
  const above = makeTile('above', { x: 1500, y: -301, height: 300 });
  const { frames } = openProjectWithTile({ ...openArgs, frames: [used], tiles: [inside, above] });
  const frame = frames[1]!;
  expect(overlaps({ ...frame, y: frame.y - 28, height: frame.height + 28 }, above)).toBe(false);
});

test('a first terminal fitted to a new fixed-size project does not grow it', () => {
  const { frames } = ensureProjectFrame({ frames: [], tiles: [], path: '/work/b', spacing, sizing: { match: false, width: 400, height: 300 } });
  const size = fitTermInFrame({ size: { width: 640, height: 400 }, frame: frames[0]!, spacing, cellW: 8 });
  const placed = placeTileInFrame({ frame: frames[0]!, frames, tiles: [], spacing, ...size });
  expect(placed.fitted).toBe(true);
  expect(placed.frame).toBeNull();
});

const titled = (f: Frame): Frame => ({ ...f, y: f.y - 28, height: f.height + 28 });

test('openProjectWithTile pushes the project on the right when the narrowest terminal does not fit', () => {
  const frames = [makeFrame('f1', { path: '/work/b', width: 160 }), makeFrame('right', { path: '/work/a', x: 180 })];
  const inRight = makeTile('t1', { x: 200, y: 20, width: 300, height: 200 });
  const result = openProjectWithTile({ ...openArgs, frames, tiles: [inRight] });
  const frame = result.frames.find((f) => f.id === 'f1')!;
  const right = result.frames.find((f) => f.id === 'right')!;
  expect(contains(frame, result.tiles.find((t) => t.id === 'new')!)).toBe(true);
  expect(overlaps(frame, right)).toBe(false);
  expect(contains(right, result.tiles.find((t) => t.id === 't1')!)).toBe(true);
});

test('openProjectWithTile does not grow a project over the title bar below it', () => {
  const frames = [makeFrame('f1', { path: '/work/b' }), makeFrame('right', { x: 420 }), makeFrame('below', { y: 455 })];
  const result = openProjectWithTile({ ...openArgs, frames, tiles: [] });
  expect(overlaps(result.frames.find((f) => f.id === 'f1')!, titled(result.frames.find((f) => f.id === 'below')!))).toBe(false);
});

test('openProjectWithTile keeps a title that gains room off the loose tile above', () => {
  const frames = [makeFrame('f1', { path: '/work/b', width: 160, title: 'a-project-with-a-very-long-name' })];
  const loose = makeTile('loose', { x: 180, y: -320, height: 300 });
  const result = openProjectWithTile({ ...openArgs, frames, tiles: [loose] });
  const frame = result.frames[0]!;
  expect(contains(frame, result.tiles.find((t) => t.id === 'new')!)).toBe(true);
  expect(overlaps(titled(frame), result.tiles.find((t) => t.id === 'loose')!)).toBe(false);
});

test('openProjectWithTile never creates overlaps in random layouts', () => {
  let seed = 7;
  const rand = (min: number, max: number): number => {
    seed = (seed * 48271) % 2147483647;
    return min + (seed % (max - min + 1));
  };
  for (let round = 0; round < 1500; round++) {
    const frames: Frame[] = [];
    const tiles: Tile[] = [];
    const isFree = (box: Frame): boolean => !frames.some((f) => overlaps(titled(box), titled(f))) && !tiles.some((t) => overlaps(titled(box), t));
    for (let i = 0; i < 9; i++) {
      const box = makeFrame(`f${i}`, { path: `/work/${i}`, x: rand(-900, 900), y: rand(-900, 900), width: rand(120, 700), height: rand(80, 700) });
      if (!isFree(box)) continue;
      if (rand(0, 3) === 0) {
        tiles.push(makeTile(`loose${i}`, { x: box.x, y: box.y, width: Math.max(200, box.width), height: box.height }));
        if (frames.some((f) => overlaps(titled(f), tiles[tiles.length - 1]!)) || tiles.slice(0, -1).some((t) => overlaps(box, t) || overlaps({ ...box, width: Math.max(200, box.width) }, t))) tiles.pop();
        continue;
      }
      frames.push(box);
      if (box.width >= 240 && box.height >= 160) tiles.push(makeTile(`in${i}`, { x: box.x + 20, y: box.y + 20, width: box.width - 40, height: box.height - 40 }));
    }
    const path = round % 4 === 0 || !frames.length ? '/work/new' : frames[0]!.path!;
    const home = new Map(tiles.map((t) => [t.id, frames.find((f) => contains(f, t))?.id]));
    const result = openProjectWithTile({ ...openArgs, path, frames, tiles, createId: () => 'created' });
    const opened = result.frames.find((f) => f.id === result.frameId)!;
    const label = `round ${round}`;
    if (!contains(opened, result.tiles.find((t) => t.id === 'new')!)) throw new Error(`${label}: terminal outside`);
    result.frames.forEach((a, i) => result.frames.slice(i + 1).forEach((b) => {
      if (overlaps(titled(a), titled(b))) throw new Error(`${label}: ${a.id} over ${b.id}`);
    }));
    result.tiles.forEach((t, i) => {
      const owner = t.id === 'new' ? opened.id : home.get(t.id);
      const frame = result.frames.find((f) => f.id === owner);
      if (frame && !contains(frame, t)) throw new Error(`${label}: ${t.id} left ${frame.id}`);
      if (result.frames.some((f) => f.id !== owner && overlaps(titled(f), t))) throw new Error(`${label}: ${t.id} under another project`);
      if (result.tiles.slice(i + 1).some((other) => overlaps({ ...opened, ...t } as Frame, other))) throw new Error(`${label}: ${t.id} over a tile`);
    });
  }
});
