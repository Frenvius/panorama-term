import type { DockSide } from '~/domain/interfaces/dock.interface';

const REVEAL_BUTTON_SPACE = '26px';
const CONTROLS_INSET: Record<DockSide, string> = {
  left: 'var(--window-controls-left)',
  right: 'var(--window-controls-right)'
};

export const cornerInset = (side: DockSide, hasPanels: boolean, open: boolean): string => {
  if (!hasPanels) return CONTROLS_INSET[side];
  return open ? '0px' : `calc(${CONTROLS_INSET[side]} + ${REVEAL_BUTTON_SPACE})`;
};
