import type { LucideIcon } from 'lucide-react';
import type { TileType } from '~/domain/interfaces/canvas.interface';
import type { CommandBarRow, CommandBarKind } from '~/domain/interfaces/commandBar.interface';

import {
  Zap,
  Code,
  Globe,
  Image,
  Network,
  PanelTop,
  FileCode,
  Settings,
  StickyNote,
  SquareDashed,
  SquareKanban,
  MessageSquare,
  ListChecks,
  SquareTerminal
} from 'lucide-react';

import Highlight from '~/components/commons/Highlight';

import styles from './styles.module.scss';

const TILE_ICON: Record<TileType, { Icon: LucideIcon; color: string }> = {
  term: { Icon: SquareTerminal, color: '#7aab6e' },
  note: { Icon: StickyNote, color: '#8a7aab' },
  code: { Icon: Code, color: '#7a8aab' },
  editor: { Icon: FileCode, color: '#6ea8ab' },
  image: { Icon: Image, color: '#c07a6e' },
  graph: { Icon: Network, color: '#c8a35a' },
  browser: { Icon: Globe, color: '#5c9bcf' },
  orch: { Icon: SquareKanban, color: '#7a9cba' },
  chat: { Icon: MessageSquare, color: '#5f8fd0' },
  tasks: { Icon: ListChecks, color: '#e0844a' }
};

const KIND_ICON: Record<Exclude<CommandBarKind, 'tile'>, LucideIcon> = {
  space: PanelTop,
  command: Zap,
  setting: Settings,
  frame: SquareDashed
};

const iconOf = (row: CommandBarRow): { Icon: LucideIcon; color?: string } => {
  const { kind, tileType, color } = row.item;
  if (kind === 'tile') return TILE_ICON[tileType ?? 'term'];
  return { Icon: KIND_ICON[kind], color };
};

interface RowProps {
  index: number;
  row: CommandBarRow;
  selected: boolean;
  onHover: (index: number) => void;
  onPick: (row: CommandBarRow) => void;
}

const Row = ({ row, index, selected, onHover, onPick }: RowProps) => {
  const { Icon, color } = iconOf(row);
  const { label, scope, hint, detail, alert } = row.item;

  return (
    <button
      type="button"
      role="option"
      data-index={index}
      className={styles.item}
      aria-selected={selected}
      data-selected={selected || undefined}
      onMouseMove={() => onHover(index)}
      onClick={() => onPick(row)}
    >
      <Icon size={14} strokeWidth={1.75} style={{ color }} className={styles.icon} />
      <span className={styles.title}><Highlight text={label} hits={row.hits} /></span>
      {alert && <span className={styles.alert} aria-label="Needs attention" />}
      {scope && <span className={styles.scope}>{scope}</span>}
      {hint ? <kbd className={styles.hint}>{hint}</kbd> : detail && <span className={styles.path}>{detail}</span>}
    </button>
  );
};

export default Row;
