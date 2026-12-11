import type { ChatTileContext } from '../types';

import React from 'react';

import LogRow from './LogRow';
import styles from './styles.module.scss';

interface ChatLogProps {
  chat: ChatTileContext;
  onToggleExpand: (rowId: string) => void;
  onSelectRow: (id: string | null) => void;
}

const TAIL_THRESHOLD = 24;

const ChatLog = ({ chat, onToggleExpand, onSelectRow }: ChatLogProps) => {
  const { rows, selectedRowId, expandedIds } = chat;
  const scrollRef = React.useRef<HTMLDivElement | null>(null);
  const followRef = React.useRef(true);

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    followRef.current = distance <= TAIL_THRESHOLD;
  };

  React.useEffect(() => {
    const el = scrollRef.current;
    if (!el || !followRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [rows]);

  return (
    <div ref={scrollRef} className={styles.log} onScroll={onScroll}>
      {rows.map((row) => (
        <LogRow
          key={row.id}
          row={row}
          selected={row.id === selectedRowId}
          expanded={expandedIds.has(row.id)}
          onSelect={() => onSelectRow(row.id)}
          onToggleExpand={() => onToggleExpand(row.id)}
          onCopy={() => chat.copyRow(row)}
          onResolve={chat.resolvePending}
        />
      ))}
    </div>
  );
};

export default ChatLog;