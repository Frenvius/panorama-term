import React from 'react';
import { X, ChevronUp, ChevronDown } from 'lucide-react';

import styles from './styles.module.scss';

interface FindBarProps {
  query: string;
  current: number;
  total: number;
  focusKey: number;
  onQuery: (query: string) => void;
  onStep: (delta: number) => void;
  onClose: () => void;
}

const FindBar = ({ query, current, total, focusKey, onQuery, onStep, onClose }: FindBarProps) => {
  const inputRef = React.useRef<HTMLInputElement>(null);

  React.useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.focus({ preventScroll: true });
    el.select();
  }, [focusKey]);

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    e.stopPropagation();
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      onStep(e.shiftKey ? -1 : 1);
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      inputRef.current?.select();
    }
  };

  const counter = (() => {
    if (!query.trim()) return '';
    if (total === 0) return 'No results';
    return `${Math.min(current + 1, total)}/${total}`;
  })();

  return (
    <div className={styles.bar}>
      <input
        ref={inputRef}
        className={styles.input}
        placeholder="Find..."
        value={query}
        onChange={(e) => onQuery(e.target.value)}
        onKeyDown={onKeyDown}
        spellCheck={false}
      />
      <span className={styles.counter}>{counter}</span>
      <button type="button" className={styles.btn} onClick={() => onStep(-1)} tabIndex={-1} title="Previous (Shift+Enter)">
        <ChevronUp size={13} />
      </button>
      <button type="button" className={styles.btn} onClick={() => onStep(1)} tabIndex={-1} title="Next (Enter)">
        <ChevronDown size={13} />
      </button>
      <button type="button" className={styles.btn} onClick={onClose} tabIndex={-1} title="Close (Escape)">
        <X size={13} />
      </button>
    </div>
  );
};

export default FindBar;
