import React from 'react';

import { errorText, showToast } from '~/usecase/util/toasts';
import { switchAgyAccount } from '~/usecase/util/accountSwitch';
import { accountsOf, accountName, useAgentAccounts, agentAccountsActions } from '~/usecase/hooks/useAgentAccounts';

export interface AgyAccountSwitchState {
  switching: boolean;
  select: (id: string) => Promise<void>;
}

export const useAgyAccountSwitch = (onSwitched?: () => void): AgyAccountSwitchState => {
  const { accounts, liveAgy } = useAgentAccounts();
  const [switching, setSwitching] = React.useState(false);

  const select = async (id: string): Promise<void> => {
    const target = accountsOf(accounts, 'antigravity').find((a) => a.id === id);
    if (!target || id === liveAgy || switching) return;
    setSwitching(true);
    try {
      await switchAgyAccount(id, accountName(target));
      await agentAccountsActions.refresh();
      onSwitched?.();
    } catch (err) {
      showToast({ kind: 'error', message: 'Could not switch account', detail: errorText(err) });
    } finally {
      setSwitching(false);
    }
  };

  return { select, switching };
};
