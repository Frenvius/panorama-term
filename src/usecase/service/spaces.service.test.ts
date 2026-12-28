import { expect, test, mock } from 'bun:test';

const db = new Map<string, unknown>();
const reads: string[] = [];
const clone = <T>(v: T): T => structuredClone(v);
const tick = () => new Promise((resolve) => setTimeout(resolve, 1));
const emptyState = () => ({ version: 1, tiles: [], viewport: { zoom: 1, centerX: 0, centerY: 0 } });

mock.module('~/adapter/store/store.client', () => ({
  storeOrigin: 'test',
  storeList: async (dir: string) =>
    [...db.keys()].filter((k) => k.startsWith(`${dir}/`)).map((k) => k.slice(dir.length + 1)),
  storeDelete: async (name: string) => void db.delete(name),
  storeRead: async (name: string) => {
    reads.push(name);
    await tick();
    return db.has(name) ? clone(db.get(name)) : null;
  },
  storeWrite: async (name: string, value: unknown) => {
    await tick();
    db.set(name, clone(value));
  },
  storeWriteMany: async (entries: { name: string; value: unknown }[]) => {
    for (const e of entries) db.set(e.name, clone(e.value));
  }
}));

const { spacesService } = await import('~/usecase/service/spaces.service');

const resetService = (): void => {
  const internals = spacesService as unknown as {
    cachedIndex: unknown;
    cachedSpaces: Map<string, unknown>;
    loadedSpaces: Set<string>;
  };
  internals.cachedIndex = null;
  internals.cachedSpaces.clear();
  internals.loadedSpaces.clear();
};

test('concurrent first loads create only one space', async () => {
  db.clear();
  resetService();
  await Promise.all([spacesService.load(), spacesService.allSpaces(), spacesService.load()]);
  expect([...db.keys()].filter((name) => name.startsWith('spaces/'))).toHaveLength(1);
});

test('first run creates a single space in focus mode', async () => {
  db.clear();
  resetService();
  const res = await spacesService.load();
  expect(res.spaces).toHaveLength(1);
  expect(res.spaces[0]!.name).toBe('Space 1');
  expect(res.spaces[0]!.mode).toBe('focus');
  expect(res.activeSpaceId).toBe(res.spaces[0]!.id);
  expect(db.has('spaces.json')).toBe(true);
  expect(db.has(`spaces/${res.spaces[0]!.id}.json`)).toBe(true);
});

test('migration from workspaces flattens keeping space ids and workspace naming rules', async () => {
  db.clear();
  resetService();
  db.set('workspaces.json', { version: 1, activeId: 'ws-b', order: ['ws-a', 'ws-b'] });
  db.set('workspaces/ws-a.json', {
    meta: { id: 'ws-a', name: 'Alpha' },
    tabs: [
      { id: 'tab-a1', name: 'Main', state: emptyState() },
      { id: 'tab-a2', name: 'Scratch', state: emptyState() }
    ],
    activeTabId: 'tab-a1'
  });
  db.set('workspaces/ws-b.json', {
    meta: { id: 'ws-b', name: 'Beta' },
    tabs: [{ id: 'tab-b1', name: 'Only', state: emptyState() }],
    activeTabId: 'tab-b1'
  });

  const res = await spacesService.load();
  expect(res.spaces.map((t) => t.id)).toEqual(['tab-a1', 'tab-a2', 'tab-b1']);
  expect(res.spaces.map((t) => t.name)).toEqual(['Alpha / Main', 'Alpha / Scratch', 'Beta']);
  expect(res.activeSpaceId).toBe('tab-b1');
  expect((db.get('spaces/tab-a1.json') as { name: string }).name).toBe('Alpha / Main');
  expect(db.has('workspaces.json')).toBe(true);
  expect(db.has('workspaces/ws-a.json')).toBe(true);
  expect(db.has('workspaces/ws-b.json')).toBe(true);
});

test('migration from workspaces is a no-op when spaces.json exists', async () => {
  db.clear();
  resetService();
  db.set('spaces.json', { version: 1, activeSpaceId: 'space-x', order: ['space-x'] });
  db.set('spaces/space-x.json', { id: 'space-x', name: 'Kept', mode: 'canvas', state: emptyState() });
  db.set('workspaces.json', { version: 1, activeId: 'ws-a', order: ['ws-a'] });
  db.set('workspaces/ws-a.json', {
    meta: { id: 'ws-a', name: 'Alpha' },
    tabs: [{ id: 'tab-a1', name: 'Main', state: emptyState() }],
    activeTabId: 'tab-a1'
  });

  const res = await spacesService.load();
  expect(res.spaces).toHaveLength(1);
  expect(res.spaces[0]!.name).toBe('Kept');
  expect(res.activeSpaceId).toBe('space-x');
});

