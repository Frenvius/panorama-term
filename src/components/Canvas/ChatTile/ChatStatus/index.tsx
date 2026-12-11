import type { ChatTileContext } from '../types';

import React from 'react';

import styles from './styles.module.scss';

interface ChatStatusProps {
  chat: ChatTileContext;
  accountLabel: string | null;
  handoffLabel: string | null;
}

const ChatStatus = ({ chat, accountLabel, handoffLabel }: ChatStatusProps) => {
  const status = chat.session?.status ?? null;
  const running = status === 'running';
  const [now, setNow] = React.useState(() => Date.now());

  React.useEffect(() => {
    if (!running) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [running]);

  let label = 'idle';
  let stateClass = styles.dim;
  if (running) {
    const secs = chat.runningSince !== null ? Math.max(0, Math.floor((now - chat.runningSince) / 1000)) : 0;
    label = `running ${secs}s`;
    stateClass = styles.running;
  } else if (status === 'awaiting_permission') {
    label = 'awaiting permission';
    stateClass = styles.warning;
  } else if (status && typeof status === 'object') {
    label = `failed: ${status.failed}`;
    stateClass = styles.danger;
  } else if (status === 'exited') {
    label = 'exited';
  }

  return (
    <div className={styles.status}>
      <span className={stateClass}>{label}</span>
      {accountLabel && <span className={styles.muted}>{accountLabel}</span>}
      {handoffLabel && <span className={styles.warning}>{handoffLabel}</span>}
    </div>
  );
};

export default ChatStatus;