import type { ChatProvider } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import { timeAgo } from '~/usecase/util/agentHistory';
import { PROVIDER_ICON, PROVIDER_LABEL } from '../../constants';
import styles from './styles.module.scss';

interface HistoryRowProps {
  at: number;
  title: string;
  snippet?: string;
  onClick: () => void;
  provider: ChatProvider;
}

const toMillis = (at: number): number => (at > 1e12 ? at : at * 1000);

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
  const when = toMillis(at);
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
      <span className={styles.date} title={new Date(when).toLocaleString()}>
        {timeAgo(when)}
      </span>
    </button>
  );
};

export default HistoryRow;
