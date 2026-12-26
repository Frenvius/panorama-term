import type { VirtualItem, Virtualizer } from '@tanstack/react-virtual';
import type { DisplayItem } from './displayItems';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { ChatPermissionMode } from '~/domain/interfaces/chatSession.interface';
import type { ChatFindActions, ChatFindState, ChatPermissionWireDecision, ChatTileContext } from '../types';

import React from 'react';
import { ChevronRight } from 'lucide-react';
import { useVirtualizer } from '@tanstack/react-virtual';

import LogRow from './LogRow';
import styles from './styles.module.scss';
import FindBar from './FindBar';
import ChatRails from './ChatRails';
import HandoffNotice from './HandoffNotice';
import ChatSpinner from '../ChatSpinner';
import RevertChoice from './RevertChoice';
import MessageActions from './MessageActions';
import Collapse from '~/components/commons/Collapse';
import ScrollArea from '~/components/commons/ScrollArea';
import { useTurnAnimation } from '~/usecase/hooks/useTurnAnimation';
import { useChatAppearance } from '~/usecase/util/chatAppearance';
import { buildChatDisplayItems, buildDisplayItems } from './displayItems';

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
const ACTIVE_PROMPT_OFFSET = 48;
const STICKY_PROMPT_SPACE = 32;

// By default a row that grows again above the view while scrolling up is not compensated, which makes the log jump.
const keepViewStill = (item: VirtualItem, _delta: number, { scrollOffset, itemSizeCache }: Virtualizer<HTMLDivElement, HTMLElement>) => {
  const offset = scrollOffset ?? 0;
  return itemSizeCache.has(item.key) ? item.end <= offset : item.start < offset;
};

const fitsViewport = (el: HTMLElement) => el.scrollHeight - el.clientHeight <= TAIL_THRESHOLD;

