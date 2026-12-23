import type { DockSide } from '~/domain/interfaces/dock.interface';

import { getPref, setPref } from '~/usecase/util/prefs';
import { clampSidebarWidth, DEFAULT_SIDEBAR_WIDTH } from '~/usecase/util/dockLayout';

type Listener = () => void;

export interface SidebarState {
  open: boolean;
  width: number;
}

type Sidebars = Record<DockSide, SidebarState>;

const WIDTH_KEYS: Record<DockSide, string> = { left: 'panorama:navWidth', right: 'panorama:dockRightWidth' };
const OPEN_KEYS: Record<DockSide, string> = { left: 'panorama:navOpen', right: 'panorama:dockRightOpen' };

const listeners = new Set<Listener>();
let snapshot: Sidebars | null = null;

const load = (side: DockSide): SidebarState => {
  const width = Number(getPref(WIDTH_KEYS[side]));
  return {
    open: getPref(OPEN_KEYS[side]) !== '0',
    width: width > 0 ? clampSidebarWidth(side, width) : DEFAULT_SIDEBAR_WIDTH[side]
  };
};

export const getSidebars = (): Sidebars => {
  if (!snapshot) snapshot = { left: load('left'), right: load('right') };
  return snapshot;
};

export const subscribeSidebars = (fn: Listener): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

const patchSidebar = (side: DockSide, patch: Partial<SidebarState>): void => {
  const current = getSidebars();
  const next = { ...current[side], ...patch };
  if (next.open === current[side].open && next.width === current[side].width) return;
  snapshot = { ...current, [side]: next };
  setPref(WIDTH_KEYS[side], String(next.width));
  setPref(OPEN_KEYS[side], next.open ? '1' : '0');
  listeners.forEach((fn) => fn());
};

export const sidebarActions = {
  setWidth: (side: DockSide, width: number): void => patchSidebar(side, { width: clampSidebarWidth(side, width) }),
  setOpen: (side: DockSide, open: boolean): void => patchSidebar(side, { open }),
  toggle: (side: DockSide): void => patchSidebar(side, { open: !getSidebars()[side].open })
};
