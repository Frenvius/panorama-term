import type { ContextLevel } from '~/usecase/util/contextLevel';
import type { PromptBarContextDetail } from '~/domain/interfaces/promptBar.interface';

import { Minimize2 } from 'lucide-react';

import { contextLevel } from '~/usecase/util/contextLevel';
import { LEVEL_COLOR } from '../constants';

import styles from './styles.module.scss';

interface ContextPanelProps {
  progress: number;
  costUsd: number | null;
  detail: PromptBarContextDetail;
  onCompact?: () => void;
}

const LEVEL_LABEL: Record<ContextLevel, string> = {
  fresh: 'Fresh',
  warm: 'Warm',
  heavy: 'Heavy',
  critical: 'Critical'
};

const LEVEL_MARKS = [50, 70, 85];

const formatTokens = (n: number): string => {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
};

const formatCost = (v: number): string => (v > 0 && v < 0.01 ? '<$0.01' : `$${v.toFixed(2)}`);

const share = (part: number, total: number): string => `${total > 0 ? (part / total) * 100 : 0}%`;

const ContextPanel = ({ progress, costUsd, detail, onCompact }: ContextPanelProps) => {
  const level = contextLevel(progress, detail.usedTokens);
  const color = LEVEL_COLOR[level];
  const clamped = Math.min(100, Math.max(0, progress));
  const remaining = detail.windowTokens != null ? Math.max(0, detail.windowTokens - detail.usedTokens) : null;
  const turn = detail.lastTurn;
  const turnTotal = turn ? turn.input + turn.cacheRead + turn.cacheWrite + turn.output : 0;

  const turnRows = turn
    ? [
        { key: 'cacheRead', label: 'Cache read', value: turn.cacheRead, className: styles.swCache },
        { key: 'cacheWrite', label: 'Cache write', value: turn.cacheWrite, className: styles.swWrite },
        { key: 'input', label: 'Input', value: turn.input, className: styles.swInput },
        { key: 'output', label: 'Output', value: turn.output, className: styles.swOutput }
      ]
    : [];

  return (
    <div className={styles.panel} role="dialog" aria-label="Context details">
      <div className={styles.head}>
        <span className={styles.title}>Context</span>
        <span className={styles.level} style={{ color }}>
          <span className={styles.levelDot} style={{ background: color }} />
          {LEVEL_LABEL[level]}
        </span>
      </div>

      <div className={styles.figure}>
        <span className={styles.percent}>{clamped}%</span>
        <span className={styles.tokens}>
          {formatTokens(detail.usedTokens)}
          {detail.windowTokens != null && <span className={styles.of}> / {formatTokens(detail.windowTokens)}</span>}
        </span>
      </div>

      <div className={styles.gauge}>
        <span className={styles.gaugeFill} style={{ width: `${clamped}%`, background: color }} />
        {LEVEL_MARKS.map((mark) => (
          <span key={mark} className={styles.mark} style={{ left: `${mark}%` }} />
        ))}
      </div>
      {remaining != null && <div className={styles.caption}>{formatTokens(remaining)} tokens left in the window</div>}

      {turn && (
        <div className={styles.section}>
          <div className={styles.sectionHead}>
            <span>Processed last turn</span>
            <span className={styles.sectionValue}>{formatTokens(turnTotal)}</span>
          </div>
          <div className={styles.stack}>
            {turnRows.map((row) => (
              <span key={row.key} className={row.className} style={{ width: share(row.value, turnTotal) }} />
            ))}
          </div>
          {turnRows.map((row) => (
            <div key={row.key} className={styles.row}>
              <span className={`${styles.swatch} ${row.className}`} />
              <span className={styles.rowLabel}>{row.label}</span>
              <span className={styles.rowValue}>{formatTokens(row.value)}</span>
            </div>
          ))}
        </div>
      )}

      <div className={styles.section}>
        <div className={styles.sectionHead}>
          <span>Session</span>
        </div>
        <div className={styles.row}>
          <span className={styles.rowLabel}>Turns</span>
          <span className={styles.rowValue}>{detail.turns}</span>
        </div>
        <div className={styles.row}>
          <span className={styles.rowLabel}>Compactions</span>
          <span className={styles.rowValue}>{detail.compactions}</span>
        </div>
        {costUsd != null && (
          <div className={styles.row}>
            <span className={styles.rowLabel}>Cost</span>
            <span className={styles.rowValue}>{formatCost(costUsd)}</span>
          </div>
        )}
      </div>

      {onCompact && (
        <button type="button" className={styles.compact} onClick={onCompact} disabled={detail.compacting}>
          <Minimize2 size={11} />
          {detail.compacting ? 'Compacting...' : 'Compact now'}
        </button>
      )}
    </div>
  );
};

export default ContextPanel;
