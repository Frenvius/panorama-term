import type { ChatMcpServer, ChatPermissionMode, ChatProvider, ChatHistoryEntry, ChatSession, ChatSessionEvent } from '~/domain/interfaces/chatSession.interface';
import type { ChatTilePatch } from '~/domain/interfaces/canvas.interface';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { PromptEditorController } from '~/usecase/hooks/usePromptEditor';

import React from 'react';

import { getSetting } from '~/adapter/settings/settings.client';
import { CHAT_COPY_ON_SELECT_KEY } from '~/usecase/util/constants';
import { writeClipboard } from '~/adapter/clipboard/clipboard.client';
import { watchTileChanges } from '~/adapter/ui/ui.client';
import PromptBar from '~/components/commons/PromptBar';
import { isDraftEmpty } from '~/components/commons/PromptBar/editor';
import { clearNotify, notifyClaude } from '~/components/commons/Notifications/bridge';
import { useChatPromptSource } from '~/usecase/hooks/useChatPromptSource';
import { useChatFiles } from '~/usecase/hooks/useChatFiles';
import { useChatSession } from '~/usecase/hooks/useChatSession';
import { filesDiffStat } from '~/usecase/util/chatOutline';
import { DEFAULT_SELECTION, useChatSelection } from '~/usecase/hooks/useChatSelection';
import { deliverFirstPrompt } from '~/usecase/util/chatFirstPrompt';
import { useTileFocusRequest } from '~/usecase/hooks/useTileFocusRequest';
import { chatNotification } from '~/usecase/util/chatNotify';
import { markTerminalLive } from '~/usecase/util/liveTerminals';
import { chatAgentStatus, setAgentStatus } from '~/usecase/util/agentStatus';
import { reportChatEvent, reportModel } from '~/usecase/util/tileActivity';
import { lastAssistantText, rowSearchText } from '~/usecase/util/chatFormat';
import { getBinding, matchCombo } from '~/usecase/util/keybindings';
import { isTileWatching } from '~/usecase/util/tileWatch';
import ChatLog from './ChatLog';
import ChatQueue from './ChatQueue';
import ChatStatus from './ChatStatus';
import ChatSpinner from './ChatSpinner';
import { useChatWide } from '~/usecase/util/chatWidth';
import { useChatAppearance } from '~/usecase/util/chatAppearance';
import McpChip from './McpChip';
import { PROVIDER_LABEL, rowCopyText } from './constants';
import { OPEN_CHAT_TILE_EVENT } from './types';
import type { ChatFindActions, ChatFindState, ChatHandoff, OpenChatTileRequest, ChatPermissionWireDecision, ChatTileContext, ChatTileProps } from './types';
import styles from './styles.module.scss';

const CLEAR_RESUME: ChatTilePatch = { chatResumeProvider: undefined, chatResumeId: undefined };

const NO_MCP_SERVERS: ChatMcpServer[] = [];

