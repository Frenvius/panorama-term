import type { PickerRow } from '~/usecase/util/modelPickerSections';

import React from 'react';
import { Star } from 'lucide-react';

import AgentLogo from '~/components/commons/AgentLogo';

import styles from './styles.module.scss';

interface ModelRowProps {
  row: PickerRow;
  active: boolean;
  selected: boolean;
  favorite: boolean;
  showLogo: boolean;
  onPick: (row: PickerRow) => void;
  onToggleFavorite: (key: string) => void;
}

const keepSearchFocus = (e: React.MouseEvent) => e.preventDefault();

const ModelRow = ({ row, active, selected, favorite, showLogo, onPick, onToggleFavorite }: ModelRowProps) => (
  <div
    className={styles.row}
    data-row-key={row.key}
    data-active={active || undefined}
    data-selected={selected || undefined}
    onMouseDown={keepSearchFocus}
  >
    <button type="button" className={styles.pick} aria-pressed={selected} onClick={() => onPick(row)}>
      {showLogo && <AgentLogo agent={row.provider} size={14} />}
      <span className={styles.label}>{row.label}</span>
    </button>
    <button
      type="button"
      className={styles.star}
      aria-pressed={favorite}
      aria-label={`Favorite ${row.label}`}
      onClick={() => onToggleFavorite(row.key)}
    >
      <Star size={13} strokeWidth={2} fill={favorite ? 'currentColor' : 'none'} />
    </button>
  </div>
);

export default ModelRow;
