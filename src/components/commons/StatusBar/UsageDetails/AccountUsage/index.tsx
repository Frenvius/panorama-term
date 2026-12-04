import type { AccountUsage as AccountUsageData } from '~/domain/interfaces/usage.interface';

import React from 'react';

import UsageWindows from '~/components/commons/StatusBar/UsageDetails/UsageWindows';
import { ERROR_TEXT, formatRelativeTime } from '~/components/commons/StatusBar/constants';

import styles from './styles.module.scss';

interface AccountUsageProps {
  account: AccountUsageData;
}

const AccountUsage = ({ account }: AccountUsageProps) => {
  const [expanded, setExpanded] = React.useState(false);

  const toggleExpanded = () => setExpanded((v) => !v);

  const summary = account.error
    ? (ERROR_TEXT[account.error] ?? account.error)
    : account.windows.map((w) => `${Math.round(w.used)}% ${w.label}`).join(' · ') || '--';

  return (
    <div className={styles.account}>
      <button className={styles.toggle} onClick={toggleExpanded}>
        <span className={styles.label}>{account.label}</span>
        <span className={styles.summary}>{summary}</span>
      </button>
      {account.seenAt !== null && (
        <div className={styles.seen}>seen {formatRelativeTime(account.seenAt)}</div>
      )}
      {expanded && (
        <div className={styles.windows}>
          <UsageWindows error={account.error} windows={account.windows} />
        </div>
      )}
    </div>
  );
};

export default AccountUsage;
