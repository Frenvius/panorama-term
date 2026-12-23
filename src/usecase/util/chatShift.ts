import type { DockSide } from '~/domain/interfaces/dock.interface';

const CHAT_COLUMN_PX = 768;
const SIDE_LIST_SPACE_PX = 216;

export interface HorizontalBox {
  left: number;
  right: number;
}

export interface SidebarSlide {
  side: DockSide;
  full: number;
  offset: number;
  center: HorizontalBox;
}

const middle = ({ left, right }: HorizontalBox): number => (left + right) / 2;

const restingCenter = (panel: HorizontalBox, windowWidth: number): number => {
  const panelCenter = middle(panel);
  const room = Math.max(0, (panel.right - panel.left - CHAT_COLUMN_PX) / 2 - SIDE_LIST_SPACE_PX);
  return Math.min(panelCenter + room, Math.max(panelCenter - room, windowWidth / 2));
};

const slidingCenter = (panel: HorizontalBox, { side, full, offset, center }: SidebarSlide, windowWidth: number): number => {
  const moved = side === 'left' ? offset : 0;
  const closed = { left: panel.left - moved, right: panel.right - moved };
  const open =
    side === 'left'
      ? { ...closed, left: Math.max(closed.left, center.left - moved + full) }
      : { ...closed, right: Math.min(closed.right, center.right - full) };
  const from = restingCenter(closed, windowWidth);
  return from + (restingCenter(open, windowWidth) - from) * (offset / full);
};

export const chatShift = (panel: HorizontalBox, windowWidth: number, slide: SidebarSlide | null): number => {
  const target = slide ? slidingCenter(panel, slide, windowWidth) : restingCenter(panel, windowWidth);
  return Math.round(target - middle(panel));
};
