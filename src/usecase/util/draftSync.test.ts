import type { DraftVersion } from './draftSync';

import { expect, test } from 'bun:test';

import { createDraftSync } from './draftSync';

const AFTER_SAVE_MS = 350;

const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

const server = (initial: DraftVersion) => {
  const state = { draft: initial, saves: [] as string[], online: true };
  const device = (local: DraftVersion) => {
    const seen = { text: local.text, version: local };
    const sync = createDraftSync(
      {
        load: async () => {
          if (!state.online) throw new Error('offline');
          return state.draft;
        },
        save: async (text) => {
          if (!state.online) throw new Error('offline');
          state.saves.push(text);
          state.draft = { text, at: Math.max(Date.now(), state.draft.at + 1) };
          return { at: state.draft.at };
        },
        apply: (text) => {
          seen.text = text;
        },
        onChange: (version) => {
          seen.version = version;
        }
      },
      local
    );
    const type = (text: string) => {
      seen.text = text;
      sync.edit(text);
    };
    return { seen, sync, type };
  };
  return { state, device };
};

test('typing on one side reaches the other, and clearing goes out at once', async () => {
  const { state, device } = server({ text: '', at: 0 });
  const desktop = device({ text: '', at: 0 });
  const phone = device({ text: '', at: 0 });
  desktop.type('h');
  desktop.type('hi ');
  await settle(AFTER_SAVE_MS);
  expect(state.saves).toEqual(['hi ']);
  phone.sync.receive(state.draft);
  expect(phone.seen.text).toBe('hi ');
  phone.type('');
  await settle();
  expect(state.saves).toEqual(['hi ', '']);
});

test('an incoming draft never replaces unsaved typing', async () => {
  const { state, device } = server({ text: '', at: 0 });
  const phone = device({ text: '', at: 0 });
  phone.type('mine');
  phone.sync.receive({ text: 'theirs', at: Date.now() + 1000 });
  expect(phone.seen.text).toBe('mine');
  await settle(AFTER_SAVE_MS);
  expect(phone.seen.text).toBe('mine');
  expect(state.draft.text).toBe('mine');
});

test('opening takes the newest version, whichever side has it', async () => {
  const { state, device } = server({ text: 'server', at: 50 });
  const stale = device({ text: 'old', at: 10 });
  stale.sync.pull();
  await settle();
  expect(stale.seen.text).toBe('server');
  const offline = device({ text: 'written offline', at: 90 });
  offline.sync.pull();
  await settle();
  expect(state.draft.text).toBe('written offline');
  expect(offline.seen.version).toEqual(state.draft);
});

test('typing while offline is shared after reconnecting', async () => {
  const warn = console.warn;
  console.warn = () => {};
  const { state, device } = server({ text: '', at: 0 });
  const phone = device({ text: '', at: 0 });
  state.online = false;
  phone.type('later');
  await settle(AFTER_SAVE_MS);
  console.warn = warn;
  state.online = true;
  phone.sync.pull();
  await settle();
  expect(state.draft.text).toBe('later');
});

test('closing sends what is still waiting', async () => {
  const { state, device } = server({ text: '', at: 0 });
  const phone = device({ text: '', at: 0 });
  phone.type('half a sent');
  phone.sync.close(true);
  await settle();
  expect(state.draft.text).toBe('half a sent');
});
