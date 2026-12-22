import type { Tile } from '~/domain/interfaces/canvas.interface';

import React from 'react';
import { FileCode, GitCompare, ListChecks, StickyNote, MessageSquare, SquareKanban, SquareTerminal } from 'lucide-react';

import AgentLogo from '~/components/commons/AgentLogo';

export const renderChatIcon = (tile: Tile): React.ReactElement => {
  const provider = tile.chatProvider ?? tile.chatResumeProvider;
  if (provider) return <AgentLogo agent={provider} size={12} />;
  return <MessageSquare size={13} strokeWidth={1.75} />;
};

export const renderTileIcon = (tile: Tile): React.ReactElement => {
  if (tile.type === 'note') return <StickyNote size={13} strokeWidth={1.75} />;
  if (tile.type === 'code') return <GitCompare size={13} strokeWidth={1.75} />;
  if (tile.type === 'editor') return <FileCode size={13} strokeWidth={1.75} />;
  if (tile.type === 'orch') return <SquareKanban size={13} strokeWidth={1.75} />;
  if (tile.type === 'tasks') return <ListChecks size={13} strokeWidth={1.75} />;
  if (tile.type === 'chat') return renderChatIcon(tile);
  return <SquareTerminal size={13} strokeWidth={1.75} />;
};
