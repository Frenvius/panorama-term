import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { TileStatus } from '~/usecase/util/tileStatus';
import type { ProjectsPanelActions } from '~/components/commons/ProjectsPanel/types';
import type { ProjectGroup } from '~/domain/interfaces/projectGroup.interface';

import React from 'react';
import { X, TriangleAlert } from 'lucide-react';

import styles from './styles.module.scss';
import { renderTileIcon } from '~/components/commons/ProjectsPanel/tileIcon';
import { tileLabel } from '~/usecase/util/title';
import { relativeTime, stateLabel, tileSubtitle } from '~/usecase/util/recentTile';

export interface TileRowView {
  dotKind: 'alert' | 'busy' | 'idle' | 'detached' | null;
  dormant: boolean;
  status: TileStatus | null;
  at: number | undefined;
  unread: boolean;
  model: string | undefined;
  agent: string | undefined;
  now: number;
}

interface RecentRowProps {
  tile: Tile;
  group: ProjectGroup | undefined;
  isActive: boolean;
  view: TileRowView;
  actions: ProjectsPanelActions;
  onContextMenu: (e: React.MouseEvent, tile: Tile) => void;
}

const RecentRow = ({ tile, group, isActive, view, actions, onContextMenu }: RecentRowProps) => {
  const isDrifted = group ? group.drifted.includes(tile.id) : false;
  const isOutside = group ? group.outside.some((t) => t.id === tile.id) : false;
  const cwdBase = tile.cwd ? tile.cwd.split(/[\\/]/).pop() ?? '' : '';
  const frameId = group?.frameId ?? null;
  const label = tileLabel(tile);
  const subtitle = tileSubtitle(tile.cwd, view.agent ?? (tile.chatProvider ?? undefined), view.model, tile.branch);
  const state = stateLabel(view.status, view.dormant);
  const timeStr = view.at ? relativeTime(view.at, view.now) : null;

  const handleActivate = () => actions.onActivateTile(tile);

  const handleClose = (e: React.MouseEvent) => {
    e.stopPropagation();
    actions.onCloseTile(tile.id);
  };

  const handleMoveIntoFrame = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (frameId) actions.onMoveTileIntoFrame(tile, frameId);
  };

  const handleContextMenu = (e: React.MouseEvent) => onContextMenu(e, tile);

  const dotKindAttr = view.dormant ? 'dormant' : (view.dotKind ?? undefined);

  return (
    <div
      onClick={handleActivate}
      className={styles.row}
      onContextMenu={handleContextMenu}
      data-active={isActive || undefined}
      data-outside={isOutside || undefined}
      data-dormant={view.dormant || undefined}
    >
      <div className={styles.line1}>
        <span className={styles.statusDot} data-kind={dotKindAttr} />
        <span className={styles.title}>{label}</span>
        {isOutside && frameId && (
          <button
            type="button"
            onClick={handleMoveIntoFrame}
            className={styles.warningBtn}
            aria-label="Outside project. Click to move it in"
            data-tooltip="Outside project. Click to move it in"
            data-tooltip-place="right"
          >
            <TriangleAlert size={11} strokeWidth={1.75} />
          </button>
        )}
        {state && (
          <span
            className={styles.stateLabel}
            data-state={state === 'Needs you' ? 'waiting' : state === 'Working' ? 'working' : 'sleeping'}
          >
            {state}
          </span>
        )}
        {timeStr && <span className={styles.timeLabel}>{timeStr}</span>}
        {view.unread && <span className={styles.unreadDot} />}
        <button type="button" onClick={handleClose} aria-label="Close tile" className={styles.closeBtn}>
          <X size={12} strokeWidth={2} />
        </button>
      </div>
      <div className={styles.line2}>
        <span className={styles.iconWrap}>{renderTileIcon(tile)}</span>
        {subtitle && <span className={styles.subtitle}>{subtitle}</span>}
        {isDrifted && cwdBase && (
          <span
            className={styles.driftChip}
            data-tooltip="Working directory is outside this project"
            data-tooltip-place="right"
          >
            {cwdBase}
          </span>
        )}
      </div>
      {group?.title && <div className={styles.line4}>{group.title}</div>}
    </div>
  );
};

export default RecentRow;
