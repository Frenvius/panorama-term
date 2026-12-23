import type { AccountUsage, ProviderUsage } from '~/domain/interfaces/usage.interface';

interface AccountSegment {
  id: string;
  usage: ProviderUsage;
  switchTo: string | null;
}

// Antigravity has one signed-in account per machine, so switching is the only way to use another one.
export const splitByAccount = (usage: ProviderUsage): AccountSegment[] => {
  const { others, provider, accountLabel } = usage;
  if (others.length === 0) return [{ usage, id: provider, switchTo: null }];
  const machineWide = provider === 'antigravity';
  const primaryLabel = `${accountLabel ?? 'System'} (${machineWide ? 'active' : 'default'})`;
  const toSegment = ({ id, label, error, seenAt, windows }: AccountUsage): AccountSegment => ({
    id: `${provider}:${id}`,
    switchTo: machineWide ? id : null,
    usage: { error, seenAt, windows, provider, others: [], accountLabel: label }
  });
  return [{ id: provider, switchTo: null, usage: { ...usage, others: [], accountLabel: primaryLabel } }, ...others.map(toSegment)];
};
