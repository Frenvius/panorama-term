import type { Spacing } from '~/usecase/util/reorderLayout';
import type { ProjectViewState } from '~/domain/interfaces/projectView.interface';
import type { Tile, Frame, CanvasState } from '~/domain/interfaces/canvas.interface';

import { frameOf, withFramePatched } from '~/usecase/util/frame';
import { dominantProject } from '~/usecase/util/projectGroups';
import { createId as defaultCreateId } from '~/usecase/util/id';
import { findFreeRect, planGroupFrame, placeTileInFrame, growFrameDownPushingBelow } from '~/usecase/util/frameLayout';
import { fitTermSize } from '~/usecase/util/termGrid';
import { FRAME_WIDTH, FRAME_HEIGHT, FRAME_COLOR, FRAME_BAR_SPACE } from '~/usecase/util/constants';
import {
  DEFAULT_PROJECT,
  projectName,
  tileProject,
  projectRootPath,
  tileCandidatePath,
  normalizeProjectPath
} from '~/usecase/util/projectLayout';

const rectsOverlap = (
  a: { x: number; y: number; width: number; height: number },
  b: { x: number; y: number; width: number; height: number }
): boolean => a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;

const DEFAULT_FRAME_TITLES = new Set(['Frame', 'Group', 'Project']);

export const isDefaultFrameTitle = (title: string): boolean => DEFAULT_FRAME_TITLES.has(title);

export const sharedProjectPath = (tiles: Tile[], projects: string[]): string | null => {
  let shared: string | null = null;
  for (const tile of tiles) {
    if (!tileCandidatePath(tile)) continue;
    const path = tileProject(tile, projects) ?? projectRootPath(tile.workspacePath ?? tile.folderPath ?? tile.cwd ?? '');
    if (!path || path === DEFAULT_PROJECT) return null;
    if (shared && shared.toLowerCase() !== path.toLowerCase()) return null;
    shared ??= path;
  }
  return shared;
};

export const projectPaths = (frames: Frame[]): string[] => {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const frame of frames) {
    if (!frame.path) continue;
    const norm = projectRootPath(frame.path);
    if (!norm || norm === DEFAULT_PROJECT) continue;
    const key = norm.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    result.push(norm);
  }
  return result;
};

export const findProjectFrame = (frames: Frame[], path: string): Frame | undefined => {
  const norm = projectRootPath(path).toLowerCase();
  return frames.find((f) => f.path && projectRootPath(f.path).toLowerCase() === norm);
};

export const deriveProjects = (frames: Frame[], tiles: Tile[]): string[] => {
  const seen = new Set<string>();
  const result: string[] = [];

  const add = (raw: string | undefined): void => {
    if (!raw) return;
    const norm = projectRootPath(raw);
    if (!norm) return;
    const key = norm.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    result.push(norm);
  };

  for (const frame of frames) {
    if (frame.path) add(frame.path);
  }

  if (result.length === 0 && tiles.length > 0) add(DEFAULT_PROJECT);

  if (result.length > 1 && seen.has(DEFAULT_PROJECT)) {
    const realProjects = result.filter((p) => p !== DEFAULT_PROJECT);
    const usedDefault = tiles.some(
      (t) =>
        tileProject(t, result) === DEFAULT_PROJECT &&
        (t.workspacePath === DEFAULT_PROJECT || t.cwd === DEFAULT_PROJECT)
    );
    if (!usedDefault) result.splice(0, result.length, ...realProjects);
  }

  return result;
};

export interface ProjectSizing {
  width: number;
  height: number;
  match: boolean;
}

const PROJECT_GAP = 16;

const nearestFirst = (frames: Frame[], near: { x: number; y: number }): Frame[] => {
  const distance = (f: Frame): number => Math.hypot(f.x + f.width / 2 - near.x, f.y + f.height / 2 - near.y);
  return [...frames].sort((a, b) => distance(a) - distance(b));
};

// the title bar hangs above the frame, so it takes part in collisions
const withTitleBar = <T extends { y: number; height: number }>(rect: T): T => ({
  ...rect,
  y: rect.y - FRAME_BAR_SPACE,
  height: rect.height + FRAME_BAR_SPACE
});

const newProjectSize = (projects: Frame[], frames: Frame[], tiles: Tile[], sizing: ProjectSizing): { width: number; height: number } => {
  // an empty project was never laid out, so its size is not a pattern to follow
  const model = sizing.match ? projects.find((f) => tiles.some((t) => frameOf(frames, t)?.id === f.id)) : undefined;
  return { width: model?.width ?? sizing.width, height: model?.height ?? sizing.height };
};

