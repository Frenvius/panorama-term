import type { ProjectAccounts, ProjectAccountIds } from '~/domain/interfaces/account.interface';

import React from 'react';

import { useAgentAccounts } from '~/usecase/hooks/useAgentAccounts';
import { getProjectAccounts } from '~/adapter/accounts/accounts.client';

interface ProjectAccountsState {
  error: string | null;
  project: ProjectAccounts | null;
}

const NOT_LOADED: ProjectAccountsState = { error: null, project: null };

export const useProjectAccounts = (path: string | null): ProjectAccountsState => {
  const accountsState = useAgentAccounts();
  const [loaded, setLoaded] = React.useState<(ProjectAccountsState & { path: string }) | null>(null);

  React.useEffect(() => {
    if (!path) return;
    let stale = false;
    getProjectAccounts(path)
      .then((project) => !stale && setLoaded({ path, project, error: null }))
      .catch((err: unknown) => !stale && setLoaded({ path, project: null, error: err instanceof Error ? err.message : String(err) }));
    return () => {
      stale = true;
    };
  }, [path, accountsState]);

  return loaded && loaded.path === path ? loaded : NOT_LOADED;
};

export const projectAccountFor = (project: ProjectAccounts | null, provider: string): string | null => {
  const agent = provider as keyof ProjectAccountIds;
  return project?.own[agent] ?? project?.inherited[agent] ?? null;
};
