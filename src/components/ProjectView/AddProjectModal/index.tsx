import type { FolderRowItem } from '~/usecase/util/folderPicker';

import React from 'react';
import { X, Folder } from 'lucide-react';

import ScrollArea from '~/components/commons/ScrollArea';
import { projectName } from '~/usecase/util/projectLayout';
import { useFolderPicker } from '~/usecase/hooks/useFolderPicker';

import FolderRow from './FolderRow';
import PathInput from './PathInput';
import Breadcrumbs from './Breadcrumbs';
import styles from './styles.module.scss';

export interface FolderPickerLabels {
  title: string;
  submit: string;
  pickRow: string;
}

export interface AddProjectModalProps {
  labels?: FolderPickerLabels;
  recentProjects: string[];
  existingProjects: string[];
  initialPath?: string | null;
  onSelect: (path: string) => void;
  onClose: () => void;
}

const PROJECT_LABELS: FolderPickerLabels = { title: 'Add project', submit: 'Add project', pickRow: 'Add' };

const rowId = (index: number): string => `folder-picker-row-${index}`;

const emptyMessage = (status: string, needle: string): string | null => {
  if (status === 'loading') return null;
  if (status === 'failed') return 'This folder does not exist or cannot be opened';
  return needle ? `No folder matches "${needle}"` : 'No folders inside this one';
};

const AddProjectModal = ({
  labels = PROJECT_LABELS,
  recentProjects,
  existingProjects,
  initialPath,
  onSelect,
  onClose
}: AddProjectModalProps) => {
  const picker = useFolderPicker({ initialPath, recentProjects, existingProjects });
  const { at, dir, rows, query, active, needle, status, target, sections, completion } = picker;
  const inputRef = React.useRef<HTMLInputElement | null>(null);
  const listRef = React.useRef<HTMLDivElement | null>(null);

  React.useEffect(() => {
    inputRef.current?.focus({ preventScroll: true });
  }, []);

  React.useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      onClose();
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  }, [onClose]);

  React.useEffect(() => {
    if (at < 1) listRef.current?.scrollTo({ top: 0 });
    else document.getElementById(rowId(at))?.scrollIntoView({ block: 'nearest' });
  }, [at, dir]);

  const openFolder = (path: string) => {
    picker.openFolder(path);
    inputRef.current?.focus({ preventScroll: true });
  };

  const confirmTarget = () => {
    if (target) onSelect(target);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const input = inputRef.current;
    if (e.target !== input || e.nativeEvent.isComposing) return;

    if (e.key === 'Enter') {
      e.preventDefault();
      confirmTarget();
      return;
    }
    if (e.key === 'ArrowUp' && e.altKey) {
      e.preventDefault();
      picker.openParent();
      return;
    }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      picker.moveCursor(e.key === 'ArrowDown' ? 1 : -1);
      return;
    }
    const caretAtEnd = input.selectionStart === input.value.length;
    const completes = (e.key === 'Tab' && !e.shiftKey) || (e.key === 'ArrowRight' && completion && caretAtEnd);
    if (completes && (active || needle)) {
      e.preventDefault();
      if (active) openFolder(active.path);
    }
  };

  const handleBackdropMouseDown = (e: React.MouseEvent) => {
    if (e.target === e.currentTarget) onClose();
  };

  const keepInputFocus = (e: React.MouseEvent) => e.preventDefault();

  const badgeFor = (path: string): string | undefined => {
    if (picker.isExisting(path)) return 'Added';
    return picker.isCurrent(path) ? 'Current' : undefined;
  };

  const renderRow = (row: FolderRowItem) => {
    const index = rows.indexOf(row);
    return (
      <FolderRow
        row={row}
        key={row.path}
        id={rowId(index)}
        onPick={onSelect}
        onOpen={openFolder}
        selected={index === at}
        pickLabel={labels.pickRow}
        badge={badgeFor(row.path)}
      />
    );
  };

  const folderCount = sections.find((section) => section.kind === 'folder')?.rows.length ?? 0;
  const message = folderCount > 0 || (needle && rows.length > 0) ? null : emptyMessage(status, needle);

  return (
    <div className={styles.backdrop} onMouseDown={handleBackdropMouseDown}>
      <div className={styles.modal} role="dialog" aria-modal="true" aria-label={labels.title} onKeyDown={handleKeyDown}>
        <header className={styles.header}>
          <span className={styles.title}>{labels.title}</span>
          <button type="button" className={styles.close} onClick={onClose} aria-label="Close">
            <X size={14} strokeWidth={2} />
          </button>
        </header>

        <PathInput
          ref={inputRef}
          value={query}
          completion={completion}
          onPastePath={openFolder}
          onChange={picker.changeQuery}
          activeId={active ? rowId(at) : undefined}
        />

        <div className={styles.location} onMouseDown={keepInputFocus}>
          <Breadcrumbs dir={dir} onOpen={openFolder} />
        </div>

        <ScrollArea
          ref={listRef}
          role="listbox"
          aria-label="Folders"
          id="folder-picker-results"
          className={styles.results}
          onMouseDown={keepInputFocus}
        >
          {sections.map(({ kind, hidden, rows: sectionRows }) => (
            <div key={kind} role="group" aria-label={kind === 'recent' ? 'Recent projects' : 'Folders'}>
              <div className={styles.sectionTitle}>{kind === 'recent' ? 'Recent projects' : 'Folders'}</div>
              {sectionRows.map(renderRow)}
              {hidden > 0 && <div className={styles.message}>{hidden} more. Keep typing to narrow the list.</div>}
            </div>
          ))}
          {message && (
            <div className={styles.message} role="status">
              {message}
            </div>
          )}
        </ScrollArea>

        <footer className={styles.footer}>
          <div className={styles.summary}>
            <div className={styles.target} title={target ?? undefined}>
              <Folder size={14} strokeWidth={1.75} className={styles.targetIcon} />
              {target ? (
                <>
                  <span className={styles.targetName}>{projectName(target)}</span>
                  <span className={styles.targetPath}>{target}</span>
                </>
              ) : (
                <span className={styles.targetPath}>No folder selected</span>
              )}
            </div>
            <div className={styles.hints}>
              <span>
                <kbd>Tab</kbd>Open folder
              </span>
              <span>
                <kbd>Alt+Up</kbd>Parent folder
              </span>
              <span>
                <kbd>Enter</kbd>
                {labels.submit}
              </span>
            </div>
          </div>
          <button type="button" className={styles.submit} disabled={!target} onClick={confirmTarget}>
            {labels.submit}
          </button>
        </footer>
      </div>
    </div>
  );
};

export default AddProjectModal;
