import type { ChatAgentSelection, ChatCatalog, ChatProvider } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import { watchAccountsEvents } from '~/adapter/ui/ui.client';
import { projectAccountFor, useProjectAccounts } from '~/usecase/hooks/useProjectAccounts';
import { getChatCatalog, getChatPrefs, postChatPrefs, refreshChatCatalog } from '~/adapter/chatSession/chatSession.client';

const RETRY_MS = 2000;

export const DEFAULT_SELECTION: ChatAgentSelection = {
  provider: 'claude',
  account: null,
  model: null,
  effort: null,
  permissionMode: 'auto'
};

interface UseChatSelectionParams {
  cwd: string | null;
  enabled: boolean;
  started?: boolean;
  initial?: ChatAgentSelection;
}

const defaultAccountFor = (catalog: ChatCatalog | null, provider: ChatProvider): string | null =>
  catalog?.providers.find((p) => p.provider === provider)?.accounts.find((a) => a.isDefault)?.id ?? null;

const loadUntilReady = <T>(load: () => Promise<T>, apply: (value: T) => void): (() => void) => {
  let alive = true;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const run = () => {
    load()
      .then((value) => {
        if (alive) apply(value);
      })
      .catch(() => {
        if (alive) timer = setTimeout(run, RETRY_MS);
      });
  };
  run();
  return () => {
    alive = false;
    clearTimeout(timer);
  };
};

export const useChatSelection = ({ cwd, enabled, initial, started = false }: UseChatSelectionParams) => {
  const [catalog, setCatalog] = React.useState<ChatCatalog | null>(null);
  const [favorites, setFavorites] = React.useState<string[]>([]);
  const [preferred, setPreferred] = React.useState<ChatAgentSelection>(initial ?? DEFAULT_SELECTION);
  const [accountPinned, setAccountPinned] = React.useState(initial !== undefined);
  const { project } = useProjectAccounts(cwd);
  const projectAccount = projectAccountFor(project, preferred.provider);
  const selection = React.useMemo(
    () => (accountPinned || !projectAccount ? preferred : { ...preferred, account: projectAccount }),
    [preferred, accountPinned, projectAccount]
  );
  const [prefsReady, setPrefsReady] = React.useState(false);
  const pickedRef = React.useRef(initial !== undefined);

  React.useEffect(() => {
    if (!enabled) return;
    let stopLoad = loadUntilReady(getChatCatalog, setCatalog);
    const reloadCatalog = () => {
      stopLoad();
      stopLoad = loadUntilReady(getChatCatalog, setCatalog);
    };
    const stopWatch = watchAccountsEvents(() => undefined, reloadCatalog);
    return () => {
      stopWatch();
      stopLoad();
    };
  }, [enabled]);

  React.useEffect(
    () =>
      loadUntilReady(getChatPrefs, (prefs) => {
        setFavorites(prefs.favorites);
        if (prefs.lastSelection && !pickedRef.current) setPreferred((prev) => ({ ...prev, ...prefs.lastSelection }));
        setPrefsReady(true);
      }),
    []
  );

  React.useEffect(() => {
    if (!prefsReady) return;
    const account = preferred.account === projectAccount ? null : preferred.account;
    postChatPrefs({ favorites, lastSelection: { ...preferred, account } }).catch(() => undefined);
  }, [favorites, preferred, projectAccount, prefsReady]);

  React.useEffect(() => {
    if (!started || !prefsReady || accountPinned) return;
    setPreferred(selection);
    setAccountPinned(true);
  }, [started, prefsReady, accountPinned, selection]);

  const adoptSelection = React.useCallback((update: (prev: ChatAgentSelection) => ChatAgentSelection) => {
    setPreferred(update);
    setAccountPinned(true);
  }, []);

  const changeSelection = React.useCallback(
    (patch: Partial<ChatAgentSelection>) => {
      if (patch.account !== undefined) setAccountPinned(true);
      else if (patch.provider && patch.provider !== preferred.provider) setAccountPinned(false);
      setPreferred((prev) => {
        const next = { ...prev, ...patch };
        if (patch.provider && patch.provider !== prev.provider) {
          next.account = defaultAccountFor(catalog, patch.provider);
          if (patch.model === undefined) next.model = null;
          if (patch.effort === undefined) next.effort = null;
        }
        return next;
      });
    },
    [catalog, preferred.provider]
  );

  const refreshModels = React.useCallback(async () => {
    const next = await refreshChatCatalog();
    if (next.providers.length) setCatalog(next);
    if (next.refreshError) throw new Error(next.refreshError);
  }, []);

  const toggleFavorite = React.useCallback((key: string) => {
    setFavorites((prev) => (prev.includes(key) ? prev.filter((f) => f !== key) : [...prev, key]));
  }, []);

  return { catalog, favorites, selection, prefsReady, refreshModels, toggleFavorite, adoptSelection, changeSelection };
};
