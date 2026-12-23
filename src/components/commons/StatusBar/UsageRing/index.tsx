import type { UsageProvider } from '~/domain/interfaces/usage.interface';

import UsageLogo from '~/components/commons/StatusBar/UsageLogo';
import { usageLevel, PROVIDER_NAMES } from '~/components/commons/StatusBar/constants';

import styles from './styles.module.scss';

interface UsageRingProps {
  stale: boolean;
  used: number | null;
  account: string | null;
  provider: UsageProvider;
}

const UsageRing = ({ used, stale, account, provider }: UsageRingProps) => {
  const summary = used === null ? 'no usage data' : `${Math.round(used)}% used`;
  const name = account ? `${PROVIDER_NAMES[provider]}, ${account}` : PROVIDER_NAMES[provider];
  const level = usageLevel(used ?? 0);
  const rootClass = [styles.root, stale || used === null ? styles.dimmed : '', used === null ? styles.empty : ''].filter(Boolean).join(' ');

  return (
    <span role="img" className={rootClass} aria-label={`${name}: ${summary}`}>
      <svg viewBox="0 0 20 20" className={styles.ring}>
        <circle r="8.75" cx="10" cy="10" className={styles.track} />
        {used !== null && used > 0 && (
          <circle
            r="8.75"
            cx="10"
            cy="10"
            pathLength={100}
            strokeDasharray={`${Math.min(100, used)} 100`}
            className={level ? `${styles.arc} ${styles[level]}` : styles.arc}
          />
        )}
      </svg>
      <span className={styles.logo}>
        <UsageLogo size={10} provider={provider} />
      </span>
    </span>
  );
};

export default UsageRing;
