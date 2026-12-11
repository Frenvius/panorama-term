import React from 'react';

import { watchOrchNotifications } from '~/adapter/ui/ui.client';
import { spacesService } from '~/usecase/service/spaces.service';
import { orchNotificationText } from '~/usecase/util/orchNotify';
import { getNotifToasts } from '~/usecase/util/notifPlacement';
import { notifyBackground } from '~/components/commons/Notifications/bridge';

import type { Tile } from '~/domain/interfaces/canvas.interface';

interface WatchArgs {
  tiles: Tile[];
  spaceId: string | null;
  suppressed: (tile: Tile) => boolean;
}

const recent = new Map<string, number>();

export const useOrchNotifications = (args: WatchArgs): void => {
  const current = React.useRef(args);
  current.current = args;
  React.useEffect(() => watchOrchNotifications((event) => {
    const now = Date.now();
    const key = JSON.stringify([event.runId, event.kind, event.taskId]);
    for (const [id, at] of recent) if (now - at > 5000) recent.delete(id);
    if (recent.has(key) || !getNotifToasts()) return;
    recent.set(key, now);
    void (async () => {
      const state = current.current;
      let tile = state.tiles.find((item) => item.type === 'orch' && item.runId === event.runId);
      let spaceId = state.spaceId;
      if (tile && state.suppressed(tile)) return;
      if (!tile) {
        const all = await spacesService.allSpaces();
        for (const space of all) {
          if (space.id === state.spaceId) continue;
          tile = space.state.tiles.find((item) => item.type === 'orch' && item.runId === event.runId);
          if (tile) { spaceId = space.id; break; }
        }
      }
      notifyBackground({ tileId: tile?.id ?? `orch:${event.runId}`, spaceId, runId: event.runId }, 'attention', orchNotificationText(event), event.runTitle);
    })().catch(() => {});
  }), []);
};