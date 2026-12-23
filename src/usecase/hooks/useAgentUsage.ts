import type { AccountUsage, UsageWindow, ProviderUsage, UsageProvider } from '~/domain/interfaces/usage.interface';
import type { AgentAccount, AccountListReply } from '~/domain/interfaces/account.interface';

import React from 'react';

import { getPref, setPref } from '~/usecase/util/prefs';
import { USAGE_PROVIDERS } from '~/usecase/util/constants';
import { reportUsage } from '~/adapter/orch/orch.client';
import { fetchAgentUsage } from '~/adapter/usage/usage.client';
import { listAccounts } from '~/adapter/accounts/accounts.client';
import { codexUsageConverter, claudeUsageConverter, antigravityUsageConverter } from '~/usecase/converter/usage.converter';

const POLL_MS = 300000;
const SYSTEM_ACCOUNT = 'system';
const AGY_PREF_PREFIX = 'usage:antigravity:';

type ClaudeCodexProvider = 'claude' | 'codex';
type FetchedUsage = Pick<AccountUsage, 'seenAt' | 'windows'>;

const CONVERTERS: Record<UsageProvider, (data: any) => UsageWindow[]> = {
  claude: claudeUsageConverter,
  codex: codexUsageConverter,
  antigravity: antigravityUsageConverter
};

let lastAccounts: AccountListReply | null = null;

const loadAccounts = async (): Promise<AccountListReply | null> => {
  lastAccounts = await listAccounts().catch(() => lastAccounts);
  return lastAccounts;
};

const getPrimaryId =(provider: UsageProvider, reply: AccountListReply | null): string => {
  if (!reply) return SYSTEM_ACCOUNT;
  if (provider === 'antigravity') return reply.liveAgy ?? SYSTEM_ACCOUNT;
  return reply.defaults[provider] || SYSTEM_ACCOUNT;
};

const getAccountLabel = (id: string, provider: UsageProvider, reply: AccountListReply | null): string => {
  if (reply) {
    const found = reply.accounts.find((a) => a.id === id && a.agent === provider);
    if (found) return found.label;
  }
  return id === SYSTEM_ACCOUNT ? 'System' : id;
};

const getProviderAccounts = (provider: UsageProvider, reply: AccountListReply | null): AgentAccount[] => {
  if (!reply) return [];
  return reply.accounts.filter((a) => a.agent === provider);
};

const expireWindows = (windows: UsageWindow[]): UsageWindow[] =>
  windows.map((w) => (w.resetsAt !== null && w.resetsAt < Date.now() ? { ...w, used: 0, resetsAt: null } : w));

const readAgyCache = (accountId: string): { windows: UsageWindow[]; seenAt: number } | null => {
  const raw = getPref(AGY_PREF_PREFIX + accountId);
  if (!raw) return null;
  try {
    return JSON.parse(raw) as { windows: UsageWindow[]; seenAt: number };
  } catch {
    return null;
  }
};

const writeAgyCache = (accountId: string, windows: UsageWindow[]): void => {
  setPref(AGY_PREF_PREFIX + accountId, JSON.stringify({ windows, seenAt: Date.now() }));
};

const fetchUsage = async (provider: UsageProvider, id: string, force: boolean): Promise<FetchedUsage> => {
  const { data, seenAt } = await fetchAgentUsage({ force, provider, accountId: id === SYSTEM_ACCOUNT ? undefined : id });
  return { seenAt, windows: expireWindows(CONVERTERS[provider](data)) };
};

const fetchAccount = async (provider: UsageProvider, account: AgentAccount, force: boolean): Promise<AccountUsage> => {
  const base = { id: account.id, label: account.label };
  try {
    return { ...base, error: null, ...(await fetchUsage(provider, account.id, force)) };
  } catch (e) {
    return { ...base, windows: [], seenAt: null, error: String(e) };
  }
};

