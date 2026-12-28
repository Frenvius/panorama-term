import type { Tile, CanvasState } from '~/domain/interfaces/canvas.interface';
import type { SpacesIndex, SpaceMeta, SpaceMode, SpaceState } from '~/domain/interfaces/space.interface';

import { getPref, prefEntries, setPref } from '~/usecase/util/prefs';
import { migrateProjectFrames } from '~/usecase/util/projects';
import { stripTileFromProjectView } from '~/usecase/util/spaceMove';
import { currentLayoutSpacing } from '~/usecase/util/reorderSetting';
import { storeList, storeRead, storeWrite, storeDelete, storeWriteMany } from '~/adapter/store/store.client';

const INDEX_FILE = 'spaces.json';
const SPACE_DIR = 'spaces';
const LEGACY_TAB_INDEX_FILE = 'tabs.json';
const LEGACY_TAB_DIR = 'tabs';
const LEGACY_INDEX_FILE = 'workspaces.json';
const LEGACY_WS_DIR = 'workspaces';
const CLOSED_KEY = 'panorama:closedTiles';
const CLOSED_MAX = 20;
const VIEW_PREFIX = 'panorama:view:';

const listeners = new Set<() => void>();
let version = 0;
const changed = (): void => { version += 1; listeners.forEach((fn) => fn()); };
export const getSpacesVersion = (): number => version;
export const subscribeSpaces = (fn: () => void): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

const uuid = (): string => crypto.randomUUID();

const newSpaceId = (): string => `space-${uuid()}`;

const sanitizeCoord = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) ? v : 0);

const emptyState = (): CanvasState => ({ version: 1, tiles: [], viewport: { zoom: 1, centerX: 0, centerY: 0 } });

const emptySpace = (name: string, mode: SpaceMode = 'canvas'): SpaceState => ({ id: newSpaceId(), name, mode, state: emptyState() });

const spaceFile = (id: string): string => `${SPACE_DIR}/${id}.json`;

const normalizeState = (state: CanvasState | null): CanvasState => {
  if (!state || state.version !== 1) return emptyState();
  for (const tile of state.tiles ?? []) {
    tile.x = sanitizeCoord(tile.x);
    tile.y = sanitizeCoord(tile.y);
  }
  if (!state.viewport) state.viewport = emptyState().viewport;
  return state;
};

const migrateDefaultName = (name: string): string => {
  if (name === 'Tab') return 'Space';
  const m = /^Tab (\d+)$/.exec(name);
  if (m) return `Space ${m[1]}`;
  return name;
};

