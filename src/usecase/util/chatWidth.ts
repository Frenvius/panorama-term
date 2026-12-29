import React from 'react';

import { getSetting, setSetting } from '~/adapter/settings/settings.client';

export type ChatWidth = 'centered' | 'full';

const KEY = 'chatWidth';
const EVENT = 'panorama-chat-width';

export const getChatWidth = (): ChatWidth => (getSetting<string>(KEY, 'centered') === 'full' ? 'full' : 'centered');

export const setChatWidth = (width: ChatWidth): void => {
  void setSetting(KEY, width);
  window.dispatchEvent(new Event(EVENT));
};

const subscribe = (listener: () => void): (() => void) => {
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
};

export const useChatWidth = (): ChatWidth => React.useSyncExternalStore(subscribe, getChatWidth);

export const useChatWide = (tileWide: boolean | undefined): boolean => {
  const width = useChatWidth();
  return tileWide ?? width === 'full';
};
