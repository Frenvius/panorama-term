import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { TileOpenRequest } from '~/domain/interfaces/mobile.interface';

import React from 'react';

import { killPtySession } from '~/adapter/pty/sidecar.client';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { spacesService } from '~/usecase/service/spaces.service';
import { watchTileChanges, watchTileRequests, watchWakeRequests } from '~/adapter/ui/ui.client';

let pendingSpaceOpen: TileOpenRequest | null = null;

export const useRemoteTiles = (openTile: (request: TileOpenRequest) => void) => {
  const { spaces, activeSpaceId, switchSpace } = useSpacesContext();
  const openRef = React.useRef(openTile);
  openRef.current = openTile;
  const spacesRef = React.useRef({ spaces, activeSpaceId, switchSpace });
  spacesRef.current = { spaces, activeSpaceId, switchSpace };

  React.useEffect(
    () =>
      watchTileRequests((request) => {
        const target = request.spaceId;
        const current = spacesRef.current;
        if (!target || target === current.activeSpaceId || !current.spaces.some((s) => s.id === target)) {
          openRef.current(request);
          return;
        }
        pendingSpaceOpen = request;
        void current.switchSpace(target);
      }),
    []
  );

  React.useEffect(() => {
    if (!pendingSpaceOpen || pendingSpaceOpen.spaceId !== activeSpaceId) return;
    const request = pendingSpaceOpen;
    pendingSpaceOpen = null;
    openRef.current(request);
  }, [activeSpaceId]);
};

export const useRemoteWake = (wakeTile: (id: string) => void) => {
  const wakeRef = React.useRef(wakeTile);
  wakeRef.current = wakeTile;

  React.useEffect(() => watchWakeRequests((tileId) => wakeRef.current(tileId)), []);
};

const chatSessionPatch = (chatSessionId: string): Partial<Tile> => ({
  chatSessionId,
  autoTitle: undefined,
  chatResumeId: undefined,
  chatResumeProvider: undefined
});

export const useRemoteTileChanges = (
  renameTile: (id: string, title: string) => void,
  closeTile: (id: string) => void,
  patchTile: (id: string, patch: Partial<Tile>) => void
) => {
  const handlers = React.useRef({ renameTile, closeTile, patchTile });
  handlers.current = { renameTile, closeTile, patchTile };

  React.useEffect(() => watchTileChanges((request) => {
    if (request.t === 'tile.rename') handlers.current.renameTile(request.tileId, request.title);
    else if (request.t === 'tile.chat') handlers.current.patchTile(request.tileId, chatSessionPatch(request.chatSessionId));
    else if (request.t === 'tile.selection') handlers.current.patchTile(request.tileId, { chatSelection: request.chatSelection });
    else handlers.current.closeTile(request.tileId);
  }), []);
};

export const useRemoteChangesElsewhere = (activeSpaceId: string | null) => {
  const activeRef = React.useRef(activeSpaceId);
  activeRef.current = activeSpaceId;

  React.useEffect(() => watchTileChanges((request) => {
    const active = activeRef.current;
    if (request.t === 'tile.rename') {
      void spacesService.patchTileElsewhere(request.tileId, { userTitle: request.title || undefined }, active);
      return;
    }
    if (request.t === 'tile.chat') {
      void spacesService.patchTileElsewhere(request.tileId, chatSessionPatch(request.chatSessionId), active);
      return;
    }
    if (request.t === 'tile.selection') {
      void spacesService.patchTileElsewhere(request.tileId, { chatSelection: request.chatSelection }, active);
      return;
    }
    void spacesService.removeTileElsewhere(request.tileId, active).then((removed) => {
      if (removed) void killPtySession(request.tileId);
    });
  }), []);
};
