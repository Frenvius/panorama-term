import { isRemote } from '~/adapter/transport';
import React from 'react';
import { listen } from '@tauri-apps/api/event';

import type { Tile, View, Frame, FrameMember, CanvasState } from '~/domain/interfaces/canvas.interface';
import type { ChatProvider } from '~/domain/interfaces/chatSession.interface';
import type { TileOpenRequest } from '~/domain/interfaces/mobile.interface';
import type { DropPlace } from '~/usecase/util/projectOrder';
import type { ReorderPlan, FrameArrangement } from '~/usecase/util/reorderLayout';
import type { Layout } from '~/usecase/util/layoutHistory';
import { drawGrid } from '~/usecase/util/gridUtils';
import { termMetrics } from '~/usecase/util/fonts';
import { useTermCellWidth } from '~/usecase/hooks/useTermCellWidth';
import { useLayoutHistory } from '~/usecase/hooks/useLayoutHistory';
import { THEME_EVENT } from '~/usecase/util/theme';
import { snapTermSize } from '~/usecase/util/termGrid';
import { clearTileNotifications } from '~/usecase/util/alerts';
import { inSameFrame } from '~/usecase/util/frameLinks';
import { useFrameLinks } from '~/usecase/hooks/useFrameLinks';
import { tileInFrame, withFramePatched } from '~/usecase/util/frame';
import { findFreeRect, placeBeside, placeTileInFrame } from '~/usecase/util/frameLayout';
import { registerPendingSave } from '~/usecase/util/pendingSaves';
import { getPref, setPref } from '~/usecase/util/prefs';
import { getSetting } from '~/adapter/settings/settings.client';
import { restTarget } from '~/usecase/util/zoomUtils';
import { killPtySession } from '~/adapter/pty/sidecar.client';
import { isHeadlessTile } from '~/usecase/util/headlessTile';
import { linkNote, unlinkNote, deleteNote, linkTerm, unlinkTerm } from '~/adapter/notes/notes.client';
import { settleRect, settleOffset, computeDragSnap, computeResizeSnap } from '~/usecase/util/magneticSnap';
import { termName, noteLinkTitle } from '~/usecase/util/noteLink';
import { NOTE_DEFAULT_COLOR } from '~/usecase/util/note';
import { toStored, toRuntime, type RuntimeCanvas } from '~/usecase/util/spaceCanvas';
import { shouldPersist, listenPointerInteraction } from '~/usecase/util/storeSync';
import { planFrameReorder, planCanvasCluster, planCanvasReorder } from '~/usecase/util/reorderLayout';
import { currentProjectSizing } from '~/usecase/util/newProjectSetting';
import { currentLayoutSpacing } from '~/usecase/util/reorderSetting';
import { createId } from '~/usecase/util/id';
import { moveFrameOrder } from '~/usecase/util/projectOrder';
import { deriveProjects, applyDeleteProject, openProjectWithTile, reorderFramesByPaths } from '~/usecase/util/projects';
import { projectName, projectRootPath, tileMatchesProject } from '~/usecase/util/projectLayout';
import { endTasks, getTasksOpen, placeTasksTile } from '~/usecase/util/bgTasks';
import {
  CELL,
  SNAP_PX,
  RUBBER_K,
  ZOOM_MIN,
  ZOOM_MAX,
  SNAP_DELAY,
  TILE_WIDTH,
  NOTE_WIDTH,
  CHAT_WIDTH,
  FRAME_COLOR,
  NOTE_HEIGHT,
  CHAT_HEIGHT,
  MAX_ZOOM_KEY,
  MAX_ZOOM_FLOOR,
  TILE_HEIGHT,
  INDICATOR_MS,
  TILE_MIN_WIDTH,
  TOOLBAR_HEIGHT,
  MAX_ZOOM_DELTA,
  TILE_MIN_HEIGHT,
  FRAME_MIN_WIDTH,
  FRAME_MIN_HEIGHT
} from '~/usecase/util/constants';

const maxZoom = (): number => Math.min(ZOOM_MAX, Math.max(MAX_ZOOM_FLOOR, getSetting(MAX_ZOOM_KEY, 1)));

type PanOrigin = { ox: number; oy: number; vx: number; vy: number; moved: boolean; pan: boolean; activateId: string | null };

const CLOSED_KEY = 'panorama:closedTiles';
const CLOSED_MAX = 20;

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

const FOCUS_MS = 350;
const REORDER_MS = 240;

const boundsOf = (rects: { x: number; y: number; width: number; height: number }[]) => {
  const x = Math.min(...rects.map((r) => r.x));
  const y = Math.min(...rects.map((r) => r.y));
  const width = Math.max(...rects.map((r) => r.x + r.width)) - x;
  const height = Math.max(...rects.map((r) => r.y + r.height)) - y;
  return { x, y, width, height };
};

const frameBounds = (members: Tile[], pad: number): { x: number; y: number; width: number; height: number } => {
  const x = Math.min(...members.map((t) => t.x)) - pad;
  const y = Math.min(...members.map((t) => t.y)) - pad;
  const w = Math.max(...members.map((t) => t.x + t.width)) + pad - x;
  const h = Math.max(...members.map((t) => t.y + t.height)) + pad - y;
  return {
    x: Math.round(x / CELL) * CELL,
    y: Math.round(y / CELL) * CELL,
    width: Math.max(FRAME_MIN_WIDTH, Math.round(w / CELL) * CELL),
    height: Math.max(FRAME_MIN_HEIGHT, Math.round(h / CELL) * CELL)
  };
};

const EMPTY: RuntimeCanvas = { tiles: [], frames: [], view: { x: 0, y: 0, k: 1 } };

interface UseCanvasArgs {
  seed: CanvasState | null;
  latestSeed: () => CanvasState | null;
  spaceId: string | null;
  onPersist: (state: CanvasState) => void;
}

