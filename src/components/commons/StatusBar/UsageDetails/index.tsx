import type { ProviderUsage } from '~/domain/interfaces/usage.interface';

import UsageLogo from '~/components/commons/StatusBar/UsageLogo';
import UsageWindows from '~/components/commons/StatusBar/UsageDetails/UsageWindows';
import AccountUsageItem from '~/components/commons/StatusBar/UsageDetails/AccountUsage';
import AccountSwitch from '~/components/commons/StatusBar/UsageDetails/AccountSwitch';
import { PROVIDER_NAMES, formatRelativeTime } from '~/components/commons/StatusBar/constants';

import styles from './styles.module.scss';

interface UsageDetailsProps {
  usage: ProviderUsage;
  onAccountSwitched?: () => void;
}

const UsageDetails = ({ usage, onAccountSwitched }: UsageDetailsProps) => (
  <div className={styles.panel}>
    <div className={styles.header}>
      <div className={styles.heading}>
        <UsageLogo provider={usage.provider} size={14} />
        {PROVIDER_NAMES[usage.provider]}
      </div>
      {usage.accountLabel && <div className={styles.accountLabel}>{usage.accountLabel}</div>}
    </div>
    <UsageWindows error={usage.error} windows={usage.windows} />
    {usage.seenAt !== null && <div className={styles.seen}>Last updated {formatRelativeTime(usage.seenAt)}</div>}
    {usage.others.map((a) => (
      <AccountUsageItem key={a.id} account={a} />
    ))}
    {usage.provider === 'antigravity' && <AccountSwitch onSwitched={onAccountSwitched} />}
  </div>
);

export default UsageDetails;
