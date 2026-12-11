import { muteWorkerNotifications } from '~/usecase/util/agentNotify';

import type { SpaceState } from '~/domain/interfaces/space.interface';

export interface WatchTarget {
  tileId: string;
  spaceId: string;
  title: string;
  sessionKey: string;
}

export const backgroundTargets = (spaces: SpaceState[], isLive: (id: string) => boolean): WatchTarget[] =>
  spaces.flatMap((space) => space.state.tiles
    .filter((tile) => tile.type === 'term' && !tile.runCwd && !tile.dormant && !muteWorkerNotifications(tile) && !isLive(tile.id))
    .map((tile) => ({
      tileId: tile.id,
      spaceId: space.id,
      title: tile.userTitle || tile.cwd?.split(/[\\/]/).filter(Boolean).pop() || space.name,
      sessionKey: tile.ptySessionId ?? tile.id
    })));
