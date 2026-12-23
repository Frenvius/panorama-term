import type { ProjectViewState } from '~/domain/interfaces/projectView.interface';
import type { ChatProvider, ChatAgentSelection } from '~/domain/interfaces/chatSession.interface';

export type TileType = 'term' | 'note' | 'code' | 'editor' | 'image' | 'graph' | 'browser' | 'orch' | 'chat' | 'tasks';

export type ChatTilePatch = Pick<
  Tile,
  'cwd' | 'chatWide' | 'chatSessionId' | 'autoTitle' | 'chatProvider' | 'chatSelection' | 'chatResumeProvider' | 'chatResumeId'
>;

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
  chatSessionId?: string;
  chatProvider?: ChatProvider;
  chatSelection?: ChatAgentSelection;
  chatResumeProvider?: ChatProvider;
  chatResumeId?: string;
  color?: string;
  content?: string;
  pinned?: boolean;
  chatWide?: boolean;
  preview?: boolean;
  notifyMuted?: boolean;
  runId?: string;
  dormant?: boolean;
  runCwd?: string;
  orchWorker?: boolean;
  renderOnly?: boolean;
  tabClosed?: boolean;
  linkedTo?: string[];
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

export interface View {
  x: number;
  y: number;
  k: number;
}

export interface FsBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface FrameMember {
  id: string;
  x: number;
  y: number;
}