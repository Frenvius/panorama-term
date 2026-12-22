import type { ChatProvider } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import { PROVIDER_ICON, PROVIDER_LABEL } from '../../constants';
import styles from './styles.module.scss';

interface HistoryRowProps {
  at: number;
  title: string;
  snippet?: string;
  onClick: () => void;
  provider: ChatProvider;
}

const formatDate = (at: number): string => new Date(at > 1e12 ? at : at * 1000).toLocaleString();

const snippetParts = (snippet: string): React.ReactNode[] =>
  snippet.split(/[\u0001\u0002]/).map((part, index) =>
    index % 2 === 1 ? (
      <mark key={index} className={styles.hit}>
        {part}
      </mark>
    ) : (
      part
    )
  );

const HistoryRow = ({ at, title, snippet, onClick, provider }: HistoryRowProps) => {
  const Icon = PROVIDER_ICON[provider];
  return (
    <button type="button" className={styles.item} onClick={onClick}>
      <span className={styles.icon}>
        <Icon size={14} />
      </span>
      <span className={styles.body}>
        <span className={styles.title}>{title}</span>
        {snippet && <span className={styles.snippet}>{snippetParts(snippet)}</span>}
      </span>
      <span className={styles.meta}>{PROVIDER_LABEL[provider]}</span>
      <span className={styles.date}>{formatDate(at)}</span>
    </button>
  );
};

export default HistoryRow;
