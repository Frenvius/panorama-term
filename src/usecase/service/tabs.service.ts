import type { CanvasState } from '~/domain/interfaces/canvas.interface';
import type { TabsIndex, TabMeta, TabMode, TabState } from '~/domain/interfaces/tab.interface';

import { getPref, prefEntries, setPref } from '~/usecase/util/prefs';
import { storeList, storeRead, storeWrite, storeDelete, storeWriteMany } from '~/adapter/store/store.client';

const INDEX_FILE = 'tabs.json';
const TAB_DIR = 'tabs';
const LEGACY_INDEX_FILE = 'workspaces.json';
const LEGACY_WS_DIR = 'workspaces';
const CLOSED_KEY = 'panorama:closedTiles';
const CLOSED_MAX = 20;
const VIEW_PREFIX = 'panorama:view:';

const listeners = new Set<() => void>();
let version = 0;
const changed = (): void => { version += 1; listeners.forEach((fn) => fn()); };
export const getTabsVersion = (): number => version;
export const subscribeTabs = (fn: () => void): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

const uuid = (): string => crypto.randomUUID();

const newTabId = (): string => `tab-${uuid()}`;

const sanitizeCoord = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) ? v : 0);

const emptyState = (): CanvasState => ({ version: 1, tiles: [], viewport: { zoom: 1, centerX: 0, centerY: 0 } });

const emptyTab = (name: string, mode: TabMode = 'canvas'): TabState => ({ id: newTabId(), name, mode, state: emptyState() });

const tabFile = (id: string): string => `${TAB_DIR}/${id}.json`;

const normalizeState = (state: CanvasState | null): CanvasState => {
  if (!state || state.version !== 1) return emptyState();
  for (const tile of state.tiles ?? []) {
    tile.x = sanitizeCoord(tile.x);
    tile.y = sanitizeCoord(tile.y);
  }
  if (!state.viewport) state.viewport = emptyState().viewport;
  return state;
};

const normalizeTab = (raw: unknown): TabState | null => {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  if (typeof r.id !== 'string' || !r.id) return null;
  return {
    id: r.id,
    name: typeof r.name === 'string' && r.name.trim() ? r.name : 'Tab',
    mode: r.mode === 'project' ? 'project' : 'canvas',
    state: normalizeState((r.state as CanvasState) ?? null)
  };
};

interface LegacyTab {
  id?: string;
  name?: string;
  mode?: string;
  state?: CanvasState | null;
}

interface LegacyFile {
  meta?: { name?: string };
  tabs?: LegacyTab[];
  activeTabId?: string;
  state?: CanvasState | null;
}

interface LegacyIndex {
  activeId?: string | null;
  order?: string[];
}

const legacyMigrate = (raw: unknown): { name: string; tabs: TabState[]; activeTabId: string } | null => {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as LegacyFile;
  if (!r.meta) return null;

  let tabs: TabState[];
  if (Array.isArray(r.tabs) && r.tabs.length > 0) {
    tabs = r.tabs.map((t) => ({
      id: t.id ?? newTabId(),
      name: t.name ?? 'Tab',
      mode: t.mode === 'project' ? 'project' : 'canvas',
      state: normalizeState(t.state ?? null)
    }));
  } else {
    tabs = [{ id: newTabId(), name: 'Tab 1', mode: 'canvas', state: normalizeState(r.state ?? null) }];
  }

  let activeTabId = r.activeTabId;
  if (!activeTabId || !tabs.some((t) => t.id === activeTabId)) activeTabId = tabs[0]!.id;
  return { name: r.meta.name ?? '', tabs, activeTabId };
};

const rekeyViewPrefs = (tabIds: Set<string>): void => {
  for (const [key, value] of prefEntries()) {
    const match = /^panorama:view:[^/]+\/([^/]+)$/.exec(key);
    if (!match) continue;
    const tabId = match[1]!;
    if (!tabIds.has(tabId)) continue;
    const next = `${VIEW_PREFIX}${tabId}`;
    if (getPref(next) === null) setPref(next, value);
  }
};

const mergeClosedStacks = (stacks: string[]): void => {
  const merged: unknown[] = [];
  for (const raw of stacks) {
    try {
      const parsed: unknown = JSON.parse(raw);
      if (Array.isArray(parsed)) merged.push(...parsed);
    } catch {}
  }
  if (!merged.length) return;
  setPref(CLOSED_KEY, JSON.stringify(merged.slice(-CLOSED_MAX)));
};

