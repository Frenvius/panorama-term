import { getChatPrefs, postChatPrefs } from '~/adapter/chatSession/chatSession.client';

let lastSave: Promise<void> = Promise.resolve();

export const saveRemoteControl = (enabled: boolean): Promise<void> => {
  lastSave = lastSave.catch(() => undefined).then(() => postChatPrefs({ remoteControl: enabled }));
  return lastSave;
};

export const loadRemoteControl = async (): Promise<boolean> => {
  await lastSave.catch(() => undefined);
  const prefs = await getChatPrefs();
  return prefs.remoteControl ?? true;
};
