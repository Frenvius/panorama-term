import type { UsageWindow } from '~/domain/interfaces/usage.interface';

import UsageBar from '~/components/commons/StatusBar/UsageBar';
import { ERROR_TEXT, formatReset, WINDOW_TITLES } from '~/components/commons/StatusBar/constants';

import styles from './styles.module.scss';

interface UsageWindowsProps {
  error: string | null;
  windows: UsageWindow[];
}

const UsageWindows = ({ error, windows }: UsageWindowsProps) => (
  <>
    {error && <div className={styles.error}>{ERROR_TEXT[error] ?? error}</div>}
    {windows.map((w) => (
      <div key={w.key} className={styles.row}>
        <div className={styles.rowHead}>
          <span>{w.title ?? WINDOW_TITLES[w.key] ?? w.label}</span>
          <span className={styles.value}>{Math.round(w.used)}% used</span>
        </div>
        <UsageBar wide used={w.used} />
        {w.resetsAt && <div className={styles.reset}>{formatReset(w.resetsAt)}</div>}
      </div>
    ))}
  </>
);

export default UsageWindows;
