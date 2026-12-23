import type { SpaceMeta } from '~/domain/interfaces/space.interface';

import React from 'react';
import { X, Pencil, Columns3, LayoutGrid } from 'lucide-react';

import styles from './styles.module.scss';

interface SpaceRowProps {
  space: SpaceMeta;
  modeShortcut?: string;
  status: {
    active: boolean;
    alerted: boolean;
    renaming: boolean;
    closable: boolean;
  };
  actions: {
    onClose: () => void;
    onSelect: () => void;
    onRename: () => void;
    onToggleMode: () => void;
    onMenu: (e: React.MouseEvent) => void;
    onCommitName: (name: string) => void;
  };
}

const SpaceRow = ({ space, status, actions, modeShortcut }: SpaceRowProps) => {
  const isFocus = space.mode === 'focus';
  const ModeIcon = isFocus ? Columns3 : LayoutGrid;
  const OtherModeIcon = isFocus ? LayoutGrid : Columns3;
  const otherModeLabel = isFocus ? 'Switch to Canvas' : 'Switch to Focus';

  const selectText = (e: React.FocusEvent<HTMLInputElement>) => e.target.select();
  const commitName = (e: React.FocusEvent<HTMLInputElement>) => actions.onCommitName(e.target.value.trim());
  const handleNameKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') e.currentTarget.blur();
    if (e.key === 'Escape') actions.onCommitName(space.name);
  };

  if (status.renaming) {
    return (
      <div className={styles.row}>
        <ModeIcon size={14} strokeWidth={1.75} />
        <input
          autoFocus
          aria-label="Space name"
          onBlur={commitName}
          onFocus={selectText}
          onKeyDown={handleNameKey}
          className={styles.input}
          defaultValue={space.name}
        />
      </div>
    );
  }

  return (
    <div className={styles.row} data-active={status.active || undefined} onContextMenu={actions.onMenu}>
      <button type="button" className={styles.select} onClick={actions.onSelect} aria-current={status.active || undefined}>
        <ModeIcon size={14} strokeWidth={1.75} />
        <span className={styles.name}>{space.name}</span>
        {status.alerted && <span className={styles.dot} role="img" aria-label="Needs attention" />}
      </button>
      <button
        type="button"
        className={styles.action}
        onClick={actions.onToggleMode}
        aria-label={`${otherModeLabel}: ${space.name}`}
        data-tooltip={otherModeLabel}
        data-tooltip-place="top"
        data-shortcut={modeShortcut}
      >
        <OtherModeIcon size={13} strokeWidth={1.75} />
      </button>
      <button type="button" className={styles.action} onClick={actions.onRename} aria-label={`Rename ${space.name}`}>
        <Pencil size={12} strokeWidth={1.75} />
      </button>
      {status.closable && (
        <button type="button" className={styles.action} onClick={actions.onClose} aria-label={`Close ${space.name}`}>
          <X size={13} strokeWidth={1.75} />
        </button>
      )}
    </div>
  );
};

export default SpaceRow;