const besideProject = (
  projects: Frame[],
  obstacles: { x: number; y: number; width: number; height: number }[],
  size: { width: number; height: number },
  gap: number,
  toward?: { x: number; y: number }
): { x: number; y: number } | null => {
  const gapY = gap + FRAME_BAR_SPACE;
  const distance = (spot: { x: number; y: number }, to: { x: number; y: number }): number =>
    Math.hypot(spot.x + size.width / 2 - to.x, spot.y + size.height / 2 - to.y);
  for (const f of projects) {
    const spots = [
      { x: f.x + f.width + gap, y: f.y },
      { x: f.x - size.width - gap, y: f.y },
      { x: f.x, y: f.y + f.height + gapY },
      { x: f.x, y: f.y - size.height - gapY }
    ];
    if (toward) spots.sort((a, b) => distance(a, toward) - distance(b, toward));
    const free = spots.find((spot) => !obstacles.some((ob) => rectsOverlap(withTitleBar({ ...spot, ...size }), ob)));
    if (free) return free;
  }
  return null;
};

interface PlanProjectFrameArgs {
  frames: Frame[];
  tiles: Tile[];
  path: string;
  near?: { x: number; y: number };
  // use the free side closest to `near` instead of trying right first
  nearestSide?: boolean;
  sizing?: ProjectSizing;
  spacing: Spacing;
}

export const planProjectFrame = ({
  frames,
  tiles,
  path,
  near,
  nearestSide,
  sizing,
  spacing
}: PlanProjectFrameArgs): { x: number; y: number; width: number; height: number } => {
  const pathNorm = projectRootPath(path).toLowerCase();
  const projectTiles = tiles.filter(
    (t) => t.workspacePath && projectRootPath(t.workspacePath).toLowerCase() === pathNorm
  );

  if (projectTiles.length > 0) {
    const plan = planGroupFrame({ groupTiles: projectTiles, allTiles: tiles, frames, spacing });
    if (plan.kind === 'wrap' && !frames.some((f) => rectsOverlap(plan.rect, f))) return plan.rect;
  }

  const centroid =
    projectTiles.length > 0
      ? {
          x: projectTiles.reduce((s, t) => s + t.x + t.width / 2, 0) / projectTiles.length,
          y: projectTiles.reduce((s, t) => s + t.y + t.height / 2, 0) / projectTiles.length
        }
      : near ?? { x: 0, y: 0 };

  if (sizing) {
    const gap = Math.max(spacing.gap, PROJECT_GAP);
    const obstacles = [...frames.map(withTitleBar), ...tiles];
    const projects = nearestFirst(frames.filter((f) => f.path), centroid);
    const size = newProjectSize(projects, frames, tiles, sizing);
    const beside = projectTiles.length > 0 ? null : besideProject(projects, obstacles, size, gap, nearestSide ? centroid : undefined);
    if (beside) return { ...beside, ...size };
    const free = findFreeRect({ ...withTitleBar({ ...size, y: 0 }), gap, obstacles, near: { x: centroid.x, y: centroid.y - FRAME_BAR_SPACE } });
    return { x: free.x, y: free.y + FRAME_BAR_SPACE, ...size };
  }

  const { x, y } = findFreeRect({ width: FRAME_WIDTH, height: FRAME_HEIGHT, near: centroid, obstacles: frames });
  return { x, y, width: FRAME_WIDTH, height: FRAME_HEIGHT };
};

interface FitTermInFrameArgs {
  cellW: number;
  spacing: Spacing;
  size: { width: number; height: number };
  frame: { width: number; height: number };
}

export const fitTermInFrame = ({ size, frame, spacing, cellW }: FitTermInFrameArgs): { width: number; height: number } =>
  fitTermSize(size, { width: frame.width - 2 * spacing.pad, height: frame.height - 2 * spacing.pad }, cellW);

interface MakeRoomArgs {
  frame: Frame;
  tiles: Tile[];
  frames: Frame[];
  grown: { x: number; y: number; width: number; height: number };
}

// Grows a frame right and down, shifting whatever is past each edge by the same amount: gaps are kept
// and tiles travel with the project that holds them.
const growMakingRoom = ({ frame, grown, tiles, frames }: MakeRoomArgs): { frames: Frame[]; tiles: Tile[] } => {
  const right = frame.x + frame.width;
  const bottom = frame.y + frame.height;
  const dx = grown.x + grown.width - right;
  const dy = grown.y + grown.height - bottom;
  const shift = <T extends { x: number; y: number }>(item: T, box: { x: number; y: number }): T => ({
    ...item,
    x: item.x + (box.x >= right ? dx : 0),
    y: item.y + (box.y >= bottom ? dy : 0)
  });
  return {
    frames: frames.map((f) => (f.id === frame.id ? { ...f, ...grown } : shift(f, f))),
    tiles: tiles.map((t) => {
      const owner = frameOf(frames, t);
      return owner?.id === frame.id ? t : shift(t, owner ?? t);
    })
  };
};

