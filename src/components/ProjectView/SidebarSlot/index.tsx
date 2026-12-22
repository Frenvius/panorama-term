import type { DockSide } from '~/domain/interfaces/dock.interface';

import React from 'react';

import { useSidebarSlide } from '~/usecase/hooks/useSidebarSlide';

import styles from './styles.module.scss';

interface SidebarSlotProps {
  side: DockSide;
  open: boolean;
  children: React.ReactNode;
  centerRef: React.RefObject<HTMLElement | null>;
}

const SidebarSlot = ({ side, open, children, centerRef }: SidebarSlotProps) => {
  const { ref, sliding } = useSidebarSlide<HTMLDivElement>({ open, side, centerRef });

  if (!open && !sliding) return null;

  return (
    <div ref={ref} className={styles.slot} data-side={side} data-sliding={sliding} inert={!open}>
      {children}
    </div>
  );
};

export default SidebarSlot;
