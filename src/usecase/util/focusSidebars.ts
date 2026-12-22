import type { DockSide } from '~/domain/interfaces/dock.interface';

export interface FocusSidebar {
  side: DockSide;
  open: boolean;
  toggle: () => void;
}

const listeners = new Set<() => void>();

let sidebars: FocusSidebar[] = [];

export const getFocusSidebars = (): FocusSidebar[] => sidebars;

export const setFocusSidebars = (next: FocusSidebar[]): void => {
  sidebars = next;
  listeners.forEach((fn) => fn());
};

export const subscribeFocusSidebars = (fn: () => void): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};
