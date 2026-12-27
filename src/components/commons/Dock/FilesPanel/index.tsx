import { isRemote } from '~/adapter/transport';
import type { DirEntry } from '~/adapter/fs/fs.client';
import type { Creating } from '~/components/Canvas/Navigator/FileTree';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';

import React from 'react';
import { Search, Pencil, Columns2, FilePlus, FolderOpen, FolderPlus, ClipboardCopy } from 'lucide-react';

import ScrollArea from '~/components/commons/ScrollArea';
import RecentLayers from '~/components/commons/RecentLayers';
import { showFile } from '~/usecase/util/showFile';
import { revealPath } from '~/adapter/shell/shell.client';
import ContextMenu from '~/components/commons/ContextMenu';
import FileTree from '~/components/Canvas/Navigator/FileTree';
import CrashNotice from '~/components/commons/CrashNotice';
import ErrorBoundary from '~/components/commons/ErrorBoundary';
import { writeClipboard } from '~/adapter/clipboard/clipboard.client';
import styles from '~/components/commons/Dock/panels.module.scss';

export interface FilesPanelProps {
  root: string | null;
  onOpenSplit?: (root: string, filePath: string) => void;
  onOpenFile: (root: string, filePath: string, opts?: { preview?: boolean }) => void;
}

const KEPT_TREES = 3;

interface FileMenuState {
  x: number;
  y: number;
  entry: DirEntry;
}

const crashFallback = (retry: () => void) => (
  <CrashNotice title="Files panel hit an error" action="Reload panel" onAction={retry} />
);

const FilesPanel = ({ root, onOpenFile, onOpenSplit }: FilesPanelProps) => {
  const [query, setQuery] = React.useState('');
  const [menu, setMenu] = React.useState<FileMenuState | null>(null);
  const [creating, setCreating] = React.useState<Creating | null>(null);

  const needle = query.trim().toLowerCase();

  const handleQueryChange = (e: React.ChangeEvent<HTMLInputElement>) => setQuery(e.target.value);

  const handleOpenFile = (filePath: string, preview = false) => {
    if (root) onOpenFile(root, filePath, { preview });
  };

  const handleFileContextMenu = (e: React.MouseEvent, entry: DirEntry) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, entry });
  };

  const handleBlankContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    if (!root || e.target !== e.currentTarget) return;
    setMenu({ x: e.clientX, y: e.clientY, entry: { name: '', path: root, dir: true } });
  };

  const startCreate = (entry: DirEntry, dir: boolean) => {
    const parent = entry.dir ? entry.path : entry.path.replace(/[\\/][^\\/]+$/, '');
    setCreating({ parent, dir });
  };

  const endCreate = (createdPath?: string) => {
    if (createdPath && !creating?.dir) handleOpenFile(createdPath, false);
    setCreating(null);
  };

  const closeMenu = () => setMenu(null);

  const fileTreeHandlers = {
    onOpen: handleOpenFile,
    onMenu: handleFileContextMenu,
    onCreateEnd: endCreate
  };

  const buildFileMenuItems = (entry: DirEntry): ContextMenuEntry[] => [
    {
      label: 'New file',
      icon: <FilePlus size={15} strokeWidth={1.75} />,
      onSelect: () => startCreate(entry, false)
    },
    {
      label: 'New folder',
      icon: <FolderPlus size={15} strokeWidth={1.75} />,
      onSelect: () => startCreate(entry, true)
    },
    {
      label: 'Open',
      icon: <Pencil size={15} strokeWidth={1.75} />,
      disabled: entry.dir,
      onSelect: () => handleOpenFile(entry.path, false)
    },
    ...(root && onOpenSplit
      ? [
          {
            label: 'Open in split',
            icon: <Columns2 size={15} strokeWidth={1.75} />,
            disabled: entry.dir,
            onSelect: () => onOpenSplit(root, entry.path)
          }
        ]
      : []),
    {
      label: 'Reveal in explorer',
      icon: <FolderOpen size={15} strokeWidth={1.75} />,
      disabled: isRemote(),
      onSelect: () => (entry.dir ? revealPath(entry.path) : showFile(entry.path))
    },
    {
      label: 'Copy path',
      icon: <ClipboardCopy size={15} strokeWidth={1.75} />,
      onSelect: () => writeClipboard(entry.path)
    }
  ];

  const renderTree = (treeRoot: string, shown: boolean) => (
    <ScrollArea className={styles.body} onContextMenu={handleBlankContextMenu}>
      <ErrorBoundary fallback={crashFallback}>
        <FileTree root={treeRoot} query={needle} shown={shown} creating={shown ? creating : null} handlers={fileTreeHandlers} />
      </ErrorBoundary>
    </ScrollArea>
  );

  return (
    <>
      <div className={styles.searchBar}>
        <div className={styles.filter}>
          <Search size={12} strokeWidth={2} />
          <input value={query} onChange={handleQueryChange} placeholder="Filter" />
        </div>
      </div>

      <div className={styles.layers}>
        {!root && <div className={styles.empty}>Open a project or terminal to browse files</div>}
        <RecentLayers limit={KEPT_TREES} activeId={root} className={styles.layer}>
          {renderTree}
        </RecentLayers>
      </div>

      {menu && <ContextMenu x={menu.x} y={menu.y} onClose={closeMenu} items={buildFileMenuItems(menu.entry)} />}
    </>
  );
};

export default FilesPanel;
