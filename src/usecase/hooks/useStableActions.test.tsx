import { afterAll, expect, test } from 'bun:test';
import { GlobalRegistrator } from '@happy-dom/global-registrator';

const ownsDom = !GlobalRegistrator.isRegistered;
if (ownsDom) GlobalRegistrator.register();
afterAll(async () => {
  if (ownsDom) await GlobalRegistrator.unregister();
});
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const { act } = await import('react');
const { createRoot } = await import('react-dom/client');
const { useStableActions } = await import('~/usecase/hooks/useStableActions');

test('keeps the same object and handlers across renders and calls the latest handler', () => {
  const seen: { onPick: (id: string) => void }[] = [];
  const picked: string[] = [];
  const Host = ({ tag }: { tag: string }) => {
    // A fresh closure each render, as an unmemoized handler would be.
    const actions = useStableActions({ onPick: (id: string) => void picked.push(`${tag}:${id}`) });
    seen.push(actions);
    return null;
  };
  const root = createRoot(document.createElement('div'));
  act(() => root.render(<Host tag="a" />));
  act(() => root.render(<Host tag="b" />));

  expect(seen.length).toBe(2);
  expect(seen[1]).toBe(seen[0]);
  expect(seen[1].onPick).toBe(seen[0].onPick);
  seen[0].onPick('x');
  expect(picked).toEqual(['b:x']);
  act(() => root.unmount());
});
