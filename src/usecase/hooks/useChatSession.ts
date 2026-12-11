import type {
  ChatAgentSelection,
  ChatProvider,
  ChatSession,
  ChatSessionEvent
} from '~/domain/interfaces/chatSession.interface';
import type { ChatLogRow, ChatStateFold } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import { openChatSessionConnection, sendChatFrame } from '~/adapter/chatSession/chatSession.client';
import { appendChatEvent, buildChatRows, foldChatState } from '~/usecase/converter/chatSession.converter';

export interface ChatOpenParams {
  sessionId?: string;
  cwd: string;
  selection?: ChatAgentSelection;
  resume?: { provider: ChatProvider; providerSessionId: string };
}

export interface UseChatSessionResult {
  session: ChatSession | null;
  rows: ChatLogRow[];
  chatState: ChatStateFold;
  queued: number;
  connected: boolean;
  error: string | null;
  runningSince: number | null;
  open: (params: ChatOpenParams) => void;
  send: (text: string, images: string[], selection: ChatAgentSelection) => void;
  interrupt: () => void;
  resolvePermission: (requestId: string, decision: 'allow' | 'allowForSession' | 'deny') => void;
  stop: () => void;
  close: () => void;
}

const MAX_RECONNECT_DELAY = 15000;

export const useChatSession = (): UseChatSessionResult => {
  const [session, setSession] = React.useState<ChatSession | null>(null);
  const [events, setEvents] = React.useState<ChatSessionEvent[]>([]);
  const [queued, setQueued] = React.useState(0);
  const [connected, setConnected] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const [runningSince, setRunningSince] = React.useState<number | null>(null);

  const wsRef = React.useRef<WebSocket | null>(null);
  const paramsRef = React.useRef<ChatOpenParams | null>(null);
  const sessionIdRef = React.useRef<string | null>(null);
  const attemptRef = React.useRef(0);
  const timerRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const closedRef = React.useRef(true);
  const mountedRef = React.useRef(true);

  const connect = React.useCallback(() => {
    const params = paramsRef.current;
    if (!params || !mountedRef.current) return;
    closedRef.current = false;
    const ws = openChatSessionConnection({
      onFrame: (frame) => {
        if (frame.type === 'snapshot') {
          setSession(frame.session);
          sessionIdRef.current = frame.session.id;
          setEvents(frame.events.map((wire) => wire.event));
          setQueued(frame.queued);
          setRunningSince(frame.session.status === 'running' ? Date.now() : null);
          setError(null);
          setConnected(true);
          attemptRef.current = 0;
        } else if (frame.type === 'event') {
          setEvents((prev) => {
            const next = appendChatEvent(prev, frame.event);
            if (frame.event.type === 'turn_started') setRunningSince(Date.now());
            if (frame.event.type === 'turn_completed' || frame.event.type === 'turn_interrupted' || frame.event.type === 'exited') {
              setRunningSince(null);
            }
            return next;
          });
        } else if (frame.type === 'session') {
          setSession(frame.session);
          setQueued(frame.queued);
        } else if (frame.type === 'error') {
          setError(frame.message);
        }
      },
      onClose: () => {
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
        selection: params.selection,
        resume: params.resume
      });
    };
  }, []);

  const open = React.useCallback(
    (params: ChatOpenParams) => {
      paramsRef.current = params;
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

  const send = React.useCallback((text: string, images: string[], selection: ChatAgentSelection) => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'send', text, images, selection });
  }, []);

  const interrupt = React.useCallback(() => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'interrupt' });
  }, []);

  const resolvePermission = React.useCallback((requestId: string, decision: 'allow' | 'allowForSession' | 'deny') => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'permission', requestId, decision });
  }, []);

  const stop = React.useCallback(() => {
    const ws = wsRef.current;
    if (!ws) return;
    sendChatFrame(ws, { type: 'stop' });
  }, []);

  const close = React.useCallback(() => {
    closedRef.current = true;
    if (timerRef.current) clearTimeout(timerRef.current);
    if (wsRef.current) wsRef.current.close();
  }, []);

  React.useEffect(
    () => () => {
      mountedRef.current = false;
      closedRef.current = true;
      if (timerRef.current) clearTimeout(timerRef.current);
      if (wsRef.current) wsRef.current.close();
    },
    []
  );

  const rows = React.useMemo(() => buildChatRows(events), [events]);
  const chatState = React.useMemo(() => foldChatState(events), [events]);

  return { session, rows, chatState, queued, connected, error, runningSince, open, send, interrupt, resolvePermission, stop, close };
};