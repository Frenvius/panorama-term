import type { TabMode, ProjectViewState } from '~/domain/interfaces/projectView.interface';

export type { TabMode, ProjectViewState };

export type TileType = 'term' | 'note' | 'code' | 'editor' | 'image' | 'graph' | 'browser' | 'orch' | 'tasks';

export interface Tile {
  id: string;
  type: TileType;
  x: number;
  y: number;
  width: number;
  height: number;
  zIndex: number;
  cwd?: string;
  branch?: string;
  url?: string | null;
  filePath?: string;
  autoTitle?: string;
  boardTitle?: string;
  oscTitle?: string;
  userTitle?: string;
  folderPath?: string;
  workspacePath?: string;
  ptySessionId?: string;
  color?: string;
  content?: string;
  pinned?: boolean;
  runId?: string;
  dormant?: boolean;
  runCwd?: string;
  orchWorker?: boolean;
  agentId?: string;
  renderOnly?: boolean;
  tabClosed?: boolean;
  linkedTo?: string[];
  // 'tasks' tiles: the terminal whose background tasks they show.
  taskSource?: string;
}

export interface Frame {
  id: string;
  x: number;
  y: number;
  width: number;
  height: number;
  title: string;
  color: string;
  path?: string;
  groupId?: string;
  orderLocked?: boolean;
}

export interface Viewport {
  zoom: number;
  centerX: number;
  centerY: number;
}

export interface CanvasState {
  version: 1;
  tiles: Tile[];
  viewport: Viewport;
  frames?: Frame[];
  projectView?: ProjectViewState;
  rev?: number;
}

export interface TabState {
  id: string;
  name: string;
  mode?: TabMode;
  state: CanvasState;
}

export interface TabMeta {
  id: string;
  name: string;
  mode?: TabMode;
}

export interface WorkspaceMeta {
  id: string;
  name: string;
  color: string;
  createdAt: number;
  lastFocusedAt: number;
}

export interface WorkspaceFile {
  meta: WorkspaceMeta;
  tabs: TabState[];
  activeTabId: string;
}

export interface WorkspaceIndex {
  version: 1;
  activeId: string | null;
  order: string[];
}
