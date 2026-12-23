import type { DockSide, PanelId } from '~/domain/interfaces/dock.interface';
import type { PanelDescriptor } from '~/components/commons/Dock/panels';

import React from 'react';
import { PanelLeftClose, PanelRightClose } from 'lucide-react';

import DockStrip from '~/components/commons/Dock/DockStrip';
import { useDockLayout } from '~/usecase/hooks/useDockLayout';
import { sidebarActions } from '~/usecase/store/sidebar';
import { useSidebars } from '~/usecase/hooks/useSidebars';
import { useSwitchAnimation } from '~/usecase/hooks/useSwitchAnimation';

import styles from './styles.module.scss';

interface SidebarProps {
  side: DockSide;
  floating?: boolean;
  onClose: () => void;
  panels: PanelDescriptor[];
  renderPanel: (id: PanelId) => React.ReactNode;
}

const Sidebar = ({ side, panels, floating, onClose, renderPanel }: SidebarProps) => {
  const { layout } = useDockLayout();
  const { width } = useSidebars()[side];
  const savedId = layout.active[side];
  const activeId = panels.some((panel) => panel.id === savedId) ? savedId : (panels[0]?.id ?? null);
  const activeIndex = panels.findIndex((panel) => panel.id === activeId);
  const hasFiles = panels.some((panel) => panel.id === 'files');
  const bodyRef = useSwitchAnimation<HTMLDivElement>(activeId, activeIndex);

  const closeLabel = `Close ${side} sidebar`;
  const CloseIcon = side === 'left' ? PanelLeftClose : PanelRightClose;

  const startResize = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const el = e.currentTarget;
    const startX = e.clientX;
    el.setPointerCapture(e.pointerId);

    const onMove = (ev: PointerEvent) => {
      const delta = side === 'left' ? ev.clientX - startX : startX - ev.clientX;
      sidebarActions.setWidth(side, width + delta);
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
    <aside className={styles.sidebar} style={{ width }} data-floating={floating || undefined}>
      <div className={styles.header} data-window-drag>
        {side === 'left' && closeButton}
        <DockStrip side={side} panels={panels} />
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