export const useCanvas = ({ seed, latestSeed, spaceId, onPersist }: UseCanvasArgs) => {
  const viewKey = `panorama:view:${spaceId}`;
  const [mountSeed] = React.useState(() => latestSeed() ?? seed);
  const staleSeedRef = React.useRef(mountSeed === seed ? null : seed);
  const initial = React.useRef(mountSeed ? toRuntime(mountSeed) : EMPTY);
  const savedView = React.useRef(false);
  if (isRemote() && !savedView.current) {
    savedView.current = true;
    try {
      const viewport = JSON.parse(getPref(viewKey) || 'null');
      if (viewport && mountSeed) initial.current = toRuntime({ ...mountSeed, viewport });
    } catch {}
  }
  const [frames, setFrames] = React.useState<Frame[]>(initial.current.frames);
  const [tiles, setTiles] = React.useState<Tile[]>(initial.current.tiles);
  const [view, setView] = React.useState<View>(initial.current.view);
  const [activeTile, setActiveTile] = React.useState<string | null>(null);
  const [selected, setSelected] = React.useState<Set<string>>(() => new Set());
  const [marquee, setMarquee] = React.useState<{ x: number; y: number; width: number; height: number } | null>(null);

  const noteRenderDefault = React.useRef(false);
  const bgRef = React.useRef<HTMLDivElement>(null);
  const gridRef = React.useRef<HTMLCanvasElement>(null);
  const indicatorRef = React.useRef<HTMLDivElement>(null);
  const indicatorTimer = React.useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const firstRender = React.useRef(true);

  const viewRef = React.useRef(view);
  viewRef.current = view;
  const tilesRef = React.useRef(tiles);
  tilesRef.current = tiles;
  const framesRef = React.useRef(frames);
  framesRef.current = frames;
  const selectedRef = React.useRef(selected);
  selectedRef.current = selected;
  const marqueeRef = React.useRef<{ ox: number; oy: number; add: boolean } | null>(null);

  const snapRaf = React.useRef(0);
  const focusRaf = React.useRef(0);
  const focal = React.useRef({ x: 0, y: 0 });
  const snapTimer = React.useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const panRef = React.useRef<PanOrigin | null>(null);
  const resizeRaw = React.useRef<{ id: string; x: number; y: number; width: number; height: number } | null>(null);
  const lastTermSize = React.useRef<{ width: number; height: number } | null>(null);
  const mouseRef = React.useRef<{ x: number; y: number } | null>(null);

  const [interacting, setInteracting] = React.useState(false);
  React.useEffect(() => {
    const down = (event: PointerEvent) => {
      if (event.target instanceof Node && bgRef.current?.contains(event.target)) setInteracting(true);
    };
    return listenPointerInteraction(window, down, () => setInteracting(false));
  }, []);

  const reorderTimer = React.useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const animateLayout = React.useCallback(() => {
    const bg = bgRef.current;
    if (!bg) return;
    clearTimeout(reorderTimer.current);
    bg.dataset.reordering = 'true';
    reorderTimer.current = setTimeout(() => delete bg.dataset.reordering, REORDER_MS);
  }, []);

  const restoreLayout = React.useCallback(
    (layout: Layout) => {
      animateLayout();
      setTiles(layout.tiles);
      setFrames(layout.frames);
    },
    [animateLayout]
  );

  const history = useLayoutHistory({ tiles, frames, interacting, scope: spaceId ?? '', apply: restoreLayout });

  useFrameLinks({ scope: spaceId ?? '', tiles, frames, paused: interacting });

  const applied = React.useRef({ tiles, frames, view });
  const ownStates = React.useRef(new WeakSet<CanvasState>());
  React.useEffect(() => {
    if (!seed || seed === staleSeedRef.current || ownStates.current.has(seed)) return;
    if (tilesRef.current !== applied.current.tiles || framesRef.current !== applied.current.frames) {
      persistNowRef.current();
      return;
    }
    const next = toRuntime(seed);
    history.rebase(next);
    applied.current = { tiles: next.tiles, frames: next.frames, view: viewRef.current };
    initial.current = { ...initial.current, projectView: next.projectView };
    setTiles(next.tiles);
    setFrames(next.frames);
  }, [seed]);

  React.useEffect(
    () => () => {
      if (isRemote()) {
        const viewport = toStored({ tiles: [], frames: [], view: viewRef.current }).viewport;
        setPref(viewKey, JSON.stringify(viewport));
      }
    },
    [viewKey]
  );

  React.useEffect(() => {
    if (!isRemote()) return;
    const id = setTimeout(() => {
      const viewport = toStored({ tiles: [], frames: [], view }).viewport;
      setPref(viewKey, JSON.stringify(viewport));
    }, 400);
    return () => clearTimeout(id);
  }, [view, viewKey]);

  const onPersistRef = React.useRef(onPersist);
  onPersistRef.current = onPersist;
  const pendingSaveRef = React.useRef(false);

  const persistNow = () => {
    pendingSaveRef.current = false;
    applied.current = { tiles: tilesRef.current, frames: framesRef.current, view: viewRef.current };
    const projectView = initial.current.projectView && {
      ...initial.current.projectView,
      projects: deriveProjects(framesRef.current, tilesRef.current)
    };
    const stored = toStored({ tiles: tilesRef.current, view: viewRef.current, frames: framesRef.current, projectView });
    ownStates.current.add(stored);
    onPersistRef.current(stored);
  };
  const persistNowRef = React.useRef(persistNow);
  persistNowRef.current = persistNow;

  const [projectViewRevision, setProjectViewRevision] = React.useState(0);
  React.useEffect(() => {
    if (projectViewRevision) persistNowRef.current();
  }, [projectViewRevision]);

  React.useEffect(() => {
    if (interacting || !shouldPersist(applied.current, { tiles, frames, view }, isRemote())) return;
    pendingSaveRef.current = true;
    const id = setTimeout(() => persistNowRef.current(), 400);
    return () => clearTimeout(id);
  }, [tiles, view, frames, interacting]);

  React.useEffect(
    () => () => {
      if (pendingSaveRef.current) persistNowRef.current();
    },
    []
  );

  React.useEffect(() => registerPendingSave(() => {
    if (pendingSaveRef.current) persistNowRef.current();
  }), []);

  React.useEffect(() => {
    if (gridRef.current) drawGrid(gridRef.current, view);
  }, [view]);

  React.useEffect(() => {
    const onTheme = () => {
      if (gridRef.current) drawGrid(gridRef.current, viewRef.current);
    };
    window.addEventListener(THEME_EVENT, onTheme);
    return () => window.removeEventListener(THEME_EVENT, onTheme);
  }, []);

  React.useEffect(() => {
    if (firstRender.current) {
      firstRender.current = false;
      return;
    }
    const el = indicatorRef.current;
    if (!el) return;
    el.textContent = `${Math.round(view.k * 100)}%`;
    el.setAttribute('data-visible', 'true');
    clearTimeout(indicatorTimer.current);
    indicatorTimer.current = setTimeout(() => el.removeAttribute('data-visible'), INDICATOR_MS);
  }, [view.k]);

  React.useEffect(() => {
    const bg = bgRef.current;
    if (!bg) return;
    let prevW = bg.clientWidth;
    let prevH = bg.clientHeight;
    const ro = new ResizeObserver(() => {
      const w = bg.clientWidth;
      const h = bg.clientHeight;
      if (!w || !h) return;
      if (focusRaf.current) {
        prevW = w;
        prevH = h;
        return;
      }
      const v = viewRef.current;
      const next = { ...v, x: v.x + (w - prevW) / 2, y: v.y + (h - prevH) / 2 };
      viewRef.current = next;
      setView(next);
      prevW = w;
      prevH = h;
      if (gridRef.current) drawGrid(gridRef.current, next);
    });
    ro.observe(bg);
    return () => ro.disconnect();
  }, []);

  React.useEffect(() => {
    const bg = bgRef.current;
    if (!bg) return;
    const onScroll = () => {
      bg.scrollLeft = 0;
      bg.scrollTop = 0;
    };
    bg.addEventListener('scroll', onScroll);
    return () => bg.removeEventListener('scroll', onScroll);
  }, []);

  React.useEffect(() => {
    const onMove = (e: PointerEvent) => {
      const rect = bgRef.current?.getBoundingClientRect();
      if (!rect) return;
      const v = viewRef.current;
      mouseRef.current = { x: (e.clientX - rect.left - v.x) / v.k, y: (e.clientY - rect.top - v.y) / v.k };
    };
    window.addEventListener('pointermove', onMove);
    return () => window.removeEventListener('pointermove', onMove);
  }, []);

  React.useEffect(
    () => () => {
      cancelAnimationFrame(snapRaf.current);
      cancelAnimationFrame(focusRaf.current);
      clearTimeout(snapTimer.current);
      clearTimeout(indicatorTimer.current);
    },
    []
  );

  const cellW = useTermCellWidth();

  React.useEffect(() => {
    setTiles((prev) => {
      const next = prev.map((t) => {
        if (t.type !== 'term') return t;
        const { width, height } = snapTermSize(t.width, t.height, cellW);
        if (Math.abs(width - t.width) < 0.01 && Math.abs(height - t.height) < 0.01) return t;
        return { ...t, width, height };
      });
      return next.some((t, i) => t !== prev[i]) ? next : prev;
    });
  }, [cellW]);

  const nextTermSize = React.useCallback((current: Tile[]): { width: number; height: number } => {
    const last = lastTermSize.current ?? [...current].reverse().find((t) => t.type === 'term');
    return snapTermSize(last?.width ?? TILE_WIDTH, last?.height ?? TILE_HEIGHT, termMetrics.cellW);
  }, []);

  const placeTerm = React.useCallback((seed: Pick<Tile, 'id' | 'cwd' | 'orchWorker'>, at?: { x: number; y: number }) => {
    setView((v) => {
      const p = at ?? mouseRef.current;
      const cx = p ? p.x : (window.innerWidth / 2 - v.x) / v.k;
      const cy = p ? p.y : ((window.innerHeight - TOOLBAR_HEIGHT) / 2 - v.y) / v.k;
      setTiles((prev) => {
        if (prev.some((tile) => tile.id === seed.id)) return prev;
        const { width, height } = nextTermSize(prev);
        return [
          ...prev,
          {
            ...seed,
            type: 'term',
            x: cx,
            y: cy,
            width,
            height,
            zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1
          }
        ];
      });
      return v;
    });
  }, [nextTermSize]);

  const addTile = React.useCallback(
    (at?: { x: number; y: number }, cwd?: string) => placeTerm({ id: createId(), ...(cwd ? { cwd } : {}) }, at),
    [placeTerm]
  );

  // Refs are updated right away so focusFrame can find the new frame before the next render.
  const openProject = React.useCallback((path: string, near: { x: number; y: number }, nearestSide = false): string => {
    const next = openProjectWithTile({
      path,
      near,
      nearestSide,
      cellW: termMetrics.cellW,
      sizing: currentProjectSizing(),
      tiles: tilesRef.current,
      frames: framesRef.current,
      spacing: currentLayoutSpacing(),
      tile: { id: createId(), type: 'term', cwd: path, ...nextTermSize(tilesRef.current) }
    });
    tilesRef.current = next.tiles;
    framesRef.current = next.frames;
    setTiles(next.tiles);
    setFrames(next.frames);
    return next.frameId;
  }, [nextTermSize]);

  const placeGroupedTerm = React.useCallback(
    (id: string, cwd: string, group: { id: string; title: string }, orchWorker?: boolean) => {
      setView((v) => {
        const cx = (window.innerWidth / 2 - v.x) / v.k;
        const cy = ((window.innerHeight - TOOLBAR_HEIGHT) / 2 - v.y) / v.k;
        const prevTiles = tilesRef.current;
        const prevFrames = framesRef.current;
        const last = [...prevTiles].reverse().find((t) => t.type === 'term');
        const width = last?.width ?? TILE_WIDTH;
        const height = last?.height ?? TILE_HEIGHT;
        const zIndex = prevTiles.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
        const spacing = currentLayoutSpacing();
        const existing = prevFrames.find((f) => f.groupId === group.id);
        if (existing) {
          const result = placeTileInFrame({
            frame: existing, frames: prevFrames, width, height, tiles: prevTiles, spacing
          });
          setTiles((prev) => prev.some((tile) => tile.id === id) ? prev : [
            ...prev,
            { id, cwd, type: 'term' as const, runId: group.id, orchWorker, x: result.x, y: result.y, width, height, zIndex }
          ]);
          if (result.frame !== null) {
            const patch = result.frame;
            setFrames((prev) => prev.map((f) => (f.id === existing.id ? { ...f, ...patch } : f)));
          }
        } else {
          const pad = spacing.pad;
          const newFrameId = createId();
          setFrames((prev) => [
            ...prev,
            {
              id: newFrameId,
              groupId: group.id,
              title: group.title,
              color: FRAME_COLOR,
              x: cx - pad,
              y: cy - pad,
              width: width + pad * 2,
              height: height + pad * 2
            }
          ]);
          setTiles((prev) => prev.some((tile) => tile.id === id) ? prev : [
            ...prev,
            { id, cwd, type: 'term' as const, runId: group.id, orchWorker, x: cx, y: cy, width, height, zIndex }
          ]);
        }
        return v;
      });
    },
    []
  );

  const placeChat = React.useCallback(
    (seed: Pick<Tile, 'id' | 'cwd' | 'chatSessionId' | 'chatProvider' | 'chatResumeProvider' | 'chatResumeId'>, at?: { x: number; y: number }) => {
      setView((v) => {
        const cx = at ? at.x : (window.innerWidth / 2 - v.x) / v.k;
        const cy = at ? at.y : ((window.innerHeight - TOOLBAR_HEIGHT) / 2 - v.y) / v.k;
        setTiles((prev) => {
          if (prev.some((tile) => tile.id === seed.id)) return prev;
          const width = CHAT_WIDTH;
          const height = CHAT_HEIGHT;
          const tile: Tile = {
            ...seed,
            type: 'chat',
            x: cx - width / 2,
            y: cy - height / 2,
            width,
            height,
            zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1
          };
          const framePath = framesRef.current.find((f) => f.path && tileInFrame(f, tile))?.path;
          const sibling = seed.cwd ? prev.find((t) => t.cwd === seed.cwd && t.workspacePath)?.workspacePath : undefined;
          const project = framePath ?? sibling ?? (seed.cwd ? projectRootPath(seed.cwd) : undefined);
          return [...prev, project ? { ...tile, folderPath: project, workspacePath: project } : tile];
        });
        return v;
      });
    },
    []
  );

  const openRemoteTile = React.useCallback(
    (request: TileOpenRequest) => {
      const { tileId, cwd, group, orchWorker, type, chatSessionId, chatProvider } = request;
      if (type === 'chat') {
        placeChat({ id: tileId, cwd, ...(chatSessionId ? { chatSessionId } : {}), ...(chatProvider ? { chatProvider } : {}) });
        return;
      }
      if (!group) { placeTerm({ id: tileId, cwd, orchWorker }); return; }
      placeGroupedTerm(tileId, cwd, group, orchWorker);
    },
    [placeTerm, placeGroupedTerm, placeChat]
  );

  const addRunView = React.useCallback((srcId: string, cwd: string, sessionId: string, cmd: string) => {
    setTiles((prev) => {
      const existing = prev.find((t) => t.runCwd && t.ptySessionId === sessionId);
      if (existing) {
        setActiveTile(existing.id);
        return prev;
      }
      const src = prev.find((t) => t.id === srcId);
      const width = src?.width ?? TILE_WIDTH;
      const height = src?.height ?? TILE_HEIGHT;
      const id = createId();
      setActiveTile(id);
      return [
        ...prev,
        {
          id,
          type: 'term' as const,
          runCwd: cwd,
          ptySessionId: sessionId,
          cwd,
          autoTitle: cmd,
          x: src ? src.x + src.width + currentLayoutSpacing().gap : 0,
          y: src ? src.y : 0,
          width,
          height,
          zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1
        }
      ];
    });
  }, []);

  const addNote = React.useCallback((center?: { x: number; y: number }, projectPath?: string) => {
    setView((v) => {
      const cx = center ? center.x : (window.innerWidth / 2 - v.x) / v.k;
      const cy = center ? center.y : ((window.innerHeight - TOOLBAR_HEIGHT) / 2 - v.y) / v.k;
      setTiles((prev) => {
        const note: Tile = {
          id: createId(),
          type: 'note',
          x: cx - NOTE_WIDTH / 2,
          y: cy - NOTE_HEIGHT / 2,
          width: NOTE_WIDTH,
          height: NOTE_HEIGHT,
          color: NOTE_DEFAULT_COLOR,
          content: '',
          renderOnly: noteRenderDefault.current,
          zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1
        };
        const project = projectPath ?? framesRef.current.find((f) => f.path && tileInFrame(f, note))?.path;
        return [...prev, project ? { ...note, folderPath: project, workspacePath: project } : note];
      });
      return v;
    });
  }, []);

  const addChatTile = React.useCallback(
    (at?: { x: number; y: number }, cwd?: string, resume?: { provider: ChatProvider; providerSessionId: string }, sessionId?: string) =>
      placeChat(
        {
          id: createId(),
          ...(cwd ? { cwd } : {}),
          ...(resume ? { chatResumeProvider: resume.provider, chatResumeId: resume.providerSessionId } : {}),
          ...(sessionId ? { chatSessionId: sessionId } : {})
        },
        at
      ),
    [placeChat]
  );

  const addFile = React.useCallback((cwd: string, filePath: string, type: 'code' | 'editor') => {
    setView((v) => {
      const cx = (window.innerWidth / 2 - v.x) / v.k;
      const cy = ((window.innerHeight - TOOLBAR_HEIGHT) / 2 - v.y) / v.k;
      setTiles((prev) => [
        ...prev,
        {
          id: createId(),
          type,
          cwd,
          filePath,
          autoTitle: filePath.split(/[\\/]/).pop(),
          x: cx - TILE_WIDTH / 2,
          y: cy - TILE_HEIGHT / 2,
          width: TILE_WIDTH,
          height: TILE_HEIGHT,
          zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1
        }
      ]);
      return v;
    });
  }, []);

  const addCode = React.useCallback((cwd: string, filePath: string) => addFile(cwd, filePath, 'code'), [addFile]);

  const addEditor = React.useCallback((cwd: string, filePath: string) => addFile(cwd, filePath, 'editor'), [addFile]);

  const addOrchBoard = React.useCallback((runId: string, nearTileId?: string, cwd?: string, frameId?: string): string => {
    const existing = tilesRef.current.find((t) => t.type === 'orch' && runId && t.runId === runId);
    if (existing) {
      setActiveTile(existing.id);
      return existing.id;
    }
    const id = createId();
    const nearTile = nearTileId ? tilesRef.current.find((t) => t.id === nearTileId) : undefined;
    const frame = frameId ? framesRef.current.find((f) => f.id === frameId) : undefined;
    const resolvedCwd = cwd ?? nearTile?.cwd ?? frame?.path ?? '';
    setView((v) => {
      const cx = (window.innerWidth / 2 - v.x) / v.k;
      const cy = ((window.innerHeight - TOOLBAR_HEIGHT) / 2 - v.y) / v.k;
      let x: number;
      let y: number;
      if (frame) {
        const placed = placeTileInFrame({ frame, tiles: tilesRef.current, frames: framesRef.current, width: 720, height: 420, spacing: currentLayoutSpacing() });
        x = placed.x;
        y = placed.y;
        const grown = placed.frame;
        if (grown) setFrames((prev) => withFramePatched(prev, frame.id, grown));
      } else if (nearTile) {
        x = nearTile.x + nearTile.width + 16;
        y = nearTile.y;
      } else {
        ({ x, y } = findFreeRect({ width: 720, height: 420, near: { x: cx - 360, y: cy - 210 }, obstacles: [...tilesRef.current, ...framesRef.current] }));
      }
      setTiles((prev) => [
        ...prev,
        { id, type: 'orch' as const, runId, cwd: resolvedCwd, x, y, width: 720, height: 420, zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1 }
      ]);
      setActiveTile(id);
      if (frame || nearTile) return v;
      const bg = bgRef.current;
      const next = { ...v, x: (bg?.clientWidth ?? window.innerWidth) / 2 - (x + 360) * v.k, y: (bg?.clientHeight ?? window.innerHeight - TOOLBAR_HEIGHT) / 2 - (y + 210) * v.k };
      viewRef.current = next;
      return next;
    });
    return id;
  }, []);

  const addTasksTile = React.useCallback((sourceId: string, focus = true) => {
    const existing = tilesRef.current.find((t) => t.type === 'tasks' && t.taskSource === sourceId);
    if (existing) {
      if (focus) setActiveTile(existing.id);
      return;
    }
    const source = tilesRef.current.find((t) => t.id === sourceId);
    const open = getTasksOpen();
    if (!source || open === 'inline') return;
    const id = createId();
    const { x, y, width, height } = placeTasksTile(source, tilesRef.current.filter((t) => t.id !== sourceId), open);
    // Two tasks seen in one read ask twice before the first tile is in tilesRef.
    setTiles((prev) =>
      prev.some((t) => t.type === 'tasks' && t.taskSource === sourceId)
        ? prev
        : [...prev, { id, type: 'tasks' as const, taskSource: sourceId, cwd: source.cwd, x, y, width, height, zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1 }]
    );
    if (focus) setActiveTile(id);
  }, []);

  const patchTile = React.useCallback((id: string, patch: Partial<Tile>) => {
    setTiles((prev) => prev.map((t) => (t.id === id ? { ...t, ...patch } : t)));
  }, []);

  React.useEffect(() => {
    const off = listen<{ noteId: string; content: string }>('note:changed', (e) => {
      const { noteId, content } = e.payload;
      const stale = (t: Tile) => t.id === noteId && t.type === 'note' && t.content !== content;
      setTiles((prev) => (prev.some(stale) ? prev.map((t) => (stale(t) ? { ...t, content } : t)) : prev));
    });
    return () => {
      void off.then((un) => un());
    };
  }, []);

  const bindKey = React.useCallback((id: string) => {
    const tile = tilesRef.current.find((t) => t.id === id);
    return tile?.ptySessionId ?? id;
  }, []);

  const linkNoteTo = React.useCallback((noteId: string, termId: string) => {
    const note = tilesRef.current.find((t) => t.id === noteId);
    if (!note) return;
    setTiles((prev) =>
      prev.map((t) => (t.id === noteId ? { ...t, linkedTo: [...new Set([...(t.linkedTo ?? []), termId])] } : t))
    );
    void linkNote(noteId, bindKey(termId), noteLinkTitle(note)).catch(() => {});
  }, [bindKey]);

  const unlinkNoteFrom = React.useCallback((noteId: string, termId: string) => {
    setTiles((prev) =>
      prev.map((t) => (t.id === noteId ? { ...t, linkedTo: (t.linkedTo ?? []).filter((id) => id !== termId) } : t))
    );
    const note = tilesRef.current.find((t) => t.id === noteId);
    const term = tilesRef.current.find((t) => t.id === termId);
    if (!inSameFrame(framesRef.current, note, term)) void unlinkNote(noteId, bindKey(termId)).catch(() => {});
  }, [bindKey]);

  const linkTermTo = React.useCallback((termId: string, peerId: string) => {
    const a = tilesRef.current.find((t) => t.id === termId);
    const b = tilesRef.current.find((t) => t.id === peerId);
    if (!a || !b || termId === peerId || (b.linkedTo ?? []).includes(termId)) return;
    setTiles((prev) =>
      prev.map((t) => (t.id === termId ? { ...t, linkedTo: [...new Set([...(t.linkedTo ?? []), peerId])] } : t))
    );
    void linkTerm(bindKey(termId), termName(a), bindKey(peerId), termName(b)).catch(() => {});
  }, [bindKey]);

  const unlinkTermFrom = React.useCallback((termId: string, peerId: string) => {
    setTiles((prev) =>
      prev.map((t) =>
        t.id === termId || t.id === peerId
          ? { ...t, linkedTo: (t.linkedTo ?? []).filter((id) => id !== termId && id !== peerId) }
          : t
      )
    );
    const term = tilesRef.current.find((t) => t.id === termId);
    const peer = tilesRef.current.find((t) => t.id === peerId);
    if (!inSameFrame(framesRef.current, term, peer)) void unlinkTerm(bindKey(termId), bindKey(peerId)).catch(() => {});
  }, [bindKey]);

  const closeTile = React.useCallback((id: string) => {
    clearTileNotifications(id);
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
    if (closing?.type === 'chat') {
      for (const t of tilesRef.current) {
        if (t.type === 'note' && (t.linkedTo ?? []).includes(id)) void unlinkNote(t.id, id).catch(() => {});
      }
    }
    setTiles((prev) =>
      prev
        .filter((t) => t.id !== id)
        .map((t) => ((t.linkedTo ?? []).includes(id) ? { ...t, linkedTo: (t.linkedTo ?? []).filter((x) => x !== id) } : t))
    );
    setActiveTile((a) => (a === id ? null : a));
    if (!isWorker) {
      void killPtySession(id);
      endTasks(id);
    }
  }, [bindKey]);

  const sleepTile = React.useCallback((id: string) => {
    setTiles((prev) => prev.map((t) => (t.id === id ? { ...t, dormant: true } : t)));
    void killPtySession(id);
    endTasks(id);
  }, []);

  const wakeTile = React.useCallback((id: string) => {
    setTiles((prev) => prev.map((t) => (t.id === id ? { ...t, dormant: undefined } : t)));
  }, []);

  const reopenTile = React.useCallback(() => {
    const stack = loadClosed();
    const tile = stack.pop();
    saveClosed(stack);
    if (!tile) return;
    setTiles((prev) => {
      if (prev.some((t) => t.id === tile.id)) return prev;
      const zIndex = prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1;
      return [...prev, { ...tile, zIndex, dormant: undefined, tabClosed: undefined, ptySessionId: undefined }];
    });
    setActiveTile(tile.id);
  }, []);

  const duplicateTile = React.useCallback((id: string) => {
    const src = tilesRef.current.find((t) => t.id === id);
    if (!src) return;
    const copyId = createId();
    const spot = placeBeside({ src, tiles: tilesRef.current, frames: framesRef.current, spacing: currentLayoutSpacing() });
    if (spot.frame) {
      const { id: frameId, rect } = spot.frame;
      setFrames((prev) => prev.map((f) => (f.id === frameId ? { ...f, ...rect } : f)));
    }
    setTiles((prev) => [
      ...prev,
      {
        ...src,
        id: copyId,
        x: spot.x,
        y: spot.y,
        zIndex: prev.reduce((m, t) => Math.max(m, t.zIndex), 0) + 1,
        dormant: undefined,
        tabClosed: undefined,
        ptySessionId: undefined,
        content: undefined
      }
    ]);
    setActiveTile(copyId);
  }, []);

  const setTileCwd = React.useCallback((id: string, cwd: string, branch?: string) => {
    const autoTitle = cwd;
    const stale = (t: Tile) => t.id === id && (t.cwd !== cwd || t.autoTitle !== autoTitle || t.branch !== branch);
    setTiles((prev) => (prev.some(stale) ? prev.map((t) => (stale(t) ? { ...t, cwd, autoTitle, branch } : t)) : prev));
  }, []);

  const setTileOscTitle = React.useCallback((id: string, title: string) => {
    const oscTitle = title.trim() || undefined;
    const stale = (t: Tile) => t.id === id && t.oscTitle !== oscTitle;
    setTiles((prev) => (prev.some(stale) ? prev.map((t) => (stale(t) ? { ...t, oscTitle } : t)) : prev));
  }, []);

  const moveTile = React.useCallback((id: string, rawX: number, rawY: number) => {
    const prev = tilesRef.current;
    const moving = prev.find((t) => t.id === id);
    if (!moving) return;
    const sel = selectedRef.current;
    if (sel.has(id) && sel.size > 1) {
      const dx = rawX - moving.x;
      const dy = rawY - moving.y;
      const members = prev.filter((t) => sel.has(t.id) && !t.pinned);
      if (!members.length) return;
      const bounds = boundsOf(members);
      const box = { ...bounds, x: bounds.x + dx, y: bounds.y + dy };
      const rest = [...prev.filter((t) => !sel.has(t.id)), ...framesRef.current];
      const snap = computeDragSnap(box, rest, SNAP_PX / viewRef.current.k);
      const fdx = dx + (snap.x ?? box.x) - box.x;
      const fdy = dy + (snap.y ?? box.y) - box.y;
      setTiles((p) => p.map((t) => (sel.has(t.id) && !t.pinned ? { ...t, x: t.x + fdx, y: t.y + fdy } : t)));
      return;
    }
    const cand = { ...moving, x: rawX, y: rawY };
    const others = [...prev.filter((t) => t.id !== id), ...framesRef.current];
    const snap = computeDragSnap(cand, others, SNAP_PX / viewRef.current.k);
    setTiles((p) => p.map((t) => (t.id === id ? { ...t, x: snap.x ?? rawX, y: snap.y ?? rawY } : t)));
  }, []);

  const resizeTile = React.useCallback((id: string, dir: string, dx: number, dy: number) => {
    const k = viewRef.current.k;
    const wdx = dx / k;
    const wdy = dy / k;
    const prev = tilesRef.current;
    const tile = prev.find((t) => t.id === id);
    if (!tile) return;
    const raw = resizeRaw.current?.id === id ? resizeRaw.current : { id, x: tile.x, y: tile.y, width: tile.width, height: tile.height };
    let { x, y, width, height } = raw;
    if (dir.includes('e')) width = Math.max(TILE_MIN_WIDTH, width + wdx);
    if (dir.includes('s')) height = Math.max(TILE_MIN_HEIGHT, height + wdy);
    if (dir.includes('w')) {
      const nw = Math.max(TILE_MIN_WIDTH, width - wdx);
      x += width - nw;
      width = nw;
    }
    if (dir.includes('n')) {
      const nh = Math.max(TILE_MIN_HEIGHT, height - wdy);
      y += height - nh;
      height = nh;
    }
    resizeRaw.current = { id, x, y, width, height };
    const others = [...prev.filter((t) => t.id !== id), ...framesRef.current];
    const snap = computeResizeSnap({ x, y, width, height }, dir, others, SNAP_PX / k, TILE_MIN_WIDTH, TILE_MIN_HEIGHT);
    if (tile.type === 'term') {
      const snapped = snapTermSize(snap.width, snap.height, termMetrics.cellW);
      const nx = dir.includes('w') ? snap.x + snap.width - snapped.width : snap.x;
      const ny = dir.includes('n') ? snap.y + snap.height - snapped.height : snap.y;
      lastTermSize.current = snapped;
      setTiles((p) => p.map((t) => (t.id === id ? { ...t, x: nx, y: ny, ...snapped } : t)));
      return;
    }
    setTiles((p) => p.map((t) => (t.id === id ? { ...t, x: snap.x, y: snap.y, width: snap.width, height: snap.height } : t)));
  }, []);

  const snapTile = React.useCallback((id: string) => {
    resizeRaw.current = null;
    const sel = selectedRef.current;
    const group = sel.has(id) && sel.size > 1 ? sel : new Set([id]);
    setTiles((prev) => {
      const members = prev.filter((t) => group.has(t.id) && (group.size === 1 || !t.pinned));
      if (!members.length) return prev;
      const others = [...prev.filter((t) => !group.has(t.id)), ...framesRef.current];
      if (members.length === 1) {
        const rect = settleRect({ rect: members[0]!, others, cell: CELL, minW: TILE_MIN_WIDTH, minH: TILE_MIN_HEIGHT });
        if (members[0]!.type === 'term') {
          const size = snapTermSize(members[0]!.width, members[0]!.height, termMetrics.cellW);
          return prev.map((t) => (t.id === members[0]!.id ? { ...t, x: rect.x, y: rect.y, ...size } : t));
        }
        return prev.map((t) => (t.id === members[0]!.id ? { ...t, ...rect } : t));
      }
      const { dx, dy } = settleOffset(boundsOf(members), others, CELL);
      if (!dx && !dy) return prev;
      const ids = new Set(members.map((t) => t.id));
      return prev.map((t) => (ids.has(t.id) ? { ...t, x: t.x + dx, y: t.y + dy } : t));
    });
  }, []);

  const resetZoom = React.useCallback(() => {
    setView((v) => {
      const cx = window.innerWidth / 2;
      const cy = (window.innerHeight - TOOLBAR_HEIGHT) / 2;
      const wx = (cx - v.x) / v.k;
      const wy = (cy - v.y) / v.k;
      return { k: 1, x: cx - wx, y: cy - wy };
    });
  }, []);

  const snapBack = React.useCallback(() => {
    const animate = () => {
      const v = viewRef.current;
      const target = restTarget(v.k, maxZoom());
      let k = v.k + (target - v.k) * 0.4;
      const done = Math.abs(k - target) < 0.002;
      if (done) k = target;
      const ratio = k / v.k - 1;
      const next = { k, x: v.x - (focal.current.x - v.x) * ratio, y: v.y - (focal.current.y - v.y) * ratio };
      viewRef.current = next;
      setView(next);
      snapRaf.current = done ? 0 : requestAnimationFrame(animate);
    };
    snapRaf.current = requestAnimationFrame(animate);
  }, []);

  const onWheel = (e: React.WheelEvent) => {
    if (e.shiftKey) {
      setView((v) => ({ ...v, x: v.x - (e.deltaX || e.deltaY) * 1.2 }));
      return;
    }
    if (e.ctrlKey) {
      setView((v) => ({ ...v, x: v.x - e.deltaX * 1.2, y: v.y - e.deltaY * 1.2 }));
      return;
    }
    const tileEl = (e.target as Element).closest('[data-tile]');
    if (tileEl && tileEl.getAttribute('data-tile') === activeTile) return;
    cancelAnimationFrame(snapRaf.current);
    snapRaf.current = 0;
    clearTimeout(snapTimer.current);

    const rect = e.currentTarget.getBoundingClientRect();
    const px = e.clientX - rect.left;
    const py = e.clientY - rect.top;
    focal.current = { x: px, y: py };

    const ceil = maxZoom();
    const v = viewRef.current;
    const clamped = Math.sign(e.deltaY) * Math.min(Math.abs(e.deltaY), MAX_ZOOM_DELTA);
    let factor = Math.exp((-clamped * 0.6) / 100);
    if (v.k >= ceil && factor > 1) {
      const overshoot = v.k / ceil - 1;
      factor = 1 + (factor - 1) / (1 + overshoot * RUBBER_K);
    } else if (v.k <= ZOOM_MIN && factor < 1) {
      const overshoot = ZOOM_MIN / v.k - 1;
      factor = 1 - (1 - factor) / (1 + overshoot * RUBBER_K);
    }
    const k = v.k * factor;
    const ratio = k / v.k - 1;
    const next = { k, x: v.x - (px - v.x) * ratio, y: v.y - (py - v.y) * ratio };
    viewRef.current = next;
    setView(next);
    if (k > ceil || k < ZOOM_MIN) snapTimer.current = setTimeout(snapBack, SNAP_DELAY);
  };

  const onBgPointerDown = (e: React.PointerEvent) => {
    const tileEl = (e.target as Element).closest('[data-tile]');
    const tileId = tileEl?.getAttribute('data-tile') ?? null;
    const pan = e.button === 1;
    if (!pan && tileId && tileId === activeTile) return;
    cancelAnimationFrame(snapRaf.current);
    snapRaf.current = 0;
    clearTimeout(snapTimer.current);
    if (pan) e.preventDefault();
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    if (!pan && !tileId && e.button === 0) {
      marqueeRef.current = { ox: e.clientX, oy: e.clientY, add: e.shiftKey };
      return;
    }
    panRef.current = { ox: e.clientX, oy: e.clientY, vx: view.x, vy: view.y, moved: false, pan, activateId: tileId };
  };

  const onBgPointerMove = (e: React.PointerEvent) => {
    const m = marqueeRef.current;
    if (m) {
      const rect = bgRef.current?.getBoundingClientRect();
      if (!rect) return;
      setMarquee({
        x: Math.min(m.ox, e.clientX) - rect.left,
        y: Math.min(m.oy, e.clientY) - rect.top,
        width: Math.abs(e.clientX - m.ox),
        height: Math.abs(e.clientY - m.oy)
      });
      return;
    }
    const p = panRef.current;
    if (!p) return;
    if (!p.moved && Math.hypot(e.clientX - p.ox, e.clientY - p.oy) > 4) p.moved = true;
    if (p.pan) setView((v) => ({ ...v, x: p.vx + (e.clientX - p.ox), y: p.vy + (e.clientY - p.oy) }));
  };

  const endPan = () => {
    const m = marqueeRef.current;
    if (m) {
      marqueeRef.current = null;
      const box = marquee;
      setMarquee(null);
      if (!box || (box.width < 4 && box.height < 4)) {
        setActiveTile(null);
        if (!m.add) setSelected((prev) => (prev.size ? new Set() : prev));
        return;
      }
      const v = viewRef.current;
      const x1 = (box.x - v.x) / v.k;
      const y1 = (box.y - v.y) / v.k;
      const x2 = (box.x + box.width - v.x) / v.k;
      const y2 = (box.y + box.height - v.y) / v.k;
      const hits = tilesRef.current
        .filter((t) => t.x < x2 && t.x + t.width > x1 && t.y < y2 && t.y + t.height > y1)
        .map((t) => t.id);
      setSelected((prev) => (m.add ? new Set([...prev, ...hits]) : new Set(hits)));
      setActiveTile(null);
      return;
    }
    const p = panRef.current;
    panRef.current = null;
    const k = viewRef.current.k;
    if (k > maxZoom() || k < ZOOM_MIN) snapBack();
    if (p && !p.moved && !p.pan) {
      if (p.activateId && selectedRef.current.has(p.activateId)) return;
      setActiveTile(p.activateId);
      if (p.activateId) setSelected((prev) => (prev.size && !prev.has(p.activateId!) ? new Set() : prev));
    }
  };

  const activateTile = React.useCallback((id: string) => {
    setActiveTile(id);
    setSelected((prev) => (prev.size && !prev.has(id) ? new Set() : prev));
  }, []);

  const toggleSelect = React.useCallback((id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  const clearSelection = React.useCallback(() => setSelected((prev) => (prev.size ? new Set() : prev)), []);

  const framePosRef = React.useRef<{ id: string; x: number; y: number } | null>(null);

  const dragFrame = React.useCallback((id: string, x: number, y: number, members: FrameMember[]) => {
    const frame = framesRef.current.find((f) => f.id === id);
    if (!frame) return;
    const memberIds = new Set(members.map((m) => m.id));
    const others = [...tilesRef.current.filter((t) => !memberIds.has(t.id)), ...framesRef.current.filter((f) => f.id !== id)];
    const snap = computeDragSnap({ ...frame, x, y }, others, SNAP_PX / viewRef.current.k);
    const fx = snap.x ?? x;
    const fy = snap.y ?? y;
    const ddx = fx - x;
    const ddy = fy - y;
    framePosRef.current = { id, x: fx, y: fy };
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, x: fx, y: fy } : f)));
    if (members.length === 0) return;
    const pos = new Map(members.map((m) => [m.id, m]));
    setTiles((prev) => prev.map((t) => (pos.has(t.id) ? { ...t, x: pos.get(t.id)!.x + ddx, y: pos.get(t.id)!.y + ddy } : t)));
  }, []);

  const resizeFrame = React.useCallback((id: string, dir: string, dx: number, dy: number) => {
    const k = viewRef.current.k;
    const wdx = dx / k;
    const wdy = dy / k;
    const frame = framesRef.current.find((f) => f.id === id);
    if (!frame) return;
    const raw = resizeRaw.current?.id === id ? resizeRaw.current : { id, x: frame.x, y: frame.y, width: frame.width, height: frame.height };
    let { x, y, width, height } = raw;
    if (dir.includes('e')) width = Math.max(FRAME_MIN_WIDTH, width + wdx);
    if (dir.includes('s')) height = Math.max(FRAME_MIN_HEIGHT, height + wdy);
    if (dir.includes('w')) {
      const nw = Math.max(FRAME_MIN_WIDTH, width - wdx);
      x += width - nw;
      width = nw;
    }
    if (dir.includes('n')) {
      const nh = Math.max(FRAME_MIN_HEIGHT, height - wdy);
      y += height - nh;
      height = nh;
    }
    resizeRaw.current = { id, x, y, width, height };
    const others = [...tilesRef.current, ...framesRef.current.filter((f) => f.id !== id)];
    const snap = computeResizeSnap({ x, y, width, height }, dir, others, SNAP_PX / k, FRAME_MIN_WIDTH, FRAME_MIN_HEIGHT);
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, x: snap.x, y: snap.y, width: snap.width, height: snap.height } : f)));
  }, []);

  const snapFrame = React.useCallback((id: string) => {
    resizeRaw.current = null;
    setFrames((prev) => {
      const frame = prev.find((f) => f.id === id);
      if (!frame) return prev;
      const others = [...tilesRef.current, ...prev.filter((f) => f.id !== id)];
      const rect = settleRect({ rect: frame, others, cell: CELL, minW: FRAME_MIN_WIDTH, minH: FRAME_MIN_HEIGHT });
      return prev.map((f) => (f.id === id ? { ...f, ...rect } : f));
    });
  }, []);

  const settleFrameDrag = React.useCallback((id: string, memberIds: string[]) => {
    const dropped = framePosRef.current;
    framePosRef.current = null;
    const frame = framesRef.current.find((f) => f.id === id);
    if (!frame) return;
    const members = new Set(memberIds);
    const others = [...tilesRef.current.filter((t) => !members.has(t.id)), ...framesRef.current.filter((f) => f.id !== id)];
    const { dx, dy } = settleOffset(dropped?.id === id ? { ...frame, x: dropped.x, y: dropped.y } : frame, others, CELL);
    if (!dx && !dy) return;
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, x: f.x + dx, y: f.y + dy } : f)));
    setTiles((prev) => prev.map((t) => (members.has(t.id) ? { ...t, x: t.x + dx, y: t.y + dy } : t)));
  }, []);

  const createFrame = React.useCallback((frame: Omit<Frame, 'id'>): string => {
    const id = createId();
    setFrames((prev) => [...prev, { ...frame, id }]);
    return id;
  }, []);

  const patchFrame = React.useCallback((id: string, patch: Partial<Omit<Frame, 'id'>>) => {
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, ...patch } : f)));
  }, []);

  const placeTiles = React.useCallback((moves: { id: string; x: number; y: number }[]) => {
    const posMap = new Map(moves.map((m) => [m.id, m]));
    setTiles((prev) => prev.map((t) => {
      const m = posMap.get(t.id);
      return m ? { ...t, x: m.x, y: m.y } : t;
    }));
  }, []);

  const renameFrame = React.useCallback((id: string, title: string) => {
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, title } : f)));
  }, []);

  const recolorFrame = React.useCallback((id: string, color: string) => {
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, color } : f)));
  }, []);

  const toggleFrameOrderLock = React.useCallback((id: string) => {
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, orderLocked: !f.orderLocked } : f)));
  }, []);

  const removeFrame = React.useCallback((id: string) => {
    const frame = framesRef.current.find((f) => f.id === id);
    setFrames((prev) => prev.filter((f) => f.id !== id));
    if (frame?.path && initial.current.projectView) {
      const result = applyDeleteProject({ frames: framesRef.current, tiles: tilesRef.current, projectView: initial.current.projectView, frameId: id });
      initial.current = { ...initial.current, projectView: result.projectView };
      if (result.tiles !== tilesRef.current) {
        tilesRef.current = result.tiles;
        setTiles(result.tiles);
      }
      setProjectViewRevision((r) => r + 1);
    }
  }, []);

  const removeFrameWithTiles = React.useCallback((id: string) => {
    const frame = framesRef.current.find((f) => f.id === id);
    if (!frame) return;
    const memberTiles = tilesRef.current.filter((t) => tileInFrame(frame, t));
    setFrames((prev) => prev.filter((f) => f.id !== id));
    for (const tile of memberTiles) closeTile(tile.id);
    if (frame.path && initial.current.projectView) {
      const result = applyDeleteProject({ frames: framesRef.current, tiles: tilesRef.current, projectView: initial.current.projectView, frameId: id });
      initial.current = { ...initial.current, projectView: result.projectView };
      setProjectViewRevision((r) => r + 1);
    }
  }, [closeTile]);

  const fitFrame = React.useCallback((id: string) => {
    const frame = framesRef.current.find((f) => f.id === id);
    if (!frame) return;
    const members = tilesRef.current.filter((t) => tileInFrame(frame, t));
    if (!members.length) return;
    const box = frameBounds(members, currentLayoutSpacing().pad);
    setFrames((prev) => prev.map((f) => (f.id === id ? { ...f, ...box } : f)));
  }, []);

  const applyReorder = React.useCallback((plan: ReorderPlan | null) => {
    if (!plan) return;
    animateLayout();
    setFrames((prev) => prev.map((f) => (plan.frames.has(f.id) ? { ...f, ...plan.frames.get(f.id) } : f)));
    setTiles((prev) => prev.map((t) => (plan.tiles.has(t.id) ? { ...t, ...plan.tiles.get(t.id) } : t)));
  }, [animateLayout]);

  const reorderFrame = React.useCallback(
    (id: string, arrangement: FrameArrangement) =>
      applyReorder(
        planFrameReorder({ id, arrangement, tiles: tilesRef.current, frames: framesRef.current, cellW: termMetrics.cellW, spacing: currentLayoutSpacing() })
      ),
    [applyReorder]
  );

  const reorderCanvas = React.useCallback(
    () => applyReorder(planCanvasReorder({ tiles: tilesRef.current, frames: framesRef.current, cellW: termMetrics.cellW, spacing: currentLayoutSpacing() })),
    [applyReorder]
  );

  const planCluster = React.useCallback((tiles: Tile[], frames: Frame[]) => {
    const rect = bgRef.current?.getBoundingClientRect();
    const aspect = rect?.height ? rect.width / rect.height : 16 / 9;
    return planCanvasCluster({ aspect, tiles, frames, cellW: termMetrics.cellW, spacing: currentLayoutSpacing() });
  }, []);

  const clusterCanvas = React.useCallback(
    () => applyReorder(planCluster(tilesRef.current, framesRef.current)),
    [applyReorder, planCluster]
  );

  const reorderFrameGroups = React.useCallback((from: string, to: string, place: DropPlace) => {
    setFrames((prev) => moveFrameOrder({ frames: prev, from, to, place }));
  }, []);

  const reorderProjects = React.useCallback((from: string, to: string, place: DropPlace) => {
    const nextFrames = moveFrameOrder({ frames: framesRef.current, from, to, place });
    framesRef.current = nextFrames;
    setFrames(nextFrames);
  }, []);

  const setProjectsOrder = React.useCallback((paths: string[]) => {
    const nextFrames = reorderFramesByPaths(framesRef.current, paths);
    framesRef.current = nextFrames;
    setFrames(nextFrames);
  }, []);

  const frameTiles = React.useCallback((ids: string[], path: string) => {
    const members = tilesRef.current.filter((t) => ids.includes(t.id));
    if (!members.length) return;
    const box = frameBounds(members, currentLayoutSpacing().pad);
    setFrames((prev) => [...prev, { id: createId(), ...box, title: projectName(path), color: FRAME_COLOR, path }]);
    setTiles((prev) => prev.map((t) => (ids.includes(t.id) && !tileMatchesProject(t, path) ? { ...t, workspacePath: path } : t)));
    setSelected((prev) => (prev.size ? new Set() : prev));
  }, []);

  const panTo = React.useCallback((x: number, y: number) => setView((v) => ({ ...v, x, y })), []);

  const glide = React.useCallback((cx: number, cy: number, tk: number) => {
    const bg = bgRef.current;
    if (!bg) return;
    cancelAnimationFrame(focusRaf.current);
    cancelAnimationFrame(snapRaf.current);
    clearTimeout(snapTimer.current);
    const start = viewRef.current;
    const sx = (bg.clientWidth / 2 - start.x) / start.k;
    const sy = (bg.clientHeight / 2 - start.y) / start.k;
    const t0 = performance.now();
    const step = (now: number) => {
      const p = Math.min((now - t0) / FOCUS_MS, 1);
      const e = 1 - Math.pow(1 - p, 3);
      const k = start.k + (tk - start.k) * e;
      const wx = sx + (cx - sx) * e;
      const wy = sy + (cy - sy) * e;
      const next = { k, x: bg.clientWidth / 2 - wx * k, y: bg.clientHeight / 2 - wy * k };
      viewRef.current = next;
      setView(next);
      focusRaf.current = p < 1 ? requestAnimationFrame(step) : 0;
    };
    focusRaf.current = requestAnimationFrame(step);
  }, []);

  const pending = (): boolean => {
    const bg = bgRef.current;
    return document.hidden || !bg?.clientWidth || !bg.clientHeight;
  };

  const focusTile = React.useCallback(
    function run(id: string, zoomToMax = false) {
      const tile = tilesRef.current.find((t) => t.id === id);
      if (!tile) return;
      if (pending()) {
        focusRaf.current = requestAnimationFrame(() => run(id, zoomToMax));
        return;
      }
      const tk = zoomToMax ? maxZoom() : viewRef.current.k;
      glide(tile.x + tile.width / 2, tile.y + tile.height / 2, tk);
    },
    [glide]
  );

  const centerTile = React.useCallback((id: string): boolean => {
    const bg = bgRef.current;
    const tile = tilesRef.current.find((t) => t.id === id);
    if (!tile || !bg || pending()) return false;
    const k = viewRef.current.k;
    const next = {
      k,
      x: bg.clientWidth / 2 - (tile.x + tile.width / 2) * k,
      y: bg.clientHeight / 2 - (tile.y + tile.height / 2) * k
    };
    viewRef.current = next;
    setView(next);
    return true;
  }, []);

  const focusFrame = React.useCallback(
    function run(id: string) {
      const bg = bgRef.current;
      const frame = framesRef.current.find((f) => f.id === id);
      if (!frame) return;
      if (!bg || pending()) {
        focusRaf.current = requestAnimationFrame(() => run(id));
        return;
      }
      const fit = Math.min(bg.clientWidth / frame.width, bg.clientHeight / frame.height) * 0.9;
      glide(frame.x + frame.width / 2, frame.y + frame.height / 2, Math.min(Math.max(fit, ZOOM_MIN), maxZoom()));
    },
    [glide]
  );

  return {
    view,
    tiles,
    panTo,
    bgRef,
    frames,
    endPan,
    marquee,
    selected,
    toggleSelect,
    clearSelection,
    addNote,
    addChatTile,
    addOrchBoard,
    addTasksTile,
    noteRenderDefault,
    focusTile,
    centerTile,
    focusFrame,
    gridRef,
    onWheel,
    addTile,
    openProject,
    openRemoteTile,
    addCode,
    addEditor,
    addRunView,
    patchTile,
    createFrame,
    patchFrame,
    placeTiles,
    duplicateTile,
    moveTile,
    snapTile,
    linkNoteTo,
    unlinkNoteFrom,
    linkTermTo,
    unlinkTermFrom,
    dragFrame,
    sleepTile,
    wakeTile,
    closeTile,
    reopenTile,
    snapFrame,
    settleFrameDrag,
    activeTile,
    setTileCwd,
    setTileOscTitle,
    resetZoom,
    resizeTile,
    removeFrame,
    renameFrame,
    resizeFrame,
    recolorFrame,
    toggleFrameOrderLock,
    removeFrameWithTiles,
    fitFrame,
    reorderFrame,
    reorderCanvas,
    clusterCanvas,
    planCluster,
    reorderProjects,
    setProjectsOrder,
    reorderFrameGroups,
    undoLayout: history.undo,
    redoLayout: history.redo,
    frameTiles,
    activateTile,
    indicatorRef,
    onBgPointerMove,
    onBgPointerDown
  };
};
