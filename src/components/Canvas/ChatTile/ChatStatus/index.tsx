import type { ChatTileContext } from '../types';

import styles from './styles.module.scss';

interface ChatStatusProps {
  chat: ChatTileContext;
}

const ChatStatus = ({ chat }: ChatStatusProps) => {
  const status = chat.session?.status ?? null;
  const isFailed = status !== null && typeof status === 'object';
  const isExited = status === 'exited';
  const isAwaitingPermission = status === 'awaiting_permission';
  const hasInfo = isFailed || isExited || isAwaitingPermission;
  if (!hasInfo) return null;

  return (
    <div className={styles.status}>
      {isAwaitingPermission && <span className={styles.warning}>awaiting permission</span>}
      {isFailed && <span className={styles.danger}>failed: {(status as { failed: string }).failed}</span>}
      {isExited && <span className={styles.dim}>exited</span>}
    </div>
  );
};

export default ChatStatus;
