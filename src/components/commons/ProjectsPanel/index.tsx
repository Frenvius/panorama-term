import { isRemote } from '~/adapter/transport';
import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { DropPlace } from '~/usecase/util/projectOrder';
import type { IdeInfo } from '~/adapter/shell/shell.client';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';
import type { ProjectGroup } from '~/domain/interfaces/projectGroup.interface';
import type { ListReorder } from './useListReorder';
import type { ProjectsPanelProps, ProjectsPanelSignals, ProjectsPanelActions } from './types';

import React from 'react';
import {
  X,
  Pin,
  Bell,
  Plus,
  Clock,
  House,
  Focus,
  Power,
  PinOff,
  Folder,
  Loader,
  Pencil,
  Search,
  Trash2,
  Wand2,
  Circle,
  BellOff,
  RotateCw,
  CopyPlus,
  Maximize,
  GitBranch,
  FolderOpen,
  FolderPlus,
  CircleDot,
  StickyNote,
  ChevronDown,
  ChevronRight,
  ClipboardCopy,
  SquareDashed,
  SquareKanban,
  SquareTerminal,
  TriangleAlert,
  MessageSquare,
  ArrowLeftRight
} from 'lucide-react';

import styles from './styles.module.scss';
import { useListReorder } from './useListReorder';
import { useChildReorder } from './useChildReorder';
import { renderTileIcon } from './tileIcon';
import RecentRow from './RecentRow';
import ContextMenu from '~/components/commons/ContextMenu';
import PillTabs from '~/components/commons/PillTabs';
import { formatCombo, getBinding } from '~/usecase/util/keybindings';
import { tileLabel } from '~/usecase/util/title';
import { getPref, setPref } from '~/usecase/util/prefs';
import { cachedIdes, detectIdes, revealPath } from '~/adapter/shell/shell.client';
import { ideMenuItem } from '~/components/commons/ContextMenu/ideItem';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { canSleep, hasSleepableTerminal } from '~/usecase/util/dormant';
import { frameBoards, liveBoards } from '~/usecase/util/boardProject';
import ConfirmDialog from '~/components/commons/Settings/ConfirmDialog';
import { boardSubmenu } from '~/components/commons/ContextMenu/boardSubmenu';
import { useRepoState } from '~/usecase/hooks/useRepoState';
import { writeClipboard } from '~/adapter/clipboard/clipboard.client';
import { projectName } from '~/usecase/util/projectLayout';
import { tileStatus } from '~/usecase/util/tileStatus';
import { getTileActivity, subscribeTileActivity } from '~/usecase/util/tileActivity';
import { useBrainActivity } from '~/usecase/hooks/useBrainActivity';
import { getSeenMap, subscribeSeenMap, markSeen, markUnread, isUnread } from '~/usecase/util/tileSeen';
import { matchesTileQuery } from '~/usecase/util/recentTile';
import AgentsGroup from '~/components/commons/ProjectsPanel/AgentsGroup';

const SORT_KEY = 'panorama:projectsSort';
const COLLAPSED_KEY = 'panorama:projectsCollapsed';
const SORTS = ['projects', 'recent', 'attention'] as const;
type Sort = (typeof SORTS)[number];
const STATUS_RANK = { waiting: 0, working: 1, done: 2 } as const;
const TICK_MS = 30_000;

const savedSort = (): Sort => {
  const raw = getPref(SORT_KEY);
  return SORTS.includes(raw as Sort) ? (raw as Sort) : 'projects';
};

const savedCollapsed = (): Set<string> => {
  try {
    return new Set(JSON.parse(getPref(COLLAPSED_KEY) ?? '[]') as string[]);
  } catch {
    return new Set();
  }
};

const stopPropagation = (e: React.MouseEvent) => e.stopPropagation();

type DotKind = 'alert' | 'busy' | 'idle' | 'detached' | null;

const tileDotKind = (signals: ProjectsPanelSignals, tileId: string): DotKind => {
  if (signals.dormant?.has(tileId)) return null;
  if (signals.alerts.has(tileId)) return 'alert';
  const agent = signals.agents.get(tileId);
  if (agent === 'busy' || agent === 'idle') return agent;
  return signals.detached?.has(tileId) ? 'detached' : null;
};

interface TileRowProps {
  tile: Tile;
  isActive: boolean;
  isDrifted: boolean;
  isOutside: boolean;
  isRenaming: boolean;
  frameId: string | null;
  groupKey: string;
  signals: ProjectsPanelSignals;
  actions: ProjectsPanelActions;
  flatGroupTitle?: string;
  onRenameChange: (tileId: string | null) => void;
  onContextMenu: (e: React.MouseEvent, tile: Tile) => void;
}

