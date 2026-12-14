export type ContextLevel = 'fresh' | 'warm' | 'heavy' | 'critical';

const LEVELS: readonly ContextLevel[] = ['fresh', 'warm', 'heavy', 'critical'];
const TOKEN_STEPS = [100_000, 200_000, 300_000];
const PROGRESS_STEPS = [50, 70, 85];

const tier = (value: number, steps: number[]): number => steps.filter((step) => value >= step).length;

export const contextLevel = (progress: number, tokens?: number): ContextLevel =>
  LEVELS[Math.max(tier(progress, PROGRESS_STEPS), tokens == null ? 0 : tier(tokens, TOKEN_STEPS))];
