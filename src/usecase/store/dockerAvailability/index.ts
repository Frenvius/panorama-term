import { dockerAvailable } from '~/adapter/docker/docker.client';

type Listener = () => void;

const listeners = new Set<Listener>();
let available = false;
let probed = false;

const probe = (): void => {
  if (probed) return;
  probed = true;
  dockerAvailable()
    .catch(() => false)
    .then((result) => {
      if (result === available) return;
      available = result;
      listeners.forEach((fn) => fn());
    });
};

export const getDockerAvailable = (): boolean => available;

export const subscribeDockerAvailable = (fn: Listener): (() => void) => {
  probe();
  listeners.add(fn);
  return () => listeners.delete(fn);
};