const TileRow = ({
  tile,
  isActive,
  isDrifted,
  isOutside,
  isRenaming,
  frameId,
  signals,
  actions,
  flatGroupTitle,
  onRenameChange,
  onContextMenu
}: TileRowProps) => {
  const [draft, setDraft] = React.useState('');
  const initialTitleRef = React.useRef('');
  initialTitleRef.current = tile.userTitle || tileLabel(tile);

  React.useLayoutEffect(() => {
    if (isRenaming) setDraft(initialTitleRef.current);
  }, [isRenaming]);

  const isDormant = Boolean(signals.dormant?.has(tile.id));
  const isDetached = Boolean(signals.detached?.has(tile.id));
  const dotKind = tileDotKind(signals, tile.id);

  const cwdBase = tile.cwd ? tile.cwd.split(/[\\/]/).pop() ?? '' : '';

  const handleActivate = () => actions.onActivateTile(tile);

  const handleStartRename = () => {
    if (tile.preview) actions.onPinTile(tile.id);
    else onRenameChange(tile.id);
  };

  const commitRename = () => {
    if (isRenaming) actions.onRenameTile(tile.id, draft.trim());
    onRenameChange(null);
  };

  const handleRenameChange = (e: React.ChangeEvent<HTMLInputElement>) => setDraft(e.target.value);

  const handleRenameKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') commitRename();
    if (e.key === 'Escape') onRenameChange(null);
  };

  const handleClose = (e: React.MouseEvent) => {
    e.stopPropagation();
    actions.onCloseTile(tile.id);
  };

  const handleMoveIntoFrame = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (frameId) actions.onMoveTileIntoFrame(tile, frameId);
  };

  const handleContextMenu = (e: React.MouseEvent) => onContextMenu(e, tile);

  return (
    <div
      onClick={handleActivate}
      className={styles.tileRow}
      data-reorder-id={tile.id}
      onDoubleClick={handleStartRename}
      onContextMenu={handleContextMenu}
      data-active={isActive || undefined}
      data-outside={isOutside || undefined}
      data-dormant={isDormant || undefined}
    >
      <div className={styles.tileMain}>
        <span className={styles.tileIcon}>{renderTileIcon(tile)}</span>
        {isRenaming ? (
          <input
            autoFocus
            value={draft}
            onBlur={commitRename}
            onClick={stopPropagation}
            onKeyDown={handleRenameKey}
            onChange={handleRenameChange}
            className={styles.renameInput}
          />
        ) : (
          <span className={styles.tileTitle}>{tileLabel(tile)}</span>
        )}
        {isDrifted && cwdBase && (
          <span
            className={styles.driftChip}
            data-tooltip="Working directory is outside this project"
            data-tooltip-place="right"
          >
            {cwdBase}
          </span>
        )}
        {isOutside && frameId && (
          <button
            type="button"
            onClick={handleMoveIntoFrame}
            className={styles.warningBtn}
            aria-label="Outside project. Click to move it in"
            data-tooltip="Outside project. Click to move it in"
            data-tooltip-place="right"
          >
            <TriangleAlert size={11} strokeWidth={1.75} />
          </button>
        )}
        {flatGroupTitle && <span className={styles.flatGroupLabel}>{flatGroupTitle}</span>}
      </div>
      <div className={styles.tileRight}>
        {dotKind && (
          <span
            data-kind={dotKind}
            className={styles.statusDot}
            data-tooltip={isDetached ? 'Running in background' : undefined}
            data-tooltip-place="right"
          />
        )}
        <button type="button" onClick={handleClose} aria-label="Close tile" className={styles.closeTileBtn}>
          <X size={12} strokeWidth={2} />
        </button>
      </div>
    </div>
  );
};

interface GroupRowProps {
  group: ProjectGroup;
  query: string;
  isOpen: boolean;
  isActive: boolean;
  activeTileId: string | null;
  renamingTileId: string | null;
  signals: ProjectsPanelSignals;
  actions: ProjectsPanelActions;
  onToggle: (key: string) => void;
  onMoveTile: (tileId: string, groupKey: string) => void;
  onRenameChange: (tileId: string | null) => void;
  onGroupContextMenu: (e: React.MouseEvent, group: ProjectGroup) => void;
  onTileContextMenu: (e: React.MouseEvent, tile: Tile) => void;
}

