import type { VirtualItem } from '@tanstack/react-virtual';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { ChatPermissionMode } from '~/domain/interfaces/chatSession.interface';
import type { ChatFindActions, ChatFindState, ChatPermissionWireDecision, ChatTileContext } from '../types';

import React from 'react';
import { ChevronRight } from 'lucide-react';
import { useVirtualizer } from '@tanstack/react-virtual';

import LogRow from './LogRow';
import styles from './styles.module.scss';
import FindBar from './FindBar';
import HandoffNotice from './HandoffNotice';
import RevertChoice from './RevertChoice';
import ScrollArea from '~/components/commons/ScrollArea';
import { buildGroupSummary, isCollapsibleToolKind } from '~/usecase/util/chatFormat';

interface ChatLogProps {
  chat: ChatTileContext;
  find: ChatFindState;
  findActions: ChatFindActions;
  focusRowId: string | null;
  onToggleExpand: (rowId: string) => void;
  onSelectRow: (id: string | null) => void;
  scrollToBottomRef: React.MutableRefObject<(() => void) | null>;
}

const TAIL_THRESHOLD = 24;
const OVERSCAN = 8;
const ESTIMATED_ITEM_HEIGHT = 40;
const LIST_TOP_OFFSET = 8;

type DisplayItem =
  | { kind: 'row'; row: ChatLogRow }
  | { kind: 'group'; id: string; rows: ChatLogRow[]; summary: string; active: boolean; failed: number };

const fitsViewport = (el: HTMLElement) => el.scrollHeight - el.clientHeight <= TAIL_THRESHOLD;

const isGroupMember = (row: ChatLogRow) =>
  (row.kind === 'tool' && isCollapsibleToolKind(row.toolKind)) ||
  (row.kind === 'permission' && row.decision !== null) ||
  row.kind === 'reasoning';

const buildDisplayItems = (rows: ChatLogRow[]): DisplayItem[] => {
  const items: DisplayItem[] = [];
  let groupBuf: ChatLogRow[] = [];

  const flushGroup = () => {
    const tools = groupBuf.flatMap((row) => (row.kind === 'tool' ? [row] : []));
    if (tools.length === 0) {
      for (const row of groupBuf) items.push({ kind: 'row', row });
    } else {
      const active = tools.some((tool) => tool.status === 'running');
      items.push({
        active,
        kind: 'group',
        rows: groupBuf,
        id: groupBuf[0].id,
        failed: tools.filter((tool) => tool.status === 'error').length,
        summary: buildGroupSummary(tools.map((tool) => tool.toolKind), active)
      });
    }
    groupBuf = [];
  };

  for (const row of rows) {
    if (row.kind === 'reasoning' && !row.text?.trim()) continue;
    if (isGroupMember(row)) {
      groupBuf.push(row);
    } else {
      flushGroup();
      items.push({ kind: 'row', row });
    }
  }
  flushGroup();
  return items;
};

