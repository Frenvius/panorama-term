import type { ChatHistoryEntry, ChatSearchHit } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import ScrollArea from '~/components/commons/ScrollArea';
import { getChatHistory } from '~/adapter/chatSession/chatSession.client';
import { chatSearchService } from '~/usecase/service/chatSearch.service';
import { PROVIDER_ICON, PROVIDER_LABEL } from '../constants';
import styles from './styles.module.scss';

interface HistoryMenuProps {
  cwd: string;
  onClose: () => void;
  onPick: (entry: ChatHistoryEntry) => void;
  onOpenHit?: (hit: ChatSearchHit) => void;
}

const formatDate = (updatedAt: number): string => {
  const ms = updatedAt > 1e12 ? updatedAt : updatedAt * 1000;
  return new Date(ms).toLocaleString();
};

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

const HistoryMenu = ({ cwd, onClose, onPick, onOpenHit }: HistoryMenuProps) => {
  const [entries, setEntries] = React.useState<ChatHistoryEntry[] | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [query, setQuery] = React.useState('');
  const [scope, setScope] = React.useState<'cwd' | 'all'>('cwd');
  const [hits, setHits] = React.useState<ChatSearchHit[] | null>(null);
  const [searchError, setSearchError] = React.useState<string | null>(null);
  const reqIdRef = React.useRef(0);
  const searchable = onOpenHit !== undefined;

  React.useEffect(() => {
    getChatHistory(cwd)
      .then(setEntries)
      .catch(() => setError('Could not load history'));
  }, [cwd]);

  React.useEffect(() => {
    if (!searchable) return;
    const q = query.trim();
    if (!q) {
      setHits(null);
      setSearchError(null);
      return;
    }
    const timer = setTimeout(() => {
      const id = ++reqIdRef.current;
      chatSearchService
        .search({ q, cwd: scope === 'cwd' ? cwd : undefined })
        .then((result) => {
          if (id !== reqIdRef.current) return;
          setHits(result);
          setSearchError(null);
        })
        .catch(() => {
          if (id !== reqIdRef.current) return;
          setHits(null);
          setSearchError('Search failed');
        });
    }, 150);
    return () => clearTimeout(timer);
  }, [query, scope, cwd, searchable]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }
  };

  const stop = (e: React.MouseEvent) => e.stopPropagation();

  const searching = searchable && query.trim() !== '';

  return (
    <div className={styles.overlay} onKeyDown={onKeyDown} onClick={onClose}>
      <ScrollArea className={styles.panel} onClick={stop}>
        <div className={styles.header}>Past sessions</div>
        {searchable && (
          <div className={styles.searchRow}>
            <input
              className={styles.searchInput}
              placeholder="Search messages..."
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              autoFocus
              spellCheck={false}
            />
            <button type="button" className={`${styles.scope}${scope === 'cwd' ? ` ${styles.scopeOn}` : ''}`} onClick={() => setScope('cwd')}>
              Folder
            </button>
            <button type="button" className={`${styles.scope}${scope === 'all' ? ` ${styles.scopeOn}` : ''}`} onClick={() => setScope('all')}>
              All
            </button>
          </div>
        )}
        {searching ? (
          <>
            {searchError && <div className={styles.error}>{searchError}</div>}
            {!searchError && hits === null && <div className={styles.dim}>Searching...</div>}
            {hits?.length === 0 && <div className={styles.dim}>No results</div>}
            {hits?.map((hit) => {
              const Icon = PROVIDER_ICON[hit.provider];
              return (
                <button type="button" key={`${hit.sessionId}:${hit.seq}`} className={styles.item} onClick={() => onOpenHit?.(hit)}>
                  <span className={styles.icon}>
                    <Icon size={14} />
                  </span>
                  <span className={styles.hitBody}>
                    <span className={styles.title}>{hit.title}</span>
                    <span className={styles.snippet}>{snippetParts(hit.snippet)}</span>
                  </span>
                  <span className={styles.meta}>{PROVIDER_LABEL[hit.provider]}</span>
                  <span className={styles.date}>{formatDate(hit.at)}</span>
                </button>
              );
            })}
          </>
        ) : (
          <>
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
          </>
        )}
      </ScrollArea>
    </div>
  );
};

export default HistoryMenu;