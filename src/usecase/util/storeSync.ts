export interface StoreChange {
  name: string;
  revision: number;
  origin: string | null;
}

export const shouldReload = (event: StoreChange, origin: string): boolean =>
  event.origin !== origin && (event.name === 'workspaces.json' || /^workspaces\/[^/]+\.json$/.test(event.name));

export const createDeferredReload = (reload: (names: string[]) => void) => {
  let down = false;
  const pending = new Set<string>();
  const flush = () => {
    if (down || !pending.size) return;
    const names = [...pending];
    pending.clear();
    reload(names);
  };
  return {
    start: () => {
      down = true;
    },
    end: () => {
      down = false;
      flush();
    },
    change: (name: string) => {
      pending.add(name);
      flush();
    }
  };
};

type Snapshot = { tiles: unknown; frames: unknown; view?: unknown };

// The viewport is part of the stored state only on the host; remote screens keep it as a local pref.
export const shouldPersist = (applied: Snapshot, current: Snapshot, remote = true): boolean =>
  applied.tiles !== current.tiles || applied.frames !== current.frames || (!remote && applied.view !== current.view);

// The release is reported after the whole pointerup dispatch, so the gesture's own handlers have
// committed their edit before a reload held back during the gesture can replace it.
export const listenPointerInteraction = (target: Window, start: (event: PointerEvent) => void, end: () => void): (() => void) => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const press = (event: PointerEvent) => {
    clearTimeout(timer);
    start(event);
  };
  const release = () => {
    clearTimeout(timer);
    timer = setTimeout(end, 0);
  };
  target.addEventListener('pointerdown', press, true);
  target.addEventListener('pointerup', release, true);
  target.addEventListener('pointercancel', release, true);
  target.addEventListener('blur', release);
  return () => {
    clearTimeout(timer);
    target.removeEventListener('pointerdown', press, true);
    target.removeEventListener('pointerup', release, true);
    target.removeEventListener('pointercancel', release, true);
    target.removeEventListener('blur', release);
  };
};
