import type { SpaceMeta } from '~/domain/interfaces/space.interface';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';

import React from 'react';
import ReactDOM from 'react-dom';
import { Columns3, ChevronUp, LayoutGrid, Maximize2 } from 'lucide-react';

import ContextMenu from '~/components/commons/ContextMenu';
import { toggleFullscreen } from '~/usecase/util/windowActions';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { formatCombo, getBinding } from '~/usecase/util/keybindings';
import { getAlerts, subscribeAlerts } from '~/usecase/util/alerts';

import SpaceRow from './SpaceRow';
import styles from './styles.module.scss';

interface SpaceMenu {
  x: number;
  y: number;
  space: SpaceMeta;
}

const SpaceSwitcher = () => {
  const { spaces, activeSpaceId, switchSpace, createSpace, deleteSpace, renameSpace, setSpaceMode } = useSpacesContext();
  const alerts = React.useSyncExternalStore(subscribeAlerts, getAlerts);
  const [anchor, setAnchor] = React.useState<{ left: number; bottom: number } | null>(null);
  const [menu, setMenu] = React.useState<SpaceMenu | null>(null);
  const [renamingId, setRenamingId] = React.useState<string | null>(null);
  const triggerRef = React.useRef<HTMLButtonElement>(null);
  const popoverRef = React.useRef<HTMLDivElement>(null);

  const open = anchor !== null;
  const activeSpace = spaces.find((space) => space.id === activeSpaceId);
  const ActiveModeIcon = activeSpace?.mode === 'focus' ? Columns3 : LayoutGrid;
  const modeShortcut = formatCombo(getBinding('view.toggleMode'));
  const alerted = React.useMemo(() => new Set([...alerts.values()].map((alert) => alert.spaceId)), [alerts]);
  const alertElsewhere = spaces.some((space) => space.id !== activeSpaceId && alerted.has(space.id));

  const closePopover = React.useCallback(() => {
    setAnchor(null);
    setMenu(null);
    setRenamingId(null);
  }, []);

  const closeMenu = React.useCallback(() => setMenu(null), []);

  React.useEffect(() => {
    if (!open || menu) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node;
      if (!popoverRef.current?.contains(target) && !triggerRef.current?.contains(target)) closePopover();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || renamingId) return;
      e.stopPropagation();
      closePopover();
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open, menu, renamingId, closePopover]);

  const togglePopover = () => {
    if (open || !triggerRef.current) {
      closePopover();
      return;
    }
    const rect = triggerRef.current.getBoundingClientRect();
    setAnchor({ left: rect.left, bottom: window.innerHeight - rect.top + 4 });
  };

  const createCanvasSpace = () => {
    closePopover();
    void createSpace('canvas');
  };

  const createFocusSpace = () => {
    closePopover();
    void createSpace('focus');
  };

  const goFullscreen = () => {
    closePopover();
    void toggleFullscreen();
  };

  const menuItems = ({ space }: SpaceMenu): ContextMenuEntry[] => {
    const isFocus = space.mode === 'focus';
    const items: ContextMenuEntry[] = [
      {
        label: isFocus ? 'Switch to Canvas' : 'Switch to Focus',
        icon: isFocus ? <LayoutGrid size={14} /> : <Columns3 size={14} />,
        onSelect: () => void setSpaceMode(space.id, isFocus ? 'canvas' : 'focus')
      },
      { label: 'Rename space', onSelect: () => setRenamingId(space.id) }
    ];
    if (spaces.length > 1) {
      items.push('separator', { label: 'Close space', danger: true, onSelect: () => void deleteSpace(space.id) });
    }
    return items;
  };

  return (
    <>
      <button
        type="button"
        ref={triggerRef}
        className={styles.trigger}
        onClick={togglePopover}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`Space: ${activeSpace?.name ?? ''}${alertElsewhere ? ', another space needs attention' : ''}`}
      >
        <ActiveModeIcon size={13} strokeWidth={1.75} />
        <span className={styles.name}>{activeSpace?.name}</span>
        {alertElsewhere && <span className={styles.dot} />}
        <ChevronUp size={12} strokeWidth={1.75} />
      </button>
      {anchor &&
        ReactDOM.createPortal(
          <div ref={popoverRef} className={styles.popover} style={anchor} role="dialog" aria-label="Spaces">
            <div className={styles.list}>
              {spaces.map((space) => {
                const select = () => {
                  closePopover();
                  void switchSpace(space.id);
                };
                const toggleMode = () => void setSpaceMode(space.id, space.mode === 'focus' ? 'canvas' : 'focus');
                const commitName = (name: string) => {
                  setRenamingId(null);
                  if (name && name !== space.name) void renameSpace(space.id, name);
                };
                const openMenu = (e: React.MouseEvent) => {
                  e.preventDefault();
                  setMenu({ x: e.clientX, y: e.clientY, space });
                };

                return (
                  <SpaceRow
                    key={space.id}
                    space={space}
                    modeShortcut={space.id === activeSpaceId ? modeShortcut : undefined}
                    status={{
                      active: space.id === activeSpaceId,
                      renaming: space.id === renamingId,
                      closable: spaces.length > 1,
                      alerted: space.id !== activeSpaceId && alerted.has(space.id)
                    }}
                    actions={{
                      onSelect: select,
                      onMenu: openMenu,
                      onToggleMode: toggleMode,
                      onCommitName: commitName,
                      onRename: () => setRenamingId(space.id),
                      onClose: () => void deleteSpace(space.id)
                    }}
                  />
                );
              })}
            </div>
            <div className={styles.separator} />
            <div className={styles.newSpaces}>
              <button type="button" className={styles.option} onClick={createCanvasSpace} aria-label="New Canvas space">
                <LayoutGrid size={14} strokeWidth={1.75} />
                <span className={styles.optionLabel}>New Canvas</span>
              </button>
              <button type="button" className={styles.option} onClick={createFocusSpace} aria-label="New Focus space">
                <Columns3 size={14} strokeWidth={1.75} />
                <span className={styles.optionLabel}>New Focus</span>
              </button>
            </div>
            <div className={styles.separator} />
            <button type="button" className={styles.option} onClick={goFullscreen}>
              <Maximize2 size={14} strokeWidth={1.75} />
              <span className={styles.optionLabel}>Toggle full screen</span>
              <kbd className={styles.shortcut}>F11</kbd>
            </button>
          </div>,
          document.body
        )}
      {menu && <ContextMenu x={menu.x} y={menu.y} items={menuItems(menu)} onClose={closeMenu} />}
    </>
  );
};

export default SpaceSwitcher;