const migrateFromWorkspaces = async (): Promise<TabsIndex | null> => {
  const legacyIndex = await storeRead<LegacyIndex>(LEGACY_INDEX_FILE);
  let order = Array.isArray(legacyIndex?.order) ? legacyIndex.order : [];
  if (order.length === 0) {
    order = (await storeList(LEGACY_WS_DIR)).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -5));
  }
  if (order.length === 0) return null;

  const activeId = legacyIndex?.activeId ?? null;
  const migrated: TabState[] = [];
  let activeTabId: string | null = null;
  let fallbackTabId: string | null = null;

  for (const wsId of order) {
    const file = legacyMigrate(await storeRead<unknown>(`${LEGACY_WS_DIR}/${wsId}.json`));
    if (!file) continue;
    const wsName = file.name.trim();
    const multi = file.tabs.length > 1;
    for (const tab of file.tabs) {
      const prefixed = multi ? (wsName ? `${wsName} / ${tab.name}` : tab.name) : wsName || tab.name;
      const name = order.length > 1 ? prefixed : tab.name;
      migrated.push({ ...tab, name });
    }
    if (wsId === activeId) activeTabId = file.activeTabId;
    else if (fallbackTabId === null) fallbackTabId = file.activeTabId;
  }
  if (!migrated.length) return null;

  activeTabId = activeTabId ?? fallbackTabId;
  if (!activeTabId || !migrated.some((t) => t.id === activeTabId)) activeTabId = migrated[0]!.id;

  const idx: TabsIndex = { version: 1, activeTabId, order: migrated.map((t) => t.id) };
  await storeWriteMany([
    { name: INDEX_FILE, value: idx },
    ...migrated.map((tab) => ({ name: tabFile(tab.id), value: tab }))
  ]);

  rekeyViewPrefs(new Set(idx.order));
  const closedStacks: string[] = [];
  for (const wsId of order) {
    const raw = getPref(`${CLOSED_KEY}:${wsId}`);
    if (raw) closedStacks.push(raw);
  }
  if (closedStacks.length && getPref(CLOSED_KEY) === null) mergeClosedStacks(closedStacks);

  changed();
  return idx;
};

const nextTabName = (names: string[]): string => {
  let max = 0;
  for (const name of names) {
    const m = /^Tab (\d+)$/.exec(name);
    if (m) max = Math.max(max, Number(m[1]));
  }
  return `Tab ${max + 1}`;
};

class Service {
  private cachedIndex: TabsIndex | null = null;
  private cachedTabs = new Map<string, TabState>();
  private loadedTabs = new Set<string>();
  private queue: Promise<unknown> = Promise.resolve();

  private serial<T>(fn: () => Promise<T>): Promise<T> {
    const run = this.queue.then(fn, fn);
    this.queue = run.catch(() => undefined);
    return run;
  }

  idle(): Promise<void> {
    return this.queue.then(() => undefined);
  }

  private async writeTab(tab: TabState): Promise<void> {
    await storeWrite(tabFile(tab.id), tab);
    this.cachedTabs.set(tab.id, structuredClone(tab));
    changed();
  }

  private async readTab(id: string): Promise<TabState | null> {
    const cached = this.cachedTabs.get(id);
    if (cached) return structuredClone(cached);
    const tab = normalizeTab(await storeRead<unknown>(tabFile(id)));
    if (!tab) return null;
    this.cachedTabs.set(id, structuredClone(tab));
    return tab;
  }

  private async loadIndex(): Promise<TabsIndex> {
    if (this.cachedIndex) return this.cachedIndex;
    this.cachedIndex = await this.initIndex();
    return this.cachedIndex;
  }

  private async saveIndex(idx: TabsIndex): Promise<void> {
    this.cachedIndex = idx;
    await storeWrite(INDEX_FILE, idx);
  }

  private async initIndex(): Promise<TabsIndex> {
    const existing = await storeRead<TabsIndex>(INDEX_FILE);
    if (existing && Array.isArray(existing.order) && existing.order.length > 0) {
      if (!existing.activeTabId || !existing.order.includes(existing.activeTabId)) {
        existing.activeTabId = existing.order[0] ?? null;
      }
      return existing;
    }

    const migrated = await migrateFromWorkspaces();
    if (migrated) return migrated;

    const firstTab = emptyTab('Tab 1');
    const idx: TabsIndex = { version: 1, activeTabId: firstTab.id, order: [firstTab.id] };
    await storeWriteMany([
      { name: INDEX_FILE, value: idx },
      { name: tabFile(firstTab.id), value: firstTab }
    ]);
    this.cachedTabs.set(firstTab.id, structuredClone(firstTab));
    return idx;
  }

