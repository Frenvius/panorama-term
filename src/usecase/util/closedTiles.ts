import type { SpaceState } from '~/domain/interfaces/space.interface';

export const storedTileIds = (spaces: SpaceState[]): Set<string> =>
  new Set(spaces.flatMap((space) => space.state.tiles.map((tile) => tile.id)));

export const closedTileIds = (known: Set<string>, stored: Set<string>): string[] => [...known].filter((id) => !stored.has(id));
