import type { AgentEvent } from '~/domain/interfaces/pty.interface';
import type { ChatSessionEvent } from '~/domain/interfaces/chatSession.interface';
import { getPref, setPref } from '~/usecase/util/prefs';
import { shellSummary } from '~/usecase/util/shellSummary';

export interface TileSnippet {
  text: string;
  cmd?: string;
  role?: 'user' | 'agent';
}

export interface TileActivity {
  at?: number;
  agent?: string;
  busySince?: number;
  sessionId?: string;
  snippet?: TileSnippet;
  model?: string;
}

const AT_KEY = 'panorama:tileActivityAt';
const PERSIST_DEBOUNCE_MS = 1000;
const PRUNE_AGE_MS = 30 * 24 * 60 * 60 * 1000;

let persistTimer: ReturnType<typeof setTimeout> | undefined;

const loadPersistedAt = (): Map<string, number> => {
  try {
    const raw = getPref(AT_KEY);
    if (!raw) return new Map();
    const obj = JSON.parse(raw) as Record<string, number>;
    return new Map(Object.entries(obj));
  } catch {
    return new Map();
  }
};

const flushAt = (map: Map<string, TileActivity>): void => {
  persistTimer = undefined;
  const now = Date.now();
  const out: Record<string, number> = {};
  for (const [id, act] of map.entries()) {
    if (act.at && now - act.at < PRUNE_AGE_MS) out[id] = act.at;
  }
  setPref(AT_KEY, JSON.stringify(out));
};

const scheduleFlushAt = (map: Map<string, TileActivity>): void => {
  if (persistTimer) clearTimeout(persistTimer);
  persistTimer = setTimeout(() => flushAt(map), PERSIST_DEBOUNCE_MS);
};

const SNIPPET_MAX = 280;

const listeners = new Set<() => void>();
const persistedAt = loadPersistedAt();
let activity: Map<string, TileActivity> = (() => {
  const m = new Map<string, TileActivity>();
  for (const [id, at] of persistedAt.entries()) m.set(id, { at });
  return m;
})();

const commit = (id: string, next: TileActivity): void => {
  activity = new Map(activity).set(id, next);
  if (next.at !== undefined) scheduleFlushAt(activity);
  listeners.forEach((fn) => fn());
};

const clean = (text: string): string => text.replace(/\s+/g, ' ').trim().slice(0, SNIPPET_MAX);

export const getTileActivity = (): Map<string, TileActivity> => activity;

export const subscribeTileActivity = (fn: () => void): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

export const seedActivityAt = (id: string, at: number): void => {
  const prev = activity.get(id);
  if (prev?.at !== undefined && prev.at >= at) return;
  commit(id, { ...prev, at });
};

export const syncChatActivityAt = (id: string, at: number, requestedAt: number): void => {
  const prev = activity.get(id);
  const changedSinceRequest = prev?.at !== undefined && prev.at > requestedAt;
  if (changedSinceRequest || prev?.at === at) return;
  commit(id, { ...prev, at });
};

export const reportModel = (id: string, model: string): void => {
  const prev = activity.get(id);
  if (prev?.model === model) return;
  activity = new Map(activity).set(id, { ...prev, model });
  listeners.forEach((fn) => fn());
};

export const reportAgent = (id: string, agent: string | null, busy: boolean): void => {
  const prev = activity.get(id) ?? {};
  const nextAgent = agent ?? undefined;
  const busySince = busy ? (prev.busySince ?? Date.now()) : undefined;
  if (prev.agent === nextAgent && prev.busySince === busySince) return;
  commit(id, { ...prev, agent: nextAgent, busySince });
};

const eventSnippet = (evt: AgentEvent): TileSnippet | null => {
  if (evt.event === 'prompt-submit' && evt.query) return { role: 'user', text: clean(evt.query) };
  if (evt.event === 'stop' && evt.response) return { role: 'agent', text: clean(evt.response) };
  if (evt.event === 'permission') {
    const text = clean([evt.toolName, evt.message].filter(Boolean).join(': '));
    return text ? { role: 'agent', text } : null;
  }
  return null;
};

export const reportAgentEvent = (id: string, evt: AgentEvent): void => {
  const prev = activity.get(id);
  const sessionId = evt.sessionId ?? prev?.sessionId;
  const snippet = eventSnippet(evt);
  if (!snippet && sessionId === prev?.sessionId) return;
  commit(id, { ...prev, sessionId, ...(snippet ? { snippet, at: Date.now() } : {}) });
};

const chatSnippet = (event: ChatSessionEvent, lastAssistant: () => string): TileSnippet | null => {
  if (event.type === 'user_message' && event.text) return { role: 'user', text: clean(event.text) };
  if (event.type !== 'turn_completed') return null;
  const text = clean(lastAssistant());
  return text ? { role: 'agent', text } : null;
};

export const reportChatEvent = (id: string, event: ChatSessionEvent, lastAssistant: () => string): void => {
  const snippet = chatSnippet(event, lastAssistant);
  if (snippet) commit(id, { ...activity.get(id), snippet, at: Date.now() });
};

export const reportShellLines = (id: string, lines: string[]): void => {
  const prev = activity.get(id);
  if (prev?.agent) return;
  const summary = shellSummary(lines);
  if (!summary) return;
  const snippet = { cmd: clean(summary.cmd), text: clean(summary.out) };
  if (prev?.snippet?.cmd === snippet.cmd && prev.snippet.text === snippet.text) return;
  const ranCommand = prev?.snippet !== undefined && prev.snippet.cmd !== snippet.cmd;
  commit(id, { ...prev, snippet, ...(ranCommand ? { at: Date.now() } : {}) });
};
