import React from 'react';

import { nextRecentIds } from '~/usecase/util/recentIds';
import CrossfadeLayer from '~/components/commons/CrossfadeLayer';

export interface RecentLayersProps {
  limit: number;
  openIds?: string[];
  className?: string;
  activeId: string | null;
  isPinned?: (id: string) => boolean;
  children: (id: string, active: boolean) => React.ReactNode;
}

const RecentLayers = ({ limit, openIds, className, activeId, isPinned, children }: RecentLayersProps) => {
  const [recent, setRecent] = React.useState<string[]>([]);
  const next = nextRecentIds(recent, { limit, openIds, activeId, isPinned });
  if (next !== recent) setRecent(next);

  // stable DOM order: moving a mounted layer would reset its scroll position
  return [...next].sort().map((id) => (
    <CrossfadeLayer key={id} active={id === activeId} className={className}>
      {children(id, id === activeId)}
    </CrossfadeLayer>
  ));
};

export default RecentLayers;
