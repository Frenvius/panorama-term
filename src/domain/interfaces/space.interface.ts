import type { CanvasState } from '~/domain/interfaces/canvas.interface';

export type SpaceMode = 'canvas' | 'project';

export interface SpaceState {
  id: string;
  name: string;
  mode?: SpaceMode;
  state: CanvasState;
}

export interface SpaceMeta {
  id: string;
  name: string;
  mode?: SpaceMode;
}

export interface SpacesIndex {
  version: 1;
  activeSpaceId: string | null;
  order: string[];
}
