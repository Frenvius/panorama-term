import { invoke } from '~/adapter/transport';

import type { ConversationEntry, ConversationSearchHit, SessionSummary } from '~/domain/interfaces/claude.interface';

export const agentSessionSummary = (agent: string, sessionId: string, cwd?: string): Promise<SessionSummary | null> => {
  if (agent === 'pi') return invoke<SessionSummary | null>('pi_session_summary', { sessionId }).catch(() => null);
  return invoke<SessionSummary | null>('claude_session_summary', { sessionId, cwd: cwd ?? null }).catch(() => null);
};

export const agentHistory = (agent: string, cwd: string, tileId: string): Promise<ConversationEntry[]> =>
  invoke<ConversationEntry[]>('agent_history', { agent, cwd, tileId });

export const agentHistorySearch = (
  agent: string,
  cwd: string,
  query: string,
  tileId: string
): Promise<ConversationSearchHit[]> =>
  invoke<ConversationSearchHit[]>('agent_history_search', { agent, cwd, query, tileId });
