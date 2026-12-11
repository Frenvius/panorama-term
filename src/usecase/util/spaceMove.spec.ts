import type { ProjectViewState } from '~/domain/interfaces/projectView.interface';

import { describe, expect, test } from 'bun:test';

import { stripTileFromProjectView } from '~/usecase/util/spaceMove';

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