import type { ChatAgentSelection, ChatCatalog, ChatPermissionMode, ChatProvider, ChatHistoryEntry } from '~/domain/interfaces/chatSession.interface';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { PromptEditorController } from '~/usecase/hooks/usePromptEditor';

import React from 'react';

import { getChatCatalog, getChatPrefs, postChatPrefs } from '~/adapter/chatSession/chatSession.client';
import { writeClipboard } from '~/adapter/clipboard/clipboard.client';
import PromptBar from '~/components/commons/PromptBar';
import { isDraftEmpty } from '~/components/commons/PromptBar/editor';
import { IMAGE_MARKER_RE, useChatPromptSource } from '~/usecase/hooks/useChatPromptSource';
import { useChatSession } from '~/usecase/hooks/useChatSession';
import { chatDiffStat } from '~/usecase/util/chatFormat';
import { getBinding, matchCombo } from '~/usecase/util/keybindings';
import ChatLog from './ChatLog';
import ChatQueue from './ChatQueue';
import ChatStatus from './ChatStatus';
import ChatSpinner from './ChatSpinner';
import { PROVIDER_LABEL, rowCopyText } from './constants';
import type { ChatHandoff, ChatPermissionWireDecision, ChatTileContext, ChatTileProps } from './types';
import styles from './styles.module.scss';

const DEFAULT_SELECTION: ChatAgentSelection = {
  provider: 'claude',
  account: null,
  model: null,
  effort: null,
  permissionMode: 'auto'
};

const defaultAccountFor = (catalog: ChatCatalog | null, provider: ChatProvider): string | null =>
  catalog?.providers.find((p) => p.provider === provider)?.accounts.find((a) => a.isDefault)?.id ?? null;

