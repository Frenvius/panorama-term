import { expect, test } from 'bun:test';
import { createDeferredReload, shouldReload, shouldPersist, listenPointerInteraction } from './storeSync';

test('only changes from another screen affecting spaces trigger reload', () => {
  expect(shouldReload({ name: 'spaces/a.json', revision: 1, origin: 'other' }, 'self')).toBe(true);
  expect(shouldReload({ name: 'spaces.json', revision: 2, origin: null }, 'self')).toBe(true);
  expect(shouldReload({ name: 'spaces/a.json', revision: 3, origin: 'self' }, 'self')).toBe(false);
  expect(shouldReload({ name: 'tabs/a.json', revision: 4, origin: 'other' }, 'self')).toBe(false);
  expect(shouldReload({ name: 'tabs.json', revision: 5, origin: null }, 'self')).toBe(false);
  expect(shouldReload({ name: 'config.json', revision: 6, origin: 'other' }, 'self')).toBe(false);
});

test('coalesces changes during interaction and applies them on release', () => {
  const calls: string[][] = [];
  const sync = createDeferredReload((names) => calls.push(names));
  sync.start();
  sync.change('spaces/a.json');
  sync.change('spaces/a.json');
  sync.change('spaces.json');
  sync.change('*');
  expect(calls).toEqual([]);
  sync.end();
  expect(calls).toEqual([['spaces/a.json', 'spaces.json', '*']]);
  sync.end();
  expect(calls).toHaveLength(1);
});

test('applying a received snapshot does not persist it, on the host or on a remote screen', () => {
  const view = { zoom: 1 };
  const received = { tiles: [{ id: 'note', x: 10 }], frames: [], view };
  const applied = { ...received };
  expect(shouldPersist(applied, received, true)).toBe(false);
  expect(shouldPersist(applied, received, false)).toBe(false);
  expect(shouldPersist(applied, { ...received, tiles: [{ id: 'note', x: 20 }] })).toBe(true);
  expect(shouldPersist(applied, { ...received, frames: [{}] })).toBe(true);
});

test('a moved viewport is persisted only where the store holds it', () => {
  const state = { tiles: [], frames: [], view: { zoom: 1 } };
  const panned = { ...state, view: { zoom: 2 } };
  expect(shouldPersist(state, panned, false)).toBe(true);
  expect(shouldPersist(state, panned, true)).toBe(false);
});

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

test('pointer listeners end interactions after release and are removed together', async () => {
  const target = new EventTarget();
  const calls: string[] = [];
  const stop = listenPointerInteraction(
    target as Window,
    () => calls.push('start'),
    () => calls.push('end')
  );
  target.dispatchEvent(new Event('pointerdown'));
  target.dispatchEvent(new Event('pointercancel'));
  expect(calls).toEqual(['start']);
  await tick();
  target.dispatchEvent(new Event('blur'));
  await tick();
  stop();
  target.dispatchEvent(new Event('pointerdown'));
  target.dispatchEvent(new Event('pointerup'));
  await tick();
  expect(calls).toEqual(['start', 'end', 'end']);
});

test('a reload held during a gesture runs only after the gesture commits its edit', async () => {
  const target = new EventTarget();
  const calls: string[] = [];
  const sync = createDeferredReload(() => calls.push('reload'));
  listenPointerInteraction(target as Window, () => sync.start(), () => sync.end());
  target.addEventListener('pointerup', () => calls.push('commit'));
  target.dispatchEvent(new Event('pointerdown'));
  sync.change('workspaces/a.json');
  target.dispatchEvent(new Event('pointerup'));
  await tick();
  expect(calls).toEqual(['commit', 'reload']);
});

test('a new press before the release fires keeps reloads held', async () => {
  const target = new EventTarget();
  const calls: string[] = [];
  const sync = createDeferredReload(() => calls.push('reload'));
  listenPointerInteraction(target as Window, () => sync.start(), () => sync.end());
  target.dispatchEvent(new Event('pointerdown'));
  target.dispatchEvent(new Event('pointerup'));
  target.dispatchEvent(new Event('pointerdown'));
  sync.change('workspaces/a.json');
  await tick();
  expect(calls).toEqual([]);
});
