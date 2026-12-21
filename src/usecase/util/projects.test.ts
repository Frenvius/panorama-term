import { expect, test } from 'bun:test';

import type { Frame, Tile } from '~/domain/interfaces/canvas.interface';

import { layoutSpacing } from '~/usecase/util/reorderLayout';
import {
  projectPaths,
  findProjectFrame,
  deriveProjects,
  planProjectFrame,
  sharedProjectPath,
  ensureProjectFrame,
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