test('migration from tabs.json into spaces keeping ids and renaming defaults', async () => {
  db.clear();
  resetService();
  db.set('tabs.json', { version: 1, activeTabId: 'tab-a', order: ['tab-a', 'tab-b', 'tab-c'] });
  db.set('tabs/tab-a.json', { id: 'tab-a', name: 'Tab', mode: 'canvas', state: emptyState() });
  db.set('tabs/tab-b.json', { id: 'tab-b', name: 'Tab 2', mode: 'canvas', state: emptyState() });
  db.set('tabs/tab-c.json', { id: 'tab-c', name: 'My Custom Name', mode: 'focus', state: emptyState() });

  const res = await spacesService.load();
  expect(res.spaces.map((s) => s.id)).toEqual(['tab-a', 'tab-b', 'tab-c']);
  expect(res.spaces.map((s) => s.name)).toEqual(['Space', 'Space 2', 'My Custom Name']);
  expect(res.activeSpaceId).toBe('tab-a');
  expect(db.has('spaces.json')).toBe(true);
  expect(db.has('spaces/tab-a.json')).toBe(true);
});

test('migration from tabs.json drops ids whose file is missing', async () => {
  db.clear();
  resetService();
  db.set('tabs.json', { version: 1, activeTabId: 'tab-gone', order: ['tab-gone', 'tab-b'] });
  db.set('tabs/tab-b.json', { id: 'tab-b', name: 'Tab 2', mode: 'canvas', state: emptyState() });

  const res = await spacesService.load();
  expect(res.spaces.map((s) => s.id)).toEqual(['tab-b']);
  expect(res.activeSpaceId).toBe('tab-b');
});

test('migration from tabs.json is a no-op when spaces.json exists', async () => {
  db.clear();
  resetService();
  db.set('spaces.json', { version: 1, activeSpaceId: 'space-x', order: ['space-x'] });
  db.set('spaces/space-x.json', { id: 'space-x', name: 'Kept', mode: 'canvas', state: emptyState() });
  db.set('tabs.json', { version: 1, activeTabId: 'tab-x', order: ['tab-x'] });
  db.set('tabs/tab-x.json', { id: 'tab-x', name: 'Old Tab', mode: 'canvas', state: emptyState() });

  const res = await spacesService.load();
  expect(res.spaces).toHaveLength(1);
  expect(res.spaces[0]!.name).toBe('Kept');
  expect(res.activeSpaceId).toBe('space-x');
});

test('legacy workspaces migration still works and writes spaces', async () => {
  db.clear();
  resetService();
  db.set('workspaces.json', { version: 1, activeId: 'ws-a', order: ['ws-a'] });
  db.set('workspaces/ws-a.json', {
    meta: { id: 'ws-a', name: 'Solo' },
    state: { version: 1, tiles: [{ id: 't1', type: 'note', x: 0, y: 0, width: 10, height: 10, zIndex: 1 }], viewport: { zoom: 1, centerX: 0, centerY: 0 } }
  });

  const res = await spacesService.load();
  expect(res.spaces).toHaveLength(1);
  expect(res.spaces[0]!.name).toBe('Space 1');
  const state = await spacesService.loadSpaceState(res.spaces[0]!.id);
  expect(state!.tiles).toHaveLength(1);
  expect(db.has('spaces.json')).toBe(true);
});

test('concurrent space save and space switch keep both writes and never cross spaces', async () => {
  db.clear();
  resetService();
  const { activeSpaceId } = await spacesService.load();
  const space2 = (await spacesService.createSpace())!;
  const tile = { id: 't1', type: 'note', x: 0, y: 0, width: 10, height: 10, zIndex: 1 };
  const state = { version: 1, tiles: [tile], viewport: { zoom: 1, centerX: 0, centerY: 0 } };

  await Promise.all([
    spacesService.saveSpaceState(activeSpaceId!, state as never),
    spacesService.setActiveSpace(space2.id)
  ]);

  expect((await spacesService.load()).activeSpaceId).toBe(space2.id);
  expect((await spacesService.loadSpaceState(activeSpaceId!))!.tiles).toHaveLength(1);
  expect((await spacesService.loadSpaceState(space2.id))!.tiles).toHaveLength(0);
});

test('invalidating a changed space reloads the new snapshot', async () => {
  db.clear();
  resetService();
  const { spaces } = await spacesService.load();
  const key = `spaces/${spaces[0]!.id}.json`;
  const file = clone(db.get(key)) as { name: string };
  file.name = 'Changed remotely';
  db.set(key, file);
  expect((await spacesService.load()).spaces[0]!.name).not.toBe('Changed remotely');
  await spacesService.invalidate([key]);
  expect((await spacesService.load()).spaces[0]!.name).toBe('Changed remotely');
});

test('resync invalidates every cached space', async () => {
  db.clear();
  resetService();
  const { spaces } = await spacesService.load();
  const key = `spaces/${spaces[0]!.id}.json`;
  const file = clone(db.get(key)) as { name: string };
  file.name = 'After resync';
  db.set(key, file);
  await spacesService.invalidate(['*']);
  expect((await spacesService.load()).spaces[0]!.name).toBe('After resync');
});

