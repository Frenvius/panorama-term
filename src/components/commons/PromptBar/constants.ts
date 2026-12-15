import type { ContextLevel } from '~/usecase/util/contextLevel';

export const DOUBLE_ESC_MS = 800;

export const LEVEL_COLOR: Record<ContextLevel, string> = {
  fresh: '#22c55e',
  warm: '#eab308',
  heavy: '#f97316',
  critical: '#ef4444'
};
