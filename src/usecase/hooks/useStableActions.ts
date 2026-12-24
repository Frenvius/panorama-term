import React from 'react';

type Actions = Record<string, (...args: never[]) => unknown>;

// Keeps the same object and the same function per key for the component's whole life, while every
// call still runs the handler from the latest render. Consumers that memoize on these handlers, or
// a context that carries them, stay put when the owner re-renders for unrelated reasons.
export const useStableActions = <T extends Actions>(actions: T): T => {
  const latest = React.useRef(actions);
  latest.current = actions;
  const stable = React.useRef<Partial<T>>({});
  for (const key of Object.keys(actions) as (keyof T)[]) {
    if (stable.current[key]) continue;
    stable.current[key] = ((...args: never[]) => latest.current[key](...args)) as T[keyof T];
  }
  return stable.current as T;
};
