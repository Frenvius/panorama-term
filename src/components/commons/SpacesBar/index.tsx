import type { SpaceMeta } from '~/domain/interfaces/space.interface';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';

import React from 'react';
import { X, Plus, Columns3, LayoutGrid } from 'lucide-react';

import styles from './styles.module.scss';
import ContextMenu from '~/components/commons/ContextMenu';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { getAlerts, subscribeAlerts } from '~/usecase/util/alerts';

interface SpaceContextState {
  x: number;
  y: number;
  space: SpaceMeta;
}

const SpacesBar = () => {
  const { spaces, activeSpaceId, switchSpace, createSpace, deleteSpace, renameSpace, setSpaceMode } = useSpacesContext();
  const alerts = React.useSyncExternalStore(subscribeAlerts, getAlerts);
  const [addMenuOpen, setAddMenuOpen] = React.useState(false);
  const [ctxMenu, setCtxMenu] = React.useState<SpaceContextState | null>(null);
  const [renamingId, setRenamingId] = React.useState<string | null>(null);
  const [draft, setDraft] = React.useState('');
  const addWrapRef = React.useRef<HTMLDivElement>(null);
  const renameRef = React.useRef<HTMLInputElement>(null);

  const alerted = React.useMemo(() => new Set([...alerts.values()].map((alert) => alert.spaceId)), [alerts]);

  React.useEffect(() => {
    if (!addMenuOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!addWrapRef.current?.contains(e.target as Node)) setAddMenuOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setAddMenuOpen(false);
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [addMenuOpen]);

  const toggleAddMenu = () => setAddMenuOpen((open) => !open);

  const handleCreateCanvasSpace = () => {
    setAddMenuOpen(false);
    void createSpace('canvas');
  };

  const handleCreateProjectSpace = () => {
    setAddMenuOpen(false);
    void createSpace('project');
  };

  const closeCtxMenu = () => setCtxMenu(null);

  const stopPropagation = (e: React.MouseEvent) => e.stopPropagation();

  const startRename = (space: SpaceMeta) => {
    setDraft(space.name);
    setRenamingId(space.id);
  };

  const commitRename = () => {
    if (!renamingId) return;
    const next = draft.trim();
    const current = spaces.find((space) => space.id === renamingId);
    setRenamingId(null);
    if (next && next !== current?.name) void renameSpace(renamingId, next);
  };

  const onRenameKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter') commitRename();
    if (e.key === 'Escape') setRenamingId(null);
  };

  React.useEffect(() => {
    if (renamingId) renameRef.current?.select();
  }, [renamingId]);

  const ctxItems: ContextMenuEntry[] = React.useMemo(() => {
    if (!ctxMenu) return [];
    const { space } = ctxMenu;
    const mode = space.mode ?? 'canvas';
    const isProject = mode === 'project';
    const nextMode = isProject ? 'canvas' : 'project';
    const items: ContextMenuEntry[] = [
      {
        label: isProject ? 'Switch to Canvas' : 'Switch to Project panels',
        icon: isProject ? <LayoutGrid size={14} /> : <Columns3 size={14} />,
        onSelect: () => void setSpaceMode(space.id, nextMode)
      },
      {
        label: 'Rename space',
        onSelect: () => startRename(space)
      },
      'separator',
      {
        label: 'New Canvas space',
        icon: <LayoutGrid size={14} />,
        onSelect: () => void createSpace('canvas')
      },
      {
        label: 'New Project space',
        icon: <Columns3 size={14} />,
        onSelect: () => void createSpace('project')
      }
    ];
    if (spaces.length > 1) {
      items.push('separator', {
        label: 'Close space',
        danger: true,
        onSelect: () => void deleteSpace(space.id)
      });
    }
    return items;
  }, [ctxMenu, spaces.length, setSpaceMode, createSpace, deleteSpace]);

  return (
    <div data-no-drag className={styles.bar}>
      {spaces.map((space) => {
        const mode = space.mode ?? 'canvas';
        const select = () => void switchSpace(space.id);
        const rename = () => startRename(space);
        const close = (e: React.MouseEvent) => {
          e.stopPropagation();
          void deleteSpace(space.id);
        };
        const openContext = (e: React.MouseEvent) => {
          e.preventDefault();
          e.stopPropagation();
          setAddMenuOpen(false);
          setCtxMenu({ x: e.clientX, y: e.clientY, space });
        };

        return (
          <div
            key={space.id}
            className={styles.space}
            onClick={select}
            onDoubleClick={rename}
            onContextMenu={openContext}
            data-active={space.id === activeSpaceId}
          >
            {alerted.has(space.id) && space.id !== activeSpaceId && <span className={styles.dot} />}
            <span className={styles.modeIcon}>
              {mode === 'project' ? <Columns3 size={12} /> : <LayoutGrid size={12} />}
            </span>
            {renamingId === space.id ? (
              <input
                ref={renameRef}
                className={styles.renameInput}
                value={draft}
                aria-label="Space name"
                onBlur={commitRename}
                onKeyDown={onRenameKey}
                onClick={stopPropagation}
                onDoubleClick={stopPropagation}
                onChange={(e) => setDraft(e.target.value)}
                autoFocus
              />
            ) : (
              <span className={styles.name}>{space.name}</span>
            )}
            <button
              className={styles.close}
              onClick={close}
              aria-label="Close space"
              data-hidden={spaces.length <= 1}
            >
              <X size={13} strokeWidth={2} />
            </button>
          </div>
        );
      })}
      <div ref={addWrapRef} className={styles.addWrap}>
        <button
          className={styles.add}
          onClick={toggleAddMenu}
          aria-label="New space"
          data-open={addMenuOpen}
        >
          <Plus size={16} strokeWidth={2} />
        </button>
        {addMenuOpen && (
          <div className={styles.popover}>
            <button className={styles.popoverOption} onClick={handleCreateCanvasSpace}>
              <span className={styles.popoverIcon}>
                <LayoutGrid size={14} />
              </span>
              <span className={styles.popoverText}>
                <span className={styles.popoverTitle}>Canvas</span>
                <span className={styles.popoverDesc}>Infinite spatial canvas</span>
              </span>
            </button>
            <button className={styles.popoverOption} onClick={handleCreateProjectSpace}>
              <span className={styles.popoverIcon}>
                <Columns3 size={14} />
              </span>
              <span className={styles.popoverText}>
                <span className={styles.popoverTitle}>Project panels</span>
                <span className={styles.popoverDesc}>Project sidebar & split panels</span>
              </span>
            </button>
          </div>
        )}
      </div>
      {ctxMenu && (
        <ContextMenu x={ctxMenu.x} y={ctxMenu.y} items={ctxItems} onClose={closeCtxMenu} />
      )}
    </div>
  );
};

export default SpacesBar;
