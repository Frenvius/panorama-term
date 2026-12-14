import React from 'react';

let pendingTileId: string | null = null;
const listeners = new Set<(tileId: string) => void>();

export const requestTileFocus = (tileId: string): void => {
  pendingTileId = tileId;
  listeners.forEach((listener) => listener(tileId));
};

const consumeTileFocus = (tileId: string): boolean => {
  if (pendingTileId !== tileId) return false;
  pendingTileId = null;
  return true;
};

export const useTileFocusRequest = (tileId: string, active: boolean, focus: () => void): void => {
  const activeRef = React.useRef(active);
  activeRef.current = active;
  const focusRef = React.useRef(focus);
  focusRef.current = focus;

  React.useEffect(() => {
    const onRequest = (id: string) => {
      if (id === tileId && activeRef.current && consumeTileFocus(id)) requestAnimationFrame(() => focusRef.current());
    };
    listeners.add(onRequest);
    return () => {
      listeners.delete(onRequest);
    };
  }, [tileId]);

  React.useEffect(() => {
    if (active && consumeTileFocus(tileId)) requestAnimationFrame(() => focusRef.current());
  }, [active, tileId]);
};
