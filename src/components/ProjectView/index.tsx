import { orphanBoards } from '~/usecase/util/boardProject';
import type { EditorView } from '@codemirror/view';
import type { PanelId } from '~/domain/interfaces/dock.interface';
import type { CommandId } from '~/usecase/util/keybindings';
import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { TileOpenRequest } from '~/domain/interfaces/mobile.interface';
import type { DropZone } from '~/domain/interfaces/projectView.interface';
import type { CommandBarSources } from '~/usecase/hooks/useCommandBarItems';
import type { NotifyKind, NotifyTarget } from '~/domain/interfaces/notify.interface';
import type { FolderPickerLabels } from './AddProjectModal';
import type { DraggingTabState, PanelSplitTreeProps } from './types';
import type { HomePrompt, HomeViewActions } from './HomeView';

import React from 'react';

import styles from './styles.module.scss';
import HomeView from './HomeView';
import SidebarSlot from './SidebarSlot';
import PanelSplitTree from './PanelSplitTree';
import ProjectsPanel from '~/components/commons/ProjectsPanel';
import AddProjectModal from './AddProjectModal';
import Toasts from '~/components/commons/Toasts';
import RecentLayers from '~/components/commons/RecentLayers';
import Sidebar from '~/components/commons/Dock/Sidebar';
import GitPanel from '~/components/commons/Dock/GitPanel';
import FilesPanel from '~/components/commons/Dock/FilesPanel';
import NotesPanel from '~/components/commons/Dock/NotesPanel';
import { cornerInset } from '~/usecase/util/cornerInset';
import DockerPanel from '~/components/commons/Dock/DockerPanel';
import SidebarReveal from '~/components/commons/Dock/SidebarReveal';
import { PANEL_DESCRIPTORS } from '~/components/commons/Dock/panels';
import { fileKey } from '~/usecase/util/fileTree';
import { onRefDiff } from '~/usecase/util/refDiff';
import CommandBar from '~/components/Canvas/CommandBar';
import { writeNote } from '~/adapter/notes/notes.client';
import NoteToolbar from '~/components/Canvas/NoteToolbar';
import { applyFrontTitle } from '~/usecase/util/noteMeta';
import UnsavedDialog from '~/components/commons/UnsavedDialog';
import { useSidebars } from '~/usecase/hooks/useSidebars';
import { useDockerAvailable } from '~/usecase/hooks/useDockerAvailable';
import { sidebarActions } from '~/usecase/store/sidebar';
import { useDockLayout } from '~/usecase/hooks/useDockLayout';
import { useProjectView } from '~/usecase/hooks/useProjectView';
import { useRemoteTiles, useRemoteTileChanges } from '~/usecase/hooks/useRemoteTiles';
import { useRepoState } from '~/usecase/hooks/useRepoState';
import { requestTileFocus } from '~/usecase/hooks/useTileFocusRequest';
import { visiblePanels } from '~/usecase/util/dockLayout';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { useNotifyBridge } from '~/components/commons/Notifications/bridge';
import { useOrchNotifications } from '~/components/commons/Notifications/orchWatch';
import { setAlert, getAlerts, clearAlert, subscribeAlerts } from '~/usecase/util/alerts';
import { buildProjectGroups, tileOwnerResolver } from '~/usecase/util/projectGroups';
import { useProjectsPanelActions } from '~/usecase/hooks/useProjectsPanelActions';
import { GLOBAL_PANEL, DEFAULT_PROJECT, projectRootPath } from '~/usecase/util/projectLayout';
import type { ProjectGroup } from '~/domain/interfaces/projectGroup.interface';
import { getBinding, isCapturing, matchCommand } from '~/usecase/util/keybindings';
import { setAgentStatus, getAgentStatuses, subscribeAgentStatuses } from '~/usecase/util/agentStatus';
import { isDirty, requestFind, requestSave, dispatchSave, requestPreview } from '~/usecase/util/dirtyFiles';
import { requestTileRestartOnMount } from '~/usecase/util/tileRestart';
import { queueFirstPrompt } from '~/usecase/util/chatFirstPrompt';
import { canSleep } from '~/usecase/util/dormant';
import { PREVIEW_TABS_KEY } from '~/usecase/util/constants';
import { getSetting } from '~/adapter/settings/settings.client';
import { isTerminalBusy } from '~/adapter/pty/sidecar.client';
import { onOpenFileRequest } from '~/usecase/util/openFileRequest';
import { onOpenTerminalRequest } from '~/usecase/util/openTerminalRequest';
import { type ShowWorkerRequest, onOrchBoardRequest, onOrchDiffRequest, onShowWorkerRequest, onNewBoardRequest, getProjectLastBoard, setProjectLastBoard } from '~/usecase/util/orchBoardRequest';
import { OPEN_CHAT_TILE_EVENT, type OpenChatTileRequest } from '~/components/Canvas/ChatTile/types';
import { coordinatorActions, useOrchRuns } from '~/usecase/hooks/useOrchCoordinator';
import { useTidyAI } from '~/usecase/hooks/useTidyAI';
import { normalizeRepo } from '~/usecase/util/orch';
import NewBoardDialog from '~/components/commons/NewBoardDialog';

