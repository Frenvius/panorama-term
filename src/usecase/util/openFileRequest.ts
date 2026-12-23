export interface OpenFileRequest {
  root: string;
  path: string;
}

const EVENT = 'file:open';

export const requestOpenFile = (req: OpenFileRequest): void => {
  window.dispatchEvent(new CustomEvent<OpenFileRequest>(EVENT, { detail: req }));
};

export const onOpenFileRequest = (cb: (req: OpenFileRequest) => void): (() => void) => {
  const handler = (e: Event) => cb((e as CustomEvent<OpenFileRequest>).detail);
  window.addEventListener(EVENT, handler);
  return () => window.removeEventListener(EVENT, handler);
};
