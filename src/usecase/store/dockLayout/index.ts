import type { DockLayout, DockSide, PanelId } from '~/domain/interfaces/dock.interface';

import { getPref, setPref, removePref } from '~/usecase/util/prefs';
import { movePanel, hidePanel, showPanel, resetLayout, reorderPanel, setActivePanel, normalizeLayout } from '~/usecase/util/dockLayout';

type Listener = () => void;

const PREF_KEY = 'panorama:dock';
const LEGACY_KEYS = ['panorama:dock:project', 'panorama:dock:canvas'];

const listeners = new Set<Listener>();
let snapshot: DockLayout | null = null;

const parse = (raw: string | null): unknown => {
  if (!raw) return null;
  try {
    return JSON.parse(raw) as unknown;
  } catch {
    return null;
  }
};

const load = (): DockLayout => {
  const current = getPref(PREF_KEY);
  if (current) return normalizeLayout(parse(current));
  const legacy = LEGACY_KEYS.map(getPref).find(Boolean) ?? null;
  return normalizeLayout(parse(legacy));
};

const getLayout = (): DockLayout => {
  if (!snapshot) snapshot = load();
  return snapshot;
};

const setLayout = (layout: DockLayout): void => {
  snapshot = layout;
  setPref(PREF_KEY, JSON.stringify(layout));
  LEGACY_KEYS.forEach(removePref);
  listeners.forEach((fn) => fn());
};

export const getDockSnapshot = (): DockLayout => getLayout();

export const subscribeDock = (fn: Listener): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

export const dockLayoutActions = {
  move: (id: PanelId, side: DockSide): void => setLayout(movePanel(getLayout(), id, side)),
  hide: (id: PanelId): void => setLayout(hidePanel(getLayout(), id)),
  show: (id: PanelId): void => setLayout(showPanel(getLayout(), id)),
  reorder: (side: DockSide, id: PanelId, targetId: PanelId): void => setLayout(reorderPanel(getLayout(), side, id, targetId)),
  setActive: (side: DockSide, id: PanelId): void => setLayout(setActivePanel(getLayout(), side, id)),
  reset: (): void => setLayout(resetLayout())
};
