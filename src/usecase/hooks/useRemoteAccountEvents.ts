import type { AccountsSwitchEvent } from '~/adapter/ui/ui.client';
import type { AgyTile, PerTileAccountKind } from '~/domain/interfaces/account.interface';

import React from 'react';

import { showToast } from '~/usecase/util/toasts';
import { watchAccountsEvents } from '~/adapter/ui/ui.client';
import { agentAccountsActions } from '~/usecase/hooks/useAgentAccounts';
import { restartAgyTiles, restartTileForAccount } from '~/usecase/util/accountSwitch';

const AGENT_LABEL: Record<string, string> = { claude: 'Claude', codex: 'Codex', antigravity: 'Antigravity' };

const handleSwitch = (event: AccountsSwitchEvent): void => {
  const label = event.label ?? event.id;
  const agentLabel = AGENT_LABEL[event.agent] ?? event.agent;
  if (event.agent === 'antigravity') {
    restartAgyTiles((event.tiles ?? []) as AgyTile[]);
  } else if (event.tileId) {
    restartTileForAccount(event.tileId, event.agent as PerTileAccountKind);
  }
  const origin = event.source === 'project' ? 'for this project' : 'from phone';
  showToast({ kind: 'success', message: `Switched ${agentLabel} to ${label} ${origin}` });
};

const handleChanged = (): void => {
  void agentAccountsActions.refresh();
};

export const useRemoteAccountEvents = (): void => {
  React.useEffect(() => watchAccountsEvents(handleSwitch, handleChanged), []);
};
