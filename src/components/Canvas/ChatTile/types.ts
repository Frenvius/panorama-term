import React from 'react';

import type {
  ChatAgentSelection,
  ChatCatalog,
  ChatProvider,
  ChatSession,
  ChatHistoryEntry
} from '~/domain/interfaces/chatSession.interface';
import type { Tile, ChatTilePatch } from '~/domain/interfaces/canvas.interface';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

export interface ChatTileProps {
  tile: Tile;
  active: boolean;
  onActivate: (id: string) => void;
  onPatchTile: (patch: ChatTilePatch) => void;
  onDiff?: (added: number, removed: number) => void;
  controlsRef?: React.MutableRefObject<ChatTileControls | null>;
}

export interface ChatTileControls {
  newChat: () => void;
  resume: (entry: ChatHistoryEntry) => void;
}

export type ChatPermissionWireDecision = 'allow' | 'allowForSession' | 'deny';

export interface ChatHandoffSide {
  model: string;
  provider: ChatProvider;
}

export interface ChatHandoff {
  to: ChatHandoffSide;
  from: ChatHandoffSide;
}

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
  handoff: ChatHandoff | null;
  selectedRowId: string | null;
  expandedIds: Set<string>;
  lastCost: number | null;
  pendingPermissionId: string | null;
  resolvePending: (decision: ChatPermissionWireDecision) => void;
  changeSelection: (patch: Partial<ChatAgentSelection>) => void;
  toggleFavorite: (key: string) => void;
  selectRow: (delta: number) => void;
  toggleExpandSelected: () => void;
  copyRow: (row: ChatLogRow) => void;
  focusComposer: () => void;
}