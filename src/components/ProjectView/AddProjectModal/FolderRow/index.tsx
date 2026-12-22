import type { FolderRowItem } from '~/usecase/util/folderPicker';

import React from 'react';
import { Clock, Folder, ChevronRight } from 'lucide-react';

import Highlight from '~/components/commons/Highlight';

import styles from './styles.module.scss';

interface FolderRowProps {
  id: string;
  badge?: string;
  selected: boolean;
  pickLabel: string;
  row: FolderRowItem;
  onOpen: (path: string) => void;
  onPick: (path: string) => void;
}

const FolderRow = ({ id, row, badge, selected, pickLabel, onOpen, onPick }: FolderRowProps) => {
  const recent = row.kind === 'recent';
  const Icon = recent ? Clock : Folder;

  const activate = () => (recent ? onPick(row.path) : onOpen(row.path));

  const pick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onPick(row.path);
  };

  return (
    <div
      id={id}
      role="option"
      title={row.path}
      onClick={activate}
      className={styles.row}
      aria-selected={selected}
      data-muted={row.muted || undefined}
      data-selected={selected || undefined}
    >
      <Icon size={14} strokeWidth={1.75} className={styles.icon} />
      <span className={styles.name}>
        <Highlight text={row.name} hits={row.hits} />
      </span>
      {badge && <span className={styles.badge}>{badge}</span>}
      {recent && <span className={styles.path}>{row.path}</span>}
      <button type="button" tabIndex={-1} onClick={pick} className={styles.pick} aria-label={`${pickLabel} ${row.name}`}>
        {pickLabel}
      </button>
      {!recent && <ChevronRight size={14} strokeWidth={2} className={styles.chevron} />}
    </div>
  );
};

export default FolderRow;
