import { muteWorkerNotifications } from '~/usecase/util/agentNotify';

import type { TabState } from '~/domain/interfaces/tab.interface';

export interface WatchTarget {
  tileId: string;
  tabId: string;
  title: string;
  sessionKey: string;
}

export const backgroundTargets = (tabs: TabState[], isLive: (id: string) => boolean): WatchTarget[] =>
  tabs.flatMap((tab) => tab.state.tiles
    .filter((tile) => tile.type === 'term' && !tile.runCwd && !tile.dormant && !muteWorkerNotifications(tile) && !isLive(tile.id))
    .map((tile) => ({
      tileId: tile.id,
      tabId: tab.id,
      title: tile.userTitle || tile.cwd?.split(/[\\/]/).filter(Boolean).pop() || tab.name,
      sessionKey: tile.ptySessionId ?? tile.id
    })));