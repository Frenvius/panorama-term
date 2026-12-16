import React from 'react';

import { seedActivityAt } from '~/usecase/util/tileActivity';
import { fetchTileActivity } from '~/adapter/mobile/mobile.client';

const POLL_MS = 15000;

const syncBrainActivity = async (): Promise<void> => {
  const activity = await fetchTileActivity();
  for (const [id, at] of Object.entries(activity)) seedActivityAt(id, at);
};

export const useBrainActivity = (): void => {
  React.useEffect(() => {
    const sync = () => void syncBrainActivity().catch(console.error);
    sync();
    const timer = setInterval(sync, POLL_MS);
    return () => clearInterval(timer);
  }, []);
};
