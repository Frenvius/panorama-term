import type {
  ChatAgentSelection,
  ChatMcpAction,
  ChatPermissionMode,
  ChatProvider,
  ChatQueuedPrompt,
  ChatSession,
  ChatSessionEvent,
  ChatWireEvent
} from '~/domain/interfaces/chatSession.interface';
import type { ChatLogRow, ChatStateFold, HookWait, TurnStamp } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import { openUrl } from '~/adapter/shell/shell.client';
import { openChatSessionConnection, sendChatFrame } from '~/adapter/chatSession/chatSession.client';
import { appendChatEvent, createChatRowsBuilder, focusRowIdForSeq, foldChatState, nextHookWait, pushTurnStamp, subagentEvents } from '~/usecase/converter/chatSession.converter';

export interface ChatOpenParams {
  sessionId?: string;
  cwd: string;
  tileId?: string;
  selection?: ChatAgentSelection;
  resume?: { provider: ChatProvider; providerSessionId: string };
  focusSeq?: number;
}

export interface ChatSessionCallbacks {
  onNewChat?: (sessionId: string) => void;
  onForked?: (sessionId: string) => void;
  onEvents?: (events: ChatSessionEvent[]) => void;
}

export type ChatQuestionAnswers = Record<string, Record<string, string[]>>;

export interface UseChatSessionResult {
  session: ChatSession | null;
  rows: ChatLogRow[];
  chatState: ChatStateFold;
  queued: number;
  queue: ChatQueuedPrompt[];
  connected: boolean;
  error: string | null;
  runningSince: number | null;
  compacting: boolean;
  hookWait: HookWait | null;
  restoredPrompt: { text: string; images: string[] } | null;
  questionAnswers: ChatQuestionAnswers;
  open: (params: ChatOpenParams) => void;
  restart: (params: ChatOpenParams) => void;
  send: (text: string, images: string[], selection: ChatAgentSelection) => boolean;
  steer: (text: string, images: string[]) => boolean;
  queueRemove: (id: string) => boolean;
  queueEdit: (id: string, text: string) => boolean;
  queueSteer: (id: string) => boolean;
  interrupt: () => void;
  takeBack: () => void;
  resolvePermission: (requestId: string, decision: 'allow' | 'allowForSession' | 'deny', mode?: ChatPermissionMode, message?: string) => void;
  sendAnswer: (requestId: string, answers: Record<string, string[]>) => void;
  revert: (turn: number, restore: 'files' | 'conversation' | 'both') => void;
  sendCompact: () => boolean;
  sendMcp: (action: ChatMcpAction) => boolean;
  authenticateMcp: (server: string) => void;
  fork: (turn: number) => void;
  stop: () => void;
  close: () => void;
  viewingSubagent: string;
  viewSubagent: (id: string) => void;
  focusRowId: string | null;
}

const MAX_RECONNECT_DELAY = 15000;

const deriveStamps = (wires: ChatWireEvent[], base: TurnStamp[]): TurnStamp[] => {
  let stamps = base;
  for (const wire of wires) {
    const at = wire.at ?? null;
    if (wire.event.type === 'turn_started') stamps = pushTurnStamp(stamps, { startedAt: at, completedAt: null, open: true });
    if (wire.event.type === 'turn_completed' || wire.event.type === 'turn_interrupted') {
      stamps = pushTurnStamp(stamps, { startedAt: null, completedAt: at });
    }
  }
  return stamps;
};

const deriveCompacting = (wires: ChatWireEvent[]): boolean => {
  let compacting = false;
  for (const wire of wires) {
    const t = wire.event.type;
    if (t === 'compaction_started') compacting = true;
    if (t === 'compacted' || t === 'turn_completed' || t === 'turn_interrupted' || t === 'exited') compacting = false;
  }
  return compacting;
};