const GroupRow = ({
  group,
  query,
  isOpen,
  isActive,
  activeTileId,
  renamingTileId,
  signals,
  actions,
  onToggle,
  onMoveTile,
  onRenameChange,
  onGroupContextMenu,
  onTileContextMenu
}: GroupRowProps) => {
  const repo = useRepoState(group.path ?? undefined);
  const [renamingFrame, setRenamingFrame] = React.useState(false);
  const [frameDraft, setFrameDraft] = React.useState('');

  const branch = repo?.head ?? null;
  const allTiles = [...group.tiles, ...group.outside];

  const visibleTiles = React.useMemo(() => {
    if (!query) return group.tiles;
    const groupMatches =
      group.title.toLowerCase().includes(query) ||
      (group.path?.toLowerCase().includes(query) ?? false) ||
      (branch?.toLowerCase().includes(query) ?? false);
    if (groupMatches) return group.tiles;
    return group.tiles.filter((t) => tileLabel(t).toLowerCase().includes(query));
  }, [group.tiles, group.title, group.path, query, branch]);

  const visibleOutside = React.useMemo(() => {
    if (!query) return group.outside;
    const groupMatches = group.title.toLowerCase().includes(query);
    if (groupMatches) return group.outside;
    return group.outside.filter((t) => tileLabel(t).toLowerCase().includes(query));
  }, [group.outside, group.title, query]);

  const { ordered, handlers } = useChildReorder({
    groupKey: group.path?.toLowerCase() ?? group.key,
    children: [...visibleTiles, ...visibleOutside],
    enabled: !query,
    onDropOut: onMoveTile
  });

  const hasVisibleTiles = visibleTiles.length > 0 || visibleOutside.length > 0;

  if (query && !hasVisibleTiles && !group.title.toLowerCase().includes(query) && !(group.path?.toLowerCase().includes(query) ?? false)) {
    return null;
  }

  const hasAlert = allTiles.some((t) => signals.alerts.has(t.id));
  const hasBusy = allTiles.some((t) => signals.agents.get(t.id) === 'busy');
  const groupSignal: 'alert' | 'busy' | null = hasAlert ? 'alert' : hasBusy ? 'busy' : null;

  const expanded = Boolean(query) || isOpen;

  const handleToggle = (e: React.MouseEvent) => {
    e.stopPropagation();
    onToggle(group.key);
  };

  const handleSelect = () => actions.onSelectGroup(group);

  const handleContextMenu = (e: React.MouseEvent) => onGroupContextMenu(e, group);

  const quickAdd = actions.quickAdd ?? { label: 'New terminal', run: actions.onNewTerminal };

  const handleQuickAdd = (e: React.MouseEvent) => {
    e.stopPropagation();
    quickAdd.run(group);
  };

  const handleNewNote = (e: React.MouseEvent) => {
    e.stopPropagation();
    actions.onNewNote(group);
  };

  const startFrameRename = (e: React.MouseEvent) => {
    e.stopPropagation();
    setFrameDraft(group.title);
    setRenamingFrame(true);
  };

  const commitFrameRename = () => {
    if (renamingFrame && group.frameId && frameDraft.trim()) {
      actions.onRenameFrame(group.frameId, frameDraft.trim());
    }
    setRenamingFrame(false);
  };

  const handleFrameDraftChange = (e: React.ChangeEvent<HTMLInputElement>) => setFrameDraft(e.target.value);

  const handleFrameRenameKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    e.stopPropagation();
    if (e.key === 'Enter') commitFrameRename();
    if (e.key === 'Escape') setRenamingFrame(false);
  };

  return (
    <div className={styles.groupBlock} data-drop-key={group.kind === 'loose' ? undefined : group.key}>
      <div
        onClick={handleSelect}
        className={styles.groupRow}
        onContextMenu={handleContextMenu}
        data-active={isActive || undefined}
        data-group-key={group.key}
      >
        <div className={styles.groupMain}>
          <button
            type="button"
            className={styles.caretBtn}
            onClick={handleToggle}
            aria-label={expanded ? 'Collapse group' : 'Expand group'}
          >
            {expanded ? <ChevronDown size={12} strokeWidth={2.25} /> : <ChevronRight size={12} strokeWidth={2.25} />}
          </button>
          {group.kind === 'frame' && renamingFrame ? (
            <input
              autoFocus
              value={frameDraft}
              onBlur={commitFrameRename}
              onClick={stopPropagation}
              onKeyDown={handleFrameRenameKey}
              onChange={handleFrameDraftChange}
              className={styles.groupRenameInput}
            />
          ) : (
            <span
              className={styles.groupTitle}
              title={group.path ?? group.title}
              onDoubleClick={group.kind === 'frame' ? startFrameRename : undefined}
            >
              {group.title}
            </span>
          )}
          {group.path && branch && (
            <span className={styles.branchBadge} title={branch}>
              <GitBranch size={10} strokeWidth={2} />
              <span>{branch}</span>
            </span>
          )}
        </div>

        <div className={styles.groupRight}>
          {groupSignal && <span className={styles.statusDot} data-kind={groupSignal} />}
          <div className={styles.countSlot}>
            <span className={styles.tileCountBadge}>{allTiles.length}</span>
            <div className={styles.groupHoverActions}>
              <button
                type="button"
                onClick={handleQuickAdd}
                className={styles.miniBtn}
                aria-label={`${quickAdd.label} in group`}
                data-tooltip={quickAdd.label}
                data-tooltip-place="bottom"
              >
                <Plus size={13} strokeWidth={2} />
              </button>
              <button
                type="button"
                onClick={handleNewNote}
                className={styles.miniBtn}
                aria-label="New note in group"
                data-tooltip="New note"
                data-tooltip-place="bottom"
              >
                <StickyNote size={12} strokeWidth={2} />
              </button>
            </div>
          </div>
        </div>
      </div>

      {expanded && (
        <div className={styles.tileList} {...handlers}>
          {ordered.map((tile) => (
            <TileRow
              key={tile.id}
              tile={tile}
              isActive={activeTileId === tile.id}
              isDrifted={group.drifted.includes(tile.id)}
              isOutside={group.outside.some((outside) => outside.id === tile.id)}
              isRenaming={renamingTileId === tile.id}
              frameId={group.frameId}
              groupKey={group.key}
              signals={signals}
              actions={actions}
              onRenameChange={onRenameChange}
              onContextMenu={onTileContextMenu}
            />
          ))}
        </div>
      )}
    </div>
  );
};

interface GroupMenuState {
  x: number;
  y: number;
  group: ProjectGroup;
}

interface TileMenuState {
  x: number;
  y: number;
  tile: Tile;
}

