import React from 'react';

import styles from './styles.module.scss';

interface HighlightProps {
  text: string;
  hits: number[];
}

const Highlight = ({ text, hits }: HighlightProps) => {
  const marked = new Set(hits);
  const parts: React.ReactNode[] = [];
  let start = 0;
  for (let i = 1; i <= text.length; i++) {
    if (i < text.length && marked.has(i) === marked.has(start)) continue;
    const part = text.slice(start, i);
    parts.push(marked.has(start) ? <mark key={start} className={styles.hit}>{part}</mark> : part);
    start = i;
  }
  return <>{parts}</>;
};

export default Highlight;
