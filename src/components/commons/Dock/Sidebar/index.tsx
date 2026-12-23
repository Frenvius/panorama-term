import type { DockMode, DockSide, PanelId } from '~/domain/interfaces/dock.interface';
import type { PanelDescriptor } from '~/components/commons/Dock/panels';

import React from 'react';
import { PanelLeftClose, PanelRightClose } from 'lucide-react';

import DockStrip from '~/components/commons/Dock/DockStrip';
import { useDockLayout } from '~/usecase/hooks/useDockLayout';
import { clampSidebarWidth } from '~/usecase/util/dockLayout';
import { useSwitchAnimation } from '~/usecase/hooks/useSwitchAnimation';

import styles from './styles.module.scss';

interface SidebarProps {
  width: number;
  side: DockSide;
  mode: DockMode;
  floating?: boolean;
  onClose: () => void;
  panels: PanelDescriptor[];
  onWidth: (width: number) => void;
  renderPanel: (id: PanelId) => React.ReactNode;
}

const Sidebar = ({ side, mode, width, panels, floating, onWidth, onClose, renderPanel }: SidebarProps) => {
  const { layout } = useDockLayout(mode);
  const savedId = layout.active[side];
  const activeId = panels.some((panel) => panel.id === savedId) ? savedId : (panels[0]?.id ?? null);
  const activeIndex = panels.findIndex((panel) => panel.id === activeId);
  const hasFiles = panels.some((panel) => panel.id === 'files');
  const bodyRef = useSwitchAnimation<HTMLDivElement>(activeId, activeIndex);

  const clampedWidth = clampSidebarWidth(side, width);
  const closeLabel = `Close ${side} sidebar`;
  const CloseIcon = side === 'left' ? PanelLeftClose : PanelRightClose;

  const startResize = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const el = e.currentTarget;
    const startX = e.clientX;
    el.setPointerCapture(e.pointerId);

    const onMove = (ev: PointerEvent) => {
      const delta = side === 'left' ? ev.clientX - startX : startX - ev.clientX;
      onWidth(clampSidebarWidth(side, clampedWidth + delta));
    };
    const onUp = () => {
      el.removeEventListener('pointermove', onMove);
      el.removeEventListener('pointerup', onUp);
    };
    el.addEventListener('pointermove', onMove);
    el.addEventListener('pointerup', onUp);
  };

  const closeButton = (
    <button
      type="button"
      onClick={onClose}
      aria-label={closeLabel}
      className={styles.closeBtn}
      data-tooltip={closeLabel}
      data-tooltip-place="bottom"
    >
      <CloseIcon size={14} strokeWidth={1.75} />
    </button>
  );

  return (
    <aside className={styles.sidebar} style={{ width: clampedWidth }} data-floating={floating || undefined}>
      <div className={styles.header} data-window-drag>
        {side === 'left' && closeButton}
        <DockStrip mode={mode} side={side} panels={panels} />
        {side === 'right' && closeButton}
      </div>

      <div ref={bodyRef} className={styles.body}>
        {hasFiles && (
          <div className={styles.files} hidden={activeId !== 'files'}>
            {renderPanel('files')}
          </div>
        )}
        {activeId && activeId !== 'files' && renderPanel(activeId)}
      </div>

      <div className={styles.resizer} data-side={side} onPointerDown={startResize} />
    </aside>
  );
};

export default Sidebar;
