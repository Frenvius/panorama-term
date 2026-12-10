import type { CommandBarItem } from '~/domain/interfaces/commandBar.interface';
import type { NotifyKind, NotifyTarget } from '~/domain/interfaces/notify.interface';
import type { Tile, Frame } from '~/domain/interfaces/canvas.interface';

import React from 'react';

import { tileLabel } from '~/usecase/util/title';
import { byRecency } from '~/usecase/util/tileRecency';
import { tabsService } from '~/usecase/service/tabs.service';
import { SETTINGS_SECTIONS, requestSettings } from '~/usecase/util/settingsNav';
import { KEYBINDINGS, getBinding, formatCombo, type CommandId } from '~/usecase/util/keybindings';

const BAR_COMMANDS = new Set<CommandId>([
  'tile.new',
  'note.new',
  'tile.close',
  'tile.focus',
  'tile.reopen',
  'tile.fullscreen',
  'view.resetZoom',
  'view.navigator',
  'view.toggleMode',
  'view.inspector',
  'view.resetPanels',
  'panel.splitRight',
  'panel.splitDown'
]);

export interface CommandBarActions {
  focusTile: (id: string) => void;
  focusFrame: (id: string) => void;
  runCommand: (id: CommandId) => void;
  openTile: (target: NotifyTarget) => void;
  openTab: (tabId: string) => void;
}

export interface CommandBarSources {
  tiles: Tile[];
  frames: Frame[];
  alerts: Map<string, NotifyKind>;
  actions: CommandBarActions;
  activeTabId: string | null;
}

const tilePath = (tile: Tile): string => tile.filePath ?? tile.folderPath ?? tile.cwd ?? tile.url ?? '';

const tileItem = (tile: Tile, alerts: CommandBarSources['alerts'], run: () => void): CommandBarItem => ({
  run,
  id: `tile:${tile.id}`,
  kind: 'tile',
  label: tileLabel(tile),
  detail: tilePath(tile),
  alert: alerts.has(tile.id),
  tileType: tile.type
});

const commandItems = (runCommand: CommandBarActions['runCommand']): CommandBarItem[] =>
  KEYBINDINGS.filter((cmd) => BAR_COMMANDS.has(cmd.id)).map((cmd) => {
    const combo = getBinding(cmd.id);
    return {
      id: `command:${cmd.id}`,
      kind: 'command',
      label: cmd.label,
      hint: combo ? formatCombo(combo) : undefined,
      run: () => runCommand(cmd.id)
    };
  });

const settingItems = (): CommandBarItem[] =>
  SETTINGS_SECTIONS.map((s) => ({
    id: `setting:${s.id}`,
    kind: 'setting',
    label: s.label,
    detail: 'Settings',
    run: () => requestSettings(s.id)
  }));

const remoteItems = async (sources: CommandBarSources): Promise<CommandBarItem[]> => {
  const { activeTabId, alerts, actions } = sources;
  const allTabs = await tabsService.allTabs();
  const items: CommandBarItem[] = [];
  for (const tab of allTabs) {
    if (tab.id === activeTabId) continue;
    items.push({
      id: `tab:${tab.id}`,
      kind: 'tab',
      label: tab.name,
      run: () => actions.openTab(tab.id)
    });
    for (const tile of tab.state.tiles) {
      const target = { tileId: tile.id, tabId: tab.id };
      items.push({ ...tileItem(tile, alerts, () => actions.openTile(target)), scope: tab.name });
    }
  }
  return items;
};

export const useCommandBarItems = (sources: CommandBarSources): CommandBarItem[] => {
  const [remote, setRemote] = React.useState<CommandBarItem[]>([]);

  React.useEffect(() => {
    let alive = true;
    remoteItems(sources)
      .then((items) => alive && setRemote(items))
      .catch((err) => console.error('command bar: failed to read other tabs', err));
    return () => {
      alive = false;
    };
  }, []);

  const { tiles, frames, alerts, actions } = sources;

  return React.useMemo(() => {
    const local = byRecency(tiles).map((tile) => tileItem(tile, alerts, () => actions.focusTile(tile.id)));
    const frameItems: CommandBarItem[] = frames.map((f) => ({
      id: `frame:${f.id}`,
      kind: 'frame',
      label: f.title || 'Untitled frame',
      color: f.color,
      run: () => actions.focusFrame(f.id)
    }));
    return [...local, ...remote, ...frameItems, ...commandItems(actions.runCommand), ...settingItems()];
  }, [tiles, frames, alerts, actions, remote]);
};