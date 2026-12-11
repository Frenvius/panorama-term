import type { ChatHistoryEntry } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import { getChatHistory } from '~/adapter/chatSession/chatSession.client';
import { PROVIDER_ICON, PROVIDER_LABEL } from '../constants';
import styles from './styles.module.scss';

interface HistoryMenuProps {
  cwd: string;
  onClose: () => void;
  onPick: (entry: ChatHistoryEntry) => void;
}

const formatDate = (updatedAt: number): string => {
  const ms = updatedAt > 1e12 ? updatedAt : updatedAt * 1000;
  return new Date(ms).toLocaleString();
};

const HistoryMenu = ({ cwd, onClose, onPick }: HistoryMenuProps) => {
  const [entries, setEntries] = React.useState<ChatHistoryEntry[] | null>(null);
  const [error, setError] = React.useState<string | null>(null);

  React.useEffect(() => {
    getChatHistory(cwd)
      .then(setEntries)
      .catch(() => setError('Could not load history'));
  }, [cwd]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }
  };

  const stop = (e: React.MouseEvent) => e.stopPropagation();

  return (
    <div className={styles.overlay} onKeyDown={onKeyDown} onClick={onClose}>
      <div className={styles.panel} onClick={stop}>
        <div className={styles.header}>Past sessions</div>
        {error && <div className={styles.error}>{error}</div>}
        {!error && entries === null && <div className={styles.dim}>Loading...</div>}
        {entries?.length === 0 && <div className={styles.dim}>No past sessions</div>}
        {entries?.map((entry) => {
          const Icon = PROVIDER_ICON[entry.provider];
          return (
            <button type="button" key={entry.providerSessionId} className={styles.item} onClick={() => onPick(entry)}>
              <span className={styles.icon}>
                <Icon size={14} />
              </span>
              <span className={styles.title}>{entry.title}</span>
              <span className={styles.meta}>{PROVIDER_LABEL[entry.provider]}</span>
              <span className={styles.date}>{formatDate(entry.updatedAt)}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
};

export default HistoryMenu;