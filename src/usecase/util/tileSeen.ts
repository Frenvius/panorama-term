import { getPref, setPref } from '~/usecase/util/prefs';

const SEEN_KEY = 'panorama:tileSeen';
const DEBOUNCE_MS = 1000;

const listeners = new Set<() => void>();
let seenMap: Record<string, number> = {};
let timer: ReturnType<typeof setTimeout> | undefined;

const loadFromPref = (): void => {
  try {
    const raw = getPref(SEEN_KEY);
    if (raw) seenMap = JSON.parse(raw) as Record<string, number>;
  } catch {}
};

loadFromPref();

const flush = (): void => {
  timer = undefined;
  setPref(SEEN_KEY, JSON.stringify(seenMap));
};

const schedule = (): void => {
  if (timer) clearTimeout(timer);
  timer = setTimeout(flush, DEBOUNCE_MS);
};

const notify = (): void => listeners.forEach((fn) => fn());

export const getSeenMap = (): Record<string, number> => seenMap;

export const subscribeSeenMap = (fn: () => void): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

export const markSeen = (id: string): void => {
  seenMap = { ...seenMap, [id]: Date.now() };
  schedule();
  notify();
};

export const markUnread = (id: string): void => {
  seenMap = { ...seenMap, [id]: 0 };
  schedule();
  notify();
};

export const isUnread = (id: string, at: number | undefined): boolean => {
  if (!at) return false;
  const seen = seenMap[id];
  if (seen === undefined) {
    seenMap = { ...seenMap, [id]: at };
    schedule();
    return false;
  }
  return at > seen;
};
