import type { CanvasState } from '~/domain/interfaces/canvas.interface';
import type { SpaceMeta, SpaceMode } from '~/domain/interfaces/space.interface';

import React from 'react';
import { listen } from '@tauri-apps/api/event';
import { storeOrigin } from '~/adapter/store/store.client';
import { isRemote } from '~/adapter/transport';
import { remoteStatus } from '~/adapter/remote/remote.client';
import { createDeferredReload, listenPointerInteraction, shouldReload, type StoreChange } from '~/usecase/util/storeSync';

import { showToast } from '~/usecase/util/toasts';
import { clearSpaceAlerts } from '~/usecase/util/alerts';
import { planProjectMove, planTileMove, type SpaceMoveArgs, type SpaceMovePlan } from '~/usecase/util/spaceMove';
import { spacesService } from '~/usecase/service/spaces.service';
import { toStored, type RuntimeCanvas } from '~/usecase/util/spaceCanvas';
import { currentLayoutSpacing } from '~/usecase/util/reorderSetting';

interface MoveToSpaceArgs {
  failed: string;
  canvas: RuntimeCanvas;
  targetSpaceId: string;
  plan: (args: SpaceMoveArgs) => SpaceMovePlan | null;
}

export const useSpaces = () => {
  const [spaces, setSpaces] = React.useState<SpaceMeta[]>([]);
  const [activeSpaceId, setActiveSpaceId] = React.useState<string | null>(null);
  const [activeState, setActiveState] = React.useState<CanvasState | null>(null);
  const latestRef = React.useRef<{ spaceId: string; state: CanvasState } | null>(null);

  const applyActiveState = React.useCallback((spaceId: string | null, state: CanvasState | null) => {
    latestRef.current = spaceId && state ? { spaceId, state } : null;
    setActiveState(state);
  }, []);

  const loadSpaces = React.useCallback(async (spaceId?: string) => {
    const res = await spacesService.load();
    const target = spaceId ?? res.activeSpaceId;
    const state = target ? await spacesService.loadSpaceState(target) : null;
    setSpaces(res.spaces);
    setActiveSpaceId(target);
    applyActiveState(target, state);
  }, [applyActiveState]);

  React.useEffect(() => {
    void loadSpaces();
  }, [loadSpaces]);

  const current = React.useRef({ activeSpaceId });
  current.current = { activeSpaceId };
  React.useEffect(() => {
    let alive = true;
    let queue = Promise.resolve();
    const deferred = createDeferredReload((names) => {
      queue = queue
        .then(async () => {
          await spacesService.invalidate(names);
          const res = await spacesService.load();
          if (!alive) return;
          setSpaces(res.spaces);
          const { activeSpaceId: active } = current.current;
          const target = active && res.spaces.some((t) => t.id === active) ? active : res.activeSpaceId;
          if (target !== active) setActiveSpaceId(target);
          if (target && (target !== active || names.includes('*') || names.includes(`spaces/${target}.json`))) {
            const state = await spacesService.loadSpaceState(target);
            if (!alive) return;
            applyActiveState(target, state);
          }
        })
        .catch(console.error);
    });
    const stopPointer = listenPointerInteraction(
      window,
      () => deferred.start(),
      () => deferred.end()
    );
    const off = listen<StoreChange>('store:changed', ({ payload }) => {
      if (shouldReload(payload, storeOrigin)) deferred.change(payload.name);
    });
    const offResync = listen('resync', () => {
      deferred.change('*');
    });
    if (isRemote()) {
      void offResync.then(async () => {
        if (alive && (await remoteStatus()).status === 'connected') deferred.change('*');
      });
    }
    return () => {
      alive = false;
      stopPointer();
      void off.then((unlisten) => unlisten());
      void offResync.then((unlisten) => unlisten());
    };
  }, [applyActiveState]);

  const refreshMeta = React.useCallback(async () => {
    const res = await spacesService.load();
    setSpaces(res.spaces);
  }, []);

  const switchSpace = React.useCallback(
    async (spaceId: string) => {
      await Promise.all([spacesService.setActiveSpace(spaceId), loadSpaces(spaceId)]);
    },
    [loadSpaces]
  );

  const createSpace = React.useCallback(
    async (mode: SpaceMode = 'canvas', name?: string) => {
      const space = await spacesService.createSpace(name, mode);
      if (!space) return;
      await spacesService.setActiveSpace(space.id);
      await loadSpaces(space.id);
    },
    [loadSpaces]
  );

  const setSpaceMode = React.useCallback(
    async (spaceId: string, mode: SpaceMode) => {
      await spacesService.setSpaceMode(spaceId, mode);
      if (spaceId === activeSpaceId) {
        await loadSpaces(spaceId);
      } else {
        await refreshMeta();
      }
    },
    [activeSpaceId, loadSpaces, refreshMeta]
  );

  const deleteSpace = React.useCallback(
    async (spaceId: string) => {
      const res = await spacesService.deleteSpace(spaceId);
      if (!res.deleted) return;
      clearSpaceAlerts(spaceId);
      await loadSpaces(res.activeSpaceId ?? undefined);
    },
    [loadSpaces]
  );

  const renameSpace = React.useCallback(
    async (spaceId: string, name: string) => {
      await spacesService.renameSpace(spaceId, name);
      await refreshMeta();
    },
    [refreshMeta]
  );

  // The canvas being left still holds the moved tiles, so its late saves must not bring them back.
  const sealedSpaceRef = React.useRef<string | null>(null);
  React.useEffect(() => {
    sealedSpaceRef.current = null;
  }, [activeSpaceId]);

  const moveToSpace = React.useCallback(
    async ({ canvas, plan, failed, targetSpaceId }: MoveToSpaceArgs) => {
      if (!activeSpaceId || targetSpaceId === activeSpaceId || sealedSpaceRef.current) return;
      sealedSpaceRef.current = activeSpaceId;
      try {
        await spacesService.idle();
        const stored = await spacesService.loadSpaceState(activeSpaceId);
        const target = await spacesService.loadSpaceState(targetSpaceId);
        const source: CanvasState = {
          ...toStored(canvas),
          tiles: canvas.tiles,
          projectView: canvas.projectView ?? stored?.projectView
        };
        if (stored?.rev !== undefined) source.rev = stored.rev;
        const next = target && plan({ source, target, spacing: currentLayoutSpacing() });
        if (!next) {
          sealedSpaceRef.current = null;
          return;
        }
        await spacesService.saveSpaceStates([
          { spaceId: activeSpaceId, state: { ...next.source, tiles: next.source.tiles.filter((t) => !t.runCwd) } },
          { spaceId: targetSpaceId, state: next.target }
        ]);
      } catch (error) {
        sealedSpaceRef.current = null;
        showToast({ kind: 'error', message: failed, detail: String(error) });
        return;
      }
      await spacesService.setActiveSpace(targetSpaceId);
      await loadSpaces(targetSpaceId);
    },
    [activeSpaceId, loadSpaces]
  );

  const moveTileToSpace = React.useCallback(
    (tileId: string, canvas: RuntimeCanvas, targetSpaceId: string) =>
      moveToSpace({ canvas, targetSpaceId, failed: 'Could not move the tile', plan: (args) => planTileMove({ ...args, tileId }) }),
    [moveToSpace]
  );

  const moveProjectToSpace = React.useCallback(
    (frameId: string, canvas: RuntimeCanvas, targetSpaceId: string) =>
      moveToSpace({ canvas, targetSpaceId, failed: 'Could not move the project', plan: (args) => planProjectMove({ ...args, frameId }) }),
    [moveToSpace]
  );

  const saveActiveState = React.useCallback(
    (state: CanvasState) => {
      if (!activeSpaceId || sealedSpaceRef.current === activeSpaceId) return;
      latestRef.current = { spaceId: activeSpaceId, state };
      void spacesService.saveSpaceState(activeSpaceId, state);
    },
    [activeSpaceId]
  );

  const latestActiveState = React.useCallback((): CanvasState | null => {
    const latest = latestRef.current;
    return latest && latest.spaceId === current.current.activeSpaceId ? latest.state : null;
  }, []);

  const spaceKey = activeSpaceId ?? 'none';
  const activeSpaceMode: SpaceMode = React.useMemo(
    () => spaces.find((t) => t.id === activeSpaceId)?.mode ?? 'canvas',
    [spaces, activeSpaceId]
  );

  return React.useMemo(
    () => ({
      spaces,
      spaceKey,
      activeSpaceId,
      activeSpaceMode,
      activeState,
      switchSpace,
      createSpace,
      deleteSpace,
      renameSpace,
      setSpaceMode,
      moveTileToSpace,
      moveProjectToSpace,
      saveActiveState,
      latestActiveState
    }),
    [
      spaces,
      spaceKey,
      activeSpaceId,
      activeSpaceMode,
      activeState,
      switchSpace,
      createSpace,
      deleteSpace,
      renameSpace,
      setSpaceMode,
      moveTileToSpace,
      moveProjectToSpace,
      saveActiveState,
      latestActiveState
    ]
  );
};
