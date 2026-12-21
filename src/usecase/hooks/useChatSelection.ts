import type { ChatAgentSelection, ChatCatalog, ChatProvider } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import { watchAccountsEvents } from '~/adapter/ui/ui.client';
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
  enabled: boolean;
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

export const useChatSelection = ({ enabled, initial }: UseChatSelectionParams) => {
  const [catalog, setCatalog] = React.useState<ChatCatalog | null>(null);
  const [favorites, setFavorites] = React.useState<string[]>([]);
  const [selection, setSelection] = React.useState<ChatAgentSelection>(initial ?? DEFAULT_SELECTION);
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
        if (prefs.lastSelection && !pickedRef.current) setSelection((prev) => ({ ...prev, ...prefs.lastSelection }));
        setPrefsReady(true);
      }),
    []
  );

  React.useEffect(() => {
    if (!prefsReady) return;
    postChatPrefs({ favorites, lastSelection: selection }).catch(() => undefined);
  }, [favorites, selection, prefsReady]);

  const changeSelection = React.useCallback(
    (patch: Partial<ChatAgentSelection>) => {
      setSelection((prev) => {
        const next = { ...prev, ...patch };
        if (patch.provider && patch.provider !== prev.provider) {
          next.account = defaultAccountFor(catalog, patch.provider);
          if (patch.model === undefined) next.model = null;
          if (patch.effort === undefined) next.effort = null;
        }
        return next;
      });
    },
    [catalog]
  );

  const refreshModels = React.useCallback(async () => {
    const next = await refreshChatCatalog();
    if (next.providers.length) setCatalog(next);
    if (next.refreshError) throw new Error(next.refreshError);
  }, []);

  const toggleFavorite = React.useCallback((key: string) => {
    setFavorites((prev) => (prev.includes(key) ? prev.filter((f) => f !== key) : [...prev, key]));
  }, []);

  return { catalog, favorites, selection, prefsReady, setSelection, refreshModels, toggleFavorite, changeSelection };
};
