import type { Rect } from '~/usecase/util/frameLayout';
import type { Spacing } from '~/usecase/util/reorderLayout';
import type { Tile, Frame, CanvasState } from '~/domain/interfaces/canvas.interface';
import type { ProjectPanelState, ProjectViewState } from '~/domain/interfaces/projectView.interface';

import { frameOf } from '~/usecase/util/frame';
import { buildProjectGroups } from '~/usecase/util/projectGroups';
import { projectRootPath, removeTileFromPanelState } from '~/usecase/util/projectLayout';
import { applyDeleteProject, deriveProjects, ensureProjectFrame, findProjectFrame } from '~/usecase/util/projects';
import { boundsOf, findFreeRect, growFrameDownPushingBelow } from '~/usecase/util/frameLayout';

export const stripTileFromProjectView = (
  projectView: ProjectViewState | undefined,
  tileId: string
): ProjectViewState | undefined => {
  if (!projectView) return undefined;
  const byProject: Record<string, ProjectPanelState> = {};
  for (const [projectId, panel] of Object.entries(projectView.byProject)) {
    byProject[projectId] = removeTileFromPanelState(panel, tileId);
  }
  return { ...projectView, byProject };
};

export interface SpaceMoveArgs {
  spacing: Spacing;
  source: CanvasState;
  target: CanvasState;
}

export interface SpaceMovePlan {
  source: CanvasState;
  target: CanvasState;
}

interface PlanTileMoveArgs extends SpaceMoveArgs {
  tileId: string;
}

export const planTileMove = ({ tileId, source, target, spacing }: PlanTileMoveArgs): SpaceMovePlan | null => {
  const tile = source.tiles.find((t) => t.id === tileId);
  if (!tile) return null;
  const zIndex = Math.max(0, ...target.tiles.map((t) => t.zIndex)) + 1;
  const tiles = [...target.tiles, { ...tile, zIndex }];
  const frames = tile.workspacePath
    ? ensureProjectFrame({ tiles, spacing, path: tile.workspacePath, frames: target.frames ?? [] }).frames
    : target.frames;
  return {
    source: {
      ...source,
      tiles: source.tiles.filter((t) => t.id !== tileId),
      projectView: stripTileFromProjectView(source.projectView, tileId)
    },
    target: { ...target, tiles, frames }
  };
};

interface ProjectLayout {
  tiles: Tile[];
  frames: Frame[];
}

interface JoinProjectArgs {
  frame: Frame;
  target: ProjectLayout;
  members: Tile[];
  outside: Tile[];
  spacing: Spacing;
}

const EMPTY_PROJECT_VIEW: ProjectViewState = { projects: [], activeProject: null, byProject: {} };

const shift = <T extends { x: number; y: number }>(item: T, dx: number, dy: number): T => ({ ...item, x: item.x + dx, y: item.y + dy });

const panelOf = (view: ProjectViewState | undefined, path: string): ProjectPanelState | undefined =>
  Object.entries(view?.byProject ?? {}).find(([key]) => projectRootPath(key).toLowerCase() === path.toLowerCase())?.[1];

const placeOnFreeSpot = ({ target, frame, members, outside }: JoinProjectArgs): ProjectLayout => {
  const moved = [...members, ...outside];
  const box = boundsOf([frame, ...moved], 0);
  const spot = findFreeRect({ width: box.width, height: box.height, near: box, obstacles: [...target.frames, ...target.tiles] });
  const dx = spot.x - box.x;
  const dy = spot.y - box.y;
  return {
    tiles: [...target.tiles, ...moved.map((tile) => shift(tile, dx, dy))],
    frames: [...target.frames, shift(frame, dx, dy)]
  };
};

