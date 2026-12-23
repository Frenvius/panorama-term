import type { DockSide } from '~/domain/interfaces/dock.interface';

import React from 'react';

import { startCenterSlide } from '~/usecase/util/centerSlide';

interface SidebarSlideOptions {
  open: boolean;
  side: DockSide;
  centerRef: React.RefObject<HTMLElement | null>;
}

const GAP_PX = 8;
const TIMING: KeyframeAnimationOptions = { duration: 260, easing: 'cubic-bezier(0.2, 0, 0, 1)', fill: 'both' };

const centerFrame = (side: DockSide, offset: number): Keyframe => ({
  clipPath: `inset(-${GAP_PX}px ${offset || -GAP_PX}px -${GAP_PX}px -${GAP_PX}px)`,
  ...(side === 'left' ? { transform: `translateX(${offset}px)` } : {})
});

// The center keeps its wide layout for the whole slide, so terminals resize once instead of on every frame.
export const useSidebarSlide = <T extends HTMLElement>({ open, side, centerRef }: SidebarSlideOptions) => {
  const ref = React.useRef<T>(null);
  const interruptedAt = React.useRef<number | null>(null);
  const [lastOpen, setLastOpen] = React.useState(open);
  const [sliding, setSliding] = React.useState(false);

  if (open !== lastOpen) {
    setLastOpen(open);
    setSliding(true);
  }

  React.useLayoutEffect(() => {
    const slot = ref.current;
    if (!sliding || !slot) {
      interruptedAt.current = null;
      return;
    }
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      setSliding(false);
      return;
    }

    const full = slot.offsetWidth + GAP_PX;
    const from = interruptedAt.current ?? (open ? 0 : full);
    const to = open ? full : 0;
    const direction = side === 'left' ? 1 : -1;

    const slide = slot.animate(
      [{ transform: `translateX(${direction * from}px)` }, { transform: `translateX(${direction * to}px)` }],
      TIMING
    );
    const slotOffset = () => Math.abs(new DOMMatrix(getComputedStyle(slot).transform).m41);
    const centerEl = centerRef.current;
    const center = centerEl?.animate([centerFrame(side, from), centerFrame(side, to)], TIMING);
    if (centerEl && center) {
      startCenterSlide({ animation: center, read: () => ({ side, full, offset: slotOffset(), center: centerEl.getBoundingClientRect() }) });
    }
    slide.onfinish = () => setSliding(false);

    return () => {
      interruptedAt.current = slotOffset();
      slide.cancel();
      center?.cancel();
    };
  }, [open, side, sliding, centerRef]);

  return { ref, sliding };
};
