import { workspaceService } from '~/usecase/service/workspace.service';

const flushes = new Set<() => void>();

export const registerPendingSave = (flush: () => void): (() => void) => {
  flushes.add(flush);
  return () => flushes.delete(flush);
};

export const flushPendingSaves = async (): Promise<void> => {
  for (const flush of flushes) flush();
  await workspaceService.idle();
};