interface OpenProjectArgs {
  path: string;
  tiles: Tile[];
  frames: Frame[];
  spacing: Spacing;
  cellW: number;
  nearestSide?: boolean;
  sizing: ProjectSizing;
  createId?: () => string;
  near: { x: number; y: number };
  tile: Pick<Tile, 'id' | 'type' | 'cwd' | 'width' | 'height'>;
}

export const openProjectWithTile = ({
  path,
  tile,
  near,
  tiles,
  cellW,
  nearestSide,
  frames,
  sizing,
  spacing,
  createId = defaultCreateId
}: OpenProjectArgs): { frames: Frame[]; tiles: Tile[]; frameId: string } => {
  let size = { width: tile.width, height: tile.height };
  let frame = findProjectFrame(frames, path);
  let nextFrames = frames;
  if (!frame) {
    const rect = planProjectFrame({ frames, tiles, path, near, nearestSide, sizing, spacing });
    frame = { ...rect, id: createId(), title: projectName(path), color: FRAME_COLOR, path };
    nextFrames = [...frames, frame];
    size = fitTermInFrame({ size, frame, spacing, cellW });
  }
  const frameId = frame.id;
  const target = frame;
  const obstacles = [
    ...nextFrames.filter((f) => f.id !== frameId).map(withTitleBar),
    ...tiles.filter((t) => !frameOf(nextFrames, t))
  ];
  const place = () => {
    const spot = placeTileInFrame({ frame: target, ...size, tiles, frames: nextFrames, spacing });
    const grown = spot.frame;
    const covers = grown !== null && obstacles.some((ob) => rectsOverlap(withTitleBar(grown), ob) && !rectsOverlap(withTitleBar(target), ob));
    return covers ? { ...spot, fitted: false } : spot;
  };
  const zIndex = tiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;

  let placed = place();
  if (!placed.fitted && size.width > frame.width - 2 * spacing.pad) {
    // boxed in: narrow the terminal before pushing the neighbors away
    const { width } = fitTermInFrame({ size, frame, spacing, cellW });
    size = { ...size, width };
    placed = place();
  }
  if (placed.fitted) {
    if (placed.frame) nextFrames = withFramePatched(nextFrames, frameId, placed.frame);
    return { frameId, frames: nextFrames, tiles: [...tiles, { ...tile, ...size, x: placed.x, y: placed.y, zIndex }] };
  }

  const plan = growFrameDownPushingBelow({ frame, ...size, tiles, frames: nextFrames, spacing });
  const room = growMakingRoom({ frame, grown: plan.frame, tiles, frames: nextFrames });
  return { frameId, frames: room.frames, tiles: [...room.tiles, { ...tile, ...size, x: plan.x, y: plan.y, zIndex }] };
};

interface EnsureProjectFrameArgs {
  frames: Frame[];
  tiles: Tile[];
  path: string;
  spacing: Spacing;
  sizing?: ProjectSizing;
  createId?: () => string;
}

export const ensureProjectFrame = ({
  frames,
  tiles,
  path,
  sizing,
  spacing,
  createId = defaultCreateId
}: EnsureProjectFrameArgs): { frames: Frame[]; frameId: string; created: boolean } => {
  const existing = findProjectFrame(frames, path);
  if (existing) return { frames, frameId: existing.id, created: false };

  const rect = planProjectFrame({ frames, tiles, path, sizing, spacing });
  const id = createId();
  const norm = projectRootPath(path);
  const frame: Frame = {
    id,
    x: rect.x,
    y: rect.y,
    width: rect.width,
    height: rect.height,
    title: projectName(norm),
    color: FRAME_COLOR,
    path: norm
  };
  return { frames: [...frames, frame], frameId: id, created: true };
};