export const useChatSession = (callbacks?: ChatSessionCallbacks): UseChatSessionResult => {
  const [session, setSession] = React.useState<ChatSession | null>(null);
  const [events, setEvents] = React.useState<ChatSessionEvent[]>([]);
  const [stamps, setStamps] = React.useState<TurnStamp[]>([]);
  const [queued, setQueued] = React.useState(0);
  const [queue, setQueue] = React.useState<ChatQueuedPrompt[]>([]);
  const [connected, setConnected] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const [runningSince, setRunningSince] = React.useState<number | null>(null);
  const [compacting, setCompacting] = React.useState(false);
  const [hookWait, setHookWait] = React.useState<HookWait | null>(null);
  const [restoredPrompt, setRestoredPrompt] = React.useState<{ text: string; images: string[] } | null>(null);
  const [questionAnswers, setQuestionAnswers] = React.useState<ChatQuestionAnswers>({});
  const [focusRowId, setFocusRowId] = React.useState<string | null>(null);

  const callbacksRef = React.useRef(callbacks);
  callbacksRef.current = callbacks;
  const wsRef = React.useRef<WebSocket | null>(null);
  const paramsRef = React.useRef<ChatOpenParams | null>(null);
  const sessionIdRef = React.useRef<string | null>(null);
  const attemptRef = React.useRef(0);
  const timerRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const closedRef = React.useRef(true);
  const mountedRef = React.useRef(true);
  const stampsRef = React.useRef<TurnStamp[]>([]);
  const turnStartTimeRef = React.useRef<number | null>(null);
  const lastSeqRef = React.useRef(0);
  const seenSeqsRef = React.useRef(new Set<number>());
  const pendingRef = React.useRef<ChatSessionEvent[]>([]);
  const rafRef = React.useRef<number | null>(null);
  const focusSeqRef = React.useRef<number | null>(null);
  const pendingAuthRef = React.useRef<string | null>(null);

  const flushPending = React.useCallback(() => {
    rafRef.current = null;
    const batch = pendingRef.current;
    if (batch.length === 0) return;
    pendingRef.current = [];
    setEvents((prev) => batch.reduce(appendChatEvent, prev));
    const flushedAt = Date.now();
    setHookWait((prev) => batch.reduce((wait, event) => nextHookWait(wait, event, flushedAt), prev));
    let nextStamps = stampsRef.current;
    let running: number | null | undefined;
    let nextCompacting: boolean | undefined;
    for (const event of batch) {
      if (event.type === 'turn_started') {
        turnStartTimeRef.current = Date.now();
        running = Date.now();
        nextStamps = pushTurnStamp(nextStamps, { startedAt: turnStartTimeRef.current, completedAt: null, open: true });
      }
      if (event.type === 'turn_completed' || event.type === 'turn_interrupted') {
        nextStamps = pushTurnStamp(nextStamps, { startedAt: turnStartTimeRef.current, completedAt: Date.now() });
        turnStartTimeRef.current = null;
        running = null;
        nextCompacting = false;
      }
      if (event.type === 'exited') { running = null; nextCompacting = false; }
      if (event.type === 'compaction_started') nextCompacting = true;
      if (event.type === 'compacted') nextCompacting = false;
    }
    if (nextStamps !== stampsRef.current) {
      stampsRef.current = nextStamps;
      setStamps(nextStamps);
    }
    if (running !== undefined) setRunningSince(running);
    if (nextCompacting !== undefined) setCompacting(nextCompacting);
  }, []);

  const cancelPending = React.useCallback(() => {
    if (rafRef.current != null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    pendingRef.current = [];
  }, []);

  const connect = React.useCallback(() => {
    const params = paramsRef.current;
    if (!params || !mountedRef.current) return;
    closedRef.current = false;
    const ws = openChatSessionConnection({
      onFrame: (frame) => {
        if (frame.type === 'snapshot') {
          flushPending();
          setSession(frame.session);
          sessionIdRef.current = frame.session.id;
          if (frame.full) {
            setEvents(frame.events.map((wire) => wire.event));
            stampsRef.current = deriveStamps(frame.events, []);
            setStamps(stampsRef.current);
          } else {
            const fresh = frame.events.filter((wire) => wire.seq == null || !seenSeqsRef.current.has(wire.seq));
            setEvents((prev) => fresh.map((wire) => wire.event).reduce(appendChatEvent, prev));
            const derived = deriveStamps(fresh, stampsRef.current);
            if (derived !== stampsRef.current) {
              stampsRef.current = derived;
              setStamps(derived);
            }
          }
          const seqFloor = frame.full ? 0 : lastSeqRef.current;
          if (frame.full) seenSeqsRef.current = new Set();
          frame.events.forEach((wire) => wire.seq != null && seenSeqsRef.current.add(wire.seq));
          lastSeqRef.current = frame.events.reduce((max, wire) => Math.max(max, wire.seq ?? 0), seqFloor);
          setQueued(frame.queued);
          setQueue(frame.queue);
          setRunningSince(frame.session.status === 'running' ? Date.now() : null);
          setCompacting(deriveCompacting(frame.events));
          const openedAt = Date.now();
          setHookWait((prev) =>
            frame.events.reduce((wait, wire) => nextHookWait(wait, wire.event, wire.at ?? openedAt), frame.full ? null : prev)
          );
          setError(null);
          setConnected(true);
          attemptRef.current = 0;
          if (frame.full && focusSeqRef.current !== null) {
            const rowId = focusRowIdForSeq(frame.events, focusSeqRef.current);
            if (rowId !== null) {
              focusSeqRef.current = null;
              setFocusRowId(rowId);
            }
          }
        } else if (frame.type === 'events') {
          const fresh: ChatSessionEvent[] = [];
          for (const wire of frame.events) {
            if (wire.seq != null) {
              if (seenSeqsRef.current.has(wire.seq)) continue;
              seenSeqsRef.current.add(wire.seq);
              lastSeqRef.current = Math.max(lastSeqRef.current, wire.seq);
            }
            fresh.push(wire.event);
          }
          if (fresh.length === 0) return;
          for (const event of fresh) {
            if (event.type === 'mcp_auth_required' && event.server === pendingAuthRef.current) {
              pendingAuthRef.current = null;
              openUrl(event.url);
            }
          }
          pendingRef.current.push(...fresh);
          callbacksRef.current?.onEvents?.(fresh);
          if (rafRef.current == null) {
            rafRef.current = requestAnimationFrame(flushPending);
          }
        } else if (frame.type === 'session') {
          setSession(frame.session);
          setQueued(frame.queued);
          setQueue(frame.queue);
        } else if (frame.type === 'error') {
          setError(frame.message);
        } else if (frame.type === 'reverted') {
          setRestoredPrompt({ text: frame.prompt, images: frame.images ?? [] });
        } else if (frame.type === 'forked') {
          callbacksRef.current?.onForked?.(frame.sessionId);
        } else if (frame.type === 'new_chat') {
          callbacksRef.current?.onNewChat?.(frame.sessionId);
        }
      },
      onClose: () => {
        if (wsRef.current !== ws) return;
        setConnected(false);
        if (closedRef.current || !mountedRef.current) return;
        const delay = Math.min(1000 * 2 ** attemptRef.current, MAX_RECONNECT_DELAY);
        attemptRef.current += 1;
        timerRef.current = setTimeout(connect, delay);
      }
    });
    wsRef.current = ws;
    ws.onopen = () => {
      setConnected(true);
      sendChatFrame(ws, {
        type: 'open',
        sessionId: sessionIdRef.current ?? params.sessionId,
        cwd: params.cwd,
        tileId: params.tileId,
        selection: params.selection,
        resume: params.resume,
        afterSeq: lastSeqRef.current > 0 ? lastSeqRef.current : undefined
      });
    };
  }, [flushPending]);

  const open = React.useCallback(
    (params: ChatOpenParams) => {
      paramsRef.current = params;
      focusSeqRef.current = params.focusSeq ?? null;
      if (sessionIdRef.current) params.sessionId = sessionIdRef.current;
      if (timerRef.current) clearTimeout(timerRef.current);
      if (wsRef.current) {
        closedRef.current = true;
        wsRef.current.close();
      }
      connect();
    },
    [connect]
  );

  const restart = React.useCallback(
    (params: ChatOpenParams) => {
      if (wsRef.current) sendChatFrame(wsRef.current, { type: 'stop' });
      cancelPending();
      sessionIdRef.current = null;
      lastSeqRef.current = 0;
      seenSeqsRef.current = new Set();
      stampsRef.current = [];
      setStamps([]);
      setEvents([]);
      setSession(null);
      setRunningSince(null);
      setHookWait(null);
      setQueued(0);
      setQueue([]);
      setRestoredPrompt(null);
      setQuestionAnswers({});
      setFocusRowId(null);
      open(params);
    },
    [open, cancelPending]
  );

  const send = React.useCallback((text: string, images: string[], selection: ChatAgentSelection): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'send', text, images, selection });
  }, []);

  const steer = React.useCallback((text: string, images: string[]): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'steer', text, images });
  }, []);

  const queueRemove = React.useCallback((id: string): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'queue_remove', id });
  }, []);

  const queueEdit = React.useCallback((id: string, text: string): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'queue_edit', id, text });
  }, []);

  const queueSteer = React.useCallback((id: string): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'queue_steer', id });
  }, []);

  const interrupt = React.useCallback(() => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'interrupt' });
  }, []);

  const takeBack = React.useCallback(() => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'take_back' });
  }, []);

  const resolvePermission = React.useCallback(
    (requestId: string, decision: 'allow' | 'allowForSession' | 'deny', mode?: ChatPermissionMode, message?: string) => {
      const ws = wsRef.current;
      if (!ws) return;
      sendChatFrame(ws, { type: 'permission', requestId, decision, mode, message });
    },
    []
  );

  const sendAnswer = React.useCallback((requestId: string, answers: Record<string, string[]>) => {
    setQuestionAnswers((prev) => ({ ...prev, [requestId]: answers }));
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'answer', requestId, answers });
  }, []);

  const revert = React.useCallback((turn: number, restore: 'files' | 'conversation' | 'both') => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'revert', turn, restore });
  }, []);

  const sendCompact = React.useCallback((): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'compact' });
  }, []);

  const sendMcp = React.useCallback((action: ChatMcpAction): boolean => {
    const ws = wsRef.current;
    if (!ws) return false;
    return sendChatFrame(ws, { type: 'mcp', action });
  }, []);

  const authenticateMcp = React.useCallback(
    (server: string) => {
      pendingAuthRef.current = server;
      if (!sendMcp({ kind: 'authenticate', server })) pendingAuthRef.current = null;
    },
    [sendMcp]
  );

  const fork = React.useCallback((turn: number) => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'fork', turn });
  }, []);

  const stop = React.useCallback(() => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'stop' });
  }, []);

  const close = React.useCallback(() => {
    closedRef.current = true;
    cancelPending();
    if (timerRef.current) clearTimeout(timerRef.current);
    if (wsRef.current) wsRef.current.close();
  }, [cancelPending]);

  React.useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      closedRef.current = true;
      cancelPending();
      if (timerRef.current) clearTimeout(timerRef.current);
      if (wsRef.current) wsRef.current.close();
    };
  }, [cancelPending]);

  const chatState = React.useMemo(() => foldChatState(events), [events]);
  const [viewingSubagentRaw, setViewingSubagent] = React.useState('');
  const viewing = chatState.subagents.some((s) => s.id === viewingSubagentRaw) ? viewingSubagentRaw : '';
  const mainRowsBuilder = React.useRef(createChatRowsBuilder()).current;
  const subagentRowsBuilder = React.useRef(createChatRowsBuilder()).current;
  const rows = React.useMemo(
    () => (viewing ? subagentRowsBuilder(subagentEvents(events, viewing)) : mainRowsBuilder(events, stamps)),
    [events, stamps, viewing, mainRowsBuilder, subagentRowsBuilder]
  );
  const viewSubagent = React.useCallback((id: string) => setViewingSubagent((prev) => (prev === id ? '' : id)), []);

  return {
    session,
    rows,
    chatState,
    queued,
    queue,
    connected,
    error,
    runningSince,
    compacting,
    hookWait,
    restoredPrompt,
    questionAnswers,
    open,
    restart,
    send,
    steer,
    queueRemove,
    queueEdit,
    queueSteer,
    interrupt,
    takeBack,
    resolvePermission,
    sendAnswer,
    revert,
    sendCompact,
    sendMcp,
    authenticateMcp,
    fork,
    stop,
    close,
    viewingSubagent: viewing,
    viewSubagent,
    focusRowId
  };
};
