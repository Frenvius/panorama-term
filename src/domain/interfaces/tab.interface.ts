import type { CanvasState } from '~/domain/interfaces/canvas.interface';

export type TabMode = 'canvas' | 'project';

export interface TabState {
  id: string;
  name: string;
  mode?: TabMode;
  state: CanvasState;
}

export interface TabMeta {
  id: string;
  name: string;
  mode?: TabMode;
}

export interface TabsIndex {
  version: 1;
  activeTabId: string | null;
  order: string[];
}