  invalidate(names: string[]): Promise<void> {
    return this.serial(async () => {
      for (const name of names) {
        if (name === '*') {
          this.cachedIndex = null;
          this.cachedTabs.clear();
          continue;
        }
        if (name === INDEX_FILE) this.cachedIndex = null;
        const match = /^tabs\/([^/]+)\.json$/.exec(name);
        if (match) this.cachedTabs.delete(match[1]!);
      }
      changed();
    });
  }

  async load(): Promise<{ activeTabId: string | null; tabs: TabMeta[] }> {
    const idx = await this.loadIndex();
    const tabs: TabMeta[] = [];
    for (const id of idx.order) {
      const tab = await this.readTab(id);
      if (tab) tabs.push({ id: tab.id, name: tab.name, mode: tab.mode ?? 'canvas' });
    }
    return { activeTabId: idx.activeTabId, tabs };
  }

  async allTabs(): Promise<TabState[]> {
    const idx = await this.loadIndex();
    const tabs: TabState[] = [];
    for (const id of idx.order) {
      const tab = await this.readTab(id);
      if (tab) tabs.push(tab);
    }
    return tabs;
  }

  setActiveTab(tabId: string): Promise<void> {
    return this.serial(async () => {
      const idx = await this.loadIndex();
      if (!idx.order.includes(tabId)) return;
      idx.activeTabId = tabId;
      await this.saveIndex(idx);
    });
  }

  async createTab(name?: string, mode: TabMode = 'canvas'): Promise<TabMeta | null> {
    return this.serial(async () => {
      const idx = await this.loadIndex();
      const names: string[] = [];
      for (const id of idx.order) {
        const tab = await this.readTab(id);
        if (tab) names.push(tab.name);
      }
      const tab = emptyTab(name?.trim() || nextTabName(names), mode);
      idx.order.push(tab.id);
      await this.writeTab(tab);
      await this.saveIndex(idx);
      return { id: tab.id, name: tab.name, mode: tab.mode };
    });
  }

  async renameTab(tabId: string, name: string): Promise<void> {
    return this.serial(async () => {
      const tab = await this.readTab(tabId);
      const trimmed = name.trim();
      if (!tab || !trimmed) return;
      tab.name = trimmed;
      await this.writeTab(tab);
    });
  }

  async deleteTab(tabId: string): Promise<{ activeTabId: string | null; deleted: boolean }> {
    return this.serial(async () => {
      const idx = await this.loadIndex();
      if (idx.order.length <= 1 || !idx.order.includes(tabId)) return { activeTabId: idx.activeTabId, deleted: false };
      const removedAt = idx.order.indexOf(tabId);
      idx.order.splice(removedAt, 1);
      if (idx.activeTabId === tabId) idx.activeTabId = idx.order[Math.max(0, removedAt - 1)] ?? idx.order[0]!;
      await this.saveIndex(idx);
      this.cachedTabs.delete(tabId);
      await storeDelete(tabFile(tabId));
      changed();
      return { activeTabId: idx.activeTabId, deleted: true };
    });
  }

  async setTabMode(tabId: string, mode: TabMode): Promise<void> {
    return this.serial(async () => {
      const tab = await this.readTab(tabId);
      if (!tab) return;
      tab.mode = mode;
      await this.writeTab(tab);
    });
  }

  async loadTabState(tabId: string): Promise<CanvasState | null> {
    const tab = await this.readTab(tabId);
    if (!tab) return null;
    this.loadedTabs.add(tabId);
    return normalizeState(tab.state);
  }

  saveTabState(tabId: string, state: CanvasState): Promise<void> {
    return this.serial(async () => {
      const tab = await this.readTab(tabId);
      if (!tab) return;
      const normalized = normalizeState(state);
      if (normalized.tiles.length === 0 && tab.state.tiles.length > 0 && !this.loadedTabs.has(tabId)) return;
      tab.state = normalized;
      await this.writeTab(tab);
    });
  }
}

export const tabsService = new Service();