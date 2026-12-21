export interface ChatFirstPrompt {
  text: string;
  images: string[];
}

const pending = new Map<string, ChatFirstPrompt>();

export const queueFirstPrompt = (tileId: string, prompt: ChatFirstPrompt): void => {
  pending.set(tileId, prompt);
};

export const deliverFirstPrompt = (tileId: string, send: (text: string, images: string[]) => boolean): void => {
  const prompt = pending.get(tileId);
  if (prompt && send(prompt.text, prompt.images)) pending.delete(tileId);
};
