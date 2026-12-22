import React from 'react';
import ReactDOM from 'react-dom';
import { LoaderCircle } from 'lucide-react';

import { timeAgo } from '~/usecase/util/agentHistory';
import ScrollArea from '~/components/commons/ScrollArea';
import { agentHistory, agentHistorySearch } from '~/adapter/claude/claude.client';

import type { ConversationEntry, ConversationSearchHit } from '~/domain/interfaces/claude.interface';

import styles from './styles.module.scss';

interface HistoryMenuProps {
  x: number;
  y: number;
  cwd: string;
  agent: string;
  tileId: string;
  onClose: () => void;
  onPick: (id: string) => void;
}

const EDGE = 8;

const highlight = (text: string, query: string): React.ReactNode => {
  if (!query) return text;
  const parts: React.ReactNode[] = [];
  const lower = text.toLowerCase();
  const lq = query.toLowerCase();
  let pos = 0;
  while (pos < text.length) {
    const idx = lower.indexOf(lq, pos);
    if (idx === -1) {
      parts.push(text.slice(pos));
      break;
    }
    if (idx > pos) parts.push(text.slice(pos, idx));
    parts.push(
      <mark key={idx} className={styles.hit}>
        {text.slice(idx, idx + query.length)}
      </mark>
    );
    pos = idx + query.length;
  }
  return <>{parts}</>;
};

const HistoryMenu = ({ x, y, cwd, agent, tileId, onPick, onClose }: HistoryMenuProps) => {
  const rootRef = React.useRef<HTMLDivElement>(null);
  const inputRef = React.useRef<HTMLInputElement>(null);
  const debounceRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const reqRef = React.useRef(0);

  const [pos, setPos] = React.useState({ x, y });
  const [error, setError] = React.useState<string | null>(null);
  const [entries, setEntries] = React.useState<ConversationEntry[] | null>(null);
  const [query, setQuery] = React.useState('');
  const [searching, setSearching] = React.useState(false);
  const [searchHits, setSearchHits] = React.useState<ConversationSearchHit[] | null>(null);
  const [searchError, setSearchError] = React.useState<string | null>(null);

  React.useEffect(() => {
    let live = true;
    agentHistory(agent, cwd, tileId)
      .then((list) => live && setEntries(list))
      .catch((e) => live && setError(String(e)));
    return () => {
      live = false;
    };
  }, [agent, cwd, tileId]);

  React.useEffect(() => {
    inputRef.current?.focus({ preventScroll: true });
    return () => {
      if (debounceRef.current) clearTimeout(debounceRef.current);
    };
  }, []);

  React.useLayoutEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const { width, height } = el.getBoundingClientRect();
    const nx = Math.min(x, window.innerWidth - width - EDGE);
    const ny = Math.min(y, window.innerHeight - height - EDGE);
    setPos({ x: Math.max(EDGE, nx), y: Math.max(EDGE, ny) });
  }, [x, y, entries]);

  React.useEffect(() => {
    const onOutside = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    document.addEventListener('pointerdown', onOutside, true);
    document.addEventListener('keydown', onKey, true);
    return () => {
      document.removeEventListener('pointerdown', onOutside, true);
      document.removeEventListener('keydown', onKey, true);
    };
  }, [onClose]);

  const stop = (e: React.SyntheticEvent) => e.stopPropagation();

  const pick = (id: string) => {
    onPick(id);
    onClose();
  };

  const onQuery = (e: React.ChangeEvent<HTMLInputElement>) => {
    const val = e.target.value;
    setQuery(val);
    setSearchError(null);
    setSearchHits(null);
    reqRef.current += 1;
    if (debounceRef.current) clearTimeout(debounceRef.current);
    if (!val.trim()) {
      setSearchHits(null);
      setSearching(false);
      return;
    }
    setSearching(true);
    debounceRef.current = setTimeout(() => {
      const req = ++reqRef.current;
      agentHistorySearch(agent, cwd, val, tileId)
        .then((hits) => {
          if (req !== reqRef.current) return;
          setSearchHits(hits);
          setSearching(false);
        })
        .catch((err) => {
          if (req !== reqRef.current) return;
          setSearchError(String(err));
          setSearching(false);
        });
    }, 200);
  };

  const trimmed = query.trim();

  const provisional: ConversationSearchHit[] | null =
    trimmed && entries
      ? entries
          .filter((e) => e.title.toLowerCase().includes(trimmed.toLowerCase()))
          .map((e) => ({ ...e, snippet: null }))
      : null;

  const displayList: ConversationSearchHit[] | null = trimmed
    ? searchHits ?? provisional
    : entries
      ? entries.map((e) => ({ ...e, snippet: null }))
      : null;

  const empty = !trimmed && entries?.length === 0;
  const noMatches = !!trimmed && searchHits !== null && searchHits.length === 0;

  return ReactDOM.createPortal(
    <div ref={rootRef} data-ctx-menu className={styles.menu} style={{ top: pos.y, left: pos.x }} onPointerDown={stop} onWheel={stop}>
      <div className={styles.header}>
        <span>Conversations</span>
        {!trimmed && entries && entries.length > 0 && <span className={styles.count}>{entries.length}</span>}
        {trimmed && searchHits && searchHits.length > 0 && <span className={styles.count}>{searchHits.length}</span>}
      </div>
      <div className={styles.searchRow}>
        <input
          ref={inputRef}
          className={styles.searchInput}
          placeholder="Search conversations"
          value={query}
          onChange={onQuery}
          spellCheck={false}
        />
        {searching && <LoaderCircle size={13} strokeWidth={2} className={styles.spin} />}
      </div>
      {!trimmed && !entries && !error && (
        <div className={styles.status}>
          <LoaderCircle size={13} strokeWidth={2} className={styles.spin} />
          Loading
        </div>
      )}
      {!trimmed && error && <div className={styles.status}>{error}</div>}
      {empty && <div className={styles.status}>No conversations in this folder yet</div>}
      {noMatches && <div className={styles.status}>No matches</div>}
      {trimmed && searchError && <div className={styles.status}>{searchError}</div>}
      {displayList && displayList.length > 0 && (
        <ScrollArea className={styles.list}>
          {displayList.map((entry) => (
            <button key={entry.id} className={styles.item} onClick={() => pick(entry.id)} title={entry.title}>
              <div className={styles.itemMain}>
                <span className={styles.title}>{trimmed ? highlight(entry.title, trimmed) : entry.title}</span>
                <span className={styles.when}>{timeAgo(entry.updatedAt)}</span>
              </div>
              {entry.snippet && <span className={styles.snippet}>{highlight(entry.snippet, trimmed)}</span>}
            </button>
          ))}
        </ScrollArea>
      )}
    </div>,
    document.body
  );
};

export default HistoryMenu;
