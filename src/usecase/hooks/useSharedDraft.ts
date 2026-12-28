import type { DraftSync, DraftVersion } from '~/usecase/util/draftSync';

import React from 'react';

import { watchChatDrafts } from '~/adapter/ui/ui.client';
import { createDraftSync } from '~/usecase/util/draftSync';
import { getChatDraft, postChatDraft } from '~/adapter/chatSession/chatSession.client';

export const useSharedDraft = (tileId: string | null, onRemoteText: (text: string) => void) => {
  const syncRef = React.useRef<DraftSync | null>(null);
  const versionRef = React.useRef<DraftVersion>({ text: '', at: 0 });
  const onRemoteTextRef = React.useRef(onRemoteText);
  onRemoteTextRef.current = onRemoteText;

  React.useEffect(() => {
    if (tileId === null) return;
    const origin = crypto.randomUUID();
    const sync = createDraftSync(
      {
        load: () => getChatDraft(tileId),
        save: (text) => postChatDraft(tileId, text, origin),
        onChange: (version) => {
          versionRef.current = version;
        },
        apply: (text) => onRemoteTextRef.current(text)
      },
      versionRef.current
    );
    syncRef.current = sync;
    const unwatch = watchChatDrafts((event) => {
      if (event.tileId === tileId && event.origin !== origin) sync.receive({ text: event.text, at: event.at });
    }, sync.pull);
    sync.pull();
    return () => {
      unwatch();
      syncRef.current = null;
      sync.close(true);
    };
  }, [tileId]);

  const seed = (version: DraftVersion) => {
    versionRef.current = version;
  };
  const edit = (text: string) => syncRef.current?.edit(text);
  const editedAt = () => versionRef.current.at;

  return { seed, edit, editedAt };
};
