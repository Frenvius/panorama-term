import React from 'react';
import { Copy, Undo2 } from 'lucide-react';

import styles from './styles.module.scss';
import { formatTimeHHMM } from '~/usecase/util/chatFormat';

interface MessageActionsProps {
  className: string;
  sentAt: number | null;
  onCopy: (e: React.MouseEvent) => void;
  onRewind?: (e: React.MouseEvent) => void;
}

const MessageActions = ({ sentAt, onCopy, onRewind, className }: MessageActionsProps) => (
  <div className={`${styles.actions} ${className}`}>
    {sentAt !== null && <span className={styles.time}>{formatTimeHHMM(sentAt)}</span>}
    {onRewind && (
      <button type="button" className={styles.action} onClick={onRewind} aria-label="Rewind to this message" title="Rewind to this message">
        <Undo2 size={12} strokeWidth={1.75} />
      </button>
    )}
    <button type="button" className={styles.action} onClick={onCopy} aria-label="Copy message" title="Copy message">
      <Copy size={12} strokeWidth={1.75} />
    </button>
  </div>
);

export default MessageActions;
