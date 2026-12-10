import type { CanvasState } from '~/domain/interfaces/canvas.interface';
import type { TabMeta, TabMode } from '~/domain/interfaces/tab.interface';

import React from 'react';
import { listen } from '@tauri-apps/api/event';
import { storeOrigin } from '~/adapter/store/store.client';
import { isRemote } from '~/adapter/transport';
import { remoteStatus } from '~/adapter/remote/remote.client';
import { createDeferredReload, listenPointerInteraction, shouldReload, type StoreChange } from '~/usecase/util/storeSync';

import { clearTabAlerts } from '~/usecase/util/alerts';
import { stripTileFromProjectView } from '~/usecase/util/tabMove';
import { tabsService } from '~/usecase/service/tabs.service';
import { toStored, type RuntimeCanvas } from '~/usecase/util/tabCanvas';

export const useTabs = () => {
  const [tabs, setTabs] = React.useState<TabMeta[]>([]);
  const [activeTabId, setActiveTabId] = React.useState<string | null>(null);
  const [activeState, setActiveState] = React.useState<CanvasState | null>(null);

  const loadTabs = React.useCallback(async (tabId?: string) => {
    const res = await tabsService.load();
    const target = tabId ?? res.activeTabId;
    const state = target ? await tabsService.loadTabState(target) : null;
    setTabs(res.tabs);
    setActiveTabId(target);
    setActiveState(state);
  }, []);

  React.useEffect(() => {
    void loadTabs();
  }, [loadTabs]);

  const current = React.useRef({ activeTabId });
  current.current = { activeTabId };
  React.useEffect(() => {
    let alive = true;
    let queue = Promise.resolve();
    const deferred = createDeferredReload((names) => {
      queue = queue
        .then(async () => {
          await tabsService.invalidate(names);
          const res = await tabsService.load();
          if (!alive) return;
          setTabs(res.tabs);
          const { activeTabId: active } = current.current;
          const target = active && res.tabs.some((t) => t.id === active) ? active : res.activeTabId;
          if (target !== active) setActiveTabId(target);
          if (target && (target !== active || names.includes('*') || names.includes(`tabs/${target}.json`))) {
            const state = await tabsService.loadTabState(target);
            if (!alive) return;
            setActiveState(state);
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
  }, []);

  const refreshMeta = React.useCallback(async () => {
    const res = await tabsService.load();
    setTabs(res.tabs);
  }, []);

  const switchTab = React.useCallback(
    async (tabId: string) => {
      await Promise.all([tabsService.setActiveTab(tabId), loadTabs(tabId)]);
    },
    [loadTabs]
  );

  const createTab = React.useCallback(
    async (mode: TabMode = 'canvas', name?: string) => {
      const tab = await tabsService.createTab(name, mode);
      if (!tab) return;
      await tabsService.setActiveTab(tab.id);
      await loadTabs(tab.id);
    },
    [loadTabs]
  );

  const setTabMode = React.useCallback(
    async (tabId: string, mode: TabMode) => {
      await tabsService.setTabMode(tabId, mode);
      if (tabId === activeTabId) {
        await loadTabs(tabId);
      } else {
        await refreshMeta();
      }
    },
    [activeTabId, loadTabs, refreshMeta]
  );

  const deleteTab = React.useCallback(
    async (tabId: string) => {
      const res = await tabsService.deleteTab(tabId);
      if (!res.deleted) return;
      clearTabAlerts(tabId);
      await loadTabs(res.activeTabId ?? undefined);
    },
    [loadTabs]
  );

  const renameTab = React.useCallback(
    async (tabId: string, name: string) => {
      await tabsService.renameTab(tabId, name);
      await refreshMeta();
    },
    [refreshMeta]
  );

  const moveTileToTab = React.useCallback(
    async (tileId: string, currentCanvas: RuntimeCanvas, targetTabId: string) => {
      if (!activeTabId || targetTabId === activeTabId) return;
      const tile = currentCanvas.tiles.find((t) => t.id === tileId);
      if (!tile) return;
      const stored = await tabsService.loadTabState(activeTabId);
      const projectView = stripTileFromProjectView(currentCanvas.projectView ?? stored?.projectView, tileId);
      const source = toStored({ ...currentCanvas, tiles: currentCanvas.tiles.filter((t) => t.id !== tileId), projectView });
      if (stored?.rev !== undefined) source.rev = stored.rev;
      await tabsService.saveTabState(activeTabId, source);
      const target = await tabsService.loadTabState(targetTabId);
      if (!target) return;
      const zIndex = Math.max(0, ...target.tiles.map((t) => t.zIndex)) + 1;
      target.tiles = [...target.tiles, { ...tile, zIndex }];
      await tabsService.saveTabState(targetTabId, target);
      await tabsService.setActiveTab(targetTabId);
      await loadTabs(targetTabId);
    },
    [activeTabId, loadTabs]
  );

  const saveActiveState = React.useCallback(
    (state: CanvasState) => {
      if (activeTabId) void tabsService.saveTabState(activeTabId, state);
    },
    [activeTabId]
  );

  const tabKey = activeTabId ?? 'none';
  const activeTabMode: TabMode = React.useMemo(
    () => tabs.find((t) => t.id === activeTabId)?.mode ?? 'canvas',
    [tabs, activeTabId]
  );

  return React.useMemo(
    () => ({
      tabs,
      tabKey,
      activeTabId,
      activeTabMode,
      activeState,
      switchTab,
      createTab,
      deleteTab,
      renameTab,
      setTabMode,
      moveTileToTab,
      saveActiveState
    }),
    [
      tabs,
      tabKey,
      activeTabId,
      activeTabMode,
      activeState,
      switchTab,
      createTab,
      deleteTab,
      renameTab,
      setTabMode,
      moveTileToTab,
      saveActiveState
    ]
  );
};