const pushSnapshot = async (provider: UsageProvider, primaryAccId: string, windows: UsageWindow[]): Promise<void> => {
  await reportUsage({
    agent: provider,
    accountId: primaryAccId,
    windows: windows.map(({ key, used, resetsAt }) => ({ key, used, resetsAt }))
  });
};

const makeSystemAccount = (provider: UsageProvider): AgentAccount => ({
  id: SYSTEM_ACCOUNT,
  label: 'System',
  system: true,
  createdAt: 0,
  agent: provider,
  email: null
});

const loadClaudeCodex = async (
  provider: ClaudeCodexProvider,
  reply: AccountListReply | null,
  force: boolean
): Promise<ProviderUsage> => {
  const pid = getPrimaryId(provider, reply);
  const primLabel = getAccountLabel(pid, provider, reply);
  let accounts = getProviderAccounts(provider, reply);

  if (!accounts.some((a) => a.id === pid)) {
    accounts = [makeSystemAccount(provider), ...accounts];
  }

  const defaultFirst = [...accounts].sort((a, b) => Number(b.id === pid) - Number(a.id === pid));
  const results: AccountUsage[] = [];
  for (const account of defaultFirst) results.push(await fetchAccount(provider, account, force));
  const [primary, ...others] = results;

  if (primary && primary.seenAt === null) {
    void pushSnapshot(provider, pid, primary.windows).catch(() => {});
  }

  return {
    provider,
    error: primary?.error ?? null,
    seenAt: primary?.seenAt ?? null,
    windows: primary?.windows ?? [],
    others,
    accountLabel: others.length > 0 ? primLabel : null
  };
};

const loadAntigravity = async (reply: AccountListReply | null): Promise<ProviderUsage> => {
  const pid = getPrimaryId('antigravity', reply);
  const primLabel = getAccountLabel(pid, 'antigravity', reply);
  const allAgy = getProviderAccounts('antigravity', reply);

  let primaryWindows: UsageWindow[] = [];
  let primaryError: string | null = null;

  try {
    primaryWindows = (await fetchUsage('antigravity', pid, false)).windows;
    writeAgyCache(pid, primaryWindows);
    void pushSnapshot('antigravity', pid, primaryWindows).catch(() => {});
  } catch (e) {
    primaryError = String(e);
  }

  const others: AccountUsage[] = allAgy
    .filter((a) => a.id !== pid)
    .map((a) => {
      const cached = readAgyCache(a.id);
      if (!cached) return { id: a.id, label: a.label, error: 'no-data', windows: [], seenAt: null };
      return { id: a.id, label: a.label, error: null, windows: expireWindows(cached.windows), seenAt: cached.seenAt };
    });

  return {
    provider: 'antigravity',
    seenAt: null,
    error: primaryError,
    windows: primaryWindows,
    others,
    accountLabel: others.length > 0 ? primLabel : null
  };
};

const load = async (provider: UsageProvider, reply: AccountListReply | null, force: boolean): Promise<ProviderUsage> => {
  if (provider === 'antigravity') return loadAntigravity(reply);
  return loadClaudeCodex(provider, reply, force);
};

export const useAgentUsage = (providers: UsageProvider[]) => {
  const [usage, setUsage] = React.useState<ProviderUsage[]>([]);
  const [loading, setLoading] = React.useState(false);
  const key = providers.join(',');

  const update = React.useCallback(
    (force: boolean) => {
      const active = USAGE_PROVIDERS.filter((p) => key.split(',').includes(p));
      setLoading(true);
      const run = async () => {
        const reply = await loadAccounts();
        return Promise.all(active.map((p) => load(p, reply, force)));
      };
      void run()
        .then(setUsage)
        .finally(() => setLoading(false));
    },
    [key]
  );

  const refresh = React.useCallback(() => update(true), [update]);

  React.useEffect(() => {
    const poll = () => update(false);
    poll();
    const timer = window.setInterval(poll, POLL_MS);
    return () => window.clearInterval(timer);
  }, [update]);

  return { usage, loading, refresh };
};
