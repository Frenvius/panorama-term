import type { MemoryUsage } from '~/domain/interfaces/memory.interface';

import React from 'react';

import { fetchMemoryUsage } from '~/adapter/memory/memory.client';

const POLL_MS = 3000;

export const useMemoryUsage = (): MemoryUsage | null => {
  const [usage, setUsage] = React.useState<MemoryUsage | null>(null);

  React.useEffect(() => {
    let active = true;
    let timer: number | undefined;

    const poll = async () => {
      if (!document.hidden) {
        try {
          const next = await fetchMemoryUsage();
          if (active) setUsage(next);
        } catch (err) {
          console.error('[memory] usage read failed', err);
        }
      }
      if (active) timer = window.setTimeout(poll, POLL_MS);
    };

    void poll();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, []);

  return usage;
};
