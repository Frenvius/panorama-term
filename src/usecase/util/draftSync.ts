export interface DraftVersion {
  at: number;
  text: string;
}

export interface DraftSyncPort {
  load: () => Promise<DraftVersion>;
  apply: (text: string) => void;
  onChange: (version: DraftVersion) => void;
  save: (text: string) => Promise<{ at: number }>;
}

export interface DraftSync {
  pull: () => void;
  close: (flush: boolean) => void;
  edit: (text: string) => void;
  receive: (draft: DraftVersion) => void;
}

const SAVE_INTERVAL_MS = 300;

// Newest edit wins. While this side has unsaved typing, incoming drafts wait and never overwrite it.
export const createDraftSync = (port: DraftSyncPort, initial: DraftVersion): DraftSync => {
  let local = initial;
  let dirty = false;
  let saving = false;
  let missed = false;
  let closed = false;
  let flushing = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const update = (version: DraftVersion) => {
    local = version;
    port.onChange(version);
  };

  const save = async () => {
    clearTimeout(timer);
    timer = undefined;
    if (saving) return;
    saving = true;
    dirty = false;
    const sent = local.text;
    try {
      const { at } = await port.save(sent);
      if (!dirty && !closed) update({ text: sent, at });
    } catch (error) {
      console.warn('Could not share the draft', error);
    }
    saving = false;
    if (closed) {
      if (flushing && dirty) void save();
      return;
    }
    if (dirty) schedule();
    else if (missed) pull();
  };

  const schedule = () => {
    timer ??= setTimeout(() => void save(), SAVE_INTERVAL_MS);
  };

  const receive = (draft: DraftVersion) => {
    if (closed) return;
    if (dirty || saving) {
      missed = true;
      return;
    }
    if (draft.at <= local.at) return;
    const changed = draft.text !== local.text;
    update({ text: draft.text, at: draft.at });
    if (changed) port.apply(draft.text);
  };

  const reconcile = async () => {
    missed = false;
    try {
      const remote = await port.load();
      if (closed) return;
      const behind = remote.at <= local.at && remote.text !== local.text;
      if (behind && !dirty && !saving) void save();
      else receive(remote);
    } catch (error) {
      console.warn('Could not load the shared draft', error);
    }
  };

  const pull = () => void reconcile();

  const edit = (text: string) => {
    if (closed || text === local.text) return;
    dirty = true;
    update({ text, at: Math.max(Date.now(), local.at + 1) });
    if (text === '') void save();
    else schedule();
  };

  const close = (flush: boolean) => {
    closed = true;
    flushing = flush;
    clearTimeout(timer);
    if (flush && dirty) void save();
  };

  return { pull, edit, close, receive };
};