const ProjectsPanel = ({ groups, activeTileId, activeGroupKey, recentProjects, signals, actions, tidy }: ProjectsPanelProps) => {
  const [query, setQuery] = React.useState('');
  const [sort, setSort] = React.useState<Sort>(savedSort);
  const [collapsed, setCollapsed] = React.useState<Set<string>>(savedCollapsed);
  const [groupMenu, setGroupMenu] = React.useState<GroupMenuState | null>(null);
  const [tileMenu, setTileMenu] = React.useState<TileMenuState | null>(null);
  const [renamingTileId, setRenamingTileId] = React.useState<string | null>(null);
  const [terminateGroup, setTerminateGroup] = React.useState<ProjectGroup | null>(null);
  const [now, setNow] = React.useState(Date.now);
  const [ides, setIdes] = React.useState<IdeInfo[]>(cachedIdes);
  const [idesLoading, setIdesLoading] = React.useState(false);
  const { spaces, activeSpaceId } = useSpacesContext();

  useBrainActivity();
  const activity = React.useSyncExternalStore(subscribeTileActivity, getTileActivity);
  React.useSyncExternalStore(subscribeSeenMap, getSeenMap);

  React.useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(id);
  }, []);

  const activeAt = activeTileId ? activity.get(activeTileId)?.at : undefined;

  React.useEffect(() => {
    if (activeTileId) markSeen(activeTileId);
  }, [activeTileId, activeAt]);

  const needle = query.trim().toLowerCase();

  const handleQueryChange = (e: React.ChangeEvent<HTMLInputElement>) => setQuery(e.target.value);

  const pickSort = (next: Sort) => {
    setSort(next);
    setPref(SORT_KEY, next);
  };

  const toggleCollapsed = (key: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      setPref(COLLAPSED_KEY, JSON.stringify([...next]));
      return next;
    });
  };

  const allTiles = React.useMemo(() => {
    const seen = new Set<string>();
    const result: Tile[] = [];
    for (const group of groups) {
      for (const tile of group.tiles) {
        if (!seen.has(tile.id)) { seen.add(tile.id); result.push(tile); }
      }
      for (const tile of group.outside) {
        if (!seen.has(tile.id)) { seen.add(tile.id); result.push(tile); }
      }
    }
    return result;
  }, [groups]);

  const tileGroupMap = React.useMemo(() => {
    const map = new Map<string, ProjectGroup>();
    for (const group of groups) {
      for (const tile of group.tiles) map.set(tile.id, group);
      for (const tile of group.outside) map.set(tile.id, group);
    }
    return map;
  }, [groups]);

  const sortedFlatTiles = React.useMemo(() => {
    const filtered = needle
      ? allTiles.filter((t) => {
          const act = activity.get(t.id);
          return matchesTileQuery(t, needle, {
            groupTitle: tileGroupMap.get(t.id)?.title,
            agent: act?.agent,
            model: act?.model
          });
        })
      : allTiles;

    if (sort === 'recent') {
      return filtered.filter((t) => t.type !== 'note').sort((a, b) => {
        const at = activity.get(a.id)?.at;
        const bt = activity.get(b.id)?.at;
        if (!at && !bt) return 0;
        if (!at) return 1;
        if (!bt) return -1;
        return bt - at;
      });
    }

    const attentionFiltered = filtered.filter((t) => tileStatus(signals.alerts.get(t.id), signals.agents.get(t.id)) !== null);
    return [...attentionFiltered].sort((a, b) => {
      const sa = tileStatus(signals.alerts.get(a.id), signals.agents.get(a.id));
      const sb = tileStatus(signals.alerts.get(b.id), signals.agents.get(b.id));
      const ra = sa ? STATUS_RANK[sa] : 3;
      const rb = sb ? STATUS_RANK[sb] : 3;
      if (ra !== rb) return ra - rb;
      const at = activity.get(a.id)?.at ?? 0;
      const bt = activity.get(b.id)?.at ?? 0;
      return bt - at;
    });
  }, [allTiles, sort, needle, activity, signals, tileGroupMap, now]);

  const attentionCount = React.useMemo(
    () => allTiles.filter((t) => tileStatus(signals.alerts.get(t.id), signals.agents.get(t.id))).length,
    [allTiles, signals]
  );

  const sortOptions: { value: Sort; label: string; count?: number }[] = [
    { value: 'projects', label: 'Projects' },
    { value: 'recent', label: 'Recent' },
    { value: 'attention', label: 'Attention', count: attentionCount }
  ];

  const totalGroups = groups.length;

  const reorderable = sort === 'projects' && !needle;

  const reorderGroup = (from: ProjectGroup, to: ProjectGroup, place: DropPlace) => {
    if (from.kind === 'frame' && from.frameId && to.frameId) actions.onReorderFrame(from.frameId, to.frameId, place);
    if (from.kind === 'path' && from.path && to.path) actions.onReorderProject(from.path, to.path, place);
  };

  const handleGroupReorder = ({ ids, from, to }: ListReorder) => {
    const source = groups.find((g) => g.key === ids[from]);
    const target = groups.find((g) => g.key === ids[to]);
    if (source && target) reorderGroup(source, target, to > from ? 'after' : 'before');
  };

  const moveTileToGroup = (tileId: string, groupKey: string) => {
    const tile = allTiles.find((t) => t.id === tileId);
    const target = groups.find((g) => g.key === groupKey);
    if (tile && target && tileGroupMap.get(tileId)?.key !== groupKey) actions.onMoveTileToGroup(tile, target);
  };

  const bodyHandlers = useListReorder({ enabled: reorderable, handleSelector: '[data-group-key]', onReorder: handleGroupReorder });

  const openGroupContextMenu = (e: React.MouseEvent, group: ProjectGroup) => {
    e.preventDefault();
    setGroupMenu({ x: e.clientX, y: e.clientY, group });
  };

  const openTileContextMenu = (e: React.MouseEvent, tile: Tile) => {
    e.preventDefault();
    setTileMenu({ x: e.clientX, y: e.clientY, tile });
    const cwd = tile.cwd;
    if (!cwd || (tile.type !== 'term' && tile.type !== 'chat')) return;
    if (!ides.length) setIdesLoading(true);
    void detectIdes(cwd).then((list) => {
      setIdes(list);
      setIdesLoading(false);
    });
  };

  const closeGroupMenu = () => setGroupMenu(null);
  const closeTileMenu = () => setTileMenu(null);
  const cancelTerminate = () => setTerminateGroup(null);

  const confirmTerminate = () => {
    if (!terminateGroup) return;
    actions.onTerminateTerminals(terminateGroup);
    setTerminateGroup(null);
  };

  const groupBoardItem = (group: ProjectGroup): ContextMenuEntry | null => {
    if (!group.path || (!actions.onOpenBoard && !actions.onNewBoard)) return null;
    const groupRuns = actions.allRuns ? frameBoards(actions.allRuns, group.path, group.kind === 'frame' ? group.tiles.map((tile) => tile.id) : []) : [];
    return {
      label: 'Board',
      icon: <SquareKanban size={15} strokeWidth={1.75} />,
      submenu: boardSubmenu(
        groupRuns,
        (runId) => actions.onOpenBoard?.(runId, group),
        () => actions.onNewBoard?.(group),
        group.path
      )
    };
  };

  const buildGroupMenuItems = (group: ProjectGroup): ContextMenuEntry[] => {
    const items: ContextMenuEntry[] = [
      {
        label: 'New terminal',
        icon: <SquareTerminal size={15} strokeWidth={1.75} />,
        onSelect: () => actions.onNewTerminal(group)
      },
      {
        label: 'New note',
        icon: <StickyNote size={15} strokeWidth={1.75} />,
        onSelect: () => actions.onNewNote(group)
      },
      {
        label: 'New chat',
        icon: <MessageSquare size={15} strokeWidth={1.75} />,
        onSelect: () => actions.onNewChat(group)
      }
    ];

    if (hasSleepableTerminal(group.tiles)) {
      items.push({
        label: 'Stop terminals',
        icon: <Power size={15} strokeWidth={1.75} />,
        onSelect: () => actions.onStopTerminals(group)
      });
    }

    if (group.tiles.some((t) => t.type === 'term')) {
      items.push({
        label: 'Terminate all',
        icon: <Power size={15} strokeWidth={1.75} />,
        danger: true,
        onSelect: () => setTerminateGroup(group)
      });
    }

    if (group.kind === 'frame' && group.frameId) {
      items.push('separator');
      items.push({
        label: 'Rename project',
        icon: <SquareDashed size={15} strokeWidth={1.75} />,
        onSelect: () => { if (group.frameId) actions.onRenameFrame(group.frameId, group.title); }
      });
      items.push({
        label: group.path ? 'Change folder...' : 'Set folder...',
        icon: <FolderPlus size={15} strokeWidth={1.75} />,
        onSelect: () => { if (group.frameId) actions.onSetFolder(group.frameId); }
      });
    }

    if (group.path) {
      items.push('separator');
      items.push({
        label: 'Reveal in explorer',
        icon: <FolderOpen size={15} strokeWidth={1.75} />,
        onSelect: () => { if (group.path) revealPath(group.path); }
      });
      items.push({
        label: 'Copy path',
        icon: <ClipboardCopy size={15} strokeWidth={1.75} />,
        onSelect: () => { if (group.path) void writeClipboard(group.path); }
      });
      const boardItem = groupBoardItem(group);
      if (boardItem) items.push('separator', boardItem);
    }

    if (group.kind === 'frame' && group.frameId && group.path && group.path !== '~' && actions.onDeleteProject) {
      items.push('separator');
      items.push({
        label: 'Delete project',
        icon: <Trash2 size={15} strokeWidth={1.75} />,
        danger: true,
        onSelect: () => { if (group.frameId) actions.onDeleteProject!(group.frameId, false); }
      });
      items.push({
        label: 'Delete project and tiles',
        icon: <Trash2 size={15} strokeWidth={1.75} />,
        danger: true,
        onSelect: () => { if (group.frameId) actions.onDeleteProject!(group.frameId, true); }
      });
    } else if (group.kind === 'frame' && group.frameId && !group.path) {
      items.push('separator');
      items.push({
        label: 'Delete project',
        icon: <Trash2 size={15} strokeWidth={1.75} />,
        danger: true,
        onSelect: () => { if (group.frameId) actions.onDeleteFrame(group.frameId); }
      });
    }

    return items;
  };

  const buildTileMenuItems = (tile: Tile): ContextMenuEntry[] => {
    const { tileOps } = actions;
    const tileIsUnread = isUnread(tile.id, activity.get(tile.id)?.at);
    const term = tile.type === 'term';
    const runHost = term || tile.type === 'chat';
    const group = tileGroupMap.get(tile.id);
    const boardItem = group ? groupBoardItem(group) : null;
    const otherSpaces = spaces.filter((space) => space.id !== activeSpaceId);
    const optional = (entry: ContextMenuEntry | false | null | undefined): ContextMenuEntry[] => (entry ? [entry] : []);
    const lead: ContextMenuEntry[] = [
      { label: 'Rename', icon: <Pencil size={15} strokeWidth={1.75} />, onSelect: () => setRenamingTileId(tile.id) },
      ...optional(term && tileOps.duplicate && {
        label: 'Duplicate',
        icon: <CopyPlus size={15} strokeWidth={1.75} />,
        onSelect: () => tileOps.duplicate?.(tile.id)
      }),
      ...optional(tileOps.togglePin && {
        label: tile.pinned ? 'Unpin' : 'Pin',
        icon: tile.pinned ? <PinOff size={15} strokeWidth={1.75} /> : <Pin size={15} strokeWidth={1.75} />,
        onSelect: () => tileOps.togglePin?.(tile.id)
      }),
      {
        label: tile.notifyMuted ? 'Unmute notifications' : 'Mute notifications',
        icon: tile.notifyMuted ? <Bell size={15} strokeWidth={1.75} /> : <BellOff size={15} strokeWidth={1.75} />,
        onSelect: () => actions.onToggleNotifyMute(tile)
      },
      {
        label: tileIsUnread ? 'Mark as read' : 'Mark as unread',
        icon: tileIsUnread ? <Circle size={15} strokeWidth={1.75} /> : <CircleDot size={15} strokeWidth={1.75} />,
        onSelect: () => { if (tileIsUnread) markSeen(tile.id); else markUnread(tile.id); }
      }
    ];
    const location: ContextMenuEntry[] = [
      { label: 'Copy title', icon: <ClipboardCopy size={15} strokeWidth={1.75} />, onSelect: () => void writeClipboard(tileLabel(tile)) },
      {
        label: 'Reveal in explorer',
        icon: <FolderOpen size={15} strokeWidth={1.75} />,
        disabled: !tile.cwd || isRemote(),
        onSelect: () => { if (tile.cwd) revealPath(tile.cwd); }
      },
      {
        label: 'Copy path',
        icon: <ClipboardCopy size={15} strokeWidth={1.75} />,
        disabled: !tile.cwd,
        onSelect: () => { if (tile.cwd) void writeClipboard(tile.cwd); }
      },
      ...optional(runHost && ideMenuItem({ cwd: tile.cwd, ides, loading: idesLoading, spinClass: styles.spin }))
    ];
    const lifecycle: ContextMenuEntry[] = [
      ...optional(term && !tile.dormant && tileOps.restart && {
        label: 'Restart terminal',
        icon: <RotateCw size={15} strokeWidth={1.75} />,
        onSelect: () => tileOps.restart?.(tile.id)
      }),
      ...optional(term && canSleep(tile) && !tile.dormant && {
        label: 'Stop',
        icon: <Power size={15} strokeWidth={1.75} />,
        onSelect: () => actions.onSleepTile(tile.id)
      }),
      ...optional(boardItem)
    ];
    const view: ContextMenuEntry[] = [
      ...optional(tileOps.focus && { label: 'Focus', icon: <Focus size={15} strokeWidth={1.75} />, onSelect: () => tileOps.focus?.(tile.id) }),
      ...optional(tileOps.toggleFullscreen && {
        label: 'Fullscreen',
        icon: <Maximize size={15} strokeWidth={1.75} />,
        onSelect: () => tileOps.toggleFullscreen?.(tile.id)
      })
    ];
    const move: ContextMenuEntry[] = optional(tileOps.moveToSpace && otherSpaces.length > 0 && {
      label: 'Move to Space',
      icon: <ArrowLeftRight size={15} strokeWidth={1.75} />,
      submenu: otherSpaces.map((space) => ({ label: space.name, onSelect: () => tileOps.moveToSpace?.(tile.id, space.id) }))
    });
    const close: ContextMenuEntry = {
      label: term ? 'Terminate' : 'Close tile',
      icon: term ? <Power size={15} strokeWidth={1.75} /> : <X size={15} strokeWidth={2} />,
      danger: true,
      onSelect: () => actions.onCloseTile(tile.id)
    };
    return [lead, location, lifecycle, view, move]
      .filter((section) => section.length > 0)
      .flatMap((section): ContextMenuEntry[] => [...section, 'separator'])
      .concat(close);
  };

  const quickAdd = actions.quickAdd ?? { label: 'New terminal', run: actions.onNewTerminal };
  const handleQuickAddHeader = () => quickAdd.run(null);

  const orphanRuns = liveBoards(actions.orphanRuns ?? [], now).filter((s) => !needle || `${s.run.title} ${s.run.repo}`.toLowerCase().includes(needle));
  const otherBoardsOpen = Boolean(needle) || collapsed.has('other-boards:expanded');
  const agentsOpen = Boolean(needle) || !collapsed.has('agents:collapsed');
  const isEmpty = groups.length === 0 && orphanRuns.length === 0;
  const terminateCount = terminateGroup ? terminateGroup.tiles.filter((t) => t.type === 'term').length : 0;

  return (
    <>
      <div className={styles.header}>
        <div className={styles.headerTitleWrap}>
          <span className={styles.headerTitle}>Projects</span>
          <span className={styles.countBadge}>{totalGroups}</span>
        </div>
        <div className={styles.headerActions}>
          {actions.onHome && (
            <button
              type="button"
              className={styles.iconBtn}
              onClick={actions.onHome}
              aria-label="Home"
              data-tooltip="Home"
              data-shortcut={formatCombo(getBinding('view.home'))}
              data-tooltip-place="bottom"
            >
              <House size={14} strokeWidth={1.75} />
            </button>
          )}
          <button
            type="button"
            className={styles.iconBtn}
            onClick={actions.onNewFrame}
            aria-label="New project"
            data-tooltip="New project"
            data-tooltip-place="bottom"
          >
            <SquareDashed size={14} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={actions.onAddProject}
            aria-label="Add project folder"
            data-tooltip="Add project folder"
            data-tooltip-place="bottom"
          >
            <FolderPlus size={14} strokeWidth={1.75} />
          </button>
          {tidy && (
            <button
              type="button"
              className={styles.iconBtn}
              onClick={tidy.status === 'idle' ? tidy.onTrigger : undefined}
              disabled={tidy.status === 'loading' || tidy.status === 'applying'}
              aria-label="Tidy with AI"
              data-tooltip="Tidy with AI"
              data-tooltip-place="bottom"
            >
              {tidy.status === 'loading' ? (
                <Loader size={14} strokeWidth={1.75} className={styles.spin} />
              ) : (
                <Wand2 size={14} strokeWidth={1.75} />
              )}
            </button>
          )}
          <button
            type="button"
            className={styles.iconBtn}
            onClick={handleQuickAddHeader}
            aria-label={quickAdd.label}
            data-tooltip={quickAdd.label}
            data-tooltip-place="bottom"
          >
            <Plus size={14} strokeWidth={2} />
          </button>
        </div>
      </div>

      {tidy?.status === 'preview' && tidy.preview && (
        <div className={styles.tidyConfirm}>
          <span className={styles.tidyConfirmText}>
            {tidy.preview.projectsReordered > 0
              ? `${tidy.preview.projectsReordered} projects reordered, `
              : ''}
            {tidy.preview.framesTotal} frame{tidy.preview.framesTotal !== 1 ? 's' : ''}
            {tidy.preview.framesNew > 0 ? ` (${tidy.preview.framesNew} new)` : ''}
          </span>
          <div className={styles.tidyConfirmActions}>
            <button type="button" className={styles.tidyApplyBtn} onClick={tidy.onApply}>
              Apply
            </button>
            <button type="button" className={styles.tidyCancelBtn} onClick={tidy.onCancel}>
              Cancel
            </button>
          </div>
        </div>
      )}

      {tidy?.status === 'loading' && tidy.progress && (
        <div className={styles.tidyProgress} aria-live="polite">
          <Loader size={12} strokeWidth={2} className={styles.spin} />
          <span>{tidy.progress}</span>
        </div>
      )}

      {tidy?.error && (
        <div className={styles.tidyError}>
          <TriangleAlert size={12} strokeWidth={2} />
          {tidy.error}
        </div>
      )}

      <div className={styles.toolbarWrap}>
        <div className={styles.filter}>
          <Search size={12} strokeWidth={2} />
          <input value={query} onChange={handleQueryChange} placeholder="Filter groups & tiles" />
        </div>
        <PillTabs value={sort} options={sortOptions} onChange={pickSort} />
      </div>

      <div className={styles.body} {...bodyHandlers}>
        <AgentsGroup
          isOpen={agentsOpen}
          onToggle={() => toggleCollapsed('agents:collapsed')}
          activeProject={groups.find((g) => g.key === activeGroupKey)?.path ?? null}
          onNewAgent={(cwd) => actions.onNewAgent?.(cwd)}
          onEditAgent={(agent) => actions.onEditAgent?.(agent)}
        />
        {orphanRuns.length > 0 && (
          <div className={styles.groupBlock}>
            <div className={styles.groupRow} onClick={() => toggleCollapsed('other-boards:expanded')}>
              <div className={styles.groupMain}>
                <button type="button" className={styles.caretBtn} aria-label={otherBoardsOpen ? 'Collapse Other boards' : 'Expand Other boards'} aria-expanded={otherBoardsOpen}>
                  {otherBoardsOpen ? <ChevronDown size={12} strokeWidth={2.25} /> : <ChevronRight size={12} strokeWidth={2.25} />}
                </button>
                <span className={styles.groupTitle}>Other boards</span>
              </div>
              <span className={styles.tileCountBadge}>{orphanRuns.length}</span>
            </div>
            {otherBoardsOpen && <div className={styles.tileList}>
              {orphanRuns.map((s) => (
                <div key={s.run.id} className={styles.tileRow} role="button" tabIndex={0} onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); e.currentTarget.click(); } }} onClick={() => actions.onOpenBoard?.(s.run.id, { key: 'other-boards', kind: 'loose', title: 'Other boards', path: s.run.repo, frameId: null, tiles: [], outside: [], drifted: [] })}>
                  <div className={styles.tileMain}>
                    <span className={styles.tileIcon}><SquareKanban size={13} strokeWidth={1.75} /></span>
                    <span className={styles.tileTitle}>{s.run.title}</span>
                    <span className={styles.flatGroupLabel}>{projectName(s.run.repo)}</span>
                  </div>
                </div>
              ))}
            </div>}
          </div>
        )}
        {isEmpty ? (
          <div className={styles.emptyState}>
            <span className={styles.emptyText}>No projects or tiles yet</span>
            <button type="button" className={styles.addProjectBtn} onClick={actions.onAddProject}>
              <FolderPlus size={14} strokeWidth={2} />
              Add project
            </button>
            {recentProjects.length > 0 && (
              <div className={styles.recentSection}>
                <span className={styles.recentHeading}>
                  <Clock size={11} strokeWidth={2} />
                  Recent
                </span>
                {recentProjects.map((path) => {
                  const pickRecent = () => actions.onSelectGroup({ key: `path:${path}`, kind: 'path', title: projectName(path), path, frameId: null, tiles: [], outside: [], drifted: [] });
                  return (
                    <button key={path} type="button" className={styles.recentRow} onClick={pickRecent}>
                      <Folder size={14} strokeWidth={1.75} />
                      <span className={styles.recentInfo}>
                        <span className={styles.recentName}>{projectName(path)}</span>
                        <span className={styles.recentPath}>{path}</span>
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        ) : sort === 'projects' ? (
          groups.map((group) => (
            <div
              key={group.key}
              className={styles.groupSlot}
              data-reorder-id={group.kind === 'loose' ? undefined : group.key}
              data-reorder-zone={group.kind}
            >
              <GroupRow
                group={group}
                query={needle}
                isOpen={!collapsed.has(group.key)}
                isActive={group.key === activeGroupKey}
                activeTileId={activeTileId}
                renamingTileId={renamingTileId}
                signals={signals}
                actions={actions}
                onToggle={toggleCollapsed}
                onMoveTile={moveTileToGroup}
                onRenameChange={setRenamingTileId}
                onGroupContextMenu={openGroupContextMenu}
                onTileContextMenu={openTileContextMenu}
              />
            </div>
          ))
        ) : sortedFlatTiles.length === 0 ? (
          <div className={styles.empty}>{sort === 'attention' ? 'Nothing needs you' : 'No tiles'}</div>
        ) : (
          sortedFlatTiles.map((tile) => {
            const group = tileGroupMap.get(tile.id);
            const tileAct = activity.get(tile.id);
            const tileAlert = signals.alerts.get(tile.id);
            const tileAgent = signals.agents.get(tile.id);
            const isDormant = Boolean(signals.dormant?.has(tile.id));
            const dotKind = tileDotKind(signals, tile.id);
            if (renamingTileId === tile.id) {
              return (
                <TileRow
                  key={tile.id}
                  tile={tile}
                  isActive={activeTileId === tile.id}
                  isDrifted={group ? group.drifted.includes(tile.id) : false}
                  isOutside={group ? group.outside.some((t) => t.id === tile.id) : false}
                  isRenaming
                  frameId={group?.frameId ?? null}
                  groupKey={group?.key ?? ''}
                  signals={signals}
                  actions={actions}
                  flatGroupTitle={group?.title}
                  onRenameChange={setRenamingTileId}
                  onContextMenu={openTileContextMenu}
                />
              );
            }
            const view = {
              dotKind,
              dormant: isDormant,
              status: tileStatus(tileAlert, tileAgent),
              at: tileAct?.at,
              unread: isUnread(tile.id, tileAct?.at),
              model: tileAct?.model,
              agent: tileAct?.agent,
              now
            };
            return (
              <RecentRow
                key={tile.id}
                tile={tile}
                group={group}
                isActive={activeTileId === tile.id}
                view={view}
                actions={actions}
                onContextMenu={openTileContextMenu}
              />
            );
          })
        )}
      </div>

      {groupMenu && (
        <ContextMenu
          x={groupMenu.x}
          y={groupMenu.y}
          onClose={closeGroupMenu}
          items={buildGroupMenuItems(groupMenu.group)}
        />
      )}
      {tileMenu && (
        <ContextMenu
          x={tileMenu.x}
          y={tileMenu.y}
          onClose={closeTileMenu}
          items={buildTileMenuItems(tileMenu.tile)}
        />
      )}
      {terminateGroup && (
        <ConfirmDialog
          title="Terminate terminals"
          message={`Terminate ${terminateCount} terminal${terminateCount === 1 ? '' : 's'} in ${terminateGroup.title}? Running processes will be killed and tiles removed.`}
          confirmLabel="Terminate"
          danger
          onConfirm={confirmTerminate}
          onCancel={cancelTerminate}
        />
      )}
    </>
  );
};

export default ProjectsPanel;
export type { ProjectsPanelProps } from './types';
