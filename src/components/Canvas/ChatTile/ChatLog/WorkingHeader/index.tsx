import React from 'react';

import styles from './styles.module.scss';
import { formatDuration } from '~/usecase/util/chatFormat';

interface WorkingHeaderProps {
  startedAt: number | null;
}

const TICK_MS = 1000;

const WorkingHeader = ({ startedAt }: WorkingHeaderProps) => {
  const [now, setNow] = React.useState(Date.now);

  React.useEffect(() => {
    if (startedAt === null) return;
    const id = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(id);
  }, [startedAt]);

  const label = startedAt === null ? 'Working...' : `Working for ${formatDuration(Math.max(0, now - startedAt))}`;

  return <div className={styles.header}>{label}</div>;
};

export default WorkingHeader;
