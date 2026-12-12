import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { ChatTileContext } from '../types';

import React from 'react';

import { buildGroupSummary, isCollapsibleToolKind } from '~/usecase/util/chatFormat';
import LogRow from './LogRow';
import HandoffNotice from './HandoffNotice';
import styles from './styles.module.scss';

interface ChatLogProps {
  chat: ChatTileContext;
  onToggleExpand: (rowId: string) => void;
  onSelectRow: (id: string | null) => void;
  scrollToBottomRef: React.MutableRefObject<(() => void) | null>;
}

const TAIL_THRESHOLD = 24;
const STICKY_JUMP_GAP = 8;

type CollapsibleKind = 'file_read' | 'search' | 'web' | 'command';

type DisplayItem =
  | { kind: 'row'; row: ChatLogRow }
  | { kind: 'group'; id: string; rows: ChatLogRow[]; summary: string };

const buildDisplayItems = (rows: ChatLogRow[]): DisplayItem[] => {
  const items: DisplayItem[] = [];
  let groupBuf: ChatLogRow[] = [];

  const flushGroup = () => {
    if (groupBuf.length === 0) return;
    if (groupBuf.length === 1) {
      items.push({ kind: 'group', id: groupBuf[0].id, rows: groupBuf, summary: '' });
    } else {
      const counts: Partial<Record<CollapsibleKind, number>> = {};
      for (const r of groupBuf) {
        if (r.kind === 'tool' && isCollapsibleToolKind(r.toolKind)) {
          const k = r.toolKind as CollapsibleKind;
          counts[k] = (counts[k] ?? 0) + 1;
        }
      }
      items.push({ kind: 'group', id: groupBuf[0].id, rows: groupBuf, summary: buildGroupSummary(counts) });
    }
    groupBuf = [];
  };

  for (const row of rows) {
    if (row.kind === 'reasoning' && !row.text?.trim()) continue;
    if (row.kind === 'tool' && row.status === 'ok' && isCollapsibleToolKind(row.toolKind)) {
      groupBuf.push(row);
    } else {
      flushGroup();
      items.push({ kind: 'row', row });
    }
  }
  flushGroup();
  return items;
};

const ChatLog = ({ chat, onToggleExpand, onSelectRow, scrollToBottomRef }: ChatLogProps) => {
  const { rows, selectedRowId, expandedIds, session } = chat;
  const cwd = session?.cwd ?? '';
  const isRunning = session?.status === 'running';
  const hasHandoff = chat.handoff !== null;

  const scrollRef = React.useRef<HTMLDivElement | null>(null);
  const followRef = React.useRef(true);
  const [atBottom, setAtBottom] = React.useState(true);
  const [stickyPromptId, setStickyPromptId] = React.useState<string | null>(null);
  const [expandedGroupIds, setExpandedGroupIds] = React.useState<Set<string>>(new Set());

  const scrollToBottom = React.useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    followRef.current = true;
    setAtBottom(true);
  }, []);

  React.useEffect(() => {
    scrollToBottomRef.current = scrollToBottom;
  }, [scrollToBottom, scrollToBottomRef]);

  const userRows = React.useMemo(() => rows.filter((row) => row.kind === 'user'), [rows]);

  const updateStickyPrompt = React.useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    let passed: ChatLogRow | null = null;
    for (const row of userRows) {
      const node = el.querySelector<HTMLElement>(`[data-row-id="${row.id}"]`);
      if (!node) continue;
      if (node.offsetTop + node.offsetHeight > el.scrollTop) break;
      passed = row;
    }
    setStickyPromptId(passed?.id ?? null);
  }, [userRows]);

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const bottom = distance <= TAIL_THRESHOLD;
    followRef.current = bottom;
    setAtBottom(bottom);
    updateStickyPrompt();
  };

  const jumpToStickyPrompt = () => {
    const el = scrollRef.current;
    const node = el?.querySelector<HTMLElement>(`[data-row-id="${stickyPromptId}"]`);
    if (!el || !node) return;
    el.scrollTop = node.offsetTop - STICKY_JUMP_GAP;
  };

  React.useEffect(() => {
    const el = scrollRef.current;
    if (!el || !followRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [rows, isRunning, hasHandoff]);

  React.useEffect(() => {
    updateStickyPrompt();
  }, [updateStickyPrompt, expandedIds, expandedGroupIds]);

  const stickyPrompt = userRows.find((row) => row.id === stickyPromptId);

  const toggleGroup = React.useCallback((groupId: string) => {
    setExpandedGroupIds((prev) => {
      const next = new Set(prev);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  }, []);

  const displayItems = React.useMemo(() => buildDisplayItems(rows), [rows]);

  const renderRow = (row: ChatLogRow) => (
    <LogRow
      key={row.id}
      row={row}
      cwd={cwd}
      selected={row.id === selectedRowId}
      expanded={expandedIds.has(row.id)}
      onSelect={() => onSelectRow(row.id)}
      onToggleExpand={() => onToggleExpand(row.id)}
      onCopy={() => chat.copyRow(row)}
      onResolve={chat.resolvePending}
    />
  );

  const renderItem = (item: DisplayItem) => {
    if (item.kind === 'row') return renderRow(item.row);
    const isExpanded = expandedGroupIds.has(item.id);
    if (isExpanded) {
      return (
        <div key={item.id}>
          {item.rows.map(renderRow)}
          <button type="button" className={styles.groupCollapse} onClick={() => toggleGroup(item.id)}>
            collapse
          </button>
        </div>
      );
    }
    if (item.rows.length === 1) {
      const row = item.rows[0];
      return (
        <LogRow
          key={row.id}
          row={row}
          cwd={cwd}
          selected={row.id === selectedRowId}
          expanded={expandedIds.has(row.id)}
          onSelect={() => onSelectRow(row.id)}
          onToggleExpand={() => onToggleExpand(row.id)}
          onCopy={() => chat.copyRow(row)}
          onResolve={chat.resolvePending}
        />
      );
    }
    return (
      <button key={item.id} type="button" className={styles.toolGroup} onClick={() => toggleGroup(item.id)}>
        {item.summary}
      </button>
    );
  };

  return (
    <div ref={scrollRef} className={styles.log} onScroll={onScroll}>
      <div className={styles.stickyAnchor}>
        {!atBottom && stickyPrompt?.kind === 'user' && (
          <button type="button" className={styles.stickyPrompt} onClick={jumpToStickyPrompt} title={stickyPrompt.text}>
            <span className={styles.stickyCaret}>❯</span>
            <span className={styles.stickyText}>{stickyPrompt.text}</span>
          </button>
        )}
      </div>
      {displayItems.map((item) => renderItem(item))}
      {chat.handoff && <HandoffNotice handoff={chat.handoff} />}
      {!atBottom && (
        <button type="button" className={styles.jumpPill} onClick={scrollToBottom}>
          {'↓'} Jump to bottom
        </button>
      )}
    </div>
  );
};

export default ChatLog;
