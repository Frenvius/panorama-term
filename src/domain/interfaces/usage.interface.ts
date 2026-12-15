export type UsageProvider = 'codex' | 'claude' | 'antigravity';

export interface UsageWindow {
  key: string;
  used: number;
  label: string;
  title?: string;
  resetsAt: number | null;
}

export interface AccountUsage {
  id: string;
  label: string;
  error: string | null;
  seenAt: number | null;
  windows: UsageWindow[];
}

export interface ProviderUsage {
  error: string | null;
  seenAt: number | null;
  others: AccountUsage[];
  windows: UsageWindow[];
  provider: UsageProvider;
  accountLabel: string | null;
}