test('deleteSpace refuses the last space', async () => {
  db.clear();
  resetService();
  const { spaces } = await spacesService.load();
  const res = await spacesService.deleteSpace(spaces[0]!.id);
  expect(res.deleted).toBe(false);
  expect((await spacesService.load()).spaces).toHaveLength(1);
});

test('createSpace with project mode and setSpaceMode persist across reloads', async () => {
  db.clear();
  resetService();

  const projectSpace = (await spacesService.createSpace('Project Space', 'focus'))!;
  expect(projectSpace.mode).toBe('focus');
  expect((await spacesService.load()).spaces.find((t) => t.id === projectSpace.id)?.mode).toBe('focus');

  await spacesService.setSpaceMode(projectSpace.id, 'canvas');
  expect((await spacesService.load()).spaces.find((t) => t.id === projectSpace.id)?.mode).toBe('canvas');

  await spacesService.setSpaceMode(projectSpace.id, 'focus');
  resetService();

  const reloadedSpaces = (await spacesService.load()).spaces;
  expect(reloadedSpaces.find((t) => t.id === projectSpace.id)?.mode).toBe('focus');
});

test('loadSpaceState runs migration: creates rect for path with no frame', async () => {
  db.clear();
  resetService();
  const { spaces } = await spacesService.load();
  const spaceId = spaces[0]!.id;
  const tile = { id: 't1', type: 'note', x: 0, y: 0, width: 400, height: 300, zIndex: 1, workspacePath: '/work/a' };
  const state = { version: 1, tiles: [tile], frames: [], viewport: { zoom: 1, centerX: 0, centerY: 0 }, projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} } };
  await spacesService.saveSpaceState(spaceId, state as never);

  const loaded = await spacesService.loadSpaceState(spaceId);
  expect(loaded!.frames).toHaveLength(1);
  expect(loaded!.frames![0]!.path).toBe('/work/a');
  expect(loaded!.tiles[0]!.x).toBe(0);
  expect(loaded!.tiles[0]!.y).toBe(0);
});

test('loadSpaceState migration is idempotent: second load changes nothing and writes nothing', async () => {
  db.clear();
  resetService();
  const { spaces } = await spacesService.load();
  const spaceId = spaces[0]!.id;
  const tile = { id: 't1', type: 'note', x: 0, y: 0, width: 400, height: 300, zIndex: 1, workspacePath: '/work/a' };
  const state = { version: 1, tiles: [tile], frames: [], viewport: { zoom: 1, centerX: 0, centerY: 0 }, projectView: { projects: ['/work/a'], activeProject: '/work/a', byProject: {} } };
  await spacesService.saveSpaceState(spaceId, state as never);

  const spaceKey = `spaces/${spaceId}.json`;
  await spacesService.loadSpaceState(spaceId);
  const afterFirst = clone(db.get(spaceKey));

  resetService();
  await spacesService.load();
  await spacesService.loadSpaceState(spaceId);
  const afterSecond = clone(db.get(spaceKey));

  expect(afterFirst).toEqual(afterSecond);
});

test('alerts legacy tabId field is accepted on read', async () => {
  const { getPref: gp, setPref: sp } = await import('~/usecase/util/prefs');
  sp('panorama:alerts', JSON.stringify({ 'tile-1': { kind: 'finished', tabId: 'tab-old' } }));
  const { hydrateAlerts, getAlerts } = await import('~/usecase/util/alerts');
  hydrateAlerts();
  const alerts = getAlerts();
  const entry = alerts.get('tile-1');
  expect(entry).toBeDefined();
  expect(entry!.kind).toBe('finished');
  void gp;
  void sp;
});

test('concurrent loads of a changed space read it from the store once', async () => {
  resetService();
  const { spaces } = await spacesService.load();
  const id = spaces[0]!.id;
  const key = `spaces/${id}.json`;
  await spacesService.invalidate([key]);
  reads.length = 0;
  const [loaded, all] = await Promise.all([spacesService.load(), spacesService.allSpaces()]);
  expect(reads.filter((name) => name === key)).toHaveLength(1);
  expect(all.map((s) => s.id)).toEqual(loaded.spaces.map((s) => s.id));
});

test('saving two spaces together writes neither when one is gone', async () => {
  db.clear();
  resetService();
  const first = (await spacesService.load()).spaces[0]!;
  const second = (await spacesService.createSpace('Second'))!;
  const stateAt = (centerX: number) => ({ version: 1 as const, tiles: [], viewport: { zoom: 1, centerX, centerY: 0 } });
  const centerOf = async (id: string) => (await spacesService.loadSpaceState(id))?.viewport.centerX;

  await spacesService.saveSpaceStates([{ spaceId: first.id, state: stateAt(1) }, { spaceId: second.id, state: stateAt(2) }]);
  expect([await centerOf(first.id), await centerOf(second.id)]).toEqual([1, 2]);

  const failed = spacesService.saveSpaceStates([{ spaceId: first.id, state: stateAt(9) }, { spaceId: 'gone', state: stateAt(9) }]);
  expect(failed).rejects.toThrow();
  await failed.catch(() => undefined);
  expect(await centerOf(first.id)).toBe(1);
});