const ChatLog = ({ chat, find, findActions, focusRowId, onToggleExpand, onSelectRow, scrollToBottomRef }: ChatLogProps) => {
  const { rows, selectedRowId, selectionVisible, expandedIds, session } = chat;
  const cwd = session?.cwd ?? '';
  const hasHandoff = chat.handoff !== null;

  const scrollRef = React.useRef<HTMLDivElement | null>(null);
  const listRef = React.useRef<HTMLDivElement | null>(null);
  const ghostRef = React.useRef<HTMLDivElement | null>(null);
  const followRef = React.useRef(true);
  const releasedRef = React.useRef(false);
  const toggledWorkRef = React.useRef<{ rowId: string; align: 'auto' | 'start' } | null>(null);
  const [atBottom, setAtBottom] = React.useState(true);
  const [stickyPromptId, setStickyPromptId] = React.useState<string | null>(null);
  const [pickedPromptId, setPickedPromptId] = React.useState<string | null>(null);
  const [activePromptId, setActivePromptId] = React.useState<string | null>(null);
  const [expandedGroupIds, setExpandedGroupIds] = React.useState<Set<string>>(new Set());

  const appearance = useChatAppearance();
  const running = session?.status === 'running';
  const displayItems = React.useMemo(
    () => (appearance === 'chat' ? buildChatDisplayItems(rows, running, expandedGroupIds) : buildDisplayItems(rows)),
    [appearance, rows, running, expandedGroupIds]
  );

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
      else if (item.kind === 'group' || (item.kind === 'work' && !item.open)) for (const row of item.rows) index.set(row.id, at);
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

  const itemKeys = React.useMemo(() => displayItems.map((item) => (item.kind === 'row' ? item.row.id : item.id)), [displayItems]);
  const live = displayItems[displayItems.length - 1]?.kind === 'working';
  const sentKey = appearance === 'chat' ? userRowItems[userRowItems.length - 1]?.id ?? null : null;
  const foldCount = displayItems.filter((item) => item.kind === 'work').length + (live ? 0 : 1);

  const openTurns = displayItems.flatMap((item) => (item.kind === 'work' && item.open ? [item.id] : [])).join();

  const getItemKey = React.useCallback(
    (index: number): string | number => itemKeys[index] ?? index,
    [itemKeys]
  );

  const measureItem = React.useCallback((element: HTMLElement) => element.offsetHeight, []);

  const virtualizer = useVirtualizer({
    count: displayItems.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ESTIMATED_ITEM_HEIGHT,
    measureElement: measureItem,
    getItemKey,
    overscan: OVERSCAN,
    scrollPaddingStart: appearance === 'chat' ? LIST_TOP_OFFSET : STICKY_PROMPT_SPACE
  });

  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = keepViewStill;

  const virtualItems = virtualizer.getVirtualItems();

  useTurnAnimation({ live, sentKey, listRef, ghostRef, scrollRef, followRef, foldCount, openTurns, keys: itemKeys });

  const scrollToBottom = React.useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    releasedRef.current = false;
    followRef.current = true;
    setAtBottom(true);
    setPickedPromptId(null);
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
    let reached: string | null = null;
    for (const { id, index } of userRowItems) {
      if (index < firstRendered) {
        passed = id;
        reached = id;
        continue;
      }
      const item = rendered.get(index);
      if (item === undefined) continue;
      if (LIST_TOP_OFFSET + item.end <= scrollTop) passed = id;
      if (LIST_TOP_OFFSET + item.start <= scrollTop + ACTIVE_PROMPT_OFFSET) reached = id;
    }
    const atEnd = el.scrollHeight - scrollTop - el.clientHeight <= TAIL_THRESHOLD;
    setStickyPromptId(passed);
    setActivePromptId(atEnd ? null : reached);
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
    const keepFollowing = () => {
      if (fitsViewport(el)) {
        releasedRef.current = false;
        followRef.current = true;
        setAtBottom(true);
      }
      if (followRef.current) el.scrollTop = el.scrollHeight;
    };
    const observer = new ResizeObserver(keepFollowing);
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
    if ((event.target as Element).closest('[data-chat-rail]')) return;
    setPickedPromptId(null);
    releasedRef.current = event.deltaY < 0 && event.currentTarget.scrollTop > 0;
    updateFollow();
  };

  const allowFollowOnScrollbarDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!(event.target as Element).closest('.os-scrollbar')) return;
    releasedRef.current = false;
    setPickedPromptId(null);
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

  const scrollToPrompt = (promptId: string) => {
    const index = rowItemIndexRef.current.get(promptId);
    if (index === undefined) return;
    virtualizer.scrollToIndex(index, { align: 'start' });
  };

  const openPrompt = (promptId: string) => {
    setPickedPromptId(promptId);
    scrollToPrompt(promptId);
  };

  const jumpToStickyPrompt = () => {
    if (stickyPromptId !== null) openPrompt(stickyPromptId);
  };

  React.useEffect(() => setPickedPromptId(null), [userRowItems.length]);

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
    (rowId: string): boolean => {
      const index = rowItemIndexRef.current.get(rowId);
      if (index === undefined) return true;
      const item = displayItems[index];
      if (item?.kind === 'work') {
        setExpandedGroupIds((prev) => new Set(prev).add(item.id));
        return false;
      }
      const group = item?.kind === 'group' ? item : null;
      if (group !== null) setExpandedGroupIds((prev) => new Set(prev).add(group.id));
      virtualizer.scrollToIndex(index, { align: group === null ? 'center' : 'start' });
      onSelectRow(rowId);
      return true;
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
    if (revealRow(focusRowId)) appliedFocusRef.current = focusRowId;
  }, [focusRowId, revealRow]);

  const appliedFindRef = React.useRef<string | null>(null);
  React.useEffect(() => {
    if (find.currentRowId === null) {
      appliedFindRef.current = null;
      return;
    }
    if (appliedFindRef.current === find.currentRowId) return;
    if (revealRow(find.currentRowId)) appliedFindRef.current = find.currentRowId;
  }, [find.currentRowId, revealRow]);

  const showSticky = appearance !== 'chat' && !atBottom;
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

  const toggleWork = (item: Extract<DisplayItem, { kind: 'work' }>) => {
    toggledWorkRef.current = { rowId: item.rows[0].id, align: item.open ? 'auto' : 'start' };
    followRef.current = false;
    toggleGroup(item.id);
  };

  React.useEffect(() => {
    const toggled = toggledWorkRef.current;
    toggledWorkRef.current = null;
    const index = toggled && rowItemIndexRef.current.get(toggled.rowId);
    if (toggled && index != null) virtualizer.scrollToIndex(index, { align: toggled.align });
  }, [expandedGroupIds, virtualizer]);

  const answerAbove = (index: number) => {
    const item = displayItems[index - 1];
    return displayItems[index]?.kind === 'work' && item?.kind === 'row' && item.row.kind === 'assistant' ? item : null;
  };

  const renderRow = (row: ChatLogRow, sentAt: number | null = null, actionsBelow = false) => {
    const matched = find.matchIds.has(row.id);
    return (
      <LogRow
        key={row.id}
        row={row}
        cwd={cwd}
        appearance={appearance}
        sentAt={sentAt}
        actionsBelow={actionsBelow}
        selected={selectionVisible && row.id === selectedRowId}
        expanded={expandedIds.has(row.id)}
        findQuery={matched ? find.query.trim() : undefined}
        findActive={matched && row.id === find.currentRowId}
        questionAnswer={row.kind === 'question' ? chat.questionAnswers[row.requestId] : undefined}
        onSelect={chat.pickRow}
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
        <Collapse open={isExpanded}>{item.rows.map((row) => renderRow(row))}</Collapse>
      </div>
    );
  };

  const renderWork = (item: Extract<DisplayItem, { kind: 'work' }>, answer: ReturnType<typeof answerAbove>) => (
    <div className={styles.work}>
      <button type="button" aria-expanded={item.open} className={styles.workToggle} onClick={() => toggleWork(item)}>
        {item.label}
        <ChevronRight size={14} className={`${styles.groupChevron}${item.open ? ` ${styles.groupChevronOpen}` : ''}`} />
      </button>
      {answer && <MessageActions sentAt={answer.at ?? null} className={styles.workActions} onCopy={() => chat.copyRow(answer.row)} />}
    </div>
  );

  const renderDisplayItem = (display: DisplayItem, index: number) => {
    if (display.kind === 'group') return renderGroup(display);
    if (display.kind === 'work') return renderWork(display, answerAbove(index));
    if (display.kind === 'working') {
      return (
        <ChatSpinner
          appearance="chat"
          onStop={chat.stopTurn}
          hookWait={chat.hookWait}
          compacting={chat.compacting}
          runningSince={display.startedAt ?? chat.runningSince}
        />
      );
    }
    if (display.row.kind === 'user' && chat.revertRowId === display.row.id) return renderUserRow(display.row);
    return renderRow(display.row, display.at ?? null, answerAbove(index + 1) !== null);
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
        {renderDisplayItem(display, item.index)}
      </div>
    );
  };

  return (
    <div className={appearance === 'chat' ? `${styles.logWrap} ${styles.chatAppearance}` : styles.logWrap}>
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
          {showSticky && stickyPrompt?.kind === 'user' && (
            <button type="button" className={styles.stickyPrompt} onClick={jumpToStickyPrompt} title={stickyPrompt.text}>
              <span className={styles.stickyCaret}>❯</span>
              <span className={styles.stickyText}>{stickyPrompt.text}</span>
            </button>
          )}
          {chat.centered && (
            <ChatRails
              cwd={cwd}
              key={session?.id}
              rows={rows}
              files={chat.files}
              onOpenPrompt={openPrompt}
              onVisibleChange={chat.setRailsVisible}
              sessionId={session?.id ?? null}
              activePromptId={pickedPromptId ?? activePromptId}
            />
          )}
        </div>
        <div ref={listRef} className={hasHandoff ? styles.virtualList : `${styles.virtualList} ${styles.virtualListFill}`} style={{ height: virtualizer.getTotalSize() }}>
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
      <div ref={ghostRef} aria-hidden="true" className={styles.ghosts} />
    </div>
  );
};

export default ChatLog;