const normalizeSpace = (raw: unknown): SpaceState | null => {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  if (typeof r.id !== 'string' || !r.id) return null;
  return {
    id: r.id,
    name: typeof r.name === 'string' && r.name.trim() ? r.name : 'Space',
    mode: (r.mode === 'focus' || r.mode === 'project') ? 'focus' : 'canvas',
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

const legacyMigrate = (raw: unknown): { name: string; spaces: SpaceState[]; activeSpaceId: string } | null => {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as LegacyFile;
  if (!r.meta) return null;

  let spaces: SpaceState[];
  if (Array.isArray(r.tabs) && r.tabs.length > 0) {
    spaces = r.tabs.map((t) => ({
      id: t.id ?? newSpaceId(),
      name: t.name ?? 'Space',
      mode: (t.mode === 'focus' || t.mode === 'project') ? 'focus' : 'canvas',
      state: normalizeState(t.state ?? null)
    }));
  } else {
    spaces = [{ id: newSpaceId(), name: 'Space 1', mode: 'canvas', state: normalizeState(r.state ?? null) }];
  }

  let activeSpaceId = r.activeTabId;
  if (!activeSpaceId || !spaces.some((t) => t.id === activeSpaceId)) activeSpaceId = spaces[0]!.id;
  return { name: r.meta.name ?? '', spaces, activeSpaceId };
};

const rekeyViewPrefs = (spaceIds: Set<string>): void => {
  for (const [key, value] of prefEntries()) {
    const match = /^panorama:view:[^/]+\/([^/]+)$/.exec(key);
    if (!match) continue;
    const spaceId = match[1]!;
    if (!spaceIds.has(spaceId)) continue;
    const next = `${VIEW_PREFIX}${spaceId}`;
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

const migrateFromWorkspaces = async (): Promise<SpacesIndex | null> => {
  const legacyIndex = await storeRead<LegacyIndex>(LEGACY_INDEX_FILE);
  let order = Array.isArray(legacyIndex?.order) ? legacyIndex.order : [];
  if (order.length === 0) {
    order = (await storeList(LEGACY_WS_DIR)).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -5));
  }
  if (order.length === 0) return null;

  const activeId = legacyIndex?.activeId ?? null;
  const migrated: SpaceState[] = [];
  let activeSpaceId: string | null = null;
  let fallbackSpaceId: string | null = null;

  for (const wsId of order) {
    const file = legacyMigrate(await storeRead<unknown>(`${LEGACY_WS_DIR}/${wsId}.json`));
    if (!file) continue;
    const wsName = file.name.trim();
    const multi = file.spaces.length > 1;
    for (const space of file.spaces) {
      const prefixed = multi ? (wsName ? `${wsName} / ${space.name}` : space.name) : wsName || space.name;
      const name = order.length > 1 ? prefixed : space.name;
      migrated.push({ ...space, name });
    }
    if (wsId === activeId) activeSpaceId = file.activeSpaceId;
    else if (fallbackSpaceId === null) fallbackSpaceId = file.activeSpaceId;
  }
  if (!migrated.length) return null;

  activeSpaceId = activeSpaceId ?? fallbackSpaceId;
  if (!activeSpaceId || !migrated.some((t) => t.id === activeSpaceId)) activeSpaceId = migrated[0]!.id;

  const idx: SpacesIndex = { version: 1, activeSpaceId, order: migrated.map((t) => t.id) };
  await storeWriteMany([
    { name: INDEX_FILE, value: idx },
    ...migrated.map((space) => ({ name: spaceFile(space.id), value: space }))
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

const migrateFromTabs = async (): Promise<SpacesIndex | null> => {
  const tabIndex = await storeRead<{ version?: number; activeTabId?: string; order?: string[] }>(LEGACY_TAB_INDEX_FILE);
  if (!tabIndex || !Array.isArray(tabIndex.order) || tabIndex.order.length === 0) return null;

  const order: string[] = [];
  const spaceFiles: { name: string; value: unknown }[] = [];

  for (const id of tabIndex.order) {
    const tab = await storeRead<unknown>(`${LEGACY_TAB_DIR}/${id}.json`);
    if (!tab || typeof tab !== 'object') continue;
    const r = tab as Record<string, unknown>;
    const name = typeof r.name === 'string' && r.name.trim() ? migrateDefaultName(r.name) : 'Space';
    order.push(id);
    spaceFiles.push({ name: spaceFile(id), value: { ...r, name } });
  }

  if (!order.length) return null;

  const active = tabIndex.activeTabId;
  const activeSpaceId = active && order.includes(active) ? active : order[0]!;
  const idx: SpacesIndex = { version: 1, activeSpaceId, order };
  await storeWriteMany([{ name: INDEX_FILE, value: idx }, ...spaceFiles]);
  changed();
  return idx;
};

const nextSpaceName = (names: string[]): string => {
  let max = 0;
  for (const name of names) {
    const m = /^Space (\d+)$/.exec(name);
    if (m) max = Math.max(max, Number(m[1]));
  }
  return `Space ${max + 1}`;
};

class Service {
  private cachedIndex: SpacesIndex | null = null;
  private pendingIndex: Promise<SpacesIndex> | null = null;
  private cachedSpaces = new Map<string, SpaceState>();
  private reading = new Map<string, Promise<SpaceState | null>>();
  private loadedSpaces = new Set<string>();
  private queue: Promise<unknown> = Promise.resolve();

  private serial<T>(fn: () => Promise<T>): Promise<T> {
    const run = this.queue.then(fn, fn);
    this.queue = run.catch(() => undefined);
    return run;
  }

  idle(): Promise<void> {
    return this.queue.then(() => undefined);
  }

  private async writeSpace(space: SpaceState): Promise<void> {
    await storeWrite(spaceFile(space.id), space);
    this.cachedSpaces.set(space.id, structuredClone(space));
    changed();
  }

  private async readSpace(id: string): Promise<SpaceState | null> {
    const cached = this.cachedSpaces.get(id);
    if (cached) return structuredClone(cached);
    const read = this.reading.get(id) ?? this.fetchSpace(id);
    const space = await read;
    return space && structuredClone(space);
  }

  private fetchSpace(id: string): Promise<SpaceState | null> {
    const started: Promise<SpaceState | null> = storeRead<unknown>(spaceFile(id))
      .then((raw) => {
        const space = normalizeSpace(raw);
        if (space && this.reading.get(id) === started && !this.cachedSpaces.has(id)) this.cachedSpaces.set(id, structuredClone(space));
        return space;
      })
      .finally(() => {
        if (this.reading.get(id) === started) this.reading.delete(id);
      });
    this.reading.set(id, started);
    return started;
  }

  private async loadIndex(): Promise<SpacesIndex> {
    if (this.cachedIndex) return this.cachedIndex;
    this.pendingIndex ??= this.initIndex().finally(() => {
      this.pendingIndex = null;
    });
    this.cachedIndex = await this.pendingIndex;
    return this.cachedIndex;
  }

  private async saveIndex(idx: SpacesIndex): Promise<void> {
    this.cachedIndex = idx;
    await storeWrite(INDEX_FILE, idx);
  }

  private async initIndex(): Promise<SpacesIndex> {
    const existing = await storeRead<SpacesIndex>(INDEX_FILE);
    if (existing && Array.isArray(existing.order) && existing.order.length > 0) {
      if (!existing.activeSpaceId || !existing.order.includes(existing.activeSpaceId)) {
        existing.activeSpaceId = existing.order[0] ?? null;
      }
      return existing;
    }

    const migratedFromTabs = await migrateFromTabs();
    if (migratedFromTabs) return migratedFromTabs;

    const migratedFromWorkspaces = await migrateFromWorkspaces();
    if (migratedFromWorkspaces) return migratedFromWorkspaces;

    const firstSpace = emptySpace('Space 1', 'focus');
    const idx: SpacesIndex = { version: 1, activeSpaceId: firstSpace.id, order: [firstSpace.id] };
    await storeWriteMany([
      { name: INDEX_FILE, value: idx },
      { name: spaceFile(firstSpace.id), value: firstSpace }
    ]);
    this.cachedSpaces.set(firstSpace.id, structuredClone(firstSpace));
    return idx;
  }

  invalidate(names: string[]): Promise<void> {
    return this.serial(async () => {
      for (const name of names) {
        if (name === '*') {
          this.cachedIndex = null;
          this.cachedSpaces.clear();
          this.reading.clear();
          continue;
        }
        if (name === INDEX_FILE) this.cachedIndex = null;
        const matchSpaces = /^spaces\/([^/]+)\.json$/.exec(name);
        if (matchSpaces) {
          this.cachedSpaces.delete(matchSpaces[1]!);
          this.reading.delete(matchSpaces[1]!);
        }
      }
      changed();
    });
  }

  async load(): Promise<{ activeSpaceId: string | null; spaces: SpaceMeta[] }> {
    const idx = await this.loadIndex();
    const spaces: SpaceMeta[] = [];
    for (const id of idx.order) {
      const space = await this.readSpace(id);
      if (space) spaces.push({ id: space.id, name: space.name, mode: space.mode ?? 'canvas' });
    }
    return { activeSpaceId: idx.activeSpaceId, spaces };
  }

  async allSpaces(): Promise<SpaceState[]> {
    const idx = await this.loadIndex();
    const spaces: SpaceState[] = [];
    for (const id of idx.order) {
      const space = await this.readSpace(id);
      if (space) spaces.push(space);
    }
    return spaces;
  }

  setActiveSpace(spaceId: string): Promise<void> {
    return this.serial(async () => {
      const idx = await this.loadIndex();
      if (!idx.order.includes(spaceId)) return;
      idx.activeSpaceId = spaceId;
      await this.saveIndex(idx);
    });
  }

  async createSpace(name?: string, mode: SpaceMode = 'canvas'): Promise<SpaceMeta | null> {
    return this.serial(async () => {
      const idx = await this.loadIndex();
      const names: string[] = [];
      for (const id of idx.order) {
        const space = await this.readSpace(id);
        if (space) names.push(space.name);
      }
      const space = emptySpace(name?.trim() || nextSpaceName(names), mode);
      idx.order.push(space.id);
      await this.writeSpace(space);
      await this.saveIndex(idx);
      return { id: space.id, name: space.name, mode: space.mode };
    });
  }

  async renameSpace(spaceId: string, name: string): Promise<void> {
    return this.serial(async () => {
      const space = await this.readSpace(spaceId);
      const trimmed = name.trim();
      if (!space || !trimmed) return;
      space.name = trimmed;
      await this.writeSpace(space);
    });
  }

  async deleteSpace(spaceId: string): Promise<{ activeSpaceId: string | null; deleted: boolean }> {
    return this.serial(async () => {
      const idx = await this.loadIndex();
      if (idx.order.length <= 1 || !idx.order.includes(spaceId)) return { activeSpaceId: idx.activeSpaceId, deleted: false };
      const removedAt = idx.order.indexOf(spaceId);
      idx.order.splice(removedAt, 1);
      if (idx.activeSpaceId === spaceId) idx.activeSpaceId = idx.order[Math.max(0, removedAt - 1)] ?? idx.order[0]!;
      await this.saveIndex(idx);
      this.cachedSpaces.delete(spaceId);
      await storeDelete(spaceFile(spaceId));
      changed();
      return { activeSpaceId: idx.activeSpaceId, deleted: true };
    });
  }

  async setSpaceMode(spaceId: string, mode: SpaceMode): Promise<void> {
    return this.serial(async () => {
      const space = await this.readSpace(spaceId);
      if (!space) return;
      space.mode = mode;
      await this.writeSpace(space);
    });
  }

  async loadSpaceState(spaceId: string): Promise<CanvasState | null> {
    const space = await this.readSpace(spaceId);
    if (!space) return null;
    this.loadedSpaces.add(spaceId);
    const normalized = normalizeState(space.state);
    const { state, changed } = migrateProjectFrames(normalized, currentLayoutSpacing());
    if (changed) {
      await this.serial(async () => {
        const s = await this.readSpace(spaceId);
        if (!s) return;
        s.state = state;
        await this.writeSpace(s);
      });
    }
    return state;
  }

  async removeTileElsewhere(tileId: string, activeSpaceId: string | null): Promise<boolean> {
    let removed = false;
    for (const space of await this.allSpaces()) {
      if (space.id === activeSpaceId || !space.state.tiles.some((tile) => tile.id === tileId)) continue;
      const state = await this.loadSpaceState(space.id);
      if (!state) continue;
      await this.saveSpaceState(space.id, {
        ...state,
        tiles: state.tiles.filter((tile) => tile.id !== tileId),
        projectView: stripTileFromProjectView(state.projectView, tileId)
      });
      removed = true;
    }
    return removed;
  }

  async patchTileElsewhere(tileId: string, patch: Partial<Tile>, activeSpaceId: string | null): Promise<void> {
    for (const space of await this.allSpaces()) {
      if (space.id === activeSpaceId || !space.state.tiles.some((tile) => tile.id === tileId)) continue;
      const state = await this.loadSpaceState(space.id);
      if (!state) continue;
      const tiles = state.tiles.map((tile) => (tile.id === tileId ? { ...tile, ...patch } : tile));
      await this.saveSpaceState(space.id, { ...state, tiles });
    }
  }

  saveSpaceStates(states: { spaceId: string; state: CanvasState }[]): Promise<void> {
    return this.serial(async () => {
      const next: SpaceState[] = [];
      for (const { spaceId, state } of states) {
        const space = await this.readSpace(spaceId);
        if (!space) throw new Error(`Space ${spaceId} no longer exists`);
        next.push({ ...space, state: normalizeState(state) });
      }
      await storeWriteMany(next.map((space) => ({ name: spaceFile(space.id), value: space })));
      for (const space of next) this.cachedSpaces.set(space.id, structuredClone(space));
      changed();
    });
  }

  saveSpaceState(spaceId: string, state: CanvasState): Promise<void> {
    return this.serial(async () => {
      const space = await this.readSpace(spaceId);
      if (!space) return;
      const normalized = normalizeState(state);
      if (normalized.tiles.length === 0 && space.state.tiles.length > 0 && !this.loadedSpaces.has(spaceId)) return;
      space.state = normalized;
      await this.writeSpace(space);
    });
  }
}

export const spacesService = new Service();
