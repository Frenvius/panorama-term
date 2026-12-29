import type {
  ChatTurnFiles,
  ChatCatalog,
  SharedDraft,
  ChatClientFrame,
  ChatHistoryEntry,
  ChatPrefs,
  ChatServerFrame
} from '~/domain/interfaces/chatSession.interface';

import { SIDECAR_HTTP, SIDECAR_WS } from '~/adapter/pty/sidecar.client';

export interface ChatSessionHandlers {
  onFrame: (frame: ChatServerFrame) => void;
  onClose: () => void;
}

export const openChatSessionConnection = (handlers: ChatSessionHandlers): WebSocket => {
  const ws = new WebSocket(`${SIDECAR_WS}/session`);
  ws.onmessage = (event) => {
    try {
      const frame = JSON.parse(String(event.data)) as ChatServerFrame;
      handlers.onFrame(frame);
    } catch {
      handlers.onFrame({ type: 'error', message: 'malformed frame' });
    }
  };
  ws.onclose = () => handlers.onClose();
  return ws;
};

export const sendChatFrame = (ws: WebSocket, frame: ChatClientFrame): boolean => {
  if (ws.readyState !== WebSocket.OPEN) return false;
  ws.send(JSON.stringify(frame));
  return true;
};

const getJson = async <T>(path: string): Promise<T> => {
  const res = await fetch(`${SIDECAR_HTTP}${path}`);
  if (!res.ok) throw new Error(`chat-sessions ${path}: ${res.status}`);
  return (await res.json()) as T;
};

export const getChatCatalog = (): Promise<ChatCatalog> => getJson('/chat-sessions/catalog');

export const refreshChatCatalog = (): Promise<ChatCatalog> => getJson('/chat-sessions/catalog?refresh=1');

export const getChatPrefs = (): Promise<ChatPrefs> => getJson('/chat-sessions/prefs');

export const postChatPrefs = async (prefs: Partial<ChatPrefs>): Promise<void> => {
  const res = await fetch(`${SIDECAR_HTTP}/chat-sessions/prefs`, {
    method: 'POST',
    body: JSON.stringify(prefs)
  });
  if (!res.ok) throw new Error(`chat-sessions prefs: ${res.status}`);
};

const draftPath = (tileId: string): string => `/chat-sessions/draft?tileId=${encodeURIComponent(tileId)}`;

export const getChatDraft = (tileId: string): Promise<SharedDraft> => getJson(draftPath(tileId));

export const postChatDraft = async (tileId: string, text: string, origin: string): Promise<SharedDraft> => {
  const res = await fetch(`${SIDECAR_HTTP}${draftPath(tileId)}`, {
    method: 'POST',
    body: JSON.stringify({ text, origin })
  });
  if (!res.ok) throw new Error(`chat-sessions draft: ${res.status}`);
  return (await res.json()) as SharedDraft;
};

export const getChatHistory = (cwd: string): Promise<ChatHistoryEntry[]> =>
  getJson(`/chat-sessions/history?cwd=${encodeURIComponent(cwd)}`);

export const getChatTurnFiles = (sessionId: string, turns: number[]): Promise<ChatTurnFiles[]> =>
  getJson(`/chat-sessions/turn-files?sessionId=${encodeURIComponent(sessionId)}&turns=${turns.join(',')}`);
