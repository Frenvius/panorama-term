import type { DropPlace } from '~/usecase/util/projectOrder';
import type { MoveTileOpts } from '~/usecase/util/projectLayout';
import type { RuntimeCanvas } from '~/usecase/util/spaceCanvas';
import type { Tile, View, Frame, CanvasState } from '~/domain/interfaces/canvas.interface';
import type { SplitDirection, ProjectViewState, ProjectPanelState } from '~/domain/interfaces/projectView.interface';

import React from 'react';
import { listen } from '@tauri-apps/api/event';

import { isRemote } from '~/adapter/transport';
import { clearAlert } from '~/usecase/util/alerts';
import { NOTE_DEFAULT_COLOR } from '~/usecase/util/note';
import { getPref, setPref } from '~/usecase/util/prefs';
import { createId } from '~/usecase/util/id';
import { getTabScope, subscribeTabScope } from '~/usecase/util/tabScope';
import { touchTile } from '~/usecase/util/tileRecency';
import { placeTileInFrame } from '~/usecase/util/frameLayout';
import { currentLayoutSpacing } from '~/usecase/util/reorderSetting';
import { showToast } from '~/usecase/util/toasts';
import {
  findProjectFrame,
  reorderFramesByPaths,
  applyDeleteProject,
  applySetProjectFolder,
  ensureProjectFrame,
  deriveProjects
} from '~/usecase/util/projects';
import { moveFrameOrder } from '~/usecase/util/projectOrder';
import { killPtySession } from '~/adapter/pty/sidecar.client';
import { getSetting } from '~/adapter/settings/settings.client';
import { isHeadlessTile } from '~/usecase/util/headlessTile';
import { isDirty, subscribeDirty } from '~/usecase/util/dirtyFiles';
import { toStored, toRuntime } from '~/usecase/util/spaceCanvas';
import { keepLocalSelection } from '~/usecase/util/projectSelection';
import { spacesService } from '~/usecase/service/spaces.service';
import { registerPendingSave } from '~/usecase/util/pendingSaves';
import { unlinkNote, deleteNote, unlinkTerm } from '~/adapter/notes/notes.client';
import { withFrameCreated, withFramePatched } from '~/usecase/util/frame';
import { CELL, TILE_WIDTH, NOTE_WIDTH, NOTE_HEIGHT, TILE_HEIGHT, CHAT_WIDTH, CHAT_HEIGHT, PREVIEW_TABS_KEY } from '~/usecase/util/constants';
import {
  GLOBAL_PANEL,
  closePanelGroup,
  orphanedTileIds,
  DEFAULT_PROJECT,
  splitPanelGroup,
  projectRootPath,
  resolveKnownProject,
  updateSplitRatio,
  normalizeProjectPath,
  activateTileInProject,
  moveTileBetweenGroups,
  emptyProjectPanelState,
  syncProjectViewWithTiles,
  removeTileFromPanelState
} from '~/usecase/util/projectLayout';
import { useFrameLinks } from '~/usecase/hooks/useFrameLinks';
import { buildProjectGroups, groupPathResolver, tileOwnerResolver } from '~/usecase/util/projectGroups';

const syncWithFrames = (view: ProjectViewState | undefined, tiles: Tile[], frames: Frame[]): ProjectViewState => {
  const projects = deriveProjects(frames, tiles);
  return syncProjectViewWithTiles(
    view,
    tiles,
    projects,
    groupPathResolver(buildProjectGroups({ frames, tiles, projects }))
  );
};

const panelKey = (project: string): string => (getTabScope() === 'global' ? GLOBAL_PANEL : project);

const ownedBy = (tiles: Tile[], frames: Frame[], projects: string[], project: string): Tile[] => {
  const ownerOf = tileOwnerResolver({ frames, tiles, projects });
  return tiles.filter((t) => ownerOf(t)?.toLowerCase() === project.toLowerCase());
};

const CLOSED_KEY = 'panorama:closedTiles';
const CLOSED_MAX = 20;
const RECENT_KEY = 'panorama:recentProjects';
const RECENT_MAX = 12;

const DEFAULT_LEFT_WIDTH = 240;
const DEFAULT_RIGHT_WIDTH = 300;
const MIN_LEFT_WIDTH = 180;
const MAX_LEFT_WIDTH = 420;
const MIN_RIGHT_WIDTH = 220;
const MAX_RIGHT_WIDTH = 560;

const EMPTY: RuntimeCanvas = { tiles: [], frames: [], view: { x: 0, y: 0, k: 1 } };

const loadClosed = (): Tile[] => {
  try {
    return JSON.parse(getPref(CLOSED_KEY) || '[]');
  } catch {
    return [];
  }
};

const saveClosed = (stack: Tile[]): void => {
  try {
    setPref(CLOSED_KEY, JSON.stringify(stack.slice(-CLOSED_MAX)));
  } catch {}
};

const dedupeProjectPaths = (paths: (string | undefined | null)[]): string[] => {
  const result: string[] = [];
  const seen = new Set<string>();
  for (const raw of paths) {
    if (!raw) continue;
    const norm = normalizeProjectPath(raw);
    if (!norm) continue;
    const key = norm.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    result.push(norm);
    if (result.length >= RECENT_MAX) break;
  }
  return result;
};

const loadRecentProjects = (): string[] => {
  try {
    const raw = JSON.parse(getPref(RECENT_KEY) || '[]');
    if (!Array.isArray(raw)) return [];
    return dedupeProjectPaths(raw.filter((item): item is string => typeof item === 'string'));
  } catch {
    return [];
  }
};

const saveRecentProjects = (projects: string[]): void => {
  try {
    setPref(RECENT_KEY, JSON.stringify(projects.slice(0, RECENT_MAX)));
  } catch {}
};

const nextTileSlot = (existing: Tile[], width: number, height: number): { x: number; y: number } => {
  const gap = currentLayoutSpacing().gap;
  const originX = -Math.round(TILE_WIDTH / 2 / CELL) * CELL;
  const originY = -Math.round(TILE_HEIGHT / 2 / CELL) * CELL;
  const stepX = Math.ceil((TILE_WIDTH + gap) / CELL) * CELL;
  const stepY = Math.ceil((TILE_HEIGHT + gap) / CELL) * CELL;
  for (let i = 0; i < existing.length + 1; i++) {
    const col = i % 3;
    const row = Math.floor(i / 3);
    const x = originX + col * stepX;
    const y = originY + row * stepY;
    const overlaps = existing.some((t) => x < t.x + t.width && x + width > t.x && y < t.y + t.height && y + height > t.y);
    if (!overlaps) return { x, y };
  }
  return { x: originX, y: originY };
};

export interface UseProjectViewArgs {
  seed: CanvasState | null;
  latestSeed: () => CanvasState | null;
  onPersist: (state: CanvasState) => void;
}

