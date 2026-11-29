import React from 'react';

import { watchTileChanges, watchTileRequests, watchWakeRequests } from '~/adapter/ui/ui.client';

export const useRemoteTiles = (openTile: (id: string, cwd: string, group?: { id: string; title: string }, orchWorker?: boolean) => void) => {
  const openRef = React.useRef(openTile);
  openRef.current = openTile;

  React.useEffect(
    () => watchTileRequests((request) => openRef.current(request.tileId, request.cwd, request.group, request.orchWorker)),
    []
  );
};

export const useRemoteWake = (wakeTile: (id: string) => void) => {
  const wakeRef = React.useRef(wakeTile);
  wakeRef.current = wakeTile;

  React.useEffect(() => watchWakeRequests((tileId) => wakeRef.current(tileId)), []);
};

export const useRemoteTileChanges = (renameTile: (id: string, title: string) => void, closeTile: (id: string) => void) => {
  const handlers = React.useRef({ renameTile, closeTile });
  handlers.current = { renameTile, closeTile };

  React.useEffect(() => watchTileChanges((request) => {
    if (request.t === 'tile.rename') handlers.current.renameTile(request.tileId, request.title);
    else handlers.current.closeTile(request.tileId);
  }), []);
};
