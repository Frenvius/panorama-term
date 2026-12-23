import type { PanelGroupViewHandlers } from '../types';
import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { ChatTileControls } from '~/components/Canvas/ChatTile/types';

import React from 'react';

import FileEditor from '~/components/FileEditor';
import DiffViewer from '~/components/DiffViewer';
import ChatTile from '~/components/Canvas/ChatTile';
import NoteTile from '~/components/Canvas/NoteTile';
import OrchBoard from '~/components/Canvas/OrchBoard';
import TasksTile from '~/components/Canvas/TasksTile';
import { toFullPath } from '~/usecase/util/folderPath';
import { activeNoteTabOf } from '~/usecase/util/noteTabs';

export interface PanelContentProps {
  tile: Tile;
  visible: boolean;
  isFocused: boolean;
  handlers: PanelGroupViewHandlers;
  onActivate: (tileId: string) => void;
  onDiff: (added: number, removed: number) => void;
  chatControls: React.MutableRefObject<ChatTileControls | null>;
}

const EMBED_MODE = { embedded: true };

const PanelContent = ({ tile, visible, isFocused, handlers, onActivate, onDiff, chatControls }: PanelContentProps) => {
  const active = visible && isFocused;

  const patchTile = (patch: Partial<Tile>) => handlers.onPatchTile(tile.id, patch);
  const changeNote = (tileId: string, content: string) => handlers.onPatchTile(tileId, { content });

  const openInEditor = () => {
    if (!tile.filePath) return;
    const root = tile.cwd ?? '';
    handlers.onOpenFile(root, toFullPath(root, tile.filePath));
  };

  if (tile.type === 'editor') return <FileEditor path={tile.filePath ?? ''} active={active} />;
  if (tile.type === 'code') {
    return <DiffViewer root={tile.cwd ?? ''} file={tile.filePath ?? ''} mode={EMBED_MODE} handlers={{ onEditFile: openInEditor }} />;
  }
  if (tile.type === 'note') {
    return (
      <NoteTile
        tile={tile}
        active={active}
        onChange={changeNote}
        onActivate={onActivate}
        onEditor={handlers.onNoteEditor}
        tab={activeNoteTabOf(tile.content)}
      />
    );
  }
  if (tile.type === 'orch') {
    return <OrchBoard runId={tile.runId ?? ''} tileId={tile.id} cwd={tile.cwd ?? ''} onPatchOrchTile={patchTile} />;
  }
  if (tile.type === 'chat') {
    return (
      <ChatTile
        tile={tile}
        active={active}
        onDiff={onDiff}
        onActivate={onActivate}
        onPatchTile={patchTile}
        controlsRef={visible ? chatControls : undefined}
      />
    );
  }
  if (tile.type === 'tasks') return <TasksTile sourceId={tile.taskSource ?? ''} visible={visible} />;
  return null;
};

export default PanelContent;
