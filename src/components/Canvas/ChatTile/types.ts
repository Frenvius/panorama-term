import type {
  ChatAgentSelection,
  ChatCatalog,
  ChatSession
} from '~/domain/interfaces/chatSession.interface';
import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

export interface ChatTileProps {
  tile: Tile;
  active: boolean;
  onActivate: (id: string) => void;
  onPatchTile: (patch: { chatSessionId?: string; autoTitle?: string }) => void;
}

export interface ChatImageChip {
  path: string;
  name: string;
}

export type ChatPermissionWireDecision = 'allow' | 'allowForSession' | 'deny';

export interface ChatTileContext {
  rows: ChatLogRow[];
  session: ChatSession | null;
  queued: number;
  connected: boolean;
  error: string | null;
  runningSince: number | null;
  catalog: ChatCatalog | null;
  favorites: string[];
  selection: ChatAgentSelection;
  images: ChatImageChip[];
  selectedRowId: string | null;
  expandedIds: Set<string>;
  lastCost: number | null;
  pendingPermissionId: string | null;
  send: (text: string) => void;
  interrupt: () => void;
  resolvePending: (decision: ChatPermissionWireDecision) => void;
  changeSelection: (patch: Partial<ChatAgentSelection>) => void;
  toggleFavorite: (key: string) => void;
  removeImage: (path: string) => void;
  addImages: (chips: ChatImageChip[]) => void;
  selectRow: (delta: number) => void;
  toggleExpandSelected: () => void;
  copyRow: (row: ChatLogRow) => void;
  focusComposer: () => void;
}