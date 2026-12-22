import React from 'react';

import { getSetting, setSetting } from '~/adapter/settings/settings.client';
import { STATUS_BAR_MEMORY_KEY } from '~/usecase/util/constants';

const listeners = new Set<() => void>();

let visible: boolean | null = null;

const read = (): boolean => {
  visible ??= getSetting<boolean>(STATUS_BAR_MEMORY_KEY, true);
  return visible;
};

const subscribe = (onChange: () => void): (() => void) => {
  listeners.add(onChange);
  return () => listeners.delete(onChange);
};

export const setMemoryVisible = (next: boolean): void => {
  visible = next;
  void setSetting(STATUS_BAR_MEMORY_KEY, next);
  listeners.forEach((l) => l());
};

export const toggleMemoryVisible = (): void => setMemoryVisible(!read());

export const useMemoryVisible = (): boolean => React.useSyncExternalStore(subscribe, read);