export const migrateProjectFrames = (
  state: CanvasState,
  spacing: Spacing
): { state: CanvasState; changed: boolean } => {
  const tiles = state.tiles ?? [];
  const { projectView } = state;
  let nextFrames = [...(state.frames ?? [])];
  let changed = false;

  const seen = new Set<string>();
  const allPaths: string[] = [];
  const addPath = (raw: string | undefined): void => {
    if (!raw) return;
    const norm = projectRootPath(raw);
    if (!norm || norm === DEFAULT_PROJECT) return;
    const key = norm.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    allPaths.push(norm);
  };

  for (const p of projectView?.projects ?? []) addPath(p);
  for (const t of tiles) {
    if (t.workspacePath) addPath(t.workspacePath);
  }

  for (let i = 0; i < nextFrames.length; i++) {
    const frame = nextFrames[i]!;
    if (frame.path) continue;
    const memberTiles = tiles.filter((t) => frameOf(nextFrames, t)?.id === frame.id);
    const dominant = dominantProject(memberTiles, allPaths);
    if (!dominant) continue;
    const taken = nextFrames.some(
      (f, j) => j !== i && f.path && projectRootPath(f.path).toLowerCase() === dominant.toLowerCase()
    );
    if (taken) continue;
    nextFrames = nextFrames.map((f, j) => (j === i ? { ...f, path: dominant } : f));
    changed = true;
  }

  const pathSeen = new Set<string>();
  nextFrames = nextFrames.map((f) => {
    if (!f.path) return f;
    const key = projectRootPath(f.path).toLowerCase();
    if (pathSeen.has(key)) {
      changed = true;
      const { path: _path, ...rest } = f;
      return rest as Frame;
    }
    pathSeen.add(key);
    return f;
  });

  for (const p of allPaths) {
    const norm = projectRootPath(p);
    const key = norm.toLowerCase();
    if (nextFrames.some((f) => f.path && projectRootPath(f.path).toLowerCase() === key)) continue;
    const result = ensureProjectFrame({ frames: nextFrames, tiles, path: p, spacing });
    if (result.created) {
      nextFrames = result.frames;
      changed = true;
    }
  }

  const derived = deriveProjects(nextFrames, tiles);
  const prevProjects = projectView?.projects ?? [];
  if (
    derived.length !== prevProjects.length ||
    derived.some((p, i) => p.toLowerCase() !== (prevProjects[i] ?? '').toLowerCase())
  ) {
    changed = true;
  }

  if (!changed) return { state, changed: false };

  const nextState: CanvasState = {
    ...state,
    frames: nextFrames,
    projectView: {
      ...projectView,
      projects: derived,
      activeProject: projectView?.activeProject ?? (derived[0] ?? null),
      byProject: projectView?.byProject ?? {}
    }
  };
  return { state: nextState, changed: true };
};

export const reorderFramesByPaths = (frames: Frame[], paths: string[]): Frame[] => {
  const pathFrameIndices = frames.map((f, i) => ({ f, i })).filter(({ f }) => !!f.path).map(({ i }) => i);
  if (pathFrameIndices.length === 0) return frames;

  const pathToFrame = new Map<string, Frame>();
  for (const frame of frames) {
    if (!frame.path) continue;
    const key = projectRootPath(frame.path).toLowerCase();
    if (!pathToFrame.has(key)) pathToFrame.set(key, frame);
  }

  const orderedPathFrames: Frame[] = [];
  const usedKeys = new Set<string>();

  for (const p of paths) {
    const key = projectRootPath(p).toLowerCase();
    const frame = pathToFrame.get(key);
    if (frame && !usedKeys.has(key)) {
      orderedPathFrames.push(frame);
      usedKeys.add(key);
    }
  }

  for (const frame of frames) {
    if (!frame.path) continue;
    const key = projectRootPath(frame.path).toLowerCase();
    if (!usedKeys.has(key)) {
      orderedPathFrames.push(frame);
      usedKeys.add(key);
    }
  }

  const result = [...frames];
  for (let i = 0; i < pathFrameIndices.length; i++) {
    const slotIdx = pathFrameIndices[i]!;
    if (orderedPathFrames[i]) result[slotIdx] = orderedPathFrames[i]!;
  }
  return result;
};

interface ApplySetProjectFolderArgs {
  frames: Frame[];
  tiles: Tile[];
  projectView: ProjectViewState;
  frameId: string;
  path: string;
}

interface ApplySetProjectFolderResult {
  frames: Frame[];
  tiles: Tile[];
  projectView: ProjectViewState;
  conflict: Frame | null;
}

