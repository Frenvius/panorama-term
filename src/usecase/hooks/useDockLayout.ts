import type { DockLayout, DockSide, PanelId } from '~/domain/interfaces/dock.interface';

import React from 'react';

import { getDockSnapshot, subscribeDock, dockLayoutActions } from '~/usecase/store/dockLayout';

export const useDockLayout = (): {
  layout: DockLayout;
  move: (id: PanelId, side: DockSide) => void;
  hide: (id: PanelId) => void;
  show: (id: PanelId) => void;
  setActive: (side: DockSide, id: PanelId) => void;
  reorder: (side: DockSide, id: PanelId, targetId: PanelId) => void;
  reset: () => void;
} => {
  const layout = React.useSyncExternalStore(subscribeDock, getDockSnapshot);
  return { layout, ...dockLayoutActions };
};
