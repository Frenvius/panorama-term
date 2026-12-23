import React from 'react';

import { fetchTileActivity } from '~/adapter/mobile/mobile.client';
import { seedActivityAt, syncChatActivityAt } from '~/usecase/util/tileActivity';

const POLL_MS = 15000;

const syncBrainActivity = async (): Promise<void> => {
  const requestedAt = Date.now();
  const { chats, terminals } = await fetchTileActivity();
  for (const [id, at] of Object.entries(chats)) syncChatActivityAt(id, at, requestedAt);
  for (const [id, at] of Object.entries(terminals)) seedActivityAt(id, at);
};

export const useBrainActivity = (): void => {
  React.useEffect(() => {
    const sync = () => void syncBrainActivity().catch(console.error);
    sync();
    const timer = setInterval(sync, POLL_MS);
    return () => clearInterval(timer);
  }, []);
};
