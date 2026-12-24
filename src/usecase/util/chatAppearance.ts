import React from 'react';

import { getSetting, setSetting } from '~/adapter/settings/settings.client';

export type ChatAppearance = 'detailed' | 'chat';

const KEY = 'chatAppearance';
const EVENT = 'panorama-chat-appearance';

export const getChatAppearance = (): ChatAppearance => (getSetting<string>(KEY, 'chat') === 'detailed' ? 'detailed' : 'chat');

export const setChatAppearance = (appearance: ChatAppearance): void => {
  void setSetting(KEY, appearance);
  window.dispatchEvent(new Event(EVENT));
};

const subscribe = (listener: () => void): (() => void) => {
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
};

export const useChatAppearance = (): ChatAppearance => React.useSyncExternalStore(subscribe, getChatAppearance);
