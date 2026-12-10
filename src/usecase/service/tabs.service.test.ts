import { expect, test, mock } from 'bun:test';

const db = new Map<string, unknown>();
const clone = <T>(v: T): T => structuredClone(v);
const tick = () => new Promise((resolve) => setTimeout(resolve, 1));
const emptyState = () => ({ version: 1, tiles: [], viewport: { zoom: 1, centerX: 0, centerY: 0 } });

mock.module('~/adapter/store/store.client', () => ({
  storeOrigin: 'test',
  storeList: async (dir: string) =>
    [...db.keys()].filter((k) => k.startsWith(`${dir}/`)).map((k) => k.slice(dir.length + 1)),
  storeDelete: async (name: string) => void db.delete(name),
  storeRead: async (name: string) => {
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

const { tabsService } = await import('~/usecase/service/tabs.service');
const { getPref, setPref } = await import('~/usecase/util/prefs');

const resetService = (): void => {
  const internals = tabsService as unknown as {
    cachedIndex: unknown;
    cachedTabs: Map<string, unknown>;
    loadedTabs: Set<string>;
  };
  internals.cachedIndex = null;
  internals.cachedTabs.clear();
  internals.loadedTabs.clear();
};

test('first run creates a single tab', async () => {
  db.clear();
  resetService();
  const res = await tabsService.load();
  expect(res.tabs).toHaveLength(1);
  expect(res.tabs[0]!.name).toBe('Tab 1');
  expect(res.activeTabId).toBe(res.tabs[0]!.id);
  expect(db.has('tabs.json')).toBe(true);
  expect(db.has(`tabs/${res.tabs[0]!.id}.json`)).toBe(true);
});

test('migration flattens workspaces keeping tab ids and workspace naming rules', async () => {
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

  const res = await tabsService.load();
  expect(res.tabs.map((t) => t.id)).toEqual(['tab-a1', 'tab-a2', 'tab-b1']);
  expect(res.tabs.map((t) => t.name)).toEqual(['Alpha / Main', 'Alpha / Scratch', 'Beta']);
  expect(res.activeTabId).toBe('tab-b1');
  expect((db.get('tabs/tab-a1.json') as { name: string }).name).toBe('Alpha / Main');
  expect(db.has('workspaces.json')).toBe(true);
  expect(db.has('workspaces/ws-a.json')).toBe(true);
  expect(db.has('workspaces/ws-b.json')).toBe(true);
});

test('migration is a no-op when tabs.json exists', async () => {
  db.clear();
  resetService();
  db.set('tabs.json', { version: 1, activeTabId: 'tab-x', order: ['tab-x'] });
  db.set('tabs/tab-x.json', { id: 'tab-x', name: 'Kept', mode: 'canvas', state: emptyState() });
  db.set('workspaces.json', { version: 1, activeId: 'ws-a', order: ['ws-a'] });
  db.set('workspaces/ws-a.json', {
    meta: { id: 'ws-a', name: 'Alpha' },
    tabs: [{ id: 'tab-a1', name: 'Main', state: emptyState() }],
    activeTabId: 'tab-a1'
  });

  const res = await tabsService.load();
  expect(res.tabs).toHaveLength(1);
  expect(res.tabs[0]!.name).toBe('Kept');
  expect(res.activeTabId).toBe('tab-x');
});

test('legacy single-state workspace file migrates into one tab without the workspace prefix', async () => {
  db.clear();
  resetService();
  db.set('workspaces.json', { version: 1, activeId: 'ws-a', order: ['ws-a'] });
  db.set('workspaces/ws-a.json', {
    meta: { id: 'ws-a', name: 'Solo' },
    state: { version: 1, tiles: [{ id: 't1', type: 'note', x: 0, y: 0, width: 10, height: 10, zIndex: 1 }], viewport: { zoom: 1, centerX: 0, centerY: 0 } }
  });

  const res = await tabsService.load();
  expect(res.tabs).toHaveLength(1);
  expect(res.tabs[0]!.name).toBe('Tab 1');
  const state = await tabsService.loadTabState(res.tabs[0]!.id);
  expect(state!.tiles).toHaveLength(1);
});

test('migration re-keys view prefs and merges closed tile stacks', async () => {
  db.clear();
  resetService();
  setPref('panorama:view:ws-a/tab-a1', '{"x":1}');
  setPref('panorama:closedTiles:ws-a', '[{"id":"c1"}]');
  setPref('panorama:closedTiles:ws-b', '[{"id":"c2"}]');
  db.set('workspaces.json', { version: 1, activeId: 'ws-a', order: ['ws-a', 'ws-b'] });
  db.set('workspaces/ws-a.json', {
    meta: { id: 'ws-a', name: 'Alpha' },
    tabs: [{ id: 'tab-a1', name: 'Main', state: emptyState() }],
    activeTabId: 'tab-a1'
  });
  db.set('workspaces/ws-b.json', {
    meta: { id: 'ws-b', name: 'Beta' },
    tabs: [{ id: 'tab-b1', name: 'Only', state: emptyState() }],
    activeTabId: 'tab-b1'
  });

  await tabsService.load();
  expect(getPref('panorama:view:tab-a1')).toBe('{"x":1}');
  expect(getPref('panorama:view:ws-a/tab-a1')).toBe('{"x":1}');
  expect(JSON.parse(getPref('panorama:closedTiles')!)).toEqual([{ id: 'c1' }, { id: 'c2' }]);
});

test('concurrent tab save and tab switch keep both writes and never cross tabs', async () => {
  db.clear();
  resetService();
  const { activeTabId } = await tabsService.load();
  const tab2 = (await tabsService.createTab())!;
  const tile = { id: 't1', type: 'note', x: 0, y: 0, width: 10, height: 10, zIndex: 1 };
  const state = { version: 1, tiles: [tile], viewport: { zoom: 1, centerX: 0, centerY: 0 } };

  await Promise.all([
    tabsService.saveTabState(activeTabId!, state as never),
    tabsService.setActiveTab(tab2.id)
  ]);

  expect((await tabsService.load()).activeTabId).toBe(tab2.id);
  expect((await tabsService.loadTabState(activeTabId!))!.tiles).toHaveLength(1);
  expect((await tabsService.loadTabState(tab2.id))!.tiles).toHaveLength(0);
});

test('invalidating a changed tab reloads the new snapshot', async () => {
  db.clear();
  resetService();
  const { tabs } = await tabsService.load();
  const key = `tabs/${tabs[0]!.id}.json`;
  const file = clone(db.get(key)) as { name: string };
  file.name = 'Changed remotely';
  db.set(key, file);
  expect((await tabsService.load()).tabs[0]!.name).not.toBe('Changed remotely');
  await tabsService.invalidate([key]);
  expect((await tabsService.load()).tabs[0]!.name).toBe('Changed remotely');
});

test('resync invalidates every cached tab', async () => {
  db.clear();
  resetService();
  const { tabs } = await tabsService.load();
  const key = `tabs/${tabs[0]!.id}.json`;
  const file = clone(db.get(key)) as { name: string };
  file.name = 'After resync';
  db.set(key, file);
  await tabsService.invalidate(['*']);
  expect((await tabsService.load()).tabs[0]!.name).toBe('After resync');
});

test('deleteTab refuses the last tab', async () => {
  db.clear();
  resetService();
  const { tabs } = await tabsService.load();
  const res = await tabsService.deleteTab(tabs[0]!.id);
  expect(res.deleted).toBe(false);
  expect((await tabsService.load()).tabs).toHaveLength(1);
});

test('createTab with project mode and setTabMode persist across reloads', async () => {
  db.clear();
  resetService();

  const projectTab = (await tabsService.createTab('Project Tab', 'project'))!;
  expect(projectTab.mode).toBe('project');
  expect((await tabsService.load()).tabs.find((t) => t.id === projectTab.id)?.mode).toBe('project');

  await tabsService.setTabMode(projectTab.id, 'canvas');
  expect((await tabsService.load()).tabs.find((t) => t.id === projectTab.id)?.mode).toBe('canvas');

  await tabsService.setTabMode(projectTab.id, 'project');
  resetService();

  const reloadedTabs = (await tabsService.load()).tabs;
  expect(reloadedTabs.find((t) => t.id === projectTab.id)?.mode).toBe('project');
});