let pendingFocusTileId: string | null = null;

const KEPT_PROJECTS = 3;
const NO_PROJECTS: string[] = [];
const CHAT_FOLDER_LABELS: FolderPickerLabels = { title: 'Change chat folder', submit: 'Use folder', pickRow: 'Use' };

const ProjectView = () => {
  const { spaces, switchSpace, setSpaceMode, activeState, activeSpaceId, moveTileToSpace, moveProjectToSpace, saveActiveState, latestActiveState } =
    useSpacesContext();

  const {
    view,
    tiles,
    frames,
    projects,
    projectView,
    panelState,
    activePanelKey,
    activeTileId: selectedTileId,
    activeProject,
    recentProjects,
    pushRecentProjects,
    selectProject,
    addProject,
    deleteProject,
    setProjectFolder,
    reorderProjects,
    setProjectsOrder,
    reorderFrameGroups,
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
    addOrchBoard
  } = useProjectView({ seed: activeState, latestSeed: latestActiveState, onPersist: saveActiveState });

  const { layout, reset } = useDockLayout();
  const sidebars = useSidebars();
  const leftOpen = sidebars.left.open;
  const rightOpen = sidebars.right.open;

  const centerRef = React.useRef<HTMLElement>(null);
  const [homeOpen, setHomeOpen] = React.useState(false);
  const activeTileId = homeOpen ? null : selectedTileId;

  React.useLayoutEffect(() => setHomeOpen(false), [projectView]);

  const alerts = React.useSyncExternalStore(subscribeAlerts, getAlerts);
  const agents = React.useSyncExternalStore(subscribeAgentStatuses, getAgentStatuses);

  const handleShowWorkerRef = React.useRef<(req: ShowWorkerRequest) => void>(() => {});

  React.useEffect(() => {
    const unsubBoard = onOrchBoardRequest(({ runId }) => addOrchBoard(runId));
    const unsubWorker = onShowWorkerRequest((req) => handleShowWorkerRef.current(req));
    const unsubDiff = onOrchDiffRequest(({ root, file }) => openDiff(root, file));
    const unsubNewBoard = onNewBoardRequest(({ repo, tileId }) => setNewBoard({ repo: projectRootPath(repo), tileId }));
    const unsubOpenTerm = onOpenTerminalRequest(({ tileId, cwd, command }) => {
      requestTileRestartOnMount(tileId, command);
      addTerminal(cwd || undefined, undefined, undefined, tileId);
    });
    return () => { unsubBoard(); unsubWorker(); unsubDiff(); unsubNewBoard(); unsubOpenTerm(); };
  }, [addOrchBoard, openDiff, addTerminal]);

  const hasDocker = useDockerAvailable();
  const [draggingTab, setDraggingTab] = React.useState<DraggingTabState | null>(null);
  const [commandBarOpen, setCommandBarOpen] = React.useState(false);
  const [addProjectOpen, setAddProjectOpen] = React.useState(false);
  const [chatFolderStart, setChatFolderStart] = React.useState<string | null>(null);
  const [tileToClose, setTileToClose] = React.useState<{ id: string; path: string } | null>(null);
  const [noteEditors, setNoteEditors] = React.useState<Record<string, EditorView>>({});
  const [, setDiffFiles] = React.useState<string[]>([]);
  const [newBoard, setNewBoard] = React.useState<{ repo: string; tileId?: string } | null>(null);

  const allRuns = useOrchRuns();

  const panelAvailable = React.useCallback((id: PanelId) => id !== 'docker' || hasDocker, [hasDocker]);

  const leftPanels = visiblePanels(layout, 'left', panelAvailable).map((id) => PANEL_DESCRIPTORS[id]);
  const rightPanels = visiblePanels(layout, 'right', panelAvailable).map((id) => PANEL_DESCRIPTORS[id]);

  const leftHasVisible = leftPanels.length > 0;
  const rightHasVisible = rightPanels.length > 0;

  const centerCorners = {
    ['--corner-left' as string]: cornerInset('left', leftHasVisible, leftOpen),
    ['--corner-right' as string]: cornerInset('right', rightHasVisible, rightOpen)
  };

  const commandBarRef = React.useRef(commandBarOpen);
  commandBarRef.current = commandBarOpen;
  const activeTileIdRef = React.useRef(activeTileId);
  activeTileIdRef.current = activeTileId;
  const closeTileRef = React.useRef<(id: string) => void>(() => {});

  React.useLayoutEffect(() => {
    const id = pendingFocusTileId;
    if (!id || !tiles.some((t) => t.id === id)) return;
    pendingFocusTileId = null;
    clearAlert(id);
    activateTile(id);
  }, [tiles, activeSpaceId, activateTile]);

  const openRemote = React.useCallback(
    (request: TileOpenRequest) => {
      const { tileId, cwd, group, orchWorker, type, chatSessionId, chatProvider } = request;
      if (tiles.some((t) => t.id === tileId)) {
        activateTile(tileId);
        return;
      }
      if (type === 'chat') {
        addChat(cwd, undefined, chatSessionId, tileId);
        if (chatProvider) patchTile(tileId, { chatProvider });
        return;
      }
      addTerminal(cwd || undefined, undefined, undefined, tileId);
      if (orchWorker) patchTile(tileId, { orchWorker, runId: group?.id });
    },
    [tiles, activateTile, addTerminal, addChat, patchTile]
  );
  useRemoteTiles(openRemote);

  const handleShowWorker = ({ tileId, cwd, group }: ShowWorkerRequest) => {
    if (tiles.some((t) => t.id === tileId)) {
      activateTile(tileId);
      return;
    }
    addTerminal(cwd || undefined, undefined, undefined, tileId);
    patchTile(tileId, { runId: group.id, orchWorker: true });
  };
  handleShowWorkerRef.current = handleShowWorker;

  React.useEffect(
    () =>
      onRefDiff(({ root, path }) => {
        openDiff(root, path);
      }),
    [openDiff]
  );

  React.useEffect(() => onOpenFileRequest(({ root, path }) => openFile(root, path, { preview: true })), [openFile]);

  const alertKinds = React.useMemo(
    () => new Map([...alerts].map(([id, alert]): [string, NotifyKind] => [id, alert.kind])),
    [alerts]
  );

  const tileMap = React.useMemo(() => {
    const map = new Map<string, Tile>();
    for (const t of tiles) map.set(t.id, t);
    return map;
  }, [tiles]);

  const projectGroups = React.useMemo(
    () => buildProjectGroups({ frames, tiles, projects }),
    [frames, projects, tiles]
  );

  const dockedTileIds = React.useMemo(() => {
    const docked = new Set<string>();
    for (const panel of Object.values(projectView.byProject)) {
      for (const group of Object.values(panel.groups)) for (const id of group.tileIds) docked.add(id);
    }
    return docked;
  }, [projectView.byProject]);

  const detachedTileIds = React.useMemo(
    () => new Set(tiles.filter((t) => t.type === 'term' && !dockedTileIds.has(t.id) && !t.dormant).map((t) => t.id)),
    [dockedTileIds, tiles]
  );

  const dormantTileIds = React.useMemo(
    () => new Set(tiles.filter((t) => t.dormant).map((t) => t.id)),
    [tiles]
  );

  const projectNotes = React.useMemo(() => {
    if (!activeProject) return [];
    const ownerOf = tileOwnerResolver({ frames, tiles, projects });
    return tiles.filter((t) => t.type === 'note' && ownerOf(t)?.toLowerCase() === activeProject.toLowerCase());
  }, [activeProject, projects, frames, tiles]);

  const activeTile = activeTileId ? (tileMap.get(activeTileId) ?? null) : null;

  const handleNewBoardCreated = (runId: string) => {
    if (!newBoard) return;
    const { repo, tileId } = newBoard;
    setNewBoard(null);
    setProjectLastBoard(repo, runId);
    const emptyBoard = tileId ? tileMap.get(tileId) : undefined;
    if (emptyBoard?.type === 'orch' && !emptyBoard.runId) {
      patchTile(emptyBoard.id, { runId });
      return;
    }
    addOrchBoard(runId, repo);
  };
  const activeDiff =
    activeTile?.type === 'code' && activeTile.cwd && activeTile.filePath ? fileKey(activeTile.cwd, activeTile.filePath) : null;

  const activeNote = activeTile?.type === 'note' ? activeTile : null;
  const activeNoteEditor = activeNote ? noteEditors[activeNote.id] : null;

  const requestCloseTile = React.useCallback(
    (id: string) => {
      const tile = tileMap.get(id);
      if (tile?.type === 'editor' && tile.filePath && isDirty(tile.filePath)) {
        setTileToClose({ id, path: tile.filePath });
        return;
      }
      closeTile(id);
    },
    [tileMap, closeTile]
  );

  const requestCloseTab = React.useCallback(
    (id: string) => {
      const tile = tileMap.get(id);
      if (tile?.type === 'term') {
        detachTile(id);
        if (canSleep(tile)) void isTerminalBusy(id).then((busy) => !busy && sleepTile(id));
        return;
      }
      if (tile?.type === 'note') {
        detachTile(id);
        return;
      }
      requestCloseTile(id);
    },
    [tileMap, detachTile, sleepTile, requestCloseTile]
  );
  closeTileRef.current = requestCloseTab;

  const lastActiveByGroup = React.useRef<Record<string, string | null>>({});

  React.useEffect(() => {
    if (!panelState) return;
    const closesPreview = getSetting(PREVIEW_TABS_KEY, true);
    const previous = lastActiveByGroup.current;
    const next: Record<string, string | null> = {};
    for (const group of Object.values(panelState.groups)) {
      next[group.id] = group.activeTileId;
      const left = previous[group.id];
      if (!left || left === group.activeTileId || !group.tileIds.includes(left)) continue;
      if (closesPreview && tileMap.get(left)?.preview) requestCloseTab(left);
    }
    lastActiveByGroup.current = next;
  }, [panelState]);

  const previewTileFromSidebar = React.useCallback(
    (tile: Tile) => {
      if (!getSetting(PREVIEW_TABS_KEY, true) || dockedTileIds.has(tile.id)) {
        activateTile(tile.id);
        return;
      }
      const activeGroupTileIds = panelState?.groups[panelState.activeGroupId]?.tileIds ?? [];
      const current = tiles.find((t) => t.preview && activeGroupTileIds.includes(t.id));
      if (current) requestCloseTab(current.id);
      activateTile(tile.id);
      patchTile(tile.id, { preview: true });
    },
    [panelState, tiles, dockedTileIds, activateTile, requestCloseTab, patchTile]
  );

  const discardTile = () => {
    if (tileToClose) closeTile(tileToClose.id);
    setTileToClose(null);
  };

  const saveAndCloseTile = async () => {
    if (!tileToClose) return;
    await requestSave(tileToClose.path);
    closeTile(tileToClose.id);
    setTileToClose(null);
  };

  const handleSaveTile = () => {
    void saveAndCloseTile();
  };

  const cancelCloseTile = () => setTileToClose(null);

  const registerNoteEditor = React.useCallback((id: string, editor: EditorView | null) => {
    setNoteEditors((prev) => {
      if (editor) return { ...prev, [id]: editor };
      const next = { ...prev };
      delete next[id];
      return next;
    });
  }, []);

  const handleAgentState = React.useCallback((id: string, live: boolean, busy: boolean) => {
    setAgentStatus(id, live ? (busy ? 'busy' : 'idle') : null);
  }, []);

  const handleRenameTile = React.useCallback(
    (tileId: string, title: string) => {
      const tile = tileMap.get(tileId);
      if (!tile) return;
      if (tile.type === 'note') {
        const nextContent = applyFrontTitle(tile.content || '', title);
        patchTile(tileId, { content: nextContent, userTitle: title || undefined });
        void writeNote(tileId, nextContent).catch(() => {});
        return;
      }
      patchTile(tileId, { userTitle: title || undefined });
    },
    [tileMap, patchTile]
  );
  useRemoteTileChanges(
    handleRenameTile,
    (id) => { if (tileMap.has(id)) requestCloseTile(id); },
    (id, patch) => { if (tileMap.has(id)) patchTile(id, patch); }
  );

  const handleDuplicateTile = React.useCallback(
    (tileId: string) => {
      const src = tileMap.get(tileId);
      const group = panelState ? Object.values(panelState.groups).find((g) => g.tileIds.includes(tileId)) : undefined;
      const newId = addTerminal(src?.cwd ?? src?.workspacePath, group?.id);
      if (src?.userTitle) patchTile(newId, { userTitle: src.userTitle });
    },
    [tileMap, panelState, addTerminal, patchTile]
  );

  const handleDropTab = React.useCallback(
    (opts: { tileId: string; targetGroupId: string; zone: DropZone; targetIndex?: number }) => {
      moveTile({
        tileId: opts.tileId,
        targetGroupId: opts.targetGroupId,
        zone: opts.zone,
        index: opts.targetIndex
      });
    },
    [moveTile]
  );

  const handleResizeSplit = React.useCallback(
    (path: number[], ratio: number) => {
      resizeSplit(
        path.map((step) => (step === 0 ? 'first' : 'second')),
        ratio
      );
    },
    [resizeSplit]
  );

  const addAlert = React.useCallback((id: string, kind: NotifyKind, spaceId: string | null) => {
    setAlert(id, kind, spaceId ?? '');
  }, []);

  const openNotified = React.useCallback(
    ({ tileId, spaceId, runId }: NotifyTarget) => {
      if (runId && tileId === `orch:${runId}`) {
        clearAlert(tileId);
        addOrchBoard(runId);
        return;
      }
      if (tiles.some((t) => t.id === tileId)) {
        clearAlert(tileId);
        activateTile(tileId);
        requestTileFocus(tileId);
        return;
      }
      if (!spaceId || !spaces.some((t) => t.id === spaceId)) return;
      pendingFocusTileId = tileId;
      requestTileFocus(tileId);
      void switchSpace(spaceId);
    },
    [tiles, spaces, activateTile, switchSpace, addOrchBoard]
  );

  useNotifyBridge({
    tiles,
    spaceId: activeSpaceId,
    activeTile: activeTileId,
    onOpen: openNotified,
    onAlert: addAlert,
    onClear: clearAlert
  });

  useOrchNotifications({
    tiles, spaceId: activeSpaceId,
    suppressed: (tile) => !!panelState && document.hasFocus() && tile.id === activeTileId &&
      (!panelState.maximizedGroupId || panelState.maximizedGroupId === panelState.activeGroupId)
  });

  const switchToCanvasMode = React.useCallback(() => {
    if (activeSpaceId) void setSpaceMode(activeSpaceId, 'canvas');
  }, [activeSpaceId, setSpaceMode]);

  const tidyTriggerRef = React.useRef<() => void>(() => {});

  const runCommand = (cmd: CommandId): boolean => {
    if (cmd === 'tile.new') {
      addTerminal(activeProject ?? undefined);
      return true;
    }
    if (cmd === 'note.new') {
      addNote(activeProject ?? undefined);
      return true;
    }
    if (cmd === 'chat.new') {
      addChat(activeProject ?? undefined);
      return true;
    }
    if (cmd === 'view.home') {
      setHomeOpen((open) => !open);
      return true;
    }
    if (cmd === 'tile.close' && homeOpen) {
      setHomeOpen(false);
      return true;
    }
    if (cmd === 'tile.close') {
      const id = activeTileIdRef.current;
      if (!id) return false;
      closeTileRef.current(id);
      return true;
    }
    if (cmd === 'tile.reopen') {
      reopenTile();
      return true;
    }
    if (cmd === 'tile.fullscreen') {
      toggleMaximizeGroup();
      return true;
    }
    if (cmd === 'tile.focus') {
      const id = activeTileIdRef.current;
      if (!id) return false;
      activateTile(id);
      return true;
    }
    if (cmd === 'editor.save') return dispatchSave().handled;
    if (cmd === 'editor.find') return requestFind();
    if (cmd === 'editor.preview') return requestPreview();
    if (cmd === 'view.navigator') {
      if (leftHasVisible) sidebarActions.toggle('left');
      return true;
    }
    if (cmd === 'view.inspector') {
      if (rightHasVisible) sidebarActions.toggle('right');
      return true;
    }
    if (cmd === 'view.resetPanels') {
      reset();
      return true;
    }
    if (cmd === 'panel.splitRight') {
      splitGroup('horizontal', undefined, true);
      return true;
    }
    if (cmd === 'panel.splitDown') {
      splitGroup('vertical', undefined, true);
      return true;
    }
    if (cmd === 'view.palette') {
      setCommandBarOpen((v) => !v);
      return true;
    }
    if (cmd === 'view.toggleMode') {
      if (!activeSpaceId) return false;
      void setSpaceMode(activeSpaceId, 'canvas');
      return true;
    }
    if (cmd === 'orch.toggleMode') {
      if (activeTileId) coordinatorActions.toggle(activeTileId);
      return true;
    }
    if (cmd === 'orch.boards') {
      const tile = tiles.find((t) => t.id === activeTileId);
      const cwd = tile?.cwd ?? activeProject ?? '';
      if (!cwd) return false;
      const norm = normalizeRepo(cwd);
      const lastBoard = getProjectLastBoard(norm);
      if (lastBoard) {
        addOrchBoard(lastBoard, cwd);
      } else {
        setNewBoard({ repo: cwd });
      }
      return true;
    }
    if (cmd === 'projects.tidy') {
      tidyTriggerRef.current();
      return true;
    }
    return false;
  };
  const runCommandRef = React.useRef(runCommand);
  runCommandRef.current = runCommand;

  React.useEffect(() => {
    let armedAt = 0;
    let cleanHold = false;
    const onKey = (e: KeyboardEvent) => {
      if (isCapturing()) return;
      if (e.key === 'Shift') {
        if (e.repeat || e.ctrlKey || e.altKey || e.metaKey) return;
        if (getBinding('view.palette') !== 'shift shift') return;
        if (performance.now() - armedAt < 350) {
          armedAt = 0;
          cleanHold = false;
          setCommandBarOpen((v) => !v);
          e.preventDefault();
          e.stopPropagation();
          return;
        }
        cleanHold = true;
        return;
      }
      armedAt = 0;
      cleanHold = false;
      const cmd = matchCommand(e);
      if (!cmd) return;
      if (commandBarRef.current && cmd !== 'view.palette') return;
      if (!runCommandRef.current(cmd)) return;
      e.preventDefault();
      e.stopPropagation();
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key !== 'Shift' || !cleanHold) return;
      cleanHold = false;
      armedAt = performance.now();
    };
    window.addEventListener('keydown', onKey, true);
    window.addEventListener('keyup', onKeyUp, true);
    return () => {
      window.removeEventListener('keydown', onKey, true);
      window.removeEventListener('keyup', onKeyUp, true);
    };
  }, []);

  const commandBarSources: CommandBarSources = {
    tiles,
    frames,
    activeSpaceId,
    alerts: alertKinds,
    actions: {
      openSpace: (spaceId) => void switchSpace(spaceId),
      openTile: openNotified,
      focusFrame: () => {},
      focusTile: (id) => {
        clearAlert(id);
        activateTile(id);
      },
      runCommand: (id) => void runCommandRef.current(id)
    }
  };

  const folderPickerResolveRef = React.useRef<((p: string | null) => void) | null>(null);

  const openAddProjectModal = React.useCallback(() => {
    setChatFolderStart(null);
    setAddProjectOpen(true);
  }, []);

  const openFolderPicker = React.useCallback((): Promise<string | null> => {
    return new Promise((resolve) => {
      folderPickerResolveRef.current = resolve;
      setChatFolderStart(null);
      setAddProjectOpen(true);
    });
  }, []);

  const pickChatFolder = React.useCallback((startPath?: string): Promise<string | null> => {
    return new Promise((resolve) => {
      folderPickerResolveRef.current = resolve;
      setChatFolderStart(startPath ?? '');
      setAddProjectOpen(true);
    });
  }, []);

  const handleSidebarActivateTile = React.useCallback((tileId: string) => activateTile(tileId), [activateTile]);

  const inspectorProject = activeProject && activeProject !== DEFAULT_PROJECT ? activeProject : (activeTile?.cwd ?? null);
  const activeTileRepo = useRepoState(activeTile?.cwd);
  const gitRoot = activeTileRepo?.root ?? inspectorProject;

  const handleInspectorNewNote = React.useCallback(() => {
    addNote(activeProject ?? undefined);
  }, [addNote, activeProject]);

  const closeCommandBar = React.useCallback(() => setCommandBarOpen(false), []);

  const handleGroupNewNote = React.useCallback(
    (groupId: string) => addNote(activeProject ?? undefined, groupId),
    [addNote, activeProject]
  );

  const handleGroupNewChat = React.useCallback(
    (groupId: string) => addChat(activeProject ?? undefined, groupId),
    [addChat, activeProject]
  );

  const handleGroupNewTerminal = React.useCallback(
    (groupId: string) => addTerminal(activeProject ?? undefined, groupId),
    [addTerminal, activeProject]
  );

  const splitTreeHandlers: PanelSplitTreeProps['handlers'] = {
    onFocusGroup: focusGroup,
    onCloseGroup: closeGroup,
    onCloseTile: requestCloseTab,
    onTerminateTile: requestCloseTile,
    onDuplicateTile: handleDuplicateTile,
    onToggleMaximize: toggleMaximizeGroup,
    onNewNote: handleGroupNewNote,
    onNewChat: handleGroupNewChat,
    onNewTerminal: handleGroupNewTerminal,
    onActivateTile: activateTile,
    onRenameTile: handleRenameTile,
    onPatchTile: patchTile,
    onCwd: setTileCwd,
    onOscTitle: setTileOscTitle,
    onAgentState: handleAgentState,
    onNoteEditor: registerNoteEditor,
    onOpenDiff: openDiff,
    onOpenFile: openFile,
    onOpenRunOutput: openRunOutput,
    onPickFolder: pickChatFolder,
    onSplitGroup: splitGroup,
    onDragStartTab: setDraggingTab,
    onDropTab: handleDropTab,
    onResizeSplit: handleResizeSplit
  };

  const sharedGroupState: Omit<PanelSplitTreeProps['sharedState'], 'isShown'> = {
    spaces,
    activeSpaceId,
    tileMap,
    alerts: alertKinds,
    agents,
    draggingTab
  };

  const handleAddProjectSelect = (path: string) => {
    setAddProjectOpen(false);
    const resolve = folderPickerResolveRef.current;
    folderPickerResolveRef.current = null;
    if (resolve) {
      pushRecentProjects([path]);
      resolve(path);
      return;
    }
    addProject(path);
  };

  const handleAddProjectClose = () => {
    setAddProjectOpen(false);
    const resolve = folderPickerResolveRef.current;
    folderPickerResolveRef.current = null;
    resolve?.(null);
  };

  const pvGroupOps = React.useMemo(
    () => ({ tiles, frames, createFrame, patchFrame, placeTiles }),
    [tiles, frames, createFrame, patchFrame, placeTiles]
  );

  const tidyAI = useTidyAI({
    projects,
    tiles,
    frames,
    createFrame,
    patchFrame,
    removeFrame,
    patchTile,
    setProjectsOrder
  });
  tidyTriggerRef.current = tidyAI.onTrigger;

  const pvRenameFrame = React.useCallback(
    (id: string, title: string) => patchFrame(id, { title }),
    [patchFrame]
  );

  const pvSpawnTerminal = React.useCallback(
    (group: ProjectGroup | null) => {
      if (!group) {
        addTerminal();
        return;
      }
      if (group.kind === 'path' || group.kind === 'frame') {
        addTerminal(group.path ?? undefined);
      } else {
        addTerminal();
      }
    },
    [addTerminal]
  );

  const pvSpawnNote = React.useCallback(
    (group: ProjectGroup) => {
      addNote(group.path ?? undefined);
    },
    [addNote]
  );

  const pvSpawnChat = React.useCallback(
    (group: ProjectGroup) => {
      addChat(group.path ?? undefined);
    },
    [addChat]
  );

  React.useEffect(() => {
    const onOpenChatTile = (e: Event) => {
      const req = (e as CustomEvent<OpenChatTileRequest>).detail;
      addChat(req.cwd, undefined, req.sessionId);
    };
    window.addEventListener(OPEN_CHAT_TILE_EVENT, onOpenChatTile);
    return () => window.removeEventListener(OPEN_CHAT_TILE_EVENT, onOpenChatTile);
  }, [addChat]);

  const pvSelectGroupOp = React.useCallback(
    (group: ProjectGroup) => {
      if (group.path) selectProject(group.path);
    },
    [selectProject]
  );

  const redockMovedTile = (id: string) => {
    const tile = tileMap.get(id);
    if (!tile || tile.dormant || tile.tabClosed) return;
    detachTile(id);
    activateTile(id);
  };

  const projectActions = useProjectsPanelActions({
    ops: pvGroupOps,
    removeFrameOp: removeFrame,
    renameFrameOp: pvRenameFrame,
    activateTileOp: previewTileFromSidebar,
    closeTileOp: requestCloseTile,
    renameTileOp: handleRenameTile,
    spawnTerminal: pvSpawnTerminal,
    spawnNote: pvSpawnNote,
    spawnChat: pvSpawnChat,
    selectGroupOp: pvSelectGroupOp,
    onAddProject: openAddProjectModal,
    openFolderPicker,
    deleteProjectOp: (frameId: string, withTiles: boolean) => deleteProject(frameId, { withTiles }),
    setProjectFolderOp: setProjectFolder,
    moveProjectToSpaceOp: (frameId: string, spaceId: string) =>
      void moveProjectToSpace(frameId, { tiles, frames, view, projectView }, spaceId),
    reorderProjectOp: reorderProjects,
    reorderFrameOp: reorderFrameGroups,
    sleepTileOp: sleepTile,
    patchTileOp: patchTile,
    onTileMovedOp: redockMovedTile,
    tileOps: {
      duplicate: handleDuplicateTile,
      moveToSpace: (tileId: string, spaceId: string) => void moveTileToSpace(tileId, { tiles, frames, view, projectView }, spaceId)
    }
  });

  const projectActionsWithBoards = React.useMemo(() => ({
    ...projectActions,
    onHome: () => setHomeOpen(true),
    quickAdd: { label: 'New chat', run: (group: ProjectGroup | null) => addChat(group?.path ?? undefined) },
    allRuns,
    orphanRuns: orphanBoards(allRuns, frames, tiles),
    onOpenBoard: (runId: string, group: ProjectGroup) => addOrchBoard(runId, allRuns.find((s) => s.run.id === runId)?.run.repo ?? group.path ?? undefined),
    onNewBoard: (group: ProjectGroup) => {
      if (group.path) setNewBoard({ repo: group.path });
    }
  }), [projectActions, allRuns, frames, tiles, addOrchBoard, addChat]);

  const pvActiveGroupKey = React.useMemo(() => {
    if (!activeProject) return null;
    const norm = activeProject.toLowerCase();
    return projectGroups.find((g) => g.path?.toLowerCase() === norm)?.key ?? null;
  }, [projectGroups, activeProject]);

  const startHomeChat = ({ text, images, project, selection }: HomePrompt) => {
    const id = addChat(project ?? undefined);
    patchTile(id, { chatSelection: selection, chatProvider: selection.provider });
    queueFirstPrompt(id, { text, images });
  };

  const homeActions: HomeViewActions = {
    onStartChat: startHomeChat,
    onPickFolder: pickChatFolder,
    onAddProject: openAddProjectModal,
    onSwitchToCanvas: switchToCanvasMode,
    onNewTerminal: (project) => addTerminal(project ?? undefined)
  };

  const handleNoteColor = (color: string) => {
    if (activeNote) patchTile(activeNote.id, { color });
  };

  const handleLeftOpen = React.useCallback(() => sidebarActions.setOpen('left', true), []);
  const handleRightOpen = React.useCallback(() => sidebarActions.setOpen('right', true), []);
  const handleLeftClose = React.useCallback(() => sidebarActions.setOpen('left', false), []);
  const handleRightClose = React.useCallback(() => sidebarActions.setOpen('right', false), []);

  const openPanelDiff = React.useCallback((root: string, file: string) => openDiff(root, file), [openDiff]);
  const openFileInSplit = React.useCallback(
    (root: string, file: string) => openFile(root, file, { sideSplit: true }),
    [openFile]
  );

  const renderPanel = React.useCallback(
    (id: PanelId): React.ReactNode => {
      switch (id) {
        case 'projects':
          return (
            <ProjectsPanel
              groups={projectGroups}
              activeTileId={activeTileId}
              activeGroupKey={pvActiveGroupKey}
              recentProjects={recentProjects}
              signals={{ alerts: alertKinds, agents, dormant: dormantTileIds, detached: detachedTileIds }}
              actions={projectActionsWithBoards}
              tidy={tidyAI}
            />
          );
        case 'files':
          return <FilesPanel root={inspectorProject} onOpenFile={openFile} onOpenSplit={openFileInSplit} />;
        case 'git':
          return (
            <GitPanel
              activeDiff={activeDiff}
              root={gitRoot}
              onDiffFiles={setDiffFiles}
              onOpenDiff={openPanelDiff}
              onOpenFile={openFile}
            />
          );
        case 'notes':
          return (
            <NotesPanel
              notes={projectNotes}
              activeTileId={activeTileId}
              onNewNote={handleInspectorNewNote}
              onFocusNote={handleSidebarActivateTile}
              onCloseNote={requestCloseTile}
            />
          );
        case 'docker':
          return <DockerPanel />;
        default:
          return null;
      }
    },
    [
      projectGroups,
      activeTileId,
      pvActiveGroupKey,
      recentProjects,
      alertKinds,
      agents,
      detachedTileIds,
      projectActionsWithBoards,
      tidyAI,
      inspectorProject,
      gitRoot,
      openFile,
      activeDiff,
      setDiffFiles,
      openPanelDiff,
      openFileInSplit,
      projectNotes,
      handleInspectorNewNote,
      requestCloseTile,
      handleSidebarActivateTile
    ]
  );

  const panelHasTile = (key: string, matches: (tile: Tile) => boolean) =>
    Object.values(projectView.byProject[key]?.groups ?? {}).some((group) =>
      group.tileIds.some((id) => {
        const tile = tileMap.get(id);
        return tile !== undefined && matches(tile);
      })
    );
  // the global panel holds the same tiles as the project ones, so both kinds never stay mounted together
  const openPanelKeys = Object.keys(projectView.byProject).filter(
    (key) => (key === GLOBAL_PANEL) === (activePanelKey === GLOBAL_PANEL) && panelHasTile(key, () => true)
  );
  const shownPanelKey = activePanelKey && !homeOpen && openPanelKeys.includes(activePanelKey) ? activePanelKey : null;

  const hasUnsavedEdits = (key: string) =>
    panelHasTile(key, (tile) => tile.type === 'editor' && Boolean(tile.filePath && isDirty(tile.filePath)));

  const renderPanelTree = (key: string, isShown: boolean) => {
    const panel = projectView.byProject[key];
    if (!panel) return null;
    return (
      <PanelSplitTree
        node={panel.layout}
        groups={panel.groups}
        handlers={splitTreeHandlers}
        activeGroupId={panel.activeGroupId}
        groupCount={Object.keys(panel.groups).length}
        maximizedGroupId={panel.maximizedGroupId ?? null}
        sharedState={{ ...sharedGroupState, isShown }}
      />
    );
  };

  return (
    <div className={styles.root}>
      <div className={styles.bg}>
        <div className={styles.body}>
          {leftHasVisible && (
            <SidebarSlot side="left" open={leftOpen} centerRef={centerRef}>
              <Sidebar
                side="left"
                panels={leftPanels}
                onClose={handleLeftClose}
                renderPanel={renderPanel}
              />
            </SidebarSlot>
          )}
          {leftHasVisible && !leftOpen && <SidebarReveal side="left" onOpen={handleLeftOpen} />}

          <main ref={centerRef} className={styles.center} style={centerCorners}>
            <RecentLayers limit={KEPT_PROJECTS} activeId={shownPanelKey} openIds={openPanelKeys} isPinned={hasUnsavedEdits}>
              {renderPanelTree}
            </RecentLayers>
            {!shownPanelKey && (
              <>
                <div className={styles.homeDrag} data-window-drag />
                <HomeView
                  key={activeProject ?? 'none'}
                  actions={homeActions}
                  activeProject={activeProject}
                  recentProjects={recentProjects}
                />
              </>
            )}
          </main>

          {rightHasVisible && (
            <SidebarSlot side="right" open={rightOpen} centerRef={centerRef}>
              <Sidebar
                side="right"
                panels={rightPanels}
                onClose={handleRightClose}
                renderPanel={renderPanel}
              />
            </SidebarSlot>
          )}
          {rightHasVisible && !rightOpen && <SidebarReveal side="right" onOpen={handleRightOpen} />}
        </div>
      </div>

      <Toasts />

      {commandBarOpen && <CommandBar sources={commandBarSources} onClose={closeCommandBar} />}

      {addProjectOpen && (
        <AddProjectModal
          recentProjects={recentProjects}
          labels={chatFolderStart === null ? undefined : CHAT_FOLDER_LABELS}
          existingProjects={chatFolderStart === null ? projects : NO_PROJECTS}
          initialPath={chatFolderStart || activeProject}
          onSelect={handleAddProjectSelect}
          onClose={handleAddProjectClose}
        />
      )}

      {tileToClose && (
        <UnsavedDialog paths={[tileToClose.path]} onSave={handleSaveTile} onDiscard={discardTile} onCancel={cancelCloseTile} />
      )}

      {newBoard && (
        <NewBoardDialog
          repo={newBoard.repo}
          onClose={() => setNewBoard(null)}
          onCreated={handleNewBoardCreated}
        />
      )}

      {activeNote && activeNoteEditor && (
        <div className={styles.noteToolbarDock}>
          <NoteToolbar editor={activeNoteEditor} color={activeNote.color || '#fef8c4'} onColor={handleNoteColor} />
        </div>
      )}
    </div>
  );
};

export default ProjectView;