export const useProjectView = ({ seed, latestSeed, onPersist }: UseProjectViewArgs) => {
  const [mountSeed] = React.useState(() => latestSeed() ?? seed);
  const initial = React.useRef(mountSeed ? toRuntime(mountSeed) : EMPTY);
  const [frames, setFrames] = React.useState<Frame[]>(initial.current.frames);
  const [view] = React.useState<View>(initial.current.view);
  const [tiles, setTiles] = React.useState<Tile[]>(initial.current.tiles);
  const [projectView, setProjectView] = React.useState<ProjectViewState>(() =>
    syncWithFrames(mountSeed?.projectView, initial.current.tiles, initial.current.frames)
  );
  const [recentProjects, setRecentProjects] = React.useState<string[]>(() =>
    dedupeProjectPaths([...(mountSeed?.projectView?.projects ?? []), ...loadRecentProjects()])
  );
  const [fallbackActiveTileId, setFallbackActiveTileId] = React.useState<string | null>(null);

  const viewRef = React.useRef(view);
  viewRef.current = view;
  const framesRef = React.useRef(frames);
  framesRef.current = frames;
  const tilesRef = React.useRef(tiles);
  tilesRef.current = tiles;
  const projectViewRef = React.useRef(projectView);
  projectViewRef.current = projectView;

  const projectFrameSlot = React.useCallback((projectPath: string | undefined, width: number, height: number) => {
    const norm = projectPath ? normalizeProjectPath(projectPath) : '';
    if (!norm || norm === DEFAULT_PROJECT) return null;
    const tiles = tilesRef.current;
    const frames = framesRef.current;
    const projects = [...projectViewRef.current.projects, norm];
    const key = norm.toLowerCase();
    const group = buildProjectGroups({ frames, tiles, projects }).find((g) => g.kind === 'frame' && g.path?.toLowerCase() === key);
    const frame = group?.frameId ? frames.find((f) => f.id === group.frameId) : undefined;
    if (!frame) return null;
    const placed = placeTileInFrame({ frame, width, tiles, height, frames, spacing: currentLayoutSpacing() });
    if (placed.frame) {
      const next = withFramePatched(frames, frame.id, placed.frame);
      framesRef.current = next;
      setFrames(next);
    }
    return { x: placed.x, y: placed.y };
  }, []);

  const projectSlot = React.useCallback(
    (projectPath: string | undefined, width: number, height: number) =>
      projectFrameSlot(projectPath, width, height) ?? nextTileSlot(tilesRef.current, width, height),
    [projectFrameSlot]
  );

  useFrameLinks({ scope: '', tiles, frames, paused: false });

  const syncedFrames = React.useRef(frames);
  React.useEffect(() => {
    if (syncedFrames.current === frames) return;
    syncedFrames.current = frames;
    setProjectView((prev) => {
      const next = syncWithFrames(prev, tilesRef.current, frames);
      projectViewRef.current = next;
      return next;
    });
  }, [frames]);

  const pushRecentProjects = React.useCallback((paths: (string | undefined | null)[]) => {
    setRecentProjects((prev) => {
      const next = dedupeProjectPaths([...paths, ...prev]);
      if (next.length === prev.length && next.every((p, idx) => p === prev[idx])) return prev;
      saveRecentProjects(next);
      return next;
    });
  }, []);

  React.useEffect(() => {
    if (projectView.projects.length > 0) {
      pushRecentProjects([projectView.activeProject, ...projectView.projects]);
    }
  }, [projectView.projects, projectView.activeProject, pushRecentProjects]);

  React.useEffect(() => {
    let cancelled = false;
    const discover = async () => {
      try {
        const spaces = await spacesService.allSpaces();
        const found: string[] = [];
        for (const space of spaces) {
          for (const p of space.state.projectView?.projects ?? []) found.push(p);
          for (const t of space.state.tiles ?? []) {
            const candidate = t.workspacePath ?? t.folderPath ?? t.cwd;
            if (candidate) found.push(candidate);
          }
        }
        if (cancelled || found.length === 0) return;
        setRecentProjects((prev) => {
          const next = dedupeProjectPaths([...prev, ...found]);
          if (next.length === prev.length && next.every((p, idx) => p === prev[idx])) return prev;
          saveRecentProjects(next);
          return next;
        });
      } catch {}
    };
    void discover();
    return () => {
      cancelled = true;
    };
  }, []);

  const onPersistRef = React.useRef(onPersist);
  onPersistRef.current = onPersist;
  const pendingSaveRef = React.useRef(false);
  const ownStatesRef = React.useRef(new WeakSet<CanvasState>([seed, mountSeed].filter((s): s is CanvasState => s !== null)));
  const appliedRef = React.useRef({ tiles, frames, projectView });
  const revRef = React.useRef(mountSeed?.rev ?? 0);

  const persistNow = () => {
    pendingSaveRef.current = false;
    revRef.current += 1;
    const stored: CanvasState = {
      ...toStored({
        tiles: tilesRef.current,
        view: viewRef.current,
        frames: framesRef.current,
        projectView: projectViewRef.current
      }),
      rev: revRef.current
    };
    ownStatesRef.current.add(stored);
    onPersistRef.current(stored);
  };
  const persistNowRef = React.useRef(persistNow);
  persistNowRef.current = persistNow;

  React.useEffect(() => {
    if (!seed || ownStatesRef.current.has(seed)) return;
    ownStatesRef.current.add(seed);
    const incomingRev = seed.rev ?? 0;
    if (!isRemote() && (pendingSaveRef.current || incomingRev <= revRef.current)) {
      revRef.current = Math.max(revRef.current, incomingRev);
      if (!pendingSaveRef.current) persistNow();
      return;
    }
    revRef.current = incomingRev;
    pendingSaveRef.current = false;
    const next = toRuntime(seed);
    const nextView = keepLocalSelection(
      syncWithFrames(seed.projectView, next.tiles, next.frames),
      projectViewRef.current
    );
    appliedRef.current = { tiles: next.tiles, frames: next.frames, projectView: nextView };
    tilesRef.current = next.tiles;
    framesRef.current = next.frames;
    projectViewRef.current = nextView;
    setTiles(next.tiles);
    setFrames(next.frames);
    setProjectView(nextView);
  }, [seed]);

  React.useEffect(() => {
    const applied = appliedRef.current;
    const changed = applied.tiles !== tiles || applied.frames !== frames || applied.projectView !== projectView;
    if (isRemote() && !changed) return;
    pendingSaveRef.current = true;
    const id = setTimeout(persistNow, 400);
    return () => clearTimeout(id);
  }, [tiles, view, frames, projectView]);

  React.useEffect(
    () => () => {
      if (pendingSaveRef.current) persistNow();
    },
    []
  );

  React.useEffect(() => registerPendingSave(() => {
    if (pendingSaveRef.current) persistNowRef.current();
  }), []);

  React.useEffect(() => {
    const off = listen<{ noteId: string; content: string }>('note:changed', (e) => {
      const { noteId, content } = e.payload;
      setTiles((prev) => {
        const next = prev.map((t) => (t.id === noteId && t.type === 'note' && t.content !== content ? { ...t, content } : t));
        tilesRef.current = next;
        return next;
      });
    });
    return () => {
      void off.then((un) => un());
    };
  }, []);

  const bindKey = React.useCallback((id: string) => {
    const tile = tilesRef.current.find((t) => t.id === id);
    return tile?.ptySessionId ?? id;
  }, []);

  const tabScope = React.useSyncExternalStore(subscribeTabScope, getTabScope);
  const activeProject = projectView.activeProject;
  const panelState: ProjectPanelState | null = activeProject
    ? (projectView.byProject[tabScope === 'global' ? GLOBAL_PANEL : activeProject] ?? null)
    : null;

  const activeTileId = React.useMemo(() => {
    if (panelState) {
      const activeGroup = panelState.groups[panelState.activeGroupId];
      if (activeGroup?.activeTileId) return activeGroup.activeTileId;
      for (const g of Object.values(panelState.groups)) {
        if (g.activeTileId) return g.activeTileId;
      }
      return null;
    }
    if (fallbackActiveTileId && tiles.some((t) => t.id === fallbackActiveTileId)) {
      return fallbackActiveTileId;
    }
    return tiles[tiles.length - 1]?.id ?? null;
  }, [panelState, fallbackActiveTileId, tiles]);

  const activeTileRef = React.useRef(activeTileId);
  activeTileRef.current = activeTileId;

  React.useEffect(() => {
    if (!activeTileId) return;
    clearAlert(activeTileId);
    touchTile(activeTileId);
  }, [activeTileId]);

  const ensureProject = React.useCallback((path: string) => {
    const norm = normalizeProjectPath(path);
    if (!norm || norm === DEFAULT_PROJECT) return;
    const { frames: withFrame, created } = ensureProjectFrame({
      frames: framesRef.current,
      tiles: tilesRef.current,
      path: norm,
      spacing: currentLayoutSpacing()
    });
    if (created) {
      framesRef.current = withFrame;
      setFrames(withFrame);
    }
    setProjectView((prev) => {
      if (prev.projects.some((p) => p.toLowerCase() === norm.toLowerCase())) return prev;
      const next = { ...prev, projects: [...prev.projects, norm] };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const selectProject = React.useCallback(
    (path: string) => {
      const norm = normalizeProjectPath(path);
      if (!norm) return;
      pushRecentProjects([norm]);
      ensureProject(norm);
      setProjectView((prev) => {
        const existing = prev.projects.find((p) => p.toLowerCase() === norm.toLowerCase());
        const canonical = existing ?? norm;
        const matchingIds = ownedBy(tilesRef.current, framesRef.current, prev.projects, canonical).filter((t) => !t.tabClosed).map((t) => t.id);
        const panel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState(matchingIds);
        const next: ProjectViewState = {
          ...prev,
          activeProject: canonical,
          byProject: {
            ...prev.byProject,
            [panelKey(canonical)]: panel
          }
        };
        projectViewRef.current = next;
        return next;
      });
    },
    [pushRecentProjects, ensureProject]
  );

  const addProject = React.useCallback(
    (path: string) => {
      const norm = normalizeProjectPath(path);
      if (!norm) return;
      pushRecentProjects([norm]);

      const existingFrame = findProjectFrame(framesRef.current, norm);
      if (existingFrame) {
        selectProject(norm);
        return;
      }

      ensureProject(norm);

      const existingMatching = ownedBy(tilesRef.current, framesRef.current, projectViewRef.current.projects, norm);

      let spawnedTileId: string | null = null;
      if (existingMatching.length === 0) {
        const id = createId();
        spawnedTileId = id;
        const prevTiles = tilesRef.current;
        const slot = projectSlot(norm, TILE_WIDTH, TILE_HEIGHT);
        const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
        const newTile: Tile = {
          id,
          type: 'term',
          cwd: norm,
          workspacePath: norm,
          autoTitle: norm,
          x: slot.x,
          y: slot.y,
          width: TILE_WIDTH,
          height: TILE_HEIGHT,
          zIndex
        };
        const nextTiles = [...prevTiles, newTile];
        tilesRef.current = nextTiles;
        setTiles(nextTiles);
      }

      setProjectView((prev) => {
        const proj = prev.projects.find((p) => p.toLowerCase() === norm.toLowerCase()) ?? norm;
        const baseIds = spawnedTileId ? [spawnedTileId] : existingMatching.filter((t) => !t.tabClosed).map((t) => t.id);
        const basePanel = prev.byProject[panelKey(proj)] ?? emptyProjectPanelState(baseIds);
        const nextPanel = spawnedTileId ? activateTileInProject(basePanel, { tileId: spawnedTileId }) : basePanel;
        const next: ProjectViewState = {
          ...prev,
          activeProject: proj,
          byProject: {
            ...prev.byProject,
            [panelKey(proj)]: nextPanel
          }
        };
        projectViewRef.current = next;
        return next;
      });
    },
    [pushRecentProjects, projectSlot, selectProject, ensureProject]
  );

  const reorderProjects = React.useCallback((from: string, to: string, place: DropPlace) => {
    const fromFrame = findProjectFrame(framesRef.current, from);
    const toFrame = findProjectFrame(framesRef.current, to);
    if (fromFrame && toFrame) {
      setFrames((prev) => {
        const next = moveFrameOrder({ frames: prev, from: fromFrame.id, to: toFrame.id, place });
        framesRef.current = next;
        return next;
      });
    }
  }, []);

  const setProjectsOrder = React.useCallback((paths: string[]) => {
    setFrames((prev) => {
      const next = reorderFramesByPaths(prev, paths);
      framesRef.current = next;
      return next;
    });
  }, []);

  const reorderFrameGroups = React.useCallback((from: string, to: string, place: DropPlace) => {
    setFrames((prev) => {
      const next = moveFrameOrder({ frames: prev, from, to, place });
      framesRef.current = next;
      return next;
    });
  }, []);

  const setProjectFolder = React.useCallback((frameId: string, path: string) => {
    const result = applySetProjectFolder({
      frames: framesRef.current,
      tiles: tilesRef.current,
      projectView: projectViewRef.current,
      frameId,
      path
    });

    if (result.conflict) {
      showToast({ kind: 'info', message: 'Already a project' });
      const conflictPath = result.conflict.path ? normalizeProjectPath(result.conflict.path) : null;
      if (conflictPath) selectProject(conflictPath);
      return;
    }

    framesRef.current = result.frames;
    tilesRef.current = result.tiles;
    setFrames(result.frames);
    setTiles(result.tiles);
    pushRecentProjects([normalizeProjectPath(path)]);
    projectViewRef.current = result.projectView;
    setProjectView(result.projectView);
  }, [selectProject, pushRecentProjects]);

  const focusGroup = React.useCallback((groupId: string) => {
    setProjectView((prev) => {
      const proj = prev.activeProject;
      if (!proj) return prev;
      const panel = prev.byProject[panelKey(proj)];
      if (!panel || !panel.groups[groupId] || panel.activeGroupId === groupId) return prev;
      const next: ProjectViewState = {
        ...prev,
        byProject: {
          ...prev.byProject,
          [panelKey(proj)]: {
            ...panel,
            activeGroupId: groupId
          }
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const activateTile = React.useCallback((tileId: string, groupId?: string) => {
    setFallbackActiveTileId(tileId);
    setTiles((prev) => {
      const tile = prev.find((t) => t.id === tileId);
      if (!tile || (!tile.dormant && !tile.tabClosed)) return prev;
      const next = prev.map((t) => (t.id === tileId ? { ...t, dormant: undefined, tabClosed: undefined } : t));
      tilesRef.current = next;
      return next;
    });
    setProjectView((prev) => {
      if (getTabScope() === 'global') {
        const tile = tilesRef.current.find((t) => t.id === tileId);
        const owner = tile ? tileOwnerResolver({ frames: framesRef.current, tiles: tilesRef.current, projects: prev.projects })(tile) : null;
        const basePanel = prev.byProject[GLOBAL_PANEL] ?? emptyProjectPanelState([tileId], groupId);
        const next: ProjectViewState = {
          ...prev,
          activeProject: owner ?? prev.activeProject,
          byProject: { ...prev.byProject, [GLOBAL_PANEL]: activateTileInProject(basePanel, { tileId, groupId }) }
        };
        projectViewRef.current = next;
        return next;
      }
      const activeProj = prev.activeProject;
      const activePanel = activeProj ? prev.byProject[activeProj] : undefined;
      const inActiveProj =
        activePanel &&
        (Object.values(activePanel.groups).some((g) => g.tileIds.includes(tileId)) ||
          Boolean(groupId && activePanel.groups[groupId]));

      let targetProj: string | null = inActiveProj ? activeProj : null;
      if (!targetProj) {
        for (const [proj, panel] of Object.entries(prev.byProject)) {
          if (Object.values(panel.groups).some((g) => g.tileIds.includes(tileId))) {
            targetProj = proj;
            break;
          }
        }
      }
      if (!targetProj) {
        const tile = tilesRef.current.find((t) => t.id === tileId);
        if (tile) targetProj = tileOwnerResolver({ frames: framesRef.current, tiles: tilesRef.current, projects: prev.projects })(tile);
      }
      targetProj = targetProj ?? activeProj;
      if (!targetProj) return prev;

      const basePanel = prev.byProject[panelKey(targetProj)] ?? emptyProjectPanelState([tileId], groupId);
      const nextPanel = activateTileInProject(basePanel, { tileId, groupId });
      const next: ProjectViewState = {
        ...prev,
        activeProject: targetProj,
        byProject: {
          ...prev.byProject,
          [panelKey(targetProj)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const syncedScope = React.useRef(tabScope);
  React.useEffect(() => {
    if (syncedScope.current === tabScope) return;
    syncedScope.current = tabScope;
    const keepActive = activeTileRef.current;
    setProjectView((prev) => {
      const next = syncWithFrames(prev, tilesRef.current, framesRef.current);
      projectViewRef.current = next;
      return next;
    });
    if (keepActive) activateTile(keepActive);
  }, [tabScope, activateTile]);

  const splitGroup = React.useCallback((direction: SplitDirection, groupId?: string, spawnTerm?: boolean) => {
    const currentPv = projectViewRef.current;
    const activeProj = currentPv.activeProject;
    if (!activeProj) return;
    const panel = currentPv.byProject[panelKey(activeProj)] ?? emptyProjectPanelState();
    const targetGroupId = groupId ?? panel.activeGroupId;
    const targetGroup = panel.groups[targetGroupId];
    if (!targetGroup) return;

    const shouldSpawn = Boolean(spawnTerm) || targetGroup.tileIds.length <= 1;
    let spawnedTileId: string | undefined;

    if (shouldSpawn) {
      const id = createId();
      spawnedTileId = id;
      const prevTiles = tilesRef.current;
      const slot = projectSlot(activeProj, TILE_WIDTH, TILE_HEIGHT);
      const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
      const newTile: Tile = {
        id,
        type: 'term',
        cwd: activeProj,
        workspacePath: activeProj,
        autoTitle: activeProj,
        x: slot.x,
        y: slot.y,
        width: TILE_WIDTH,
        height: TILE_HEIGHT,
        zIndex
      };
      const nextTiles = [...prevTiles, newTile];
      tilesRef.current = nextTiles;
      setTiles(nextTiles);
    }

    setProjectView((prev) => {
      const proj = prev.activeProject;
      if (!proj) return prev;
      const currentPanel = prev.byProject[panelKey(proj)] ?? emptyProjectPanelState();
      const nextPanel = splitPanelGroup(currentPanel, {
        direction,
        groupId: targetGroupId,
        tileId: spawnedTileId
      });
      const next: ProjectViewState = {
        ...prev,
        byProject: {
          ...prev.byProject,
          [panelKey(proj)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, [projectSlot]);

  const moveTile = React.useCallback((opts: MoveTileOpts) => {
    setProjectView((prev) => {
      const proj = prev.activeProject;
      if (!proj) return prev;
      const panel = prev.byProject[panelKey(proj)];
      if (!panel) return prev;
      const nextPanel = moveTileBetweenGroups(panel, opts);
      const next: ProjectViewState = {
        ...prev,
        byProject: {
          ...prev.byProject,
          [panelKey(proj)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const resizeSplit = React.useCallback((path: ('first' | 'second')[], ratio: number) => {
    setProjectView((prev) => {
      const proj = prev.activeProject;
      if (!proj) return prev;
      const panel = prev.byProject[panelKey(proj)];
      if (!panel) return prev;
      const nextLayout = updateSplitRatio(panel.layout, path, ratio);
      if (nextLayout === panel.layout) return prev;
      const next: ProjectViewState = {
        ...prev,
        byProject: {
          ...prev.byProject,
          [panelKey(proj)]: {
            ...panel,
            layout: nextLayout
          }
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const toggleMaximizeGroup = React.useCallback((groupId?: string) => {
    setProjectView((prev) => {
      const proj = prev.activeProject;
      if (!proj) return prev;
      const panel = prev.byProject[panelKey(proj)];
      if (!panel) return prev;
      const targetId = groupId ?? panel.activeGroupId;
      if (!panel.groups[targetId]) return prev;
      const nextMaximized = panel.maximizedGroupId === targetId ? null : targetId;
      const next: ProjectViewState = {
        ...prev,
        byProject: {
          ...prev.byProject,
          [panelKey(proj)]: {
            ...panel,
            activeGroupId: targetId,
            maximizedGroupId: nextMaximized
          }
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const closeGroup = React.useCallback((groupId: string) => {
    setProjectView((prev) => {
      const proj = prev.activeProject;
      if (!proj) return prev;
      const panel = prev.byProject[panelKey(proj)];
      if (!panel) return prev;
      const closedTileIds = panel.groups[groupId]?.tileIds ?? [];
      const nextPanel = closePanelGroup(panel, groupId);
      const nextByProject: Record<string, ProjectPanelState> = {
        ...prev.byProject,
        [panelKey(proj)]: nextPanel
      };
      const next: ProjectViewState = {
        ...prev,
        byProject: nextByProject
      };
      projectViewRef.current = next;
      const orphaned = orphanedTileIds({ [panelKey(proj)]: nextPanel }, closedTileIds);
      if (orphaned.length > 0) {
        const orphanedSet = new Set(orphaned);
        setTiles((tilesPrev) => {
          const tilesNext = tilesPrev.map((t) => (orphanedSet.has(t.id) ? { ...t, tabClosed: true } : t));
          tilesRef.current = tilesNext;
          return tilesNext;
        });
      }
      return next;
    });
  }, []);

  const addTerminal = React.useCallback((projectPath?: string, groupId?: string, at?: { x: number; y: number }, tileId?: string): string => {
    const rawTarget = projectPath;
    const startDir = rawTarget ? normalizeProjectPath(rawTarget) : '';
    const targetProject = rawTarget ? projectRootPath(rawTarget) : DEFAULT_PROJECT;
    const realPath = targetProject === DEFAULT_PROJECT ? undefined : targetProject;
    const id = tileId ?? createId();
    const prevTiles = tilesRef.current;
    if (prevTiles.some((t) => t.id === id)) return id;
    const slot = at ?? projectSlot(realPath, TILE_WIDTH, TILE_HEIGHT);
    const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
    const tile: Tile = {
      id,
      type: 'term',
      x: slot.x,
      y: slot.y,
      width: TILE_WIDTH,
      height: TILE_HEIGHT,
      zIndex,
      ...(realPath ? { cwd: startDir, workspacePath: realPath, autoTitle: startDir } : {})
    };
    const nextTiles = [...prevTiles, tile];
    tilesRef.current = nextTiles;
    setTiles(nextTiles);
    setFallbackActiveTileId(id);

    if (realPath) ensureProject(realPath);

    setProjectView((prev) => {
      const canonical = prev.projects.find((p) => p.toLowerCase() === targetProject.toLowerCase()) ?? targetProject;
      const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState([id], groupId);
      const nextPanel = activateTileInProject(basePanel, { tileId: id, groupId });
      const next: ProjectViewState = {
        ...prev,
        activeProject: canonical,
        byProject: {
          ...prev.byProject,
          [panelKey(canonical)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });

    return id;
  }, [projectSlot, ensureProject]);

  const addNote = React.useCallback((projectPath?: string, groupId?: string, at?: { x: number; y: number }): string => {
    const rawTarget = projectPath;
    const targetProject = rawTarget ? normalizeProjectPath(rawTarget) : DEFAULT_PROJECT;
    const realPath = targetProject === DEFAULT_PROJECT ? undefined : targetProject;
    const id = createId();
    const prevTiles = tilesRef.current;
    const slot = at ?? projectSlot(realPath, NOTE_WIDTH, NOTE_HEIGHT);
    const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
    const tile: Tile = {
      id,
      type: 'note',
      x: slot.x,
      y: slot.y,
      width: NOTE_WIDTH,
      height: NOTE_HEIGHT,
      color: NOTE_DEFAULT_COLOR,
      content: '',
      zIndex,
      ...(realPath ? { folderPath: realPath, workspacePath: realPath } : {})
    };
    const nextTiles = [...prevTiles, tile];
    tilesRef.current = nextTiles;
    setTiles(nextTiles);
    setFallbackActiveTileId(id);

    if (realPath) ensureProject(realPath);

    setProjectView((prev) => {
      const canonical = prev.projects.find((p) => p.toLowerCase() === targetProject.toLowerCase()) ?? targetProject;
      const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState([id], groupId);
      const nextPanel = activateTileInProject(basePanel, { tileId: id, groupId });
      const next: ProjectViewState = {
        ...prev,
        activeProject: canonical,
        byProject: {
          ...prev.byProject,
          [panelKey(canonical)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });

    return id;
  }, [projectSlot, ensureProject]);

  const addChat = React.useCallback((projectPath?: string, groupId?: string, sessionId?: string, tileId?: string): string => {
    const rawTarget = projectPath;
    const startDir = rawTarget ? normalizeProjectPath(rawTarget) : '';
    const targetProject = rawTarget ? projectRootPath(rawTarget) : DEFAULT_PROJECT;
    const realPath = targetProject === DEFAULT_PROJECT ? undefined : targetProject;
    const id = tileId ?? createId();
    const prevTiles = tilesRef.current;
    if (prevTiles.some((t) => t.id === id)) return id;
    const slot = projectSlot(realPath, CHAT_WIDTH, CHAT_HEIGHT);
    const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
    const tile: Tile = {
      id,
      type: 'chat',
      x: slot.x,
      y: slot.y,
      width: CHAT_WIDTH,
      height: CHAT_HEIGHT,
      zIndex,
      ...(realPath ? { cwd: startDir, folderPath: realPath, workspacePath: realPath } : {}),
      ...(sessionId ? { chatSessionId: sessionId } : {})
    };
    const nextTiles = [...prevTiles, tile];
    tilesRef.current = nextTiles;
    setTiles(nextTiles);
    setFallbackActiveTileId(id);

    if (realPath) ensureProject(realPath);

    setProjectView((prev) => {
      const canonical = prev.projects.find((p) => p.toLowerCase() === targetProject.toLowerCase()) ?? targetProject;
      const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState([id], groupId);
      const nextPanel = activateTileInProject(basePanel, { tileId: id, groupId });
      const next: ProjectViewState = {
        ...prev,
        activeProject: canonical,
        byProject: {
          ...prev.byProject,
          [panelKey(canonical)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });

    return id;
  }, [projectSlot, ensureProject]);

  const addOrchBoard = React.useCallback((runId: string, cwd?: string): string => {
    const existing = tilesRef.current.find((t) => t.type === 'orch' && runId && t.runId === runId);
    if (existing) {
      activateTile(existing.id);
      return existing.id;
    }
    const id = createId();
    const prevTiles = tilesRef.current;
    const slot = projectSlot(undefined, 720, 420);
    const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
    const resolvedCwd = cwd ?? projectViewRef.current.activeProject ?? '';
    const tile: Tile = { id, type: 'orch', runId, cwd: resolvedCwd, x: slot.x, y: slot.y, width: 720, height: 420, zIndex };
    const nextTiles = [...prevTiles, tile];
    tilesRef.current = nextTiles;
    setTiles(nextTiles);
    setFallbackActiveTileId(id);

    setProjectView((prev) => {
      const proj = prev.activeProject ?? DEFAULT_PROJECT;
      const canonical = prev.projects.find((p) => p.toLowerCase() === proj.toLowerCase()) ?? proj;
      const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState([id]);
      const nextPanel = activateTileInProject(basePanel, { tileId: id });
      const next: ProjectViewState = {
        ...prev,
        activeProject: canonical,
        byProject: { ...prev.byProject, [canonical]: nextPanel }
      };
      projectViewRef.current = next;
      return next;
    });

    return id;
  }, [projectSlot, activateTile]);

  const placeFileTile = React.useCallback(
    (root: string, filePath: string, type: 'editor' | 'code', opts?: { preview?: boolean; sideSplit?: boolean }) => {
      const sideSplit = opts?.sideSplit;
      const preview = Boolean(opts?.preview) && !sideSplit && getSetting(PREVIEW_TABS_KEY, true);
      const { projects, activeProject } = projectViewRef.current;
      const normRoot = resolveKnownProject(projects, root, filePath, activeProject);
      if (!normRoot) return;
      const existingTile = tilesRef.current.find((t) => {
        if (t.type !== type || t.filePath !== filePath) return false;
        if (type === 'code' && t.cwd) {
          return normalizeProjectPath(t.cwd).toLowerCase() === normalizeProjectPath(root).toLowerCase();
        }
        return true;
      });

      const replaceTile = (tileId: string, patch: Partial<Tile>) => {
        const nextTiles = tilesRef.current.map((t) => (t.id === tileId ? { ...t, ...patch } : t));
        tilesRef.current = nextTiles;
        setTiles(nextTiles);
      };

      if (existingTile) {
        if (existingTile.preview && !preview) replaceTile(existingTile.id, { preview: undefined });
        activateTile(existingTile.id);
        if (sideSplit) {
          setProjectView((prev) => {
            const canonical = prev.activeProject ?? normRoot;
            const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState([existingTile.id]);
            const groupId = Object.values(basePanel.groups).find((group) => group.tileIds.includes(existingTile.id))?.id;
            const nextPanel = splitPanelGroup(basePanel, {
              direction: 'horizontal',
              tileId: existingTile.id,
              groupId
            });
            const next: ProjectViewState = {
              ...prev,
              activeProject: canonical,
              byProject: {
                ...prev.byProject,
                [panelKey(canonical)]: nextPanel
              }
            };
            projectViewRef.current = next;
            return next;
          });
        }
        return;
      }

      const reusesDiffTile = type === 'code' && !sideSplit;
      if (preview || reusesDiffTile) {
        const panel = projectViewRef.current.byProject[panelKey(normRoot)];
        const groupTileIds = panel?.groups[panel.activeGroupId]?.tileIds ?? [];
        const isReusable = (t: Tile) => (reusesDiffTile ? t.type === 'code' : Boolean(t.preview));
        const reusableTile = tilesRef.current.find((t) => isReusable(t) && groupTileIds.includes(t.id));
        if (reusableTile) {
          const autoTitle = filePath.split(/[\\/]/).pop();
          replaceTile(reusableTile.id, { type, filePath, autoTitle, cwd: root, userTitle: undefined });
          activateTile(reusableTile.id);
          return;
        }
      }

      const id = createId();
      const prevTiles = tilesRef.current;
      const slot = projectSlot(normRoot, TILE_WIDTH, TILE_HEIGHT);
      const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
      const newTile: Tile = {
        id,
        type,
        cwd: root,
        filePath,
        workspacePath: normRoot || undefined,
        autoTitle: filePath.split(/[\\/]/).pop(),
        preview: preview || undefined,
        x: slot.x,
        y: slot.y,
        width: TILE_WIDTH,
        height: TILE_HEIGHT,
        zIndex
      };
      const nextTiles = [...prevTiles, newTile];
      tilesRef.current = nextTiles;
      setTiles(nextTiles);
      setFallbackActiveTileId(id);

      if (normRoot) {
        setProjectView((prev) => {
          const canonical = normRoot;
          const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState();
          const activeGroup = basePanel.groups[basePanel.activeGroupId];
          const nextPanel =
            sideSplit && activeGroup && activeGroup.tileIds.length > 0
              ? splitPanelGroup(basePanel, { direction: 'horizontal', tileId: id })
              : activateTileInProject(basePanel, { tileId: id });
          const next: ProjectViewState = {
            ...prev,
            activeProject: canonical,
            byProject: {
              ...prev.byProject,
              [panelKey(canonical)]: nextPanel
            }
          };
          projectViewRef.current = next;
          return next;
        });
      }
    },
    [activateTile, projectSlot]
  );

  const openFile = React.useCallback(
    (root: string, filePath: string, opts?: { preview?: boolean; sideSplit?: boolean }) => {
      placeFileTile(root, filePath, 'editor', opts);
    },
    [placeFileTile]
  );

  const openDiff = React.useCallback(
    (root: string, filePath: string, opts?: { sideSplit?: boolean }) => {
      placeFileTile(root, filePath, 'code', opts);
    },
    [placeFileTile]
  );

  React.useEffect(() => {
    const isEditedPreview = (t: Tile) => Boolean(t.preview && t.filePath && isDirty(t.filePath));
    return subscribeDirty(() => {
      if (!tilesRef.current.some(isEditedPreview)) return;
      setTiles((prev) => prev.map((t) => (isEditedPreview(t) ? { ...t, preview: undefined } : t)));
    });
  }, []);

  const openRunOutput = React.useCallback(
    (srcId: string, cwd: string, sessionId: string, cmd: string) => {
      const existing = tilesRef.current.find((t) => t.runCwd && t.ptySessionId === sessionId);
      if (existing) {
        activateTile(existing.id);
        return;
      }
      const prevTiles = tilesRef.current;
      const src = prevTiles.find((t) => t.id === srcId);
      const targetProj =
        (src ? tileOwnerResolver({ frames: framesRef.current, tiles: prevTiles, projects: projectViewRef.current.projects })(src) : null) ??
        projectViewRef.current.activeProject ??
        projectRootPath(cwd);
      const id = createId();
      const width = src?.width ?? TILE_WIDTH;
      const height = src?.height ?? TILE_HEIGHT;
      const slot =
        projectFrameSlot(targetProj || undefined, width, height) ??
        (src ? { x: src.x + src.width + currentLayoutSpacing().gap, y: src.y } : nextTileSlot(prevTiles, width, height));
      const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
      const tile: Tile = {
        id,
        type: 'term',
        runCwd: cwd,
        ptySessionId: sessionId,
        cwd,
        workspacePath: targetProj || undefined,
        autoTitle: cmd,
        x: slot.x,
        y: slot.y,
        width,
        height,
        zIndex
      };
      const nextTiles = [...prevTiles, tile];
      tilesRef.current = nextTiles;
      setTiles(nextTiles);
      setFallbackActiveTileId(id);

      if (targetProj) {
        ensureProject(targetProj);
        setProjectView((prev) => {
          const canonical = prev.projects.find((p) => p.toLowerCase() === targetProj.toLowerCase()) ?? targetProj;
          const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState();
          const srcGroup = Object.values(basePanel.groups).find((g) => g.tileIds.includes(srcId));
          const nextPanel =
            srcGroup && srcGroup.tileIds.length > 0
              ? splitPanelGroup(basePanel, {
                  direction: 'vertical',
                  groupId: srcGroup.id,
                  tileId: id
                })
              : activateTileInProject(basePanel, { tileId: id });
          const next: ProjectViewState = {
            ...prev,
            activeProject: canonical,
            byProject: {
              ...prev.byProject,
              [panelKey(canonical)]: nextPanel
            }
          };
          projectViewRef.current = next;
          return next;
        });
      }
    },
    [activateTile, projectFrameSlot, ensureProject]
  );

  const detachTile = React.useCallback((id: string) => {
    setFallbackActiveTileId((a) => (a === id ? null : a));
    setTiles((prev) => {
      const next = prev.map((t) => (t.id === id ? { ...t, tabClosed: true } : t));
      tilesRef.current = next;
      return next;
    });
    setProjectView((prev) => {
      const nextByProject: Record<string, ProjectPanelState> = {};
      for (const [proj, panel] of Object.entries(prev.byProject)) {
        nextByProject[proj] = removeTileFromPanelState(panel, id);
      }
      const next: ProjectViewState = {
        ...prev,
        byProject: nextByProject
      };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const sleepTile = React.useCallback((id: string) => {
    setFallbackActiveTileId((a) => (a === id ? null : a));
    setTiles((prev) => {
      const next = prev.map((t) => (t.id === id ? { ...t, dormant: true, tabClosed: true } : t));
      tilesRef.current = next;
      return next;
    });
    setProjectView((prev) => {
      const nextByProject: Record<string, ProjectPanelState> = {};
      for (const [proj, panel] of Object.entries(prev.byProject)) {
        nextByProject[proj] = removeTileFromPanelState(panel, id);
      }
      const next: ProjectViewState = { ...prev, byProject: nextByProject };
      projectViewRef.current = next;
      return next;
    });
    void killPtySession(id);
  }, []);

  const closeTile = React.useCallback(
    (id: string) => {
      clearAlert(id);
      const closing = tilesRef.current.find((t) => t.id === id);
      const isWorker = closing?.type === 'term' && (isHeadlessTile(closing) || Boolean(closing.runId));
      if (closing && !closing.runCwd && !isWorker) {
        saveClosed([...loadClosed(), closing]);
      }
      if (closing?.type === 'note') {
        for (const termId of closing.linkedTo ?? []) void unlinkNote(id, bindKey(termId)).catch(() => {});
        void deleteNote(id).catch(() => {});
      }
      if (closing?.type === 'term') {
        for (const peerId of closing.linkedTo ?? []) void unlinkTerm(bindKey(id), bindKey(peerId)).catch(() => {});
        for (const t of tilesRef.current) {
          if (!(t.linkedTo ?? []).includes(id)) continue;
          if (t.type === 'note') void unlinkNote(t.id, bindKey(id)).catch(() => {});
          if (t.type === 'term') void unlinkTerm(bindKey(t.id), bindKey(id)).catch(() => {});
        }
      }
      const nextTiles = tilesRef.current
        .filter((t) => t.id !== id)
        .map((t) => ((t.linkedTo ?? []).includes(id) ? { ...t, linkedTo: (t.linkedTo ?? []).filter((x) => x !== id) } : t));
      tilesRef.current = nextTiles;
      setTiles(nextTiles);
      detachTile(id);
      if (!isWorker) void killPtySession(id);
    },
    [bindKey, detachTile]
  );

  const deleteProject = React.useCallback((frameId: string, opts?: { withTiles?: boolean }) => {
    const withTiles = opts?.withTiles ?? false;
    const targetFrame = framesRef.current.find((f) => f.id === frameId);
    if (!targetFrame) return;

    if (withTiles) {
      const memberTiles = tilesRef.current.filter((t) => {
        const f = framesRef.current.find(
          (fr) => t.x >= fr.x && t.y >= fr.y && t.x + t.width <= fr.x + fr.width && t.y + t.height <= fr.y + fr.height
        );
        return f?.id === frameId;
      });
      for (const tile of memberTiles) closeTile(tile.id);
    }

    const result = applyDeleteProject({
      frames: framesRef.current,
      tiles: tilesRef.current,
      projectView: projectViewRef.current,
      frameId,
      withTiles: false
    });

    framesRef.current = result.frames;
    setFrames(result.frames);

    if (result.tiles !== tilesRef.current) {
      tilesRef.current = result.tiles;
      setTiles(result.tiles);
    }

    projectViewRef.current = result.projectView;
    setProjectView(result.projectView);
  }, [closeTile]);

  const reopenTile = React.useCallback(() => {
    const stack = loadClosed();
    const tile = stack.pop();
    saveClosed(stack);
    if (!tile) return;
    if (tilesRef.current.some((t) => t.id === tile.id)) return;
    const zIndex = tilesRef.current.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
    const activeProj = projectViewRef.current.activeProject;
    const restored: Tile = {
      ...tile,
      zIndex,
      dormant: undefined,
      tabClosed: undefined,
      ptySessionId: undefined,
      ...(activeProj && !tile.workspacePath ? { workspacePath: activeProj } : {})
    };
    const nextTiles = [...tilesRef.current, restored];
    tilesRef.current = nextTiles;
    setTiles(nextTiles);
    setFallbackActiveTileId(restored.id);

    const restoredProj =
      (restored.workspacePath ? normalizeProjectPath(restored.workspacePath) : null) ??
      tileOwnerResolver({ frames: framesRef.current, tiles: nextTiles, projects: projectViewRef.current.projects })(restored) ??
      projectViewRef.current.activeProject;

    if (restoredProj) ensureProject(restoredProj);

    setProjectView((prev) => {
      const proj =
        (restored.workspacePath ? normalizeProjectPath(restored.workspacePath) : null) ??
        tileOwnerResolver({ frames: framesRef.current, tiles: nextTiles, projects: prev.projects })(restored) ??
        prev.activeProject;
      if (!proj) {
        const next = syncWithFrames(prev, nextTiles, framesRef.current);
        projectViewRef.current = next;
        return next;
      }
      const canonical = prev.projects.find((p) => p.toLowerCase() === proj.toLowerCase()) ?? proj;
      const basePanel = prev.byProject[panelKey(canonical)] ?? emptyProjectPanelState([restored.id]);
      const nextPanel = activateTileInProject(basePanel, { tileId: restored.id });
      const next: ProjectViewState = {
        ...prev,
        activeProject: canonical,
        byProject: {
          ...prev.byProject,
          [panelKey(canonical)]: nextPanel
        }
      };
      projectViewRef.current = next;
      return next;
    });
  }, [ensureProject]);

  const patchTile = React.useCallback((id: string, patch: Partial<Tile>) => {
    setTiles((prev) => {
      const next = prev.map((t) => (t.id === id ? { ...t, ...patch } : t));
      tilesRef.current = next;
      return next;
    });
  }, []);

  const createFrame = React.useCallback((frame: Omit<Frame, 'id'>): string => {
    const id = Math.random().toString(36).slice(2, 10);
    setFrames((prev) => {
      const next = withFrameCreated(prev, frame, id);
      framesRef.current = next;
      return next;
    });
    return id;
  }, []);

  const patchFrame = React.useCallback((id: string, patch: Partial<Omit<Frame, 'id'>>) => {
    setFrames((prev) => {
      const next = withFramePatched(prev, id, patch);
      framesRef.current = next;
      return next;
    });
  }, []);

  const removeFrame = React.useCallback((id: string) => {
    setFrames((prev) => {
      const next = prev.filter((f) => f.id !== id);
      framesRef.current = next;
      return next;
    });
  }, []);

  const placeTiles = React.useCallback((moves: { id: string; x: number; y: number }[]) => {
    const posMap = new Map(moves.map((m) => [m.id, m]));
    setTiles((prev) => {
      const next = prev.map((t) => {
        const m = posMap.get(t.id);
        return m ? { ...t, x: m.x, y: m.y } : t;
      });
      tilesRef.current = next;
      return next;
    });
  }, []);

  const setTileCwd = React.useCallback((id: string, cwd: string, branch?: string) => {
    const autoTitle = cwd;
    const normCwd = normalizeProjectPath(cwd);
    const currentPv = projectViewRef.current;
    const hadNoRealProject =
      !currentPv.activeProject ||
      currentPv.activeProject === DEFAULT_PROJECT ||
      currentPv.projects.every((p) => p === DEFAULT_PROJECT);
    const nextTiles = tilesRef.current.map((t) => {
      if (t.id !== id) return t;
      const nextWorkspacePath =
        t.workspacePath && t.workspacePath !== DEFAULT_PROJECT
          ? t.workspacePath
          : hadNoRealProject && normCwd
            ? normCwd
            : t.workspacePath;
      if (t.cwd === cwd && t.autoTitle === autoTitle && t.branch === branch && t.workspacePath === nextWorkspacePath) {
        return t;
      }
      return {
        ...t,
        cwd,
        autoTitle,
        branch,
        ...(nextWorkspacePath ? { workspacePath: nextWorkspacePath } : {})
      };
    });
    tilesRef.current = nextTiles;
    setTiles(nextTiles);

    if (hadNoRealProject && normCwd && normCwd !== DEFAULT_PROJECT) {
      setProjectView((prev) => {
        const defaultPanel = prev.byProject[DEFAULT_PROJECT];
        const seededByProject = { ...prev.byProject };
        if (defaultPanel && !seededByProject[normCwd]) {
          seededByProject[normCwd] = defaultPanel;
        }
        delete seededByProject[DEFAULT_PROJECT];
        const next = syncWithFrames(
          {
            ...prev,
            projects: prev.projects.filter((p) => p !== DEFAULT_PROJECT),
            activeProject: normCwd,
            byProject: seededByProject
          },
          nextTiles,
          framesRef.current
        );
        projectViewRef.current = next;
        return next;
      });
    }
  }, []);

  const setTileOscTitle = React.useCallback((id: string, title: string) => {
    const oscTitle = title.trim() || undefined;
    setTiles((prev) => {
      if (!prev.some((t) => t.id === id && t.oscTitle !== oscTitle)) return prev;
      const next = prev.map((t) => (t.id === id && t.oscTitle !== oscTitle ? { ...t, oscTitle } : t));
      tilesRef.current = next;
      return next;
    });
  }, []);

  const leftOpen = projectView.leftOpen ?? true;
  const leftWidth = projectView.leftWidth ?? DEFAULT_LEFT_WIDTH;
  const rightOpen = projectView.rightOpen ?? true;
  const rightWidth = projectView.rightWidth ?? DEFAULT_RIGHT_WIDTH;

  const setLeftOpen = React.useCallback((open: boolean) => {
    setProjectView((prev) => {
      if ((prev.leftOpen ?? true) === open) return prev;
      const next = { ...prev, leftOpen: open };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const setLeftWidth = React.useCallback((width: number) => {
    const clamped = Math.max(MIN_LEFT_WIDTH, Math.min(MAX_LEFT_WIDTH, Math.round(width)));
    setProjectView((prev) => {
      if ((prev.leftWidth ?? DEFAULT_LEFT_WIDTH) === clamped) return prev;
      const next = { ...prev, leftWidth: clamped };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const setRightOpen = React.useCallback((open: boolean) => {
    setProjectView((prev) => {
      if ((prev.rightOpen ?? true) === open) return prev;
      const next = { ...prev, rightOpen: open };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const setRightWidth = React.useCallback((width: number) => {
    const clamped = Math.max(MIN_RIGHT_WIDTH, Math.min(MAX_RIGHT_WIDTH, Math.round(width)));
    setProjectView((prev) => {
      if ((prev.rightWidth ?? DEFAULT_RIGHT_WIDTH) === clamped) return prev;
      const next = { ...prev, rightWidth: clamped };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const toggleLeftSidebar = React.useCallback(() => {
    setProjectView((prev) => {
      const next = { ...prev, leftOpen: !(prev.leftOpen ?? true) };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  const toggleRightSidebar = React.useCallback(() => {
    setProjectView((prev) => {
      const next = { ...prev, rightOpen: !(prev.rightOpen ?? true) };
      projectViewRef.current = next;
      return next;
    });
  }, []);

  return {
    view,
    tiles,
    frames,
    projectView,
    projects: projectView.projects,
    activeProject,
    recentProjects,
    selectProject,
    addProject,
    deleteProject,
    setProjectFolder,
    reorderProjects,
    setProjectsOrder,
    reorderFrameGroups,
    panelState,
    activeTileId,
    focusGroup,
    activateTile,
    splitGroup,
    moveTile,
    resizeSplit,
    toggleMaximizeGroup,
    closeGroup,
    createFrame,
    patchFrame,
    removeFrame,
    placeTiles,
    addTerminal,
    addNote,
    addChat,
    addOrchBoard,
    openFile,
    openDiff,
    openRunOutput,
    sleepTile,
    closeTile,
    detachTile,
    reopenTile,
    patchTile,
    setTileCwd,
    setTileOscTitle,
    leftOpen,
    leftWidth,
    rightOpen,
    rightWidth,
    setLeftOpen,
    setLeftWidth,
    setRightOpen,
    setRightWidth,
    toggleLeftSidebar,
    toggleRightSidebar
  };
};
