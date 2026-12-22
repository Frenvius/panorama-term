import type { ChatHistoryEntry, ChatSearchHit } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import ScrollArea from '~/components/commons/ScrollArea';
import { getChatHistory } from '~/adapter/chatSession/chatSession.client';
import { chatSearchService } from '~/usecase/service/chatSearch.service';
import HistoryRow from './HistoryRow';
import styles from './styles.module.scss';

interface HistoryMenuProps {
  cwd: string;
  onClose: () => void;
  onPick: (entry: ChatHistoryEntry) => void;
  onOpenHit: (hit: ChatSearchHit) => void;
}

const fold = (text: string): string => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

const matchesTitle = (title: string, query: string): boolean => {
  const folded = fold(title);
  return fold(query).split(/\s+/).every((word) => folded.includes(word));
};

const HistoryMenu = ({ cwd, onClose, onPick, onOpenHit }: HistoryMenuProps) => {
  const [entries, setEntries] = React.useState<ChatHistoryEntry[] | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [query, setQuery] = React.useState('');
  const [scope, setScope] = React.useState<'cwd' | 'all'>('cwd');
  const [hits, setHits] = React.useState<ChatSearchHit[] | null>(null);
  const [searchError, setSearchError] = React.useState<string | null>(null);
  const reqIdRef = React.useRef(0);

  React.useEffect(() => {
    getChatHistory(cwd)
      .then(setEntries)
      .catch(() => setError('Could not load history'));
  }, [cwd]);

  React.useEffect(() => {
    const q = query.trim();
    if (!q) {
      reqIdRef.current++;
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
  }, [query, scope, cwd]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }
  };

  const stop = (e: React.MouseEvent) => e.stopPropagation();

  const showFolder = () => setScope('cwd');
  const showAll = () => setScope('all');

  const term = query.trim();
  const visible = term ? entries?.filter((entry) => matchesTitle(entry.title, term)) : entries;

  return (
    <div className={styles.overlay} onKeyDown={onKeyDown} onClick={onClose}>
      <div className={styles.panel} onClick={stop}>
        <div className={styles.header}>Past sessions</div>
        <div className={styles.searchRow}>
          <input
            className={styles.searchInput}
            placeholder="Search sessions and messages..."
            aria-label="Search sessions and messages"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            autoFocus
            spellCheck={false}
          />
          {term && (
            <>
              <button type="button" className={`${styles.scope}${scope === 'cwd' ? ` ${styles.scopeOn}` : ''}`} onClick={showFolder}>
                Folder
              </button>
              <button type="button" className={`${styles.scope}${scope === 'all' ? ` ${styles.scopeOn}` : ''}`} onClick={showAll}>
                All
              </button>
            </>
          )}
        </div>
        <ScrollArea className={styles.list}>
          {term && <div className={styles.section}>Sessions</div>}
          {error && <div className={styles.error}>{error}</div>}
          {!error && entries === null && <div className={styles.dim}>Loading...</div>}
          {visible?.length === 0 && <div className={styles.dim}>{term ? 'No matching sessions' : 'No past sessions'}</div>}
          {visible?.map((entry) => (
            <HistoryRow
              key={entry.providerSessionId}
              at={entry.updatedAt}
              title={entry.title}
              provider={entry.provider}
              onClick={() => onPick(entry)}
            />
          ))}
          {term && (
            <>
              <div className={styles.section}>Messages</div>
              {searchError && <div className={styles.error}>{searchError}</div>}
              {!searchError && hits === null && <div className={styles.dim}>Searching...</div>}
              {hits?.length === 0 && <div className={styles.dim}>No matching messages</div>}
              {hits?.map((hit) => (
                <HistoryRow
                  key={`${hit.sessionId}:${hit.seq}`}
                  at={hit.at}
                  title={hit.title}
                  snippet={hit.snippet}
                  provider={hit.provider}
                  onClick={() => onOpenHit(hit)}
                />
              ))}
            </>
          )}
        </ScrollArea>
      </div>
    </div>
  );
};

export default HistoryMenu;
