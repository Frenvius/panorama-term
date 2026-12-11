import type { ChatAgentSelection, ChatCatalog, ChatProvider } from '~/domain/interfaces/chatSession.interface';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import { getChatCatalog, getChatPrefs, postChatPrefs } from '~/adapter/chatSession/chatSession.client';
import { writeClipboard } from '~/adapter/clipboard/clipboard.client';
import { useChatSession } from '~/usecase/hooks/useChatSession';
import ChatAgentbar from './ChatAgentbar';
import ChatLog from './ChatLog';
import ChatStatus from './ChatStatus';
import { PROVIDER_LABEL, rowCopyText } from './constants';
import type { ChatImageChip, ChatPermissionWireDecision, ChatTileContext, ChatTileProps } from './types';
import styles from './styles.module.scss';

const DEFAULT_SELECTION: ChatAgentSelection = {
  provider: 'claude',
  account: null,
  model: null,
  effort: null,
  permissionMode: 'ask'
};

const defaultAccountFor = (catalog: ChatCatalog | null, provider: ChatProvider): string | null =>
  catalog?.providers.find((p) => p.provider === provider)?.accounts.find((a) => a.isDefault)?.id ?? null;

const ChatTile = ({ tile, active, onActivate, onPatchTile }: ChatTileProps) => {
  const { rows, session, queued, connected, error, runningSince, open, send, interrupt, resolvePermission, close } =
    useChatSession();

  const [catalog, setCatalog] = React.useState<ChatCatalog | null>(null);
  const [favorites, setFavorites] = React.useState<string[]>([]);
  const [selection, setSelection] = React.useState<ChatAgentSelection>(DEFAULT_SELECTION);
  const [images, setImages] = React.useState<ChatImageChip[]>([]);
  const [selectedRowId, setSelectedRowId] = React.useState<string | null>(null);
  const [expandedIds, setExpandedIds] = React.useState<Set<string>>(new Set());
  const [prefsReady, setPrefsReady] = React.useState(false);

  const composerFocusRef = React.useRef<(() => void) | null>(null);
  const openedRef = React.useRef(false);

  React.useEffect(() => {
    getChatCatalog()
      .then(setCatalog)
      .catch(() => undefined);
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
    return close;
  }, []);

  React.useEffect(() => {
    if (!session) return;
    if (session.id !== tile.chatSessionId || session.title !== tile.autoTitle) {
      onPatchTile({ chatSessionId: session.id, autoTitle: session.title });
    }
  }, [session, tile.chatSessionId, tile.autoTitle, onPatchTile]);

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

  const removeImage = React.useCallback((path: string) => {
    setImages((prev) => prev.filter((img) => img.path !== path));
  }, []);

  const addImages = React.useCallback((chips: ChatImageChip[]) => {
    setImages((prev) => [...prev, ...chips.filter((c) => !prev.some((p) => p.path === c.path))]);
  }, []);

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
    if (!row || row.kind !== 'tool') return;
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
    composerFocusRef.current?.();
  }, []);

  const pendingPermissionId = React.useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const row = rows[i];
      if (row.kind === 'permission' && row.decision === null) return row.requestId;
    }
    return null;
  }, [rows]);

  const resolvePending = React.useCallback(
    (decision: ChatPermissionWireDecision) => {
      if (!pendingPermissionId) return;
      resolvePermission(pendingPermissionId, decision);
    },
    [pendingPermissionId, resolvePermission]
  );

  const lastCost = React.useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const row = rows[i];
      if (row.kind === 'turn' && row.costUsd !== null) return row.costUsd;
    }
    return null;
  }, [rows]);

  const sendMessage = React.useCallback(
    (text: string) => {
      send(text, images.map((img) => img.path), selection);
      setImages([]);
    },
    [send, images, selection]
  );

  const onTileKeyDown = (e: React.KeyboardEvent) => {
    const target = e.target as HTMLElement;
    if (target.closest('[data-chat-composer]') || target.tagName === 'INPUT' || target.tagName === 'TEXTAREA') return;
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
    if (key === 'y') {
      e.preventDefault();
      resolvePending('allow');
      return;
    }
    if (key === 'a') {
      e.preventDefault();
      resolvePending('allowForSession');
      return;
    }
    if (key === 'n') {
      e.preventDefault();
      resolvePending('deny');
      return;
    }
    if (key === 'Escape') {
      if (session?.status === 'running') {
        e.preventDefault();
        interrupt();
      }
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

  const providerLabel = PROVIDER_LABEL[selection.provider];
  const handoffLabel =
    session && selection.provider !== session.provider && rows.length > 0
      ? `next message hands off to ${PROVIDER_LABEL[selection.provider]}`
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
    images,
    selectedRowId,
    expandedIds,
    lastCost,
    pendingPermissionId,
    send: sendMessage,
    interrupt,
    resolvePending,
    changeSelection,
    toggleFavorite,
    removeImage,
    addImages,
    selectRow,
    toggleExpandSelected,
    copyRow,
    focusComposer
  };

  return (
    <div className={styles.root} tabIndex={0} onKeyDown={onTileKeyDown} onPointerDown={onPointerDown}>
      <ChatLog chat={context} onToggleExpand={toggleExpand} onSelectRow={setSelectedRowId} />
      <ChatStatus chat={context} accountLabel={accountLabel} handoffLabel={handoffLabel} />
      <ChatAgentbar chat={context} providerLabel={providerLabel} composerFocusRef={composerFocusRef} />
    </div>
  );
};

export default ChatTile;