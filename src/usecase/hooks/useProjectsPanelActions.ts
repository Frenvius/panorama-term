import type { Frame, Tile } from '~/domain/interfaces/canvas.interface';
import type { ProjectGroup } from '~/domain/interfaces/projectGroup.interface';
import type { GroupOps } from '~/usecase/util/projectGroupActions';
import type { ProjectsPanelActions, ProjectsPanelTileOps } from '~/components/commons/ProjectsPanel/types';
import type { PersistentAgent } from '~/domain/interfaces/agents.interface';

import React from 'react';

import { findFreeRect } from '~/usecase/util/frameLayout';
import { sleepIdleTerminals } from '~/usecase/util/dormant';
import { currentLayoutSpacing } from '~/usecase/util/reorderSetting';
import { moveTileToGroup, moveTileIntoFrame } from '~/usecase/util/projectGroupActions';
import type { DropPlace } from '~/usecase/util/projectOrder';
import { projectName, normalizeProjectPath } from '~/usecase/util/projectLayout';
import { FRAME_COLOR, FRAME_WIDTH, FRAME_HEIGHT } from '~/usecase/util/constants';

export interface UseProjectsPanelActionsOpts {
  ops: GroupOps;
  removeFrameOp: (id: string) => void;
  renameFrameOp: (id: string, title: string) => void;
  activateTileOp: (tile: Tile) => void;
  closeTileOp: (id: string) => void;
  renameTileOp: (id: string, title: string) => void;
  spawnTerminal: (group: ProjectGroup | null) => void;
  spawnNote: (group: ProjectGroup) => void;
  spawnChat: (group: ProjectGroup) => void;
  selectGroupOp: (group: ProjectGroup) => void;
  onAddProject: () => void;
  openFolderPicker: () => Promise<string | null>;
  getViewCenter: () => { x: number; y: number };
  deleteProjectOp?: (frameId: string, withTiles: boolean) => void;
  setProjectFolderOp?: (frameId: string, path: string) => void;
  reorderProjectOp: (from: string, to: string, place: DropPlace) => void;
  reorderFrameOp: (from: string, to: string, place: DropPlace) => void;
  sleepTileOp: (id: string) => void;
  patchTileOp: (id: string, patch: Partial<Tile>) => void;
  onTileMovedOp?: (id: string) => void;
  tileOps?: ProjectsPanelTileOps;
  onNewAgent?: (cwd?: string) => void;
  onEditAgent?: (agent: PersistentAgent) => void;
}

