import React from 'react';

import type {
  ChatAgentSelection,
  ChatCatalog,
  ChatPermissionMode,
  ChatProvider,
  ChatSession,
  ChatHistoryEntry
} from '~/domain/interfaces/chatSession.interface';
import type { Tile, ChatTilePatch } from '~/domain/interfaces/canvas.interface';
import type { HookWait, ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { ChatFileEntry } from '~/usecase/util/chatOutline';
import type { ChatQuestionAnswers } from '~/usecase/hooks/useChatSession';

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
  changeCwd: (cwd: string) => void;
  resume: (entry: ChatHistoryEntry) => void;
  openSession: (sessionId: string, seq: number) => void;
}

export interface ChatFindState {
  open: boolean;
  query: string;
  current: number;
  focusKey: number;
  currentRowId: string | null;
  matchIds: Set<string>;
}

export interface ChatFindActions {
  onQuery: (query: string) => void;
  onStep: (delta: number) => void;
  onClose: () => void;
}

export const OPEN_CHAT_TILE_EVENT = 'panorama:open-chat-tile';

export interface OpenChatTileRequest {
  cwd?: string;
  nearTileId?: string;
  sessionId: string;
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
  centered: boolean;
  rows: ChatLogRow[];
  files: ChatFileEntry[];
  setRailsVisible: (visible: boolean) => void;
  session: ChatSession | null;
  queued: number;
  connected: boolean;
  error: string | null;
  runningSince: number | null;
  compacting: boolean;
  hookWait: HookWait | null;
  stopTurn: () => void;
  catalog: ChatCatalog | null;
  favorites: string[];
  selection: ChatAgentSelection;
  handoff: ChatHandoff | null;
  selectedRowId: string | null;
  selectionVisible: boolean;
  expandedIds: Set<string>;
  lastCost: number | null;
  pendingPermissionId: string | null;
  revertRowId: string | null;
  questionAnswers: ChatQuestionAnswers;
  resolvePending: (decision: ChatPermissionWireDecision, mode?: ChatPermissionMode, message?: string) => void;
  sendAnswer: (requestId: string, answers: Record<string, string[]>) => void;
  revert: (turn: number, restore: 'files' | 'conversation' | 'both') => void;
  startRevert: () => void;
  openRevert: (rowId: string) => void;
  cancelRevert: () => void;
  changeSelection: (patch: Partial<ChatAgentSelection>) => void;
  toggleFavorite: (key: string) => void;
  pickRow: (rowId: string) => void;
  selectRow: (delta: number) => void;
  toggleExpandSelected: () => void;
  copyRow: (row: ChatLogRow) => void;
  copySelection: (text: string) => void;
  focusComposer: () => void;
}