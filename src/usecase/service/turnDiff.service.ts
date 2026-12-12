import type { ChatTurnDiff } from '~/domain/interfaces/chatSession.interface';

import { SIDECAR_HTTP } from '~/adapter/pty/sidecar.client';

class Service {
  private cache = new Map<string, Promise<ChatTurnDiff>>();

  get(sessionId: string, turn: number): Promise<ChatTurnDiff> {
    const key = `${sessionId}:${turn}`;
    const hit = this.cache.get(key);
    if (hit !== undefined) return hit;
    const pending = this.fetch(key, sessionId, turn);
    this.cache.set(key, pending);
    return pending;
  }

  invalidate(sessionId: string): void {
    for (const key of this.cache.keys()) {
      if (key.startsWith(`${sessionId}:`)) this.cache.delete(key);
    }
  }

  private async fetch(key: string, sessionId: string, turn: number): Promise<ChatTurnDiff> {
    try {
      const res = await fetch(`${SIDECAR_HTTP}/chat-sessions/turn-diff?sessionId=${encodeURIComponent(sessionId)}&turn=${turn}`);
      if (!res.ok) throw new Error(`chat-sessions turn-diff: ${res.status}`);
      const body = (await res.json()) as Partial<ChatTurnDiff> & { error?: string };
      if (!Array.isArray(body.files)) throw new Error(`chat-sessions turn-diff: ${body.error ?? 'malformed response'}`);
      return { files: body.files, truncated: body.truncated === true };
    } catch (error) {
      this.cache.delete(key);
      throw error;
    }
  }
}

export const turnDiffService = new Service();