const ChatLog = ({ chat, find, findActions, focusRowId, onToggleExpand, onSelectRow, scrollToBottomRef }: ChatLogProps) => {
  const { rows, selectedRowId, expandedIds, session } = chat;
  const cwd = session?.cwd ?? '';
  const hasHandoff = chat.handoff !== null;

  const scrollRef = React.useRef<HTMLDivElement | null>(null);
  const listRef = React.useRef<HTMLDivElement | null>(null);
  const followRef = React.useRef(true);
  const releasedRef = React.useRef(false);
  const [atBottom, setAtBottom] = React.useState(true);
  const [stickyPromptId, setStickyPromptId] = React.useState<string | null>(null);
  const [expandedGroupIds, setExpandedGroupIds] = React.useState<Set<string>>(new Set());

  const displayItems = React.useMemo(() => buildDisplayItems(rows), [rows]);

  const userRowItems = React.useMemo(() => {
    const items: { id: string; index: number }[] = [];
    displayItems.forEach((item, index) => {
      if (item.kind === 'row' && item.row.kind === 'user') items.push({ id: item.row.id, index });
    });
    return items;
  }, [displayItems]);

  const rowItemIndex = React.useMemo(() => {
    const index = new Map<string, number>();
    displayItems.forEach((item, at) => {
      if (item.kind === 'row') index.set(item.row.id, at);
      else for (const row of item.rows) index.set(row.id, at);
    });
    return index;
  }, [displayItems]);

  const rowItemIndexRef = React.useRef(rowItemIndex);
  React.useEffect(() => {
    rowItemIndexRef.current = rowItemIndex;
  }, [rowItemIndex]);

  const resolvePendingRef = React.useRef(chat.resolvePending);
  React.useEffect(() => {
    resolvePendingRef.current = chat.resolvePending;
  }, [chat.resolvePending]);

  const resolvePermission = React.useCallback(
    (decision: ChatPermissionWireDecision, mode?: ChatPermissionMode, message?: string) =>
      resolvePendingRef.current(decision, mode, message),
    []
  );

  const getItemKey = React.useCallback(
    (index: number): string | number => {
      const item = displayItems[index];
      if (item === undefined) return index;
      if (item.kind === 'row') return item.row.id;
      return item.id;
    },
    [displayItems]
  );

  const measureItem = React.useCallback((element: HTMLElement) => element.offsetHeight, []);

  const virtualizer = useVirtualizer({
    count: displayItems.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ESTIMATED_ITEM_HEIGHT,
    measureElement: measureItem,
    getItemKey,
    overscan: OVERSCAN
  });

  const virtualItems = virtualizer.getVirtualItems();

  const scrollToBottom = React.useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    releasedRef.current = false;
    followRef.current = true;
    setAtBottom(true);
  }, []);

  React.useEffect(() => {
    scrollToBottomRef.current = scrollToBottom;
  }, [scrollToBottom, scrollToBottomRef]);

  const updateStickyPrompt = React.useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const scrollTop = el.scrollTop;
    const firstRendered = virtualItems.length > 0 ? virtualItems[0].index : 0;
    const rendered = new Map(virtualItems.map((item): [number, VirtualItem] => [item.index, item]));
    let passed: string | null = null;
    for (const { id, index } of userRowItems) {
      if (index < firstRendered) {
        passed = id;
        continue;
      }
      const item = rendered.get(index);
      if (item !== undefined && LIST_TOP_OFFSET + item.end <= scrollTop) passed = id;
    }
    setStickyPromptId(passed);
  }, [userRowItems, virtualItems]);

  const updateFollow = () => {
    const el = scrollRef.current;
    if (!el) return;
    if (fitsViewport(el)) releasedRef.current = false;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const follow = !releasedRef.current && distance <= TAIL_THRESHOLD;
    followRef.current = follow;
    setAtBottom(follow);
  };

  React.useEffect(() => {
    const el = scrollRef.current;
    const list = listRef.current;
    if (!el || !list) return;
    const resumeFollowWhenFits = () => {
      if (!fitsViewport(el)) return;
      releasedRef.current = false;
      followRef.current = true;
      setAtBottom(true);
    };
    const observer = new ResizeObserver(resumeFollowWhenFits);
    observer.observe(el);
    observer.observe(list);
    return () => observer.disconnect();
  }, []);

  const onScroll = () => {
    updateFollow();
    updateStickyPrompt();
  };

  const applyWheelIntent = (event: React.WheelEvent<HTMLDivElement>) => {
    if (event.deltaY === 0 || event.ctrlKey || event.shiftKey) return;
    releasedRef.current = event.deltaY < 0 && event.currentTarget.scrollTop > 0;
    updateFollow();
  };

  const allowFollowOnScrollbarDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if ((event.target as Element).closest('.os-scrollbar')) releasedRef.current = false;
  };

  const copyMouseSelection = (event: React.MouseEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed) return;
    const log = event.currentTarget;
    if (!log.contains(selection.anchorNode) || !log.contains(selection.focusNode)) return;
    const text = selection.toString();
    if (text) chat.copySelection(text);
  };

  const jumpToStickyPrompt = () => {
    if (stickyPromptId === null) return;
    const index = rowItemIndexRef.current.get(stickyPromptId);
    if (index === undefined) return;
    virtualizer.scrollToIndex(index, { align: 'start' });
  };

  React.useEffect(() => {
    if (!followRef.current) return;
    const el = scrollRef.current;
    if (!el) return;
    if (displayItems.length === 0) {
      el.scrollTop = 0;
      return;
    }
    virtualizer.scrollToIndex(displayItems.length - 1, { align: 'end' });
  }, [displayItems.length, virtualItems, hasHandoff, virtualizer]);

  React.useEffect(() => {
    updateStickyPrompt();
  }, [updateStickyPrompt, expandedIds, expandedGroupIds]);

  React.useEffect(() => {
    if (selectedRowId === null) return;
    const index = rowItemIndexRef.current.get(selectedRowId);
    if (index === undefined) return;
    virtualizer.scrollToIndex(index, { align: 'auto' });
  }, [selectedRowId, virtualizer]);

  const revealRow = React.useCallback(
    (rowId: string) => {
      const index = rowItemIndexRef.current.get(rowId);
      if (index === undefined) return;
      const item = displayItems[index];
      const group = item && item.kind === 'group' ? item : null;
      if (group !== null) setExpandedGroupIds((prev) => new Set(prev).add(group.id));
      virtualizer.scrollToIndex(index, { align: group === null ? 'center' : 'start' });
      onSelectRow(rowId);
    },
    [displayItems, virtualizer, onSelectRow]
  );

  const appliedFocusRef = React.useRef<string | null>(null);
  React.useEffect(() => {
    if (focusRowId === null) {
      appliedFocusRef.current = null;
      return;
    }
    if (appliedFocusRef.current === focusRowId) return;
    appliedFocusRef.current = focusRowId;
    revealRow(focusRowId);
  }, [focusRowId, revealRow]);

  const appliedFindRef = React.useRef<string | null>(null);
  React.useEffect(() => {
    if (find.currentRowId === null) {
      appliedFindRef.current = null;
      return;
    }
    if (appliedFindRef.current === find.currentRowId) return;
    appliedFindRef.current = find.currentRowId;
    revealRow(find.currentRowId);
  }, [find.currentRowId, revealRow]);

  const stickyPrompt = stickyPromptId === null ? null : rows.find((row) => row.id === stickyPromptId) ?? null;

  const rollback = session ? chat.catalog?.providers.find((p) => p.provider === session.provider)?.conversationRollback : undefined;
  const conversationSupported = rollback !== 'unsupported';
  const canRewind = session !== null && session.status !== 'running';

  const toggleGroup = React.useCallback((groupId: string) => {
    setExpandedGroupIds((prev) => {
      const next = new Set(prev);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  }, []);

  const renderRow = (row: ChatLogRow) => {
    const matched = find.matchIds.has(row.id);
    return (
      <LogRow
        key={row.id}
        row={row}
        cwd={cwd}
        selected={row.id === selectedRowId}
        expanded={expandedIds.has(row.id)}
        findQuery={matched ? find.query.trim() : undefined}
        findActive={matched && row.id === find.currentRowId}
        questionAnswer={row.kind === 'question' ? chat.questionAnswers[row.requestId] : undefined}
        onSelect={onSelectRow}
        onToggleExpand={onToggleExpand}
        onCopy={chat.copyRow}
        onRewind={canRewind ? chat.openRevert : undefined}
        onResolve={resolvePermission}
        onAnswer={chat.sendAnswer}
      />
    );
  };

  const renderGroup = (item: Extract<DisplayItem, { kind: 'group' }>) => {
    const isExpanded = expandedGroupIds.has(item.id);
    return (
      <div>
        <button
          type="button"
          aria-expanded={isExpanded}
          className={`${styles.toolGroup}${item.active ? ` ${styles.toolGroupActive}` : ''}`}
          onClick={() => toggleGroup(item.id)}
        >
          {item.summary}
          {item.failed > 0 && <span className={styles.toolGroupFailed}> ({item.failed} failed)</span>}
          <ChevronRight size={12} className={`${styles.groupChevron}${isExpanded ? ` ${styles.groupChevronOpen}` : ''}`} />
        </button>
        {isExpanded && item.rows.map(renderRow)}
      </div>
    );
  };

  const renderUserRow = (row: Extract<ChatLogRow, { kind: 'user' }>) => (
    <div>
      {renderRow(row)}
      <RevertChoice
        turn={row.turn}
        conversationSupported={conversationSupported}
        onConfirm={(restore) => chat.revert(row.turn, restore)}
        onCancel={chat.cancelRevert}
      />
    </div>
  );

  const renderVirtualItem = (item: VirtualItem) => {
    const display = displayItems[item.index];
    if (!display) return null;
    return (
      <div
        key={item.key}
        ref={virtualizer.measureElement}
        data-index={item.index}
        className={styles.virtualItem}
        style={{ transform: `translateY(${item.start}px)` }}
      >
        {display.kind === 'row' ? (
          display.row.kind === 'user' && chat.revertRowId === display.row.id ? renderUserRow(display.row) : renderRow(display.row)
        ) : (
          renderGroup(display)
        )}
      </div>
    );
  };

  return (
    <div className={styles.logWrap}>
      {find.open && (
        <FindBar
          query={find.query}
          current={find.current}
          total={find.matchIds.size}
          focusKey={find.focusKey}
          onQuery={findActions.onQuery}
          onStep={findActions.onStep}
          onClose={findActions.onClose}
        />
      )}
      <ScrollArea
        ref={scrollRef}
        className={styles.log}
        onScroll={onScroll}
        onWheel={applyWheelIntent}
        onMouseUp={copyMouseSelection}
        onPointerDown={allowFollowOnScrollbarDrag}
      >
        <div className={styles.stickyAnchor}>
          {!atBottom && stickyPrompt?.kind === 'user' && (
            <button type="button" className={styles.stickyPrompt} onClick={jumpToStickyPrompt} title={stickyPrompt.text}>
              <span className={styles.stickyCaret}>❯</span>
              <span className={styles.stickyText}>{stickyPrompt.text}</span>
            </button>
          )}
        </div>
        <div ref={listRef} className={styles.virtualList} style={{ height: virtualizer.getTotalSize() }}>
          {virtualItems.map(renderVirtualItem)}
        </div>
        {chat.handoff && <HandoffNotice handoff={chat.handoff} />}
        {!atBottom && (
          <div className={styles.jumpAnchor}>
            <button type="button" className={styles.jumpPill} onClick={scrollToBottom}>
              {'↓'} Jump to bottom
            </button>
          </div>
        )}
      </ScrollArea>
    </div>
  );
};

export default ChatLog;