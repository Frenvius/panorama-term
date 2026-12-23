import type { UsageProvider } from '~/domain/interfaces/usage.interface';

import { invoke } from '~/adapter/transport';

interface AgentUsageReply {
  seenAt: number | null;
  data: Record<string, unknown>;
}

interface FetchAgentUsageOpts {
  force: boolean;
  accountId?: string;
  provider: UsageProvider;
}

export const fetchAgentUsage = (opts: FetchAgentUsageOpts): Promise<AgentUsageReply> => invoke('agent_usage', { ...opts });
