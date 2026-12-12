import type { ChatSearchHit } from '~/domain/interfaces/chatSession.interface';

import { SIDECAR_HTTP } from '~/adapter/pty/sidecar.client';

export interface ChatSearchQuery {
  q: string;
  cwd?: string;
  limit?: number;
}

class Service {
  search(query: ChatSearchQuery): Promise<ChatSearchHit[]> {
    const params = new URLSearchParams();
    params.set('q', query.q);
    if (query.cwd) params.set('cwd', query.cwd);
    if (query.limit !== undefined) params.set('limit', String(query.limit));
    return this.fetch(`/chat-sessions/search?${params.toString()}`);
  }

  private async fetch(path: string): Promise<ChatSearchHit[]> {
    const res = await fetch(`${SIDECAR_HTTP}${path}`);
    if (!res.ok) throw new Error(`chat-sessions search: ${res.status}`);
    const body = (await res.json()) as ChatSearchHit[] | { error?: string };
    if (!Array.isArray(body))
      throw new Error(`chat-sessions search: ${typeof body.error === 'string' ? body.error : 'malformed response'}`);
    return body;
  }
}

export const chatSearchService = new Service();
