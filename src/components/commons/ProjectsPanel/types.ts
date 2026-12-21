import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { NotifyKind } from '~/domain/interfaces/notify.interface';
import type { RunSummary } from '~/domain/interfaces/orch.interface';
import type { ProjectGroup } from '~/domain/interfaces/projectGroup.interface';
import type { DropPlace } from '~/usecase/util/projectOrder';
import type { TidyState } from '~/usecase/hooks/useTidyAI';
import type { PersistentAgent } from '~/domain/interfaces/agents.interface';

export interface ProjectsPanelSignals {
  alerts: Map<string, NotifyKind>;
  agents: Map<string, 'idle' | 'busy'>;
  dormant?: Set<string>;
  detached?: Set<string>;
}

export interface ProjectsPanelTileOps {
  focus?: (id: string) => void;
  restart?: (id: string) => void;
  duplicate?: (id: string) => void;
  togglePin?: (id: string) => void;
  toggleFullscreen?: (id: string) => void;
  moveToSpace?: (id: string, spaceId: string) => void;
}

export interface ProjectsPanelQuickAdd {
  label: string;
  run: (group: ProjectGroup | null) => void;
}

export interface ProjectsPanelActions {
  tileOps: ProjectsPanelTileOps;
  onToggleNotifyMute: (tile: Tile) => void;
  onActivateTile: (tile: Tile) => void;
  onPinTile: (id: string) => void;
  onCloseTile: (id: string) => void;
  onSleepTile: (id: string) => void;
  onRenameTile: (id: string, title: string) => void;
  onSelectGroup: (group: ProjectGroup) => void;
  onNewTerminal: (group: ProjectGroup | null) => void;
  onNewNote: (group: ProjectGroup) => void;
  onNewChat: (group: ProjectGroup) => void;
  onStopTerminals: (group: ProjectGroup) => void;
  onTerminateTerminals: (group: ProjectGroup) => void;
  onHome?: () => void;
  onAddProject: () => void;
  onNewFrame: () => void;
  onMoveTileIntoFrame: (tile: Tile, frameId: string) => void;
  onMoveTileToGroup: (tile: Tile, group: ProjectGroup) => void;
  onRenameFrame: (frameId: string, title: string) => void;
  onDeleteFrame: (frameId: string) => void;
  onSetFolder: (frameId: string) => void;
  onDeleteProject?: (frameId: string, withTiles: boolean) => void;
  onReorderProject: (path: string, targetPath: string, place: DropPlace) => void;
  onReorderFrame: (frameId: string, targetFrameId: string, place: DropPlace) => void;
  onOpenBoard?: (runId: string, group: ProjectGroup) => void;
  onNewBoard?: (group: ProjectGroup) => void;
  allRuns?: RunSummary[];
  orphanRuns?: RunSummary[];
  onNewAgent?: (cwd?: string) => void;
  onEditAgent?: (agent: PersistentAgent) => void;
  quickAdd?: ProjectsPanelQuickAdd;
}

export interface ProjectsPanelProps {
  groups: ProjectGroup[];
  activeTileId: string | null;
  activeGroupKey: string | null;
  recentProjects: string[];
  signals: ProjectsPanelSignals;
  actions: ProjectsPanelActions;
  tidy?: TidyState;
}

export type { TidyState };