const mergeIntoFrame = ({ target, frame, members, outside, spacing }: JoinProjectArgs): ProjectLayout => {
  const isMember = (tile: Tile): boolean => frameOf(target.frames, tile)?.id === frame.id;
  const clusters = [members, ...outside.map((tile) => [tile])].filter((cluster) => cluster.length > 0);
  const merged = clusters.reduce(
    ({ tiles, grown }, cluster) => {
      const box = boundsOf(cluster, 0);
      const plan = growFrameDownPushingBelow({ frame: grown, width: box.width, height: box.height, tiles, frames: [grown], spacing });
      return {
        grown: { ...grown, ...plan.frame },
        tiles: [...tiles, ...cluster.map((tile) => shift(tile, plan.x - box.x, plan.y - box.y))]
      };
    },
    { grown: frame, tiles: target.tiles.filter(isMember) }
  );
  const placed = placeOnFreeSpot({
    spacing,
    outside: [],
    frame: merged.grown,
    members: merged.tiles,
    target: { tiles: target.tiles.filter((tile) => !isMember(tile)), frames: target.frames.filter((f) => f.id !== frame.id) }
  });
  const landed = placed.frames.find((f) => f.id === frame.id) ?? merged.grown;
  return { tiles: placed.tiles, frames: target.frames.map((f) => (f.id === frame.id ? landed : f)) };
};

interface PlanProjectMoveArgs extends SpaceMoveArgs {
  frameId: string;
}

export const planProjectMove = ({ frameId, source, target, spacing }: PlanProjectMoveArgs): SpaceMovePlan | null => {
  const sourceFrames = source.frames ?? [];
  const targetFrames = target.frames ?? [];
  const frame = sourceFrames.find((f) => f.id === frameId);
  const projects = deriveProjects(sourceFrames, source.tiles);
  const group = buildProjectGroups({ projects, tiles: source.tiles, frames: sourceFrames }).find((g) => g.frameId === frameId);
  if (!frame || !group) return null;

  const movedIds = new Set([...group.tiles, ...group.outside].map((tile) => tile.id));
  const topZ = Math.max(0, ...target.tiles.map((tile) => tile.zIndex));
  const zIndexes = new Map(
    source.tiles
      .filter((tile) => movedIds.has(tile.id))
      .sort((a, b) => a.zIndex - b.zIndex)
      .map((tile, idx) => [tile.id, topZ + idx + 1])
  );
  const raise = (tile: Tile): Tile => ({ ...tile, zIndex: zIndexes.get(tile.id) ?? tile.zIndex });

  const left = applyDeleteProject({
    frameId,
    frames: sourceFrames,
    tiles: source.tiles.filter((tile) => !movedIds.has(tile.id)),
    projectView: source.projectView ?? EMPTY_PROJECT_VIEW
  });
  const leftView = [...movedIds].reduce<ProjectViewState | undefined>(stripTileFromProjectView, left.projectView);

  const path = frame.path ? projectRootPath(frame.path) : null;
  const existing = path ? findProjectFrame(targetFrames, path) : undefined;
  const join: JoinProjectArgs = {
    spacing,
    frame: existing ?? frame,
    members: group.tiles.map(raise),
    outside: group.outside.map(raise),
    target: { tiles: target.tiles, frames: targetFrames }
  };
  const joined = existing ? mergeIntoFrame(join) : placeOnFreeSpot(join);

  const targetView = target.projectView ?? EMPTY_PROJECT_VIEW;
  const nextProjects = deriveProjects(joined.frames, joined.tiles);
  const activeProject = path ? (nextProjects.find((p) => p.toLowerCase() === path.toLowerCase()) ?? null) : null;
  const panel = activeProject ? (panelOf(targetView, activeProject) ?? panelOf(source.projectView, activeProject)) : undefined;
  const landed: Rect = joined.frames.find((f) => f.id === join.frame.id) ?? join.frame;

  return {
    source: { ...source, tiles: left.tiles, frames: left.frames, projectView: source.projectView && leftView },
    target: {
      ...target,
      tiles: joined.tiles,
      frames: joined.frames,
      viewport: { ...target.viewport, centerX: landed.x + landed.width / 2, centerY: landed.y + landed.height / 2 },
      projectView: {
        projects: nextProjects,
        activeProject: activeProject ?? targetView.activeProject,
        byProject: activeProject && panel ? { ...targetView.byProject, [activeProject]: panel } : targetView.byProject
      }
    }
  };
};
