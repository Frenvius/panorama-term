import React from 'react';

import { closedTileIds, storedTileIds } from '~/usecase/util/closedTiles';
import { clearTileNotifications, getAlerts } from '~/usecase/util/alerts';
import { getSpacesVersion, spacesService, subscribeSpaces } from '~/usecase/service/spaces.service';

// Spaces are read one at a time, so a read during a move can find the tile in neither.
const SETTLE_MS = 1000;

export const useClosedTileCleanup = (): void => {
  const known = React.useRef<Set<string> | null>(null);
  const spacesVersion = React.useSyncExternalStore(subscribeSpaces, getSpacesVersion);

  React.useEffect(() => {
    let stale = false;
    const clearClosed = async () => {
      const stored = storedTileIds(await spacesService.allSpaces());
      if (stale) return;
      closedTileIds(known.current ?? new Set(getAlerts().keys()), stored).forEach(clearTileNotifications);
      known.current = stored;
    };
    const timer = setTimeout(() => void clearClosed().catch(console.error), SETTLE_MS);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [spacesVersion]);
};
