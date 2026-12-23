export interface RecentIdsInput {
  limit: number;
  openIds?: string[];
  activeId: string | null;
  isPinned?: (id: string) => boolean;
}

export const nextRecentIds = (prev: string[], { limit, openIds, activeId, isPinned }: RecentIdsInput): string[] => {
  const open = openIds && new Set(openIds);
  const recent = activeId === null ? prev : [activeId, ...prev.filter((id) => id !== activeId)];
  const next = recent.filter((id) => !open || open.has(id)).filter((id, index) => index < limit || Boolean(isPinned?.(id)));
  return next.length === prev.length && next.every((id, index) => id === prev[index]) ? prev : next;
};
