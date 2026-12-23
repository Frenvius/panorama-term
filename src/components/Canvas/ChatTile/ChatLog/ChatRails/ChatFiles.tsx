import type { TreeNode } from '~/usecase/util/fileTree';
import type { ChatFileEntry, ChatTreeFile } from '~/usecase/util/chatOutline';

import React from 'react';
import { FolderTree, ChevronRight, ChevronsDownUp, ChevronsUpDown } from 'lucide-react';

import styles from './styles.module.scss';
import FileIcon from '~/components/commons/FileIcon';
import ScrollArea from '~/components/commons/ScrollArea';
import { toFullPath } from '~/usecase/util/folderPath';
import { getPref, setPref } from '~/usecase/util/prefs';
import { requestOpenFile } from '~/usecase/util/openFileRequest';
import { collectFiles, collectFolderIds } from '~/usecase/util/fileTree';
import { chatFileTree, filesDiffStat, toTreeFile } from '~/usecase/util/chatOutline';

interface ChatFilesProps {
  cwd: string;
  files: ChatFileEntry[];
  sessionId: string | null;
}

type FolderNode = Extract<TreeNode<ChatTreeFile>, { kind: 'folder' }>;

const GROUP_KEY = 'panorama:chatFilesGroup';

const openChats = new Set<string>();

const savedGroup = (): boolean => getPref(GROUP_KEY) === 'directory';

const depthStyle = (depth: number) => ({ '--depth': depth }) as React.CSSProperties;

const ChatFiles = ({ cwd, files, sessionId }: ChatFilesProps) => {
  const [open, setOpen] = React.useState(() => sessionId !== null && openChats.has(sessionId));
  const [asTree, setAsTree] = React.useState(savedGroup);
  const [collapsed, setCollapsed] = React.useState<Set<string>>(() => new Set());
  const entries = React.useMemo(() => files.map(toTreeFile), [files]);
  const tree = React.useMemo(() => (asTree ? chatFileTree(entries) : []), [asTree, entries]);
  const folderIds = React.useMemo(() => collectFolderIds(tree), [tree]);
  const allCollapsed = folderIds.length > 0 && folderIds.every((id) => collapsed.has(id));
  const collapseLabel = allCollapsed ? 'Expand all' : 'Collapse all';

  const toggleOpen = () => {
    if (sessionId !== null) {
      if (open) openChats.delete(sessionId);
      else openChats.add(sessionId);
    }
    setOpen(!open);
  };

  const toggleTree = () => {
    setPref(GROUP_KEY, asTree ? 'list' : 'directory');
    setAsTree(!asTree);
  };

  const toggleAll = () => setCollapsed(new Set(allCollapsed ? [] : folderIds));

  const toggleFolder = (id: string) =>
    setCollapsed((current) => {
      const next = new Set(current);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const diffStat = (changed: ChatFileEntry[]) => {
    const { added, removed } = filesDiffStat(changed);
    return (
      <span className={styles.stat}>
        <span className={styles.added}>+{added}</span>
        <span className={styles.removed}>-{removed}</span>
      </span>
    );
  };

  const fileRow = (file: ChatTreeFile, depth: number) => {
    const { dir, name, path } = file;
    const openFile = () => requestOpenFile({ root: cwd, path: toFullPath(cwd, path) });
    return (
      <button
        key={path}
        type="button"
        title={path}
        className={styles.file}
        style={depthStyle(depth)}
        onClick={openFile}
      >
        <FileIcon name={name} size={14} />
        <span className={styles.fileName}>{name}</span>
        <span className={styles.folder}>{!asTree && dir.split('/').pop()}</span>
        {diffStat([file])}
      </button>
    );
  };

  const folderRow = ({ id, dir, name, children }: FolderNode, depth: number) => {
    const expanded = !collapsed.has(id);
    return (
      <div key={id} role="group" aria-label={dir}>
        <button type="button" title={dir} aria-expanded={expanded} className={styles.file} style={depthStyle(depth)} onClick={() => toggleFolder(id)}>
          <ChevronRight size={12} strokeWidth={2.5} className={styles.caret} />
          <FileIcon dir open={expanded} size={14} />
          <span className={styles.folderName}>
            <bdi>{name}</bdi>
          </span>
          {!expanded && diffStat(collectFiles(children))}
        </button>
        {expanded && (
          <div className={styles.children} style={depthStyle(depth)}>
            {children.map((child) => treeRow(child, depth + 1))}
          </div>
        )}
      </div>
    );
  };

  const treeRow = (node: TreeNode<ChatTreeFile>, depth: number): React.ReactNode =>
    node.kind === 'folder' ? folderRow(node, depth) : fileRow(node.change, depth);

  return (
    <section className={`${styles.section} ${styles.files}`}>
      <div className={styles.header}>
        <h3 className={styles.title}>
          <button type="button" aria-expanded={open} onClick={toggleOpen} className={styles.toggle}>
            <ChevronRight size={12} strokeWidth={2.5} className={styles.caret} />
            <span>Changes</span>
            {files.length > 0 && <span className={styles.count}>{files.length}</span>}
            {!open && files.length > 0 && diffStat(files)}
          </button>
        </h3>
        {open && folderIds.length > 0 && (
          <button type="button" onClick={toggleAll} title={collapseLabel} className={styles.tool} aria-label={collapseLabel}>
            {allCollapsed ? <ChevronsUpDown size={12} strokeWidth={2} /> : <ChevronsDownUp size={12} strokeWidth={2} />}
          </button>
        )}
        {open && (
          <button
            type="button"
            onClick={toggleTree}
            aria-pressed={asTree}
            className={styles.tool}
            title="Group by directory"
            aria-label="Group by directory"
          >
            <FolderTree size={12} strokeWidth={2} />
          </button>
        )}
      </div>
      {open && files.length === 0 && <p className={styles.empty}>No files changed yet</p>}
      {open && (
        <ScrollArea className={styles.list}>
          {asTree ? tree.map((node) => treeRow(node, 0)) : entries.map((file) => fileRow(file, 0))}
        </ScrollArea>
      )}
    </section>
  );
};

export default ChatFiles;