const ChatTile = ({ tile, active, onActivate, onPatchTile, onDiff, controlsRef }: ChatTileProps) => {
  const appearance = useChatAppearance();
  const chatWide = useChatWide(tile.chatWide);
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const activeRef = React.useRef(active);
  activeRef.current = active;
  const tileRef = React.useRef(tile);
  tileRef.current = tile;
  const sessionRef = React.useRef<ChatSession | null>(null);
  const lastAssistantRef = React.useRef('');

  const isWatching = React.useCallback((): boolean => isTileWatching(rootRef.current, activeRef.current), []);

  const notifyTitle = (): string | undefined => {
    const session = sessionRef.current;
    const title = tileRef.current.userTitle || tileRef.current.autoTitle || session?.title;
    if (title) return title;
    return session?.provider ? PROVIDER_LABEL[session.provider] : undefined;
  };

  const onForked = React.useCallback(
    (sessionId: string) => {
      const request: OpenChatTileRequest = { sessionId, cwd: tile.cwd, nearTileId: tile.id };
      window.dispatchEvent(new CustomEvent<OpenChatTileRequest>(OPEN_CHAT_TILE_EVENT, { detail: request }));
    },
    [tile.cwd, tile.id]
  );

  const newChatRef = React.useRef<(sessionId: string) => void>(() => undefined);
  const onNewChat = React.useCallback((sessionId: string) => newChatRef.current(sessionId), []);

  const onChatEvents = React.useCallback(
    (events: ChatSessionEvent[]) => {
      const latest = lastAssistantText(events);
      if (latest) lastAssistantRef.current = latest;
      for (const event of events) reportChatEvent(tile.id, event, () => lastAssistantRef.current);
      for (const event of events) {
        if (isWatching()) return;
        const notification = chatNotification(event, () => lastAssistantRef.current);
        if (notification) notifyClaude(tile.id, notification.kind, notification.text, notifyTitle());
      }
    },
    [isWatching, tile.id]
  );

  const { rows, session, chatState, queued, queue, connected, error, runningSince, compacting, hookWait, restoredPrompt, open, restart, send, steer, queueRemove, queueEdit, queueSteer, interrupt, takeBack, resolvePermission, sendAnswer, revert, sendCompact, sendMcp, authenticateMcp, fork, close, viewingSubagent, viewSubagent, questionAnswers, focusRowId } =
    useChatSession({ onForked, onNewChat, onEvents: onChatEvents });
  sessionRef.current = session;
  const agentStatus = session ? chatAgentStatus(session.status) : undefined;
  React.useEffect(() => {
    if (agentStatus !== undefined) setAgentStatus(tile.id, agentStatus);
  }, [tile.id, agentStatus]);
  const mcpServers = chatState.mcpServers ?? session?.mcp_servers ?? NO_MCP_SERVERS;

  const { catalog, favorites, selection, prefsReady, refreshModels, toggleFavorite, adoptSelection, changeSelection } = useChatSelection({
    cwd: tile.cwd ?? null,
    enabled: connected,
    initial: tile.chatSelection,
    started: Boolean(session?.provider_session_id)
  });
  const [selectedRowId, setSelectedRowId] = React.useState<string | null>(null);
  const [selectionVisible, setSelectionVisible] = React.useState(false);
  const [expandedIds, setExpandedIds] = React.useState<Set<string>>(new Set());
  const [revertRowId, setRevertRowId] = React.useState<string | null>(null);
  const [findOpen, setFindOpen] = React.useState(false);
  const [findQuery, setFindQuery] = React.useState('');
  const [findCurrent, setFindCurrent] = React.useState(0);
  const [findFocusKey, setFindFocusKey] = React.useState(0);

  const controllerRef = React.useRef<PromptEditorController | null>(null);
  const scrollToBottomRef = React.useRef<(() => void) | null>(null);
  const openedRef = React.useRef(false);
  const adoptedSessionRef = React.useRef<string | null>(null);
  const tilePickedRef = React.useRef(tile.chatSelection !== undefined);

  React.useEffect(() => {
    if (openedRef.current) return;
    openedRef.current = true;
    open({
      cwd: tile.cwd ?? '',
      tileId: tile.id,
      sessionId: tile.chatSessionId,
      resume:
        tile.chatResumeProvider && tile.chatResumeId
          ? { provider: tile.chatResumeProvider, providerSessionId: tile.chatResumeId }
          : undefined,
      selection: tile.chatSelection ?? (tile.chatProvider ? { ...DEFAULT_SELECTION, provider: tile.chatProvider } : DEFAULT_SELECTION)
    });
    markTerminalLive(tile.id, true);
    return () => {
      openedRef.current = false;
      markTerminalLive(tile.id, false);
      close();
    };
  }, []);

  React.useEffect(() => {
    if (!session) return;
    const stale = session.id !== tile.chatSessionId || session.title !== tile.autoTitle || session.provider !== tile.chatProvider;
    if (!stale && tile.chatResumeId === undefined) return;
    onPatchTile({ chatSessionId: session.id, autoTitle: session.title, chatProvider: session.provider, ...CLEAR_RESUME });
  }, [session, tile.chatSessionId, tile.autoTitle, tile.chatProvider, tile.chatResumeId, onPatchTile]);

  React.useEffect(() => {
    if (!prefsReady || !session || adoptedSessionRef.current === session.id) return;
    adoptedSessionRef.current = session.id;
    if (session.provider_session_id === null || tilePickedRef.current) return;
    adoptSelection((prev) => {
      const base = session.provider === prev.provider ? prev : { ...prev, account: null, model: null, effort: null };
      return {
        ...base,
        provider: session.provider,
        account: session.account ?? base.account,
        model: session.model ?? base.model,
        effort: session.effort ?? base.effort,
        permissionMode: session.permission_mode ?? base.permissionMode,
        fast: session.fast ?? base.fast
      };
    });
  }, [prefsReady, session]);

  React.useEffect(
    () =>
      watchTileChanges((request) => {
        if (request.t !== 'tile.selection' || request.tileId !== tile.id) return;
        const { provider, model, effort, fast } = request.chatSelection;
        changeSelection({ provider, model, effort, fast });
      }),
    [tile.id, changeSelection]
  );

  React.useEffect(() => {
    if (restoredPrompt === null) return;
    controllerRef.current?.setPromptText(restoredPrompt.text, restoredPrompt.images);
  }, [restoredPrompt]);

  React.useEffect(() => {
    if (selection.model) reportModel(tile.id, selection.model);
  }, [tile.id, selection.model]);

  React.useEffect(() => {
    if (!prefsReady || tileRef.current.chatSelection === selection) return;
    onPatchTile({ chatSelection: selection });
  }, [selection, prefsReady, onPatchTile]);

  const pickRow = React.useCallback((rowId: string) => {
    setSelectedRowId(rowId);
    setSelectionVisible(false);
  }, []);

  const highlightRow = React.useCallback((rowId: string | null) => {
    setSelectedRowId(rowId);
    setSelectionVisible(true);
  }, []);

  const selectRow = React.useCallback(
    (delta: number) => {
      setSelectionVisible(true);
      setSelectedRowId((prev) => {
        if (rows.length === 0) return null;
        const index = prev ? rows.findIndex((r) => r.id === prev) : -1;
        if (index === -1) return delta > 0 ? rows[0].id : rows[rows.length - 1].id;
        const next = Math.min(rows.length - 1, Math.max(0, index + delta));
        return rows[next].id;
      });
    },
    [rows]
  );

  const toggleExpandSelected = React.useCallback(() => {
    if (!selectedRowId) return;
    const row = rows.find((r) => r.id === selectedRowId);
    if (!row) return;
    const expandable = row.kind === 'tool' || (row.kind === 'turn' && row.checkpoint !== null && row.checkpoint.files > 0);
    if (!expandable) return;
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(row.id)) next.delete(row.id);
      else next.add(row.id);
      return next;
    });
  }, [selectedRowId, rows]);

  const toggleExpand = React.useCallback((rowId: string) => {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(rowId)) next.delete(rowId);
      else next.add(rowId);
      return next;
    });
  }, []);

  const [copyNotice, setCopyNotice] = React.useState(0);

  React.useEffect(() => {
    if (!copyNotice) return;
    const timeout = window.setTimeout(() => setCopyNotice(0), 1500);
    return () => window.clearTimeout(timeout);
  }, [copyNotice]);

  const copySelection = React.useCallback(async (text: string) => {
    if (!getSetting(CHAT_COPY_ON_SELECT_KEY, true)) return;
    if (await writeClipboard(text)) setCopyNotice((notice) => notice + 1);
  }, []);

  const copyRow = React.useCallback((row: ChatLogRow) => {
    writeClipboard(rowCopyText(row));
  }, []);

  React.useEffect(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const row = rows[i];
      if (row.kind === 'assistant' && row.text.trim()) {
        lastAssistantRef.current = row.text;
        return;
      }
    }
  }, [rows]);

  const findMatches = React.useMemo(() => {
    const q = findQuery.trim().toLowerCase();
    if (!findOpen || !q) return [];
    const ids: string[] = [];
    for (const row of rows) {
      if (rowSearchText(row).toLowerCase().includes(q)) ids.push(row.id);
    }
    return ids;
  }, [findOpen, findQuery, rows]);

  const findMatchIds = React.useMemo(() => new Set(findMatches), [findMatches]);

  const clampedCurrent = findMatches.length === 0 ? 0 : Math.min(findCurrent, findMatches.length - 1);
  const findCurrentRowId = findMatches[clampedCurrent] ?? null;

  const openFind = React.useCallback(() => {
    setFindOpen(true);
    setFindCurrent(0);
    setFindFocusKey((k) => k + 1);
  }, []);

  const closeFind = React.useCallback(() => {
    setFindOpen(false);
    setFindQuery('');
    setFindCurrent(0);
  }, []);

  const changeFindQuery = React.useCallback((query: string) => {
    setFindQuery(query);
    setFindCurrent(0);
  }, []);

  const stepFind = React.useCallback(
    (delta: number) => {
      if (findMatches.length === 0) return;
      setFindCurrent((prev) => {
        const base = Math.min(prev, findMatches.length - 1);
        return (base + delta + findMatches.length) % findMatches.length;
      });
    },
    [findMatches.length]
  );

  const forkSelected = React.useCallback(() => {
    if (session?.status === 'running' || session?.status === 'awaiting_permission') return;
    const row = rows.find((r) => r.id === selectedRowId);
    if (!row || (row.kind !== 'user' && row.kind !== 'turn')) return;
    fork(row.turn);
  }, [session, rows, selectedRowId, fork]);

  const focusComposer = React.useCallback(() => {
    controllerRef.current?.focus(false);
  }, []);

  useTileFocusRequest(tile.id, active, focusComposer);

  const pendingPermissionRow = React.useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const row = rows[i];
      if (row.kind === 'permission' && row.decision === null) return row;
    }
    return null;
  }, [rows]);

  const pendingPermissionId = pendingPermissionRow?.requestId ?? null;

  const resolvePending = React.useCallback(
    (decision: ChatPermissionWireDecision, mode?: ChatPermissionMode, message?: string) => {
      if (!pendingPermissionId) return;
      resolvePermission(pendingPermissionId, decision, mode, message);
    },
    [pendingPermissionId, resolvePermission]
  );

  const startRevert = React.useCallback(() => {
    if (revertRowId !== null) {
      setRevertRowId(null);
      return;
    }
    if (session?.status === 'running') return;
    const row = rows.find((r) => r.id === selectedRowId);
    if (!row || row.kind !== 'user') return;
    setRevertRowId(row.id);
  }, [revertRowId, session, rows, selectedRowId]);

  const cancelRevert = React.useCallback(() => setRevertRowId(null), []);

  const openRevert = React.useCallback(
    (rowId: string) => {
      if (session?.status === 'running') return;
      pickRow(rowId);
      setRevertRowId((current) => (current === rowId ? null : rowId));
    },
    [session, pickRow]
  );

  const confirmRevert = React.useCallback(
    (turn: number, restore: 'files' | 'conversation' | 'both') => {
      revert(turn, restore);
      setRevertRowId(null);
    },
    [revert]
  );

  const lastCost = React.useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const row = rows[i];
      if (row.kind === 'turn' && row.costUsd !== null) return row.costUsd;
    }
    return null;
  }, [rows]);

  const sendMessage = React.useCallback(
    (text: string, images: string[]) => {
      const ok = send(text, images, selection);
      if (ok) clearNotify(tile.id);
      return ok;
    },
    [send, selection, tile.id]
  );

  React.useEffect(() => {
    if (session && connected) deliverFirstPrompt(tile.id, sendMessage);
  }, [session, connected, tile.id, sendMessage]);

  const compactChat = React.useCallback(() => {
    const ok = sendCompact();
    if (ok) clearNotify(tile.id);
    return ok;
  }, [sendCompact, tile.id]);

  const newChat = React.useCallback(() => {
    onPatchTile({ chatSessionId: undefined, autoTitle: undefined, ...CLEAR_RESUME });
    restart({ cwd: tile.cwd ?? '', selection });
  }, [onPatchTile, restart, tile.cwd, selection]);

  const adoptSession = React.useCallback(
    (sessionId: string) => {
      onPatchTile({ chatSessionId: sessionId, autoTitle: undefined, ...CLEAR_RESUME });
      restart({ cwd: tile.cwd ?? '', selection, sessionId });
    },
    [onPatchTile, restart, tile.cwd, selection]
  );
  newChatRef.current = adoptSession;

  const changeCwd = React.useCallback(
    (cwd: string) => {
      if (cwd === tile.cwd) return;
      onPatchTile({ cwd, chatSessionId: undefined, autoTitle: undefined, ...CLEAR_RESUME });
      restart({ cwd, selection });
    },
    [onPatchTile, restart, tile.cwd, selection]
  );

  const resumeChat = React.useCallback(
    (entry: ChatHistoryEntry) => {
      onPatchTile({ chatSessionId: undefined, autoTitle: undefined, ...CLEAR_RESUME });
      restart({ cwd: tile.cwd ?? '', selection, resume: { provider: entry.provider, providerSessionId: entry.providerSessionId } });
    },
    [onPatchTile, restart, tile.cwd, selection]
  );

  const openSession = React.useCallback(
    (sessionId: string, seq: number) => {
      onPatchTile({ chatSessionId: sessionId, autoTitle: undefined, ...CLEAR_RESUME });
      restart({ cwd: tile.cwd ?? '', selection, sessionId, focusSeq: seq });
    },
    [onPatchTile, restart, tile.cwd, selection]
  );

  React.useEffect(() => {
    if (controlsRef) controlsRef.current = { newChat, changeCwd, resume: resumeChat, openSession };
  }, [controlsRef, newChat, changeCwd, resumeChat, openSession]);

  const onDiffRef = React.useRef(onDiff);
  React.useEffect(() => {
    onDiffRef.current = onDiff;
  }, [onDiff]);

  const files = useChatFiles(session?.id ?? null, rows, session?.cwd ?? '');
  const [railsVisible, setRailsVisible] = React.useState(false);
  const { added, removed } = React.useMemo(() => filesDiffStat(railsVisible ? [] : files), [railsVisible, files]);
  React.useEffect(() => onDiffRef.current?.(added, removed), [added, removed]);

  const stopTurn = () => {
    const draft = controllerRef.current?.getPrompt();
    if ((!draft || isDraftEmpty(draft)) && queue.length === 0) takeBack();
    else interrupt();
  };

  const source = useChatPromptSource({
    tileId: tile.id,
    catalog,
    favorites,
    selection,
    changeSelection,
    toggleFavorite,
    refreshModels,
    session,
    chatState,
    pendingPermissionId,
    lastCost,
    compacting,
    cwd: tile.cwd ?? '',
    send: sendMessage,
    compact: compactChat,
    newChat,
    interrupt: stopTurn,
    viewingSubagent,
    viewSubagent
  });

  const onTileKeyDownCapture = (e: React.KeyboardEvent) => {
    if (session?.status !== 'running') return;
    if ((e.target as HTMLElement).tagName === 'TEXTAREA') return;
    if (!matchCombo(e.nativeEvent, getBinding('chat.steer'))) return;
    const draft = controllerRef.current?.getPrompt();
    if (!draft || isDraftEmpty(draft)) return;
    e.preventDefault();
    e.stopPropagation();
    steer(draft.text.trim(), draft.images);
    controllerRef.current?.setPromptText('');
  };

  const handleTileEscape = (e: React.KeyboardEvent) => {
    if (findOpen) {
      e.preventDefault();
      closeFind();
      return;
    }
    if (revertRowId !== null) {
      e.preventDefault();
      cancelRevert();
      return;
    }
    if (session?.status === 'running') {
      e.preventDefault();
      stopTurn();
    }
  };

  const onTileKeyDown = (e: React.KeyboardEvent) => {
    const target = e.target as HTMLElement;
    if (matchCombo(e.nativeEvent, getBinding('chat.find'))) {
      e.preventDefault();
      openFind();
      return;
    }
    const typing = target.closest('[data-chat-composer]') || target.tagName === 'INPUT' || target.tagName === 'TEXTAREA';
    if (e.key === 'Escape' && !typing) {
      handleTileEscape(e);
      return;
    }
    if (typing || target.tagName === 'BUTTON') return;
    const key = e.key;
    if (key === 'k' || key === 'ArrowUp') {
      e.preventDefault();
      selectRow(-1);
      return;
    }
    if (key === 'j' || key === 'ArrowDown') {
      e.preventDefault();
      selectRow(1);
      return;
    }
    if (key === 'Enter') {
      e.preventDefault();
      toggleExpandSelected();
      return;
    }
    if (key === 'i') {
      e.preventDefault();
      focusComposer();
      return;
    }
    if (matchCombo(e.nativeEvent, getBinding('chat.revert'))) {
      e.preventDefault();
      startRevert();
      return;
    }
    if (matchCombo(e.nativeEvent, getBinding('chat.fork'))) {
      e.preventDefault();
      forkSelected();
      return;
    }
    if (key === 'y') {
      e.preventDefault();
      resolvePending('allow', pendingPermissionRow?.title === 'ExitPlanMode' ? 'accept_edits' : undefined);
      return;
    }
    if (key === 'a') {
      e.preventDefault();
      if (pendingPermissionRow?.title === 'ExitPlanMode') resolvePending('allow', 'ask');
      else resolvePending('allowForSession');
      return;
    }
    if (key === 'n') {
      e.preventDefault();
      resolvePending('deny');
      return;
    }
    if (e.ctrlKey && key === 'End') {
      e.preventDefault();
      scrollToBottomRef.current?.();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && key.toLowerCase() === 'c') {
      const selection = window.getSelection();
      if (selection && !selection.isCollapsed) return;
      const row = rows.find((r) => r.id === selectedRowId);
      if (!row) return;
      e.preventDefault();
      copyRow(row);
    }
  };

  const onPointerDown = () => {
    if (!active) onActivate(tile.id);
  };

  const preventDragDefault = (e: React.DragEvent) => {
    e.preventDefault();
  };

  const modelLabel = (provider: ChatProvider, model: string | null | undefined) => {
    const entry = catalog?.providers.find((p) => p.provider === provider);
    const id = model ?? entry?.defaultModel ?? null;
    if (!id) return PROVIDER_LABEL[provider];
    return entry?.models.find((m) => m.id === id)?.label ?? id;
  };
  const handoff: ChatHandoff | null =
    session && selection.provider !== session.provider && rows.length > 0
      ? {
          to: { provider: selection.provider, model: modelLabel(selection.provider, selection.model) },
          from: { provider: session.provider, model: modelLabel(session.provider, session.model) }
        }
      : null;
  const centered = !chatWide;
  const context: ChatTileContext = {
    centered,
    rows,
    files,
    setRailsVisible,
    session,
    queued,
    connected,
    error,
    runningSince,
    compacting,
    hookWait,
    stopTurn,
    catalog,
    favorites,
    selection,
    handoff,
    selectedRowId,
    selectionVisible,
    expandedIds,
    lastCost,
    pendingPermissionId,
    revertRowId,
    questionAnswers,
    resolvePending,
    sendAnswer,
    revert: confirmRevert,
    startRevert,
    openRevert,
    cancelRevert,
    changeSelection,
    toggleFavorite,
    pickRow,
    selectRow,
    toggleExpandSelected,
    copyRow,
    copySelection,
    focusComposer
  };

  const showSpinner = session?.status === 'running' && appearance === 'detailed';

  const find: ChatFindState = { open: findOpen, query: findQuery, current: clampedCurrent, currentRowId: findCurrentRowId, matchIds: findMatchIds, focusKey: findFocusKey };
  const findActions: ChatFindActions = { onQuery: changeFindQuery, onStep: stepFind, onClose: closeFind };

  return (
    <div
      ref={rootRef}
      className={centered ? `${styles.root} ${styles.centered}` : styles.root}
      data-chat-tile={tile.id}
      tabIndex={0}
      onKeyDown={onTileKeyDown}
      onKeyDownCapture={onTileKeyDownCapture}
      onPointerDown={onPointerDown}
      onDragOver={preventDragDefault}
      onDrop={preventDragDefault}
    >
      <ChatLog
        chat={context}
        find={find}
        findActions={findActions}
        focusRowId={focusRowId}
        onToggleExpand={toggleExpand}
        onSelectRow={highlightRow}
        scrollToBottomRef={scrollToBottomRef}
      />
      <ChatStatus chat={context} />
      <ChatQueue queue={queue} onEdit={queueEdit} onRemove={queueRemove} onSteer={queueSteer} />
      {showSpinner && (
        <div className={styles.activityRow}>
          <ChatSpinner appearance="detailed" runningSince={runningSince} compacting={compacting} hookWait={hookWait} onStop={stopTurn} />
        </div>
      )}
      {copyNotice > 0 && (
        <div className={styles.copyAnchor}>
          <span key={copyNotice} role="status" className={styles.copyNotice}>Copied to clipboard</span>
        </div>
      )}
      <PromptBar
        source={source}
        controllerRef={controllerRef}
        inline
        active={active}
        footerExtra={<McpChip servers={mcpServers} sendMcp={sendMcp} authenticateMcp={authenticateMcp} />}
      />
    </div>
  );
};

export default ChatTile;