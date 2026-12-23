import type { UsageWindow, ProviderUsage } from '~/domain/interfaces/usage.interface';

import React from 'react';

import UsageRing from '~/components/commons/StatusBar/UsageRing';
import UsageDetails from '~/components/commons/StatusBar/UsageDetails';
import { usageLevel, formatLeft, CLOSE_DELAY } from '~/components/commons/StatusBar/constants';

import styles from './styles.module.scss';

interface UsageSegmentProps {
  usage: ProviderUsage;
  switchTo: string | null;
  onAccountSwitched?: () => void;
}

const windowLabel = (w: UsageWindow) => (w.key === 'session' && w.resetsAt ? formatLeft(w.resetsAt - Date.now()) : w.label);

const UsageSegment = ({ usage, switchTo, onAccountSwitched }: UsageSegmentProps) => {
  const [open, setOpen] = React.useState(false);
  const timer = React.useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const tightest = usage.windows.reduce<UsageWindow | null>((max, w) => (!max || w.used > max.used ? w : max), null);
  const level = tightest && usageLevel(tightest.used);

  const openDetails = () => {
    clearTimeout(timer.current);
    setOpen(true);
  };

  const closeDetails = () => {
    timer.current = setTimeout(() => setOpen(false), CLOSE_DELAY);
  };

  React.useEffect(() => () => clearTimeout(timer.current), []);

  return (
    <span className={styles.segment} onPointerEnter={openDetails} onPointerLeave={closeDetails}>
      {open && <UsageDetails usage={usage} switchTo={switchTo} onAccountSwitched={onAccountSwitched} />}
      <UsageRing
        provider={usage.provider}
        stale={usage.seenAt !== null}
        account={usage.accountLabel}
        used={tightest?.used ?? null}
      />
      {tightest && level && (
        <span className={`${styles.value} ${styles[level]}`}>
          {Math.round(tightest.used)}% {windowLabel(tightest)}
        </span>
      )}
    </span>
  );
};

export default UsageSegment;