const ChatTile = ({ tile, active, onActivate, onPatchTile, onDiff, controlsRef }: ChatTileProps) => {
  const { rows, session, chatState, queued, queue, connected, error, runningSince, restoredPrompt, open, restart, send, steer, queueRemove, queueEdit, queueSteer, interrupt, resolvePermission, sendAnswer, revert, sendCompact, close, viewingSubagent, viewSubagent, questionAnswers } =
    useChatSession();

  const [catalog, setCatalog] = React.useState<ChatCatalog | null>(null);
  const [favorites, setFavorites] = React.useState<string[]>([]);
  const [selection, setSelection] = React.useState<ChatAgentSelection>(DEFAULT_SELECTION);
  const [selectedRowId, setSelectedRowId] = React.useState<string | null>(null);
  const [expandedIds, setExpandedIds] = React.useState<Set<string>>(new Set());
  const [prefsReady, setPrefsReady] = React.useState(false);
  const [revertRowId, setRevertRowId] = React.useState<string | null>(null);

  const controllerRef = React.useRef<PromptEditorController | null>(null);
  const scrollToBottomRef = React.useRef<(() => void) | null>(null);
  const openedRef = React.useRef(false);

  React.useEffect(() => {
    if (!connected) return;
    getChatCatalog()
      .then(setCatalog)
      .catch(() => undefined);
  }, [connected]);

  React.useEffect(() => {
    getChatPrefs()
      .then((prefs) => {
        setFavorites(prefs.favorites);
        if (prefs.lastSelection) setSelection((prev) => ({ ...prev, ...prefs.lastSelection }));
        setPrefsReady(true);
      })
      .catch(() => undefined);
  }, []);

  React.useEffect(() => {
    if (openedRef.current) return;
    openedRef.current = true;
    open({
      cwd: tile.cwd ?? '',
      sessionId: tile.chatSessionId,
      resume:
        tile.chatResumeProvider && tile.chatResumeId
          ? { provider: tile.chatResumeProvider, providerSessionId: tile.chatResumeId }
          : undefined,
      selection: DEFAULT_SELECTION
    });
    return () => {
      openedRef.current = false;
      close();
    };
  }, []);

  React.useEffect(() => {
    if (!session) return;
    if (session.id !== tile.chatSessionId || session.title !== tile.autoTitle || session.provider !== tile.chatProvider) {
      onPatchTile({ chatSessionId: session.id, autoTitle: session.title, chatProvider: session.provider });
    }
  }, [session, tile.chatSessionId, tile.autoTitle, tile.chatProvider, onPatchTile]);

  React.useEffect(() => {
    if (restoredPrompt === null) return;
    controllerRef.current?.setPromptText(restoredPrompt.text);
  }, [restoredPrompt]);

  const changeSelection = React.useCallback((patch: Partial<ChatAgentSelection>) => {
    setSelection((prev) => {
      const next = { ...prev, ...patch };
      if (patch.provider && patch.provider !== prev.provider) {
        next.account = defaultAccountFor(catalog, patch.provider);
        if (patch.model === undefined) next.model = null;
        if (patch.effort === undefined) next.effort = null;
      }
      return next;
    });
  }, [catalog]);

  const persistPrefs = React.useCallback(
    (nextFavorites: string[], nextSelection: ChatAgentSelection) => {
      postChatPrefs({ favorites: nextFavorites, lastSelection: nextSelection }).catch(() => undefined);
    },
    []
  );

  React.useEffect(() => {
    if (!prefsReady) return;
    persistPrefs(favorites, selection);
  }, [favorites, selection, persistPrefs, prefsReady]);

  const toggleFavorite = React.useCallback(
    (key: string) => {
      setFavorites((prev) => {
        const next = prev.includes(key) ? prev.filter((f) => f !== key) : [...prev, key];
        persistPrefs(next, selection);
        return next;
      });
    },
    [persistPrefs, selection]
  );

  const selectRow = React.useCallback(
    (delta: number) => {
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

  const copyRow = React.useCallback((row: ChatLogRow) => {
    writeClipboard(rowCopyText(row));
  }, []);

  const focusComposer = React.useCallback(() => {
    controllerRef.current?.focus(false);
  }, []);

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
    (text: string, images: string[]) => send(text, images, selection),
    [send, selection]
  );

  const newChat = React.useCallback(() => {
    onPatchTile({ chatSessionId: undefined, autoTitle: undefined });
    restart({ cwd: tile.cwd ?? '', selection });
  }, [onPatchTile, restart, tile.cwd, selection]);

  const resumeChat = React.useCallback(
    (entry: ChatHistoryEntry) => {
      onPatchTile({ chatSessionId: undefined, autoTitle: undefined });
      restart({ cwd: tile.cwd ?? '', selection, resume: { provider: entry.provider, providerSessionId: entry.providerSessionId } });
    },
    [onPatchTile, restart, tile.cwd, selection]
  );

  React.useEffect(() => {
    if (controlsRef) controlsRef.current = { newChat, resume: resumeChat };
  }, [controlsRef, newChat, resumeChat]);

  const onDiffRef = React.useRef(onDiff);
  React.useEffect(() => {
    onDiffRef.current = onDiff;
  }, [onDiff]);

  const { added, removed } = React.useMemo(() => chatDiffStat(rows), [rows]);
  React.useEffect(() => onDiffRef.current?.(added, removed), [added, removed]);

  const source = useChatPromptSource({
    tileId: tile.id,
    catalog,
    favorites,
    selection,
    changeSelection,
    toggleFavorite,
    session,
    chatState,
    pendingPermissionId,
    lastCost,
    cwd: tile.cwd ?? '',
    send: sendMessage,
    compact: sendCompact,
    newChat,
    interrupt,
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
    steer(draft.text.replace(IMAGE_MARKER_RE, '').trim(), draft.images);
    controllerRef.current?.setPromptText('');
  };

  const onTileKeyDown = (e: React.KeyboardEvent) => {
    const target = e.target as HTMLElement;
    if (target.closest('[data-chat-composer]') || target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'BUTTON') return;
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
    if (key === 'Escape') {
      if (revertRowId !== null) {
        e.preventDefault();
        cancelRevert();
        return;
      }
      if (session?.status === 'running') {
        e.preventDefault();
        interrupt();
      }
      return;
    }
    if (e.ctrlKey && key === 'End') {
      e.preventDefault();
      scrollToBottomRef.current?.();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && key.toLowerCase() === 'c') {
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
  const accountLabel =
    selection.account !== null && selection.account !== undefined
      ? catalog?.providers
          .find((p) => p.provider === selection.provider)
          ?.accounts.find((a) => a.id === selection.account)?.label ?? selection.account
      : null;

  const context: ChatTileContext = {
    rows,
    session,
    queued,
    connected,
    error,
    runningSince,
    catalog,
    favorites,
    selection,
    handoff,
    selectedRowId,
    expandedIds,
    lastCost,
    pendingPermissionId,
    revertRowId,
    questionAnswers,
    resolvePending,
    sendAnswer,
    revert: confirmRevert,
    startRevert,
    cancelRevert,
    changeSelection,
    toggleFavorite,
    selectRow,
    toggleExpandSelected,
    copyRow,
    focusComposer
  };

  return (
    <div
      className={styles.root}
      data-chat-tile={tile.id}
      tabIndex={0}
      onKeyDown={onTileKeyDown}
      onKeyDownCapture={onTileKeyDownCapture}
      onPointerDown={onPointerDown}
      onDragOver={preventDragDefault}
      onDrop={preventDragDefault}
    >
      <ChatLog chat={context} onToggleExpand={toggleExpand} onSelectRow={setSelectedRowId} scrollToBottomRef={scrollToBottomRef} />
      <ChatStatus chat={context} accountLabel={accountLabel} />
      {session?.status === 'running' && <ChatSpinner runningSince={runningSince} />}
      <ChatQueue queue={queue} onEdit={queueEdit} onRemove={queueRemove} onSteer={queueSteer} />
      <PromptBar source={source} controllerRef={controllerRef} inline active={active} />
    </div>
  );
};

export default ChatTile;