export const useProjectsPanelActions = (opts: UseProjectsPanelActionsOpts): ProjectsPanelActions => {
  const ref = React.useRef(opts);
  ref.current = opts;

  const onActivateTile = React.useCallback((tile: Tile) => ref.current.activateTileOp(tile), []);

  const onPinTile = React.useCallback((id: string) => ref.current.patchTileOp(id, { preview: undefined }), []);

  const onCloseTile = React.useCallback((id: string) => ref.current.closeTileOp(id), []);

  const onSleepTile = React.useCallback((id: string) => ref.current.sleepTileOp(id), []);

  const onRenameTile = React.useCallback((id: string, title: string) => ref.current.renameTileOp(id, title), []);

  const onSelectGroup = React.useCallback((group: ProjectGroup) => ref.current.selectGroupOp(group), []);

  const onNewTerminal = React.useCallback((group: ProjectGroup | null) => ref.current.spawnTerminal(group), []);

  const onNewNote = React.useCallback((group: ProjectGroup) => ref.current.spawnNote(group), []);

  const onNewChat = React.useCallback((group: ProjectGroup) => ref.current.spawnChat(group), []);

  const onAddProject = React.useCallback(() => ref.current.onAddProject(), []);

  const onNewFrame = React.useCallback(() => {
    const { ops, getViewCenter } = ref.current;
    const near = getViewCenter();
    const obstacles = [
      ...ops.tiles.map((t) => ({ x: t.x, y: t.y, width: t.width, height: t.height })),
      ...ops.frames.map((f) => ({ x: f.x, y: f.y, width: f.width, height: f.height }))
    ];
    const gap = currentLayoutSpacing().gap;
    const { x, y } = findFreeRect({ gap, near, obstacles, width: FRAME_WIDTH, height: FRAME_HEIGHT });
    ops.createFrame({ x, y, width: FRAME_WIDTH, height: FRAME_HEIGHT, title: 'Project', color: FRAME_COLOR });
  }, []);

  const onMoveTileIntoFrame = React.useCallback((tile: Tile, frameId: string) => {
    moveTileIntoFrame({ ops: ref.current.ops, tile, frameId });
  }, []);

  const onMoveTileToGroup = React.useCallback((tile: Tile, group: ProjectGroup) => {
    const { ops, patchTileOp, onTileMovedOp } = ref.current;
    moveTileToGroup({ ops, tile, group, patchTile: patchTileOp });
    onTileMovedOp?.(tile.id);
  }, []);

  const onRenameFrame = React.useCallback((frameId: string, title: string) => {
    ref.current.renameFrameOp(frameId, title);
  }, []);

  const onDeleteFrame = React.useCallback((frameId: string) => {
    ref.current.removeFrameOp(frameId);
  }, []);

  const onSetFolder = React.useCallback((frameId: string) => {
    void (async () => {
      const { openFolderPicker, setProjectFolderOp, ops } = ref.current;
      if (setProjectFolderOp) {
        const path = await openFolderPicker();
        if (!path) return;
        setProjectFolderOp(frameId, normalizeProjectPath(path));
        return;
      }
      const path = await openFolderPicker();
      if (!path) return;
      const norm = normalizeProjectPath(path);
      const frame = ops.frames.find((f) => f.id === frameId);
      const patch: Partial<Omit<Frame, 'id'>> = { path: norm };
      if (frame?.title === 'Project' || frame?.title === 'Frame') patch.title = projectName(norm);
      ops.patchFrame(frameId, patch);
    })();
  }, []);

  const onDeleteProject = React.useCallback((frameId: string, withTiles: boolean) => {
    ref.current.deleteProjectOp?.(frameId, withTiles);
  }, []);

  const hasDeleteProject = Boolean(opts.deleteProjectOp);

  const onReorderProject = React.useCallback((path: string, targetPath: string, place: DropPlace) => {
    ref.current.reorderProjectOp(path, targetPath, place);
  }, []);

  const onReorderFrame = React.useCallback((frameId: string, targetFrameId: string, place: DropPlace) => {
    ref.current.reorderFrameOp(frameId, targetFrameId, place);
  }, []);

  const onStopTerminals = React.useCallback((group: ProjectGroup) => {
    void sleepIdleTerminals(group.tiles, ref.current.sleepTileOp);
  }, []);

  const onTerminateTerminals = React.useCallback((group: ProjectGroup) => {
    group.tiles.filter((t) => t.type === 'term').forEach((t) => ref.current.closeTileOp(t.id));
  }, []);

  const onToggleNotifyMute = React.useCallback((tile: Tile) => ref.current.patchTileOp(tile.id, { notifyMuted: !tile.notifyMuted }), []);

  const offered = opts.tileOps ?? {};
  const offeredKey = (Object.keys(offered) as (keyof ProjectsPanelTileOps)[]).filter((key) => offered[key]).sort().join(',');
  const tileOps = React.useMemo((): ProjectsPanelTileOps => {
    const has = (key: keyof ProjectsPanelTileOps) => offeredKey.split(',').includes(key);
    const ops = () => ref.current.tileOps ?? {};
    return {
      focus: has('focus') ? (id) => ops().focus?.(id) : undefined,
      restart: has('restart') ? (id) => ops().restart?.(id) : undefined,
      duplicate: has('duplicate') ? (id) => ops().duplicate?.(id) : undefined,
      togglePin: has('togglePin') ? (id) => ops().togglePin?.(id) : undefined,
      toggleFullscreen: has('toggleFullscreen') ? (id) => ops().toggleFullscreen?.(id) : undefined,
      moveToSpace: has('moveToSpace') ? (id, spaceId) => ops().moveToSpace?.(id, spaceId) : undefined
    };
  }, [offeredKey]);

  const onNewAgent = React.useCallback((cwd?: string) => ref.current.onNewAgent?.(cwd), []);
  const onEditAgent = React.useCallback((agent: PersistentAgent) => ref.current.onEditAgent?.(agent), []);

  return React.useMemo(
    () => ({
      tileOps,
      onToggleNotifyMute,
      onStopTerminals,
      onTerminateTerminals,
      onActivateTile,
      onPinTile,
      onCloseTile,
      onSleepTile,
      onRenameTile,
      onSelectGroup,
      onNewTerminal,
      onNewNote,
      onNewChat,
      onAddProject,
      onNewFrame,
      onMoveTileIntoFrame,
      onMoveTileToGroup,
      onRenameFrame,
      onDeleteFrame,
      onSetFolder,
      onDeleteProject: hasDeleteProject ? onDeleteProject : undefined,
      onReorderProject,
      onReorderFrame,
      onNewAgent,
      onEditAgent
    }),
    [
      tileOps,
      hasDeleteProject,
      onActivateTile,
      onPinTile,
      onAddProject,
      onCloseTile,
      onDeleteFrame,
      onDeleteProject,
      onEditAgent,
      onMoveTileIntoFrame,
      onMoveTileToGroup,
      onNewAgent,
      onNewChat,
      onNewFrame,
      onNewNote,
      onNewTerminal,
      onRenameFrame,
      onRenameTile,
      onReorderFrame,
      onReorderProject,
      onSelectGroup,
      onSetFolder,
      onSleepTile,
      onStopTerminals,
      onTerminateTerminals,
      onToggleNotifyMute
    ]
  );
};
