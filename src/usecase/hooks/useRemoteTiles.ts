import type { TileOpenRequest } from '~/domain/interfaces/mobile.interface';

import React from 'react';

import { killPtySession } from '~/adapter/pty/sidecar.client';
import { spacesService } from '~/usecase/service/spaces.service';
import { watchTileChanges, watchTileRequests, watchWakeRequests } from '~/adapter/ui/ui.client';

export const useRemoteTiles = (openTile: (request: TileOpenRequest) => void) => {
  const openRef = React.useRef(openTile);
  openRef.current = openTile;

  React.useEffect(() => watchTileRequests((request) => openRef.current(request)), []);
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

export const useRemoteCloseElsewhere = (activeSpaceId: string | null) => {
  const activeRef = React.useRef(activeSpaceId);
  activeRef.current = activeSpaceId;

  React.useEffect(() => watchTileChanges((request) => {
    if (request.t !== 'tile.close') return;
    void spacesService.removeTileElsewhere(request.tileId, activeRef.current).then((removed) => {
      if (removed) void killPtySession(request.tileId);
    });
  }), []);
};