export const applySetProjectFolder = ({
  frames,
  tiles,
  projectView,
  frameId,
  path
}: ApplySetProjectFolderArgs): ApplySetProjectFolderResult => {
  const norm = projectRootPath(path);
  if (!norm) return { frames, tiles, projectView, conflict: null };

  const conflict =
    frames.find((f) => f.id !== frameId && f.path && projectRootPath(f.path).toLowerCase() === norm.toLowerCase()) ??
    null;
  if (conflict) return { frames, tiles, projectView, conflict };

  const targetFrame = frames.find((f) => f.id === frameId);
  if (!targetFrame) return { frames, tiles, projectView, conflict: null };

  const oldPath = targetFrame.path ? projectRootPath(targetFrame.path) : null;
  const oldTitle = targetFrame.title;
  const shouldRetitle =
    isDefaultFrameTitle(oldTitle) ||
    (oldPath != null && oldTitle === projectName(oldPath));
  const newTitle = shouldRetitle ? projectName(norm) : oldTitle;

  const nextFrames = frames.map((f) => (f.id === frameId ? { ...f, path: norm, title: newTitle } : f));

  let nextTiles = tiles;
  if (oldPath) {
    const oldNorm = oldPath.toLowerCase();
    nextTiles = tiles.map((t) => {
      if (!t.workspacePath) return t;
      if (projectRootPath(t.workspacePath).toLowerCase() !== oldNorm) return t;
      return { ...t, workspacePath: norm };
    });
  }

  let nextProjectView = projectView;
  if (oldPath) {
    const oldNorm = oldPath.toLowerCase();
    const oldKey = projectView.projects.find((p) => normalizeProjectPath(p).toLowerCase() === oldNorm);
    if (oldKey) {
      const nextProjects = projectView.projects.map((p) =>
        normalizeProjectPath(p).toLowerCase() === oldNorm ? norm : p
      );
      const existingB = projectView.byProject[norm];
      const movedA = projectView.byProject[oldKey];
      const nextByProject: Record<string, ProjectViewState['byProject'][string]> = {};
      for (const [k, v] of Object.entries(projectView.byProject)) {
        if (normalizeProjectPath(k).toLowerCase() === oldNorm) continue;
        nextByProject[k] = v;
      }
      if (!existingB && movedA) nextByProject[norm] = movedA;
      else if (existingB) nextByProject[norm] = existingB;
      const nextActive =
        projectView.activeProject &&
        normalizeProjectPath(projectView.activeProject).toLowerCase() === oldNorm
          ? norm
          : projectView.activeProject;
      nextProjectView = { ...projectView, projects: nextProjects, activeProject: nextActive, byProject: nextByProject };
    }
  }

  return { frames: nextFrames, tiles: nextTiles, projectView: nextProjectView, conflict: null };
};

interface ApplyDeleteProjectArgs {
  frames: Frame[];
  tiles: Tile[];
  projectView: ProjectViewState;
  frameId: string;
  withTiles?: boolean;
}

interface ApplyDeleteProjectResult {
  frames: Frame[];
  tiles: Tile[];
  projectView: ProjectViewState;
}

export const applyDeleteProject = ({
  frames,
  tiles,
  projectView,
  frameId,
  withTiles = false
}: ApplyDeleteProjectArgs): ApplyDeleteProjectResult => {
  const targetFrame = frames.find((f) => f.id === frameId);
  if (!targetFrame) return { frames, tiles, projectView };

  const path = targetFrame.path ? projectRootPath(targetFrame.path) : null;
  const nextFrames = frames.filter((f) => f.id !== frameId);

  const memberTileIds = withTiles
    ? new Set(tiles.filter((t) => frameOf(frames, t)?.id === frameId).map((t) => t.id))
    : new Set<string>();

  let nextTiles = withTiles ? tiles.filter((t) => !memberTileIds.has(t.id)) : tiles;

  if (path) {
    const pathLower = path.toLowerCase();
    nextTiles = nextTiles.map((t) => {
      if (!t.workspacePath) return t;
      if (projectRootPath(t.workspacePath).toLowerCase() !== pathLower) return t;
      const { workspacePath: _wp, ...rest } = t;
      return rest as Tile;
    });
  }

  let nextProjectView = projectView;
  if (path) {
    const pathLower = path.toLowerCase();
    const nextProjects = projectView.projects.filter(
      (p) => normalizeProjectPath(p).toLowerCase() !== pathLower
    );
    const nextByProject: Record<string, ProjectViewState['byProject'][string]> = {};
    for (const [k, v] of Object.entries(projectView.byProject)) {
      if (normalizeProjectPath(k).toLowerCase() === pathLower) continue;
      nextByProject[k] = v;
    }
    const nextActive =
      projectView.activeProject &&
      normalizeProjectPath(projectView.activeProject).toLowerCase() === pathLower
        ? (nextProjects[0] ?? null)
        : projectView.activeProject;
    nextProjectView = { ...projectView, projects: nextProjects, activeProject: nextActive, byProject: nextByProject };
  }

  return { frames: nextFrames, tiles: nextTiles, projectView: nextProjectView };
};
