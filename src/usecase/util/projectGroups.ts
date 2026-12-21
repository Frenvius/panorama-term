import type { Tile, Frame } from '~/domain/interfaces/canvas.interface';
import type { ProjectGroup } from '~/domain/interfaces/projectGroup.interface';

import { frameOf } from '~/usecase/util/frame';
import { normalizeProjectPath, projectName, tileProject, tileCandidatePath } from '~/usecase/util/projectLayout';

interface BuildProjectGroupsArgs {
  frames: Frame[];
  tiles: Tile[];
  projects: string[];
}

export const dominantProject = (tiles: Tile[], projects: string[]): string | null => {
  const freq = new Map<string, number>();
  for (const tile of tiles) {
    const proj = tileProject(tile, projects);
    if (proj !== null) freq.set(proj, (freq.get(proj) ?? 0) + 1);
  }
  let best: string | null = null;
  let bestCount = 0;
  for (const [proj, count] of freq) {
    if (count > bestCount) {
      best = proj;
      bestCount = count;
    }
  }
  return best;
};

export const buildProjectGroups = ({ frames, tiles, projects }: BuildProjectGroupsArgs): ProjectGroup[] => {
  const seen = new Set<string>();
  tiles = tiles.filter((tile) => {
    if (seen.has(tile.id)) return false;
    seen.add(tile.id);
    return true;
  });
  const frameGroups: ProjectGroup[] = [];
  const frameGroupPathIndex = new Map<string, ProjectGroup>();

  for (const frame of frames) {
    const memberTiles = tiles.filter((t) => frameOf(frames, t)?.id === frame.id);

    const path = frame.path ? normalizeProjectPath(frame.path) || null : null;

    const drifted: string[] = [];
    if (path !== null) {
      const normPathLower = path.toLowerCase();
      for (const tile of memberTiles) {
        if (!tileCandidatePath(tile)) continue;
        const proj = tileProject(tile, projects);
        if (proj === null || proj.toLowerCase() !== normPathLower) drifted.push(tile.id);
      }
    }

    const title = frame.title || (path ? projectName(path) : '') || 'Project';

    const group: ProjectGroup = {
      key: `frame:${frame.id}`,
      kind: 'frame',
      title,
      path,
      frameId: frame.id,
      tiles: memberTiles,
      outside: [],
      drifted
    };
    frameGroups.push(group);

    if (path !== null) {
      const key = path.toLowerCase();
      if (!frameGroupPathIndex.has(key)) frameGroupPathIndex.set(key, group);
    }
  }

  let looseGroup: ProjectGroup | null = null;

  for (const tile of tiles) {
    if (frameOf(frames, tile) !== null) continue;
    const proj = tileProject(tile, projects);

    if (proj !== null) {
      const projLower = proj.toLowerCase();
      const frameGroup = frameGroupPathIndex.get(projLower);
      if (frameGroup) {
        frameGroup.outside.push(tile);
        continue;
      }
    }

    if (!looseGroup) {
      looseGroup = { key: 'loose', kind: 'loose', title: 'Loose', path: null, frameId: null, tiles: [], outside: [], drifted: [] };
    }
    looseGroup.tiles.push(tile);
  }

  const result: ProjectGroup[] = [...frameGroups];
  if (looseGroup) result.push(looseGroup);

  return result;
};

export const groupPathResolver = (groups: ProjectGroup[]): ((tile: Tile) => string | null) => {
  const pathByTile = new Map<string, string>();
  for (const group of groups) {
    if (group.kind !== 'frame' || !group.path) continue;
    for (const tile of [...group.tiles, ...group.outside]) pathByTile.set(tile.id, group.path);
  }
  return (tile) => pathByTile.get(tile.id) ?? null;
};

export const tileOwnerResolver = (args: BuildProjectGroupsArgs): ((tile: Tile) => string | null) => {
  const fromGroups = groupPathResolver(buildProjectGroups(args));
  return (tile) => fromGroups(tile) ?? tileProject(tile, args.projects);
};

export const orderProjectChildren = <T extends { id: string }>(children: T[], saved: string[]): T[] => {
  const byId = new Map(children.map((child) => [child.id, child]));
  const ordered: T[] = [];
  for (const id of saved) {
    const child = byId.get(id);
    if (child) { ordered.push(child); byId.delete(id); }
  }
  return [...ordered, ...byId.values()];
};
